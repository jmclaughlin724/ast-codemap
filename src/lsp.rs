//! Language server over stdio (tower-lsp-server). It reports a file's unresolved imports and
//! `.codemap.toml` boundary violations as diagnostics when an editor opens or saves the file.
//!
//! The index reads files from disk, so the diagnostics describe the saved file, not unsaved edits.
//! The service wiring, the choice between pull and push diagnostics and the detached refresh
//! request follow Oxc's `oxc_language_server` (MIT; see `LICENSE-oxc`).

use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use anyhow::{Context, Result, anyhow};
use tower_lsp_server::{
    Client, LanguageServer, LspService, Server,
    gen_lsp_types::{
        Diagnostic, DiagnosticOptions, DiagnosticProvider, DiagnosticSeverity,
        DidChangeWatchedFilesParams, DidChangeWatchedFilesRegistrationOptions,
        DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
        DocumentDiagnosticParams, DocumentDiagnosticReport, FileSystemWatcher,
        FullDocumentDiagnosticReport, GlobPattern, InitializeParams, InitializeResult,
        InitializedParams, Message, MessageType, Position, Range, Registration,
        RelatedFullDocumentDiagnosticReport, Save, SaveOptions, ServerCapabilities, ServerInfo,
        TextDocumentSync, TextDocumentSyncOptions, Uri,
    },
    jsonrpc,
};

use crate::{
    inventory::{self, Extractors},
    repo::{CONFIG_FILE, LOCAL_CONFIG_FILE, MissingConfig, Repo},
    store::Store,
};

/// What the client supports, read once from `initialize`.
#[derive(Clone, Copy, Default)]
struct ClientSupport {
    /// The client pulls diagnostics and pulls them again on `workspace/diagnostic/refresh`.
    /// Without both, the server publishes them.
    pull: bool,
    /// The client accepts file watcher registrations.
    watch: bool,
}

/// The extractors and the lock every sync holds: the extractors share one resolver cache that a
/// sync clears, so two syncs must not overlap.
struct Index {
    extractors: Extractors,
    sync: Mutex<()>,
}

impl Index {
    /// The import problems of the file at `path`, after bringing its repository's index up to date.
    fn diagnostics(&self, path: &Path) -> Result<Vec<Diagnostic>> {
        let Some(dir) = path.parent() else {
            return Ok(Vec::new());
        };
        let repo = match Repo::discover(dir) {
            Ok(Some(repo)) => repo,
            // Outside a git work tree, or in one without a config file: codemap does not index it.
            Ok(None) => return Ok(Vec::new()),
            Err(e) if e.downcast_ref::<MissingConfig>().is_some() => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let Some(rel) = repo.relative(path) else {
            return Ok(Vec::new());
        };
        let mut store = Store::open(&repo.db_path)?;
        {
            let _guard = self
                .sync
                .lock()
                .map_err(|_| anyhow!("a previous sync panicked"))?;
            inventory::sync(&repo, &mut store, &self.extractors)?;
        }
        let problems = inventory::file_problems(store.conn(), &repo, &rel)?;
        if problems.is_empty() {
            return Ok(Vec::new());
        }
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        problems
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
            .collect()
    }
}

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
    index: Arc<Index>,
    support: OnceLock<ClientSupport>,
    /// Open documents. In push mode their diagnostics are published again when a config file
    /// changes and cleared at shutdown.
    open: Mutex<HashSet<Uri>>,
}

impl Backend {
    fn support(&self) -> ClientSupport {
        self.support.get().copied().unwrap_or_default()
    }

    fn open_uris(&self) -> Vec<Uri> {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    async fn diagnostics(&self, uri: &Uri) -> Result<Vec<Diagnostic>> {
        // Only files on disk are indexed, so a document of another scheme has nothing to report.
        let Ok(path) = uri.to_file_path() else {
            return Ok(Vec::new());
        };
        let index = Arc::clone(&self.index);
        tokio::task::spawn_blocking(move || index.diagnostics(&path))
            .await
            .context("the diagnostics task failed")?
    }

    async fn publish(&self, uri: Uri) {
        match self.diagnostics(&uri).await {
            Ok(items) => self.client.publish_diagnostics(uri, items, None).await,
            Err(e) => {
                self.client
                    .show_message(MessageType::Error, format!("codemap: {e:#}"))
                    .await;
            }
        }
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
        self.support
            .set(ClientSupport { pull, watch })
            .map_err(|_| jsonrpc::Error::invalid_request())?;
        Ok(InitializeResult {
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
                // An import resolves or not depending on other files, so the client pulls a
                // document again when another one changes.
                diagnostic_provider: pull.then(|| {
                    DiagnosticProvider::DiagnosticOptions(DiagnosticOptions {
                        inter_file_dependencies: true,
                        ..Default::default()
                    })
                }),
                ..Default::default()
            },
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        if !self.support().watch {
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
        if !self.support().pull {
            for uri in self.open_uris() {
                self.client.publish_diagnostics(uri, Vec::new(), None).await;
            }
        }
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let uri = params.text_document.uri;
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(uri.clone());
        if !self.support().pull {
            self.publish(uri).await;
        }
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        if !self.support().pull {
            self.publish(params.text_document.uri).await;
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri;
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&uri);
        if !self.support().pull {
            self.client.publish_diagnostics(uri, Vec::new(), None).await;
        }
    }

    async fn did_change_watched_files(&self, _: DidChangeWatchedFilesParams) {
        if !self.support().pull {
            for uri in self.open_uris() {
                self.publish(uri).await;
            }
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
                code: jsonrpc::ErrorCode::ServerError(1),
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

/// Serve the language server over stdio until the client disconnects.
pub fn serve() -> Result<()> {
    let index = Arc::new(Index {
        extractors: Extractors::new()?,
        sync: Mutex::new(()),
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let (service, socket) = LspService::build_with_lifecycle_methods(|client| Backend {
            client,
            index,
            support: OnceLock::new(),
            open: Mutex::default(),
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
