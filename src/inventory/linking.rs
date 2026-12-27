use super::{
    discovery::{Manifest, ManifestKind},
    workspace::{cached_workspaces, cargo_manifest_dirs},
};
use crate::{
    facts::{Import, ImportKind, PythonItem, RustItem},
    lang::js,
    repo::{Lang, Repo},
    resolve::{go, python, rust},
    store::{delete_meta, get_meta, set_meta},
};
use anyhow::{Result, bail};
use rayon::iter::{IntoParallelRefIterator, ParallelIterator};
use rusqlite::{Connection, Transaction, params};
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(PartialEq, Eq, Hash)]
pub(super) struct LinkedImport {
    pub(super) caller: String,
    specifier: String,
    kind: ImportKind,
    target: Option<String>,
    external: bool,
}

impl LinkedImport {
    pub(super) fn load(conn: &Connection) -> Result<HashSet<Self>> {
        let mut stmt = conn.prepare(
            "SELECT f.path, i.specifier, i.kind, t.path, i.target IS NULL AND i.external
             FROM imports i JOIN files f ON f.id = i.src LEFT JOIN files t ON t.path = i.target",
        )?;
        Ok(stmt
            .query_map([], |row| {
                Ok(Self {
                    caller: row.get(0)?,
                    specifier: row.get(1)?,
                    kind: row.get(2)?,
                    target: row.get(3)?,
                    external: row.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

pub(crate) struct JsRelink {
    pending: Vec<PendingImport>,
    resolutions: Vec<(Option<String>, bool)>,
    replaced: HashSet<String>,
    pub(super) reextract: HashSet<String>,
}

impl JsRelink {
    pub(crate) fn prepare<Fs: oxc_resolver::FileSystem + 'static>(
        repo: &Repo,
        conn: &Connection,
        resolvers: &js::Resolvers<Fs>,
        js_workspaces: &HashMap<String, js::WorkspacePkg>,
        replaced: HashSet<String>,
    ) -> Result<Self> {
        let resolve = |p: &PendingImport| {
            js::resolve_specifier(
                &p.specifier,
                &repo.root.join(&p.src_path),
                &repo.root,
                resolvers.of(p.kind),
                js_workspaces,
            )
        };
        let pending = pending_js_imports(conn, &replaced)?;
        let resolutions = pending
            .par_iter()
            .map(resolve)
            .collect::<Result<Vec<_>>>()?;
        let reextract = pending
            .iter()
            .zip(&resolutions)
            .filter(|(item, (_, external))| item.external != *external)
            .map(|(item, _)| item.src_path.clone())
            .collect();
        Ok(Self {
            pending,
            resolutions,
            replaced,
            reextract,
        })
    }

    pub(crate) fn changed_callers(&self) -> BTreeSet<&str> {
        self.pending
            .iter()
            .zip(&self.resolutions)
            .filter(|(item, (target, external))| {
                item.target != *target || item.external != *external
            })
            .map(|(item, _)| item.src_path.as_str())
            .collect()
    }

    pub(super) fn apply(self, tx: &Transaction<'_>) -> Result<()> {
        let current = pending_js_imports(tx, &self.replaced)?;
        if current != self.pending {
            bail!("JavaScript imports changed during preparation; retry sync");
        }
        let mut upd = tx.prepare_cached("UPDATE imports SET target = ?2 WHERE rowid = ?1")?;
        for (item, (target, _)) in current.into_iter().zip(self.resolutions) {
            if item.target != target && !self.reextract.contains(&item.src_path) {
                upd.execute(params![item.rowid, target])?;
            }
        }
        Ok(())
    }
}

#[derive(PartialEq)]
struct PendingImport {
    rowid: i64,
    src_path: String,
    specifier: String,
    kind: ImportKind,
    target: Option<String>,
    external: bool,
}

fn pending_js_imports(conn: &Connection, replaced: &HashSet<String>) -> Result<Vec<PendingImport>> {
    let mut stmt = conn.prepare(
        "SELECT i.rowid, f.path, i.specifier, i.target, i.external, i.kind
         FROM imports i JOIN files f ON f.id = i.src
         WHERE i.kind IN ('static', 'type', 're_export', 'dynamic', 'require') ORDER BY i.rowid",
    )?;
    let mut rows = stmt.query([])?;
    let mut pending = Vec::new();
    while let Some(r) = rows.next()? {
        let src_path: String = r.get(1)?;
        if !replaced.contains(&src_path) {
            pending.push(PendingImport {
                rowid: r.get(0)?,
                src_path,
                specifier: r.get(2)?,
                kind: r.get(5)?,
                target: r.get(3)?,
                external: r.get(4)?,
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

pub(super) fn link_rust(
    repo: &Repo,
    tx: &Transaction<'_>,
    manifests: &[Manifest],
    refresh: Option<rust::WorkspacesResult>,
    fingerprint: &str,
) -> Result<()> {
    let fresh_metadata = refresh.is_some();
    let fresh = refresh.map(|res| {
        let note = (!res.notes.is_empty()).then(|| res.notes.join("; "));
        (res.workspaces, note)
    });
    let cargo_manifest_dirs = cargo_manifest_dirs(manifests);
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
    let items = rust_items(tx, |_| true)?;
    let edges = rust::link(&files, &all_files, &items, &crates, &cargo_manifest_dirs);
    if let Some(edge) = edges.iter().find(|edge| edge.is_recursive_module()) {
        let source: String =
            tx.query_row("SELECT path FROM files WHERE id = ?1", [edge.src], |r| {
                r.get(0)
            })?;
        set_meta(
            tx,
            "rust_recursion_note",
            &format!(
                "Rust module traversal incomplete: recursive module {} at {source}:{}",
                edge.import.specifier, edge.import.line
            ),
        )?;
    } else {
        delete_meta(tx, "rust_recursion_note")?;
    }
    replace_edges(
        tx,
        Lang::Rust,
        edges
            .iter()
            .filter(|e| !e.is_recursive_module())
            .map(|e| (e.src, &e.import)),
    )?;
    if fresh_metadata {
        if note.is_some() {
            delete_meta(tx, "cargo_fingerprint")?;
        } else {
            set_meta(tx, "cargo_fingerprint", fingerprint)?;
        }
        set_meta(tx, "cargo_workspaces", &serde_json::to_string(&workspaces)?)?;
    }
    match &note {
        Some(n) => set_meta(tx, "rust_note", n)?,
        None => delete_meta(tx, "rust_note")?,
    }
    Ok(())
}

pub(super) fn link_python(tx: &Transaction<'_>, manifests: &[Manifest], py_fp: &str) -> Result<()> {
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

pub(super) fn link_go(tx: &Transaction<'_>, modules: go::Modules, go_fp: &str) -> Result<()> {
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

pub(crate) fn rust_items(
    conn: &Connection,
    include: impl Fn(&str) -> bool,
) -> Result<Vec<rust::Item>> {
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
            if !include(&path) {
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
    Ok(items)
}
