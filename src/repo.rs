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
/// Optional gitignored local configuration file inside `.codemap/`.
pub const LOCAL_CONFIG_FILE: &str = ".codemap/config.toml";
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
    match gix::discover(start) {
        Ok(repo) => Ok(Some(repo)),
        Err(e)
            if matches!(
                e.downcast_any_ref::<Up>(),
                Some(
                    Up::NoGitRepository { .. }
                        | Up::NoGitRepositoryWithinCeiling { .. }
                        | Up::NoGitRepositoryWithinFs { .. }
                )
            ) =>
        {
            Ok(None)
        }
        Err(e) => {
            Err(e).with_context(|| format!("discovering a git repository from {}", start.display()))
        }
    }
}

fn work_tree_root(git: &gix::Repository) -> Result<Option<PathBuf>> {
    git.workdir()
        .map(|w| dunce::canonicalize(w).with_context(|| format!("resolving {}", w.display())))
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
        let git_dir = dunce::canonicalize(git.git_dir())
            .with_context(|| format!("resolving {}", git.git_dir().display()))?;
        let config = Config::load(&root)?;
        let state = prepare_state_dir(&root, false)?;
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
        let canonical = dunce::canonicalize(parent).ok()?.join(name);
        let rel = canonical.strip_prefix(&self.root).ok()?;
        rel_string(rel)
    }

    pub fn open_git(&self) -> Result<gix::Repository> {
        gix::open(&self.git_dir).with_context(|| format!("opening {}", self.git_dir.display()))
    }
}

/// Write `.codemap.toml` (or `.codemap/config.toml` when `local` is true) at the root of the
/// work tree containing `start`, with every key set to [`Config::recommended`]. Never overwrites
/// an existing file.
pub fn init(start: &Path, local: bool) -> Result<PathBuf> {
    let not_a_work_tree = || anyhow!("{} is not inside a git work tree", start.display());
    let git = discover_git(start)?.ok_or_else(not_a_work_tree)?;
    let root = work_tree_root(&git)?.ok_or_else(not_a_work_tree)?;
    prepare_state_dir(&root, true)?;
    let (path, schema_ref) = if local {
        (
            root.join(LOCAL_CONFIG_FILE),
            format!("./{CONFIG_SCHEMA_FILE}"),
        )
    } else {
        (
            root.join(CONFIG_FILE),
            format!("./{STATE_DIR}/{CONFIG_SCHEMA_FILE}"),
        )
    };
    let text = format!(
        "#:schema {schema_ref}\n{}",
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

/// Ensure `.codemap/config.schema.json` matches the current [`Config`] schema.
pub fn ensure_config_schema(root: &Path) -> Result<()> {
    prepare_state_dir(root, true)?;
    Ok(())
}

/// Create `.codemap/` with a `.gitignore` that ignores everything in it, as ruff does for its cache
/// directory (ruff crates/ruff/src/cache.rs, `init`), clean up stale v1 index files, and optionally
/// refresh the config's JSON Schema for Taplo's `#:schema` directive.
fn prepare_state_dir(root: &Path, write_schema: bool) -> Result<PathBuf> {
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
    for stale in [
        "index-v1.sqlite3",
        "index-v1.sqlite3-wal",
        "index-v1.sqlite3-shm",
        "index-v1.lock",
        "index-v2.sqlite3",
        "index-v2.sqlite3-wal",
        "index-v2.sqlite3-shm",
        "index-v2.lock",
    ] {
        let _ = fs::remove_file(dir.join(stale));
    }
    let path = dir.join(CONFIG_SCHEMA_FILE);
    if write_schema || !path.is_file() {
        let schema = serde_json::to_string_pretty(&schemars::schema_for!(Config))?;
        if fs::read_to_string(&path).ok().as_deref() != Some(schema.as_str()) {
            fs::write(&path, schema).with_context(|| format!("writing {}", path.display()))?;
        }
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
    Sql,
}

impl Lang {
    pub const ALL: &'static [Lang] = &[
        Lang::TypeScript,
        Lang::JavaScript,
        Lang::Rust,
        Lang::Python,
        Lang::Go,
        Lang::Sql,
    ];

    pub const fn display_name(self) -> &'static str {
        match self {
            Lang::TypeScript => "TypeScript",
            Lang::JavaScript => "JavaScript",
            Lang::Rust => "Rust",
            Lang::Python => "Python",
            Lang::Go => "Go",
            Lang::Sql => "SQL",
        }
    }

    pub fn from_path(path: &Path) -> Option<Lang> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "ts" | "tsx" | "mts" | "cts" => Lang::TypeScript,
            "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
            "rs" => Lang::Rust,
            "py" | "pyi" => Lang::Python,
            "go" => Lang::Go,
            "sql" | "ddl" | "pgsql" => Lang::Sql,
            _ => return None,
        })
    }
}

/// File stem without its final extension (`auth.service.ts` -> `auth.service`).
pub fn file_stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// Strip test naming affixes from a file name (`auth.service.spec.ts` -> `auth.service`,
/// `test_models.py` -> `models`, `models_test.go` -> `models`).
pub fn base_stem(name: &str) -> &str {
    let stem = file_stem(name);
    for suffix in [".test", ".spec", "_test", "-test"] {
        if let Some(s) = stem.strip_suffix(suffix) {
            return s;
        }
    }
    for prefix in ["test_", "test-"] {
        if let Some(s) = stem.strip_prefix(prefix) {
            return s;
        }
    }
    stem
}

/// Test-file conventions documented by each ecosystem's default test discovery:
/// Jest / Vitest / Node test runner (`*.test.*`, `*.spec.*`, `*_test.*`, `*-test.*`,
/// `test_*.*`, `test-*.*`, `__tests__/`, `test/`, `tests/`), pytest (`test_*.py`, `*_test.py`,
/// `conftest.py`), Go (`*_test.go`), and Cargo integration tests (`tests/`).
pub fn is_test_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let in_dir = |d: &str| path.starts_with(&format!("{d}/")) || path.contains(&format!("/{d}/"));
    let stem = file_stem(name);
    match Lang::from_path(Path::new(name)) {
        Some(Lang::TypeScript | Lang::JavaScript) => {
            stem.ends_with(".test")
                || stem.ends_with(".spec")
                || stem.ends_with("_test")
                || stem.ends_with("-test")
                || stem.starts_with("test_")
                || stem.starts_with("test-")
                || in_dir("__tests__")
                || in_dir("test")
                || in_dir("tests")
        }
        Some(Lang::Python) => {
            stem.starts_with("test_") || stem.ends_with("_test") || name == "conftest.py"
        }
        Some(Lang::Go) => name.ends_with("_test.go"),
        Some(Lang::Rust) => in_dir("tests"),
        Some(Lang::Sql) => {
            stem.ends_with(".test")
                || stem.ends_with("_test")
                || stem.starts_with("test_")
                || in_dir("tests")
                || in_dir("test")
                || in_dir("pgtap")
        }
        None => false,
    }
}

/// `.codemap.toml` (or gitignored `.codemap/config.toml`) at the work-tree root. Omitted keys fall
/// back to the recommended values; unknown keys are an error.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Glob patterns (gitignore-style, relative to the root) to leave out of the index.
    pub exclude: Vec<String>,
    /// Import rules: files matching `from` must not import files matching `deny`.
    pub boundaries: Vec<BoundaryRule>,
    pub coupling: Coupling,
    pub history: HistoryConfig,
    pub session_start: SessionStartConfig,
    pub pagerank: PageRankConfig,
    pub sql: SqlConfig,
    #[serde(skip)]
    compiled: Vec<CompiledBoundary>,
    #[serde(skip)]
    excluded_authors: Option<GlobSet>,
}

impl Default for Config {
    fn default() -> Self {
        Config::recommended()
    }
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
#[serde(default, deny_unknown_fields)]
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

impl Default for Coupling {
    fn default() -> Self {
        Coupling {
            min_revs: 5,
            min_shared_revs: 5,
            min_coupling: 30,
            max_coupling: 100,
            max_changeset_size: 30,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryConfig {
    /// Glob patterns matched against `Name <email>` (after .mailmap) for commits to leave out.
    pub exclude_authors: Vec<String>,
    /// Maximum non-merge commits to walk on initial history build (0 means unlimited).
    pub max_commits: usize,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        HistoryConfig {
            exclude_authors: Vec::new(),
            max_commits: 10_000,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SessionStartConfig {
    /// How many most-depended-on files the SessionStart context lists.
    pub hubs: usize,
}

impl Default for SessionStartConfig {
    fn default() -> Self {
        SessionStartConfig { hubs: 10 }
    }
}

/// Personalized PageRank over the import graph, computed by power iteration as networkx `pagerank` does.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Clone, Copy)]
#[serde(default, deny_unknown_fields)]
pub struct PageRankConfig {
    /// Damping factor.
    pub alpha: f64,
    /// Iteration limit; ranking fails if it has not converged by then.
    pub max_iter: usize,
    /// Convergence tolerance: iteration stops when the L1 change is below `tol` times the node count.
    pub tol: f64,
}

impl Default for PageRankConfig {
    fn default() -> Self {
        PageRankConfig {
            alpha: 0.85,
            max_iter: 100,
            tol: 1e-6,
        }
    }
}

/// SQL dialect for `.sql` / `.ddl` / `.pgsql` parsing.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Deserialize,
    Serialize,
    JsonSchema,
    strum::Display,
    strum::EnumString,
    strum::IntoStaticStr,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum SqlDialect {
    #[default]
    Auto,
    Postgres,
    Sqlite,
    Mysql,
    Bigquery,
    Snowflake,
    Duckdb,
    Mssql,
    Clickhouse,
    Ansi,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct SqlConfig {
    /// SQL dialect for `.sql` / `.ddl` / `.pgsql` extraction (`auto` tries common dialects).
    pub dialect: SqlDialect,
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
            coupling: Coupling::default(),
            history: HistoryConfig::default(),
            session_start: SessionStartConfig::default(),
            pagerank: PageRankConfig::default(),
            sql: SqlConfig::default(),
            compiled: Vec::new(),
            excluded_authors: None,
        }
    }

    /// The path of the config file in `root` (`.codemap.toml` or `.codemap/config.toml`).
    pub fn find_path(root: &Path) -> Option<PathBuf> {
        let primary = root.join(CONFIG_FILE);
        if primary.is_file() {
            return Some(primary);
        }
        let local = root.join(LOCAL_CONFIG_FILE);
        if local.is_file() {
            return Some(local);
        }
        None
    }

    pub fn load(root: &Path) -> Result<Config> {
        let primary = root.join(CONFIG_FILE);
        let (path, text) = match fs::read_to_string(&primary) {
            Ok(text) => (primary, text),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let local = root.join(LOCAL_CONFIG_FILE);
                match fs::read_to_string(&local) {
                    Ok(text) => (local, text),
                    Err(e2) if e2.kind() == ErrorKind::NotFound => {
                        return Err(MissingConfig { path: primary }.into());
                    }
                    Err(e2) => {
                        return Err(e2).with_context(|| format!("reading {}", local.display()));
                    }
                }
            }
            Err(e) => return Err(e).with_context(|| format!("reading {}", primary.display())),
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
        assert!(is_test_path("src/ui/card-test.js"));
        assert!(is_test_path("src/ui/card_test.ts"));
        assert!(is_test_path("src/__tests__/card.ts"));
        assert!(is_test_path("test/card.ts"));
        assert!(is_test_path("pkg/test_models.py"));
        assert!(is_test_path("pkg/models_test.py"));
        assert!(is_test_path("pkg/foo.bar_test.py"));
        assert!(is_test_path("pkg/conftest.py"));
        assert!(is_test_path("cmd/main_test.go"));
        assert!(is_test_path("tests/cli.rs"));
        assert!(is_test_path("crates/a/tests/it.rs"));
        assert!(!is_test_path("src/ui/card.ts"));
        assert!(!is_test_path("src/contest.py"));
        assert!(!is_test_path("src/lib.rs"));
        assert_eq!(base_stem("auth.service.spec.ts"), "auth.service");
        assert_eq!(base_stem("auth.controller.spec.ts"), "auth.controller");
        assert_eq!(base_stem("test_models.py"), "models");
        assert_eq!(base_stem("foo.bar_test.py"), "foo.bar");
    }

    #[test]
    fn config_rejects_unknown_keys_and_defaults_omitted_keys() {
        let err = toml::from_str::<Config>("hub = 3").unwrap_err();
        assert!(err.to_string().contains("unknown field"), "{err}");
        let recommended = toml::to_string(&Config::recommended()).unwrap();
        let without_pagerank = recommended.replace("[pagerank]", "[unused]");
        let err = toml::from_str::<Config>(&without_pagerank).unwrap_err();
        assert!(err.to_string().contains("unknown field `unused`"), "{err}");
        let partial: Config = toml::from_str("").unwrap();
        assert_eq!(partial.coupling, Coupling::default());
        assert_eq!(partial.history.max_commits, 10_000);
        assert_eq!(partial.session_start.hubs, 10);
        assert!((partial.pagerank.alpha - 0.85).abs() < 1e-12);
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
