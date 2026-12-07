//! MCP stdio server (rmcp). Every tool is read-only from the client's point of view
//! (`readOnlyHint`, so Claude Code may run calls in parallel), returns structured output with an
//! output schema, and reports failures as tool errors (`isError`) that Claude can act on.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, anyhow};
use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::wrapper::{Json, Parameters},
    model::{Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
    transport::stdio,
};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    history,
    inventory::{self, Extractors},
    render::{self, Ctx},
    repo::Repo,
    store::Store,
};

const INSTRUCTIONS: &str = "\
codemap indexes a git work tree — AST symbols, skeletons, and imports for TypeScript, JavaScript, Rust, Python, Go, and SQL, \
plus metadata, CODEOWNERS, and commit history for every non-ignored file (including docs, glossaries, schemas, and configs). \
Use it for questions about structure and change risk: which files matter most (repo_map), what imports a file and what it \
imports, its tests, owners, and co-changing files (file_context, works on any non-ignored file), what a change affects and who reviews it (impact), \
CODEOWNERS and commit ownership and logically coupled files across all tracked files (ownership), import cycles, boundary-rule violations, broken \
internal imports, and unparsed files (diagnostics), and manifests, scripts, and entry points (project_info). symbol_search \
finds definitions by name substring. For a symbol's references, call hierarchy, types, and type errors, use the LSP tool \
instead. Every tool takes an optional `repo` (any path inside the target repository; pass the workspace path explicitly \
when running as a global plugin across workspaces) and `max_chars` (default 50000).";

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
    /// Paths (files or directories) to center the ranking on; empty ranks the whole repository.
    #[serde(default)]
    pub focus: Vec<String>,
    /// Any path inside the target git repository.
    pub repo: Option<String>,
    /// Upper bound on the JSON result size in characters.
    pub max_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PathArgs {
    /// File path, relative to the repository root or absolute.
    pub path: String,
    pub repo: Option<String>,
    pub max_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SymbolArgs {
    /// Substring of the definition name (case-insensitive).
    pub query: String,
    /// Only definitions of this kind (function, method, class, struct, enum, trait, interface, type, const, static, variable, module, macro, table, view, materialized_view, procedure, trigger, index, sequence, schema, policy).
    pub kind: Option<String>,
    pub limit: Option<usize>,
    pub repo: Option<String>,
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
    pub max_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PrefixArgs {
    /// Only files under this directory (relative to the repository root).
    pub path_prefix: Option<String>,
    pub repo: Option<String>,
    pub max_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RepoArgs {
    pub repo: Option<String>,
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
                extractors.clear_cache();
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
            Ok(Ok(v)) => Ok(Json(v)),
            Ok(Err(e)) => Err(format!("{e:#}")),
            Err(e) => Err(format!("codemap task failed: {e}")),
        }
    }
}

#[tool_router]
impl CodeMap {
    #[tool(
        description = "Files ranked by weighted importance in the import graph (PageRank, optionally centered on `focus`), each with its declaration skeleton, plus entry points and counts of import cycles, boundary violations, unresolved imports, and unparsed files.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn repo_map(
        &self,
        Parameters(a): Parameters<RepoMapArgs>,
    ) -> Result<Json<render::RepoMap>, String> {
        self.run(a.repo, Needs::Index, move |c| {
            render::repo_map(c, &a.focus, a.max_chars)
        })
        .await
    }

    #[tool(
        description = "One file's imports, external packages, unresolved imports, direct and transitive dependents, related tests, CODEOWNERS owners, main developer by commits, files that change in the same commits, and its definitions. Works on any non-ignored work-tree file (code, SQL, docs/glossaries, schemas, configs).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn file_context(
        &self,
        Parameters(a): Parameters<PathArgs>,
    ) -> Result<Json<render::FileContext>, String> {
        self.run(a.repo, Needs::IndexAndHistory, move |c| {
            render::file_context(c, &a.path, a.max_chars)
        })
        .await
    }

    #[tool(
        description = "Definitions (functions, methods, classes, structs, enums, traits, types, ...) whose name contains the query, with file, line, and signature. For references to a symbol, use the LSP tool.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn symbol_search(
        &self,
        Parameters(a): Parameters<SymbolArgs>,
    ) -> Result<Json<render::SymbolHits>, String> {
        self.run(a.repo, Needs::Index, move |c| {
            render::symbol_search(c, &a.query, a.kind.as_deref(), a.limit, a.max_chars)
        })
        .await
    }

    #[tool(
        description = "What a change affects: every file that depends on the changed files at any depth, the tests among them, and the CODEOWNERS reviewers. Defaults to the work tree's uncommitted changes; `base` adds the changes since the merge base with that revision.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn impact(
        &self,
        Parameters(a): Parameters<ImpactArgs>,
    ) -> Result<Json<render::Impact>, String> {
        self.run(a.repo, Needs::Index, move |c| {
            render::impact(c, &a.paths, a.base.as_deref(), a.max_chars)
        })
        .await
    }

    #[tool(
        description = "Ownership and change history across all non-ignored work-tree files (code, SQL, docs/glossaries, configs): files by commit count (hotspots) with CODEOWNERS owners and main developer, and logically coupled file pairs (code-maat coupling).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn ownership(
        &self,
        Parameters(a): Parameters<PrefixArgs>,
    ) -> Result<Json<render::Ownership>, String> {
        self.run(a.repo, Needs::IndexAndHistory, move |c| {
            render::ownership(c, a.path_prefix.as_deref(), a.max_chars)
        })
        .await
    }

    #[tool(
        description = "Repository-level problems: load-time import cycles, .codemap.toml boundary-rule violations, internal imports that do not resolve, unparsed source files, CODEOWNERS syntax errors, and index limitations. Type and syntax errors come from the LSP tool.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn diagnostics(
        &self,
        Parameters(a): Parameters<PrefixArgs>,
    ) -> Result<Json<render::Diagnostics>, String> {
        self.run(a.repo, Needs::Index, move |c| {
            render::diagnostics(c, a.path_prefix.as_deref(), a.max_chars)
        })
        .await
    }

    #[tool(
        description = "Branch, HEAD, changed files, file counts per parsed language plus non-code tracked files, and every manifest (package.json, Cargo.toml, pyproject.toml, go.mod, go.work) with its runner, scripts, entry points, and workspace members.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn project_info(
        &self,
        Parameters(a): Parameters<RepoArgs>,
    ) -> Result<Json<render::ProjectInfo>, String> {
        self.run(a.repo, Needs::Index, move |c| {
            render::project_info(c, a.max_chars)
        })
        .await
    }
}

#[tool_handler]
impl ServerHandler for CodeMap {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("codemap", env!("CARGO_PKG_VERSION")))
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
