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

/// `u32` offsets from parsers to `usize` indexes. Lossless on every 32- and 64-bit target.
pub fn to_usize(v: u32) -> usize {
    usize::try_from(v).unwrap_or(usize::MAX)
}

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

pub struct Import {
    pub specifier: String,
    pub target: Option<String>,
    pub kind: ImportKind,
    pub line: u32,
    pub external: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RustItemKind {
    Mod,
    Use,
}

impl RustItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RustItemKind::Mod => "mod",
            RustItemKind::Use => "use",
        }
    }
}

pub struct RustItem {
    pub kind: RustItemKind,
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
            Lang::TypeScript | Lang::JavaScript => Ok(js::extract(abs, root, src, &self.resolver)),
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

struct Candidate {
    rel: String,
    abs: PathBuf,
    lang: Lang,
    mtime_ns: i64,
    size: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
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

fn stamp(meta: &std::fs::Metadata) -> Result<(i64, i64)> {
    let mtime = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Ok((i64::try_from(mtime)?, i64::try_from(meta.len())?))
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
        let (mtime_ns, size) = stamp(&meta)?;
        if let Some(kind) = ManifestKind::from_name(name) {
            manifests.push(Manifest {
                rel: rel.clone(),
                kind,
                stamp: format!("{rel}:{mtime_ns}:{size}"),
            });
        }
        if let Some(lang) = Lang::from_path(&abs) {
            candidates.push(Candidate {
                rel,
                abs,
                lang,
                mtime_ns,
                size,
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
        mtime_ns: i64,
        size: i64,
    },
    Extract {
        rel: String,
        lang: Lang,
        mtime_ns: i64,
        size: i64,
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
            && let Ok((t, n)) = stamp(&m)
        {
            s.push_str(&format!("{}:{t}:{n};", p.display()));
        }
    }
    s
}

/// Bring the index up to date with the work tree. Unchanged files cost one `stat`.
pub fn sync(repo: &Repo, store: &mut Store, ex: &Extractors) -> Result<SyncReport> {
    let scan = scan(repo)?;
    let mut existing: HashMap<String, (i64, i64, Vec<u8>)> = HashMap::new();
    {
        let mut stmt = store
            .conn()
            .prepare("SELECT path, mtime_ns, size, hash FROM files")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
        })?;
        for row in rows {
            let (path, v) = row?;
            existing.insert(path, v);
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
                .is_none_or(|(m, s, _)| *m != c.mtime_ns || *s != c.size)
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
            if existing.get(&c.rel).is_some_and(|(_, _, h)| *h == hash) {
                return Ok(Work::Touch {
                    rel: c.rel.clone(),
                    mtime_ns: c.mtime_ns,
                    size: c.size,
                });
            }
            let x = ex
                .extract(c.lang, &c.abs, root, &bytes, worker)
                .with_context(|| format!("extracting {}", c.rel))?;
            Ok(Work::Extract {
                rel: c.rel.clone(),
                lang: c.lang,
                mtime_ns: c.mtime_ns,
                size: c.size,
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
                Work::Touch {
                    rel,
                    mtime_ns,
                    size,
                } => {
                    tx.execute(
                        "UPDATE files SET mtime_ns = ?2, size = ?3 WHERE path = ?1",
                        params![rel, mtime_ns, size],
                    )?;
                }
                Work::Vanished(rel) => {
                    tx.execute("DELETE FROM files WHERE path = ?1", [rel])?;
                    report.removed += 1;
                }
                Work::Extract {
                    rel,
                    lang,
                    mtime_ns,
                    size,
                    hash,
                    x,
                } => {
                    write_file(tx, rel, *lang, *mtime_ns, *size, hash, x)?;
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
                cargo_changed.then_some((scan.manifests.as_slice(), cargo_fp.as_str())),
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
    mtime_ns: i64,
    size: i64,
    hash: &[u8],
    x: &Extracted,
) -> Result<i64> {
    let id: i64 = tx.query_row(
        "INSERT INTO files(path, lang, mtime_ns, size, hash, parsed) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(path) DO UPDATE SET lang = excluded.lang, mtime_ns = excluded.mtime_ns, size = excluded.size,
             hash = excluded.hash, parsed = excluded.parsed
         RETURNING id",
        params![rel, lang, mtime_ns, size, hash, x.parsed],
        |r| r.get(0),
    )?;
    tx.execute("DELETE FROM symbols WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM skeletons WHERE file_id = ?1", [id])?;
    tx.execute("DELETE FROM rust_items WHERE file_id = ?1", [id])?;
    // Python and Rust edges come from the cross-file passes, which rewrite them.
    tx.execute(
        "DELETE FROM imports WHERE src = ?1 AND kind NOT IN ('python', 'mod', 'use')",
        [id],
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
        "INSERT INTO rust_items(file_id, kind, text, line) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for i in &x.rust_items {
        item.execute(params![id, i.kind.as_str(), i.text, i.line])?;
    }
    Ok(id)
}

/// Rebuild Rust `mod`/`use` edges from the module tree. With `refresh`, crate roots are read
/// again from `cargo metadata` and cached under that Cargo.toml fingerprint; otherwise the cached
/// roots are used.
fn link_rust(repo: &Repo, store: &mut Store, refresh: Option<(&[Manifest], &str)>) -> Result<()> {
    let (crates, note) = match refresh {
        Some((manifests, _)) => {
            let cargo: Vec<&str> = manifests
                .iter()
                .filter(|m| m.kind == ManifestKind::Cargo)
                .map(|m| m.rel.as_str())
                .collect();
            match rust::crate_roots(&repo.root, &cargo) {
                Ok(c) => (c, None),
                Err(e) => (
                    Vec::new(),
                    Some(format!("Rust module edges unavailable: {e:#}")),
                ),
            }
        }
        None => match store.meta("rust_crates")? {
            Some(json) => (
                serde_json::from_str::<Vec<rust::CrateRoot>>(&json)?,
                store.meta("rust_note")?,
            ),
            None => (Vec::new(), store.meta("rust_note")?),
        },
    };
    let conn = store.conn();
    let files: HashSet<String> = conn
        .prepare("SELECT path FROM files WHERE lang = 'rust'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut items = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT f.id, f.path, r.kind, r.text, r.line FROM rust_items r JOIN files f ON f.id = r.file_id")?;
        let rows = stmt.query_map([], |r| {
            let kind: String = r.get(2)?;
            Ok(rust::Item {
                file_id: r.get(0)?,
                path: r.get(1)?,
                kind: if kind == "mod" {
                    RustItemKind::Mod
                } else {
                    RustItemKind::Use
                },
                text: r.get(3)?,
                line: r.get(4)?,
            })
        })?;
        for row in rows {
            items.push(row?);
        }
    }
    let edges = rust::link(&files, &items, &crates);
    store.write(|tx| {
        tx.execute("DELETE FROM imports WHERE kind IN ('mod', 'use')", [])?;
        let mut ins = tx.prepare_cached("INSERT INTO imports(src, specifier, target, kind, line, external) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
        for (src, i) in &edges {
            ins.execute(params![src, i.specifier, i.target, i.kind, i.line, i.external])?;
        }
        if let Some((_, fp)) = refresh {
            set_meta(tx, "cargo_fingerprint", fp)?;
            set_meta(tx, "rust_crates", &serde_json::to_string(&crates)?)?;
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
    let ids: HashMap<String, i64> = store
        .conn()
        .prepare("SELECT path, id FROM files WHERE lang = 'python'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    store.write(|tx| {
        match outcome {
            Ok(python::Outcome::Edges(map)) => {
                match file {
                    Some(f) => {
                        tx.execute("DELETE FROM imports WHERE kind = 'python' AND src = (SELECT id FROM files WHERE path = ?1)", [f])?;
                    }
                    None => {
                        tx.execute("DELETE FROM imports WHERE kind = 'python'", [])?;
                    }
                }
                let mut ins = tx.prepare_cached("INSERT INTO imports(src, specifier, target, kind, line, external) VALUES (?1, ?2, ?2, 'python', 0, 0)")?;
                for (src, targets) in &map {
                    let Some(id) = ids.get(src) else { continue };
                    for t in targets {
                        ins.execute(params![id, t])?;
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
fn assign_packages(store: &mut Store, manifests: &[Manifest], only: Option<&str>) -> Result<()> {
    let mut by_dir: HashMap<(String, ManifestKind), String> = HashMap::new();
    for m in manifests {
        let dir = m
            .rel
            .rsplit_once('/')
            .map_or(String::new(), |(d, _)| d.to_string());
        by_dir.insert((dir, m.kind), m.rel.clone());
    }
    let rows: Vec<(i64, String, Lang, Option<String>)> = {
        let mut stmt = store
            .conn()
            .prepare("SELECT id, path, lang, package FROM files WHERE ?1 IS NULL OR path = ?1")?;
        stmt.query_map([only], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    let nearest = |path: &str, kind: ManifestKind| -> Option<String> {
        let mut dir: &str = path.rsplit_once('/').map_or("", |(d, _)| d);
        loop {
            if let Some(m) = by_dir.get(&(dir.to_string(), kind)) {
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
        for (id, path, lang, current) in &rows {
            let package = nearest(path, ManifestKind::for_lang(*lang));
            if package != *current {
                upd.execute(params![id, package])?;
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
    let rows: Vec<(i64, String, bool)> = {
        let mut stmt = store
            .conn()
            .prepare("SELECT id, path, generated FROM files WHERE ?1 IS NULL OR path = ?1")?;
        stmt.query_map([only], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    let mut updates = Vec::new();
    for (id, path, current) in rows {
        outcome.reset();
        stack
            .at_entry(Path::new(&path), None)?
            .matching_attributes(&mut outcome);
        let generated = outcome.iter_selected().any(|m| match m.assignment.state {
            StateRef::Set => true,
            StateRef::Value(v) => v.as_bstr() == "true",
            StateRef::Unset | StateRef::Unspecified => false,
        });
        if generated != current {
            updates.push((id, generated));
        }
    }
    store.write(|tx| {
        let mut upd = tx.prepare_cached("UPDATE files SET generated = ?2 WHERE id = ?1")?;
        for (id, g) in &updates {
            upd.execute(params![id, g])?;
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

pub fn file_problems(
    conn: &Connection,
    repo: &Repo,
    path: &str,
) -> Result<BTreeSet<(Problem, u32)>> {
    let mut out = BTreeSet::new();
    let mut stmt = conn.prepare(
        "SELECT i.specifier, i.target, i.line, i.external, i.kind FROM imports i JOIN files f ON f.id = i.src WHERE f.path = ?1",
    )?;
    let rows = stmt.query_map([path], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, u32>(2)?,
            r.get::<_, bool>(3)?,
            r.get::<_, ImportKind>(4)?,
        ))
    })?;
    for row in rows {
        let (specifier, target, line, external, kind) = row?;
        match target {
            Some(t) => {
                for rule in repo.config.violated_rules(path, &t) {
                    out.insert((
                        Problem::Boundary {
                            rule: rule.to_string(),
                            target: t.clone(),
                        },
                        line,
                    ));
                }
            }
            None if !external && is_js_import(kind) => {
                out.insert((Problem::Unresolved { specifier }, line));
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
) -> Result<Vec<(Problem, u32)>> {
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
        known.is_none() || (lang == Lang::Rust && store.meta("rust_crates")?.is_none());
    if needs_walk {
        sync(repo, store, ex)?;
    } else {
        match std::fs::read(abs) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                store.write(|tx| Ok(tx.execute("DELETE FROM files WHERE path = ?1", [&rel])?))?;
            }
            Err(e) => return Err(e).with_context(|| format!("reading {rel}")),
            Ok(bytes) => {
                let (mtime_ns, size) = stamp(&std::fs::metadata(abs)?)?;
                let hash = blake3::hash(&bytes).as_bytes().to_vec();
                let x = ex.extract(lang, abs, &repo.root, &bytes, &mut tags::Worker::new())?;
                store.write(|tx| write_file(tx, &rel, lang, mtime_ns, size, &hash, &x))?;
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
    let old: BTreeSet<&Problem> = before.iter().map(|(p, _)| p).collect();
    Ok(after
        .into_iter()
        .filter(|(p, _)| !old.contains(p))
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
