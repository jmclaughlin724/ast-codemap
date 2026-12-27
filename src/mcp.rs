use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, anyhow};
use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::wrapper::{Json, Parameters},
    model::{Implementation, JsonObject, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
    transport::stdio,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    facts::SymbolKind,
    history, hooks,
    inventory::Indexer,
    render::{self, Ctx},
    repo::{Repo, portable_schema_settings},
};

pub const MCP_REPO_MAP_DEFAULT_MAX_CHARS: usize = 10_000;
const MCP_REPO_MAP_DEFAULT_LIMIT: usize = 15;
pub const MCP_DEFAULT_MAX_CHARS: usize = 16_000;
pub const MCP_MAX_CHARS_CAP: usize = 25_000;

const INSTRUCTIONS: &str = "\
ast-codemap indexes a configured Git or non-Git work tree using deterministic Oxc/tree-sitter AST parsing and oxc_resolver module resolution \
(TypeScript, JavaScript, Rust, Python, Go), plus metadata, CODEOWNERS, and commit history for every non-ignored file \
(including SQL, docs, glossaries, schemas, and configs). Its SQLite index syncs automatically before every tool call; \
check coverage_complete and index_notes before drawing conclusions. truncated describes this page only. \
Repeat the same query with cursor=next_cursor until null. Restart stale cursors. Use the CLI with a larger \
--max-chars for an oversized row. For setup use codemap init --local privately or codemap init for shared policy. \
Choose the query by task: repo_map (pass \
focus to filter to a directory/files and limit for top-N hubs; each file already includes PageRank, exact direct \
importers, transitive dependents, and exported skeletons — no follow-up file_context or read_file loop needed), \
file_context (imports, direct and transitive dependents, tests, owners, co-changes, and symbols), impact (indexed \
dependents by depth, tests and CODEOWNERS reviewers; require selection_complete=true and no changed_not_indexed \
in addition to coverage_complete. Missing selection status means unknown. Check non-import consumers before removal), \
symbol_search (pure AST declarations — top-level classes, interfaces, types, enums, namespaces, functions, variables, \
and methods of top-level classes, excluding ESM imports, CommonJS require bindings, and call sites; case-insensitive \
substring query with optional kind, path_prefix, exported_only, limit), ownership, diagnostics, project_info, and \
check_edits (multi-file pre-write validation emitting LSP Diagnostics with canonical owners). For \
symbol references, call hierarchy, types, and type errors, use the LSP tool instead. Pass `repo` explicitly when \
running as a global plugin across workspaces; omit `max_chars` on first call so responses stay compact and inline \
without file spillover.";

type HistoryLocks = HashMap<PathBuf, Arc<Mutex<()>>>;

#[derive(Clone)]
pub struct CodeMap {
    default_root: Option<PathBuf>,
    indexer: Arc<Indexer>,
    history: Arc<Mutex<HistoryLocks>>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RepoMapArgs {
    #[schemars(
        description = "Paths (files or directories) to center ranking on and filter results to; empty ranks the whole repository."
    )]
    #[serde(default)]
    pub focus: Vec<String>,
    #[schemars(description = "Maximum number of ranked files to return (default 15 over MCP).")]
    pub limit: Option<usize>,
    #[schemars(description = "Any path inside the target configured work tree.")]
    pub repo: Option<String>,
    #[schemars(
        description = "Character budget for pages including metadata. Check required_max_chars if a row cannot fit (default 10000; omit unless truncated)."
    )]
    pub max_chars: Option<usize>,
    #[schemars(
        description = "Opaque next_cursor from the same query. Restart if the index changed."
    )]
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct PathArgs {
    #[schemars(description = "File path, relative to the repository root or absolute.")]
    pub path: String,
    pub repo: Option<String>,
    #[schemars(
        description = "Character budget for pages including metadata. Check required_max_chars if a row cannot fit (default 16000; omit unless truncated)."
    )]
    pub max_chars: Option<usize>,
    #[schemars(
        description = "Opaque next_cursor from the same query. Restart if the index changed."
    )]
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SymbolArgs {
    #[schemars(description = "Substring of the definition name (case-insensitive).")]
    pub query: String,
    #[schemars(description = "Only definitions of this kind.")]
    pub kind: Option<SymbolKind>,
    #[schemars(
        description = "Only definitions in files under this directory (relative to the repository root)."
    )]
    pub path_prefix: Option<String>,
    #[schemars(description = "Only exported / public definitions.")]
    #[serde(default)]
    pub exported_only: bool,
    pub limit: Option<usize>,
    pub repo: Option<String>,
    #[schemars(
        description = "Character budget for pages including metadata. Check required_max_chars if a row cannot fit (default 16000; omit unless truncated)."
    )]
    pub max_chars: Option<usize>,
    #[schemars(
        description = "Opaque next_cursor from the same query. Restart if the index changed."
    )]
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ImpactArgs {
    #[schemars(
        description = "Files or directories (indexed descendants). Empty selects uncommitted changes plus `base`. Check selection_complete before interpreting dependent counts."
    )]
    #[serde(default)]
    pub paths: Vec<String>,
    #[schemars(
        description = "Also include changes between the merge base of this revision and HEAD (e.g. `main`)."
    )]
    pub base: Option<String>,
    pub repo: Option<String>,
    #[schemars(
        description = "Character budget for pages including metadata. Check required_max_chars if a row cannot fit (default 16000; omit unless truncated)."
    )]
    pub max_chars: Option<usize>,
    #[schemars(
        description = "Opaque next_cursor from the same query. Restart if the index changed."
    )]
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct PrefixArgs {
    #[schemars(description = "Only files under this directory (relative to the repository root).")]
    pub path_prefix: Option<String>,
    pub repo: Option<String>,
    #[schemars(
        description = "Character budget for pages including metadata. Check required_max_chars if a row cannot fit (default 16000; omit unless truncated)."
    )]
    pub max_chars: Option<usize>,
    #[schemars(
        description = "Opaque next_cursor from the same query. Restart if the index changed."
    )]
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RepoArgs {
    pub repo: Option<String>,
    #[schemars(
        description = "Character budget for pages including metadata. Check required_max_chars if a row cannot fit (default 16000; omit unless truncated)."
    )]
    pub max_chars: Option<usize>,
    #[schemars(
        description = "Opaque next_cursor from the same query. Restart if the index changed."
    )]
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckEditsArgs {
    #[schemars(
        description = "One overlay. Each path requires content (string to write, empty string for an empty file, null to delete). Include all caller updates."
    )]
    #[serde(default)]
    pub proposed_files: Vec<hooks::policy::ProposedFileArg>,
    #[schemars(
        description = "Working-tree paths to validate when `proposed_files` is empty; empty validates all uncommitted changes."
    )]
    #[serde(default)]
    pub paths: Vec<String>,
    #[schemars(
        description = "Immutable git revision to compare the candidate work tree against instead of only uncommitted changes."
    )]
    #[serde(default)]
    pub base: Option<String>,
    #[schemars(description = "Any path inside the target configured work tree.")]
    pub repo: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum HookPayloadInput {
    Object(JsonObject),
    JsonString(String),
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct HookEvaluateArgs {
    #[schemars(
        description = "Agent harness wire format (`claude`, `codex`, `antigravity`, or `hermes`)."
    )]
    pub agent: hooks::HookAgent,
    #[schemars(description = "Hook lifecycle action to evaluate.")]
    pub action: hooks::Action,
    #[schemars(
        description = "Hook event JSON payload as an object or JSON-encoded string; omitted keys fall back to additional top-level fields."
    )]
    #[serde(default)]
    pub payload: Option<HookPayloadInput>,
    #[serde(flatten)]
    pub extra: JsonObject,
}

fn normalize_hook_field(key: &str, value: serde_json::Value) -> Result<serde_json::Value> {
    match value {
        serde_json::Value::String(s) => {
            if matches!(key, "tool_input" | "tool_calls" | "args" | "toolCall")
                && (s.starts_with('{') || s.starts_with('['))
            {
                return serde_json::from_str::<serde_json::Value>(&s)
                    .with_context(|| format!("parsing stringified JSON in hook field {key:?}"));
            }
            if matches!(key, "review_only" | "tool_target_is_remote") {
                if s == "true" {
                    return Ok(serde_json::Value::Bool(true));
                }
                if s == "false" {
                    return Ok(serde_json::Value::Bool(false));
                }
            }
            Ok(serde_json::Value::String(s))
        }
        other => Ok(other),
    }
}

fn normalize_hook_object(map: JsonObject) -> Result<JsonObject> {
    let mut normalized = JsonObject::with_capacity(map.len());
    for (k, v) in map {
        let nv = normalize_hook_field(&k, v)?;
        normalized.insert(k, nv);
    }
    Ok(normalized)
}

fn serialize_hook_payload(args: HookEvaluateArgs) -> Result<String> {
    match args.payload {
        Some(HookPayloadInput::JsonString(raw)) => Ok(raw),
        Some(HookPayloadInput::Object(map)) => {
            let normalized = normalize_hook_object(map)?;
            Ok(serde_json::to_string(&normalized)?)
        }
        None => {
            let normalized = normalize_hook_object(args.extra)?;
            Ok(serde_json::to_string(&normalized)?)
        }
    }
}

#[derive(Clone, Copy)]
enum Needs {
    Index,
    IndexAndHistory,
}

impl CodeMap {
    pub fn list_tools() -> Vec<rmcp::model::Tool> {
        Self::tool_router().list_all()
    }

    pub fn new(default_root: Option<PathBuf>) -> Result<CodeMap> {
        Ok(CodeMap {
            default_root,
            indexer: Arc::new(Indexer::new()?),
            history: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn history_lock(&self, root: &Path) -> Result<Arc<Mutex<()>>> {
        let mut map = self
            .history
            .lock()
            .map_err(|_| anyhow!("history lock table poisoned"))?;
        Ok(Arc::clone(map.entry(root.to_path_buf()).or_default()))
    }

    async fn run<T: Send + 'static>(
        &self,
        repo: Option<String>,
        cursor: Option<String>,
        needs: Needs,
        f: impl FnOnce(&Ctx<'_>) -> Result<T> + Send + 'static,
    ) -> Result<Json<T>, String> {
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
        let server = self.clone();
        let task = tokio::task::spawn_blocking(move || -> Result<T> {
            let mut repo = Repo::require(&start)?;
            repo.query_cursor = cursor;
            let mut store = server.indexer.synced_store(&repo)?;
            if matches!(needs, Needs::IndexAndHistory) {
                let history = server.history_lock(&repo.root)?;
                let _guard = history
                    .lock()
                    .map_err(|_| anyhow!("a previous history update panicked"))?;
                history::update(&repo, &mut store)?;
            }
            let _snapshot = store.conn().unchecked_transaction()?;
            f(&Ctx {
                repo: &repo,
                store: &store,
            })
        });
        match task.await {
            Ok(Ok(v)) => Ok(Json(v)),
            Ok(Err(e)) => Err(format!("{e:#}")),
            Err(e) => Err(format!("codemap task failed: {e}")),
        }
    }
}

fn mcp_budget(requested: Option<usize>, default: usize) -> Option<usize> {
    Some(requested.unwrap_or(default).min(MCP_MAX_CHARS_CAP))
}

fn portable_mcp_schema<T: JsonSchema>(
    settings: schemars::generate::SchemaSettings,
) -> Arc<JsonObject> {
    let mut schema = settings.into_generator().into_root_schema_for::<T>();
    {
        let obj = schema.ensure_object();
        obj.remove("title");
        obj.remove("description");
    }
    match serde_json::to_value(&schema) {
        Ok(serde_json::Value::Object(map)) => Arc::new(map),
        _ => Arc::new(std::mem::take(schema.ensure_object())),
    }
}

pub fn portable_input_schema<T: JsonSchema>() -> Arc<JsonObject> {
    portable_mcp_schema::<T>(portable_schema_settings())
}

pub fn portable_output_schema<T: JsonSchema>() -> Arc<JsonObject> {
    portable_mcp_schema::<T>(portable_schema_settings().for_serialize())
}

#[tool_router]
impl CodeMap {
    #[tool(
        description = "Files ranked by weighted importance in the import graph (PageRank, filtered to `focus` when given), each with direct/transitive dependent counts and a bounded declaration skeleton, plus scoped entry points and counts of import cycles, boundary violations, unresolved imports, and unparsed files.",
        annotations(read_only_hint = true, open_world_hint = false),
        input_schema = portable_input_schema::<RepoMapArgs>(),
        output_schema = portable_output_schema::<render::RepoMap>()
    )]
    async fn repo_map(
        &self,
        Parameters(a): Parameters<RepoMapArgs>,
    ) -> Result<Json<render::RepoMap>, String> {
        let limit = Some(a.limit.unwrap_or(MCP_REPO_MAP_DEFAULT_LIMIT));
        let max_chars = mcp_budget(a.max_chars, MCP_REPO_MAP_DEFAULT_MAX_CHARS);
        self.run(a.repo, a.cursor, Needs::Index, move |c| {
            render::repo_map(c, &a.focus, limit, max_chars)
        })
        .await
    }

    #[tool(
        description = "One file's imports, external packages, unresolved imports, direct and transitive dependents, related tests, CODEOWNERS owners, main developer by commits, files that change in the same commits, and its definitions. Works on any non-ignored work-tree file (code, SQL, docs/glossaries, schemas, configs).",
        annotations(read_only_hint = true, open_world_hint = false),
        input_schema = portable_input_schema::<PathArgs>(),
        output_schema = portable_output_schema::<render::FileContext>()
    )]
    async fn file_context(
        &self,
        Parameters(a): Parameters<PathArgs>,
    ) -> Result<Json<render::FileContext>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, a.cursor, Needs::IndexAndHistory, move |c| {
            render::file_context(c, &a.path, max_chars)
        })
        .await
    }

    #[tool(
        description = "Pure AST declarations across all parsed files (top-level functions, classes, structs, enums, traits, interfaces, types, namespaces, variables, and methods of top-level classes — excluding ESM imports, CommonJS require bindings, and call sites) whose name contains `query` (case-insensitive), with file, line, and compact signature. Check coverage_complete and follow next_cursor for more hits. Supports `kind`, `path_prefix`, `exported_only`, and `limit`. For references to a symbol, use the LSP tool.",
        annotations(read_only_hint = true, open_world_hint = false),
        input_schema = portable_input_schema::<SymbolArgs>(),
        output_schema = portable_output_schema::<render::SymbolHits>()
    )]
    async fn symbol_search(
        &self,
        Parameters(a): Parameters<SymbolArgs>,
    ) -> Result<Json<render::SymbolHits>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, a.cursor, Needs::Index, move |c| {
            render::symbol_search(
                c,
                &a.query,
                a.kind,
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
        input_schema = portable_input_schema::<ImpactArgs>(),
        output_schema = portable_output_schema::<render::Impact>()
    )]
    async fn impact(
        &self,
        Parameters(a): Parameters<ImpactArgs>,
    ) -> Result<Json<render::Impact>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, a.cursor, Needs::Index, move |c| {
            render::impact(c, &a.paths, a.base.as_deref(), max_chars)
        })
        .await
    }

    #[tool(
        description = "Ownership and change history across all non-ignored work-tree files (code, SQL, docs/glossaries, configs): files by commit count (hotspots) with CODEOWNERS owners and main developer, and logically coupled file pairs (code-maat coupling).",
        annotations(read_only_hint = true, open_world_hint = false),
        input_schema = portable_input_schema::<PrefixArgs>(),
        output_schema = portable_output_schema::<render::Ownership>()
    )]
    async fn ownership(
        &self,
        Parameters(a): Parameters<PrefixArgs>,
    ) -> Result<Json<render::Ownership>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, a.cursor, Needs::IndexAndHistory, move |c| {
            render::ownership(c, a.path_prefix.as_deref(), max_chars)
        })
        .await
    }

    #[tool(
        description = "Repository-level problems: load-time import cycles (`import_cycles`), .codemap.toml boundary-rule violations (`boundary_violations`), internal imports that do not resolve (`unresolved_imports`), unparsed source files (`unparsed_files`), recovered syntax errors (`parse_errors`), CODEOWNERS syntax errors (`codeowners_errors`), re-exports and glob imports (`indirections`), imports of a name from a module that does not declare it (`indirect_imports`), JS/TS pass-through wrappers (`pass_through_wrappers`), and index limitations (`index_notes`). Inspect coverage_complete, unparsed_count, parse_error_count and index_notes independently of truncation. Use totals, omitted, next_cursor and required_max_chars to retrieve remaining items.",
        annotations(read_only_hint = true, open_world_hint = false),
        input_schema = portable_input_schema::<PrefixArgs>(),
        output_schema = portable_output_schema::<render::Diagnostics>()
    )]
    async fn diagnostics(
        &self,
        Parameters(a): Parameters<PrefixArgs>,
    ) -> Result<Json<render::Diagnostics>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, a.cursor, Needs::Index, move |c| {
            render::diagnostics(c, None, a.path_prefix.as_deref(), max_chars)
        })
        .await
    }

    #[tool(
        description = "Effective config_path, readiness_reason, branch, HEAD, changed files, file counts per parsed language plus non-code tracked files, and every manifest (package.json, Cargo.toml, pyproject.toml, go.mod, go.work) with its runner, scripts, entry points, and workspace members.",
        annotations(read_only_hint = true, open_world_hint = false),
        input_schema = portable_input_schema::<RepoArgs>(),
        output_schema = portable_output_schema::<render::ProjectInfo>()
    )]
    async fn project_info(
        &self,
        Parameters(a): Parameters<RepoArgs>,
    ) -> Result<Json<render::ProjectInfo>, String> {
        let max_chars = mcp_budget(a.max_chars, MCP_DEFAULT_MAX_CHARS);
        self.run(a.repo, a.cursor, Needs::Index, move |c| {
            render::project_info(c, max_chars)
        })
        .await
    }

    #[tool(
        description = "Check a proposal (null content deletes a path) or working-tree changes. Inspect ok and diagnostics even on transport success. Check for parse errors, boundary violations, newly closed load-time import cycles, unresolved imports, duplicate exported symbols, normalized body clones, single-owner rules, re-exports and glob imports in TypeScript, JavaScript, Rust, Python and Go, imports through a module that does not declare the name in TypeScript, JavaScript, Rust and Python, and exported pass-through wrappers in JS/TS files, returning standard LSP Diagnostic objects with relatedInformation pointing to canonical owners.",
        annotations(read_only_hint = true, open_world_hint = false),
        input_schema = portable_input_schema::<CheckEditsArgs>(),
        output_schema = portable_output_schema::<hooks::policy::CheckReport>()
    )]
    async fn check_edits(
        &self,
        Parameters(a): Parameters<CheckEditsArgs>,
    ) -> Result<Json<hooks::policy::CheckReport>, String> {
        let start = match a.repo {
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
                        "no target repository specified: pass the workspace path in the `repo` argument, or set CODEMAP_PROJECT_DIR"
                            .into(),
                    );
                }
            },
        };
        let server = self.clone();
        let task = tokio::task::spawn_blocking(move || -> Result<hooks::policy::CheckReport> {
            let repo = Repo::require(&start)?;
            let store = server.indexer.synced_store(&repo)?;
            let _snapshot = store.conn().unchecked_transaction()?;
            hooks::policy::check_edits_report(
                &repo,
                &store,
                server.indexer.extractors(),
                a.proposed_files,
                &a.paths,
                a.base.as_deref(),
            )
        });
        match task.await {
            Ok(Ok(v)) => Ok(Json(v)),
            Ok(Err(e)) => Err(format!("{e:#}")),
            Err(e) => Err(format!("codemap check_edits failed: {e}")),
        }
    }

    #[tool(
        description = "Evaluate a lifecycle event. May replace or clear durable finding receipts and change later delivery. Runs inside the resident MCP server using cached AST/tree-sitter extractors, returning the exact harness hook JSON object (or `{}` when no directive applies).",
        annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = false, open_world_hint = false),
        input_schema = portable_input_schema::<HookEvaluateArgs>(),
        output_schema = portable_output_schema::<JsonObject>()
    )]
    async fn hook_evaluate(
        &self,
        Parameters(a): Parameters<HookEvaluateArgs>,
    ) -> Result<Json<JsonObject>, String> {
        let server = self.clone();
        let task = tokio::task::spawn_blocking(move || -> Result<JsonObject> {
            let agent = a.agent;
            let action = a.action;
            let raw = serialize_hook_payload(a)?;
            let out =
                hooks::run_raw_with_extractors(agent, action, &raw, server.indexer.extractors())?;
            let trimmed = out.trim();
            if trimmed.is_empty() {
                return Ok(JsonObject::new());
            }
            let obj: JsonObject =
                serde_json::from_str(trimmed).context("parsing hook_evaluate JSON output")?;
            Ok(obj)
        });
        match task.await {
            Ok(Ok(v)) => Ok(Json(v)),
            Ok(Err(e)) => Err(format!("{e:#}")),
            Err(e) => Err(format!("codemap hook_evaluate failed: {e}")),
        }
    }
}

#[tool_handler]
impl ServerHandler for CodeMap {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(
                Implementation::new("ast-codemap", env!("CARGO_PKG_VERSION"))
                    .with_title("ast-codemap")
                    .with_description(env!("CARGO_PKG_DESCRIPTION"))
                    .with_website_url(env!("CARGO_PKG_HOMEPAGE")),
            )
            .with_instructions(INSTRUCTIONS.to_string())
    }
}

fn resolve_default_root() -> Result<Option<PathBuf>> {
    for var in ["CODEMAP_PROJECT_DIR", "CLAUDE_PROJECT_DIR"] {
        if let Some(d) = std::env::var_os(var)
            && !d.is_empty()
        {
            return Ok(Some(PathBuf::from(d)));
        }
    }
    let cwd = match std::env::current_dir() {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).context("reading the working directory"),
    };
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

pub fn serve() -> Result<()> {
    let root = resolve_default_root()?;
    crate::repo::anchor_server_cwd()?;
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
    use std::{
        collections::BTreeMap,
        io::ErrorKind,
        path::{Path, PathBuf},
    };

    use anyhow::{Context, Result, anyhow, bail};
    use serde::Deserialize;

    use super::{
        CodeMap, INSTRUCTIONS, MCP_DEFAULT_MAX_CHARS, MCP_MAX_CHARS_CAP,
        MCP_REPO_MAP_DEFAULT_MAX_CHARS,
    };

    #[derive(Deserialize)]
    struct ToolInputSchemaProps {
        #[serde(default)]
        properties: BTreeMap<String, serde_json::Value>,
    }

    fn thousands(n: usize) -> String {
        let s = n.to_string();
        let mut out = String::with_capacity(s.len() + s.len() / 3);
        for (i, ch) in s.chars().enumerate() {
            let remaining = s.len() - i;
            if i > 0 && remaining.is_multiple_of(3) {
                out.push(',');
            }
            out.push(ch);
        }
        out
    }

    fn render_md_table(headers: &[&str], rows: &[Vec<String>]) -> String {
        let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count().max(3)).collect();
        for row in rows {
            for (idx, cell) in row.iter().enumerate() {
                if let Some(w) = widths.get_mut(idx) {
                    *w = (*w).max(cell.chars().count());
                }
            }
        }
        let mut out = String::new();
        out.push('|');
        for (idx, header) in headers.iter().enumerate() {
            let w = widths.get(idx).copied().unwrap_or(3);
            let pad = w.saturating_sub(header.chars().count());
            out.push(' ');
            out.push_str(header);
            for _ in 0..pad {
                out.push(' ');
            }
            out.push_str(" |");
        }
        out.push('\n');
        out.push('|');
        for w in &widths {
            out.push(' ');
            for _ in 0..*w {
                out.push('-');
            }
            out.push_str(" |");
        }
        out.push('\n');
        for row in rows {
            out.push('|');
            for (idx, cell) in row.iter().enumerate() {
                let w = widths.get(idx).copied().unwrap_or(3);
                let pad = w.saturating_sub(cell.chars().count());
                out.push(' ');
                out.push_str(cell);
                for _ in 0..pad {
                    out.push(' ');
                }
                out.push_str(" |");
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn instructions_fit_claude_code_limit() -> Result<()> {
        if INSTRUCTIONS.len() >= 4096 {
            bail!("INSTRUCTIONS length {} >= 4096", INSTRUCTIONS.len());
        }
        Ok(())
    }

    #[test]
    fn docs_mcp_tools_reference_is_current() -> Result<()> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/_generated");
        let tools_dir = dir.join("tools");
        let mut expected: Vec<(PathBuf, String)> = Vec::new();
        let mut tool_rows: Vec<Vec<String>> = Vec::new();
        for tool in CodeMap::list_tools() {
            let name = tool.name.as_ref();
            expected.push((
                tools_dir.join(format!("{name}.input.schema.json")),
                serde_json::to_string_pretty(&tool.input_schema)? + "\n",
            ));
            let output_schema = tool
                .output_schema
                .as_ref()
                .ok_or_else(|| anyhow!("{name} missing outputSchema"))?;
            expected.push((
                tools_dir.join(format!("{name}.output.schema.json")),
                serde_json::to_string_pretty(output_schema)? + "\n",
            ));
            let desc = tool.description.as_deref().unwrap_or_default();
            expected.push((tools_dir.join(format!("_{name}.md")), format!("{desc}\n")));
            let schema_props: ToolInputSchemaProps =
                serde_json::from_value(serde_json::Value::Object((*tool.input_schema).clone()))?;
            let inputs = schema_props
                .properties
                .keys()
                .map(|k| format!("`{k}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let first_sentence = desc
                .split_once(". ")
                .map_or(desc.trim(), |(head, _)| head.trim());
            let summary = if first_sentence.ends_with('.') {
                first_sentence.to_string()
            } else {
                format!("{first_sentence}.")
            };
            tool_rows.push(vec![format!("[`{name}`](#{name})"), inputs, summary]);
        }
        expected.push((
            dir.join("_mcp_tools_summary.md"),
            render_md_table(&["Tool", "Inputs", "Summary"], &tool_rows),
        ));
        expected.push((
            dir.join("_max-chars.md"),
            format!(
                "`max_chars` defaults to {} characters for `repo_map` and {} for the other MCP tools, and the MCP server caps a caller's value at {}. CLI `--json` output defaults to {}.\n",
                thousands(MCP_REPO_MAP_DEFAULT_MAX_CHARS),
                thousands(MCP_DEFAULT_MAX_CHARS),
                thousands(MCP_MAX_CHARS_CAP),
                thousands(crate::render::DEFAULT_MAX_CHARS),
            ),
        ));

        let update = std::env::var_os("CODEMAP_UPDATE_DOCS").is_some();
        let mut stale = Vec::new();
        for (path, text) in &expected {
            let on_disk = match std::fs::read_to_string(path) {
                Ok(content) => Some(content),
                Err(err) if err.kind() == ErrorKind::NotFound => None,
                Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
            };
            let matches = match (
                on_disk.as_deref(),
                path.extension().and_then(|e| e.to_str()),
            ) {
                (Some(disk), Some("json")) => {
                    let a: serde_json::Value = serde_json::from_str(disk)?;
                    let b: serde_json::Value = serde_json::from_str(text)?;
                    a == b
                }
                (Some(disk), _) => disk == text.as_str(),
                (None, _) => false,
            };
            if !matches {
                if update {
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(path, text)?;
                } else {
                    stale.push(path.display().to_string());
                }
            }
        }
        for entry in std::fs::read_dir(&tools_dir)? {
            let path = entry?.path();
            if expected.iter().any(|(exp, _)| exp == &path) {
                continue;
            }
            if update {
                std::fs::remove_file(&path)?;
            } else {
                stale.push(path.display().to_string());
            }
        }
        if !stale.is_empty() {
            bail!("stale MCP tool docs (rerun with CODEMAP_UPDATE_DOCS=1): {stale:?}");
        }
        Ok(())
    }
}
