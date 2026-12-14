use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, anyhow};
use rayon::prelude::*;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::{
    lang::{js, tags},
    repo::{self, Lang, Repo, rel_string},
    resolve::{go, python, rust},
    store::{ImportKind, Store, delete_meta, get_meta, set_meta},
};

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

pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub line: u32,
    pub end_line: u32,
    pub exported: bool,
    pub signature: String,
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

pub struct Extracted {
    pub parsed: bool,
    pub unparsed_reason: Option<String>,
    pub parse_errors: Vec<ParseError>,
    pub has_tests: bool,
    pub go_is_main: bool,
    pub symbols: Vec<Symbol>,
    pub imports: Vec<Import>,
    pub skeleton: Option<String>,
    pub rust_items: Vec<RustItem>,
    pub python_items: Vec<PythonItem>,
    pub go_items: Vec<GoItem>,
}

impl Extracted {
    pub fn unparsed(reason: &str) -> Extracted {
        Extracted {
            parsed: false,
            unparsed_reason: Some(reason.to_string()),
            parse_errors: Vec::new(),
            has_tests: false,
            go_is_main: false,
            symbols: Vec::new(),
            imports: Vec::new(),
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
    fn from_name(name: &str) -> Option<ManifestKind> {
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

fn is_ts_config_name(name: &str) -> bool {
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
    let walker = ignore::WalkBuilder::new(&repo.root)
        .hidden(false)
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

fn gitattributes_stamp(repo: &Repo) -> String {
    let mut s = String::new();
    for p in [
        repo.root.join(".gitattributes"),
        repo.git_dir.join("info/attributes"),
    ] {
        if let Ok(m) = std::fs::metadata(&p)
            && let Ok(t) = stamp(&m)
        {
            s.push_str(&format!("{}:{}:{};", p.display(), t.mtime_ns, t.size));
        }
    }
    s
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
    sync: Mutex<()>,
}

impl Indexer {
    pub fn new() -> Result<Indexer> {
        Ok(Indexer {
            extractors: Extractors::new()?,
            sync: Mutex::new(()),
        })
    }

    pub fn synced_store(&self, repo: &Repo) -> Result<Store> {
        let mut store = Store::open(&repo.db_path)?;
        let _guard = self
            .sync
            .lock()
            .map_err(|_| anyhow!("a previous sync panicked"))?;
        sync(repo, &mut store, &self.extractors)?;
        Ok(store)
    }
}

fn acquire_sync_lock(repo: &Repo) -> Result<std::fs::File> {
    let lock_path = repo.db_path.with_extension("sync.lock");
    let lock = std::fs::File::create(&lock_path)
        .with_context(|| format!("creating {}", lock_path.display()))?;
    lock.lock()
        .with_context(|| format!("locking {}", lock_path.display()))?;
    Ok(lock)
}

pub fn sync(repo: &Repo, store: &mut Store, ex: &Extractors) -> Result<(SyncReport, Scan)> {
    let _lock = acquire_sync_lock(repo)?;
    sync_inner(repo, store, ex)
}

fn sync_inner(repo: &Repo, store: &mut Store, ex: &Extractors) -> Result<(SyncReport, Scan)> {
    repo::ensure_config_schema(&repo.root)?;
    let sync_dirty = get_meta(store.conn(), "sync_dirty")?.is_some();
    let scan = scan(repo)?;
    let mut existing: HashMap<String, Stored> = HashMap::new();
    {
        let mut stmt = store
            .conn()
            .prepare("SELECT path, mtime_ns, size, hash, extractor FROM files")?;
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
                stored.stamp != c.stamp || (c.lang.is_some() && other_extractor(stored))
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
    let attrs_fp = gitattributes_stamp(repo);
    let aux_fp =
        fingerprint([manifests_fp.as_str(), js_cfg_fp.as_str(), attrs_fp.as_str()].into_iter());
    let aux_changed =
        get_meta(store.conn(), "aux_fingerprint")?.as_deref() != Some(aux_fp.as_str());
    let js_cfg_changed =
        get_meta(store.conn(), "js_config_fingerprint")?.as_deref() != Some(js_cfg_fp.as_str());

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
    let mut all_removed = removed.clone();
    let mut added_any = false;
    for lang in removed.iter().filter_map(|p| Lang::from_path(Path::new(p))) {
        touched_langs.insert(lang);
    }
    let structural = !removed.is_empty() || work.iter().any(|w| !matches!(w, Work::Touch { .. }));
    let needs_relink = structural || aux_changed || sync_dirty;
    store.write(|tx| {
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
                }
                Work::Vanished(rel) => {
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
                    x,
                } => {
                    write_file(tx, rel, *lang, *stamp, hash, extractor, x)?;
                    touched_langs.insert(*lang);
                    if *is_new {
                        added_any = true;
                    }
                    report.extracted += 1;
                }
            }
        }
        Ok(())
    })?;
    report.removed += removed.len();

    if needs_relink {
        let has_lang = |store: &Store, lang: Lang| -> Result<bool> {
            Ok(store.conn().query_row(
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
                store,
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
            store.write(|tx| {
                for (key, note) in [("js_note", js_note), ("npm_note", npm_note)] {
                    match note {
                        Some(note) => set_meta(tx, key, &note)?,
                        None => delete_meta(tx, key)?,
                    }
                }
                Ok(())
            })?;
        }
        let cargo_changed =
            get_meta(store.conn(), "cargo_fingerprint")?.as_deref() != Some(cargo_fp.as_str());
        if touched_langs.contains(&Lang::Rust)
            || cargo_changed
            || sync_dirty
            || ((added_any || !all_removed.is_empty()) && has_lang(store, Lang::Rust)?)
        {
            link_rust(
                repo,
                store,
                &scan.manifests,
                (cargo_changed || sync_dirty).then_some(CargoRefresh {
                    manifests: &scan.manifests,
                    fingerprint: &cargo_fp,
                }),
            )?;
        }
        let py_changed =
            get_meta(store.conn(), "python_fingerprint")?.as_deref() != Some(py_fp.as_str());
        if touched_langs.contains(&Lang::Python) || py_changed || sync_dirty {
            link_python(store, &scan.manifests, &py_fp)?;
        }
        let go_changed =
            get_meta(store.conn(), "go_fingerprint")?.as_deref() != Some(go_fp.as_str());
        if touched_langs.contains(&Lang::Go)
            || go_changed
            || sync_dirty
            || ((added_any || !all_removed.is_empty()) && has_lang(store, Lang::Go)?)
        {
            link_go(repo, store, &scan.manifests, &go_fp)?;
        }
        assign_packages(store, &scan.manifests, None)?;
        mark_generated(repo, store, None)?;
        store.write(|tx| {
            set_meta(tx, "aux_fingerprint", &aux_fp)?;
            set_meta(tx, "js_config_fingerprint", &js_cfg_fp)?;
            delete_meta(tx, "sync_dirty")?;
            Ok(())
        })?;
    }
    if js_cfg_changed || get_meta(store.conn(), "jest_configs")?.is_none() {
        let (configs, notes) = if npm_read {
            (jest_configs, jest_notes)
        } else {
            let pkg = npm_packages(&repo.root, &scan.manifests, &scan.jest_configs);
            (pkg.jest_configs, pkg.jest_notes)
        };
        let json = serde_json::to_string(&configs)?;
        let jest_note = (!notes.is_empty()).then(|| format!("Jest config: {}", notes.join("; ")));
        store.write(|tx| {
            set_meta(tx, "jest_configs", &json)?;
            match &jest_note {
                Some(note) => set_meta(tx, "jest_note", note)?,
                None => delete_meta(tx, "jest_note")?,
            }
            Ok(())
        })?;
    }
    report.notes.extend(index_notes(store.conn())?);
    report.files = store
        .conn()
        .query_row(
            "SELECT count(*) FROM files WHERE lang IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0),
        )?
        .try_into()?;
    report.tracked_files = store
        .conn()
        .query_row("SELECT count(*) FROM files", [], |r| r.get::<_, i64>(0))?
        .try_into()?;
    report.unparsed = store
        .conn()
        .query_row(
            "SELECT count(*) FROM files WHERE lang IS NOT NULL AND parsed = 0",
            [],
            |r| r.get::<_, i64>(0),
        )?
        .try_into()?;
    Ok((report, scan))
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
    let meta = std::fs::metadata(&exe)
        .with_context(|| format!("reading the metadata of {}", exe.display()))?;
    let mtime = meta
        .modified()
        .with_context(|| format!("reading the modification time of {}", exe.display()))?
        .duration_since(std::time::UNIX_EPOCH)
        .with_context(|| format!("{} has a modification time before 1970", exe.display()))?;
    Ok(format!("{}:{}", meta.len(), mtime.as_nanos()))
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
    tx.execute("DELETE FROM parse_errors WHERE file_id = ?1", [id])?;
    if matches!(lang, Lang::TypeScript | Lang::JavaScript) {
        tx.execute("DELETE FROM imports WHERE src = ?1", [id])?;
    }
    let mut err =
        tx.prepare_cached("INSERT INTO parse_errors(file_id, line, reason) VALUES (?1, ?2, ?3)")?;
    for e in &x.parse_errors {
        err.execute(params![id, e.line, e.reason])?;
    }
    let mut sym = tx.prepare_cached("INSERT INTO symbols(file_id, name, kind, line, end_line, exported, signature) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")?;
    for s in &x.symbols {
        sym.execute(params![
            id,
            s.name,
            <&'static str>::from(s.kind),
            s.line,
            s.end_line,
            s.exported,
            s.signature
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
    Ok(id)
}

fn relink_js(
    repo: &Repo,
    store: &mut Store,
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
    let early: HashMap<i64, (PendingImport, (Option<String>, bool))> =
        pending_js_imports(store.conn(), &removed_set, added_any, full_relink)?
            .into_par_iter()
            .map(|p| {
                let resolved = resolve(&p);
                (p.rowid, (p, resolved))
            })
            .collect();
    store.write(|tx| {
        let mut upd =
            tx.prepare_cached("UPDATE imports SET target = ?2, external = ?3 WHERE rowid = ?1")?;
        for p in pending_js_imports(tx, &removed_set, added_any, full_relink)? {
            let (target, external) = match early.get(&p.rowid) {
                Some((read_early, resolved)) if *read_early == p => resolved.clone(),
                _ => resolve(&p),
            };
            upd.execute(params![p.rowid, target, external])?;
        }
        Ok(())
    })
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
    store: &mut Store,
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
    store.write(|tx| {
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
    })
}

fn link_python(store: &mut Store, manifests: &[Manifest], py_fp: &str) -> Result<()> {
    let py_manifests: Vec<&str> = manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Python)
        .map(|m| m.rel.as_str())
        .collect();
    store.write(|tx| {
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
    })
}

fn link_go(repo: &Repo, store: &mut Store, manifests: &[Manifest], go_fp: &str) -> Result<()> {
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
    store.write(|tx| {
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
    })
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

fn assign_packages(store: &mut Store, manifests: &[Manifest], only: Option<&str>) -> Result<()> {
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
    store.write(|tx| {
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
    })
}

fn mark_generated(repo: &Repo, store: &mut Store, only: Option<&str>) -> Result<()> {
    use gix::attrs::StateRef;
    let git = repo.open_git()?;
    let index = git.index_or_empty()?;
    let mut stack = git.attributes_only(
        &index,
        gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
    )?;
    let mut outcome = stack.selected_attribute_matches(["linguist-generated", "linguist-vendored"]);
    store.write(|tx| {
        let mut upd = tx.prepare_cached("UPDATE files SET generated = ?2 WHERE id = ?1")?;
        for row in file_rows(tx, only)? {
            outcome.reset();
            stack
                .at_entry(Path::new(&row.path), None)?
                .matching_attributes(&mut outcome);
            let mut explicit_true = false;
            let mut explicit_false = false;
            for m in outcome.iter_selected() {
                match m.assignment.state {
                    StateRef::Set => explicit_true = true,
                    StateRef::Value(v) if v.as_bstr() == "true" => explicit_true = true,
                    StateRef::Unset => explicit_false = true,
                    StateRef::Value(v) if v.as_bstr() == "false" => explicit_false = true,
                    StateRef::Value(_) | StateRef::Unspecified => {}
                }
            }
            let generated = explicit_true && !explicit_false;
            if generated != row.generated {
                upd.execute(params![row.id, generated])?;
            }
        }
        Ok(())
    })
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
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
                for rule in repo.config.violated_rules(path, &t) {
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

pub fn sync_file(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    abs: &Path,
) -> Result<Vec<LineProblem>> {
    let _lock = acquire_sync_lock(repo)?;
    let Some(rel) = repo.relative(abs) else {
        return Ok(Vec::new());
    };
    let lang = Lang::from_path(abs);
    let known: Option<i64> = store
        .conn()
        .query_row("SELECT id FROM files WHERE path = ?1", [&rel], |r| r.get(0))
        .optional()?;
    let before = file_problems(store.conn(), repo, &rel)?;
    let file_name = abs.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let invalidates_graph = ManifestKind::from_name(file_name).is_some()
        || is_ts_config_name(file_name)
        || matches!(
            file_name,
            "pnpm-workspace.yaml" | ".codemap.toml" | "CODEOWNERS" | ".gitattributes"
        )
        || matches!(
            rel.as_str(),
            ".codemap/config.toml" | ".github/CODEOWNERS" | "docs/CODEOWNERS"
        );
    let needs_walk = known.is_none()
        || invalidates_graph
        || get_meta(store.conn(), "sync_dirty")?.is_some()
        || (lang == Some(Lang::Rust) && get_meta(store.conn(), "cargo_workspaces")?.is_none())
        || (lang == Some(Lang::Python) && get_meta(store.conn(), "python_fingerprint")?.is_none())
        || (lang == Some(Lang::Go) && get_meta(store.conn(), "go_fingerprint")?.is_none());
    if needs_walk {
        sync_inner(repo, store, ex)?;
    } else {
        ex.resolvers.clear_cache();
        match lang {
            None => match std::fs::metadata(abs) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    sync_inner(repo, store, ex)?;
                }
                Err(e) => return Err(e).with_context(|| format!("reading metadata of {rel}")),
                Ok(meta) => {
                    let st = stamp(&meta)?;
                    store.write(|tx| {
                        write_non_code_file(tx, &rel, st)?;
                        Ok(())
                    })?;
                    mark_generated(repo, store, Some(&rel))?;
                }
            },
            Some(lang) => match std::fs::read(abs) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    sync_inner(repo, store, ex)?;
                }
                Err(e) => return Err(e).with_context(|| format!("reading {rel}")),
                Ok(bytes) => {
                    let st = stamp(&std::fs::metadata(abs)?)?;
                    let hash = blake3::hash(&bytes).as_bytes().to_vec();
                    let js_workspaces = if matches!(lang, Lang::TypeScript | Lang::JavaScript) {
                        build_js_workspaces_from_db(&repo.root, store.conn())?
                    } else {
                        HashMap::<String, js::WorkspacePkg>::new()
                    };
                    let x = ex.extract(
                        repo,
                        lang,
                        abs,
                        &bytes,
                        &js_workspaces,
                        &mut tags::Worker::default(),
                    )?;
                    let extractor = extractor_identity()?;
                    store.write(|tx| {
                        set_meta(tx, "sync_dirty", "1")?;
                        write_file(tx, &rel, lang, st, &hash, extractor, &x)
                    })?;
                    match lang {
                        Lang::Rust => {
                            let manifests = manifests_from_db(store.conn())?;
                            link_rust(repo, store, &manifests, None)?;
                        }
                        Lang::Python => {
                            let manifests = manifests_from_db(store.conn())?;
                            let py_fp =
                                get_meta(store.conn(), "python_fingerprint")?.unwrap_or_default();
                            link_python(store, &manifests, &py_fp)?;
                        }
                        Lang::Go => {
                            let manifests = manifests_from_db(store.conn())?;
                            let go_fp =
                                get_meta(store.conn(), "go_fingerprint")?.unwrap_or_default();
                            link_go(repo, store, &manifests, &go_fp)?;
                        }
                        Lang::TypeScript | Lang::JavaScript => {}
                    }
                    mark_generated(repo, store, Some(&rel))?;
                    store.write(|tx| delete_meta(tx, "sync_dirty"))?;
                }
            },
        }
    }
    let after = file_problems(store.conn(), repo, &rel)?;
    let old: BTreeSet<&Problem> = before.iter().map(|p| &p.problem).collect();
    Ok(after
        .into_iter()
        .filter(|p| !old.contains(&p.problem))
        .collect())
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
    use anyhow::bail;

    use super::*;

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
}
