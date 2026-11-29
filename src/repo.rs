//! Repository discovery, the required `.codemap.toml`, the per-repository `.codemap/` directory
//! (index and the config's generated JSON Schema), and shared path/language types.

use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{ErrorKind, Write as _},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The configuration file at the root of every work tree codemap indexes.
pub const CONFIG_FILE: &str = ".codemap.toml";
/// Per-repository directory for the index and the config's JSON Schema.
pub const STATE_DIR: &str = ".codemap";
const CONFIG_SCHEMA_FILE: &str = "config.schema.json";

/// A git work tree that codemap indexes.
pub struct Repo {
    /// Canonical work-tree root.
    pub root: PathBuf,
    /// The work tree's git directory (`.git`, or `.git/worktrees/<name>` for linked work trees).
    pub git_dir: PathBuf,
    /// SQLite index file in the work tree's `.codemap/` directory.
    pub db_path: PathBuf,
    pub config: Config,
}

/// The work tree has no `.codemap.toml`.
#[derive(Debug)]
pub struct MissingConfig {
    pub path: PathBuf,
}

impl fmt::Display for MissingConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} not found; run `codemap init` to create it",
            self.path.display()
        )
    }
}

impl std::error::Error for MissingConfig {}

/// The git repository containing `start`, or `None` when `start` is not inside one.
fn discover_git(start: &Path) -> Result<Option<gix::Repository>> {
    use gix::discover::upwards::Error as Up;
    if let Err(e) = gix::discover::upwards(start) {
        let none = matches!(
            e.downcast_any_ref::<Up>(),
            Some(
                Up::NoGitRepository { .. }
                    | Up::NoGitRepositoryWithinCeiling { .. }
                    | Up::NoGitRepositoryWithinFs { .. }
            )
        );
        if none {
            return Ok(None);
        }
        return Err(e)
            .with_context(|| format!("discovering a git repository from {}", start.display()));
    }
    gix::discover(start)
        .map(Some)
        .with_context(|| format!("opening the git repository at {}", start.display()))
}

fn work_tree_root(git: &gix::Repository) -> Result<Option<PathBuf>> {
    git.workdir()
        .map(|w| fs::canonicalize(w).with_context(|| format!("resolving {}", w.display())))
        .transpose()
}

impl Repo {
    /// Find the configured git work tree containing `start`. `Ok(None)` when `start` is not inside
    /// a work tree; an error that downcasts to [`MissingConfig`] when it has no `.codemap.toml`.
    pub fn discover(start: &Path) -> Result<Option<Repo>> {
        let Some(git) = discover_git(start)? else {
            return Ok(None);
        };
        let Some(root) = work_tree_root(&git)? else {
            return Ok(None);
        };
        let git_dir = fs::canonicalize(git.git_dir())
            .with_context(|| format!("resolving {}", git.git_dir().display()))?;
        let config = Config::load(&root)?;
        let state = prepare_state_dir(&root)?;
        Ok(Some(Repo {
            db_path: state.join(format!("index-v{}.sqlite3", crate::store::SCHEMA_VERSION)),
            root,
            git_dir,
            config,
        }))
    }

    /// Repo-relative `/`-separated path for an absolute path inside the work tree.
    /// The file itself may not exist (new or deleted files), so only its parent is canonicalized.
    pub fn relative(&self, abs: &Path) -> Option<String> {
        let parent = abs.parent()?;
        let name = abs.file_name()?;
        let canonical = fs::canonicalize(parent).ok()?.join(name);
        let rel = canonical.strip_prefix(&self.root).ok()?;
        rel_string(rel)
    }

    pub fn open_git(&self) -> Result<gix::Repository> {
        gix::open(&self.git_dir).with_context(|| format!("opening {}", self.git_dir.display()))
    }
}

/// Write `.codemap.toml` at the root of the work tree containing `start`, with every key set to
/// [`Config::recommended`]. Never overwrites an existing file.
pub fn init(start: &Path) -> Result<PathBuf> {
    let not_a_work_tree = || anyhow!("{} is not inside a git work tree", start.display());
    let git = discover_git(start)?.ok_or_else(not_a_work_tree)?;
    let root = work_tree_root(&git)?.ok_or_else(not_a_work_tree)?;
    prepare_state_dir(&root)?;
    let path = root.join(CONFIG_FILE);
    let text = format!(
        "#:schema ./{STATE_DIR}/{CONFIG_SCHEMA_FILE}\n{}",
        toml::to_string_pretty(&Config::recommended())
            .context("serializing the recommended config")?
    );
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .with_context(|| format!("creating {}", path.display()))?;
    Ok(path)
}

/// Create `.codemap/` with a `.gitignore` that ignores everything in it, as ruff does for its cache
/// directory (ruff crates/ruff/src/cache.rs, `init`), and keep the config's JSON Schema there current
/// for the `#:schema` directive `codemap init` writes (Taplo, "The schema Directive").
fn prepare_state_dir(root: &Path) -> Result<PathBuf> {
    let dir = root.join(STATE_DIR);
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(".gitignore"))
    {
        Ok(mut f) => f.write_all(b"# Automatically created by codemap.\n*\n")?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("creating {}/.gitignore", dir.display())),
    }
    let schema = serde_json::to_string_pretty(&schemars::schema_for!(Config))?;
    let path = dir.join(CONFIG_SCHEMA_FILE);
    if fs::read_to_string(&path).ok().as_deref() != Some(schema.as_str()) {
        fs::write(&path, schema).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(dir)
}

/// `/`-joined UTF-8 form of a relative path; `None` when a component is not valid UTF-8.
pub fn rel_string(rel: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Source languages codemap extracts. The text form (`typescript`, `rust`, ...) is derived by strum.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display, strum::EnumString, strum::IntoStaticStr,
)]
#[strum(serialize_all = "lowercase")]
pub enum Lang {
    TypeScript,
    JavaScript,
    Rust,
    Python,
    Go,
}

impl Lang {
    pub fn from_path(path: &Path) -> Option<Lang> {
        let ext = path.extension()?.to_str()?;
        Some(match ext {
            "ts" | "tsx" | "mts" | "cts" => Lang::TypeScript,
            "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
            "rs" => Lang::Rust,
            "py" | "pyi" => Lang::Python,
            "go" => Lang::Go,
            _ => return None,
        })
    }
}

/// Test-file conventions documented by each ecosystem's default test discovery:
/// Jest `testMatch` / Vitest `include` (`*.test.*`, `*.spec.*`, `__tests__/`), pytest
/// (`test_*.py`, `*_test.py`), Go (`*_test.go`), and Cargo integration tests (`tests/`).
pub fn is_test_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let in_dir = |d: &str| path.starts_with(&format!("{d}/")) || path.contains(&format!("/{d}/"));
    let stem = name.split('.').next().unwrap_or(name);
    match Lang::from_path(Path::new(name)) {
        Some(Lang::TypeScript | Lang::JavaScript) => {
            name.contains(".test.") || name.contains(".spec.") || in_dir("__tests__")
        }
        Some(Lang::Python) => stem.starts_with("test_") || stem.ends_with("_test"),
        Some(Lang::Go) => name.ends_with("_test.go"),
        Some(Lang::Rust) => in_dir("tests"),
        None => false,
    }
}

/// `.codemap.toml` at the work-tree root. Every key is required and unknown keys are an error;
/// `codemap init` writes it with the recommended values.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Glob patterns (gitignore-style, relative to the root) to leave out of the index.
    pub exclude: Vec<String>,
    /// Import rules: files matching `from` must not import files matching `deny`.
    pub boundaries: Vec<BoundaryRule>,
    pub coupling: Coupling,
    pub history: HistoryConfig,
    pub session_start: SessionStartConfig,
    pub pagerank: PageRankConfig,
    #[serde(skip)]
    compiled: Vec<CompiledBoundary>,
    #[serde(skip)]
    excluded_authors: Option<GlobSet>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoundaryRule {
    pub name: String,
    /// Files the rule applies to.
    pub from: Vec<String>,
    /// Files those files must not import.
    pub deny: Vec<String>,
}

/// Logical-coupling thresholds, as code-maat's `coupling` analysis defines them.
#[derive(Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Coupling {
    /// Minimum average revisions of the pair.
    pub min_revs: u32,
    /// Minimum commits that changed both files.
    pub min_shared_revs: u32,
    /// Minimum coupling degree in percent.
    pub min_coupling: u32,
    /// Maximum coupling degree in percent.
    pub max_coupling: u32,
    /// Commits that change more files than this are left out of coupling.
    pub max_changeset_size: u32,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryConfig {
    /// Glob patterns matched against `Name <email>` (after .mailmap) for commits to leave out.
    pub exclude_authors: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionStartConfig {
    /// How many most-depended-on files the SessionStart context lists.
    pub hubs: usize,
}

/// Personalized PageRank over the import graph, computed by power iteration as networkx `pagerank` does.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct PageRankConfig {
    /// Damping factor.
    pub alpha: f64,
    /// Iteration limit; ranking fails if it has not converged by then.
    pub max_iter: usize,
    /// Convergence tolerance: iteration stops when the L1 change is below `tol` times the node count.
    pub tol: f64,
}

#[derive(Debug)]
struct CompiledBoundary {
    name: String,
    from: GlobSet,
    deny: GlobSet,
}

fn globset(patterns: &[String]) -> Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        b.add(
            GlobBuilder::new(p)
                .literal_separator(true)
                .build()
                .with_context(|| format!("invalid glob {p:?} in .codemap.toml"))?,
        );
    }
    Ok(b.build()?)
}

impl Config {
    /// The values `codemap init` writes: code-maat's documented coupling defaults
    /// (`--min-revs 5 --min-shared-revs 5 --min-coupling 30 --max-coupling 100 --max-changeset-size 30`),
    /// networkx `pagerank` defaults (`alpha=0.85, max_iter=100, tol=1e-06`), and ten hubs.
    pub fn recommended() -> Config {
        Config {
            exclude: Vec::new(),
            boundaries: Vec::new(),
            coupling: Coupling {
                min_revs: 5,
                min_shared_revs: 5,
                min_coupling: 30,
                max_coupling: 100,
                max_changeset_size: 30,
            },
            history: HistoryConfig {
                exclude_authors: Vec::new(),
            },
            session_start: SessionStartConfig { hubs: 10 },
            pagerank: PageRankConfig {
                alpha: 0.85,
                max_iter: 100,
                tol: 1e-6,
            },
            compiled: Vec::new(),
            excluded_authors: None,
        }
    }

    pub fn load(root: &Path) -> Result<Config> {
        let path = root.join(CONFIG_FILE);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => return Err(MissingConfig { path }.into()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let mut config: Config =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        config.compiled = config
            .boundaries
            .iter()
            .map(|r| {
                Ok(CompiledBoundary {
                    name: r.name.clone(),
                    from: globset(&r.from)?,
                    deny: globset(&r.deny)?,
                })
            })
            .collect::<Result<_>>()?;
        if !config.history.exclude_authors.is_empty() {
            config.excluded_authors = Some(globset(&config.history.exclude_authors)?);
        }
        Ok(config)
    }

    /// Names of the boundary rules that forbid `from` importing `to`.
    pub fn violated_rules(&self, from: &str, to: &str) -> Vec<&str> {
        self.compiled
            .iter()
            .filter(|r| r.from.is_match(from) && r.deny.is_match(to))
            .map(|r| r.name.as_str())
            .collect()
    }

    pub fn author_excluded(&self, identity: &str) -> bool {
        self.excluded_authors
            .as_ref()
            .is_some_and(|g| g.is_match(identity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conventions() {
        assert!(is_test_path("src/ui/card.test.ts"));
        assert!(is_test_path("src/__tests__/card.ts"));
        assert!(is_test_path("pkg/test_models.py"));
        assert!(is_test_path("pkg/models_test.py"));
        assert!(is_test_path("cmd/main_test.go"));
        assert!(is_test_path("tests/cli.rs"));
        assert!(is_test_path("crates/a/tests/it.rs"));
        assert!(!is_test_path("src/ui/card.ts"));
        assert!(!is_test_path("src/contest.py"));
        assert!(!is_test_path("src/lib.rs"));
    }

    #[test]
    fn config_rejects_unknown_keys() {
        let err = toml::from_str::<Config>("hub = 3").unwrap_err();
        assert!(err.to_string().contains("unknown field"), "{err}");
        let recommended = toml::to_string(&Config::recommended()).unwrap();
        let without_pagerank = recommended.replace("[pagerank]", "[unused]");
        let err = toml::from_str::<Config>(&without_pagerank).unwrap_err();
        assert!(err.to_string().contains("unknown field `unused`"), "{err}");
        let missing = recommended.split("[pagerank]").next().unwrap();
        let err = toml::from_str::<Config>(missing).unwrap_err();
        assert!(
            err.to_string().contains("missing field `pagerank`"),
            "{err}"
        );
    }

    #[test]
    fn boundary_globs_do_not_cross_directories_with_single_star() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::recommended();
        config.boundaries.push(BoundaryRule {
            name: "ui-no-db".into(),
            from: vec!["src/ui/*".into()],
            deny: vec!["src/db/**".into()],
        });
        std::fs::write(
            dir.path().join(CONFIG_FILE),
            toml::to_string(&config).unwrap(),
        )
        .unwrap();
        let c = Config::load(dir.path()).unwrap();
        assert_eq!(
            c.violated_rules("src/ui/card.ts", "src/db/client.ts"),
            vec!["ui-no-db"]
        );
        assert!(
            c.violated_rules("src/ui/nested/card.ts", "src/db/client.ts")
                .is_empty()
        );
        assert!(
            c.violated_rules("src/ui/card.ts", "src/api/client.ts")
                .is_empty()
        );
    }
}
