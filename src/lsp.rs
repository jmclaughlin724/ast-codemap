//! Language server over stdio (tower-lsp-server). It reports a file's unresolved imports and
//! `.codemap.toml` boundary violations as diagnostics when an editor opens or saves the file.
//!
//! The index reads files from disk, so the diagnostics describe the saved file, not unsaved edits.
//! The service wiring, the choice between pull and push diagnostics and the detached refresh
//! request follow Oxc's `oxc_language_server` (MIT; see `LICENSE-oxc`).

use std::{
    collections::HashMap,
    path::Path,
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
        Diagnostic, DiagnosticOptions, DiagnosticProvider, DiagnosticSeverity,
        DidChangeWatchedFilesParams, DidChangeWatchedFilesRegistrationOptions,
        DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
        DocumentDiagnosticParams, DocumentDiagnosticReport, FileSystemWatcher,
        FullDocumentDiagnosticReport, GlobPattern, InitializeParams, InitializeResult,
        InitializedParams, LspErrorCodes, Message, MessageType, Position, Range, Registration,
        RelatedFullDocumentDiagnosticReport, Save, SaveOptions, ServerCapabilities, ServerInfo,
        TextDocumentSync, TextDocumentSyncOptions, Uri,
    },
    jsonrpc,
};

use crate::{
    inventory::{self, Indexer},
    repo::{CONFIG_FILE, LOCAL_CONFIG_FILE, MissingConfig, Repo},
};

/// What the client supports, read once from `initialize`.
#[derive(Clone, Copy)]
struct ClientSupport {
    /// The client pulls diagnostics and pulls them again on `workspace/diagnostic/refresh`.
    /// Without both, the server publishes them.
    pull: bool,
    /// The client accepts file watcher registrations.
    watch: bool,
}

/// The import problems of the file at `path`, after bringing its repository's index up to date.
fn file_diagnostics(indexer: &Indexer, path: &Path) -> Result<Vec<Diagnostic>> {
    let Some(dir) = path.parent() else {
        bail!("{} is not a file in a directory", path.display());
    };
    let repo = match Repo::discover(dir) {
        Ok(Some(repo)) => repo,
        // Outside a git work tree, or in one without a config file: codemap does not index it.
        Ok(None) => return Ok(Vec::new()),
        Err(e) if e.downcast_ref::<MissingConfig>().is_some() => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let Some(rel) = repo.relative(path) else {
        bail!(
            "{} is outside its work tree {}",
            path.display(),
            repo.root.display()
        );
    };
    // The lines of the problems refer to the content the sync indexed, so the text that places them
    // is read before the sync and used only when the indexed content hash matches it. A save
    // between the two reads it again.
    for _ in 0..READ_ATTEMPTS {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let store = indexer.synced_store(&repo)?;
        let problems = inventory::file_problems(store.conn(), &repo, &rel)?;
        if problems.is_empty() {
            return Ok(Vec::new());
        }
        let indexed: Option<Vec<u8>> = store
            .conn()
            .query_row("SELECT hash FROM files WHERE path = ?1", [&rel], |r| {
                r.get(0)
            })
            .optional()?;
        if indexed.as_deref() != Some(blake3::hash(&bytes).as_bytes().as_slice()) {
            continue;
        }
        let text = String::from_utf8(bytes).with_context(|| format!("{rel} is not UTF-8"))?;
        return problems
            .into_iter()
            .map(|p| {
                let range = line_range(&text, p.line)
                    .ok_or_else(|| anyhow!("{rel} has no line {}", p.line))?;
                Ok(Diagnostic {
                    range,
                    severity: Some(DiagnosticSeverity::Error),
                    source: Some("codemap".to_string()),
                    message: Message::String(p.problem.to_string()),
                    ..Default::default()
                })
            })
            .collect();
    }
    bail!("{rel} changed during each of {READ_ATTEMPTS} reads")
}

/// How many times [`file_diagnostics`] reads a file that changes while it is indexed.
const READ_ATTEMPTS: usize = 3;

/// The LSP range that covers line `line` of `text`. The index counts lines from 1 and ends a line
/// at `\n`; LSP counts from 0, also ends a line at a lone `\r`, and measures a column in UTF-16
/// code units.
fn line_range(text: &str, line: u32) -> Option<Range> {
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

struct Backend {
    client: Client,
    indexer: Arc<Indexer>,
    support: OnceLock<ClientSupport>,
    /// Open documents, each with the number of the last publish started for it. In push mode
    /// their diagnostics are published again when a file is saved or a config file changes, and
    /// cleared at shutdown. The framework runs several handlers at once (`tower-lsp-server`
    /// `transport.rs`, `buffer_unordered`), so a publish sends only while it holds this lock and
    /// is still the document's last: one that finishes after a close, or after a later publish
    /// for the same document, sends nothing.
    open: tokio::sync::Mutex<HashMap<Uri, u64>>,
    /// The number of the next publish.
    next_publish: AtomicU64,
    /// Set by the `shutdown` request. LSP requires exit code 1 when the session ends without it.
    shut_down: Arc<AtomicBool>,
}

impl Backend {
    /// What the client supports. The framework answers every request that arrives before
    /// `initialize` itself and calls no handler for it (`tower-lsp-server` `service/layers.rs`,
    /// `Normal::call`), so a handler that finds no value reports it as a defect in this module.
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
        // Only files on disk are indexed, so a document of another scheme has nothing to report.
        let Ok(path) = uri.to_file_path() else {
            return Ok(Vec::new());
        };
        let indexer = Arc::clone(&self.indexer);
        tokio::task::spawn_blocking(move || file_diagnostics(&indexer, &path))
            .await
            .context("the diagnostics task failed")?
    }

    /// Publish the diagnostics of `uri` if, when they are ready, it is still open and no later
    /// publish for it has started. The diagnostics describe the file on disk, which LSP versions
    /// do not number (the server takes no `didChange`), so they carry no `version`.
    async fn publish(&self, uri: Uri) {
        let number = self.next_publish.fetch_add(1, Ordering::Relaxed);
        match self.open.lock().await.get_mut(&uri) {
            Some(last) => *last = number,
            None => return,
        }
        match self.diagnostics(&uri).await {
            Ok(items) => {
                let open = self.open.lock().await;
                if open.get(&uri) == Some(&number) {
                    self.client.publish_diagnostics(uri, items, None).await;
                }
            }
            Err(e) => self.report(e).await,
        }
    }

    /// Publish the diagnostics of every open document again. A save or a config change can
    /// change what resolves in any of them, not only in the file that changed.
    async fn publish_open(&self) {
        let uris: Vec<Uri> = self.open.lock().await.keys().cloned().collect();
        for uri in uris {
            self.publish(uri).await;
        }
    }
}

/// The `initialize` answer for a client that supports `support`.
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
            // An import resolves or not depending on other files, so the client pulls a document
            // again when another one changes.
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
        // "The initialize request may only be sent once" (LSP 3.17). The framework rejects a
        // second one that arrives after the first is answered, but runs one that arrives while the
        // first is still running, and sets its state back to uninitialized when that call fails
        // (`tower-lsp-server` `service/layers.rs`, `InitializeService::call`), which would refuse
        // every later request. So a concurrent second call gets the first call's answer.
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
        let mut open = self.open.lock().await;
        let uris = std::mem::take(&mut *open);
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
        let mut open = self.open.lock().await;
        open.remove(&uri);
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
        // The refresh is a request that the client may answer only after it has pulled again from
        // this server. Awaiting it here would hold a request slot for that whole round trip, so it
        // runs detached.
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

/// Serve the language server over stdio until the client sends `exit` or closes the connection.
/// Fails when that happens without a `shutdown` request, so the process exits with code 1 as LSP
/// requires.
pub fn serve() -> Result<()> {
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
    use anyhow::bail;

    use super::*;

    fn span(text: &str, line: u32) -> Option<(u32, u32, u32)> {
        line_range(text, line).map(|r| (r.start.line, r.start.character, r.end.character))
    }

    #[test]
    fn line_range_counts_lines_and_columns_as_lsp_does() -> Result<()> {
        let cases = [
            ("ab\ncd\n", 1, Some((0, 0, 2))),
            ("ab\ncd\n", 2, Some((1, 0, 2))),
            // The line after the last `\n` exists and is empty.
            ("ab\ncd\n", 3, Some((2, 0, 0))),
            ("ab\ncd\n", 4, None),
            ("ab\ncd\n", 0, None),
            // A CRLF is one line break and its `\r` is not part of the line.
            ("ab\r\ncd\r\n", 2, Some((1, 0, 2))),
            // The index does not count a lone `\r`; LSP does.
            ("a\rb\ncd", 2, Some((2, 0, 2))),
            ("a\rb\ncd", 1, Some((0, 0, 1))),
            // A character outside the Basic Multilingual Plane is two UTF-16 code units.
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
