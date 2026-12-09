//! Native Go import resolution from `go.mod` (`gomod-parser`) and Tree-sitter `import_spec` items.
//!
//! Resolves intra-module package imports to the non-test `.go` files in the target package
//! directory, links test `.go` files (AST `has_tests = true`) to non-test `.go` files in the
//! same package directory, marks stdlib and external modules as `external = true`, and flags
//! missing intra-module package paths as unresolved imports.

use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    str::FromStr,
};

use anyhow::{Result, anyhow};
use globset::GlobBuilder;
use gomod_parser::{GoMod, Replacement};
use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

use crate::{inventory::Import, repo::rel_string, store::ImportKind};

/// Parsed metadata from a `go.mod` file via `gomod_parser::GoMod`.
#[derive(Debug, Default, Clone)]
pub struct ParsedGoMod {
    pub module: Option<String>,
    /// Local path replacements (`old_module -> work-tree relative dir`).
    pub replaces: Vec<(String, String)>,
}

/// A stored Go import or `//go:embed` item with its source file.
pub struct Item {
    pub file_id: i64,
    pub path: String,
    pub import_path: String,
    pub embed: bool,
    pub line: u32,
}

/// A resolved Go import edge.
#[derive(Debug)]
pub struct Linked {
    pub src: i64,
    pub import: Import,
}

fn normalize_rel_dir(base_dir: &str, rel: &str) -> Option<String> {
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

pub fn parse_go_mod(mod_dir: &str, text: &str) -> Result<ParsedGoMod> {
    let parsed = GoMod::from_str(text).map_err(|e| anyhow!("parsing go.mod: {e}"))?;
    let module = (!parsed.module.is_empty()).then_some(parsed.module);
    let replaces = parsed
        .replace
        .into_iter()
        .filter_map(|rep| match rep.replacement {
            Replacement::FilePath(path) => {
                let dir = normalize_rel_dir(mod_dir, &path)?;
                Some((rep.module_path, dir))
            }
            Replacement::Module(_) => None,
        })
        .collect();
    Ok(ParsedGoMod { module, replaces })
}

/// Discover Go modules (`module_path -> work-tree relative dir`) from all `go.mod` files.
pub fn discover_modules(root: &Path, go_mods: &[&str]) -> Vec<(String, String)> {
    let mut mods = Vec::new();
    for rel in go_mods {
        let Ok(text) = std::fs::read_to_string(root.join(rel)) else {
            continue;
        };
        let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let Ok(parsed) = parse_go_mod(dir, &text) else {
            continue;
        };
        if let Some(m) = parsed.module {
            mods.push((m, dir.to_string()));
        }
        mods.extend(parsed.replaces);
    }
    // Longest module prefix first so nested modules win.
    mods.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    mods.dedup_by(|a, b| a.0 == b.0);
    mods
}

/// Find work-tree relative directories under `mod_dir` containing a non-test `package main` file,
/// inspected via the upstream `tree-sitter-go` `package_clause` AST node.
pub fn main_packages(root: &Path, go_files: &[(String, bool)], mod_dir: &str) -> Vec<String> {
    let language: tree_sitter::Language = tree_sitter_go::LANGUAGE.into();
    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return Vec::new();
    }
    let Ok(query) = Query::new(&language, "(package_clause (package_identifier) @pkg)") else {
        return Vec::new();
    };
    let mut cursor = QueryCursor::new();
    let mut dirs = BTreeSet::new();
    for (rel, has_tests) in go_files {
        if *has_tests {
            continue;
        }
        let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let under_mod = mod_dir.is_empty()
            || dir == mod_dir
            || dir
                .strip_prefix(mod_dir)
                .is_some_and(|r| r.starts_with('/'));
        if !under_mod {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(root.join(rel)) else {
            continue;
        };
        let Some(tree) = parser.parse(&text, None) else {
            continue;
        };
        let mut matches = cursor.matches(&query, tree.root_node(), text.as_bytes());
        let mut is_main = false;
        while let Some(m) = matches.next() {
            if m.captures()
                .iter()
                .any(|c| c.node.utf8_text(text.as_bytes()).ok() == Some("main"))
            {
                is_main = true;
                break;
            }
        }
        if is_main {
            let label = if dir.is_empty() {
                ".".to_string()
            } else {
                dir.to_string()
            };
            dirs.insert(label);
        }
    }
    dirs.into_iter().collect()
}

fn resolve_go_embed(src_dir: &str, raw: &str, all_files: &BTreeSet<String>) -> Vec<String> {
    let (include_hidden, pat) = raw
        .strip_prefix("all:")
        .map_or((false, raw), |rest| (true, rest));
    if pat.is_empty()
        || pat.starts_with('/')
        || pat.split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return Vec::new();
    }
    let full = if src_dir.is_empty() {
        pat.to_string()
    } else {
        format!("{src_dir}/{pat}")
    };
    if all_files.contains(&full) {
        return vec![full];
    }
    let dir_prefix = format!("{full}/");
    let has_dir_children = all_files.iter().any(|p| p.starts_with(&dir_prefix));
    if has_dir_children {
        return all_files
            .iter()
            .filter(|p| {
                let Some(rel) = p.strip_prefix(&dir_prefix) else {
                    return false;
                };
                include_hidden
                    || !rel
                        .split('/')
                        .any(|seg| seg.starts_with('.') || seg.starts_with('_'))
            })
            .cloned()
            .collect();
    }
    if pat.contains(['*', '?', '['])
        && let Ok(glob) = GlobBuilder::new(&full).literal_separator(true).build()
    {
        let matcher = glob.compile_matcher();
        return all_files
            .iter()
            .filter(|p| {
                if !matcher.is_match(p.as_str()) {
                    return false;
                }
                if include_hidden {
                    return true;
                }
                let rel = if src_dir.is_empty() {
                    p.as_str()
                } else {
                    p.strip_prefix(&format!("{src_dir}/")).unwrap_or(p.as_str())
                };
                !rel.split('/').zip(pat.split('/')).any(|(seg, pseg)| {
                    (seg.starts_with('.') || seg.starts_with('_'))
                        && !(pseg.starts_with('.') || pseg.starts_with('_'))
                })
            })
            .cloned()
            .collect();
    }
    Vec::new()
}

/// Resolve Go `import` specs, `//go:embed` directives, and same-package test relationships
/// (files with AST `has_tests = true`) into file edges.
pub fn link(
    files: &[(i64, String, bool)],
    all_files: &BTreeSet<String>,
    items: &[Item],
    modules: &[(String, String)],
) -> Vec<Linked> {
    let mut pkg_non_test: HashMap<String, Vec<String>> = HashMap::new();
    for (_, path, has_tests) in files {
        if !*has_tests {
            let dir = path
                .rsplit_once('/')
                .map_or(String::new(), |(d, _)| d.to_string());
            pkg_non_test.entry(dir).or_default().push(path.clone());
        }
    }
    for list in pkg_non_test.values_mut() {
        list.sort();
    }

    let mut edges = Vec::new();

    // Link every Go test file (AST `has_tests = true`) to the non-test `.go` files in its package.
    for (id, path, has_tests) in files {
        if !*has_tests {
            continue;
        }
        let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
        if let Some(targets) = pkg_non_test.get(dir) {
            for target in targets {
                if target != path {
                    edges.push(Linked {
                        src: *id,
                        import: Import {
                            specifier: format!("package:{dir}"),
                            target: Some(target.clone()),
                            kind: ImportKind::Go,
                            line: 1,
                            external: false,
                            weight: 1,
                            symbols: "*".to_string(),
                        },
                    });
                }
            }
        }
    }

    for item in items {
        if item.embed {
            let src_dir = item.path.rsplit_once('/').map_or("", |(d, _)| d);
            let matched = resolve_go_embed(src_dir, &item.import_path, all_files);
            if matched.is_empty() {
                edges.push(Linked {
                    src: item.file_id,
                    import: Import {
                        specifier: item.import_path.clone(),
                        target: None,
                        kind: ImportKind::Include,
                        line: item.line,
                        external: false,
                        weight: 1,
                        symbols: String::new(),
                    },
                });
            } else {
                for target in matched {
                    if target != item.path {
                        edges.push(Linked {
                            src: item.file_id,
                            import: Import {
                                specifier: item.import_path.clone(),
                                target: Some(target),
                                kind: ImportKind::Include,
                                line: item.line,
                                external: false,
                                weight: 1,
                                symbols: String::new(),
                            },
                        });
                    }
                }
            }
            continue;
        }
        let spec = item.import_path.as_str();
        let internal_dir = if spec.starts_with("./") || spec.starts_with("../") {
            let src_dir = item.path.rsplit_once('/').map_or("", |(d, _)| d);
            Some(normalize_rel_dir(src_dir, spec).unwrap_or_default())
        } else {
            modules.iter().find_map(|(prefix, mod_dir)| {
                if spec == prefix {
                    Some(mod_dir.clone())
                } else if let Some(rest) = spec
                    .strip_prefix(prefix.as_str())
                    .and_then(|r| r.strip_prefix('/'))
                {
                    let combined = if mod_dir.is_empty() {
                        rest.to_string()
                    } else {
                        format!("{mod_dir}/{rest}")
                    };
                    Some(rel_string(Path::new(&combined)).unwrap_or(combined))
                } else {
                    None
                }
            })
        };

        match internal_dir {
            Some(dir) => {
                if let Some(targets) = pkg_non_test.get(&dir) {
                    for target in targets {
                        if *target != item.path {
                            edges.push(Linked {
                                src: item.file_id,
                                import: Import {
                                    specifier: item.import_path.clone(),
                                    target: Some(target.clone()),
                                    kind: ImportKind::Go,
                                    line: item.line,
                                    external: false,
                                    weight: 1,
                                    symbols: "*".to_string(),
                                },
                            });
                        }
                    }
                } else {
                    edges.push(Linked {
                        src: item.file_id,
                        import: Import {
                            specifier: item.import_path.clone(),
                            target: None,
                            kind: ImportKind::Go,
                            line: item.line,
                            external: false,
                            weight: 1,
                            symbols: String::new(),
                        },
                    });
                }
            }
            None => {
                edges.push(Linked {
                    src: item.file_id,
                    import: Import {
                        specifier: item.import_path.clone(),
                        target: None,
                        kind: ImportKind::Go,
                        line: item.line,
                        external: true,
                        weight: 1,
                        symbols: String::new(),
                    },
                });
            }
        }
    }

    edges
}

#[cfg(test)]
mod tests {
    use anyhow::bail;

    use super::*;

    #[test]
    fn parses_go_mod_via_gomod_parser() -> Result<()> {
        let m = parse_go_mod(
            "svc",
            "// comment\nmodule example.com/org/svc\n\ngo 1.23\n\nreplace (\n  example.com/org/lib => ../lib\n)\n",
        )?;
        if m.module.as_deref() != Some("example.com/org/svc") {
            bail!("unexpected module: {:?}", m.module);
        }
        if m.replaces != vec![("example.com/org/lib".to_string(), "lib".to_string())] {
            bail!("unexpected replaces: {:?}", m.replaces);
        }
        Ok(())
    }

    #[test]
    fn links_internal_external_unresolved_and_package_tests() -> Result<()> {
        let files = vec![
            (1, "cmd/app/main.go".to_string(), false),
            (2, "internal/auth/token.go".to_string(), false),
            (3, "internal/auth/token_test.go".to_string(), true),
        ];
        let items = vec![
            Item {
                file_id: 1,
                path: "cmd/app/main.go".into(),
                import_path: "example.com/app/internal/auth".into(),
                embed: false,
                line: 4,
            },
            Item {
                file_id: 1,
                path: "cmd/app/main.go".into(),
                import_path: "example.com/app/internal/missing".into(),
                embed: false,
                line: 5,
            },
            Item {
                file_id: 1,
                path: "cmd/app/main.go".into(),
                import_path: "fmt".into(),
                embed: false,
                line: 3,
            },
            Item {
                file_id: 1,
                path: "cmd/app/main.go".into(),
                import_path: "migrations/*.sql".into(),
                embed: true,
                line: 8,
            },
        ];
        let all_files: BTreeSet<String> = [
            "cmd/app/main.go",
            "cmd/app/migrations/001_init.sql",
            "cmd/app/migrations/_hidden.sql",
            "internal/auth/token.go",
            "internal/auth/token_test.go",
        ]
        .map(String::from)
        .into();
        let modules = vec![("example.com/app".to_string(), String::new())];
        let edges = link(&files, &all_files, &items, &modules);
        if !edges.iter().any(|e| {
            e.src == 1
                && e.import.target.as_deref() == Some("internal/auth/token.go")
                && e.import.line == 4
        }) {
            bail!("missing resolved edge to internal/auth/token.go");
        }
        if !edges.iter().any(|e| {
            e.src == 1
                && e.import.target.is_none()
                && !e.import.external
                && e.import.specifier == "example.com/app/internal/missing"
        }) {
            bail!("missing unresolved internal import edge");
        }
        if !edges.iter().any(|e| {
            e.src == 1
                && e.import.target.is_none()
                && e.import.external
                && e.import.specifier == "fmt"
        }) {
            bail!("missing external stdlib edge");
        }
        if !edges
            .iter()
            .any(|e| e.src == 3 && e.import.target.as_deref() == Some("internal/auth/token.go"))
        {
            bail!("missing package test edge");
        }
        if !edges.iter().any(|e| {
            e.src == 1
                && e.import.kind == ImportKind::Include
                && e.import.target.as_deref() == Some("cmd/app/migrations/001_init.sql")
        }) {
            bail!("missing go:embed edge");
        }
        if edges
            .iter()
            .any(|e| e.import.target.as_deref() == Some("cmd/app/migrations/_hidden.sql"))
        {
            bail!("without `all:`, `_`-prefixed files must be excluded per pkg.go.dev/embed");
        }
        Ok(())
    }
}
