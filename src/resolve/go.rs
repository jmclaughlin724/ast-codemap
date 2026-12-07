//! Native Go import resolution from `go.mod` / `go.work` and Tree-sitter `import_spec` items.
//!
//! Resolves intra-module and workspace package imports to the non-test `.go` files in the target
//! package directory, links `*_test.go` files to non-test `.go` files in the same package
//! directory, marks stdlib and external modules as `external = true`, and flags missing
//! intra-module package paths as unresolved imports.

use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};

use globset::GlobBuilder;

use crate::{
    inventory::Import,
    repo::{is_test_path, rel_string},
    store::ImportKind,
};

/// Parsed metadata from a `go.mod` file.
#[derive(Debug, Default, Clone)]
pub struct GoMod {
    pub module: Option<String>,
    /// Local path replacements (`old_module -> work-tree relative dir`).
    pub replaces: Vec<(String, String)>,
}

/// Parsed metadata from a `go.work` file.
#[derive(Debug, Default, Clone)]
pub struct GoWork {
    /// Work-tree relative module directories listed in `use (...)`.
    pub uses: Vec<String>,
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

fn strip_go_comment(line: &str) -> &str {
    line.split_once("//").map_or(line, |(l, _)| l).trim()
}

fn unquote_go_token(tok: &str) -> &str {
    let t = tok.trim();
    t.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| t.strip_prefix('`').and_then(|s| s.strip_suffix('`')))
        .unwrap_or(t)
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

pub fn parse_go_mod(mod_dir: &str, text: &str) -> GoMod {
    let mut out = GoMod::default();
    let mut in_replace = false;
    for raw in text.lines() {
        let line = strip_go_comment(raw);
        if line.is_empty() {
            continue;
        }
        if in_replace {
            if line == ")" {
                in_replace = false;
                continue;
            }
            if let Some(pair) = parse_replace_body(mod_dir, line) {
                out.replaces.push(pair);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("module")
            && rest.starts_with(char::is_whitespace)
        {
            if let Some(tok) = rest.split_whitespace().next() {
                out.module = Some(unquote_go_token(tok).to_string());
            }
        } else if let Some(rest) = line.strip_prefix("replace")
            && rest.starts_with(char::is_whitespace)
        {
            let rest = rest.trim();
            if rest == "(" {
                in_replace = true;
            } else if let Some(pair) = parse_replace_body(mod_dir, rest) {
                out.replaces.push(pair);
            }
        }
    }
    out
}

fn parse_replace_body(mod_dir: &str, body: &str) -> Option<(String, String)> {
    let (lhs, rhs) = body.split_once("=>")?;
    let old = unquote_go_token(lhs.split_whitespace().next()?);
    let new_tok = unquote_go_token(rhs.split_whitespace().next()?);
    if new_tok.starts_with('.') {
        let dir = normalize_rel_dir(mod_dir, new_tok)?;
        Some((old.to_string(), dir))
    } else {
        None
    }
}

pub fn parse_go_work(work_dir: &str, text: &str) -> GoWork {
    let mut out = GoWork::default();
    let mut in_use = false;
    for raw in text.lines() {
        let line = strip_go_comment(raw);
        if line.is_empty() {
            continue;
        }
        if in_use {
            if line == ")" {
                in_use = false;
                continue;
            }
            let tok = unquote_go_token(line);
            if let Some(dir) = normalize_rel_dir(work_dir, tok) {
                out.uses.push(dir);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("use")
            && rest.starts_with(char::is_whitespace)
        {
            let rest = rest.trim();
            if rest == "(" {
                in_use = true;
            } else {
                let tok = unquote_go_token(rest);
                if let Some(dir) = normalize_rel_dir(work_dir, tok) {
                    out.uses.push(dir);
                }
            }
        }
    }
    out
}

/// Discover Go modules (`module_path -> work-tree relative dir`) from all `go.mod` files.
pub fn discover_modules(root: &Path, go_mods: &[&str]) -> Vec<(String, String)> {
    let mut mods = Vec::new();
    for rel in go_mods {
        let Ok(text) = std::fs::read_to_string(root.join(rel)) else {
            continue;
        };
        let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let parsed = parse_go_mod(dir, &text);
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

/// Find work-tree relative directories under `mod_dir` containing a non-test `package main` file.
pub fn main_packages(root: &Path, go_files: &[String], mod_dir: &str) -> Vec<String> {
    let mut dirs = BTreeSet::new();
    for rel in go_files {
        if is_test_path(rel) {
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
        let is_main = text
            .lines()
            .map(strip_go_comment)
            .find(|l| !l.is_empty() && !l.starts_with("/*"))
            .is_some_and(|l| l == "package main" || l.starts_with("package main "));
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

/// Resolve Go `import` specs, `//go:embed` directives, and same-package `*_test.go` relationships
/// into file edges.
pub fn link(
    files: &[(i64, String)],
    all_files: &BTreeSet<String>,
    items: &[Item],
    modules: &[(String, String)],
) -> Vec<Linked> {
    let mut pkg_non_test: HashMap<String, Vec<String>> = HashMap::new();
    for (_, path) in files {
        if !is_test_path(path) {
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

    // Link every `*_test.go` to the non-test `.go` files in its own package directory.
    for (id, path) in files {
        if !is_test_path(path) {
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
    use super::*;

    #[test]
    fn parses_go_mod_and_go_work() {
        let m = parse_go_mod(
            "svc",
            "// comment\nmodule example.com/org/svc\n\ngo 1.23\n\nreplace (\n  example.com/org/lib => ../lib\n)\n",
        );
        assert_eq!(m.module.as_deref(), Some("example.com/org/svc"));
        assert_eq!(
            m.replaces,
            vec![("example.com/org/lib".to_string(), "lib".to_string())]
        );
        let w = parse_go_work("", "go 1.23\n\nuse (\n  ./svc\n  ./lib\n)\n");
        assert_eq!(w.uses, vec!["svc".to_string(), "lib".to_string()]);
    }

    #[test]
    fn links_internal_external_unresolved_and_package_tests() {
        let files = vec![
            (1, "cmd/app/main.go".to_string()),
            (2, "internal/auth/token.go".to_string()),
            (3, "internal/auth/token_test.go".to_string()),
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
        assert!(edges.iter().any(|e| {
            e.src == 1
                && e.import.target.as_deref() == Some("internal/auth/token.go")
                && e.import.line == 4
        }));
        assert!(edges.iter().any(|e| {
            e.src == 1
                && e.import.target.is_none()
                && !e.import.external
                && e.import.specifier == "example.com/app/internal/missing"
        }));
        assert!(edges.iter().any(|e| {
            e.src == 1
                && e.import.target.is_none()
                && e.import.external
                && e.import.specifier == "fmt"
        }));
        assert!(edges.iter().any(|e| {
            e.src == 3 && e.import.target.as_deref() == Some("internal/auth/token.go")
        }));
        assert!(edges.iter().any(|e| {
            e.src == 1
                && e.import.kind == ImportKind::Include
                && e.import.target.as_deref() == Some("cmd/app/migrations/001_init.sql")
        }));
        assert!(
            !edges
                .iter()
                .any(|e| { e.import.target.as_deref() == Some("cmd/app/migrations/_hidden.sql") }),
            "without `all:`, `_`-prefixed files are excluded per pkg.go.dev/embed"
        );
    }
}
