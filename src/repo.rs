mod config_compile;
pub(crate) mod fs_identity;

use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use globset::GlobSet;
use schemars::{
    JsonSchema,
    generate::SchemaSettings,
    transform::{RecursiveTransform, RestrictFormats},
};
use serde::{Deserialize, Serialize};

use self::{
    config_compile::{CompiledBoundary, CompiledSingleOwner, nullable_to_any_of},
    fs_identity::{FsCapabilities, entry_path, fs_capabilities, normalize_fs_segment},
};
use crate::facts::SymbolKind;

pub const CONFIG_FILE: &str = ".codemap.toml";
pub const LOCAL_CONFIG_FILE: &str = ".codemap/config.toml";
pub const STATE_DIR: &str = ".codemap";
const CONFIG_SCHEMA_FILE: &str = "config.schema.json";

pub struct Repo {
    pub root: PathBuf,
    pub git_dir: Option<PathBuf>,
    pub db_path: PathBuf,
    pub config: Config,
    pub query_cursor: Option<String>,
}

#[derive(Debug)]
pub struct MissingConfig {
    pub path: PathBuf,
}

impl fmt::Display for MissingConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "No configuration at {} or {LOCAL_CONFIG_FILE}. Run `codemap init --local` for private exploration or `codemap init` for shared repository policy.",
            self.path.display()
        )
    }
}

impl std::error::Error for MissingConfig {}

fn discover_git(start: &Path) -> Result<Option<gix::Repository>> {
    if start.is_absolute() && std::env::current_dir().is_err() {
        anchor_server_cwd()?;
    }
    match gix::discover(start) {
        Ok(repo) => Ok(Some(repo)),
        Err(e)
            if matches!(
                e.downcast_any_ref::<gix::discover::upwards::Error>(),
                Some(
                    gix::discover::upwards::Error::NoGitRepository { .. }
                        | gix::discover::upwards::Error::NoGitRepositoryWithinCeiling { .. }
                        | gix::discover::upwards::Error::NoGitRepositoryWithinFs { .. }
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

fn non_git_config_root(start: &Path) -> Result<Option<PathBuf>> {
    let canonical =
        dunce::canonicalize(start).with_context(|| format!("resolving {}", start.display()))?;
    let dir = if canonical.is_file() {
        canonical
            .parent()
            .ok_or_else(|| anyhow!("{} has no parent directory", canonical.display()))?
            .to_path_buf()
    } else {
        canonical
    };
    for ancestor in dir.ancestors() {
        if Config::find_path(ancestor)?.is_some() {
            return Ok(Some(ancestor.to_path_buf()));
        }
    }
    Ok(None)
}

fn configured_root(start: &Path) -> Result<Option<(PathBuf, Option<gix::Repository>)>> {
    if let Some(git) = discover_git(start)? {
        return Ok(work_tree_root(&git)?.map(|root| (root, Some(git))));
    }
    Ok(non_git_config_root(start)?.map(|root| (root, None)))
}

pub fn config_file(start: &Path) -> Result<Option<PathBuf>> {
    let Some((root, _)) = configured_root(start)? else {
        return Ok(None);
    };
    Config::find_path(&root)
}

pub fn discover_existing_db(start: &Path) -> Result<Option<PathBuf>> {
    let Some((root, _)) = configured_root(start)? else {
        return Ok(None);
    };
    let db_path = root
        .join(STATE_DIR)
        .join(format!("index-v{}.sqlite3", crate::store::SCHEMA_VERSION));
    Ok(db_path.is_file().then_some(db_path))
}

pub fn discover_writable_db(start: &Path) -> Result<Option<PathBuf>> {
    let Some((root, _)) = configured_root(start)? else {
        return Ok(None);
    };
    let state = prepare_state_dir(&root, false)?;
    Ok(Some(state.join(format!(
        "index-v{}.sqlite3",
        crate::store::SCHEMA_VERSION
    ))))
}

pub fn anchor_server_cwd() -> Result<()> {
    #[cfg(unix)]
    let dir = PathBuf::from("/");
    #[cfg(not(unix))]
    let dir = std::env::temp_dir();
    std::env::set_current_dir(&dir)
        .with_context(|| format!("anchoring working directory to {}", dir.display()))
}

impl Repo {
    pub fn require(start: &Path) -> Result<Repo> {
        Self::discover(start)?.ok_or_else(|| {
            MissingConfig {
                path: start.join(CONFIG_FILE),
            }
            .into()
        })
    }

    pub fn discover(start: &Path) -> Result<Option<Repo>> {
        Self::discover_with_state(start, true)
    }

    pub fn discover_readonly(start: &Path) -> Result<Option<Repo>> {
        Self::discover_with_state(start, false)
    }

    fn discover_with_state(start: &Path, create_state: bool) -> Result<Option<Repo>> {
        let Some((root, git)) = configured_root(start)? else {
            return Ok(None);
        };
        let git_dir = git
            .as_ref()
            .map(|git| {
                dunce::canonicalize(git.git_dir())
                    .with_context(|| format!("resolving {}", git.git_dir().display()))
            })
            .transpose()?;
        let config = Config::load(&root)?;
        let state = if create_state {
            prepare_state_dir(&root, false)?
        } else {
            root.join(STATE_DIR)
        };
        Ok(Some(Repo {
            db_path: state.join(format!("index-v{}.sqlite3", crate::store::SCHEMA_VERSION)),
            root,
            git_dir,
            query_cursor: None,
            config,
        }))
    }

    pub fn relative(&self, abs: &Path) -> Result<Option<String>> {
        let Some(parent) = abs.parent() else {
            return Ok(None);
        };
        if !parent.try_exists()? {
            return Ok(None);
        }
        self.relative_or_uncreated(abs)
    }

    pub(crate) fn fs_capabilities(&self) -> Result<FsCapabilities> {
        fs_capabilities(&self.root)
    }

    pub(crate) fn rel_fs_key(&self, rel: &str) -> Result<String> {
        let caps = self.fs_capabilities()?;
        Ok(rel
            .split('/')
            .map(|seg| normalize_fs_segment(seg, caps))
            .collect::<Vec<_>>()
            .join("/"))
    }

    pub fn relative_or_uncreated(&self, abs: &Path) -> Result<Option<String>> {
        Ok(entry_path(abs)?
            .strip_prefix(&self.root)
            .ok()
            .and_then(rel_string))
    }

    pub fn open_git(&self) -> Result<Option<gix::Repository>> {
        let Some(git_dir) = &self.git_dir else {
            return Ok(None);
        };
        gix::open(git_dir)
            .with_context(|| format!("opening {}", git_dir.display()))
            .map(Some)
    }
}

pub fn init(start: &Path, local: bool) -> Result<PathBuf> {
    let root = if let Some(git) = discover_git(start)? {
        work_tree_root(&git)?
            .ok_or_else(|| anyhow!("{} is not inside a git work tree", start.display()))?
    } else {
        let canonical =
            dunce::canonicalize(start).with_context(|| format!("resolving {}", start.display()))?;
        if canonical.is_file() {
            canonical
                .parent()
                .ok_or_else(|| anyhow!("{} has no parent directory", canonical.display()))?
                .to_path_buf()
        } else {
            canonical
        }
    };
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

pub fn ensure_config_schema(root: &Path) -> Result<()> {
    prepare_state_dir(root, true)?;
    Ok(())
}

pub fn portable_schema_settings() -> SchemaSettings {
    SchemaSettings::draft2020_12()
        .with_transform(RestrictFormats::default())
        .with_transform(RecursiveTransform(nullable_to_any_of))
}

pub fn config_schema_json() -> Result<String> {
    Ok(serde_json::to_string_pretty(
        &portable_schema_settings()
            .into_generator()
            .into_root_schema_for::<Config>(),
    )?)
}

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
    let path = dir.join(CONFIG_SCHEMA_FILE);
    if write_schema || !path.is_file() {
        let schema = config_schema_json()?;
        let existing = match fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
        };
        if existing.as_deref() != Some(schema.as_str()) {
            fs::write(&path, schema).with_context(|| format!("writing {}", path.display()))?;
        }
    }
    Ok(dir)
}

pub fn join_rel(base_dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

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
    pub const ALL: &'static [Lang] = &[
        Lang::TypeScript,
        Lang::JavaScript,
        Lang::Rust,
        Lang::Python,
        Lang::Go,
    ];

    pub const fn display_name(self) -> &'static str {
        match self {
            Lang::TypeScript => "TypeScript",
            Lang::JavaScript => "JavaScript",
            Lang::Rust => "Rust",
            Lang::Python => "Python",
            Lang::Go => "Go",
        }
    }

    pub const fn family(self) -> &'static str {
        match self {
            Lang::TypeScript | Lang::JavaScript => "js",
            Lang::Rust => "rust",
            Lang::Python => "python",
            Lang::Go => "go",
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
            _ => return None,
        })
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(
    description = "`.codemap.toml` (or gitignored `.codemap/config.toml`) at the work-tree root. Omitted keys fall\nback to the recommended values; unknown keys are an error."
)]
pub struct Config {
    #[schemars(
        description = "Glob patterns (gitignore-style, relative to the root) to leave out of the index."
    )]
    pub exclude: Vec<String>,
    #[serde(skip)]
    pub source_path: PathBuf,
    #[serde(skip)]
    source_digest: Option<blake3::Hash>,
    #[schemars(
        description = "Import rules: files matching `from` must not import files matching `deny`."
    )]
    pub boundaries: Vec<BoundaryRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(
        description = "Domain ownership rules: exported declarations under `paths` must live in `owner`."
    )]
    pub single_owner: Vec<SingleOwnerRule>,
    pub coupling: Coupling,
    pub history: HistoryConfig,
    pub session_start: SessionStartConfig,
    pub pagerank: PageRankConfig,
    #[serde(skip)]
    compiled: Vec<CompiledBoundary>,
    #[serde(skip)]
    compiled_single_owner: Vec<CompiledSingleOwner>,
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
    #[schemars(description = "Files the rule applies to.")]
    pub from: Vec<String>,
    #[schemars(description = "Files those files must not import.")]
    pub deny: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schemars(
        description = "When true, check transitive reachability through intermediate imports rather than only direct imports."
    )]
    pub transitive: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schemars(
        description = "When true, ignore type-only imports (`import type` / Python `TYPE_CHECKING`) when checking this boundary."
    )]
    pub ignore_type_only: bool,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SingleOwnerRule {
    pub name: String,
    #[schemars(description = "Files governed by this ownership domain.")]
    pub paths: Vec<String>,
    #[schemars(description = "Canonical owning file or directory glob for this domain.")]
    pub owner: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(
        description = "Optional symbol kinds constrained by this rule (empty means all exported declarations)."
    )]
    pub kinds: Vec<SymbolKind>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, Clone, Copy)]
#[serde(default, deny_unknown_fields)]
#[schemars(
    description = "Logical-coupling thresholds, as code-maat's `coupling` analysis defines them."
)]
pub struct Coupling {
    #[schemars(description = "Minimum average revisions of the pair.")]
    pub min_revs: u32,
    #[schemars(description = "Minimum commits that changed both files.")]
    pub min_shared_revs: u32,
    #[schemars(
        description = "Minimum coupling degree in percent.",
        range(min = 0, max = 100)
    )]
    pub min_coupling: u32,
    #[schemars(
        description = "Maximum coupling degree in percent.",
        range(min = 0, max = 100)
    )]
    pub max_coupling: u32,
    #[schemars(description = "Commits that change more files than this are left out of coupling.")]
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
    #[schemars(
        description = "Glob patterns matched against `Name <email>` (after .mailmap) for commits to leave out."
    )]
    pub exclude_authors: Vec<String>,
    #[schemars(
        description = "Maximum non-merge commits to walk on initial history build (0 means unlimited)."
    )]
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
    #[schemars(description = "How many most-depended-on files the SessionStart context lists.")]
    pub hubs: usize,
}

impl Default for SessionStartConfig {
    fn default() -> Self {
        SessionStartConfig { hubs: 10 }
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema, Clone, Copy)]
#[serde(default, deny_unknown_fields)]
#[schemars(
    description = "Personalized PageRank over the import graph, computed by power iteration as networkx `pagerank` does."
)]
pub struct PageRankConfig {
    #[schemars(
        description = "Damping factor.",
        extend("exclusiveMinimum" = 0.0, "exclusiveMaximum" = 1.0)
    )]
    pub alpha: f64,
    #[schemars(
        description = "Iteration limit; ranking fails if it has not converged by then.",
        range(min = 1)
    )]
    pub max_iter: usize,
    #[schemars(
        description = "Convergence tolerance: iteration stops when the L1 change is below `tol` times the node count.",
        extend("exclusiveMinimum" = 0.0)
    )]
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

pub struct CompiledBoundaryRule<'a> {
    pub name: &'a str,
    pub from: &'a GlobSet,
    pub deny: &'a GlobSet,
    pub ignore_type_only: bool,
}
