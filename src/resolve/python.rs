//! Native Python import resolution over indexed files and Tree-sitter `python_items`.
//!
//! Resolves relative imports (`.`, `..`) and absolute intra-repo module/package imports across
//! work-tree root and `src/` layouts (supporting `__init__.py`, `.pyi` stubs, and PEP 420
//! namespace packages), preserves exact 1-based line numbers, classifies `if TYPE_CHECKING:`
//! edges as `ImportKind::PythonType`, records external packages, and flags broken relative
//! imports as unresolved.

use std::collections::{BTreeSet, HashSet};

use crate::{
    inventory::{Import, PythonItem},
    store::ImportKind,
};

/// A stored [`PythonItem`] with its source file.
pub struct Item {
    pub file_id: i64,
    pub path: String,
    pub item: PythonItem,
}

/// A resolved Python import edge.
#[derive(Debug)]
pub struct Linked {
    pub src: i64,
    pub import: Import,
}

/// Search roots (`""`, `"src"`, `<manifest_dir>`, `<manifest_dir>/src`) for absolute imports.
pub fn search_roots(files: &HashSet<String>, manifests: &[&str]) -> Vec<String> {
    let mut roots = BTreeSet::new();
    roots.insert(String::new());
    if files.iter().any(|f| f.starts_with("src/")) {
        roots.insert("src".to_string());
    }
    for m in manifests {
        let dir = m.rsplit_once('/').map_or("", |(d, _)| d);
        roots.insert(dir.to_string());
        let src_dir = if dir.is_empty() {
            "src".to_string()
        } else {
            format!("{dir}/src")
        };
        let prefix = format!("{src_dir}/");
        if files.iter().any(|f| f.starts_with(&prefix)) {
            roots.insert(src_dir);
        }
    }
    // Prefer more specific roots before `""`, deterministic order.
    let mut list: Vec<String> = roots.into_iter().collect();
    list.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    list
}

fn join_rel(base: &str, parts: &[&str]) -> String {
    let mut segs = Vec::new();
    if !base.is_empty() {
        segs.push(base);
    }
    segs.extend(parts.iter().copied().filter(|s| !s.is_empty()));
    segs.join("/")
}

fn resolve_in_base(files: &HashSet<String>, base: &str, parts: &[&str]) -> Option<String> {
    if parts.is_empty() {
        let init_py = join_rel(base, &["__init__.py"]);
        if files.contains(&init_py) {
            return Some(init_py);
        }
        let init_pyi = join_rel(base, &["__init__.pyi"]);
        if files.contains(&init_pyi) {
            return Some(init_pyi);
        }
        return None;
    }
    let stem = join_rel(base, parts);
    [
        format!("{stem}.py"),
        format!("{stem}.pyi"),
        format!("{stem}/__init__.py"),
        format!("{stem}/__init__.pyi"),
    ]
    .into_iter()
    .find(|candidate| files.contains(candidate))
}

fn is_namespace_dir(files: &HashSet<String>, base: &str, parts: &[&str]) -> bool {
    let dir = join_rel(base, parts);
    if dir.is_empty() {
        return false;
    }
    let prefix = format!("{dir}/");
    files.iter().any(|f| f.starts_with(&prefix))
}

fn ascend_dir(file_path: &str, level: u32) -> Option<String> {
    let dir = file_path.rsplit_once('/').map_or("", |(d, _)| d);
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    let up = usize::try_from(level.saturating_sub(1)).unwrap_or(usize::MAX);
    if up > parts.len() {
        return None;
    }
    parts.truncate(parts.len() - up);
    Some(parts.join("/"))
}

pub fn link(files: &HashSet<String>, items: &[Item], manifests: &[&str]) -> Vec<Linked> {
    let roots = search_roots(files, manifests);
    let mut edges = Vec::new();

    for entry in items {
        let it = &entry.item;
        let kind = if it.type_only {
            ImportKind::PythonType
        } else {
            ImportKind::Python
        };
        let mod_parts: Vec<&str> = it.module.split('.').filter(|s| !s.is_empty()).collect();

        if it.level > 0 {
            let dots = ".".repeat(usize::try_from(it.level).unwrap_or(1));
            let base_spec = if it.module.is_empty() {
                dots.clone()
            } else {
                format!("{dots}{}", it.module)
            };
            let Some(anchor) = ascend_dir(&entry.path, it.level) else {
                edges.push(Linked {
                    src: entry.file_id,
                    import: Import {
                        specifier: base_spec,
                        target: None,
                        kind,
                        line: it.line,
                        external: false,
                        weight: 1,
                        symbols: String::new(),
                    },
                });
                continue;
            };
            let mut resolved_any = false;
            if !it.names.is_empty() && !it.names.iter().any(|n| n == "*") {
                // `from . import b, c` or `from .pkg import submod, func`
                let mut per_target: Vec<(String, String, String)> = Vec::new();
                let mut unmatched_names: Vec<String> = Vec::new();
                for name in &it.names {
                    let mut sub_parts = mod_parts.clone();
                    sub_parts.push(name.as_str());
                    if let Some(target) = resolve_in_base(files, &anchor, &sub_parts) {
                        if target != entry.path {
                            let spec = if it.module.is_empty() {
                                format!("{dots}{name}")
                            } else {
                                format!("{base_spec}.{name}")
                            };
                            per_target.push((spec, target, "*".to_string()));
                        }
                        resolved_any = true;
                    } else {
                        unmatched_names.push(name.clone());
                    }
                }
                for (spec, target, sym) in per_target {
                    edges.push(Linked {
                        src: entry.file_id,
                        import: Import {
                            specifier: spec,
                            target: Some(target),
                            kind,
                            line: it.line,
                            external: false,
                            weight: 1,
                            symbols: sym,
                        },
                    });
                }
                if !unmatched_names.is_empty() {
                    if let Some(target) = resolve_in_base(files, &anchor, &mod_parts) {
                        if target != entry.path {
                            edges.push(Linked {
                                src: entry.file_id,
                                import: Import {
                                    specifier: base_spec.clone(),
                                    target: Some(target),
                                    kind,
                                    line: it.line,
                                    external: false,
                                    weight: u32::try_from(unmatched_names.len()).unwrap_or(1),
                                    symbols: unmatched_names.join("\n"),
                                },
                            });
                        }
                        resolved_any = true;
                    } else if it.module.is_empty() {
                        // `from . import missing` — each missing name is unresolved.
                        for name in unmatched_names {
                            edges.push(Linked {
                                src: entry.file_id,
                                import: Import {
                                    specifier: format!("{dots}{name}"),
                                    target: None,
                                    kind,
                                    line: it.line,
                                    external: false,
                                    weight: 1,
                                    symbols: String::new(),
                                },
                            });
                        }
                        resolved_any = true;
                    }
                }
            } else if let Some(target) = resolve_in_base(files, &anchor, &mod_parts) {
                if target != entry.path {
                    edges.push(Linked {
                        src: entry.file_id,
                        import: Import {
                            specifier: base_spec.clone(),
                            target: Some(target),
                            kind,
                            line: it.line,
                            external: false,
                            weight: u32::try_from(it.names.len().max(1)).unwrap_or(1),
                            symbols: it.names.join("\n"),
                        },
                    });
                }
                resolved_any = true;
            }
            if !resolved_any && !is_namespace_dir(files, &anchor, &mod_parts) {
                edges.push(Linked {
                    src: entry.file_id,
                    import: Import {
                        specifier: base_spec,
                        target: None,
                        kind,
                        line: it.line,
                        external: false,
                        weight: 1,
                        symbols: String::new(),
                    },
                });
            }
            continue;
        }

        // Absolute import (`level == 0`).
        let mut matched_in_tree = false;
        for root in &roots {
            if !it.names.is_empty() && !it.names.iter().any(|n| n == "*") {
                let mut sub_hits = Vec::new();
                let mut remaining = Vec::new();
                for name in &it.names {
                    let mut sub_parts = mod_parts.clone();
                    sub_parts.push(name.as_str());
                    if let Some(target) = resolve_in_base(files, root, &sub_parts) {
                        sub_hits.push((format!("{}.{name}", it.module), target));
                    } else {
                        remaining.push(name.clone());
                    }
                }
                if !sub_hits.is_empty() {
                    matched_in_tree = true;
                    for (spec, target) in sub_hits {
                        if target != entry.path {
                            edges.push(Linked {
                                src: entry.file_id,
                                import: Import {
                                    specifier: spec,
                                    target: Some(target),
                                    kind,
                                    line: it.line,
                                    external: false,
                                    weight: 1,
                                    symbols: "*".to_string(),
                                },
                            });
                        }
                    }
                }
                if !remaining.is_empty()
                    && let Some(target) = resolve_in_base(files, root, &mod_parts)
                {
                    matched_in_tree = true;
                    if target != entry.path {
                        edges.push(Linked {
                            src: entry.file_id,
                            import: Import {
                                specifier: it.module.clone(),
                                target: Some(target),
                                kind,
                                line: it.line,
                                external: false,
                                weight: u32::try_from(remaining.len()).unwrap_or(1),
                                symbols: remaining.join("\n"),
                            },
                        });
                    }
                }
                if matched_in_tree {
                    break;
                }
            } else if let Some(target) = resolve_in_base(files, root, &mod_parts) {
                matched_in_tree = true;
                if target != entry.path {
                    edges.push(Linked {
                        src: entry.file_id,
                        import: Import {
                            specifier: it.module.clone(),
                            target: Some(target),
                            kind,
                            line: it.line,
                            external: false,
                            weight: u32::try_from(it.names.len().max(1)).unwrap_or(1),
                            symbols: it.names.join("\n"),
                        },
                    });
                }
                break;
            }
        }
        if !matched_in_tree && !it.module.is_empty() {
            let pkg = it.module.split('.').next().unwrap_or(&it.module);
            edges.push(Linked {
                src: entry.file_id,
                import: Import {
                    specifier: pkg.to_string(),
                    target: None,
                    kind,
                    line: it.line,
                    external: true,
                    weight: 1,
                    symbols: String::new(),
                },
            });
        }
    }

    edges
}

#[cfg(test)]
mod tests {
    use anyhow::{Result, bail};

    use super::*;

    #[test]
    fn resolves_absolute_relative_src_layout_type_checking_and_unresolved() -> Result<()> {
        let files: HashSet<String> = [
            "src/pkg/__init__.py",
            "src/pkg/a.py",
            "src/pkg/b.py",
            "src/pkg/types.py",
        ]
        .map(String::from)
        .into();
        let items = vec![
            Item {
                file_id: 1,
                path: "src/pkg/a.py".into(),
                item: PythonItem {
                    module: "pkg".into(),
                    names: vec!["b".into()],
                    level: 0,
                    type_only: false,
                    line: 1,
                },
            },
            Item {
                file_id: 1,
                path: "src/pkg/a.py".into(),
                item: PythonItem {
                    module: "pkg.types".into(),
                    names: vec!["User".into()],
                    level: 0,
                    type_only: true,
                    line: 4,
                },
            },
            Item {
                file_id: 1,
                path: "src/pkg/a.py".into(),
                item: PythonItem {
                    module: "missing".into(),
                    names: vec!["x".into()],
                    level: 1,
                    type_only: false,
                    line: 6,
                },
            },
            Item {
                file_id: 1,
                path: "src/pkg/a.py".into(),
                item: PythonItem {
                    module: "fastapi".into(),
                    names: vec!["FastAPI".into()],
                    level: 0,
                    type_only: false,
                    line: 2,
                },
            },
        ];
        let edges = link(&files, &items, &["pyproject.toml"]);
        if !edges.iter().any(|e| {
            e.import.target.as_deref() == Some("src/pkg/b.py")
                && e.import.kind == ImportKind::Python
                && e.import.line == 1
        }) {
            bail!("missing resolved src/pkg/b.py edge");
        }
        if !edges.iter().any(|e| {
            e.import.target.as_deref() == Some("src/pkg/types.py")
                && e.import.kind == ImportKind::PythonType
                && e.import.line == 4
        }) {
            bail!("missing resolved src/pkg/types.py edge");
        }
        if !edges.iter().any(|e| {
            e.import.target.is_none()
                && !e.import.external
                && e.import.specifier == ".missing"
                && e.import.line == 6
        }) {
            bail!("missing unresolved .missing edge");
        }
        if !edges.iter().any(|e| {
            e.import.target.is_none() && e.import.external && e.import.specifier == "fastapi"
        }) {
            bail!("missing external fastapi edge");
        }
        Ok(())
    }
}
