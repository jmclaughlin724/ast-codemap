use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use anyhow::{Context, Result, anyhow, bail};
use rusqlite::OptionalExtension;
use tower_lsp_server::{
    Client, LanguageServer, LspService, Server,
    gen_lsp_types::{
        Code, Diagnostic, DiagnosticOptions, DiagnosticProvider, DiagnosticRelatedInformation,
        DiagnosticSeverity, DidChangeWatchedFilesParams, DidChangeWatchedFilesRegistrationOptions,
        DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
        DocumentDiagnosticParams, DocumentDiagnosticReport, FileSystemWatcher,
        FullDocumentDiagnosticReport, GlobPattern, InitializeParams, InitializeResult,
        InitializedParams, Location, LspErrorCodes, Message, MessageType, Position, Range,
        Registration, RelatedFullDocumentDiagnosticReport, Save, SaveOptions, ServerCapabilities,
        ServerInfo, TextDocumentSync, TextDocumentSyncOptions, Uri,
    },
    jsonrpc,
};

use crate::{
    analysis::imports::{Problem, file_problems},
    inventory::Indexer,
    repo::{CONFIG_FILE, LOCAL_CONFIG_FILE, MissingConfig, Repo},
};

#[derive(Clone, Copy)]
struct ClientSupport {
    pull: bool,
    watch: bool,
}

fn file_diagnostics_with_store(
    repo: &Repo,
    store: &crate::store::Store,
    path: &Path,
) -> Result<Option<Vec<Diagnostic>>> {
    let Some(rel) = repo.relative(path)? else {
        bail!(
            "{} is outside its work tree {}",
            path.display(),
            repo.root.display()
        );
    };
    let _snapshot = store.conn().unchecked_transaction()?;
    let problems = file_problems(store.conn(), repo, &rel)?;
    let indexed: Option<Vec<u8>> = store
        .conn()
        .query_row("SELECT hash FROM files WHERE path = ?1", [&rel], |r| {
            r.get(0)
        })
        .optional()?;
    if indexed.is_none() && !crate::inventory::selection::Selection::new(repo)?.includes(&rel)? {
        return Ok(Some(Vec::new()));
    }
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    if indexed.as_deref() != Some(blake3::hash(&bytes).as_bytes().as_slice()) {
        return Ok(None);
    }
    if problems.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let text = String::from_utf8(bytes).with_context(|| format!("{rel} is not UTF-8"))?;
    let diagnostics = problems
        .into_iter()
        .map(|p| {
            let range =
                line_range(&text, p.line).ok_or_else(|| anyhow!("{rel} has no line {}", p.line))?;
            let code = match &p.problem {
                Problem::Unresolved { .. } => "codemap/unresolved-import",
                Problem::Boundary { .. } => "codemap/boundary",
            };
            Ok(Diagnostic {
                range,
                severity: Some(DiagnosticSeverity::Error),
                code: Some(Code::String(code.to_string())),
                source: Some("codemap".to_string()),
                message: Message::String(p.problem.to_string()),
                ..Default::default()
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(diagnostics))
}

fn file_diagnostics(indexer: &Indexer, path: &Path) -> Result<Vec<Diagnostic>> {
    let Some(dir) = path.parent() else {
        bail!("{} is not a file in a directory", path.display());
    };
    let repo = match Repo::discover(dir) {
        Ok(Some(repo)) => repo,
        Ok(None) => return Ok(Vec::new()),
        Err(e) if e.downcast_ref::<MissingConfig>().is_some() => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    for _ in 0..READ_ATTEMPTS {
        let store = indexer.synced_store(&repo)?;
        if let Some(items) = file_diagnostics_with_store(&repo, &store, path)? {
            return Ok(items);
        }
    }
    bail!(
        "{} changed during each of {READ_ATTEMPTS} reads",
        path.display()
    )
}

fn batch_diagnostics(
    indexer: &Indexer,
    targets: Vec<(Uri, PathBuf)>,
) -> Vec<(Uri, Result<Vec<Diagnostic>>)> {
    let mut repos: HashMap<PathBuf, (Repo, crate::store::Store)> = HashMap::new();
    let mut results = Vec::with_capacity(targets.len());
    for (uri, path) in targets {
        let outcome = (|| -> Result<Vec<Diagnostic>> {
            let Some(dir) = path.parent() else {
                bail!("{} is not a file in a directory", path.display());
            };
            let repo = match Repo::discover(dir) {
                Ok(Some(repo)) => repo,
                Ok(None) => return Ok(Vec::new()),
                Err(e) if e.downcast_ref::<MissingConfig>().is_some() => return Ok(Vec::new()),
                Err(e) => return Err(e),
            };
            let root = repo.root.clone();
            if !repos.contains_key(&root) {
                let store = indexer.synced_store(&repo)?;
                repos.insert(root.clone(), (repo, store));
            }
            for attempt in 0..READ_ATTEMPTS {
                if let Some((cached_repo, store)) = repos.get_mut(&root) {
                    if attempt > 0 {
                        *store = indexer.synced_store(cached_repo)?;
                    }
                    if let Some(items) = file_diagnostics_with_store(cached_repo, store, &path)? {
                        return Ok(items);
                    }
                }
            }
            bail!(
                "{} changed during each of {READ_ATTEMPTS} reads",
                path.display()
            )
        })();
        results.push((uri, outcome));
    }
    results
}

const READ_ATTEMPTS: usize = 3;

pub(crate) fn line_range(text: &str, line: u32) -> Option<Range> {
    let before = usize::try_from(line).ok()?.checked_sub(1)?;
    let start = match before {
        0 => 0,
        n => text.match_indices('\n').nth(n - 1)?.0 + 1,
    };
    let (head, rest) = text.split_at(start);
    let lone_carriage_returns = head
        .match_indices('\r')
        .filter(|(i, _)| head.as_bytes().get(i + 1) != Some(&b'\n'))
        .count();
    let lsp_line = u32::try_from(before + lone_carriage_returns).ok()?;
    let content = rest.split(['\n', '\r']).next()?;
    let end = u32::try_from(content.encode_utf16().count()).ok()?;
    Some(Range::new(
        Position::new(lsp_line, 0),
        Position::new(lsp_line, end),
    ))
}

pub fn file_uri(path: &Path) -> Option<Uri> {
    Uri::from_file_path(path).ok()
}

pub struct DiagnosticRelatedTarget {
    pub path: PathBuf,
    pub line: u32,
    pub message: String,
}

pub fn build_diagnostic(
    text: Option<&str>,
    line: u32,
    code: &str,
    message: String,
    related: Vec<DiagnosticRelatedTarget>,
    data: Option<serde_json::Value>,
) -> Diagnostic {
    let range = text
        .and_then(|src| line_range(src, line))
        .unwrap_or_else(|| {
            let zero_line = line.saturating_sub(1);
            Range::new(Position::new(zero_line, 0), Position::new(zero_line, 0))
        });
    let related_information: Vec<DiagnosticRelatedInformation> = related
        .into_iter()
        .filter_map(|item| {
            let uri = file_uri(&item.path)?;
            let zero_line = item.line.saturating_sub(1);
            let rel_range = Range::new(Position::new(zero_line, 0), Position::new(zero_line, 0));
            Some(DiagnosticRelatedInformation {
                location: Location::new(uri, rel_range),
                message: item.message,
            })
        })
        .collect();
    Diagnostic {
        range,
        severity: Some(DiagnosticSeverity::Error),
        code: Some(Code::String(code.to_string())),
        source: Some("codemap".to_string()),
        message: Message::String(message),
        related_information: (!related_information.is_empty()).then_some(related_information),
        data,
        ..Default::default()
    }
}

struct Backend {
    client: Client,
    indexer: Arc<Indexer>,
    support: OnceLock<ClientSupport>,
    open: tokio::sync::Mutex<HashMap<Uri, u64>>,
    next_publish: AtomicU64,
    shut_down: Arc<AtomicBool>,
}

impl Backend {
    async fn support(&self) -> Option<ClientSupport> {
        let support = self.support.get().copied();
        if support.is_none() {
            self.report(anyhow!(
                "a handler ran before `initialize` set the client's support"
            ))
            .await;
        }
        support
    }

    async fn report(&self, e: anyhow::Error) {
        self.client
            .show_message(MessageType::Error, format!("codemap: {e:#}"))
            .await;
    }

    async fn diagnostics(&self, uri: &Uri) -> Result<Vec<Diagnostic>> {
        let Ok(path) = uri.to_file_path() else {
            return Ok(Vec::new());
        };
        let indexer = Arc::clone(&self.indexer);
        tokio::task::spawn_blocking(move || file_diagnostics(&indexer, &path))
            .await
            .context("the diagnostics task failed")?
    }

    async fn publish(&self, uri: Uri) {
        let number = self.next_publish.fetch_add(1, Ordering::Relaxed);
        match self.open.lock().await.get_mut(&uri) {
            Some(last) => *last = number,
            None => return,
        }
        match self.diagnostics(&uri).await {
            Ok(items) => {
                let current = {
                    let open = self.open.lock().await;
                    open.get(&uri) == Some(&number)
                };
                if current {
                    self.client.publish_diagnostics(uri, items, None).await;
                }
            }
            Err(e) => self.report(e).await,
        }
    }

    async fn publish_open(&self) {
        let mut stamped: Vec<(Uri, u64)> = Vec::new();
        {
            let mut open = self.open.lock().await;
            for (uri, last) in open.iter_mut() {
                let number = self.next_publish.fetch_add(1, Ordering::Relaxed);
                *last = number;
                stamped.push((uri.clone(), number));
            }
        }
        if stamped.is_empty() {
            return;
        }
        let mut targets: Vec<(Uri, PathBuf)> = Vec::new();
        let mut non_file: Vec<(Uri, u64)> = Vec::new();
        let mut numbers: HashMap<Uri, u64> = HashMap::with_capacity(stamped.len());
        for (uri, number) in stamped {
            numbers.insert(uri.clone(), number);
            if let Ok(path) = uri.to_file_path() {
                targets.push((uri, path));
            } else {
                non_file.push((uri, number));
            }
        }
        for (uri, number) in non_file {
            let current = {
                let open = self.open.lock().await;
                open.get(&uri) == Some(&number)
            };
            if current {
                self.client.publish_diagnostics(uri, Vec::new(), None).await;
            }
        }
        if targets.is_empty() {
            return;
        }
        let indexer = Arc::clone(&self.indexer);
        match tokio::task::spawn_blocking(move || batch_diagnostics(&indexer, targets)).await {
            Ok(batch) => {
                for (uri, outcome) in batch {
                    let Some(&number) = numbers.get(&uri) else {
                        continue;
                    };
                    match outcome {
                        Ok(items) => {
                            let current = {
                                let open = self.open.lock().await;
                                open.get(&uri) == Some(&number)
                            };
                            if current {
                                self.client.publish_diagnostics(uri, items, None).await;
                            }
                        }
                        Err(e) => self.report(e).await,
                    }
                }
            }
            Err(e) => {
                self.report(anyhow!("the diagnostics task failed: {e}"))
                    .await
            }
        }
    }
}

fn initialize_result(support: ClientSupport) -> InitializeResult {
    InitializeResult {
        server_info: Some(ServerInfo {
            name: "codemap".to_string(),
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
        }),
        capabilities: ServerCapabilities {
            text_document_sync: Some(TextDocumentSync::Options(TextDocumentSyncOptions {
                open_close: Some(true),
                save: Some(Save::SaveOptions(SaveOptions {
                    include_text: Some(false),
                })),
                ..Default::default()
            })),
            diagnostic_provider: support.pull.then(|| {
                DiagnosticProvider::DiagnosticOptions(DiagnosticOptions {
                    inter_file_dependencies: true,
                    ..Default::default()
                })
            }),
            ..Default::default()
        },
    }
}

impl LanguageServer for Backend {
    async fn initialize(&self, params: InitializeParams) -> jsonrpc::Result<InitializeResult> {
        let workspace = params.capabilities.workspace.as_ref();
        let pull = params
            .capabilities
            .text_document
            .as_ref()
            .is_some_and(|t| t.diagnostic.is_some())
            && workspace
                .and_then(|w| w.diagnostics.as_ref())
                .and_then(|d| d.refresh_support)
                == Some(true);
        let watch = workspace
            .and_then(|w| w.did_change_watched_files.as_ref())
            .and_then(|f| f.dynamic_registration)
            == Some(true);
        let support = *self.support.get_or_init(|| ClientSupport { pull, watch });
        Ok(initialize_result(support))
    }

    async fn initialized(&self, _: InitializedParams) {
        if !self.support().await.is_some_and(|s| s.watch) {
            return;
        }
        let options = DidChangeWatchedFilesRegistrationOptions {
            watchers: [CONFIG_FILE, LOCAL_CONFIG_FILE]
                .into_iter()
                .map(|file| FileSystemWatcher {
                    glob_pattern: GlobPattern::Pattern(format!("**/{file}")),
                    kind: None,
                })
                .collect(),
        };
        let registered = match serde_json::to_value(options) {
            Ok(options) => self
                .client
                .register_capability(vec![Registration {
                    id: "codemap-config".to_string(),
                    method: "workspace/didChangeWatchedFiles".to_string(),
                    register_options: Some(options),
                }])
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = registered {
            self.client
                .show_message(
                    MessageType::Warning,
                    format!("codemap: watching the config files failed: {e}"),
                )
                .await;
        }
    }

    async fn shutdown(&self) -> jsonrpc::Result<()> {
        self.shut_down.store(true, Ordering::Release);
        let push = self.support().await.is_some_and(|s| !s.pull);
        let uris = {
            let mut open = self.open.lock().await;
            std::mem::take(&mut *open)
        };
        if push {
            for uri in uris.into_keys() {
                self.client.publish_diagnostics(uri, Vec::new(), None).await;
            }
        }
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let uri = params.text_document.uri;
        self.open.lock().await.insert(uri.clone(), 0);
        if self.support().await.is_some_and(|s| !s.pull) {
            self.publish(uri).await;
        }
    }

    async fn did_save(&self, _: DidSaveTextDocumentParams) {
        if self.support().await.is_some_and(|s| !s.pull) {
            self.publish_open().await;
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri;
        let push = self.support().await.is_some_and(|s| !s.pull);
        {
            let mut open = self.open.lock().await;
            open.remove(&uri);
        }
        if push {
            self.client.publish_diagnostics(uri, Vec::new(), None).await;
        }
    }

    async fn did_change_watched_files(&self, _: DidChangeWatchedFilesParams) {
        let Some(support) = self.support().await else {
            return;
        };
        if !support.pull {
            self.publish_open().await;
            return;
        }
        let client = self.client.clone();
        tokio::spawn(async move {
            if let Err(e) = client.workspace_diagnostic_refresh().await {
                client
                    .show_message(
                        MessageType::Warning,
                        format!("codemap: workspace/diagnostic/refresh failed: {e}"),
                    )
                    .await;
            }
        });
    }

    async fn diagnostic(
        &self,
        params: DocumentDiagnosticParams,
    ) -> jsonrpc::Result<DocumentDiagnosticReport> {
        let items = self
            .diagnostics(&params.text_document.uri)
            .await
            .map_err(|e| jsonrpc::Error {
                code: jsonrpc::ErrorCode::ServerError(i64::from(i32::from(
                    LspErrorCodes::RequestFailed,
                ))),
                message: format!("{e:#}").into(),
                data: None,
            })?;
        Ok(
            DocumentDiagnosticReport::RelatedFullDocumentDiagnosticReport(
                RelatedFullDocumentDiagnosticReport {
                    full_document_diagnostic_report: FullDocumentDiagnosticReport {
                        items,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ),
        )
    }
}

pub fn serve() -> Result<()> {
    crate::repo::anchor_server_cwd()?;
    let indexer = Arc::new(Indexer::new()?);
    let shut_down = Arc::new(AtomicBool::new(false));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let (service, socket) = LspService::build_with_lifecycle_methods(|client| Backend {
            client,
            indexer,
            support: OnceLock::new(),
            open: tokio::sync::Mutex::default(),
            next_publish: AtomicU64::new(1),
            shut_down: Arc::clone(&shut_down),
        })
        .custom_method("textDocument/didOpen", Backend::did_open)
        .custom_method("textDocument/didSave", Backend::did_save)
        .custom_method("textDocument/didClose", Backend::did_close)
        .custom_method(
            "workspace/didChangeWatchedFiles",
            Backend::did_change_watched_files,
        )
        .custom_method("textDocument/diagnostic", Backend::diagnostic)
        .finish();
        Server::new(tokio::io::stdin(), tokio::io::stdout(), socket)
            .serve(service)
            .await;
    });
    if !shut_down.load(Ordering::Acquire) {
        bail!("the client ended the session without a `shutdown` request");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use anyhow::Result;

    use super::line_range;
    use anyhow::bail;

    fn span(text: &str, line: u32) -> Option<(u32, u32, u32)> {
        line_range(text, line).map(|r| (r.start.line, r.start.character, r.end.character))
    }

    #[test]
    fn clean_results_require_the_saved_bytes_that_were_indexed() -> Result<()> {
        use crate::inventory::Indexer;
        use crate::repo::{Repo, init};
        use anyhow::Context;

        let tmp = tempfile::tempdir()?;
        init(tmp.path(), false)?;
        let repo = Repo::discover(tmp.path())?.context("fixture discovery")?;
        let path = repo.root.join("entry.ts");
        std::fs::write(&path, "export const x = 1;\n")?;
        let indexer = Indexer::new()?;
        let clean = indexer.synced_store(&repo)?;
        assert_eq!(
            super::file_diagnostics_with_store(&repo, &clean, &path)?,
            Some(vec![])
        );
        std::fs::write(&path, "import './missing-after-sync';\n")?;
        assert!(super::file_diagnostics_with_store(&repo, &clean, &path)?.is_none());
        assert_eq!(super::file_diagnostics(&indexer, &path)?.len(), 1);
        std::fs::write(&path, "export const x = 2;\n")?;
        assert!(super::file_diagnostics_with_store(&repo, &clean, &path)?.is_none());
        assert!(super::file_diagnostics(&indexer, &path)?.is_empty());
        Ok(())
    }

    #[test]
    fn line_range_counts_lines_and_columns_as_lsp_does() -> Result<()> {
        let cases = [
            ("ab\ncd\n", 1, Some((0, 0, 2))),
            ("ab\ncd\n", 2, Some((1, 0, 2))),
            ("ab\ncd\n", 3, Some((2, 0, 0))),
            ("ab\ncd\n", 4, None),
            ("ab\ncd\n", 0, None),
            ("ab\r\ncd\r\n", 2, Some((1, 0, 2))),
            ("a\rb\ncd", 2, Some((2, 0, 2))),
            ("a\rb\ncd", 1, Some((0, 0, 1))),
            ("\u{1F600}x\n", 1, Some((0, 0, 3))),
        ];
        for (text, line, expected) in cases {
            let got = span(text, line);
            if got != expected {
                bail!("line {line} of {text:?}: expected {expected:?}, got {got:?}");
            }
        }
        Ok(())
    }
}
