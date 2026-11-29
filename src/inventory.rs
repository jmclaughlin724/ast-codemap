//! Keeps the index in step with the work tree: walk (gitignore-aware), stat, hash, extract in
//! parallel, write in one transaction, then the cross-file passes (Rust module tree, Python edges
//! from ruff, owning manifest, linguist-generated attributes).

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result};
use rayon::prelude::*;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;

use crate::{
    lang::{js, tags},
    repo::{Lang, Repo, rel_string},
    resolve::{python, rust},
    store::{ImportKind, Store, delete_meta, get_meta, set_meta},
};

/// 1-based line lookup for byte offsets.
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

    /// The text of the line containing `byte`, without its newline.
    pub fn text<'a>(&self, src: &'a str, byte: usize) -> &'a str {
        let i = self.index(byte);
        let start = self.starts.get(i).copied().unwrap_or(0);
        let end = self
            .starts
            .get(i + 1)
            .map_or(src.len(), |e| e.saturating_sub(1));
        src.get(start..end).unwrap_or_default()
    }
}

pub struct Symbol {
    pub name: String,
    pub kind: String,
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
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, strum::Display, strum::EnumString, strum::IntoStaticStr,
)]
#[strum(serialize_all = "snake_case")]
pub enum RustItemKind {
    Mod,
    Use,
}

/// A `mod name;` declaration or one path of a `use` declaration, with the inline modules
/// (`mod a { mod b { ... } }`) it sits in, outermost first.
#[derive(Debug, PartialEq, Eq)]
pub struct RustItem {
    pub kind: RustItemKind,
    pub inline: Vec<String>,
    pub text: String,
    pub line: u32,
}

pub struct Extracted {
    pub parsed: bool,
    pub symbols: Vec<Symbol>,
    pub imports: Vec<Import>,
    pub skeleton: Option<String>,
    pub rust_items: Vec<RustItem>,
}

impl Extracted {
    pub fn unparsed() -> Extracted {
        Extracted {
            parsed: false,
            symbols: Vec::new(),
            imports: Vec::new(),
            skeleton: None,
            rust_items: Vec::new(),
        }
    }
}

/// Process-wide extraction state: the oxc resolver keeps its tsconfig and file-system caches.
pub struct Extractors {
    resolver: oxc_resolver::Resolver,
    tags: tags::Configs,
}

impl Extractors {
    pub fn new() -> Result<Extractors> {
        Ok(Extractors {
            resolver: js::resolver(),
            tags: tags::Configs::new()?,
        })
    }

    fn extract(
        &self,
        lang: Lang,
        abs: &Path,
        root: &Path,
        bytes: &[u8],
        worker: &mut tags::Worker,
    ) -> Result<Extracted> {
        let Ok(src) = std::str::from_utf8(bytes) else {
            return Ok(Extracted::unparsed());
        };
        match lang {
            Lang::TypeScript | Lang::JavaScript => js::extract(abs, root, src, &self.resolver),
            Lang::Rust | Lang::Python | Lang::Go => tags::extract(lang, src, &self.tags, worker),
        }
    }
}

#[derive(Debug, Default, Serialize, schemars::JsonSchema)]
pub struct SyncReport {
    /// Source files in the index after the sync.
    pub files: usize,
    /// Files extracted in this sync.
    pub extracted: usize,
    /// Files removed from the index in this sync.
    pub removed: usize,
    /// Conditions that limit the index, such as a missing `ruff` or `cargo`.
    pub notes: Vec<String>,
}

/// Modification time and size: an unchanged stamp means the file needs no re-read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    mtime_ns: i64,
    size: i64,
}

/// What the index holds for a file.
struct Stored {
    stamp: Stamp,
    hash: Vec<u8>,
}

struct Candidate {
    rel: String,
    abs: PathBuf,
    lang: Lang,
    stamp: Stamp,
}

/// A manifest's ecosystem; the text form (`npm`, `cargo`, `python`, `go`) is derived by strum.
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
            "go.mod" => ManifestKind::Go,
            _ => return None,
        })
    }

    fn for_lang(lang: Lang) -> ManifestKind {
        match lang {
            Lang::TypeScript | Lang::JavaScript => ManifestKind::Npm,
            Lang::Rust => ManifestKind::Cargo,
            Lang::Python => ManifestKind::Python,
            Lang::Go => ManifestKind::Go,
        }
    }
}

pub struct Manifest {
    pub rel: String,
    pub kind: ManifestKind,
    stamp: String,
}

pub struct Scan {
    candidates: Vec<Candidate>,
    pub manifests: Vec<Manifest>,
    notes: Vec<String>,
}

fn stamp(meta: &std::fs::Metadata) -> Result<Stamp> {
    let mtime = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Ok(Stamp {
        mtime_ns: i64::try_from(mtime)?,
        size: i64::try_from(meta.len())?,
    })
}

/// Walk the work tree with the same ignore rules git and ripgrep use (.gitignore, .ignore,
/// .git/info/exclude, global excludes) plus `.codemap.toml` `exclude` patterns.
pub fn scan(repo: &Repo) -> Result<Scan> {
    let mut overrides = ignore::overrides::OverrideBuilder::new(&repo.root);
    for pattern in &repo.config.exclude {
        overrides
            .add(&format!("!{pattern}"))
            .with_context(|| format!("invalid exclude pattern {pattern:?}"))?;
    }
    let walker = ignore::WalkBuilder::new(&repo.root)
        .overrides(overrides.build()?)
        .build();
    let (mut candidates, mut manifests, mut notes) = (Vec::new(), Vec::new(), Vec::new());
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
        }
        if let Some(lang) = Lang::from_path(&abs) {
            candidates.push(Candidate {
                rel,
                abs,
                lang,
                stamp,
            });
        }
    }
    Ok(Scan {
        candidates,
        manifests,
        notes,
    })
}

enum Work {
    Touch {
        rel: String,
        stamp: Stamp,
    },
    Extract {
        rel: String,
        lang: Lang,
        stamp: Stamp,
        hash: Vec<u8>,
        x: Extracted,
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

/// Bring the index up to date with the work tree. Unchanged files cost one `stat`.
pub fn sync(repo: &Repo, store: &mut Store, ex: &Extractors) -> Result<SyncReport> {
    let scan = scan(repo)?;
    let mut existing: HashMap<String, Stored> = HashMap::new();
    {
        let mut stmt = store
            .conn()
            .prepare("SELECT path, mtime_ns, size, hash FROM files")?;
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
    let changed: Vec<&Candidate> = scan
        .candidates
        .iter()
        .filter(|c| {
            existing
                .get(&c.rel)
                .is_none_or(|stored| stored.stamp != c.stamp)
        })
        .collect();

    let root = repo.root.as_path();
    let work: Vec<Work> = changed
        .par_iter()
        .map_init(tags::Worker::new, |worker, c| -> Result<Work> {
            let bytes = match std::fs::read(&c.abs) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(Work::Vanished(c.rel.clone()));
                }
                Err(e) => return Err(e).with_context(|| format!("reading {}", c.rel)),
            };
            let hash = blake3::hash(&bytes).as_bytes().to_vec();
            if existing
                .get(&c.rel)
                .is_some_and(|stored| stored.hash == hash)
            {
                return Ok(Work::Touch {
                    rel: c.rel.clone(),
                    stamp: c.stamp,
                });
            }
            let x = ex
                .extract(c.lang, &c.abs, root, &bytes, worker)
                .with_context(|| format!("extracting {}", c.rel))?;
            Ok(Work::Extract {
                rel: c.rel.clone(),
                lang: c.lang,
                stamp: c.stamp,
                hash,
                x,
            })
        })
        .collect::<Result<_>>()?;

    let manifests_fp = fingerprint(scan.manifests.iter().map(|m| m.stamp.as_str()));
    let cargo_fp = fingerprint(
        scan.manifests
            .iter()
            .filter(|m| m.kind == ManifestKind::Cargo)
            .map(|m| m.stamp.as_str()),
    );
    let attrs_fp = gitattributes_stamp(repo);
    let aux_fp = fingerprint([manifests_fp.as_str(), attrs_fp.as_str()].into_iter());
    let aux_changed = store.meta("aux_fingerprint")?.as_deref() != Some(aux_fp.as_str());

    let mut report = SyncReport {
        notes: scan.notes,
        ..SyncReport::default()
    };
    let mut touched_langs: HashSet<Lang> = HashSet::new();
    for lang in removed.iter().filter_map(|p| Lang::from_path(Path::new(p))) {
        touched_langs.insert(lang);
    }
    let structural = !removed.is_empty() || work.iter().any(|w| !matches!(w, Work::Touch { .. }));
    store.write(|tx| {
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
                Work::Vanished(rel) => {
                    tx.execute("DELETE FROM files WHERE path = ?1", [rel])?;
                    report.removed += 1;
                }
                Work::Extract {
                    rel,
                    lang,
                    stamp,
                    hash,
                    x,
                } => {
                    write_file(tx, rel, *lang, *stamp, hash, x)?;
                    touched_langs.insert(*lang);
                    report.extracted += 1;
                }
            }
        }
        Ok(())
    })?;
    report.removed += removed.len();

    if structural || aux_changed {
        let cargo_changed = store.meta("cargo_fingerprint")?.as_deref() != Some(cargo_fp.as_str());
        if touched_langs.contains(&Lang::Rust) || cargo_changed {
            link_rust(
                repo,
                store,
                cargo_changed.then_some(CargoRefresh {
                    manifests: &scan.manifests,
                    fingerprint: &cargo_fp,
                }),
            )?;
        }
        if touched_langs.contains(&Lang::Python) {
            python_edges(repo, store, None)?;
        }
        assign_packages(store, &scan.manifests, None)?;
        mark_generated(repo, store, None)?;
        store.write(|tx| set_meta(tx, "aux_fingerprint", &aux_fp))?;
    }
    report.notes.extend(index_notes(store.conn())?);
    report.files = store
        .conn()
        .query_row("SELECT count(*) FROM files", [], |r| r.get::<_, i64>(0))?
        .try_into()?;
    Ok(report)
}

/// Notes recorded by the cross-file passes (missing tools, failed metadata).
pub fn index_notes(conn: &Connection) -> Result<Vec<String>> {
    ["rust_note", "python_note"]
        .iter()
        .filter_map(|k| get_meta(conn, k).transpose())
        .collect()
}

fn write_file(
    tx: &Transaction<'_>,
    rel: &str,
    lang: Lang,
    stamp: Stamp,
    hash: &[u8],
    x: &Extracted,
) -> Result<i64> {
    let id: i64 = tx.query_row(
        "INSERT INTO files(path, lang, mtime_ns, size, hash, parsed) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(path) DO UPDATE SET lang = excluded.lang, mtime_ns = excluded.mtime_ns, size = excluded.size,
             hash = excluded.hash, parsed = excluded.parsed
         RETURNING id",
        params![rel, lang, stamp.mtime_ns, stamp.size, hash, x.parsed],
        |r| r.get(0),
    )?;
    tx.execute("DELETE FROM symbols WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM skeletons WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM rust_items WHERE file_id = ?1", [id])?;
    // Python and Rust edges come from the cross-file passes, which rewrite them.
    tx.execute(
        "DELETE FROM imports WHERE src = ?1 AND kind NOT IN (?2, ?3, ?4, ?5)",
        params![
            id,
            ImportKind::Python,
            ImportKind::PythonType,
            ImportKind::Mod,
            ImportKind::Use
        ],
    )?;
    let mut sym = tx.prepare_cached("INSERT INTO symbols(file_id, name, kind, line, end_line, exported, signature) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")?;
    for s in &x.symbols {
        sym.execute(params![
            id,
            s.name,
            s.kind,
            s.line,
            s.end_line,
            s.exported,
            s.signature
        ])?;
    }
    let mut imp = tx.prepare_cached("INSERT INTO imports(src, specifier, target, kind, line, external) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
    for i in &x.imports {
        imp.execute(params![
            id,
            i.specifier,
            i.target,
            i.kind,
            i.line,
            i.external
        ])?;
    }
    if let Some(s) = &x.skeleton {
        tx.execute(
            "INSERT INTO skeletons(file_id, text) VALUES (?1, ?2)",
            params![id, s],
        )?;
    }
    let mut item = tx.prepare_cached(
        "INSERT INTO rust_items(file_id, kind, inline, text, line) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for i in &x.rust_items {
        item.execute(params![
            id,
            <&str>::from(i.kind),
            i.inline.join("::"),
            i.text,
            i.line
        ])?;
    }
    Ok(id)
}

/// Rebuild Rust `mod`/`use` edges from the module tree. With `refresh`, crate roots are read
/// again from `cargo metadata` and cached under that Cargo.toml fingerprint; otherwise the cached
/// roots are used.
/// The Cargo manifests to read again with `cargo metadata`, and their fingerprint.
struct CargoRefresh<'a> {
    manifests: &'a [Manifest],
    fingerprint: &'a str,
}

/// The workspaces cached by the last `cargo metadata` runs (`cargo_metadata::Metadata` JSON).
pub fn cached_workspaces(conn: &Connection) -> Result<Vec<cargo_metadata::Metadata>> {
    get_meta(conn, "cargo_workspaces")?
        .map_or(Ok(Vec::new()), |json| Ok(serde_json::from_str(&json)?))
}

fn link_rust(repo: &Repo, store: &mut Store, refresh: Option<CargoRefresh<'_>>) -> Result<()> {
    let (workspaces, note) = match &refresh {
        Some(r) => {
            let cargo: Vec<&str> = r
                .manifests
                .iter()
                .filter(|m| m.kind == ManifestKind::Cargo)
                .map(|m| m.rel.as_str())
                .collect();
            match rust::workspaces(&repo.root, &cargo) {
                Ok(p) => (p, None),
                Err(e) => (
                    Vec::new(),
                    Some(format!("Rust module edges unavailable: {e:#}")),
                ),
            }
        }
        None => (cached_workspaces(store.conn())?, store.meta("rust_note")?),
    };
    let crates = rust::crates(&repo.root, &workspaces);
    let conn = store.conn();
    let files: HashSet<String> = conn
        .prepare("SELECT path FROM files WHERE lang = ?1")?
        .query_map([Lang::Rust], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut items = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT f.id, f.path, r.kind, r.inline, r.text, r.line FROM rust_items r JOIN files f ON f.id = r.file_id")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let inline: String = r.get(3)?;
            items.push(rust::Item {
                file_id: r.get(0)?,
                path: r.get(1)?,
                item: RustItem {
                    kind: r.get::<_, String>(2)?.parse()?,
                    inline: inline
                        .split("::")
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect(),
                    text: r.get(4)?,
                    line: r.get(5)?,
                },
            });
        }
    }
    let edges = rust::link(&files, &items, &crates);
    store.write(|tx| {
        tx.execute("DELETE FROM imports WHERE kind IN (?1, ?2)", params![ImportKind::Mod, ImportKind::Use])?;
        let mut ins = tx.prepare_cached("INSERT INTO imports(src, specifier, target, kind, line, external) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
        for e in &edges {
            let i = &e.import;
            ins.execute(params![e.src, i.specifier, i.target, i.kind, i.line, i.external])?;
        }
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

/// Python edges from `ruff analyze graph`: the whole tree when `file` is `None`, else that file.
fn python_edges(repo: &Repo, store: &mut Store, file: Option<&str>) -> Result<()> {
    let files: Vec<String> = file.map(|f| vec![f.to_string()]).unwrap_or_default();
    let outcome = python::graph(&repo.root, (!files.is_empty()).then_some(files.as_slice()));
    let mut ids: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = store
            .conn()
            .prepare("SELECT path, id FROM files WHERE lang = ?1")?;
        let mut rows = stmt.query([Lang::Python])?;
        while let Some(r) = rows.next()? {
            ids.insert(r.get(0)?, r.get(1)?);
        }
    }
    store.write(|tx| {
        match outcome {
            Ok(python::Outcome::Edges(edges)) => {
                let kinds = params![ImportKind::Python, ImportKind::PythonType];
                match file {
                    Some(f) => tx.execute(
                        "DELETE FROM imports WHERE kind IN (?1, ?2) AND src = (SELECT id FROM files WHERE path = ?3)",
                        params![ImportKind::Python, ImportKind::PythonType, f],
                    )?,
                    None => tx.execute("DELETE FROM imports WHERE kind IN (?1, ?2)", kinds)?,
                };
                let mut ins = tx.prepare_cached("INSERT INTO imports(src, specifier, target, kind, line, external) VALUES (?1, ?2, ?2, ?3, 0, 0)")?;
                for (src, targets) in &edges.all {
                    let Some(id) = ids.get(src) else { continue };
                    let load_time = edges.load_time.get(src);
                    for t in targets {
                        let kind = if load_time.is_some_and(|l| l.contains(t)) { ImportKind::Python } else { ImportKind::PythonType };
                        ins.execute(params![id, t, kind])?;
                    }
                }
                delete_meta(tx, "python_note")?;
            }
            Ok(python::Outcome::NotInstalled) => {
                set_meta(tx, "python_note", "Python import edges unavailable: ruff is not on PATH (install ruff to enable them)")?;
            }
            Err(e) => set_meta(tx, "python_note", &format!("Python import edges unavailable: {e:#}"))?,
        }
        Ok(())
    })
}

/// Set `files.package` to the nearest manifest of the file's ecosystem.
/// A manifest's directory and ecosystem.
#[derive(PartialEq, Eq, Hash)]
struct ManifestKey {
    dir: String,
    kind: ManifestKind,
}

/// A file whose `package` (or `generated`) column a pass may update.
struct FileRow {
    id: i64,
    path: String,
    lang: Lang,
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
        by_dir.insert(ManifestKey { dir, kind: m.kind }, m.rel.clone());
    }
    let rows = file_rows(store.conn(), only)?;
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
        let mut upd = tx.prepare_cached("UPDATE files SET package = ?2 WHERE id = ?1")?;
        for row in &rows {
            let package = nearest(&row.path, ManifestKind::for_lang(row.lang));
            if package != row.package {
                upd.execute(params![row.id, package])?;
            }
        }
        Ok(())
    })
}

/// Flag files that `.gitattributes` marks `linguist-generated` or `linguist-vendored`
/// (GitHub Linguist overrides), read through gix's attribute stack.
fn mark_generated(repo: &Repo, store: &mut Store, only: Option<&str>) -> Result<()> {
    use gix::attrs::StateRef;
    let git = repo.open_git()?;
    let index = git.index_or_empty()?;
    let mut stack = git.attributes_only(
        &index,
        gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
    )?;
    let mut outcome = stack.selected_attribute_matches(["linguist-generated", "linguist-vendored"]);
    let mut updates = Vec::new();
    for mut row in file_rows(store.conn(), only)? {
        outcome.reset();
        stack
            .at_entry(Path::new(&row.path), None)?
            .matching_attributes(&mut outcome);
        let generated = outcome.iter_selected().any(|m| match m.assignment.state {
            StateRef::Set => true,
            StateRef::Value(v) => v.as_bstr() == "true",
            StateRef::Unset | StateRef::Unspecified => false,
        });
        if generated != row.generated {
            row.generated = generated;
            updates.push(row);
        }
    }
    store.write(|tx| {
        let mut upd = tx.prepare_cached("UPDATE files SET generated = ?2 WHERE id = ?1")?;
        for row in &updates {
            upd.execute(params![row.id, row.generated])?;
        }
        Ok(())
    })
}

/// Problems codemap reports for one file: broken relative imports and boundary-rule violations.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Problem {
    Unresolved { specifier: String },
    Boundary { rule: String, target: String },
}

/// A [`Problem`] at a line of the file.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LineProblem {
    pub problem: Problem,
    pub line: u32,
}

pub fn file_problems(conn: &Connection, repo: &Repo, path: &str) -> Result<BTreeSet<LineProblem>> {
    let mut out = BTreeSet::new();
    let mut stmt = conn.prepare(
        "SELECT i.specifier, i.target, i.line, i.external, i.kind FROM imports i JOIN files f ON f.id = i.src WHERE f.path = ?1",
    )?;
    let mut rows = stmt.query([path])?;
    while let Some(r) = rows.next()? {
        let line: u32 = r.get(2)?;
        match r.get::<_, Option<String>>(1)? {
            Some(t) => {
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
            None if !r.get::<_, bool>(3)? && is_js_import(r.get(4)?) => {
                out.insert(LineProblem {
                    problem: Problem::Unresolved {
                        specifier: r.get(0)?,
                    },
                    line,
                });
            }
            None => {}
        }
    }
    Ok(out)
}

pub fn is_js_import(kind: ImportKind) -> bool {
    matches!(
        kind,
        ImportKind::Static
            | ImportKind::Type
            | ImportKind::ReExport
            | ImportKind::Dynamic
            | ImportKind::Require
    )
}

/// Re-extract one edited file (PostToolUse) and return the problems it gained.
/// Files not yet indexed go through a full `sync` so every ignore rule applies to them.
pub fn sync_file(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    abs: &Path,
) -> Result<Vec<LineProblem>> {
    let Some(rel) = repo.relative(abs) else {
        return Ok(Vec::new());
    };
    let Some(lang) = Lang::from_path(abs) else {
        return Ok(Vec::new());
    };
    let known: Option<i64> = store
        .conn()
        .query_row("SELECT id FROM files WHERE path = ?1", [&rel], |r| r.get(0))
        .optional()?;
    let before = file_problems(store.conn(), repo, &rel)?;
    // New files go through a full sync so every ignore rule applies; so do Rust files before the
    // crate roots are cached.
    let needs_walk =
        known.is_none() || (lang == Lang::Rust && store.meta("cargo_workspaces")?.is_none());
    if needs_walk {
        sync(repo, store, ex)?;
    } else {
        match std::fs::read(abs) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                store.write(|tx| Ok(tx.execute("DELETE FROM files WHERE path = ?1", [&rel])?))?;
            }
            Err(e) => return Err(e).with_context(|| format!("reading {rel}")),
            Ok(bytes) => {
                let stamp = stamp(&std::fs::metadata(abs)?)?;
                let hash = blake3::hash(&bytes).as_bytes().to_vec();
                let x = ex.extract(lang, abs, &repo.root, &bytes, &mut tags::Worker::new())?;
                store.write(|tx| write_file(tx, &rel, lang, stamp, &hash, &x))?;
                match lang {
                    Lang::Rust => link_rust(repo, store, None)?,
                    Lang::Python => python_edges(repo, store, Some(&rel))?,
                    _ => {}
                }
                mark_generated(repo, store, Some(&rel))?;
            }
        }
    }
    let after = file_problems(store.conn(), repo, &rel)?;
    let old: BTreeSet<&Problem> = before.iter().map(|p| &p.problem).collect();
    Ok(after
        .into_iter()
        .filter(|p| !old.contains(&p.problem))
        .collect())
}

/// Drop everything in the index (`codemap index --full`).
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
    use super::*;

    #[test]
    fn lines_map_offsets() {
        let src = "a\nbc\n\nd";
        let l = Lines::new(src);
        assert_eq!(
            (
                l.line_of(0),
                l.line_of(2),
                l.line_of(3),
                l.line_of(5),
                l.line_of(6)
            ),
            (1, 2, 2, 3, 4)
        );
        assert_eq!(l.text(src, 3), "bc");
        assert_eq!(l.text(src, 6), "d");
    }
}
