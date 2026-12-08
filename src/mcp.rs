//! MCP stdio server (rmcp). Every tool is read-only from the client's point of view
//! (`readOnlyHint`, so Claude Code may run calls in parallel), returns structured output with an
//! output schema, and reports failures as tool errors (`isError`) that Claude can act on.

use std::{
    borrow::Cow,
    collections::HashMap,
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, anyhow};
use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::{tool::IntoCallToolResult, wrapper::Parameters},
    model::{
        CallToolResponse, CallToolResult, ContentBlock, Implementation, ServerCapabilities,
        ServerConfig,
    },
    tool, tool_handler, tool_router,
    transport::stdio,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    history,
    inventory::{self, Extractors},
    render::{self, Ctx},
    repo::Repo,
    store::Store,
};

/// Default `max_chars` for `repo_map` over MCP (keeps structured JSON compact and prevents bloat).
const MCP_REPO_MAP_DEFAULT_MAX_CHARS: usize = 10_000;
/// Default `limit` for `repo_map` over MCP when the caller omits `limit`.
const MCP_REPO_MAP_DEFAULT_LIMIT: usize = 15;
/// Default `max_chars` for non-map MCP tools (enough for full impact/symbols without bloat).
const MCP_DEFAULT_MAX_CHARS: usize = 16_000;
/// Upper bound on caller-supplied `max_chars` over MCP so one tool call cannot flood context.
const MCP_MAX_CHARS_CAP: usize = 25_000;
/// Upper bound on `result.content[0].text` so MCP hosts with ~10 KB inline limits never spill
/// responses to disk and force an extra `read_file` turn.
const MCP_INLINE_TEXT_LIMIT: usize = 9_500;

/// MCP tool result wrapper: advertises `outputSchema` via `JsonSchema` and populates
/// `structuredContent` with the exact typed JSON object, while emitting token-dense `Display`
/// text in `content[0].text` capped under `MCP_INLINE_TEXT_LIMIT` to prevent host file-spillover.
struct McpOut<T>(T);

impl<T: JsonSchema> JsonSchema for McpOut<T> {
    fn schema_name() -> Cow<'static, str> {
        T::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        T::json_schema(generator)
    }
}

fn cap_inline_text(text: String, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text;
    }
    let footer = "\n...(inline output capped at 9500 chars; narrow with focus/path_prefix/limit)";
    let budget = limit.saturating_sub(footer.chars().count());
    let mut out = String::new();
    let mut used = 0usize;
    for line in text.lines() {
        let len = line.chars().count();
        let extra = if out.is_empty() { len } else { len + 1 };
        if used + extra > budget {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
        used += extra;
    }
    out.push_str(footer);
    out
}

impl<T: Serialize + JsonSchema + fmt::Display + 'static> IntoCallToolResult for McpOut<T> {
    fn into_call_tool_result(self) -> std::result::Result<CallToolResponse, rmcp::ErrorData> {
        let text = cap_inline_text(self.0.to_string(), MCP_INLINE_TEXT_LIMIT);
        let value = serde_json::to_value(self.0).map_err(|e| {
            rmcp::ErrorData::internal_error(
                format!("Failed to serialize structured content: {e}"),
                None,
            )
        })?;
        let mut res = CallToolResult::structured(value);
        res.content = vec![ContentBlock::text(text)];
        Ok(res.into())
    }
}

const INSTRUCTIONS: &str = "\
ast-codemap indexes a git work tree — AST symbols, skeletons, and imports for TypeScript, JavaScript, Rust, Python, Go, and SQL, \
plus metadata, CODEOWNERS, and commit history for every non-ignored file (including docs, glossaries, schemas, and configs). \
Use it to answer structural questions in one call: repo_map (pass focus to filter to a directory/files and limit for top-N hubs; \
each file already includes PageRank, direct/transitive dependent counts, and exported skeletons), file_context (imports, direct and \
transitive dependents, tests, owners, co-changes, and symbols), impact (exact total_dependents, direct_dependents, depth-grouped \
dependents, tests, and reviewers), symbol_search (pure AST definitions excluding imports and CommonJS require bindings; supports \
kind, path_prefix, exported_only, limit), ownership, diagnostics, and project_info. For symbol references, call hierarchy, types, \
and type errors, use the LSP tool instead. Pass `repo` explicitly when running as a global plugin across workspaces; omit `max_chars` \
on first call so responses stay compact and inline without file spillover.";

/// Per-repository sync locks: index sync and history sync are decoupled so read-only structural
/// tools never wait behind a cold-start git history walk.
struct RepoLocks {
    index: Mutex<()>,
    history: Mutex<()>,
}

#[derive(Clone)]
pub struct CodeMap {
    default_root: Option<PathBuf>,
    extractors: Arc<Extractors>,
    locks: Arc<Mutex<HashMap<PathBuf, Arc<RepoLocks>>>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RepoMapArgs {
    /// Paths (files or directories) to center ranking on and filter results to; empty ranks the whole repository.
    #[serde(default)]
    pub focus: Vec<String>,
    /// Maximum number of ranked files to return (default 15 over MCP).
    pub limit: Option<usize>,
    /// Any path inside the target git repository.
    pub repo: Option<String>,
    /// Upper bound on structured result size in characters (default 10000; omit unless truncated).
    pub max_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PathArgs {
    /// File path, relative to the repository root or absolute.
    pub path: String,
    pub repo: Option<String>,
    /// Upper bound on structured result size in characters (default 16000; omit unless truncated).
    pub max_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SymbolArgs {
    /// Substring of the definition name (case-insensitive).
    pub query: String,
    /// Only definitions of this kind (function, method, class, struct, enum, trait, interface, type, const, static, variable, module, macro, table, view, materialized_view, procedure, trigger, index, sequence, schema, policy).
    pub kind: Option<String>,
    /// Only definitions in files under this directory (relative to the repository root).
    pub path_prefix: Option<String>,
    /// Only exported / public definitions.
    #[serde(default)]
    pub exported_only: bool,
    pub limit: Option<usize>,
    pub repo: Option<String>,
    /// Upper bound on structured result size in characters (default 16000; omit unless truncated).
    pub max_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ImpactArgs {
    /// Changed files; empty means the work tree's uncommitted changes (plus `base` changes).
    #[serde(default)]
    pub paths: Vec<String>,
    /// Also include changes between the merge base of this revision and HEAD (e.g. `main`).
    pub base: Option<String>,
    pub repo: Option<String>,
    /// Upper bound on structured result size in characters (default 16000; omit unless truncated).
    pub max_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PrefixArgs {
    /// Only files under this directory (relative to the repository root).
    pub path_prefix: Option<String>,
    pub repo: Option<String>,
    /// Upper bound on structured result size in characters (default 16000; omit unless truncated).
    pub max_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RepoArgs {
    pub repo: Option<String>,
    /// Upper bound on structured result size in characters (default 16000; omit unless truncated).
    pub max_chars: Option<usize>,
}

#[derive(Clone, Copy)]
enum Needs {
    Index,
    IndexAndHistory,
}

impl CodeMap {
    pub fn new(default_root: Option<PathBuf>) -> Result<CodeMap> {
        Ok(CodeMap {
            default_root,
            extractors: Arc::new(Extractors::new()?),
            locks: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn repo_locks(&self, root: &Path) -> Result<Arc<RepoLocks>> {
        let mut map = self
            .locks
            .lock()
            .map_err(|_| anyhow!("repository lock table poisoned"))?;
        Ok(Arc::clone(map.entry(root.to_path_buf()).or_insert_with(
            || {
                Arc::new(RepoLocks {
                    index: Mutex::new(()),
                    history: Mutex::new(()),
                })
            },
        )))
    }

    async fn run<T: Send + 'static>(
        &self,
        repo: Option<String>,
        needs: Needs,
        f: impl FnOnce(&Ctx<'_>) -> Result<T> + Send + 'static,
    ) -> Result<McpOut<T>, String> {
        let start = match repo {
            Some(r) => {
                let p = PathBuf::from(r);
                if p.is_absolute() {
                    p
                } else if let Some(root) = &self.default_root {
                    root.join(p)
                } else {
                    return Err(
                        "relative `repo` path requires a project working directory; pass an absolute path in `repo` or set CODEMAP_PROJECT_DIR"
                            .into(),
                    );
                }
            }
            None => match &self.default_root {
                Some(root) => root.clone(),
                None => {
                    return Err(
                        "no target repository specified: pass the workspace path in the `repo` argument (for example `\"/path/to/repo\"`), or set CODEMAP_PROJECT_DIR"
                            .into(),
                    );
                }
            },
        };
        let extractors = Arc::clone(&self.extractors);
        let server = self.clone();
        let task = tokio::task::spawn_blocking(move || -> Result<T> {
            let repo = Repo::discover(&start)?
                .ok_or_else(|| anyhow!("{} is not inside a git work tree", start.display()))?;
            let repo_locks = server.repo_locks(&repo.root)?;
            let mut store = Store::open(&repo.db_path)?;
            {
                let _guard = repo_locks
                    .index
                    .lock()
                    .map_err(|_| anyhow!("a previous sync panicked"))?;
                inventory::sync(&repo, &mut store, &extractors)?;
            }
            if matches!(needs, Needs::IndexAndHistory) {
                let _guard = repo_locks
                    .history
                    .lock()
                    .map_err(|_| anyhow!("a previous history update panicked"))?;
                history::update(&repo, &mut store)?;
            }
            f(&Ctx {
                repo: &repo,
                store: &store,
            })
        });
        match task.await {
            Ok(Ok(v)) => Ok(McpOut(v)),
            Ok(Err(e)) => Err(format!("{e:#}")),
            Err(e) => Err(format!("codemap task failed: {e}")),
        }
    }
}

fn mcp_budget(requested: Option<usize>, default: usize) -> Option<usize> {
    Some(requested.unwrap_or(default).min(MCP_MAX_CHARS_CAP))
}

#[tool_router]
impl CodeMap {
    #[tool(
        description = "Files ranked by weighted importance in the import graph (PageRank, filtered to `focus` when given), each with direct/transitive dependent counts and a bounded declaration skeleton, plus scoped entry points and counts of import cycles, boundary violations, unresolved imports, and unparsed files.",
        annotations(read_only_hint = true, open_world_hint = false),
        output_schema = rmcp::handler::server::tool::schema_for_output::<render::RepoMap>()
    )]
    async fn repo_map(
        &self,
        Parameters(a): Parameters<RepoMapArgs>,
    ) -> Result<McpOut<render::RepoMap>, String> {
        let limit = Some(a.limit.unwrap_or(MCP_REPO_MAP_DEFAULT_LIMIT));
        let max_chars = mcp_budget(a.max_chars, MCP_REPO_MAP_DEFAULT_MAX_CHARS);
        self.run(a.repo, Needs::Index, move |c| {
            render::repo_map(c, &a.focus, limit, max_chars)
        })
        .await
    }

    #[tool(
        description = "One file's imports, external packages, unresolved imports, direct and transitive dependents, related tests, CODEOWNERS owners, main developer by commits, files that change in the same commits, and its definitions. Works on any non-ignored work-tree file (code, SQL, docs/glossaries, schemas, configs).",
        annotations(read_only_hint = true, open_world_hint = false),
        output_schema = rmcp::handler::server::tool::schema_for_output::<render::FileContext>()
    )]
    async fn file_context(
        &self,
        Parameters(a): Parameters<PathArgs>,
    ) -> Result<McpOut<render::FileContext>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, Needs::IndexAndHistory, move |c| {
            render::file_context(c, &a.path, max_chars)
        })
        .await
    }

    #[tool(
        description = "Pure AST definitions (functions, methods, classes, structs, enums, traits, interfaces, types, variables, SQL tables/views — excluding ESM imports and CommonJS require bindings) whose name contains `query`, with file, line, and compact signature. Supports `kind`, `path_prefix`, `exported_only`, and `limit`. For references to a symbol, use the LSP tool.",
        annotations(read_only_hint = true, open_world_hint = false),
        output_schema = rmcp::handler::server::tool::schema_for_output::<render::SymbolHits>()
    )]
    async fn symbol_search(
        &self,
        Parameters(a): Parameters<SymbolArgs>,
    ) -> Result<McpOut<render::SymbolHits>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, Needs::Index, move |c| {
            render::symbol_search(
                c,
                &a.query,
                a.kind.as_deref(),
                a.path_prefix.as_deref(),
                a.exported_only,
                a.limit,
                max_chars,
            )
        })
        .await
    }

    #[tool(
        description = "What a change affects: exact total and direct dependent counts, depth-grouped files that depend on the changed files at any depth, all covering test suites, and CODEOWNERS reviewers. Defaults to uncommitted changes; `base` adds changes since the merge base with that revision.",
        annotations(read_only_hint = true, open_world_hint = false),
        output_schema = rmcp::handler::server::tool::schema_for_output::<render::Impact>()
    )]
    async fn impact(
        &self,
        Parameters(a): Parameters<ImpactArgs>,
    ) -> Result<McpOut<render::Impact>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, Needs::Index, move |c| {
            render::impact(c, &a.paths, a.base.as_deref(), max_chars)
        })
        .await
    }

    #[tool(
        description = "Ownership and change history across all non-ignored work-tree files (code, SQL, docs/glossaries, configs): files by commit count (hotspots) with CODEOWNERS owners and main developer, and logically coupled file pairs (code-maat coupling).",
        annotations(read_only_hint = true, open_world_hint = false),
        output_schema = rmcp::handler::server::tool::schema_for_output::<render::Ownership>()
    )]
    async fn ownership(
        &self,
        Parameters(a): Parameters<PrefixArgs>,
    ) -> Result<McpOut<render::Ownership>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, Needs::IndexAndHistory, move |c| {
            render::ownership(c, a.path_prefix.as_deref(), max_chars)
        })
        .await
    }

    #[tool(
        description = "Repository-level problems: load-time import cycles, .codemap.toml boundary-rule violations, internal imports that do not resolve, unparsed source files, CODEOWNERS syntax errors, and index limitations. Type and syntax errors come from the LSP tool.",
        annotations(read_only_hint = true, open_world_hint = false),
        output_schema = rmcp::handler::server::tool::schema_for_output::<render::Diagnostics>()
    )]
    async fn diagnostics(
        &self,
        Parameters(a): Parameters<PrefixArgs>,
    ) -> Result<McpOut<render::Diagnostics>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, Needs::Index, move |c| {
            render::diagnostics(c, a.path_prefix.as_deref(), max_chars)
        })
        .await
    }

    #[tool(
        description = "Branch, HEAD, changed files, file counts per parsed language plus non-code tracked files, and every manifest (package.json, Cargo.toml, pyproject.toml, go.mod, go.work) with its runner, scripts, entry points, and workspace members.",
        annotations(read_only_hint = true, open_world_hint = false),
        output_schema = rmcp::handler::server::tool::schema_for_output::<render::ProjectInfo>()
    )]
    async fn project_info(
        &self,
        Parameters(a): Parameters<RepoArgs>,
    ) -> Result<McpOut<render::ProjectInfo>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, Needs::Index, move |c| {
            render::project_info(c, max_chars)
        })
        .await
    }
}

#[tool_handler]
impl ServerHandler for CodeMap {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "ast-codemap",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(INSTRUCTIONS.to_string())
    }
}

fn resolve_default_root() -> Result<Option<PathBuf>> {
    for var in [
        "CODEMAP_PROJECT_DIR",
        "CLAUDE_PROJECT_DIR",
        "CODEX_PROJECT_DIR",
    ] {
        if let Some(d) = std::env::var_os(var)
            && !d.is_empty()
        {
            return Ok(Some(PathBuf::from(d)));
        }
    }
    let cwd = std::env::current_dir().context("reading the working directory")?;
    if let Some(plugin_root) = std::env::var_os("PLUGIN_ROOT")
        && !plugin_root.is_empty()
    {
        let plugin_path = PathBuf::from(plugin_root);
        let cwd_canon = dunce::canonicalize(&cwd).unwrap_or_else(|_| cwd.clone());
        let plugin_canon =
            dunce::canonicalize(&plugin_path).unwrap_or_else(|_| plugin_path.clone());
        if cwd_canon == plugin_canon {
            return Ok(None);
        }
    }
    Ok(Some(cwd))
}

/// Serve MCP over stdio until the client disconnects. The default repository comes from
/// `CODEMAP_PROJECT_DIR`, `CLAUDE_PROJECT_DIR`, or `CODEX_PROJECT_DIR`, else the working
/// directory (unless the server was launched inside `PLUGIN_ROOT`, in which case callers pass
/// the workspace path in `repo`).
pub fn serve() -> Result<()> {
    let root = resolve_default_root()?;
    let server = CodeMap::new(root)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let service = server
            .serve(stdio())
            .await
            .context("starting the MCP server")?;
        service.waiting().await.context("serving MCP")?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions_fit_claude_code_limit() {
        assert!(INSTRUCTIONS.len() < 4096, "{}", INSTRUCTIONS.len());
    }
}
