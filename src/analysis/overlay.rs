use crate::{
    facts::{Extracted, GoItem, Import, PythonItem, RustItem},
    inventory::{
        discovery::ManifestKind,
        linking::rust_items,
        workspace::{cargo_manifest_dirs, cargo_metadata, go_modules, manifests_from_db},
    },
    repo::{Lang, Repo},
    resolve::{go, python, rust},
    store::get_meta,
};
use anyhow::Result;
use rusqlite::Connection;
use std::collections::{BTreeSet, HashMap, HashSet};

fn proposed_rust_imports_batch(
    repo: &Repo,
    conn: &Connection,
    overlay_rels: &HashSet<String>,
    removed_rels: &HashSet<String>,
    rust_overlay: Vec<(String, Vec<RustItem>)>,
) -> Result<HashMap<String, Vec<Import>>> {
    let manifests = manifests_from_db(conn)?;
    let cargo_manifest_dirs = cargo_manifest_dirs(&manifests);
    let workspaces = match get_meta(conn, "cargo_workspaces")? {
        Some(json) => serde_json::from_str(&json)?,
        None => cargo_metadata(repo, &manifests).workspaces,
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
    let mut items = rust_items(conn, |path| {
        !overlay_rels.contains(path) && !removed_rels.contains(path)
    })?;
    for (idx, (rel, proposed_items)) in rust_overlay.into_iter().enumerate() {
        files.insert(rel.clone());
        let neg_id = -i64::try_from(idx + 1)?;
        id_to_rel.insert(neg_id, rel.clone());
        for item in proposed_items {
            items.push(rust::Item {
                file_id: neg_id,
                path: rel.clone(),
                item,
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
    py_overlay: Vec<(String, Vec<PythonItem>)>,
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
    for (idx, (rel, proposed_items)) in py_overlay.into_iter().enumerate() {
        files.insert(rel.clone());
        let neg_id = -i64::try_from(idx + 1)?;
        id_to_rel.insert(neg_id, rel.clone());
        for item in proposed_items {
            items.push(python::Item {
                file_id: neg_id,
                path: rel.clone(),
                item,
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
    go_overlay: Vec<(String, bool, Vec<GoItem>)>,
) -> Result<HashMap<String, Vec<Import>>> {
    let manifests = manifests_from_db(conn)?;
    let modules = go_modules(repo, &manifests);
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
    for (idx, (rel, has_tests, proposed_items)) in go_overlay.into_iter().enumerate() {
        let neg_id = -i64::try_from(idx + 1)?;
        id_to_rel.insert(neg_id, rel.clone());
        files.push((neg_id, rel.clone(), has_tests));
        for g in proposed_items {
            items.push(go::Item {
                file_id: neg_id,
                path: rel.clone(),
                import_path: g.path,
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

pub(super) fn resolve_imports(
    repo: &Repo,
    conn: &Connection,
    proposed: &[(std::path::PathBuf, Vec<u8>)],
    removed_rels: &HashSet<String>,
    extracted: &mut [(String, Lang, Extracted)],
) -> Result<()> {
    let mut selection = crate::inventory::selection::Selection::new(repo)?;
    let mut changed_rules = false;
    for path in removed_rels {
        changed_rules |= selection.overlay_rule(path, None)?;
    }
    let mut writes = HashSet::new();
    for (abs, bytes) in proposed {
        if let Some(rel) = repo.relative_or_uncreated(abs)? {
            changed_rules |= selection.overlay_rule(&rel, Some(bytes))?;
            writes.insert(rel);
        }
    }
    let mut visible = HashSet::new();
    for rel in &writes {
        if selection.includes(rel)? {
            visible.insert(rel.clone());
        }
    }
    let overlay_rels = &visible;
    let mut rust_overlay = Vec::new();
    let mut py_overlay = Vec::new();
    let mut go_overlay = Vec::new();
    for (rel, lang, x) in extracted.iter_mut() {
        match lang {
            Lang::Rust => rust_overlay.push((rel.clone(), std::mem::take(&mut x.rust_items))),
            Lang::Python => py_overlay.push((rel.clone(), std::mem::take(&mut x.python_items))),
            Lang::Go => {
                go_overlay.push((rel.clone(), x.has_tests, std::mem::take(&mut x.go_items)))
            }
            Lang::JavaScript | Lang::TypeScript => {}
        }
    }
    let mut rust_imports = if rust_overlay.is_empty() {
        HashMap::new()
    } else {
        proposed_rust_imports_batch(repo, conn, overlay_rels, removed_rels, rust_overlay)?
    };
    let mut py_imports = if py_overlay.is_empty() {
        HashMap::new()
    } else {
        proposed_python_imports_batch(conn, removed_rels, py_overlay)?
    };
    let mut go_imports = if go_overlay.is_empty() {
        HashMap::new()
    } else {
        proposed_go_imports_batch(repo, conn, overlay_rels, removed_rels, go_overlay)?
    };
    let mut targets = HashMap::new();
    let mut indexed = conn.prepare_cached("SELECT EXISTS(SELECT 1 FROM files WHERE path = ?1)")?;
    for (rel, lang, x) in extracted {
        match lang {
            Lang::Rust => x.imports = rust_imports.remove(rel).unwrap_or_default(),
            Lang::Python => x.imports = py_imports.remove(rel).unwrap_or_default(),
            Lang::Go => x.imports = go_imports.remove(rel).unwrap_or_default(),
            Lang::TypeScript | Lang::JavaScript => {}
        }
        for import in &mut x.imports {
            let Some(target) = import.target.as_deref() else {
                continue;
            };
            let eligible = if let Some(known) = targets.get(target) {
                *known
            } else {
                let present = if removed_rels.contains(target) {
                    false
                } else if writes.contains(target) {
                    visible.contains(target)
                } else if changed_rules {
                    selection.includes(target)?
                        && std::fs::symlink_metadata(repo.root.join(target))?.is_file()
                } else {
                    indexed.query_row([target], |row| row.get::<_, bool>(0))?
                };
                targets.insert(target.to_owned(), present);
                present
            };
            if !eligible {
                import.target = None;
                import.external = false;
            }
        }
    }
    Ok(())
}
