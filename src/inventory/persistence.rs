use super::discovery::{Manifest, ManifestKind, Stamp};
use crate::{facts::Extracted, repo::Lang};
use anyhow::Result;
use rusqlite::{Connection, Transaction, params};
use std::collections::{HashMap, HashSet};

pub(super) fn write_non_code_file(tx: &Transaction<'_>, rel: &str, stamp: Stamp) -> Result<i64> {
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

pub(super) fn write_file(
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

fn file_rows(conn: &Connection) -> Result<Vec<FileRow>> {
    let mut stmt = conn.prepare("SELECT id, path, lang, package, generated FROM files")?;
    let mut rows = stmt.query([])?;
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

pub(super) fn update_file_metadata(
    tx: &Transaction<'_>,
    manifests: &[Manifest],
    generated_paths: &HashSet<String>,
) -> Result<()> {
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
    let rows = file_rows(tx)?;
    let mut upd = tx.prepare_cached("UPDATE files SET package=?2, generated=?3 WHERE id=?1")?;
    for row in &rows {
        let package = row
            .lang
            .and_then(ManifestKind::for_lang)
            .and_then(|kind| nearest(&row.path, kind));
        let generated = generated_paths.contains(&row.path);
        if package != row.package || generated != row.generated {
            upd.execute(params![row.id, package, generated])?;
        }
    }
    Ok(())
}

pub(crate) fn compute_files_revision(conn: &Connection) -> Result<String> {
    let mut digest = blake3::Hasher::new();
    let mut stmt =
        conn.prepare("SELECT path, hash, mtime_ns, size, extractor FROM files ORDER BY path")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        digest.update(row.get_ref(0)?.as_str()?.as_bytes());
        digest.update(&[0]);
        digest.update(row.get_ref(1)?.as_blob()?);
        digest.update(&row.get::<_, i64>(2)?.to_le_bytes());
        digest.update(&row.get::<_, i64>(3)?.to_le_bytes());
        if let Some(extractor) = row.get_ref(4)?.as_str_or_null()? {
            digest.update(extractor.as_bytes());
        }
    }
    Ok(digest.finalize().to_hex().to_string())
}

pub(super) fn refresh_files_revision(tx: &Transaction<'_>) -> Result<()> {
    let revision = compute_files_revision(tx)?;
    crate::store::set_meta(tx, "files_revision", &revision)
}
