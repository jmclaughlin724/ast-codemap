//! Cross-file SQL resolution from `sql_items`:
//!
//! * `include_rel` (`psql` `\ir`) and `include_root` (`psql` `\i`, SQLite `.read`, MySQL `SOURCE`)
//!   resolve to work-tree files as `ImportKind::SqlInclude` (load-time, unresolved when missing);
//! * catalog object references (`Ref`) resolve to the `.sql` file defining (`Def`) that table,
//!   view, materialized view, function, procedure, type, or sequence as `ImportKind::Sql`
//!   (non-load-time, propagating blast radius and weighted PageRank).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::{
    inventory::{Import, SqlItem, SqlItemKind},
    store::ImportKind,
};

/// A stored SQL item with its source file.
pub struct Item {
    pub file_id: i64,
    pub path: String,
    pub item: SqlItem,
}

/// A resolved SQL edge.
#[derive(Debug)]
pub struct Linked {
    pub src: i64,
    pub import: Import,
}

fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

fn normalize_rel_path(base_dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = if rel.starts_with('/') {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Pick a unique target file from `candidates` (excluding `src_path`). When multiple files define
/// the same object, prefer a unique match in `src_dir`; otherwise return `None` rather than
/// fabricating an ambiguous edge.
fn pick_unique_target(candidates: &[String], src_path: &str) -> Option<String> {
    let mut distinct: Vec<&str> = candidates
        .iter()
        .map(String::as_str)
        .filter(|p| *p != src_path)
        .collect();
    distinct.sort_unstable();
    distinct.dedup();
    if distinct.len() == 1 {
        return Some(distinct[0].to_string());
    }
    if distinct.len() > 1 {
        let src_dir = parent_dir(src_path);
        let same_dir: Vec<&str> = distinct
            .iter()
            .copied()
            .filter(|p| parent_dir(p) == src_dir)
            .collect();
        if same_dir.len() == 1 {
            return Some(same_dir[0].to_string());
        }
    }
    None
}

/// Resolve `sql_items` into file-to-file `Import` edges.
pub fn link(all_files: &HashSet<String>, items: &[Item]) -> Vec<Linked> {
    let mut by_qualified: HashMap<(String, String), Vec<String>> = HashMap::new();
    let mut by_unqualified: HashMap<String, Vec<String>> = HashMap::new();
    let mut local_defs: HashSet<(i64, String, String)> = HashSet::new();

    for it in items {
        if it.item.kind != SqlItemKind::Def {
            continue;
        }
        by_qualified
            .entry((it.item.schema.clone(), it.item.name.clone()))
            .or_default()
            .push(it.path.clone());
        if it.item.schema.is_empty() || it.item.schema == "public" {
            by_unqualified
                .entry(it.item.name.clone())
                .or_default()
                .push(it.path.clone());
        }
        local_defs.insert((it.file_id, it.item.schema.clone(), it.item.name.clone()));
    }

    let mut edges: Vec<Linked> = Vec::new();
    // Aggregate catalog refs per `(src_file_id, target_path)` -> `(earliest_line, distinct_names)`.
    let mut ref_edges: BTreeMap<(i64, String), (u32, BTreeSet<String>)> = BTreeMap::new();

    for it in items {
        match it.item.kind {
            SqlItemKind::Def => {}
            SqlItemKind::IncludeRel => {
                let src_dir = parent_dir(&it.path);
                let target = normalize_rel_path(src_dir, &it.item.name)
                    .filter(|p| *p != it.path && all_files.contains(p));
                edges.push(Linked {
                    src: it.file_id,
                    import: Import {
                        specifier: it.item.name.clone(),
                        target,
                        kind: ImportKind::SqlInclude,
                        line: it.item.line,
                        external: false,
                        weight: 1,
                        symbols: String::new(),
                    },
                });
            }
            SqlItemKind::IncludeRoot => {
                let src_dir = parent_dir(&it.path);
                let target = normalize_rel_path("", &it.item.name)
                    .filter(|p| *p != it.path && all_files.contains(p))
                    .or_else(|| {
                        normalize_rel_path(src_dir, &it.item.name)
                            .filter(|p| *p != it.path && all_files.contains(p))
                    });
                edges.push(Linked {
                    src: it.file_id,
                    import: Import {
                        specifier: it.item.name.clone(),
                        target,
                        kind: ImportKind::SqlInclude,
                        line: it.item.line,
                        external: false,
                        weight: 1,
                        symbols: String::new(),
                    },
                });
            }
            SqlItemKind::Ref => {
                // Skip if the same file already defines this object.
                if local_defs.contains(&(it.file_id, it.item.schema.clone(), it.item.name.clone()))
                {
                    continue;
                }
                let target = if !it.item.schema.is_empty() {
                    by_qualified
                        .get(&(it.item.schema.clone(), it.item.name.clone()))
                        .and_then(|c| pick_unique_target(c, &it.path))
                        .or_else(|| {
                            (it.item.schema == "public")
                                .then(|| by_qualified.get(&(String::new(), it.item.name.clone())))
                                .flatten()
                                .and_then(|c| pick_unique_target(c, &it.path))
                        })
                } else {
                    by_unqualified
                        .get(&it.item.name)
                        .and_then(|c| pick_unique_target(c, &it.path))
                };
                let Some(target_path) = target else {
                    continue;
                };
                let sym_label = if it.item.schema.is_empty() {
                    it.item.name.clone()
                } else {
                    format!("{}.{}", it.item.schema, it.item.name)
                };
                let entry = ref_edges
                    .entry((it.file_id, target_path))
                    .or_insert_with(|| (it.item.line, BTreeSet::new()));
                entry.0 = entry.0.min(it.item.line);
                entry.1.insert(sym_label);
            }
        }
    }

    for ((src, target), (line, names)) in ref_edges {
        let weight = u32::try_from(names.len()).unwrap_or(u32::MAX).max(1);
        let symbols: Vec<String> = names.into_iter().collect();
        let specifier = symbols.first().cloned().unwrap_or_default();
        edges.push(Linked {
            src,
            import: Import {
                specifier,
                target: Some(target),
                kind: ImportKind::Sql,
                line,
                external: false,
                weight,
                symbols: symbols.join("\n"),
            },
        });
    }

    edges
}

#[cfg(test)]
mod tests {
    use anyhow::{Result, bail};

    use super::*;

    fn mk(id: i64, path: &str, kind: SqlItemKind, schema: &str, name: &str, line: u32) -> Item {
        Item {
            file_id: id,
            path: path.to_string(),
            item: SqlItem {
                kind,
                schema: schema.to_string(),
                name: name.to_string(),
                line,
            },
        }
    }

    #[test]
    fn resolves_catalog_refs_and_script_includes() -> Result<()> {
        let all: HashSet<String> = [
            "db/001_users.sql",
            "db/002_views.sql",
            "db/main.sql",
            "db/common.sql",
        ]
        .map(String::from)
        .into();
        let items = vec![
            mk(1, "db/001_users.sql", SqlItemKind::Def, "", "users", 1),
            mk(2, "db/002_views.sql", SqlItemKind::Ref, "", "users", 4),
            mk(2, "db/002_views.sql", SqlItemKind::Ref, "", "unknown_fn", 5),
            mk(
                3,
                "db/main.sql",
                SqlItemKind::IncludeRel,
                "",
                "./001_users.sql",
                1,
            ),
            mk(
                3,
                "db/main.sql",
                SqlItemKind::IncludeRel,
                "",
                "./missing.sql",
                2,
            ),
            mk(
                3,
                "db/main.sql",
                SqlItemKind::IncludeRoot,
                "",
                "db/common.sql",
                3,
            ),
        ];
        let edges = link(&all, &items);
        let Some(ref_e) = edges
            .iter()
            .find(|e| e.src == 2 && e.import.kind == ImportKind::Sql)
        else {
            bail!("missing Sql edge");
        };
        if ref_e.import.target.as_deref() != Some("db/001_users.sql")
            || ref_e.import.symbols != "users"
        {
            bail!("unexpected sql ref edge: {ref_e:?}");
        }
        if edges.iter().any(|e| e.import.specifier == "unknown_fn") {
            bail!("unknown SQL catalog/builtin refs must not become unresolved imports");
        }
        if !edges.iter().any(|e| {
            e.src == 3
                && e.import.kind == ImportKind::SqlInclude
                && e.import.target.as_deref() == Some("db/001_users.sql")
        }) {
            bail!("missing resolved IncludeRel edge");
        }
        if !edges.iter().any(|e| {
            e.src == 3
                && e.import.kind == ImportKind::SqlInclude
                && e.import.specifier == "./missing.sql"
                && e.import.target.is_none()
        }) {
            bail!("missing unresolved IncludeRel edge");
        }
        if !edges.iter().any(|e| {
            e.src == 3
                && e.import.kind == ImportKind::SqlInclude
                && e.import.target.as_deref() == Some("db/common.sql")
        }) {
            bail!("missing resolved IncludeRoot edge");
        }
        Ok(())
    }
}
