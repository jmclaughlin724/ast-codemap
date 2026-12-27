use std::{
    collections::HashMap,
    ffi::OsString,
    fmt,
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use anyhow::{Context, Result, anyhow, bail};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use icu_normalizer::ComposingNormalizerBorrowed;
use schemars::{
    JsonSchema, Schema,
    generate::SchemaSettings,
    transform::{RecursiveTransform, RestrictFormats},
};
use serde::{Deserialize, Serialize};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FsCapabilities {
    pub ignore_case: bool,
    pub precompose_unicode: bool,
}

impl Default for FsCapabilities {
    fn default() -> Self {
        Self {
            ignore_case: true,
            precompose_unicode: true,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct EntryIdentity {
    pub resolved: PathBuf,
    pub key: PathBuf,
    pub non_dir_ancestor: bool,
}

fn swap_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_lowercase() {
            out.extend(ch.to_uppercase());
        } else if ch.is_uppercase() {
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn fs_capabilities(existing_dir: &Path) -> Result<FsCapabilities> {
    static CACHE: OnceLock<Mutex<HashMap<u64, FsCapabilities>>> = OnceLock::new();
    let dir_meta = fs::symlink_metadata(existing_dir)
        .with_context(|| format!("inspecting {}", existing_dir.display()))?;
    let target_dev = dir_meta.dev();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(caps) = guard.get(&target_dev)
    {
        return Ok(*caps);
    }
    let mut probed = None;
    for cur in existing_dir.ancestors() {
        let cur_meta = match fs::symlink_metadata(cur) {
            Ok(meta) => meta,
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::NotFound | ErrorKind::PermissionDenied
                ) =>
            {
                break;
            }
            Err(err) => return Err(err).with_context(|| format!("inspecting {}", cur.display())),
        };
        if cur_meta.dev() != target_dev {
            break;
        }
        if let Ok(entries) = fs::read_dir(cur) {
            for entry in entries {
                let Ok(entry) = entry else {
                    continue;
                };
                let name = entry.file_name();
                let Some(text) = name.to_str() else {
                    continue;
                };
                let swapped = swap_case(text);
                if swapped == text {
                    continue;
                }
                let m1 = match fs::symlink_metadata(cur.join(&name)) {
                    Ok(meta) => meta,
                    Err(err)
                        if matches!(
                            err.kind(),
                            ErrorKind::NotFound | ErrorKind::PermissionDenied
                        ) =>
                    {
                        continue;
                    }
                    Err(err) => {
                        return Err(err)
                            .with_context(|| format!("inspecting {}", cur.join(&name).display()));
                    }
                };
                match fs::symlink_metadata(cur.join(&swapped)) {
                    Ok(m2) => {
                        probed = Some(FsCapabilities {
                            ignore_case: (m1.dev(), m1.ino()) == (m2.dev(), m2.ino()),
                            precompose_unicode: true,
                        });
                        break;
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        probed = Some(FsCapabilities {
                            ignore_case: false,
                            precompose_unicode: true,
                        });
                        break;
                    }
                    Err(err) if err.kind() == ErrorKind::PermissionDenied => continue,
                    Err(err) => {
                        return Err(err).with_context(|| {
                            format!("inspecting {}", cur.join(&swapped).display())
                        });
                    }
                }
            }
        }
        if probed.is_some() {
            break;
        }
        if let Some(parent) = cur.parent()
            && let Some(name) = cur.file_name().and_then(|n| n.to_str())
        {
            let swapped = swap_case(name);
            if swapped != name
                && let Ok(parent_meta) = fs::symlink_metadata(parent)
                && parent_meta.dev() == target_dev
            {
                match fs::symlink_metadata(parent.join(&swapped)) {
                    Ok(m2) => {
                        probed = Some(FsCapabilities {
                            ignore_case: (cur_meta.dev(), cur_meta.ino()) == (m2.dev(), m2.ino()),
                            precompose_unicode: true,
                        });
                        break;
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        probed = Some(FsCapabilities {
                            ignore_case: false,
                            precompose_unicode: true,
                        });
                        break;
                    }
                    Err(err) if err.kind() == ErrorKind::PermissionDenied => {}
                    Err(err) => {
                        return Err(err).with_context(|| {
                            format!("inspecting {}", parent.join(&swapped).display())
                        });
                    }
                }
            }
        }
    }
    let caps = probed.unwrap_or_default();
    if let Ok(mut guard) = cache.lock() {
        guard.insert(target_dev, caps);
    }
    Ok(caps)
}

pub(crate) fn normalize_fs_segment(segment: &str, caps: FsCapabilities) -> String {
    if caps.precompose_unicode {
        let nfc = ComposingNormalizerBorrowed::new_nfc().normalize(segment);
        if caps.ignore_case {
            nfc.to_lowercase()
        } else {
            nfc.into_owned()
        }
    } else if caps.ignore_case {
        segment.to_lowercase()
    } else {
        segment.to_owned()
    }
}

pub(crate) fn fs_key_path(path: &Path, caps: FsCapabilities) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(os) => match os.to_str() {
                Some(text) => out.push(OsString::from(normalize_fs_segment(text, caps))),
                None => out.push(os),
            },
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(crate) fn entry_identity(path: &Path) -> Result<EntryIdentity> {
    let mut current = path;
    let mut missing = Vec::new();
    let (mut resolved, caps, non_dir_ancestor) = loop {
        match fs::symlink_metadata(current) {
            Ok(meta) if missing.is_empty() && meta.is_symlink() => {
                let parent = current.parent().context("missing link parent")?;
                let name = current.file_name().context("missing link name")?;
                let canon_parent = dunce::canonicalize(parent)
                    .with_context(|| format!("resolving {}", parent.display()))?;
                let caps = fs_capabilities(&canon_parent)?;
                break (canon_parent.join(name), caps, false);
            }
            Ok(meta) => {
                let non_dir = !missing.is_empty() && !meta.is_dir();
                let canon = dunce::canonicalize(current)
                    .with_context(|| format!("resolving {}", current.display()))?;
                let caps_dir = if meta.is_dir() {
                    canon.as_path()
                } else {
                    canon.parent().unwrap_or(canon.as_path())
                };
                let caps = fs_capabilities(caps_dir)?;
                break (canon, caps, non_dir);
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                missing.push(
                    current
                        .file_name()
                        .with_context(|| format!("unresolved path {}", path.display()))?,
                );
                current = current.parent().context("missing parent directory")?;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("resolving {}", current.display()));
            }
        }
    };
    resolved.extend(missing.into_iter().rev());
    let key = fs_key_path(&resolved, caps);
    Ok(EntryIdentity {
        resolved,
        key,
        non_dir_ancestor,
    })
}

pub(crate) fn entry_path(path: &Path) -> Result<PathBuf> {
    Ok(entry_identity(path)?.resolved)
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

fn nullable_to_any_of(schema: &mut Schema) {
    let Some(types) = schema.remove("type").and_then(|value| match value {
        serde_json::Value::Array(types)
            if types.len() > 1 && types.iter().any(|item| item == "null") =>
        {
            Some(types)
        }
        other => {
            schema.insert("type".to_string(), other);
            None
        }
    }) else {
        return;
    };
    let non_null: Vec<serde_json::Value> = types.into_iter().filter(|t| t != "null").collect();
    if non_null.is_empty() {
        schema.insert(
            "type".to_string(),
            serde_json::Value::String("null".to_string()),
        );
        return;
    }
    let mut branch = serde_json::Map::new();
    if non_null.len() == 1 {
        if let Some(single) = non_null.into_iter().next() {
            branch.insert("type".to_string(), single);
        }
    } else {
        branch.insert("type".to_string(), serde_json::Value::Array(non_null));
    }
    if let Some(obj) = schema.as_object_mut() {
        for key in [
            "minimum",
            "maximum",
            "exclusiveMinimum",
            "exclusiveMaximum",
            "format",
            "items",
            "properties",
            "required",
            "additionalProperties",
            "minLength",
            "maxLength",
            "pattern",
            "minItems",
            "maxItems",
        ] {
            if let Some(val) = obj.remove(key) {
                branch.insert(key.to_string(), val);
            }
        }
    }
    let mut null_branch = serde_json::Map::new();
    null_branch.insert(
        "type".to_string(),
        serde_json::Value::String("null".to_string()),
    );
    schema.insert(
        "anyOf".to_string(),
        serde_json::Value::Array(vec![
            serde_json::Value::Object(branch),
            serde_json::Value::Object(null_branch),
        ]),
    );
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

#[derive(Debug)]
struct CompiledBoundary {
    name: String,
    from: GlobSet,
    deny: GlobSet,
    transitive: bool,
    ignore_type_only: bool,
}

pub struct CompiledBoundaryRule<'a> {
    pub name: &'a str,
    pub from: &'a GlobSet,
    pub deny: &'a GlobSet,
    pub ignore_type_only: bool,
}

#[derive(Debug)]
struct CompiledSingleOwner {
    name: String,
    paths: GlobSet,
    owner: GlobSet,
    owner_pattern: String,
    kinds: Vec<SymbolKind>,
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
    pub fn recommended() -> Config {
        Config {
            exclude: Vec::new(),
            source_path: PathBuf::new(),
            source_digest: None,
            boundaries: Vec::new(),
            single_owner: Vec::new(),
            coupling: Coupling::default(),
            history: HistoryConfig::default(),
            session_start: SessionStartConfig::default(),
            pagerank: PageRankConfig::default(),
            compiled: Vec::new(),
            compiled_single_owner: Vec::new(),
            excluded_authors: None,
        }
    }

    pub fn find_path(root: &Path) -> Result<Option<PathBuf>> {
        for name in [CONFIG_FILE, LOCAL_CONFIG_FILE] {
            let path = root.join(name);
            match path.symlink_metadata() {
                Ok(_) => return Ok(Some(path)),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error).with_context(|| format!("inspecting {}", path.display()));
                }
            }
        }
        Ok(None)
    }

    pub(crate) fn verify_source(&self, root: &Path) -> Result<()> {
        let Some(expected) = self.source_digest else {
            return Ok(());
        };
        if Self::find_path(root)?.as_ref() != Some(&self.source_path)
            || blake3::hash(
                &fs::read(&self.source_path)
                    .with_context(|| format!("reading {}", self.source_path.display()))?,
            ) != expected
        {
            bail!("repository configuration changed during index preparation; retry sync");
        }
        Ok(())
    }

    pub fn load(root: &Path) -> Result<Config> {
        let path = Self::find_path(root)?.ok_or_else(|| MissingConfig {
            path: root.join(CONFIG_FILE),
        })?;
        let text =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        Config::parse(&path, &text)
            .with_context(|| format!("invalid configuration at {}", path.display()))
    }

    pub fn parse(path: &Path, text: &str) -> Result<Config> {
        let mut config: Config =
            toml::from_str(text).with_context(|| format!("parsing {}", path.display()))?;
        config.source_path = path.to_path_buf();
        config.source_digest = Some(blake3::hash(text.as_bytes()));
        if config.coupling.min_coupling > 100 {
            bail!(
                "{}: coupling.min_coupling must be <= 100, got {}",
                path.display(),
                config.coupling.min_coupling
            );
        }
        if config.coupling.max_coupling > 100 {
            bail!(
                "{}: coupling.max_coupling must be <= 100, got {}",
                path.display(),
                config.coupling.max_coupling
            );
        }
        if config.coupling.min_coupling > config.coupling.max_coupling {
            bail!(
                "{}: coupling.min_coupling ({}) must be <= coupling.max_coupling ({})",
                path.display(),
                config.coupling.min_coupling,
                config.coupling.max_coupling
            );
        }
        if !config.pagerank.alpha.is_finite()
            || config.pagerank.alpha <= 0.0
            || config.pagerank.alpha >= 1.0
        {
            bail!(
                "{}: pagerank.alpha must be strictly between 0 and 1, got {}",
                path.display(),
                config.pagerank.alpha
            );
        }
        if config.pagerank.max_iter == 0 {
            bail!("{}: pagerank.max_iter must be >= 1", path.display());
        }
        if !config.pagerank.tol.is_finite() || config.pagerank.tol <= 0.0 {
            bail!(
                "{}: pagerank.tol must be a finite number > 0, got {}",
                path.display(),
                config.pagerank.tol
            );
        }
        config.compiled = config
            .boundaries
            .iter()
            .map(|r| {
                Ok(CompiledBoundary {
                    name: r.name.clone(),
                    from: globset(&r.from)?,
                    deny: globset(&r.deny)?,
                    transitive: r.transitive,
                    ignore_type_only: r.ignore_type_only,
                })
            })
            .collect::<Result<_>>()?;
        config.compiled_single_owner = config
            .single_owner
            .iter()
            .map(|r| {
                if r.owner.trim().is_empty() {
                    bail!(
                        "{}: single_owner.{}.owner must not be empty",
                        path.display(),
                        r.name
                    );
                }
                Ok(CompiledSingleOwner {
                    name: r.name.clone(),
                    paths: globset(&r.paths)?,
                    owner: globset(std::slice::from_ref(&r.owner))?,
                    owner_pattern: r.owner.clone(),
                    kinds: r.kinds.clone(),
                })
            })
            .collect::<Result<_>>()?;
        if !config.history.exclude_authors.is_empty() {
            config.excluded_authors = Some(globset(&config.history.exclude_authors)?);
        }
        Ok(config)
    }

    pub fn has_transitive_boundaries(&self) -> bool {
        self.compiled.iter().any(|r| r.transitive)
    }

    pub fn transitive_boundaries(&self) -> impl Iterator<Item = CompiledBoundaryRule<'_>> {
        self.compiled
            .iter()
            .filter(|r| r.transitive)
            .map(|r| CompiledBoundaryRule {
                name: r.name.as_str(),
                from: &r.from,
                deny: &r.deny,
                ignore_type_only: r.ignore_type_only,
            })
    }

    pub fn violated_rules(&self, from: &str, to: &str, type_only: bool) -> Vec<&str> {
        self.compiled
            .iter()
            .filter(|r| {
                (!type_only || !r.ignore_type_only) && r.from.is_match(from) && r.deny.is_match(to)
            })
            .map(|r| r.name.as_str())
            .collect()
    }

    pub fn violated_single_owner_rules(&self, path: &str, kind: SymbolKind) -> Vec<(&str, &str)> {
        self.compiled_single_owner
            .iter()
            .filter(|r| {
                r.paths.is_match(path)
                    && !r.owner.is_match(path)
                    && (r.kinds.is_empty() || r.kinds.contains(&kind))
            })
            .map(|r| (r.name.as_str(), r.owner_pattern.as_str()))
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
    use std::{io::ErrorKind, path::Path};

    use anyhow::{Context, Result, bail};

    use super::{BoundaryRule, CONFIG_FILE, Config, Coupling};

    #[test]
    fn config_rejects_unknown_keys_and_defaults_omitted_keys() -> Result<()> {
        let Err(err) = toml::from_str::<Config>("hub = 3") else {
            bail!("expected unknown key error");
        };
        if !err.to_string().contains("unknown field") {
            bail!("unexpected error: {err}");
        }
        let recommended = toml::to_string(&Config::recommended())?;
        let without_pagerank = recommended.replace("[pagerank]", "[unused]");
        let Err(err) = toml::from_str::<Config>(&without_pagerank) else {
            bail!("expected unknown section error");
        };
        if !err.to_string().contains("unknown field `unused`") {
            bail!("unexpected error: {err}");
        }
        let partial: Config = toml::from_str("")?;
        if partial.coupling != Coupling::default() {
            bail!("unexpected coupling default");
        }
        if partial.history.max_commits != 10_000 {
            bail!("unexpected max_commits: {}", partial.history.max_commits);
        }
        if partial.session_start.hubs != 10 {
            bail!("unexpected hubs: {}", partial.session_start.hubs);
        }
        if (partial.pagerank.alpha - 0.85).abs() >= 1e-12 {
            bail!("unexpected alpha: {}", partial.pagerank.alpha);
        }
        Ok(())
    }

    #[test]
    fn boundary_globs_do_not_cross_directories_with_single_star() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut config = Config::recommended();
        config.boundaries.push(BoundaryRule {
            name: "ui-no-db".into(),
            from: vec!["src/ui/*".into()],
            deny: vec!["src/db/**".into()],
            transitive: false,
            ignore_type_only: false,
        });
        std::fs::write(dir.path().join(CONFIG_FILE), toml::to_string(&config)?)?;
        let c = Config::load(dir.path())?;
        if c.violated_rules("src/ui/card.ts", "src/db/client.ts", false) != vec!["ui-no-db"] {
            bail!("expected ui-no-db violation");
        }
        if !c
            .violated_rules("src/ui/nested/card.ts", "src/db/client.ts", false)
            .is_empty()
        {
            bail!("single star should not cross directories");
        }
        if !c
            .violated_rules("src/ui/card.ts", "src/api/client.ts", false)
            .is_empty()
        {
            bail!("unexpected violation on api import");
        }
        Ok(())
    }

    #[test]
    fn boundary_rule_supports_transitive_and_ignore_type_only_flags() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join(CONFIG_FILE),
            concat!(
                "[[boundaries]]\n",
                "name = \"portal-runtime\"\n",
                "from = [\"src/views/portal/**\"]\n",
                "deny = [\"src/engines/metrics*\"]\n",
                "transitive = true\n",
                "ignore_type_only = true\n\n",
                "[[boundaries]]\n",
                "name = \"portal-all\"\n",
                "from = [\"src/views/portal/**\"]\n",
                "deny = [\"src/engines/metrics*\"]\n",
            ),
        )?;
        let c = Config::load(dir.path())?;
        if !c.has_transitive_boundaries() {
            bail!("expected transitive boundary flag");
        }
        if c.violated_rules("src/views/portal/p.tsx", "src/engines/metrics.ts", true)
            != vec!["portal-all"]
        {
            bail!("ignore_type_only rule should skip type-only imports");
        }
        if c.violated_rules("src/views/portal/p.tsx", "src/engines/metrics.ts", false)
            != vec!["portal-runtime", "portal-all"]
        {
            bail!("runtime import should trigger both rules");
        }
        Ok(())
    }

    #[test]
    fn config_rejects_out_of_range_numeric_bounds() -> Result<()> {
        let invalid_cases = [
            "[pagerank]\nalpha = 0.0\n",
            "[pagerank]\nalpha = 1.0\n",
            "[pagerank]\nalpha = -0.5\n",
            "[pagerank]\nalpha = 1.5\n",
            "[pagerank]\nalpha = nan\n",
            "[pagerank]\nalpha = inf\n",
            "[pagerank]\nmax_iter = 0\n",
            "[pagerank]\ntol = 0.0\n",
            "[pagerank]\ntol = -1e-6\n",
            "[pagerank]\ntol = nan\n",
            "[coupling]\nmin_coupling = 101\n",
            "[coupling]\nmax_coupling = 101\n",
            "[coupling]\nmin_coupling = 80\nmax_coupling = 50\n",
        ];
        for raw in invalid_cases {
            let dir = tempfile::tempdir()?;
            std::fs::write(dir.path().join(CONFIG_FILE), raw)?;
            if Config::load(dir.path()).is_ok() {
                bail!("expected Config::load to reject:\n{raw}");
            }
        }
        Ok(())
    }

    #[test]
    fn docs_config_schema_is_current() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/_generated/config.schema.json");
        let expected = format!("{}\n", super::config_schema_json()?);
        let on_disk = match std::fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
        };
        let matches = match on_disk.as_deref() {
            Some(disk) => {
                let a: serde_json::Value = serde_json::from_str(disk)?;
                let b: serde_json::Value = serde_json::from_str(&expected)?;
                a == b
            }
            None => false,
        };
        if !matches {
            if std::env::var_os("CODEMAP_UPDATE_DOCS").is_some() {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, expected)?;
            } else {
                bail!(
                    "stale config schema {} (rerun with CODEMAP_UPDATE_DOCS=1)",
                    path.display()
                );
            }
        }
        Ok(())
    }
}
