use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, anyhow};
use rayon::iter::{IntoParallelIterator, IntoParallelRefIterator, ParallelIterator};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::{
    graph::Graph,
    lang::{js, tags},
    owners::CodeOwners,
    repo::{self, Lang, Repo, rel_string},
    resolve::{go, python, rust},
    store::{ImportKind, Store, acquire_file_lock, delete_meta, get_meta, set_meta},
};

pub(crate) mod cohesion;

pub struct Lines {
    starts: Vec<usize>,
}

impl Lines {
    pub fn new(src: &str) -> Lines {
        Lines {
            starts: std::iter::once(0)
                .chain(src.match_indices('\n').map(|(i, _)| i + 1))
                .collect(),
        }
    }

    fn index(&self, byte: usize) -> usize {
        self.starts
            .partition_point(|&s| s <= byte)
            .saturating_sub(1)
    }

    pub fn line_of(&self, byte: usize) -> u32 {
        u32::try_from(self.index(byte) + 1).unwrap_or(u32::MAX)
    }

    pub fn text<'a>(&self, src: &'a str, byte: usize) -> &'a str {
        let i = self.index(byte);
        let start = self.starts.get(i).copied().unwrap_or(0);
        let end = self
            .starts
            .get(i + 1)
            .map_or(src.len(), |e| e.saturating_sub(1));
        src.get(start..end)
            .unwrap_or_default()
            .trim_end_matches('\r')
    }
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
    strum::Display,
    strum::EnumString,
    strum::IntoStaticStr,
    strum::VariantNames,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[schemars(
    description = "What a definition declares. Its text form is the `kind` column of `symbols` and the value that\nthe `kind` filter of `symbols` and `symbol_search` accepts."
)]
pub enum SymbolKind {
    Class,
    Function,
    Method,
    Interface,
    Type,
    Enum,
    Namespace,
    Variable,
    Struct,
    Union,
    Trait,
    Module,
    Macro,
    #[schemars(description = "A Python module-level constant (tree-sitter-python `tags.scm`).")]
    Constant,
}

#[derive(Clone)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub line: u32,
    pub end_line: u32,
    pub exported: bool,
    pub test_only: bool,
    pub signature: String,
    pub body_hash: String,
}

const MIN_NORMALIZED_BODY_BYTES: usize = 48;
const MIN_NORMALIZED_TYPE_BODY_BYTES: usize = 96;

#[derive(Default)]
pub struct BodySyntax {
    comments: Vec<std::ops::Range<usize>>,
    literals: Vec<std::ops::Range<usize>>,
}

impl BodySyntax {
    pub fn new(
        comments: Vec<std::ops::Range<usize>>,
        mut literals: Vec<std::ops::Range<usize>>,
    ) -> BodySyntax {
        let mut comments = comments;
        comments.sort_unstable_by_key(|range| range.start);
        literals.sort_unstable_by(|a, b| a.start.cmp(&b.start).then_with(|| b.end.cmp(&a.end)));
        let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(literals.len());
        for range in literals.into_iter().filter(|range| range.start < range.end) {
            if let Some(last) = merged.last_mut()
                && range.start < last.end
            {
                last.end = last.end.max(range.end);
                continue;
            }
            merged.push(range);
        }
        BodySyntax {
            comments,
            literals: merged,
        }
    }

    fn range_at(
        ranges: &[std::ops::Range<usize>],
        offset: usize,
    ) -> Option<&std::ops::Range<usize>> {
        let next = ranges.partition_point(|range| range.start <= offset);
        if next > 0 {
            let previous = &ranges[next - 1];
            if previous.end > offset {
                return Some(previous);
            }
        }
        ranges.get(next).filter(|range| range.start == offset)
    }

    pub fn normalized_body_hash(
        &self,
        src: &str,
        decl_range: std::ops::Range<usize>,
        name_range: std::ops::Range<usize>,
        kind: SymbolKind,
    ) -> String {
        if src.get(decl_range.clone()).is_none() {
            return String::new();
        }
        let mask_name = name_range.start >= decl_range.start
            && name_range.end <= decl_range.end
            && name_range.start < name_range.end;
        let mut out = String::with_capacity(decl_range.len());
        let mut i = decl_range.start;
        let mut pending_space = false;
        while i < decl_range.end {
            if mask_name && i == name_range.start {
                if pending_space && !out.is_empty() {
                    out.push(' ');
                }
                pending_space = false;
                out.push_str("<SYM>");
                i = name_range.end;
                continue;
            }
            if let Some(comment) = Self::range_at(&self.comments, i) {
                i = comment.end.min(decl_range.end);
                pending_space = true;
                continue;
            }
            if let Some(literal) = Self::range_at(&self.literals, i) {
                if pending_space && !out.is_empty() {
                    out.push(' ');
                }
                pending_space = false;
                let next_comment = self.comments.partition_point(|range| range.start <= i);
                let end = self
                    .comments
                    .get(next_comment)
                    .map_or(literal.end, |comment| literal.end.min(comment.start))
                    .min(decl_range.end);
                if end > i {
                    out.push_str(src.get(i..end).unwrap_or_default());
                    i = end;
                    continue;
                }
            }
            let b = src.as_bytes()[i];
            if b.is_ascii_whitespace() {
                pending_space = true;
                i += 1;
                continue;
            }
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            let next = src
                .get(i..)
                .and_then(|rest| rest.chars().next())
                .map_or(1, char::len_utf8);
            out.push_str(src.get(i..i + next).unwrap_or_default());
            i += next;
        }
        let min_bytes = match kind {
            SymbolKind::Type | SymbolKind::Interface => MIN_NORMALIZED_TYPE_BODY_BYTES,
            _ => MIN_NORMALIZED_BODY_BYTES,
        };
        if out.len() < min_bytes {
            return String::new();
        }
        blake3::hash(out.as_bytes()).to_hex().to_string()
    }
}

#[derive(Debug)]
pub struct Import {
    pub specifier: String,
    pub target: Option<String>,
    pub kind: ImportKind,
    pub line: u32,
    pub external: bool,
    pub weight: u32,
    pub symbols: String,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, strum::Display, strum::EnumString, strum::IntoStaticStr,
)]
#[strum(serialize_all = "snake_case")]
pub enum RustItemKind {
    Mod,
    ModPath,
    Use,
    Path,
    BinExe,
    Include,
    ManifestInclude,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RustInlineMod {
    pub name: String,
    pub path: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RustItem {
    pub kind: RustItemKind,
    pub inline: Vec<RustInlineMod>,
    pub text: String,
    pub line: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PythonItem {
    pub module: String,
    pub names: Vec<String>,
    pub level: u32,
    pub type_only: bool,
    pub line: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GoItem {
    pub path: String,
    pub embed: bool,
    pub line: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: u32,
    pub reason: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Forwarder {
    pub name: String,
    pub line: u32,
    pub callee: String,
    pub specifier: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportBinding {
    pub name: String,
    pub origin: String,
    pub line: u32,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    strum::Display,
    strum::EnumString,
    strum::IntoStaticStr,
)]
#[strum(serialize_all = "snake_case")]
pub enum IndirectionKind {
    Alias,
    TypeAssertion,
    ReExport,
    GlobImport,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Indirection {
    pub kind: IndirectionKind,
    pub name: String,
    pub specifier: String,
    pub line: u32,
}

pub struct Extracted {
    pub(crate) bindings: cohesion::Bindings,
    pub(crate) callable_variables: BTreeSet<String>,
    pub parsed: bool,
    pub unparsed_reason: Option<String>,
    pub parse_errors: Vec<ParseError>,
    pub has_tests: bool,
    pub go_is_main: bool,
    pub symbols: Vec<Symbol>,
    pub imports: Vec<Import>,
    pub forwarders: Vec<Forwarder>,
    pub indirections: Vec<Indirection>,
    pub import_bindings: Vec<ImportBinding>,
    pub skeleton: Option<String>,
    pub rust_items: Vec<RustItem>,
    pub python_items: Vec<PythonItem>,
    pub go_items: Vec<GoItem>,
}

impl Extracted {
    pub fn unparsed(reason: &str) -> Extracted {
        Extracted {
            bindings: cohesion::Bindings::Incomplete,
            callable_variables: BTreeSet::new(),
            parsed: false,
            unparsed_reason: Some(reason.to_string()),
            parse_errors: Vec::new(),
            has_tests: false,
            go_is_main: false,
            symbols: Vec::new(),
            imports: Vec::new(),
            forwarders: Vec::new(),
            indirections: Vec::new(),
            import_bindings: Vec::new(),
            skeleton: None,
            rust_items: Vec::new(),
            python_items: Vec::new(),
            go_items: Vec::new(),
        }
    }
}

pub struct Extractors {
    resolvers: js::Resolvers,
    tags: tags::Configs,
}

impl Extractors {
    pub fn new() -> Result<Extractors> {
        Ok(Extractors {
            resolvers: js::Resolvers::default(),
            tags: tags::Configs::new()?,
        })
    }

    fn extract(
        &self,
        repo: &Repo,
        lang: Lang,
        abs: &Path,
        bytes: &[u8],
        js_workspaces: &HashMap<String, js::WorkspacePkg>,
        worker: &mut tags::Worker,
    ) -> Result<Extracted> {
        let Ok(src) = std::str::from_utf8(bytes) else {
            return Ok(Extracted::unparsed("non-utf8"));
        };
        match lang {
            Lang::TypeScript | Lang::JavaScript => {
                js::extract(abs, &repo.root, src, &self.resolvers, js_workspaces)
            }
            Lang::Rust | Lang::Python | Lang::Go => {
                tags::extract(lang, abs, src, &self.tags, worker)
            }
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct SyncReport {
    #[schemars(description = "AST-indexed source files in the index after the sync.")]
    pub files: usize,
    #[schemars(
        description = "All non-ignored work-tree files tracked in the index after the sync."
    )]
    pub tracked_files: usize,
    #[schemars(description = "Indexed source files that failed to parse (`parsed = 0`).")]
    pub unparsed: usize,
    #[schemars(description = "Files extracted in this sync.")]
    pub extracted: usize,
    #[schemars(description = "Files removed from the index in this sync.")]
    pub removed: usize,
    #[schemars(
        description = "Conditions that limit the index, such as failed cargo metadata or shallow git history."
    )]
    pub notes: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    mtime_ns: i64,
    size: i64,
}

struct Stored {
    stamp: Stamp,
    hash: Vec<u8>,
    extractor: Option<String>,
}

struct Candidate {
    rel: String,
    abs: PathBuf,
    lang: Option<Lang>,
    stamp: Stamp,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, strum::Display)]
#[strum(serialize_all = "lowercase")]
pub enum ManifestKind {
    Npm,
    Cargo,
    Python,
    Go,
}

impl ManifestKind {
    pub(crate) fn from_name(name: &str) -> Option<ManifestKind> {
        Some(match name {
            "package.json" => ManifestKind::Npm,
            "Cargo.toml" => ManifestKind::Cargo,
            "pyproject.toml" => ManifestKind::Python,
            "go.mod" | "go.work" => ManifestKind::Go,
            _ => return None,
        })
    }

    fn for_lang(lang: Lang) -> Option<ManifestKind> {
        match lang {
            Lang::TypeScript | Lang::JavaScript => Some(ManifestKind::Npm),
            Lang::Rust => Some(ManifestKind::Cargo),
            Lang::Python => Some(ManifestKind::Python),
            Lang::Go => Some(ManifestKind::Go),
        }
    }
}

pub struct Manifest {
    pub rel: String,
    pub kind: ManifestKind,
    stamp: String,
}

pub struct ConfigFile {
    pub rel: String,
    stamp: String,
}

pub struct Scan {
    candidates: Vec<Candidate>,
    pub manifests: Vec<Manifest>,
    pub ts_configs: Vec<ConfigFile>,
    pub jest_configs: Vec<ConfigFile>,
    notes: Vec<String>,
}

pub(crate) fn is_ts_config_name(name: &str) -> bool {
    name == "tsconfig.json"
        || name == "jsconfig.json"
        || (name.starts_with("tsconfig.") && name.ends_with(".json"))
}

fn is_jest_config_name(name: &str) -> bool {
    matches!(
        name,
        "jest.config.json"
            | "jest.config.js"
            | "jest.config.ts"
            | "jest.config.mjs"
            | "jest.config.cjs"
            | "jest.config.mts"
            | "jest.config.cts"
    )
}

fn stamp(meta: &std::fs::Metadata) -> Result<Stamp> {
    let mtime_ns = match meta.modified()?.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos())?,
        Err(before) => -i64::try_from(before.duration().as_nanos())?,
    };
    Ok(Stamp {
        mtime_ns,
        size: i64::try_from(meta.len())?,
    })
}

pub fn scan(repo: &Repo) -> Result<Scan> {
    let mut overrides = ignore::overrides::OverrideBuilder::new(&repo.root);
    for pattern in &repo.config.exclude {
        overrides
            .add(&format!("!{pattern}"))
            .with_context(|| format!("invalid exclude pattern {pattern:?}"))?;
    }
    let has_vcs_boundary = repo
        .root
        .ancestors()
        .any(|dir| dir.join(".git").exists() || dir.join(".jj").exists());
    let walker = ignore::WalkBuilder::new(&repo.root)
        .hidden(false)
        .require_git(has_vcs_boundary)
        .filter_entry(|entry| entry.file_name() != ".git")
        .overrides(overrides.build()?)
        .build();
    let (mut candidates, mut manifests, mut ts_configs, mut jest_configs, mut notes) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for entry in walker {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                notes.push(format!("skipped during walk: {e}"));
                continue;
            }
        };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let abs = entry.into_path();
        let Some(rel) = abs.strip_prefix(&repo.root).ok().and_then(rel_string) else {
            notes.push(format!(
                "skipped a path that is not UTF-8: {}",
                abs.display()
            ));
            continue;
        };
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        let meta = match std::fs::metadata(&abs) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e).with_context(|| format!("reading metadata of {rel}")),
        };
        let stamp = stamp(&meta)?;
        if let Some(kind) = ManifestKind::from_name(name) {
            manifests.push(Manifest {
                rel: rel.clone(),
                kind,
                stamp: format!("{rel}:{}:{}", stamp.mtime_ns, stamp.size),
            });
        } else if is_ts_config_name(name) {
            ts_configs.push(ConfigFile {
                rel: rel.clone(),
                stamp: format!("{rel}:{}:{}", stamp.mtime_ns, stamp.size),
            });
        } else if is_jest_config_name(name) {
            jest_configs.push(ConfigFile {
                rel: rel.clone(),
                stamp: format!("{rel}:{}:{}", stamp.mtime_ns, stamp.size),
            });
        }
        let lang = Lang::from_path(&abs);
        candidates.push(Candidate {
            rel,
            abs,
            lang,
            stamp,
        });
    }
    manifests.sort_by(|a, b| a.rel.cmp(&b.rel));
    ts_configs.sort_by(|a, b| a.rel.cmp(&b.rel));
    jest_configs.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(Scan {
        candidates,
        manifests,
        ts_configs,
        jest_configs,
        notes,
    })
}

enum Work {
    Touch {
        rel: String,
        stamp: Stamp,
    },
    TrackNonCode {
        rel: String,
        stamp: Stamp,
        is_new: bool,
    },
    Extract {
        rel: String,
        lang: Lang,
        stamp: Stamp,
        hash: Vec<u8>,
        is_new: bool,
        content_changed: bool,
        x: Box<Extracted>,
    },
    Vanished(String),
}

fn fingerprint<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let mut h = blake3::Hasher::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update(b"\n");
    }
    h.finalize().to_hex().to_string()
}

fn gitattributes_stamp(repo: &Repo) -> Result<String> {
    let mut s = String::new();
    let mut paths = vec![repo.root.join(".gitattributes")];
    if let Some(git_dir) = &repo.git_dir {
        paths.push(git_dir.join("info/attributes"));
    }
    for p in paths {
        let m = match std::fs::metadata(&p) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(|| format!("reading {}", p.display())),
        };
        let t =
            stamp(&m).with_context(|| format!("reading attributes stamp for {}", p.display()))?;
        s.push_str(&format!("{}:{}:{};", p.display(), t.mtime_ns, t.size));
    }
    Ok(s)
}

#[derive(Default)]
struct NpmPackages {
    workspaces: HashMap<String, js::WorkspacePkg>,
    jest_configs: Vec<js::JestRootConfig>,
    jest_notes: Vec<String>,
    errors: Vec<String>,
}

fn npm_packages_from_rels(
    root: &Path,
    mut rels: Vec<&str>,
    jest_config_files: &[&str],
) -> NpmPackages {
    rels.sort_by(|a, b| {
        a.matches('/')
            .count()
            .cmp(&b.matches('/').count())
            .then_with(|| a.cmp(b))
    });
    let mut out = NpmPackages::default();
    let mut jest_files_by_dir: HashMap<&str, Vec<&str>> = HashMap::new();
    for &cfg in jest_config_files {
        let dir = cfg.rsplit_once('/').map_or("", |(d, _)| d);
        jest_files_by_dir.entry(dir).or_default().push(cfg);
    }
    let mut pkg_jest_by_dir: HashMap<String, (bool, js::PackageJest)> = HashMap::new();
    let mut candidate_dirs: BTreeSet<String> = BTreeSet::new();
    for dir in jest_files_by_dir.keys() {
        candidate_dirs.insert((*dir).to_string());
    }
    for rel in rels {
        let abs = root.join(rel);
        let raw = match std::fs::read_to_string(&abs) {
            Ok(raw) => raw,
            Err(e) => {
                out.errors.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let pkg = match serde_json::from_str::<nodejs_package_json::PackageJson>(&raw) {
            Ok(pkg) => pkg,
            Err(e) => {
                out.errors.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let dir = rel
            .rsplit_once('/')
            .map_or_else(String::new, |(d, _)| d.to_string());
        let depends_on_jest = [&pkg.dependencies, &pkg.dev_dependencies]
            .into_iter()
            .flatten()
            .any(|deps| deps.contains_key("jest"));
        let pkg_jest = match js::parse_package_json_jest(&dir, &raw) {
            Ok(found) => found,
            Err(e) => {
                out.jest_notes.push(format!(
                    "{rel}: could not parse static `jest` config ({e}); using Jest defaults"
                ));
                js::PackageJest::None
            }
        };
        if depends_on_jest || !matches!(pkg_jest, js::PackageJest::None) {
            candidate_dirs.insert(dir.clone());
            pkg_jest_by_dir.insert(dir, (depends_on_jest, pkg_jest));
        }
        if let Some(name) = pkg.name.filter(|n| !n.is_empty())
            && let Some(dir) = abs.parent()
        {
            out.workspaces
                .entry(name)
                .or_insert_with(|| js::WorkspacePkg {
                    dir: dir.to_path_buf(),
                    has_exports: pkg.exports.is_some(),
                });
        }
    }
    for dir in candidate_dirs {
        let files = jest_files_by_dir
            .get(dir.as_str())
            .map_or(&[][..], Vec::as_slice);
        let json_cfg = files
            .iter()
            .copied()
            .find(|p| *p == "jest.config.json" || p.ends_with("/jest.config.json"));
        let dynamic_cfg = files
            .iter()
            .copied()
            .find(|p| !(*p == "jest.config.json" || p.ends_with("/jest.config.json")));
        let resolved = if let Some(rel) = json_cfg {
            match std::fs::read_to_string(root.join(rel))
                .map_err(anyhow::Error::from)
                .and_then(|raw| js::parse_jest_config_json(&dir, &raw))
            {
                Ok(cfg) => cfg,
                Err(e) => {
                    out.jest_notes.push(format!(
                        "{rel}: could not read static Jest config ({e}); using Jest defaults"
                    ));
                    js::JestRootConfig::defaults_for(dir.clone())
                }
            }
        } else if let Some(rel) = dynamic_cfg {
            out.jest_notes.push(format!(
                "{rel}: JavaScript/TypeScript Jest config cannot be read statically; using Jest defaults"
            ));
            js::JestRootConfig::defaults_for(dir.clone())
        } else {
            match pkg_jest_by_dir.remove(&dir) {
                Some((_, js::PackageJest::Config(cfg))) => cfg,
                Some((_, js::PackageJest::ConfigPath(path))) => {
                    match crate::repo::join_rel(&dir, &path) {
                        Some(target) if target.ends_with(".json") => {
                            match std::fs::read_to_string(root.join(&target))
                                .map_err(anyhow::Error::from)
                                .and_then(|raw| js::parse_jest_config_json(&dir, &raw))
                            {
                                Ok(cfg) => cfg,
                                Err(e) => {
                                    out.jest_notes.push(format!(
                                        "{target}: could not read static Jest config ({e}); using Jest defaults"
                                    ));
                                    js::JestRootConfig::defaults_for(dir.clone())
                                }
                            }
                        }
                        Some(target) => {
                            out.jest_notes.push(format!(
                                "{target}: JavaScript/TypeScript Jest config cannot be read statically; using Jest defaults"
                            ));
                            js::JestRootConfig::defaults_for(dir.clone())
                        }
                        None => {
                            out.jest_notes.push(format!(
                                "package.json jest config path {path:?} escapes repository root; using Jest defaults"
                            ));
                            js::JestRootConfig::defaults_for(dir.clone())
                        }
                    }
                }
                Some((_, js::PackageJest::None)) | None => {
                    js::JestRootConfig::defaults_for(dir.clone())
                }
            }
        };
        match js::JestMatcher::new(&resolved) {
            Ok(_) => out.jest_configs.push(resolved),
            Err(e) => {
                let label = if dir.is_empty() { "." } else { dir.as_str() };
                out.jest_notes.push(format!(
                    "{label}: invalid Jest config ({e}); using Jest defaults"
                ));
                out.jest_configs.push(js::JestRootConfig::defaults_for(dir));
            }
        }
    }
    out
}

fn npm_packages(root: &Path, manifests: &[Manifest], jest_configs: &[ConfigFile]) -> NpmPackages {
    let rels: Vec<&str> = manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Npm)
        .map(|m| m.rel.as_str())
        .collect();
    let cfgs: Vec<&str> = jest_configs.iter().map(|c| c.rel.as_str()).collect();
    npm_packages_from_rels(root, rels, &cfgs)
}

fn build_js_workspaces_from_db(
    root: &Path,
    conn: &Connection,
) -> Result<HashMap<String, js::WorkspacePkg>> {
    let rels: Vec<String> = conn
        .prepare("SELECT path FROM files WHERE path = 'package.json' OR path LIKE '%/package.json' ORDER BY path")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let refs: Vec<&str> = rels.iter().map(String::as_str).collect();
    Ok(npm_packages_from_rels(root, refs, &[]).workspaces)
}

pub fn manifests_from_db(conn: &Connection) -> Result<Vec<Manifest>> {
    let mut stmt = conn.prepare(
        "SELECT path FROM files
         WHERE path IN ('package.json', 'Cargo.toml', 'pyproject.toml', 'go.mod', 'go.work')
            OR path LIKE '%/package.json'
            OR path LIKE '%/Cargo.toml'
            OR path LIKE '%/pyproject.toml'
            OR path LIKE '%/go.mod'
            OR path LIKE '%/go.work'
         ORDER BY path",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        let rel = row?;
        let name = rel.rsplit_once('/').map_or(rel.as_str(), |(_, n)| n);
        if let Some(kind) = ManifestKind::from_name(name) {
            out.push(Manifest {
                rel,
                kind,
                stamp: String::new(),
            });
        }
    }
    Ok(out)
}

pub fn cached_jest_configs(conn: &Connection) -> Result<Vec<js::JestRootConfig>> {
    get_meta(conn, "jest_configs")?.map_or(Ok(Vec::new()), |json| Ok(serde_json::from_str(&json)?))
}

pub struct Indexer {
    extractors: Extractors,
    sync: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
}

impl Indexer {
    pub fn new() -> Result<Indexer> {
        Ok(Indexer {
            extractors: Extractors::new()?,
            sync: Mutex::new(HashMap::new()),
        })
    }

    pub fn extractors(&self) -> &Extractors {
        &self.extractors
    }

    pub fn synced_store(&self, repo: &Repo) -> Result<Store> {
        let mut store = Store::open(&repo.db_path)?;
        let sync_lock = {
            let mut locks = self
                .sync
                .lock()
                .map_err(|_| anyhow!("the sync lock table is poisoned"))?;
            Arc::clone(locks.entry(repo.root.clone()).or_default())
        };
        let _guard = sync_lock
            .lock()
            .map_err(|_| anyhow!("a previous sync panicked for {}", repo.root.display()))?;
        sync(repo, &mut store, &self.extractors)?;
        Ok(store)
    }
}

pub(crate) fn acquire_sync_lock(repo: &Repo) -> Result<std::fs::File> {
    let lock_path = repo.db_path.with_extension("sync.lock");
    acquire_file_lock(&lock_path)
}

pub fn sync(repo: &Repo, store: &mut Store, ex: &Extractors) -> Result<(SyncReport, Scan)> {
    let lock = acquire_sync_lock(repo)?;
    sync_tracking_changes(repo, store, ex, &lock, BTreeSet::new())
}

pub(crate) fn sync_tracking_changes(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    _lock: &std::fs::File,
    mut verify: BTreeSet<String>,
) -> Result<(SyncReport, Scan)> {
    let baseline = Store::open_snapshot(&repo.db_path)?;
    let seeded = get_meta(baseline.conn(), "aux_fingerprint")?.is_some();
    store.write(|tx| {
        let mut pending = pending_findings(tx)?;
        verify.extend(pending.keys().cloned());
        let (report, scan, changed) = sync_inner(repo, tx, ex, &mut verify)?;
        if changed.is_empty() || (!seeded && verify.is_empty()) {
            return Ok((report, scan));
        }
        if seeded {
            verify.extend(changed.iter().cloned());
        }
        let paths: Vec<_> = verify.into_iter().collect();
        let after = analyze_working_tree_paths(repo, tx, ex, &paths)?;
        let mut before = if after.is_empty() {
            Vec::new()
        } else {
            analyze_working_tree_paths(repo, baseline.conn(), ex, &paths)?
        };
        let mut outstanding = HashMap::new();
        for (path, ids) in &pending {
            for id in ids {
                outstanding
                    .entry(id.clone())
                    .or_insert_with(Vec::new)
                    .push(path.clone());
            }
        }
        let mut carried = HashMap::new();
        before.retain(|finding| {
            let id = finding.identity();
            if let Some(origin) = outstanding.get_mut(&id).and_then(Vec::pop) {
                carried.entry(id).or_insert_with(Vec::new).push(origin);
                return false;
            }
            true
        });
        pending.clear();
        for finding in introduced_findings(before, after) {
            let id = finding.identity();
            let chain = match &finding.kind {
                FindingKind::Boundary { chain, .. } => chain.as_slice(),
                FindingKind::Cycle { cycle } => cycle.as_slice(),
                _ => &[],
            };
            let origin = carried
                .get_mut(&id)
                .and_then(Vec::pop)
                .filter(|p| *p == finding.path || chain.contains(p))
                .or_else(|| {
                    chain
                        .iter()
                        .find(|p| changed.binary_search(p).is_ok())
                        .cloned()
                })
                .unwrap_or(finding.path);
            pending.entry(origin).or_default().push(id);
        }
        let mut receipts = BTreeMap::new();
        crate::store::load_finding_receipts(tx, &mut receipts)?;
        receipts
            .retain(|path, _| pending.contains_key(path) && changed.binary_search(path).is_err());
        crate::store::save_finding_receipts(tx, &receipts)?;
        if pending.is_empty() {
            delete_meta(tx, PENDING_FINDINGS_KEY)?;
        } else {
            set_meta(tx, PENDING_FINDINGS_KEY, &serde_json::to_string(&pending)?)?;
        }
        Ok((report, scan))
    })
}

const PENDING_FINDINGS_KEY: &str = "pending_findings";

pub(crate) fn pending_findings(conn: &Connection) -> Result<BTreeMap<String, Vec<String>>> {
    match get_meta(conn, PENDING_FINDINGS_KEY)? {
        Some(json) => serde_json::from_str(&json)
            .with_context(|| format!("parsing meta key {PENDING_FINDINGS_KEY}")),
        None => Ok(BTreeMap::new()),
    }
}

pub fn introduced_findings(
    before: Vec<ProposedFinding>,
    after: Vec<ProposedFinding>,
) -> Vec<ProposedFinding> {
    let mut remaining: HashMap<String, usize> = HashMap::new();
    for finding in before {
        *remaining.entry(finding.identity()).or_default() += 1;
    }
    let mut introduced = Vec::new();
    for finding in after {
        if let Some(count) = remaining.get_mut(&finding.identity())
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        introduced.push(finding);
    }
    introduced
}

fn sync_inner(
    repo: &Repo,
    tx: &Transaction<'_>,
    ex: &Extractors,
    verify: &mut BTreeSet<String>,
) -> Result<(SyncReport, Scan, Vec<String>)> {
    repo::ensure_config_schema(&repo.root)?;
    let sync_dirty = get_meta(tx, "sync_dirty")?.is_some();
    let scan = scan(repo)?;
    let mut existing: HashMap<String, Stored> = HashMap::new();
    {
        let mut stmt = tx.prepare("SELECT path, mtime_ns, size, hash, extractor FROM files")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            existing.insert(
                r.get(0)?,
                Stored {
                    stamp: Stamp {
                        mtime_ns: r.get(1)?,
                        size: r.get(2)?,
                    },
                    hash: r.get(3)?,
                    extractor: r.get(4)?,
                },
            );
        }
    }
    let present: HashSet<&str> = scan.candidates.iter().map(|c| c.rel.as_str()).collect();
    let removed: Vec<String> = existing
        .keys()
        .filter(|p| !present.contains(p.as_str()))
        .cloned()
        .collect();
    let extractor = extractor_identity()?;
    let other_extractor = |stored: &Stored| stored.extractor.as_deref() != Some(extractor);
    let changed: Vec<&Candidate> = scan
        .candidates
        .iter()
        .filter(|c| {
            existing.get(&c.rel).is_none_or(|stored| {
                stored.stamp != c.stamp
                    || (c.lang.is_some() && (other_extractor(stored) || verify.contains(&c.rel)))
            })
        })
        .collect();

    let manifests_fp = fingerprint(scan.manifests.iter().map(|m| m.stamp.as_str()));
    let cargo_fp = fingerprint(
        scan.manifests
            .iter()
            .filter(|m| m.kind == ManifestKind::Cargo)
            .map(|m| m.stamp.as_str()),
    );
    let go_fp = fingerprint(
        scan.manifests
            .iter()
            .filter(|m| m.kind == ManifestKind::Go)
            .map(|m| m.stamp.as_str()),
    );
    let py_fp = fingerprint(
        scan.manifests
            .iter()
            .filter(|m| m.kind == ManifestKind::Python)
            .map(|m| m.stamp.as_str()),
    );
    let js_cfg_fp = fingerprint(
        scan.manifests
            .iter()
            .filter(|m| m.kind == ManifestKind::Npm)
            .map(|m| m.stamp.as_str())
            .chain(scan.ts_configs.iter().map(|c| c.stamp.as_str()))
            .chain(scan.jest_configs.iter().map(|c| c.stamp.as_str())),
    );
    let attrs_fp = gitattributes_stamp(repo)?;
    let aux_fp =
        fingerprint([manifests_fp.as_str(), js_cfg_fp.as_str(), attrs_fp.as_str()].into_iter());
    let aux_changed = get_meta(tx, "aux_fingerprint")?.as_deref() != Some(aux_fp.as_str());
    let js_cfg_changed =
        get_meta(tx, "js_config_fingerprint")?.as_deref() != Some(js_cfg_fp.as_str());

    if !removed.is_empty() || !changed.is_empty() || aux_changed || sync_dirty {
        ex.resolvers.clear_cache();
    }

    let npm_read = changed
        .iter()
        .any(|c| matches!(c.lang, Some(Lang::TypeScript | Lang::JavaScript)))
        || js_cfg_changed
        || sync_dirty
        || !removed.is_empty();
    let NpmPackages {
        workspaces: js_workspaces,
        jest_configs,
        jest_notes,
        errors: npm_errors,
    } = if npm_read {
        npm_packages(&repo.root, &scan.manifests, &scan.jest_configs)
    } else {
        NpmPackages::default()
    };

    let work: Vec<Work> = changed
        .par_iter()
        .map_init(tags::Worker::default, |worker, c| -> Result<Work> {
            let stored = existing.get(&c.rel);
            let Some(lang) = c.lang else {
                return Ok(Work::TrackNonCode {
                    rel: c.rel.clone(),
                    stamp: c.stamp,
                    is_new: stored.is_none(),
                });
            };
            let bytes = match std::fs::read(&c.abs) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(Work::Vanished(c.rel.clone()));
                }
                Err(e) => return Err(e).with_context(|| format!("reading {}", c.rel)),
            };
            let hash = blake3::hash(&bytes).as_bytes().to_vec();
            if !stored.is_some_and(other_extractor) && stored.is_some_and(|s| s.hash == hash) {
                return Ok(Work::Touch {
                    rel: c.rel.clone(),
                    stamp: c.stamp,
                });
            }
            let x = ex
                .extract(repo, lang, &c.abs, &bytes, &js_workspaces, worker)
                .with_context(|| format!("extracting {}", c.rel))?;
            Ok(Work::Extract {
                rel: c.rel.clone(),
                lang,
                stamp: c.stamp,
                content_changed: stored.is_none_or(|s| s.hash != hash),
                hash,
                is_new: stored.is_none(),
                x: Box::new(x),
            })
        })
        .collect::<Result<_>>()?;

    let mut report = SyncReport {
        notes: scan.notes.clone(),
        ..SyncReport::default()
    };
    let mut touched_langs: HashSet<Lang> = HashSet::new();
    let mut changed_paths = removed.clone();
    let mut all_removed = removed.clone();
    let mut added_any = false;
    for lang in removed.iter().filter_map(|p| Lang::from_path(Path::new(p))) {
        touched_langs.insert(lang);
    }
    let structural = !removed.is_empty() || work.iter().any(|w| !matches!(w, Work::Touch { .. }));
    let needs_relink = structural || aux_changed || sync_dirty;
    if !removed.is_empty() || !work.is_empty() || needs_relink {
        {
            if needs_relink {
                set_meta(tx, "sync_dirty", "1")?;
            }
            for path in &removed {
                tx.execute("DELETE FROM files WHERE path = ?1", [path])?;
            }
            for w in &work {
                match w {
                    Work::Touch { rel, stamp } => {
                        tx.execute(
                            "UPDATE files SET mtime_ns = ?2, size = ?3 WHERE path = ?1",
                            params![rel, stamp.mtime_ns, stamp.size],
                        )?;
                    }
                    Work::TrackNonCode { rel, stamp, is_new } => {
                        write_non_code_file(tx, rel, *stamp)?;
                        if *is_new {
                            added_any = true;
                        }
                        changed_paths.push(rel.clone());
                    }
                    Work::Vanished(rel) => {
                        changed_paths.push(rel.clone());
                        tx.execute("DELETE FROM files WHERE path = ?1", [rel])?;
                        if let Some(lang) = Lang::from_path(Path::new(rel)) {
                            touched_langs.insert(lang);
                        }
                        all_removed.push(rel.clone());
                        report.removed += 1;
                    }
                    Work::Extract {
                        rel,
                        lang,
                        stamp,
                        hash,
                        is_new,
                        content_changed,
                        x,
                    } => {
                        write_file(tx, rel, *lang, *stamp, hash, extractor, x)?;
                        touched_langs.insert(*lang);
                        if *content_changed {
                            changed_paths.push(rel.clone());
                        }
                        if *is_new {
                            added_any = true;
                        }
                        report.extracted += 1;
                    }
                }
            }
        }
    }
    report.removed += removed.len();

    if !all_removed.is_empty() {
        let mut callers = tx.prepare(
            "SELECT DISTINCT f.path FROM imports i JOIN files f ON f.id = i.src
             WHERE i.target IN (SELECT value FROM json_each(?1))",
        )?;
        for path in callers.query_map([serde_json::to_string(&all_removed)?], |r| {
            r.get::<_, String>(0)
        })? {
            verify.insert(path?);
        }
    }
    if needs_relink {
        let has_lang = |lang: Lang| -> Result<bool> {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE lang = ?1)",
                [lang],
                |r| r.get::<_, bool>(0),
            )?)
        };
        if js_cfg_changed || sync_dirty || added_any || !all_removed.is_empty() {
            let ws = if js_workspaces.is_empty() {
                npm_packages(&repo.root, &scan.manifests, &scan.jest_configs).workspaces
            } else {
                js_workspaces
            };
            relink_js(
                repo,
                tx,
                ex,
                &ws,
                &all_removed,
                added_any,
                js_cfg_changed || sync_dirty,
            )?;
        }
        if js_cfg_changed || sync_dirty {
            let failures: BTreeSet<String> = scan
                .ts_configs
                .iter()
                .flat_map(|c| {
                    match ex
                        .resolvers
                        .of(ImportKind::Static)
                        .resolve_tsconfig(repo.root.join(&c.rel))
                    {
                        Ok(tsconfig) => tsconfig
                            .diagnostics()
                            .iter()
                            .map(|d| {
                                let at = d.path.strip_prefix(&repo.root).unwrap_or(&d.path);
                                format!("{}: {}", at.display(), d.error)
                            })
                            .collect(),
                        Err(e) => vec![format!("{}: {e}", c.rel)],
                    }
                })
                .collect();
            let js_note = (!failures.is_empty()).then(|| {
                format!(
                    "tsconfig files the resolver could not load: {}",
                    failures.into_iter().collect::<Vec<_>>().join("; ")
                )
            });
            let npm_note = (!npm_errors.is_empty()).then(|| {
                format!(
                    "package.json files that could not be read: {}",
                    npm_errors.join("; ")
                )
            });
            {
                for (key, note) in [("js_note", js_note), ("npm_note", npm_note)] {
                    match note {
                        Some(note) => set_meta(tx, key, &note)?,
                        None => delete_meta(tx, key)?,
                    }
                }
            }
        }
        let cargo_changed =
            get_meta(tx, "cargo_fingerprint")?.as_deref() != Some(cargo_fp.as_str());
        if touched_langs.contains(&Lang::Rust)
            || cargo_changed
            || sync_dirty
            || ((added_any || !all_removed.is_empty()) && has_lang(Lang::Rust)?)
        {
            link_rust(
                repo,
                tx,
                &scan.manifests,
                (cargo_changed || sync_dirty).then_some(CargoRefresh {
                    manifests: &scan.manifests,
                    fingerprint: &cargo_fp,
                }),
            )?;
        }
        let py_changed = get_meta(tx, "python_fingerprint")?.as_deref() != Some(py_fp.as_str());
        if touched_langs.contains(&Lang::Python) || py_changed || sync_dirty {
            link_python(tx, &scan.manifests, &py_fp)?;
        }
        let go_changed = get_meta(tx, "go_fingerprint")?.as_deref() != Some(go_fp.as_str());
        if touched_langs.contains(&Lang::Go)
            || go_changed
            || sync_dirty
            || ((added_any || !all_removed.is_empty()) && has_lang(Lang::Go)?)
        {
            link_go(repo, tx, &scan.manifests, &go_fp)?;
        }
        assign_packages(tx, &scan.manifests, None)?;
        mark_generated(repo, tx, None)?;
        {
            set_meta(tx, "aux_fingerprint", &aux_fp)?;
            set_meta(tx, "js_config_fingerprint", &js_cfg_fp)?;
            delete_meta(tx, "sync_dirty")?;
        }
    }
    if js_cfg_changed || get_meta(tx, "jest_configs")?.is_none() {
        let (configs, notes) = if npm_read {
            (jest_configs, jest_notes)
        } else {
            let pkg = npm_packages(&repo.root, &scan.manifests, &scan.jest_configs);
            (pkg.jest_configs, pkg.jest_notes)
        };
        let json = serde_json::to_string(&configs)?;
        let jest_note = (!notes.is_empty()).then(|| format!("Jest config: {}", notes.join("; ")));
        {
            set_meta(tx, "jest_configs", &json)?;
            match &jest_note {
                Some(note) => set_meta(tx, "jest_note", note)?,
                None => delete_meta(tx, "jest_note")?,
            }
        }
    }
    report.notes.extend(index_notes(tx)?);
    report.files = tx
        .query_row(
            "SELECT count(*) FROM files WHERE lang IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0),
        )?
        .try_into()?;
    report.tracked_files = tx
        .query_row("SELECT count(*) FROM files", [], |r| r.get::<_, i64>(0))?
        .try_into()?;
    report.unparsed = tx
        .query_row(
            "SELECT count(*) FROM files WHERE lang IS NOT NULL AND parsed = 0",
            [],
            |r| r.get::<_, i64>(0),
        )?
        .try_into()?;
    changed_paths.sort();
    changed_paths.dedup();
    Ok((report, scan, changed_paths))
}

pub fn extractor_identity() -> Result<&'static str> {
    static IDENTITY: OnceLock<std::result::Result<String, String>> = OnceLock::new();
    IDENTITY
        .get_or_init(|| read_extractor_identity().map_err(|e| format!("{e:#}")))
        .as_deref()
        .map_err(|e| anyhow!("{e}"))
}

fn read_extractor_identity() -> Result<String> {
    let exe = std::env::current_exe().context("locating the running codemap binary")?;
    let file = std::fs::File::open(&exe)
        .with_context(|| format!("opening the executable {}", exe.display()))?;
    let digest = blake3::Hasher::new()
        .update_reader(file)
        .with_context(|| format!("hashing the executable {}", exe.display()))?
        .finalize();
    Ok(format!("{}:{}", env!("CARGO_PKG_VERSION"), digest.to_hex()))
}

pub fn index_notes(conn: &Connection) -> Result<Vec<String>> {
    [
        "rust_note",
        "js_note",
        "jest_note",
        "npm_note",
        "go_note",
        "go_work_note",
        "history_note",
    ]
    .iter()
    .filter_map(|k| get_meta(conn, k).transpose())
    .collect()
}

fn write_non_code_file(tx: &Transaction<'_>, rel: &str, stamp: Stamp) -> Result<i64> {
    let empty: &[u8] = &[];
    let id: i64 = tx.query_row(
        "INSERT INTO files(path, lang, mtime_ns, size, hash, parsed, unparsed_reason, has_tests, go_main, extractor)
         VALUES (?1, NULL, ?2, ?3, ?4, 1, NULL, 0, 0, NULL)
         ON CONFLICT(path) DO UPDATE SET
             lang = NULL,
             mtime_ns = excluded.mtime_ns,
             size = excluded.size,
             hash = excluded.hash,
             parsed = 1,
             unparsed_reason = NULL,
             has_tests = 0,
             go_main = 0,
             extractor = NULL
         RETURNING id",
        params![rel, stamp.mtime_ns, stamp.size, empty],
        |r| r.get(0),
    )?;
    Ok(id)
}

fn write_file(
    tx: &Transaction<'_>,
    rel: &str,
    lang: Lang,
    stamp: Stamp,
    hash: &[u8],
    extractor: &str,
    x: &Extracted,
) -> Result<i64> {
    let id: i64 = tx.query_row(
        "INSERT INTO files(path, lang, mtime_ns, size, hash, parsed, unparsed_reason, has_tests, go_main, extractor)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(path) DO UPDATE SET
             lang = excluded.lang,
             mtime_ns = excluded.mtime_ns,
             size = excluded.size,
             hash = excluded.hash,
             parsed = excluded.parsed,
             unparsed_reason = excluded.unparsed_reason,
             has_tests = excluded.has_tests,
             go_main = excluded.go_main,
             extractor = excluded.extractor
         RETURNING id",
        params![
            rel,
            lang,
            stamp.mtime_ns,
            stamp.size,
            hash,
            x.parsed,
            x.unparsed_reason,
            x.has_tests,
            x.go_is_main,
            extractor
        ],
        |r| r.get(0),
    )?;
    tx.execute("DELETE FROM symbols WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM skeletons WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM rust_items WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM python_items WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM go_items WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM indirections WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM forwarders WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM import_bindings WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM parse_errors WHERE file_id = ?1", [id])?;
    if matches!(lang, Lang::TypeScript | Lang::JavaScript) {
        tx.execute("DELETE FROM imports WHERE src = ?1", [id])?;
    }
    let mut err =
        tx.prepare_cached("INSERT INTO parse_errors(file_id, line, reason) VALUES (?1, ?2, ?3)")?;
    for e in &x.parse_errors {
        err.execute(params![id, e.line, e.reason])?;
    }
    let mut sym = tx.prepare_cached("INSERT INTO symbols(file_id, name, kind, line, end_line, exported, test_only, signature, body_hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)")?;
    for s in &x.symbols {
        sym.execute(params![
            id,
            s.name,
            <&'static str>::from(s.kind),
            s.line,
            s.end_line,
            s.exported,
            s.test_only,
            s.signature,
            s.body_hash
        ])?;
    }
    let mut imp = tx.prepare_cached(
        "INSERT INTO imports(src, specifier, target, kind, line, external, weight, symbols) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for i in &x.imports {
        imp.execute(params![
            id,
            i.specifier,
            i.target,
            i.kind,
            i.line,
            i.external,
            i.weight,
            i.symbols
        ])?;
    }
    if let Some(s) = &x.skeleton {
        tx.execute(
            "INSERT INTO skeletons(file_id, text) VALUES (?1, ?2)",
            params![id, s],
        )?;
    }
    let mut ritem = tx.prepare_cached(
        "INSERT INTO rust_items(file_id, kind, inline, text, line) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for i in &x.rust_items {
        ritem.execute(params![
            id,
            <&str>::from(i.kind),
            serde_json::to_string(&i.inline)?,
            i.text,
            i.line
        ])?;
    }
    let mut pitem = tx.prepare_cached(
        "INSERT INTO python_items(file_id, module, names, level, type_only, line) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for i in &x.python_items {
        pitem.execute(params![
            id,
            i.module,
            i.names.join("\n"),
            i.level,
            i.type_only,
            i.line
        ])?;
    }
    let mut gitem = tx.prepare_cached(
        "INSERT INTO go_items(file_id, path, embed, line) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for i in &x.go_items {
        gitem.execute(params![id, i.path, i.embed, i.line])?;
    }
    let mut indirection = tx.prepare_cached(
        "INSERT INTO indirections(file_id, kind, name, specifier, line) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for i in &x.indirections {
        indirection.execute(params![
            id,
            <&str>::from(i.kind),
            i.name,
            i.specifier,
            i.line
        ])?;
    }
    let mut forwarder = tx.prepare_cached(
        "INSERT INTO forwarders(file_id, name, line, callee, specifier) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for f in &x.forwarders {
        forwarder.execute(params![id, f.name, f.line, f.callee, f.specifier])?;
    }
    let mut binding = tx.prepare_cached(
        "INSERT INTO import_bindings(file_id, name, origin, line) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for b in &x.import_bindings {
        binding.execute(params![id, b.name, b.origin, b.line])?;
    }
    Ok(id)
}

fn relink_js(
    repo: &Repo,
    tx: &Transaction<'_>,
    ex: &Extractors,
    js_workspaces: &HashMap<String, js::WorkspacePkg>,
    removed: &[String],
    added_any: bool,
    full_relink: bool,
) -> Result<()> {
    let removed_set: HashSet<&str> = removed.iter().map(String::as_str).collect();
    let resolve = |p: &PendingImport| {
        js::resolve_specifier(
            &p.specifier,
            &repo.root.join(&p.src_path),
            &repo.root,
            ex.resolvers.of(p.kind),
            js_workspaces,
        )
    };
    let resolved = pending_js_imports(tx, &removed_set, added_any, full_relink)?
        .into_par_iter()
        .map(|p| Ok((p.rowid, resolve(&p)?)))
        .collect::<Result<Vec<_>>>()?;
    let mut upd =
        tx.prepare_cached("UPDATE imports SET target = ?2, external = ?3 WHERE rowid = ?1")?;
    for (rowid, (target, external)) in resolved {
        upd.execute(params![rowid, target, external])?;
    }
    Ok(())
}

#[derive(PartialEq)]
struct PendingImport {
    rowid: i64,
    src_path: String,
    specifier: String,
    kind: ImportKind,
}

fn pending_js_imports(
    conn: &Connection,
    removed: &HashSet<&str>,
    added_any: bool,
    full_relink: bool,
) -> Result<Vec<PendingImport>> {
    let mut stmt = conn.prepare(
        "SELECT i.rowid, f.path, i.specifier, i.target, i.external, i.kind
         FROM imports i JOIN files f ON f.id = i.src
         WHERE i.kind IN ('static', 'type', 're_export', 'dynamic', 'require')",
    )?;
    let mut rows = stmt.query([])?;
    let mut pending = Vec::new();
    while let Some(r) = rows.next()? {
        let target: Option<String> = r.get(3)?;
        let external: bool = r.get(4)?;
        let needs = full_relink
            || (added_any && target.is_none() && !external)
            || target.as_deref().is_some_and(|t| removed.contains(t));
        if needs {
            pending.push(PendingImport {
                rowid: r.get(0)?,
                src_path: r.get(1)?,
                specifier: r.get(2)?,
                kind: r.get(5)?,
            });
        }
    }
    Ok(pending)
}

fn replace_edges<'a>(
    tx: &Transaction<'_>,
    lang: Lang,
    edges: impl Iterator<Item = (i64, &'a Import)>,
) -> Result<()> {
    tx.execute(
        "DELETE FROM imports WHERE src IN (SELECT id FROM files WHERE lang = ?1)",
        [lang],
    )?;
    let mut ins = tx.prepare_cached(
        "INSERT INTO imports(src, specifier, target, kind, line, external, weight, symbols) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for (src, i) in edges {
        ins.execute(params![
            src,
            i.specifier,
            i.target,
            i.kind,
            i.line,
            i.external,
            i.weight,
            i.symbols
        ])?;
    }
    Ok(())
}

struct CargoRefresh<'a> {
    manifests: &'a [Manifest],
    fingerprint: &'a str,
}

pub fn cached_workspaces(conn: &Connection) -> Result<Vec<cargo_metadata::Metadata>> {
    get_meta(conn, "cargo_workspaces")?
        .map_or(Ok(Vec::new()), |json| Ok(serde_json::from_str(&json)?))
}

fn link_rust(
    repo: &Repo,
    tx: &Transaction<'_>,
    manifests: &[Manifest],
    refresh: Option<CargoRefresh<'_>>,
) -> Result<()> {
    let fresh = refresh.as_ref().map(|r| {
        let cargo: Vec<&str> = r
            .manifests
            .iter()
            .filter(|m| m.kind == ManifestKind::Cargo)
            .map(|m| m.rel.as_str())
            .collect();
        let res = rust::workspaces(&repo.root, &cargo);
        let note = (!res.notes.is_empty()).then(|| res.notes.join("; "));
        (res.workspaces, note)
    });
    let cargo_manifest_dirs: Vec<String> = manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Cargo)
        .map(|m| {
            m.rel
                .rsplit_once('/')
                .map_or(String::new(), |(d, _)| d.to_string())
        })
        .collect();
    let (workspaces, note) = match fresh {
        Some(fresh) => fresh,
        None => (cached_workspaces(tx)?, get_meta(tx, "rust_note")?),
    };
    let crates = rust::crates(&repo.root, &workspaces);
    let files: HashSet<String> = tx
        .prepare("SELECT path FROM files WHERE lang = ?1")?
        .query_map([Lang::Rust], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let all_files: HashSet<String> = tx
        .prepare("SELECT path FROM files")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut items = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT f.id, f.path, r.kind, r.inline, r.text, r.line FROM rust_items r JOIN files f ON f.id = r.file_id")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let inline: String = r.get(3)?;
            items.push(rust::Item {
                file_id: r.get(0)?,
                path: r.get(1)?,
                item: RustItem {
                    kind: r.get::<_, String>(2)?.parse()?,
                    inline: serde_json::from_str(&inline)?,
                    text: r.get(4)?,
                    line: r.get(5)?,
                },
            });
        }
    }
    let edges = rust::link(&files, &all_files, &items, &crates, &cargo_manifest_dirs);
    replace_edges(tx, Lang::Rust, edges.iter().map(|e| (e.src, &e.import)))?;
    if let Some(r) = &refresh {
        set_meta(tx, "cargo_fingerprint", r.fingerprint)?;
        set_meta(tx, "cargo_workspaces", &serde_json::to_string(&workspaces)?)?;
    }
    match &note {
        Some(n) => set_meta(tx, "rust_note", n)?,
        None => delete_meta(tx, "rust_note")?,
    }
    Ok(())
}

fn link_python(tx: &Transaction<'_>, manifests: &[Manifest], py_fp: &str) -> Result<()> {
    let py_manifests: Vec<&str> = manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Python)
        .map(|m| m.rel.as_str())
        .collect();
    let files: HashSet<String> = tx
        .prepare("SELECT path FROM files WHERE lang = ?1")?
        .query_map([Lang::Python], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut items = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT f.id, f.path, p.module, p.names, p.level, p.type_only, p.line
                 FROM python_items p JOIN files f ON f.id = p.file_id",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let names_raw: String = r.get(3)?;
            items.push(python::Item {
                file_id: r.get(0)?,
                path: r.get(1)?,
                item: PythonItem {
                    module: r.get(2)?,
                    names: names_raw
                        .lines()
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect(),
                    level: r.get(4)?,
                    type_only: r.get(5)?,
                    line: r.get(6)?,
                },
            });
        }
    }
    let edges = python::link(&files, &items, &py_manifests);
    replace_edges(tx, Lang::Python, edges.iter().map(|e| (e.src, &e.import)))?;
    set_meta(tx, "python_fingerprint", py_fp)?;
    Ok(())
}

fn link_go(repo: &Repo, tx: &Transaction<'_>, manifests: &[Manifest], go_fp: &str) -> Result<()> {
    let go_mods: Vec<&str> = manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Go && (m.rel == "go.mod" || m.rel.ends_with("/go.mod")))
        .map(|m| m.rel.as_str())
        .collect();
    let go_works: Vec<&str> = manifests
        .iter()
        .filter(|m| {
            m.kind == ManifestKind::Go && (m.rel == "go.work" || m.rel.ends_with("/go.work"))
        })
        .map(|m| m.rel.as_str())
        .collect();
    let modules = go::discover_modules(&repo.root, &go_mods, &go_works);
    let files: Vec<(i64, String, bool)> = tx
        .prepare("SELECT id, path, has_tests FROM files WHERE lang = ?1 ORDER BY path")?
        .query_map([Lang::Go], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let all_files: BTreeSet<String> = tx
        .prepare("SELECT path FROM files")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut items = Vec::new();
    {
        let mut stmt = tx.prepare(
                "SELECT f.id, f.path, g.path, g.embed, g.line FROM go_items g JOIN files f ON f.id = g.file_id",
            )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            items.push(go::Item {
                file_id: r.get(0)?,
                path: r.get(1)?,
                import_path: r.get(2)?,
                embed: r.get(3)?,
                line: r.get(4)?,
            });
        }
    }
    let edges = go::link(&files, &all_files, &items, &modules.modules);
    replace_edges(tx, Lang::Go, edges.iter().map(|e| (e.src, &e.import)))?;
    set_meta(tx, "go_fingerprint", go_fp)?;
    if modules.errors.is_empty() {
        delete_meta(tx, "go_note")?;
    } else {
        set_meta(
            tx,
            "go_note",
            &format!(
                "go.mod files that could not be read (their imports are external): {}",
                modules.errors.join("; ")
            ),
        )?;
    }
    if modules.work_errors.is_empty() {
        delete_meta(tx, "go_work_note")?;
    } else {
        set_meta(
            tx,
            "go_work_note",
            &format!(
                "go.work files that could not be read (workspace directives skipped): {}",
                modules.work_errors.join("; ")
            ),
        )?;
    }
    Ok(())
}

#[derive(PartialEq, Eq, Hash)]
struct ManifestKey {
    dir: String,
    kind: ManifestKind,
}

struct FileRow {
    id: i64,
    path: String,
    lang: Option<Lang>,
    package: Option<String>,
    generated: bool,
}

fn file_rows(conn: &Connection, only: Option<&str>) -> Result<Vec<FileRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, path, lang, package, generated FROM files WHERE ?1 IS NULL OR path = ?1",
    )?;
    let mut rows = stmt.query([only])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(FileRow {
            id: r.get(0)?,
            path: r.get(1)?,
            lang: r.get(2)?,
            package: r.get(3)?,
            generated: r.get(4)?,
        });
    }
    Ok(out)
}

fn assign_packages(tx: &Transaction<'_>, manifests: &[Manifest], only: Option<&str>) -> Result<()> {
    let mut by_dir: HashMap<ManifestKey, String> = HashMap::new();
    for m in manifests {
        let dir = m
            .rel
            .rsplit_once('/')
            .map_or(String::new(), |(d, _)| d.to_string());
        let key = ManifestKey { dir, kind: m.kind };
        let is_go_work = m.rel == "go.work" || m.rel.ends_with("/go.work");
        if is_go_work && by_dir.contains_key(&key) {
            continue;
        }
        by_dir.insert(key, m.rel.clone());
    }
    let nearest = |path: &str, kind: ManifestKind| -> Option<String> {
        let mut dir: &str = path.rsplit_once('/').map_or("", |(d, _)| d);
        loop {
            if let Some(m) = by_dir.get(&ManifestKey {
                dir: dir.to_string(),
                kind,
            }) {
                return Some(m.clone());
            }
            if dir.is_empty() {
                return None;
            }
            dir = dir.rsplit_once('/').map_or("", |(p, _)| p);
        }
    };
    let rows = file_rows(tx, only)?;
    let mut upd = tx.prepare_cached("UPDATE files SET package = ?2 WHERE id = ?1")?;
    for row in &rows {
        let package = row
            .lang
            .and_then(ManifestKind::for_lang)
            .and_then(|kind| nearest(&row.path, kind));
        if package != row.package {
            upd.execute(params![row.id, package])?;
        }
    }
    Ok(())
}

fn generated_paths<'a>(
    repo: &Repo,
    paths: impl Iterator<Item = &'a str>,
) -> Result<HashSet<&'a str>> {
    use gix::attrs::StateRef;
    let mut generated = HashSet::new();
    let Some(git) = repo.open_git()? else {
        return Ok(generated);
    };
    let index = git.index_or_empty()?;
    let mut stack = git.attributes_only(
        &index,
        gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
    )?;
    let mut outcome = stack.selected_attribute_matches(["linguist-generated", "linguist-vendored"]);
    for path in paths {
        outcome.reset();
        stack
            .at_entry(Path::new(path), None)?
            .matching_attributes(&mut outcome);
        let mut attributes = [false, false];
        for m in outcome.iter_selected() {
            let index = if m.assignment.name.as_str() == "linguist-generated" {
                0
            } else {
                1
            };
            match m.assignment.state {
                StateRef::Set => attributes[index] = true,
                StateRef::Value(v) if v.as_bstr() == "true" => attributes[index] = true,
                StateRef::Unset => attributes[index] = false,
                StateRef::Value(v) if v.as_bstr() == "false" => attributes[index] = false,
                StateRef::Value(_) | StateRef::Unspecified => {}
            }
        }
        if attributes.into_iter().any(|value| value) {
            generated.insert(path);
        }
    }
    Ok(generated)
}

fn mark_generated(repo: &Repo, tx: &Transaction<'_>, only: Option<&str>) -> Result<()> {
    let rows = file_rows(tx, only)?;
    let paths = generated_paths(repo, rows.iter().map(|row| row.path.as_str()))?;
    let mut upd = tx.prepare_cached("UPDATE files SET generated = ?2 WHERE id = ?1")?;
    for row in &rows {
        let generated = paths.contains(row.path.as_str());
        if generated != row.generated {
            upd.execute(params![row.id, generated])?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Problem {
    Unresolved { specifier: String },
    Boundary { rule: String, target: String },
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::Unresolved { specifier } => {
                write!(f, "import {specifier:?} does not resolve to a file")
            }
            Problem::Boundary { rule, target } => write!(
                f,
                "importing {target} breaks the .codemap.toml boundary rule {rule:?}"
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LineProblem {
    pub problem: Problem,
    pub line: u32,
}

pub fn is_unresolved_import(kind: ImportKind) -> bool {
    !matches!(kind, ImportKind::Mod | ImportKind::Use)
}

pub fn file_problems(conn: &Connection, repo: &Repo, path: &str) -> Result<BTreeSet<LineProblem>> {
    let mut out = BTreeSet::new();
    let mut stmt = conn.prepare(
        "SELECT i.specifier, i.target, i.line, i.external, i.kind, tf.id
         FROM imports i
         JOIN files f ON f.id = i.src
         LEFT JOIN files tf ON tf.path = i.target
         WHERE f.path = ?1",
    )?;
    let mut rows = stmt.query([path])?;
    while let Some(r) = rows.next()? {
        let line: u32 = r.get(2)?;
        let kind: ImportKind = r.get(4)?;
        let target: Option<String> = r.get(1)?;
        let target_indexed: Option<i64> = r.get(5)?;
        match target {
            Some(t) if target_indexed.is_some() => {
                for rule in repo.config.violated_rules(path, &t, kind.is_type_only()) {
                    out.insert(LineProblem {
                        problem: Problem::Boundary {
                            rule: rule.to_string(),
                            target: t.clone(),
                        },
                        line,
                    });
                }
            }
            Some(_) if is_unresolved_import(kind) => {
                out.insert(LineProblem {
                    problem: Problem::Unresolved {
                        specifier: r.get(0)?,
                    },
                    line,
                });
            }
            None if !r.get::<_, bool>(3)? && is_unresolved_import(kind) => {
                out.insert(LineProblem {
                    problem: Problem::Unresolved {
                        specifier: r.get(0)?,
                    },
                    line,
                });
            }
            _ => {}
        }
    }
    Ok(out)
}

pub fn count_file_problems(
    conn: &Connection,
    repo: &Repo,
    path: &str,
) -> Result<HashMap<Problem, usize>> {
    let mut counts: HashMap<Problem, usize> = HashMap::new();
    for lp in file_problems(conn, repo, path)? {
        *counts.entry(lp.problem).or_insert(0) += 1;
    }
    Ok(counts)
}

fn count_weighted_file_problems(
    conn: &Connection,
    repo: &Repo,
    path: &str,
) -> Result<HashMap<Problem, usize>> {
    let mut counts: HashMap<Problem, usize> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT i.specifier, i.target, i.external, i.kind, i.weight, tf.id
         FROM imports i
         JOIN files f ON f.id = i.src
         LEFT JOIN files tf ON tf.path = i.target
         WHERE f.path = ?1",
    )?;
    let mut rows = stmt.query([path])?;
    while let Some(r) = rows.next()? {
        let target: Option<String> = r.get(1)?;
        let external: bool = r.get(2)?;
        let kind: ImportKind = r.get(3)?;
        let weight: u32 = r.get(4)?;
        let w = usize::try_from(weight.max(1)).unwrap_or(1);
        let target_indexed: Option<i64> = r.get(5)?;
        match target {
            Some(t) if target_indexed.is_some() => {
                for rule in repo.config.violated_rules(path, &t, kind.is_type_only()) {
                    *counts
                        .entry(Problem::Boundary {
                            rule: rule.to_string(),
                            target: t.clone(),
                        })
                        .or_insert(0) += w;
                }
            }
            Some(_) if is_unresolved_import(kind) => {
                *counts
                    .entry(Problem::Unresolved {
                        specifier: r.get(0)?,
                    })
                    .or_insert(0) += w;
            }
            None if !external && is_unresolved_import(kind) => {
                *counts
                    .entry(Problem::Unresolved {
                        specifier: r.get(0)?,
                    })
                    .or_insert(0) += w;
            }
            _ => {}
        }
    }
    Ok(counts)
}

pub fn file_problem_diff(
    before_counts: &HashMap<Problem, usize>,
    after: &BTreeSet<LineProblem>,
) -> Vec<LineProblem> {
    let mut remaining = before_counts.clone();
    let mut added = Vec::new();
    for lp in after {
        if let Some(count) = remaining.get_mut(&lp.problem)
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        added.push(lp.clone());
    }
    added
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CanonicalOwner {
    pub path: String,
    pub line: u32,
    pub name: String,
    pub kind: SymbolKind,
    pub signature: String,
    pub direct_dependents: usize,
    pub pagerank: f64,
    pub tests: Vec<String>,
    pub codeowners: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FindingKind {
    Alias {
        name: String,
        specifier: String,
        owners: Vec<CanonicalOwner>,
    },
    TypeAssertion {
        name: String,
    },
    ParseError {
        reason: String,
    },
    UnresolvedImport {
        specifier: String,
    },
    Boundary {
        rule: String,
        target: String,
        chain: Vec<String>,
    },
    Cycle {
        cycle: Vec<String>,
    },
    DuplicateSymbol {
        name: String,
        kind: SymbolKind,
        owners: Vec<CanonicalOwner>,
    },
    DuplicateBody {
        name: String,
        kind: SymbolKind,
        owners: Vec<CanonicalOwner>,
    },
    SingleOwner {
        rule: String,
        owner: String,
        name: String,
        kind: SymbolKind,
        owners: Vec<CanonicalOwner>,
    },
    IndirectImport {
        name: String,
        target: String,
        owners: Vec<CanonicalOwner>,
    },
    PassThroughWrapper {
        name: String,
        callee: String,
        target: String,
    },
    ReExport {
        name: String,
        specifier: String,
        owners: Vec<CanonicalOwner>,
    },
    GlobImport {
        specifier: String,
        owners: Vec<CanonicalOwner>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProposedFinding {
    pub path: String,
    pub line: u32,
    pub kind: FindingKind,
}

impl ProposedFinding {
    pub fn rule_code(&self) -> &'static str {
        match &self.kind {
            FindingKind::Alias { .. } => "codemap/alias",
            FindingKind::TypeAssertion { .. } => "codemap/type-assertion",
            FindingKind::ParseError { .. } => "codemap/parse-error",
            FindingKind::UnresolvedImport { .. } => "codemap/unresolved-import",
            FindingKind::Boundary { .. } => "codemap/boundary",
            FindingKind::Cycle { .. } => "codemap/cycle",
            FindingKind::DuplicateSymbol { .. } => "codemap/duplicate-symbol",
            FindingKind::DuplicateBody { .. } => "codemap/duplicate-body",
            FindingKind::SingleOwner { .. } => "codemap/single-owner",
            FindingKind::IndirectImport { .. } => "codemap/indirect-import",
            FindingKind::PassThroughWrapper { .. } => "codemap/pass-through-wrapper",
            FindingKind::ReExport { .. } => "codemap/re-export",
            FindingKind::GlobImport { .. } => "codemap/glob-import",
        }
    }

    pub fn identity(&self) -> String {
        let rule = self.rule_code();
        let path = &self.path;
        match &self.kind {
            FindingKind::ParseError { reason } => format!("{rule}|{path}|{reason}"),
            FindingKind::UnresolvedImport { specifier } => format!("{rule}|{path}|{specifier}"),
            FindingKind::Boundary {
                rule: name, target, ..
            } => format!("{rule}|{path}|{name}|{target}"),
            FindingKind::Cycle { cycle } => {
                let mut paths = cycle.clone();
                paths.sort();
                format!("{rule}|{}", paths.join("|"))
            }
            FindingKind::DuplicateSymbol { name, kind, .. }
            | FindingKind::DuplicateBody { name, kind, .. } => {
                format!("{rule}|{path}|{name}|{kind:?}")
            }
            FindingKind::SingleOwner {
                rule: rule_name,
                owner,
                name,
                kind,
                ..
            } => format!("{rule}|{path}|{rule_name}|{owner}|{name}|{kind:?}"),
            FindingKind::IndirectImport { name, target, .. } => {
                format!("{rule}|{path}|{name}|{target}")
            }
            FindingKind::PassThroughWrapper {
                name,
                callee,
                target,
            } => format!("{rule}|{path}|{name}|{callee}|{target}"),
            FindingKind::TypeAssertion { name } => format!("{rule}|{path}|{name}"),
            FindingKind::Alias {
                name, specifier, ..
            }
            | FindingKind::ReExport {
                name, specifier, ..
            } => format!("{rule}|{path}|{name}|{specifier}"),
            FindingKind::GlobImport { specifier, .. } => format!("{rule}|{path}|{specifier}"),
        }
    }

    pub fn message(&self) -> String {
        match &self.kind {
            FindingKind::Alias { name, .. } => format!(
                "{}:{}: use `{name}` directly without introducing an alias",
                self.path, self.line
            ),
            FindingKind::TypeAssertion { name } => format!(
                "{}:{}: remove the {name} and narrow the value through a checked operation",
                self.path, self.line
            ),
            FindingKind::ParseError { reason } => {
                format!("{}:{}: syntax/parse error: {reason}", self.path, self.line)
            }
            FindingKind::UnresolvedImport { specifier } => format!(
                "{}:{}: import {specifier:?} does not resolve to a file",
                self.path, self.line
            ),
            FindingKind::Boundary {
                rule,
                target,
                chain,
            } => {
                if chain.is_empty() {
                    format!(
                        "{}:{}: importing {target} breaks .codemap.toml boundary rule {rule:?}",
                        self.path, self.line
                    )
                } else {
                    format!(
                        "{}:{}: transitively importing {target} breaks .codemap.toml boundary rule {rule:?} ({})",
                        self.path,
                        self.line,
                        chain.join(" -> ")
                    )
                }
            }
            FindingKind::Cycle { cycle } => format!(
                "{}:{}: introduces load-time import cycle: {}",
                self.path,
                self.line,
                cycle.join(" -> ")
            ),
            FindingKind::DuplicateSymbol { name, kind, owners } => {
                let first = owners.first().map(|o| {
                    format!(
                        "{}:{} (`{}`, {} direct dependents)",
                        o.path, o.line, o.signature, o.direct_dependents
                    )
                });
                match first {
                    Some(target) => format!(
                        "{}:{}: exported {kind} `{name}` duplicates canonical owner at {target}; import or extend the existing owner instead",
                        self.path, self.line
                    ),
                    None => format!(
                        "{}:{}: exported {kind} `{name}` duplicates an existing declaration",
                        self.path, self.line
                    ),
                }
            }
            FindingKind::DuplicateBody { name, kind, owners } => {
                let first = owners.first().map(|o| {
                    format!(
                        "{}:{} (`{}` / `{}`, {} direct dependents)",
                        o.path, o.line, o.name, o.signature, o.direct_dependents
                    )
                });
                match first {
                    Some(target) => format!(
                        "{}:{}: {kind} `{name}` duplicates the normalized implementation of {target}; reuse the existing owner instead",
                        self.path, self.line
                    ),
                    None => format!(
                        "{}:{}: {kind} `{name}` duplicates an existing implementation",
                        self.path, self.line
                    ),
                }
            }
            FindingKind::SingleOwner {
                rule,
                owner,
                name,
                kind,
                ..
            } => format!(
                "{}:{}: exported {kind} `{name}` violates single_owner rule {rule:?}; move or extend it under `{owner}`",
                self.path, self.line
            ),
            FindingKind::IndirectImport {
                name,
                target,
                owners,
            } => match owners.first() {
                Some(owner) => format!(
                    "{}:{}: `{name}` is imported from `{target}`, which does not declare it; import it directly from `{}:{}`",
                    self.path, self.line, owner.path, owner.line
                ),
                None => format!(
                    "{}:{}: `{name}` is imported from `{target}`, which does not declare it; import it from its declaring module",
                    self.path, self.line
                ),
            },
            FindingKind::PassThroughWrapper {
                name,
                callee,
                target,
            } => format!(
                "{}:{}: exported `{name}` only forwards its parameters to `{callee}` from `{target}`; delete the wrapper and call `{callee}` from `{target}` directly",
                self.path, self.line
            ),
            FindingKind::ReExport {
                name,
                specifier,
                owners,
            } => {
                let item = if name == "*" {
                    "every export".to_string()
                } else {
                    format!("`{name}`")
                };
                match owners.first() {
                    Some(owner) => format!(
                        "{}:{}: re-exports {item} of `{specifier}`; delete the re-export and import each item by name from its declaring module `{}:{}` where it is used",
                        self.path, self.line, owner.path, owner.line
                    ),
                    None => format!(
                        "{}:{}: re-exports {item} of `{specifier}`; delete the re-export and import each item by name from `{specifier}` where it is used",
                        self.path, self.line
                    ),
                }
            }
            FindingKind::GlobImport { specifier, owners } => match owners.first() {
                Some(owner) => format!(
                    "{}:{}: glob-imports `{specifier}`; import each used item by name from its declaring module `{}`",
                    self.path, self.line, owner.path
                ),
                None => format!(
                    "{}:{}: glob-imports `{specifier}`; import each used item by name from `{specifier}`",
                    self.path, self.line
                ),
            },
        }
    }

    pub fn related_owners(&self) -> &[CanonicalOwner] {
        match &self.kind {
            FindingKind::DuplicateSymbol { owners, .. }
            | FindingKind::DuplicateBody { owners, .. }
            | FindingKind::SingleOwner { owners, .. }
            | FindingKind::IndirectImport { owners, .. }
            | FindingKind::Alias { owners, .. }
            | FindingKind::ReExport { owners, .. }
            | FindingKind::GlobImport { owners, .. } => owners,
            FindingKind::TypeAssertion { .. }
            | FindingKind::ParseError { .. }
            | FindingKind::UnresolvedImport { .. }
            | FindingKind::Boundary { .. }
            | FindingKind::Cycle { .. }
            | FindingKind::PassThroughWrapper { .. } => &[],
        }
    }
}

pub struct ProposedAnalysis {
    pub reviews: Vec<String>,
    pub findings: Vec<ProposedFinding>,
    pub proposed_texts: HashMap<String, String>,
}

pub fn is_dedicated_test_path(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    if lower.starts_with("tests/")
        || lower.starts_with("test/")
        || lower.starts_with("benches/")
        || lower.starts_with("examples/")
        || lower.starts_with("fuzz/")
        || lower.contains("/__tests__/")
        || lower.contains("/tests/")
        || lower.contains("/fixtures/")
    {
        return true;
    }
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    file.contains(".test.")
        || file.contains(".spec.")
        || file.contains(".cases.")
        || file.ends_with("_test.go")
        || file.ends_with("_test.py")
        || file.starts_with("test_") && file.ends_with(".py")
}

fn is_js_framework_convention_file(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    let stem = file.split('.').next().unwrap_or(file);
    let stem = stem.strip_prefix('+').unwrap_or(stem);
    matches!(
        stem,
        "page"
            | "layout"
            | "template"
            | "default"
            | "loading"
            | "error"
            | "global-error"
            | "global-not-found"
            | "not-found"
            | "forbidden"
            | "unauthorized"
            | "route"
            | "server"
            | "opengraph-image"
            | "twitter-image"
            | "icon"
            | "apple-icon"
            | "sitemap"
            | "robots"
            | "manifest"
            | "middleware"
            | "proxy"
            | "instrumentation"
            | "instrumentation-client"
            | "mdx-components"
    ) || lower.starts_with("pages/")
        || lower.contains("/pages/")
        || lower.starts_with("routes/")
        || lower.contains("/routes/")
}

fn is_framework_convention_export(rel: &str, lang: Lang, name: &str) -> bool {
    if !matches!(lang, Lang::TypeScript | Lang::JavaScript) || !is_js_framework_convention_file(rel)
    {
        return false;
    }
    matches!(
        name,
        "dynamic"
            | "dynamicParams"
            | "revalidate"
            | "fetchCache"
            | "runtime"
            | "preferredRegion"
            | "maxDuration"
            | "experimental_ppr"
            | "instant"
            | "prefetch"
            | "metadata"
            | "generateMetadata"
            | "viewport"
            | "generateViewport"
            | "generateStaticParams"
            | "generateSitemaps"
            | "generateImageMetadata"
            | "alt"
            | "size"
            | "contentType"
            | "icon"
            | "register"
            | "onRequestError"
            | "config"
            | "middleware"
            | "proxy"
            | "getStaticProps"
            | "getServerSideProps"
            | "getStaticPaths"
    )
}

fn is_duplicate_checked_symbol_parts(rel: &str, lang: Lang, name: &str, kind: SymbolKind) -> bool {
    if matches!(kind, SymbolKind::Method | SymbolKind::Module) {
        return false;
    }
    if matches!(
        name,
        "main"
            | "init"
            | "default"
            | "GET"
            | "POST"
            | "PUT"
            | "PATCH"
            | "DELETE"
            | "HEAD"
            | "OPTIONS"
    ) {
        return false;
    }
    !is_framework_convention_export(rel, lang, name)
}

fn is_duplicate_checked_symbol(rel: &str, lang: Lang, sym: &Symbol) -> bool {
    !sym.test_only
        && sym.exported
        && is_duplicate_checked_symbol_parts(rel, lang, &sym.name, sym.kind)
}

fn is_duplicate_body_checked(rel: &str, lang: Lang, sym: &Symbol) -> bool {
    !sym.test_only
        && !sym.body_hash.is_empty()
        && !(is_framework_convention_export(rel, lang, &sym.name)
            && matches!(sym.kind, SymbolKind::Variable | SymbolKind::Constant))
}

fn proposed_rust_imports_batch(
    repo: &Repo,
    conn: &Connection,
    overlay_rels: &HashSet<String>,
    removed_rels: &HashSet<String>,
    rust_overlay: &[(String, Vec<RustItem>)],
) -> Result<HashMap<String, Vec<Import>>> {
    let manifests = manifests_from_db(conn)?;
    let cargo_manifest_dirs: Vec<String> = manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Cargo)
        .map(|m| {
            m.rel
                .rsplit_once('/')
                .map_or(String::new(), |(d, _)| d.to_string())
        })
        .collect();
    let workspaces = match get_meta(conn, "cargo_workspaces")? {
        Some(json) => serde_json::from_str(&json)?,
        None => {
            let cargo: Vec<&str> = manifests
                .iter()
                .filter(|m| m.kind == ManifestKind::Cargo)
                .map(|m| m.rel.as_str())
                .collect();
            if cargo.is_empty() {
                Vec::new()
            } else {
                rust::workspaces(&repo.root, &cargo).workspaces
            }
        }
    };
    let crates = rust::crates(&repo.root, &workspaces);
    let mut files: HashSet<String> = conn
        .prepare("SELECT path FROM files WHERE lang = ?1")?
        .query_map([Lang::Rust], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    files.retain(|path| !removed_rels.contains(path));
    let mut all_files: HashSet<String> = conn
        .prepare("SELECT path FROM files")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    all_files.retain(|path| !removed_rels.contains(path));
    for rel in overlay_rels {
        all_files.insert(rel.clone());
    }
    let mut id_to_rel: HashMap<i64, String> = HashMap::new();
    let mut items = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT f.id, f.path, r.kind, r.inline, r.text, r.line
             FROM rust_items r
             JOIN files f ON f.id = r.file_id",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let path: String = r.get(1)?;
            if overlay_rels.contains(&path) || removed_rels.contains(&path) {
                continue;
            }
            let inline: String = r.get(3)?;
            items.push(rust::Item {
                file_id: r.get(0)?,
                path,
                item: RustItem {
                    kind: r.get::<_, String>(2)?.parse()?,
                    inline: serde_json::from_str(&inline)?,
                    text: r.get(4)?,
                    line: r.get(5)?,
                },
            });
        }
    }
    for (idx, (rel, proposed_items)) in rust_overlay.iter().enumerate() {
        files.insert(rel.clone());
        let neg_id = -i64::try_from(idx + 1)?;
        id_to_rel.insert(neg_id, rel.clone());
        for item in proposed_items {
            items.push(rust::Item {
                file_id: neg_id,
                path: rel.clone(),
                item: RustItem {
                    kind: item.kind,
                    inline: item.inline.clone(),
                    text: item.text.clone(),
                    line: item.line,
                },
            });
        }
    }
    let mut out: HashMap<String, Vec<Import>> = HashMap::new();
    for edge in rust::link(&files, &all_files, &items, &crates, &cargo_manifest_dirs) {
        if let Some(rel) = id_to_rel.get(&edge.src) {
            out.entry(rel.clone()).or_default().push(edge.import);
        }
    }
    Ok(out)
}

fn proposed_python_imports_batch(
    conn: &Connection,
    removed_rels: &HashSet<String>,
    py_overlay: &[(String, Vec<PythonItem>)],
) -> Result<HashMap<String, Vec<Import>>> {
    let manifests = manifests_from_db(conn)?;
    let py_manifests: Vec<&str> = manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Python)
        .map(|m| m.rel.as_str())
        .collect();
    let mut files: HashSet<String> = conn
        .prepare("SELECT path FROM files WHERE lang = ?1")?
        .query_map([Lang::Python], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    files.retain(|path| !removed_rels.contains(path));
    let mut id_to_rel: HashMap<i64, String> = HashMap::new();
    let mut items = Vec::new();
    for (idx, (rel, proposed_items)) in py_overlay.iter().enumerate() {
        files.insert(rel.clone());
        let neg_id = -i64::try_from(idx + 1)?;
        id_to_rel.insert(neg_id, rel.clone());
        for item in proposed_items {
            items.push(python::Item {
                file_id: neg_id,
                path: rel.clone(),
                item: PythonItem {
                    module: item.module.clone(),
                    names: item.names.clone(),
                    level: item.level,
                    type_only: item.type_only,
                    line: item.line,
                },
            });
        }
    }
    let mut out: HashMap<String, Vec<Import>> = HashMap::new();
    for edge in python::link(&files, &items, &py_manifests) {
        if let Some(rel) = id_to_rel.get(&edge.src) {
            out.entry(rel.clone()).or_default().push(edge.import);
        }
    }
    Ok(out)
}

fn proposed_go_imports_batch(
    repo: &Repo,
    conn: &Connection,
    overlay_rels: &HashSet<String>,
    removed_rels: &HashSet<String>,
    go_overlay: &[(String, bool, Vec<GoItem>)],
) -> Result<HashMap<String, Vec<Import>>> {
    let manifests = manifests_from_db(conn)?;
    let go_mods: Vec<&str> = manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Go && (m.rel == "go.mod" || m.rel.ends_with("/go.mod")))
        .map(|m| m.rel.as_str())
        .collect();
    let go_works: Vec<&str> = manifests
        .iter()
        .filter(|m| {
            m.kind == ManifestKind::Go && (m.rel == "go.work" || m.rel.ends_with("/go.work"))
        })
        .map(|m| m.rel.as_str())
        .collect();
    let modules = go::discover_modules(&repo.root, &go_mods, &go_works);
    let mut files: Vec<(i64, String, bool)> = conn
        .prepare("SELECT id, path, has_tests FROM files WHERE lang = ?1 ORDER BY path")?
        .query_map([Lang::Go], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|(_, p, _)| !overlay_rels.contains(p) && !removed_rels.contains(p))
        .collect();
    let mut all_files: BTreeSet<String> = conn
        .prepare("SELECT path FROM files")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    all_files.retain(|path| !removed_rels.contains(path));
    for rel in overlay_rels {
        all_files.insert(rel.clone());
    }
    let mut id_to_rel: HashMap<i64, String> = HashMap::new();
    let mut items = Vec::new();
    for (idx, (rel, has_tests, proposed_items)) in go_overlay.iter().enumerate() {
        let neg_id = -i64::try_from(idx + 1)?;
        id_to_rel.insert(neg_id, rel.clone());
        files.push((neg_id, rel.clone(), *has_tests));
        for g in proposed_items {
            items.push(go::Item {
                file_id: neg_id,
                path: rel.clone(),
                import_path: g.path.clone(),
                embed: g.embed,
                line: g.line,
            });
        }
    }
    files.sort_by(|a, b| a.1.cmp(&b.1));
    let mut out: HashMap<String, Vec<Import>> = HashMap::new();
    for edge in go::link(&files, &all_files, &items, &modules.modules) {
        if let Some(rel) = id_to_rel.get(&edge.src) {
            out.entry(rel.clone()).or_default().push(edge.import);
        }
    }
    Ok(out)
}

struct OwnerLookup<'a> {
    graph: &'a Graph,
    pagerank: &'a OnceLock<std::result::Result<Vec<f64>, String>>,
    pagerank_config: &'a repo::PageRankConfig,
    codeowners: Option<&'a CodeOwners>,
    known_tests: &'a HashSet<String>,
}

impl OwnerLookup<'_> {
    fn enrich(
        &self,
        path: String,
        line: u32,
        name: String,
        kind: SymbolKind,
        signature: String,
    ) -> Result<CanonicalOwner> {
        let (direct_dependents, pagerank, tests) = match self.graph.node(&path) {
            Some(node) => {
                let reach = self.graph.reverse_reachable(&[node]);
                let mut tests: BTreeSet<String> = reach
                    .iter()
                    .map(|r| self.graph.paths[r.node].clone())
                    .filter(|p| self.known_tests.contains(p))
                    .collect();
                if self.known_tests.contains(&path) {
                    tests.insert(path.clone());
                }
                let ranks = self.pagerank.get_or_init(|| {
                    self.graph
                        .rank(&[], self.pagerank_config)
                        .map_err(|error| format!("{error:#}"))
                });
                let rank = match ranks {
                    Ok(ranks) => ranks.get(node).copied().unwrap_or(0.0),
                    Err(error) => return Err(anyhow!(error.clone())),
                };
                (
                    self.graph.direct_importer_count(&path),
                    rank,
                    tests.into_iter().collect(),
                )
            }
            None => (0, 0.0, Vec::new()),
        };
        let codeowners = self
            .codeowners
            .and_then(|c| c.owners_of(&path))
            .map(|o| o.owners);
        Ok(CanonicalOwner {
            path,
            line,
            name,
            kind,
            signature,
            direct_dependents,
            pagerank,
            tests,
            codeowners,
        })
    }
}

fn is_js_lang(lang: Option<Lang>) -> bool {
    matches!(lang, Some(Lang::TypeScript | Lang::JavaScript))
}

fn db_export_declaration(conn: &Connection, target: &str, name: &str) -> Result<Option<bool>> {
    let mut stmt = conn.prepare_cached(
        "SELECT f.parsed,
                EXISTS (
                    SELECT 1 FROM symbols s
                    WHERE s.file_id = f.id AND s.name = ?2 AND s.exported = 1 AND s.test_only = 0 AND s.kind <> 'method'
                )
         FROM files f
         WHERE f.path = ?1",
    )?;
    let row: Option<(bool, bool)> = stmt
        .query_row(params![target, name], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    Ok(row.and_then(|(parsed, declared)| parsed.then_some(declared)))
}

struct DeclaringRow {
    path: String,
    line: u32,
    name: String,
    kind: SymbolKind,
    signature: String,
    generated: bool,
}

fn db_declaring_rows(
    conn: &Connection,
    name: &str,
    excluded_paths: &HashSet<String>,
) -> Result<Vec<DeclaringRow>> {
    let mut stmt = conn.prepare_cached(
        "SELECT f.path, f.lang, s.line, s.name, s.kind, s.signature, f.generated
         FROM symbols s
         JOIN files f ON f.id = s.file_id
         WHERE s.name = ?1
           AND s.exported = 1
           AND s.test_only = 0
           AND s.kind <> 'method'
         ORDER BY f.generated DESC, f.path, s.line",
    )?;
    let mut rows = stmt.query([name])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let path: String = r.get(0)?;
        if excluded_paths.contains(&path)
            || is_dedicated_test_path(&path)
            || !is_js_lang(r.get::<_, Option<Lang>>(1)?)
        {
            continue;
        }
        out.push(DeclaringRow {
            path,
            line: r.get(2)?,
            name: r.get(3)?,
            kind: r.get::<_, String>(4)?.parse()?,
            signature: r.get(5)?,
            generated: r.get(6)?,
        });
    }
    Ok(out)
}

fn query_db_declaring_owners(
    conn: &Connection,
    name: &str,
    excluded_paths: &HashSet<String>,
    lookup: &OwnerLookup<'_>,
) -> Result<Vec<CanonicalOwner>> {
    let mut owners = Vec::new();
    let mut generated_owners = Vec::new();
    for row in db_declaring_rows(conn, name, excluded_paths)? {
        let owner = lookup.enrich(row.path, row.line, row.name, row.kind, row.signature)?;
        if row.generated {
            generated_owners.push(owner);
        } else {
            owners.push(owner);
        }
    }
    Ok(generated_first(generated_owners, owners))
}

struct UndeclaredImport<'i> {
    line: u32,
    name: &'i str,
    target: &'i str,
}

fn undeclared_imports<'i>(
    conn: &Connection,
    overlay_exports: &HashMap<String, HashSet<String>>,
    imports: &'i [Import],
) -> Result<Vec<UndeclaredImport<'i>>> {
    let mut out = Vec::new();
    for imp in imports {
        if imp.kind == ImportKind::ReExport || imp.external {
            continue;
        }
        let Some(target) = imp.target.as_deref() else {
            continue;
        };
        if !is_js_lang(Lang::from_path(Path::new(target))) {
            continue;
        }
        for name in imp.symbols.lines() {
            if matches!(name, "" | "*" | "default") {
                continue;
            }
            let declared = match overlay_exports.get(target) {
                Some(names) => Some(names.contains(name)),
                None => db_export_declaration(conn, target, name)?,
            };
            if declared == Some(false) {
                out.push(UndeclaredImport {
                    line: imp.line,
                    name,
                    target,
                });
            }
        }
    }
    Ok(out)
}

#[derive(Default)]
struct ModuleBindings {
    declared: HashSet<String>,
    bound: HashMap<String, String>,
}

impl ModuleBindings {
    fn of(x: &Extracted) -> ModuleBindings {
        ModuleBindings {
            declared: x
                .symbols
                .iter()
                .filter(|s| !s.test_only && s.kind != SymbolKind::Method)
                .map(|s| s.name.clone())
                .collect(),
            bound: x
                .import_bindings
                .iter()
                .map(|b| (b.name.clone(), b.origin.clone()))
                .collect(),
        }
    }

    fn rebound(&self, name: &str) -> Option<String> {
        if self.declared.contains(name) {
            return None;
        }
        self.bound.get(name).cloned()
    }
}

fn db_rebound_origin(conn: &Connection, target: &str, name: &str) -> Result<Option<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT b.origin
         FROM import_bindings b
         JOIN files f ON f.id = b.file_id
         WHERE f.path = ?1
           AND b.name = ?2
           AND NOT EXISTS (
               SELECT 1 FROM symbols s
               WHERE s.file_id = f.id AND s.name = ?2 AND s.test_only = 0 AND s.kind <> 'method'
           )
         ORDER BY b.line
         LIMIT 1",
    )?;
    Ok(stmt
        .query_row(params![target, name], |r| r.get(0))
        .optional()?)
}

struct ReboundImport<'i> {
    line: u32,
    name: &'i str,
    target: &'i str,
    origin: String,
}

fn rebound_imports<'i>(
    conn: &Connection,
    overlay_bindings: &HashMap<String, ModuleBindings>,
    imports: &'i [Import],
) -> Result<Vec<ReboundImport<'i>>> {
    let mut out = Vec::new();
    for imp in imports {
        if imp.external {
            continue;
        }
        let Some(target) = imp.target.as_deref() else {
            continue;
        };
        if !matches!(
            Lang::from_path(Path::new(target)),
            Some(Lang::Rust | Lang::Python)
        ) {
            continue;
        }
        for name in imp.symbols.lines() {
            if matches!(name, "" | "*") {
                continue;
            }
            let origin = match overlay_bindings.get(target) {
                Some(module) => module.rebound(name),
                None => db_rebound_origin(conn, target, name)?,
            };
            if let Some(origin) = origin {
                out.push(ReboundImport {
                    line: imp.line,
                    name,
                    target,
                    origin,
                });
            }
        }
    }
    Ok(out)
}

pub struct IndexedIndirectImport {
    pub path: String,
    pub line: u32,
    pub name: String,
    pub target: String,
    pub declared_in: Vec<String>,
}

pub fn indexed_indirect_imports(conn: &Connection) -> Result<Vec<IndexedIndirectImport>> {
    let mut stmt = conn.prepare(
        "SELECT id, path FROM files WHERE parsed = 1 AND lang IS NOT NULL ORDER BY path",
    )?;
    let files: Vec<(i64, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let no_overlay = HashMap::new();
    let no_bindings = HashMap::new();
    let no_exclusions = HashSet::new();
    let mut out = Vec::new();
    for (file_id, path) in files {
        let imports = db_imports(conn, file_id)?;
        for rebound in rebound_imports(conn, &no_bindings, &imports)? {
            out.push(IndexedIndirectImport {
                path: path.clone(),
                line: rebound.line,
                name: rebound.name.to_string(),
                target: rebound.target.to_string(),
                declared_in: declaring_row(conn, rebound.target, &rebound.origin)?
                    .map(|row| format!("{}:{}", row.path, row.line))
                    .into_iter()
                    .collect(),
            });
        }
        if !is_js_lang(Lang::from_path(Path::new(&path))) {
            continue;
        }
        for undeclared in undeclared_imports(conn, &no_overlay, &imports)? {
            let declared_in: Vec<String> =
                db_declaring_rows(conn, undeclared.name, &no_exclusions)?
                    .into_iter()
                    .map(|row| format!("{}:{}", row.path, row.line))
                    .collect();
            if declared_in.is_empty() {
                continue;
            }
            out.push(IndexedIndirectImport {
                path: path.clone(),
                line: undeclared.line,
                name: undeclared.name.to_string(),
                target: undeclared.target.to_string(),
                declared_in,
            });
        }
    }
    Ok(out)
}

struct ImportOwnership<'a> {
    conn: &'a Connection,
    overlay_exports: &'a HashMap<String, HashSet<String>>,
    overlay_declarations: &'a HashMap<String, Vec<Symbol>>,
    overlay_bindings: &'a HashMap<String, ModuleBindings>,
    excluded_paths: &'a HashSet<String>,
    lookup: &'a OwnerLookup<'a>,
}

impl ImportOwnership<'_> {
    fn indirect_imports(&self, rel: &str, imports: &[Import]) -> Result<Vec<ProposedFinding>> {
        let mut findings = Vec::new();
        for ReboundImport {
            line,
            name,
            target,
            origin,
        } in rebound_imports(self.conn, self.overlay_bindings, imports)?
        {
            findings.push(ProposedFinding {
                path: rel.to_string(),
                line,
                kind: FindingKind::IndirectImport {
                    name: name.to_string(),
                    target: target.to_string(),
                    owners: declaring_owner(self.conn, self.lookup, target, &origin)?
                        .into_iter()
                        .collect(),
                },
            });
        }
        for UndeclaredImport { line, name, target } in
            undeclared_imports(self.conn, self.overlay_exports, imports)?
        {
            let mut owners =
                query_db_declaring_owners(self.conn, name, self.excluded_paths, self.lookup)?;
            for (path, declarations) in self.overlay_declarations {
                if path == target
                    || is_dedicated_test_path(path)
                    || !self
                        .overlay_exports
                        .get(path)
                        .is_some_and(|exports| exports.contains(name))
                {
                    continue;
                }
                let overlay_owners = declarations
                    .iter()
                    .filter(|symbol| {
                        symbol.exported && symbol.name == name && symbol.kind != SymbolKind::Method
                    })
                    .map(|symbol| {
                        self.lookup.enrich(
                            path.clone(),
                            symbol.line,
                            symbol.name.clone(),
                            symbol.kind,
                            symbol.signature.clone(),
                        )
                    })
                    .collect::<Result<Vec<_>>>()?;
                owners.extend(overlay_owners);
            }
            owners.sort_by(|a, b| {
                a.path
                    .cmp(&b.path)
                    .then_with(|| a.line.cmp(&b.line))
                    .then_with(|| <&'static str>::from(a.kind).cmp(<&'static str>::from(b.kind)))
            });
            owners.dedup_by(|a, b| a.path == b.path && a.name == b.name && a.kind == b.kind);
            if owners.is_empty() {
                continue;
            }
            findings.push(ProposedFinding {
                path: rel.to_string(),
                line,
                kind: FindingKind::IndirectImport {
                    name: name.to_string(),
                    target: target.to_string(),
                    owners,
                },
            });
        }
        Ok(findings)
    }
}

fn pass_through_wrappers(
    rel: &str,
    forwarders: &[Forwarder],
    imports: &[Import],
) -> Vec<ProposedFinding> {
    let mut findings = Vec::new();
    for forwarder in forwarders {
        let target = match &forwarder.specifier {
            Some(specifier) => imports
                .iter()
                .find(|imp| &imp.specifier == specifier)
                .and_then(|imp| imp.target.clone())
                .unwrap_or_else(|| specifier.clone()),
            None => rel.to_string(),
        };
        findings.push(ProposedFinding {
            path: rel.to_string(),
            line: forwarder.line,
            kind: FindingKind::PassThroughWrapper {
                name: forwarder.name.clone(),
                callee: forwarder.callee.clone(),
                target,
            },
        });
    }
    findings
}

fn generated_first(
    mut generated: Vec<CanonicalOwner>,
    mut written: Vec<CanonicalOwner>,
) -> Vec<CanonicalOwner> {
    rank_owners(&mut generated);
    rank_owners(&mut written);
    generated.append(&mut written);
    generated
}

fn rank_owners(owners: &mut [CanonicalOwner]) {
    owners.sort_by(|a, b| {
        b.direct_dependents
            .cmp(&a.direct_dependents)
            .then_with(|| b.pagerank.total_cmp(&a.pagerank))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
    });
}

#[derive(Default)]
struct BaselineSymbols {
    names: HashSet<(String, SymbolKind)>,
    body_hashes: HashSet<String>,
}

struct WorkingFileMeta {
    file_id: i64,
    lang: Option<Lang>,
    parsed: bool,
    unparsed_reason: Option<String>,
    generated: bool,
}

fn symbol_kind_conflict_bucket(kind: SymbolKind, family: &str) -> SymbolKind {
    if family == "js" {
        return match kind {
            SymbolKind::Variable | SymbolKind::Constant => SymbolKind::Function,
            SymbolKind::Interface => SymbolKind::Type,
            other => other,
        };
    }
    kind
}

fn db_existing_symbol_keys(conn: &Connection, rel: &str, family: &str) -> Result<BaselineSymbols> {
    let mut baseline = BaselineSymbols::default();
    let mut stmt = conn.prepare(
        "SELECT s.name, s.kind, s.exported, s.body_hash
         FROM symbols s
         JOIN files f ON f.id = s.file_id
         WHERE f.path = ?1 AND s.test_only = 0",
    )?;
    let mut rows = stmt.query([rel])?;
    while let Some(r) = rows.next()? {
        let name: String = r.get(0)?;
        let kind_str: String = r.get(1)?;
        let exported: bool = r.get(2)?;
        let body_hash: String = r.get(3)?;
        if exported {
            let bucket = symbol_kind_conflict_bucket(kind_str.parse::<SymbolKind>()?, family);
            baseline.names.insert((name.to_ascii_lowercase(), bucket));
        }
        if !body_hash.is_empty() {
            baseline.body_hashes.insert(body_hash);
        }
    }
    Ok(baseline)
}

fn db_existing_parse_errors(conn: &Connection, rel: &str) -> Result<HashMap<String, usize>> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT pe.reason
         FROM parse_errors pe
         JOIN files f ON f.id = pe.file_id
         WHERE f.path = ?1",
    )?;
    let mut rows = stmt.query([rel])?;
    while let Some(r) = rows.next()? {
        let reason: String = r.get(0)?;
        *counts.entry(reason).or_insert(0) += 1;
    }
    Ok(counts)
}

fn query_db_symbol_owners(
    conn: &Connection,
    name: &str,
    kind: SymbolKind,
    family: &str,
    excluded_paths: &HashSet<String>,
    lookup: &OwnerLookup<'_>,
) -> Result<Vec<CanonicalOwner>> {
    let mut stmt = conn.prepare_cached(
        "SELECT f.path, f.lang, s.line, s.name, s.kind, s.signature, f.generated
         FROM symbols s
         JOIN files f ON f.id = s.file_id
         WHERE s.name = ?1 COLLATE NOCASE
           AND s.exported = 1
           AND s.test_only = 0",
    )?;
    let mut rows = stmt.query([name])?;
    let mut owners = Vec::new();
    let mut generated_owners = Vec::new();
    while let Some(r) = rows.next()? {
        let path: String = r.get(0)?;
        if excluded_paths.contains(&path) || is_dedicated_test_path(&path) {
            continue;
        }
        let Some(row_lang) = r.get::<_, Option<Lang>>(1)? else {
            continue;
        };
        if row_lang.family() != family {
            continue;
        }
        let row_kind: SymbolKind = r.get::<_, String>(4)?.parse()?;
        if symbol_kind_conflict_bucket(row_kind, family)
            != symbol_kind_conflict_bucket(kind, family)
        {
            continue;
        }
        let row_name: String = r.get(3)?;
        if !is_duplicate_checked_symbol_parts(&path, row_lang, &row_name, row_kind) {
            continue;
        }
        let owner = lookup.enrich(path, r.get(2)?, row_name, row_kind, r.get(5)?)?;
        if r.get::<_, bool>(6)? {
            generated_owners.push(owner);
        } else {
            owners.push(owner);
        }
    }
    Ok(generated_first(generated_owners, owners))
}

fn query_db_body_owners(
    conn: &Connection,
    body_hash: &str,
    family: &str,
    excluded_paths: &HashSet<String>,
    lookup: &OwnerLookup<'_>,
) -> Result<Vec<CanonicalOwner>> {
    if body_hash.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT f.path, f.lang, s.line, s.name, s.kind, s.signature, f.generated
         FROM symbols s
         JOIN files f ON f.id = s.file_id
         WHERE s.body_hash = ?1 AND s.test_only = 0",
    )?;
    let mut rows = stmt.query([body_hash])?;
    let mut owners = Vec::new();
    let mut generated_owners = Vec::new();
    while let Some(r) = rows.next()? {
        let path: String = r.get(0)?;
        if excluded_paths.contains(&path) || is_dedicated_test_path(&path) {
            continue;
        }
        let Some(row_lang) = r.get::<_, Option<Lang>>(1)? else {
            continue;
        };
        if row_lang.family() != family {
            continue;
        }
        let row_kind: SymbolKind = r.get::<_, String>(4)?.parse()?;
        let row_name: String = r.get(3)?;
        if is_framework_convention_export(&path, row_lang, &row_name)
            && matches!(row_kind, SymbolKind::Variable | SymbolKind::Constant)
        {
            continue;
        }
        let owner = lookup.enrich(path, r.get(2)?, row_name, row_kind, r.get(5)?)?;
        if r.get::<_, bool>(6)? {
            generated_owners.push(owner);
        } else {
            owners.push(owner);
        }
    }
    Ok(generated_first(generated_owners, owners))
}

fn known_test_paths_from_db(conn: &Connection) -> Result<HashSet<String>> {
    let mut out: HashSet<String> = conn
        .prepare("SELECT path FROM files WHERE has_tests = 1")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let all_paths: Vec<String> = conn
        .prepare("SELECT path FROM files")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for p in all_paths {
        if is_dedicated_test_path(&p) {
            out.insert(p);
        }
    }
    Ok(out)
}

fn declaring_owner(
    conn: &Connection,
    lookup: &OwnerLookup<'_>,
    start: &str,
    name: &str,
) -> Result<Option<CanonicalOwner>> {
    declaring_row(conn, start, name)?
        .map(|row| lookup.enrich(row.path, row.line, row.name, row.kind, row.signature))
        .transpose()
}

fn declaring_row(conn: &Connection, start: &str, name: &str) -> Result<Option<DeclaringRow>> {
    let mut declared = conn.prepare_cached(
        "SELECT s.line, s.kind, s.signature, f.generated
         FROM symbols s
         JOIN files f ON f.id = s.file_id
         WHERE f.path = ?1 AND s.name = ?2 AND s.test_only = 0 AND s.kind <> 'method'
         ORDER BY s.exported DESC, s.line
         LIMIT 1",
    )?;
    let mut onward = conn.prepare_cached(
        "SELECT i.target, i.symbols
         FROM imports i
         JOIN files f ON f.id = i.src
         WHERE f.path = ?1 AND i.target IS NOT NULL",
    )?;
    let mut queue = VecDeque::from([start.to_string()]);
    let mut seen = HashSet::new();
    while let Some(path) = queue.pop_front() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let row: Option<(u32, String, String, bool)> = declared
            .query_row(params![path, name], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?;
        if let Some((line, kind, signature, generated)) = row {
            return Ok(Some(DeclaringRow {
                path,
                line,
                name: name.to_string(),
                kind: kind.parse()?,
                signature,
                generated,
            }));
        }
        let mut rows = onward.query([&path])?;
        while let Some(r) = rows.next()? {
            let symbols: String = r.get(1)?;
            if symbols.lines().any(|s| s == name || s == "*") {
                queue.push_back(r.get(0)?);
            }
        }
    }
    Ok(None)
}

fn indirection_findings(
    conn: &Connection,
    lookup: &OwnerLookup<'_>,
    rel: &str,
    indirections: &[Indirection],
    imports: &[Import],
) -> Result<Vec<ProposedFinding>> {
    let mut findings = Vec::with_capacity(indirections.len());
    for indirection in indirections {
        let specifier = indirection.specifier.trim_start_matches("::");
        let target = imports
            .iter()
            .filter(|imp| imp.specifier == specifier)
            .find_map(|imp| imp.target.as_deref());
        let owners = match target {
            None => Vec::new(),
            Some(target) => {
                let base = indirection
                    .name
                    .split_once('.')
                    .map_or(indirection.name.as_str(), |(base, _)| base);
                let declared = match base {
                    "*" | "default" => None,
                    name => declaring_owner(conn, lookup, target, name)?,
                };
                let owner = match declared {
                    Some(owner) => owner,
                    None => lookup.enrich(
                        target.to_string(),
                        1,
                        target.to_string(),
                        SymbolKind::Module,
                        indirection.specifier.clone(),
                    )?,
                };
                vec![owner]
            }
        };
        let kind = match indirection.kind {
            IndirectionKind::Alias => FindingKind::Alias {
                name: indirection.name.clone(),
                specifier: indirection.specifier.clone(),
                owners,
            },
            IndirectionKind::TypeAssertion => FindingKind::TypeAssertion {
                name: indirection.name.clone(),
            },
            IndirectionKind::ReExport => FindingKind::ReExport {
                name: indirection.name.clone(),
                specifier: indirection.specifier.clone(),
                owners,
            },
            IndirectionKind::GlobImport => FindingKind::GlobImport {
                specifier: indirection.specifier.clone(),
                owners,
            },
        };
        findings.push(ProposedFinding {
            path: rel.to_string(),
            line: indirection.line,
            kind,
        });
    }
    Ok(findings)
}

fn db_indirections(conn: &Connection, file_id: i64) -> Result<Vec<Indirection>> {
    let mut stmt = conn.prepare_cached(
        "SELECT kind, name, specifier, line FROM indirections WHERE file_id = ?1 ORDER BY line, name",
    )?;
    let mut rows = stmt.query([file_id])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(Indirection {
            kind: r.get::<_, String>(0)?.parse()?,
            name: r.get(1)?,
            specifier: r.get(2)?,
            line: r.get(3)?,
        });
    }
    Ok(out)
}

fn db_imports(conn: &Connection, file_id: i64) -> Result<Vec<Import>> {
    let mut stmt = conn.prepare_cached(
        "SELECT specifier, target, kind, line, external, weight, symbols FROM imports WHERE src = ?1",
    )?;
    let mut rows = stmt.query([file_id])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(Import {
            specifier: r.get(0)?,
            target: r.get(1)?,
            kind: r.get(2)?,
            line: r.get(3)?,
            external: r.get(4)?,
            weight: r.get(5)?,
            symbols: r.get(6)?,
        });
    }
    Ok(out)
}

pub fn analyze_proposed_edits(
    repo: &Repo,
    store: &Store,
    ex: &Extractors,
    proposed: &[(PathBuf, Vec<u8>)],
    removed: &[PathBuf],
) -> Result<ProposedAnalysis> {
    let mut staged: Vec<(String, PathBuf, Lang, Vec<u8>)> = Vec::new();
    let mut pos_by_rel: HashMap<String, usize> = HashMap::new();
    for (abs, bytes) in proposed {
        let Some(rel) = repo.relative_or_uncreated(abs)? else {
            continue;
        };
        let Some(lang) = Lang::from_path(abs) else {
            continue;
        };
        let canonical_abs = repo.root.join(&rel);
        if let Some(&idx) = pos_by_rel.get(&rel) {
            staged[idx] = (rel, canonical_abs, lang, bytes.clone());
        } else {
            pos_by_rel.insert(rel.clone(), staged.len());
            staged.push((rel, canonical_abs, lang, bytes.clone()));
        }
    }
    if staged.is_empty() && removed.is_empty() {
        return Ok(ProposedAnalysis {
            reviews: Vec::new(),
            findings: Vec::new(),
            proposed_texts: HashMap::new(),
        });
    }

    let conn = store.conn();
    let mut overlay_rels: HashSet<String> = HashSet::with_capacity(staged.len());
    let mut removed_rels: HashSet<String> = HashSet::with_capacity(removed.len());
    let mut excluded_db_rels: HashSet<String> =
        HashSet::with_capacity(staged.len() + removed.len());
    for rem in removed {
        if let Some(rel) = repo.relative_or_uncreated(rem)? {
            removed_rels.insert(rel.clone());
            excluded_db_rels.insert(rel);
        }
    }
    let mut affected = BTreeMap::new();
    if !removed_rels.is_empty() {
        let mut callers = conn.prepare(
            "SELECT f.path, f.lang, i.specifier, i.kind, i.line FROM imports i
             JOIN files f ON f.id = i.src WHERE i.target IN (SELECT value FROM json_each(?1)) ORDER BY f.path, i.line, i.specifier",
        )?;
        let mut rows = callers.query([serde_json::to_string(&removed_rels)?])?;
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            if removed_rels.contains(&path) || pos_by_rel.contains_key(&path) {
                continue;
            }
            if !affected.contains_key(&path) {
                let abs = repo.root.join(&path);
                let bytes =
                    std::fs::read(&abs).with_context(|| format!("reading dependent {path}"))?;
                staged.push((path.clone(), abs, row.get(1)?, bytes));
            }
            affected.entry(path).or_insert_with(Vec::new).push((
                row.get::<_, String>(2)?,
                row.get::<_, ImportKind>(3)?,
                row.get::<_, u32>(4)?,
            ));
        }
    }
    let has_js = staged.iter().any(|(_, _, lang, _)| is_js_lang(Some(*lang)));
    let js_workspaces = if has_js {
        build_js_workspaces_from_db(&repo.root, conn)?
    } else {
        HashMap::new()
    };
    let mut proposed_texts: HashMap<String, String> = HashMap::with_capacity(staged.len());
    let overlay_resolvers = has_js
        .then(|| js::Resolvers::new(js::OverlayFs::with_files(&repo.root, proposed, removed)));
    let mut reviews = Vec::new();
    let mut extracted: Vec<(String, Lang, Extracted)> = Vec::with_capacity(staged.len());
    let mut worker = tags::Worker::default();
    for (rel, abs, lang, bytes) in &staged {
        overlay_rels.insert(rel.clone());
        excluded_db_rels.insert(rel.clone());
        if let Ok(text) = std::str::from_utf8(bytes) {
            proposed_texts.insert(rel.clone(), text.to_string());
        }
        let x = if matches!(lang, Lang::TypeScript | Lang::JavaScript)
            && let Ok(src) = std::str::from_utf8(bytes)
            && let Some(resolvers) = &overlay_resolvers
        {
            js::extract(abs, &repo.root, src, resolvers, &js_workspaces)?
        } else {
            ex.extract(repo, *lang, abs, bytes, &js_workspaces, &mut worker)?
        };
        extracted.push((rel.clone(), *lang, x));
    }
    let generated = generated_paths(repo, extracted.iter().map(|(rel, _, _)| rel.as_str()))?;
    let implementation: BTreeMap<_, _> = extracted
        .iter()
        .filter(|(rel, _, x)| {
            x.parsed
                && x.parse_errors.is_empty()
                && !generated.contains(rel.as_str())
                && cohesion::implementation_path(rel)
        })
        .map(|(rel, _, x)| (rel.as_str(), x))
        .collect();
    let consumers = cohesion::Consumers::proposed(&implementation, &excluded_db_rels);
    for (&rel, x) in &implementation {
        if !affected.contains_key(rel)
            && let Some(text) = proposed_texts.get(rel)
            && let Some(note) = cohesion::review(repo, conn, rel, x, text, &consumers)?
        {
            reviews.push(note);
        }
    }
    if let Some(resolvers) = &overlay_resolvers {
        consumers.review_providers(repo, conn, resolvers, &js_workspaces, &mut reviews)?;
    }
    cohesion::review_visibility(conn, &implementation, &removed_rels, &mut reviews)?;

    for rel in &overlay_rels {
        removed_rels.remove(rel);
    }
    let mut rust_overlay = Vec::new();
    let mut py_overlay = Vec::new();
    let mut go_overlay = Vec::new();
    for (rel, lang, x) in &extracted {
        match lang {
            Lang::Rust => rust_overlay.push((
                rel.clone(),
                x.rust_items
                    .iter()
                    .map(|item| RustItem {
                        kind: item.kind,
                        inline: item.inline.clone(),
                        text: item.text.clone(),
                        line: item.line,
                    })
                    .collect(),
            )),
            Lang::Python => py_overlay.push((
                rel.clone(),
                x.python_items
                    .iter()
                    .map(|item| PythonItem {
                        module: item.module.clone(),
                        names: item.names.clone(),
                        level: item.level,
                        type_only: item.type_only,
                        line: item.line,
                    })
                    .collect(),
            )),
            Lang::Go => go_overlay.push((
                rel.clone(),
                x.has_tests,
                x.go_items
                    .iter()
                    .map(|item| GoItem {
                        path: item.path.clone(),
                        embed: item.embed,
                        line: item.line,
                    })
                    .collect(),
            )),
            Lang::TypeScript | Lang::JavaScript => {}
        }
    }
    let rust_imports = if rust_overlay.is_empty() {
        HashMap::new()
    } else {
        proposed_rust_imports_batch(repo, conn, &overlay_rels, &removed_rels, &rust_overlay)?
    };
    let py_imports = if py_overlay.is_empty() {
        HashMap::new()
    } else {
        proposed_python_imports_batch(conn, &removed_rels, &py_overlay)?
    };
    let go_imports = if go_overlay.is_empty() {
        HashMap::new()
    } else {
        proposed_go_imports_batch(repo, conn, &overlay_rels, &removed_rels, &go_overlay)?
    };

    let graph = Graph::load(conn)?;
    let pagerank = OnceLock::new();
    let codeowners = CodeOwners::load(&repo.root)?;
    let known_tests = known_test_paths_from_db(conn)?;
    let lookup = OwnerLookup {
        graph: &graph,
        pagerank: &pagerank,
        pagerank_config: &repo.config.pagerank,
        codeowners: codeowners.as_ref(),
        known_tests: &known_tests,
    };

    let mut findings = Vec::new();
    let mut overlay_load_edges: HashMap<String, Vec<String>> = HashMap::new();
    let mut overlay_all_edges: HashMap<String, Vec<(String, ImportKind, u32)>> = HashMap::new();
    let mut batch_symbol_owners: HashMap<(String, String, SymbolKind), CanonicalOwner> =
        HashMap::new();
    let mut batch_body_owners: HashMap<(String, String), CanonicalOwner> = HashMap::new();
    let overlay_declarations: HashMap<String, Vec<Symbol>> = extracted
        .iter()
        .filter(|(_, lang, x)| x.parsed && is_js_lang(Some(*lang)))
        .map(|(rel, _, x)| (rel.clone(), x.symbols.clone()))
        .collect();
    let overlay_exports: HashMap<String, HashSet<String>> = extracted
        .iter()
        .filter(|(_, lang, x)| x.parsed && is_js_lang(Some(*lang)))
        .map(|(rel, _, x)| {
            (
                rel.clone(),
                x.symbols
                    .iter()
                    .filter(|s| s.exported && s.kind != SymbolKind::Method)
                    .map(|s| s.name.clone())
                    .collect(),
            )
        })
        .collect();
    let overlay_bindings: HashMap<String, ModuleBindings> = extracted
        .iter()
        .filter(|(_, lang, x)| x.parsed && matches!(lang, Lang::Rust | Lang::Python))
        .map(|(rel, _, x)| (rel.clone(), ModuleBindings::of(x)))
        .collect();
    let import_ownership = ImportOwnership {
        conn,
        overlay_exports: &overlay_exports,
        overlay_declarations: &overlay_declarations,
        overlay_bindings: &overlay_bindings,
        excluded_paths: &excluded_db_rels,
        lookup: &lookup,
    };

    for (rel, lang, x) in extracted {
        if !x.parsed {
            findings.push(ProposedFinding {
                path: rel.clone(),
                line: 1,
                kind: FindingKind::ParseError {
                    reason: x
                        .unparsed_reason
                        .unwrap_or_else(|| "unparseable source".to_string()),
                },
            });
            continue;
        }
        let mut before_parse = db_existing_parse_errors(conn, &rel)?;
        for pe in &x.parse_errors {
            if let Some(count) = before_parse.get_mut(&pe.reason)
                && *count > 0
            {
                *count -= 1;
                continue;
            }
            findings.push(ProposedFinding {
                path: rel.clone(),
                line: pe.line,
                kind: FindingKind::ParseError {
                    reason: pe.reason.clone(),
                },
            });
        }

        let imports: Vec<Import> = match lang {
            Lang::TypeScript | Lang::JavaScript => x.imports,
            Lang::Rust => rust_imports.get(&rel).map_or_else(Vec::new, |v| {
                v.iter()
                    .map(|i| Import {
                        specifier: i.specifier.clone(),
                        target: i.target.clone(),
                        kind: i.kind,
                        line: i.line,
                        external: i.external,
                        weight: i.weight,
                        symbols: i.symbols.clone(),
                    })
                    .collect()
            }),
            Lang::Python => py_imports.get(&rel).map_or_else(Vec::new, |v| {
                v.iter()
                    .map(|i| Import {
                        specifier: i.specifier.clone(),
                        target: i.target.clone(),
                        kind: i.kind,
                        line: i.line,
                        external: i.external,
                        weight: i.weight,
                        symbols: i.symbols.clone(),
                    })
                    .collect()
            }),
            Lang::Go => go_imports.get(&rel).map_or_else(Vec::new, |v| {
                v.iter()
                    .map(|i| Import {
                        specifier: i.specifier.clone(),
                        target: i.target.clone(),
                        kind: i.kind,
                        line: i.line,
                        external: i.external,
                        weight: i.weight,
                        symbols: i.symbols.clone(),
                    })
                    .collect()
            }),
        };

        let mut before_counts = count_weighted_file_problems(conn, repo, &rel)?;
        let mut after_entries: Vec<(LineProblem, usize)> = Vec::new();
        let mut load_targets = Vec::new();
        let mut all_targets = Vec::new();
        for imp in &imports {
            let w = usize::try_from(imp.weight.max(1)).unwrap_or(1);
            if let Some(target) = &imp.target {
                if imp.kind.is_load_time() {
                    load_targets.push(target.clone());
                }
                all_targets.push((target.clone(), imp.kind, imp.line));
                for rule in repo
                    .config
                    .violated_rules(&rel, target, imp.kind.is_type_only())
                {
                    after_entries.push((
                        LineProblem {
                            problem: Problem::Boundary {
                                rule: rule.to_string(),
                                target: target.clone(),
                            },
                            line: imp.line,
                        },
                        w,
                    ));
                }
            } else if !imp.external && is_unresolved_import(imp.kind) {
                after_entries.push((
                    LineProblem {
                        problem: Problem::Unresolved {
                            specifier: imp.specifier.clone(),
                        },
                        line: imp.line,
                    },
                    w,
                ));
            }
        }
        if let Some(previous) = affected.get(&rel) {
            for (specifier, kind, line) in previous {
                if !imports.iter().any(|i| {
                    i.line == *line
                        && i.specifier == *specifier
                        && i.kind == *kind
                        && (i.target.is_some() || (!i.external && is_unresolved_import(i.kind)))
                }) {
                    findings.push(ProposedFinding {
                        path: rel.clone(),
                        line: *line,
                        kind: FindingKind::UnresolvedImport {
                            specifier: specifier.clone(),
                        },
                    });
                }
            }
        }
        overlay_load_edges.insert(rel.clone(), load_targets);
        overlay_all_edges.insert(rel.clone(), all_targets);
        for (lp, w) in after_entries {
            let existing = before_counts.get_mut(&lp.problem);
            let added = match existing {
                Some(rem) if *rem >= w => {
                    *rem -= w;
                    false
                }
                Some(rem) => {
                    *rem = 0;
                    true
                }
                None => true,
            };
            if !added {
                continue;
            }
            match lp.problem {
                Problem::Boundary { rule, target } => findings.push(ProposedFinding {
                    path: rel.clone(),
                    line: lp.line,
                    kind: FindingKind::Boundary {
                        rule,
                        target,
                        chain: Vec::new(),
                    },
                }),
                Problem::Unresolved { specifier } => findings.push(ProposedFinding {
                    path: rel.clone(),
                    line: lp.line,
                    kind: FindingKind::UnresolvedImport { specifier },
                }),
            }
        }

        if affected.contains_key(&rel) {
            continue;
        }
        findings.extend(indirection_findings(
            conn,
            &lookup,
            &rel,
            &x.indirections,
            &imports,
        )?);
        findings.extend(import_ownership.indirect_imports(&rel, &imports)?);
        findings.extend(pass_through_wrappers(&rel, &x.forwarders, &imports));
        if is_dedicated_test_path(&rel) {
            continue;
        }
        let family = lang.family();
        let before = db_existing_symbol_keys(conn, &rel, family)?;
        let before_sym_keys = before.names;
        let before_body_hashes = before.body_hashes;
        for sym in &x.symbols {
            if sym.exported && !sym.test_only {
                for (rule_name, owner_pattern) in
                    repo.config.violated_single_owner_rules(&rel, sym.kind)
                {
                    let owners = query_db_symbol_owners(
                        conn,
                        &sym.name,
                        sym.kind,
                        family,
                        &excluded_db_rels,
                        &lookup,
                    )?;
                    findings.push(ProposedFinding {
                        path: rel.clone(),
                        line: sym.line,
                        kind: FindingKind::SingleOwner {
                            rule: rule_name.to_string(),
                            owner: owner_pattern.to_string(),
                            name: sym.name.clone(),
                            kind: sym.kind,
                            owners,
                        },
                    });
                }
            }

            if is_duplicate_checked_symbol(&rel, lang, sym) {
                let bucket = symbol_kind_conflict_bucket(sym.kind, family);
                let sym_key = (sym.name.to_ascii_lowercase(), bucket);
                if !before_sym_keys.contains(&sym_key) {
                    let mut owners = query_db_symbol_owners(
                        conn,
                        &sym.name,
                        sym.kind,
                        family,
                        &excluded_db_rels,
                        &lookup,
                    )?;
                    let batch_key = (family.to_string(), sym_key.0.clone(), bucket);
                    if let Some(peer) = batch_symbol_owners.get(&batch_key)
                        && peer.path != rel
                    {
                        owners.push(peer.clone());
                        rank_owners(&mut owners);
                    }
                    if !owners.is_empty() {
                        findings.push(ProposedFinding {
                            path: rel.clone(),
                            line: sym.line,
                            kind: FindingKind::DuplicateSymbol {
                                name: sym.name.clone(),
                                kind: sym.kind,
                                owners,
                            },
                        });
                    } else if let std::collections::hash_map::Entry::Vacant(entry) =
                        batch_symbol_owners.entry(batch_key)
                    {
                        let owner = lookup.enrich(
                            rel.clone(),
                            sym.line,
                            sym.name.clone(),
                            sym.kind,
                            sym.signature.clone(),
                        )?;
                        entry.insert(owner);
                    }
                }
            }

            if is_duplicate_body_checked(&rel, lang, sym)
                && !before_body_hashes.contains(&sym.body_hash)
            {
                let mut owners =
                    query_db_body_owners(conn, &sym.body_hash, family, &excluded_db_rels, &lookup)?;
                let batch_key = (family.to_string(), sym.body_hash.clone());
                if let Some(peer) = batch_body_owners.get(&batch_key)
                    && peer.path != rel
                {
                    owners.push(peer.clone());
                    rank_owners(&mut owners);
                }
                let already_dup_name = findings.iter().any(|f| {
                    f.path == rel
                        && f.line == sym.line
                        && matches!(&f.kind, FindingKind::DuplicateSymbol { name, .. } if name == &sym.name)
                });
                if !owners.is_empty() && !already_dup_name {
                    findings.push(ProposedFinding {
                        path: rel.clone(),
                        line: sym.line,
                        kind: FindingKind::DuplicateBody {
                            name: sym.name.clone(),
                            kind: sym.kind,
                            owners,
                        },
                    });
                } else if owners.is_empty()
                    && let std::collections::hash_map::Entry::Vacant(entry) =
                        batch_body_owners.entry(batch_key)
                {
                    let owner = lookup.enrich(
                        rel.clone(),
                        sym.line,
                        sym.name.clone(),
                        sym.kind,
                        sym.signature.clone(),
                    )?;
                    entry.insert(owner);
                }
            }
        }
    }

    for rel in &removed_rels {
        overlay_load_edges.insert(rel.clone(), Vec::new());
    }
    for cycle in graph.new_cycles_with_overlay(&overlay_load_edges) {
        let anchor = cycle
            .iter()
            .find(|p| overlay_rels.contains(*p))
            .cloned()
            .unwrap_or_else(|| cycle.first().cloned().unwrap_or_default());
        findings.push(ProposedFinding {
            path: anchor,
            line: 1,
            kind: FindingKind::Cycle { cycle },
        });
    }

    if repo.config.has_transitive_boundaries() {
        for v in graph.new_transitive_boundary_violations_with_overlay(
            &repo.config,
            &overlay_all_edges,
            &removed_rels,
        ) {
            findings.push(ProposedFinding {
                path: v.from,
                line: v.line,
                kind: FindingKind::Boundary {
                    rule: v.rule,
                    target: v.to,
                    chain: v.chain,
                },
            });
        }
    }

    reviews.sort();
    Ok(ProposedAnalysis {
        reviews,
        findings,
        proposed_texts,
    })
}

fn head_symbols_for_path(
    repo: &Repo,
    head_tree: Option<&gix::Tree<'_>>,
    ex: &Extractors,
    js_workspaces: &HashMap<String, js::WorkspacePkg>,
    rel: &str,
    lang: Lang,
    worker: &mut tags::Worker,
) -> Result<BaselineSymbols> {
    let Some(tree) = head_tree else {
        return Ok(BaselineSymbols::default());
    };
    let Some(entry) = tree.lookup_entry_by_path(Path::new(rel))? else {
        return Ok(BaselineSymbols::default());
    };
    let obj = entry.object()?;
    let bytes = obj.data.as_slice();
    let abs = repo.root.join(rel);
    let x = ex.extract(repo, lang, &abs, bytes, js_workspaces, worker)?;
    let family = lang.family();
    let mut baseline = BaselineSymbols::default();
    for sym in x.symbols {
        if sym.test_only {
            continue;
        }
        if sym.exported {
            let bucket = symbol_kind_conflict_bucket(sym.kind, family);
            baseline
                .names
                .insert((sym.name.to_ascii_lowercase(), bucket));
        }
        if !sym.body_hash.is_empty() {
            baseline.body_hashes.insert(sym.body_hash);
        }
    }
    Ok(baseline)
}

fn db_forwarders(conn: &Connection, file_id: i64) -> Result<Vec<Forwarder>> {
    let mut stmt = conn.prepare_cached(
        "SELECT name, line, callee, specifier FROM forwarders WHERE file_id = ?1 ORDER BY line, name",
    )?;
    let mut rows = stmt.query([file_id])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(Forwarder {
            name: r.get(0)?,
            line: r.get(1)?,
            callee: r.get(2)?,
            specifier: r.get(3)?,
        });
    }
    Ok(out)
}

pub struct IndexedWrapper {
    pub path: String,
    pub line: u32,
    pub name: String,
    pub callee: String,
    pub target: String,
}

pub fn indexed_pass_through_wrappers(conn: &Connection) -> Result<Vec<IndexedWrapper>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT f.id, f.path FROM forwarders w JOIN files f ON f.id = w.file_id ORDER BY f.path",
    )?;
    let files: Vec<(i64, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (file_id, path) in files {
        let imports = db_imports(conn, file_id)?;
        for finding in pass_through_wrappers(&path, &db_forwarders(conn, file_id)?, &imports) {
            if let FindingKind::PassThroughWrapper {
                name,
                callee,
                target,
            } = finding.kind
            {
                out.push(IndexedWrapper {
                    path: finding.path,
                    line: finding.line,
                    name,
                    callee,
                    target,
                });
            }
        }
    }
    Ok(out)
}

pub fn analyze_working_tree_paths(
    repo: &Repo,
    conn: &Connection,
    ex: &Extractors,
    paths: &[String],
) -> Result<Vec<ProposedFinding>> {
    let target_set: HashSet<String> = paths
        .iter()
        .filter(|p| Lang::from_path(Path::new(p)).is_some())
        .cloned()
        .collect();
    if target_set.is_empty() {
        return Ok(Vec::new());
    }
    let graph = Graph::load(conn)?;
    let pagerank = OnceLock::new();
    let codeowners = CodeOwners::load(&repo.root)?;
    let known_tests = known_test_paths_from_db(conn)?;
    let lookup = OwnerLookup {
        graph: &graph,
        pagerank: &pagerank,
        pagerank_config: &repo.config.pagerank,
        codeowners: codeowners.as_ref(),
        known_tests: &known_tests,
    };
    let has_js = target_set.iter().any(|p| {
        matches!(
            Lang::from_path(Path::new(p)),
            Some(Lang::TypeScript | Lang::JavaScript)
        )
    });
    let js_workspaces = if has_js {
        build_js_workspaces_from_db(&repo.root, conn)?
    } else {
        HashMap::new()
    };

    let mut findings = Vec::new();
    let mut sorted_paths: Vec<String> = target_set.iter().cloned().collect();
    sorted_paths.sort();
    let git = repo.open_git()?;
    let head_commit = match &git {
        Some(git) => {
            let mut head_ref = git.head()?;
            match head_ref.try_peel_to_id()? {
                Some(id) => Some(id.object()?.peel_to_commit()?),
                None => None,
            }
        }
        None => None,
    };
    let head_tree = match &head_commit {
        Some(commit) => Some(commit.tree()?),
        None => None,
    };
    let mut head_worker = tags::Worker::default();
    let no_overlay_exports = HashMap::new();
    let no_overlay_declarations = HashMap::new();
    let no_overlay_bindings = HashMap::new();
    let no_exclusions = HashSet::new();
    let import_ownership = ImportOwnership {
        conn,
        overlay_exports: &no_overlay_exports,
        overlay_declarations: &no_overlay_declarations,
        overlay_bindings: &no_overlay_bindings,
        excluded_paths: &no_exclusions,
        lookup: &lookup,
    };

    for rel in &sorted_paths {
        let row: Option<WorkingFileMeta> = conn
            .query_row(
                "SELECT id, lang, parsed, unparsed_reason, generated FROM files WHERE path = ?1",
                [rel],
                |r| {
                    Ok(WorkingFileMeta {
                        file_id: r.get(0)?,
                        lang: r.get(1)?,
                        parsed: r.get(2)?,
                        unparsed_reason: r.get(3)?,
                        generated: r.get(4)?,
                    })
                },
            )
            .optional()?;
        let Some(WorkingFileMeta {
            file_id,
            lang: Some(lang),
            parsed,
            unparsed_reason,
            generated,
        }) = row
        else {
            continue;
        };
        if !parsed {
            findings.push(ProposedFinding {
                path: rel.clone(),
                line: 1,
                kind: FindingKind::ParseError {
                    reason: unparsed_reason.unwrap_or_else(|| "unparseable source".to_string()),
                },
            });
            continue;
        }
        {
            let mut stmt = conn.prepare(
                "SELECT line, reason FROM parse_errors WHERE file_id = ?1 ORDER BY line",
            )?;
            let mut rows = stmt.query([file_id])?;
            while let Some(r) = rows.next()? {
                findings.push(ProposedFinding {
                    path: rel.clone(),
                    line: r.get(0)?,
                    kind: FindingKind::ParseError { reason: r.get(1)? },
                });
            }
        }
        for lp in file_problems(conn, repo, rel)? {
            match lp.problem {
                Problem::Boundary { rule, target } => findings.push(ProposedFinding {
                    path: rel.clone(),
                    line: lp.line,
                    kind: FindingKind::Boundary {
                        rule,
                        target,
                        chain: Vec::new(),
                    },
                }),
                Problem::Unresolved { specifier } => findings.push(ProposedFinding {
                    path: rel.clone(),
                    line: lp.line,
                    kind: FindingKind::UnresolvedImport { specifier },
                }),
            }
        }
        let imports = db_imports(conn, file_id)?;
        findings.extend(indirection_findings(
            conn,
            &lookup,
            rel,
            &db_indirections(conn, file_id)?,
            &imports,
        )?);
        findings.extend(import_ownership.indirect_imports(rel, &imports)?);
        findings.extend(pass_through_wrappers(
            rel,
            &db_forwarders(conn, file_id)?,
            &imports,
        ));
        if generated || is_dedicated_test_path(rel) {
            continue;
        }
        let head = head_symbols_for_path(
            repo,
            head_tree.as_ref(),
            ex,
            &js_workspaces,
            rel,
            lang,
            &mut head_worker,
        )?;
        let head_names = head.names;
        let head_bodies = head.body_hashes;
        let self_only: HashSet<String> = std::iter::once(rel.clone()).collect();
        let family = lang.family();
        let mut stmt = conn.prepare(
            "SELECT name, kind, line, exported, test_only, signature, body_hash
             FROM symbols
             WHERE file_id = ?1
             ORDER BY line, name",
        )?;
        let mut rows = stmt.query([file_id])?;
        while let Some(r) = rows.next()? {
            let name: String = r.get(0)?;
            let kind_str: String = r.get(1)?;
            let kind: SymbolKind = kind_str.parse()?;
            let line: u32 = r.get(2)?;
            let exported: bool = r.get(3)?;
            let test_only: bool = r.get(4)?;
            let signature: String = r.get(5)?;
            let body_hash: String = r.get(6)?;
            let sym = Symbol {
                name: name.clone(),
                kind,
                line,
                end_line: line,
                exported,
                test_only,
                signature,
                body_hash: body_hash.clone(),
            };
            if exported && !test_only {
                for (rule_name, owner_pattern) in repo.config.violated_single_owner_rules(rel, kind)
                {
                    let owners =
                        query_db_symbol_owners(conn, &name, kind, family, &self_only, &lookup)?;
                    findings.push(ProposedFinding {
                        path: rel.clone(),
                        line,
                        kind: FindingKind::SingleOwner {
                            rule: rule_name.to_string(),
                            owner: owner_pattern.to_string(),
                            name: name.clone(),
                            kind,
                            owners,
                        },
                    });
                }
            }
            if is_duplicate_checked_symbol(rel, lang, &sym) {
                let key = (
                    name.to_ascii_lowercase(),
                    symbol_kind_conflict_bucket(kind, family),
                );
                if !head_names.contains(&key) {
                    let owners =
                        query_db_symbol_owners(conn, &name, kind, family, &self_only, &lookup)?;
                    if !owners.is_empty() {
                        findings.push(ProposedFinding {
                            path: rel.clone(),
                            line,
                            kind: FindingKind::DuplicateSymbol {
                                name: name.clone(),
                                kind,
                                owners,
                            },
                        });
                    }
                }
            }
            if is_duplicate_body_checked(rel, lang, &sym) && !head_bodies.contains(&body_hash) {
                let owners = query_db_body_owners(conn, &body_hash, family, &self_only, &lookup)?;
                let already_dup_name = findings.iter().any(|f| {
                    f.path == *rel
                        && f.line == line
                        && matches!(&f.kind, FindingKind::DuplicateSymbol { name: n, .. } if n == &name)
                });
                if !owners.is_empty() && !already_dup_name {
                    findings.push(ProposedFinding {
                        path: rel.clone(),
                        line,
                        kind: FindingKind::DuplicateBody { name, kind, owners },
                    });
                }
            }
        }
    }

    for cycle in graph.cycles() {
        if let Some(anchor) = cycle.iter().find(|p| target_set.contains(*p)) {
            findings.push(ProposedFinding {
                path: anchor.clone(),
                line: 1,
                kind: FindingKind::Cycle { cycle },
            });
        }
    }

    if repo.config.has_transitive_boundaries() {
        for v in graph.transitive_boundary_violations(&repo.config) {
            if v.chain.iter().any(|p| target_set.contains(p)) {
                findings.push(ProposedFinding {
                    path: v.from,
                    line: v.line,
                    kind: FindingKind::Boundary {
                        rule: v.rule,
                        target: v.to,
                        chain: v.chain,
                    },
                });
            }
        }
    }

    Ok(findings)
}

pub fn reset(store: &mut Store) -> Result<()> {
    store.write(|tx| {
        tx.execute_batch(
            "DELETE FROM files; DELETE FROM file_revs; DELETE FROM author_revs; DELETE FROM pair_revs; DELETE FROM meta;",
        )?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use anyhow::Result;

    use super::{
        BodySyntax, Extractors, Lines, Symbol, SymbolKind, analyze_proposed_edits,
        is_duplicate_body_checked, is_duplicate_checked_symbol, sync,
    };
    use crate::{
        repo::{Lang, Repo},
        store::Store,
    };
    use anyhow::bail;

    fn proposed_fixture(
        files: &[(&str, &str)],
    ) -> Result<(tempfile::TempDir, Repo, Store, Extractors)> {
        let temp = tempfile::tempdir()?;
        let _repository = gix::init(temp.path())?;
        std::fs::write(temp.path().join(".codemap.toml"), "exclude = []\n")?;
        for (rel, text) in files {
            let path = temp.path().join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, text)?;
        }
        let repo = Repo::discover(temp.path())?
            .ok_or_else(|| anyhow::anyhow!("fixture did not discover a repository"))?;
        let mut store = Store::open(&repo.db_path)?;
        let extractors = Extractors::new()?;
        sync(&repo, &mut store, &extractors)?;
        Ok((temp, repo, store, extractors))
    }

    #[test]
    fn lines_map_offsets() -> Result<()> {
        let src = "a\nbc\n\nd";
        let l = Lines::new(src);
        let got = (
            l.line_of(0),
            l.line_of(2),
            l.line_of(3),
            l.line_of(5),
            l.line_of(6),
        );
        if got != (1, 2, 2, 3, 4) {
            bail!("unexpected lines: {got:?}");
        }
        if l.text(src, 3) != "bc" || l.text(src, 6) != "d" {
            bail!("unexpected line text");
        }
        let crlf = "fn a() {}\r\nfn b() {}\r\n";
        let lc = Lines::new(crlf);
        if lc.text(crlf, 0) != "fn a() {}" || lc.text(crlf, 11) != "fn b() {}" {
            bail!("unexpected crlf line text");
        }
        Ok(())
    }

    #[test]
    fn overlay_resolves_aliases_and_same_batch_declaring_owners() -> Result<()> {
        let (_temp, repo, store, extractors) = proposed_fixture(&[
            (
                "tsconfig.json",
                "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"@app/*\":[\"src/*\"]}}}",
            ),
            ("src/entry.ts", "export const base = 0;\n"),
        ])?;
        let proposed = vec![
            (
                repo.root.join("src/entry.ts"),
                b"import { thing } from '@app/barrel';\nexport const out = thing;\n".to_vec(),
            ),
            (
                repo.root.join("src/barrel.ts"),
                b"export { thing } from './owner';\n".to_vec(),
            ),
            (
                repo.root.join("src/owner.ts"),
                b"export const thing = 1;\n".to_vec(),
            ),
        ];
        let analysis = analyze_proposed_edits(&repo, &store, &extractors, &proposed, &[])?;
        let indirect = analysis.findings.iter().find(|finding| {
            matches!(
                &finding.kind,
                super::FindingKind::IndirectImport { owners, .. }
                    if finding.path == "src/entry.ts"
                        && owners.iter().any(|owner| owner.path == "src/owner.ts")
            )
        });
        if indirect.is_none() {
            bail!("aliased same-batch owner missing: {:?}", analysis.findings);
        }
        if analysis.findings.iter().any(|finding| {
            finding.path == "src/barrel.ts"
                && matches!(finding.kind, super::FindingKind::IndirectImport { .. })
        }) {
            bail!("re-export edge was double-flagged: {:?}", analysis.findings);
        }
        Ok(())
    }

    #[test]
    fn delete_only_overlay_reports_indexed_importers() -> Result<()> {
        let (_temp, repo, store, extractors) = proposed_fixture(&[
            (
                "src/entry.ts",
                "import { gone } from './gone';\nexport const out = gone;\n",
            ),
            ("src/gone.ts", "export const gone = 1;\n"),
        ])?;
        let analysis = analyze_proposed_edits(
            &repo,
            &store,
            &extractors,
            &[],
            &[repo.root.join("src/gone.ts")],
        )?;
        if !analysis.findings.iter().any(|finding| {
            finding.path == "src/entry.ts"
                && matches!(
                    &finding.kind,
                    super::FindingKind::UnresolvedImport { specifier } if specifier == "./gone"
                )
        }) {
            bail!(
                "delete-only overlay missed unresolved import: {:?}",
                analysis.findings
            );
        }
        Ok(())
    }

    #[test]
    fn framework_convention_exports_are_scoped_to_route_files() -> Result<()> {
        let mk_sym = |name: &str, kind: SymbolKind| Symbol {
            name: name.to_string(),
            kind,
            line: 1,
            end_line: 1,
            exported: true,
            test_only: false,
            signature: String::new(),
            body_hash: "h".to_string(),
        };
        let dyn_sym = mk_sym("dynamic", SymbolKind::Variable);
        let meta_sym = mk_sym("metadata", SymbolKind::Variable);
        let domain_sym = mk_sym("calculateApr", SymbolKind::Function);
        if is_duplicate_checked_symbol("src/app/embed/[slug]/page.tsx", Lang::TypeScript, &dyn_sym)
            || is_duplicate_checked_symbol("src/app/api/ch/route.ts", Lang::TypeScript, &dyn_sym)
            || is_duplicate_checked_symbol(
                "src/app/embed/[slug]/page.tsx",
                Lang::TypeScript,
                &meta_sym,
            )
            || is_duplicate_body_checked(
                "src/app/embed/[slug]/page.tsx",
                Lang::TypeScript,
                &meta_sym,
            )
        {
            bail!("Next.js route convention exports should be exempt");
        }
        if !is_duplicate_checked_symbol(
            "src/app/embed/[slug]/page.tsx",
            Lang::TypeScript,
            &domain_sym,
        ) {
            bail!("domain functions in route files must still be duplicate-checked");
        }
        if !is_duplicate_checked_symbol("src/lib/meta.ts", Lang::TypeScript, &meta_sym) {
            bail!("non-route metadata export must still be duplicate-checked");
        }
        let tiny_type = "type Props = { readonly params: Promise<{ readonly slug: string }> }";
        if !BodySyntax::default()
            .normalized_body_hash(tiny_type, 0..tiny_type.len(), 5..10, SymbolKind::Type)
            .is_empty()
        {
            bail!("short type alias should not produce a duplicate body hash");
        }
        Ok(())
    }
}
