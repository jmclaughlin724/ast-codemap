use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ops::Bound,
    path::Path,
    process::Command,
    str::FromStr,
};

use anyhow::{Result, anyhow, bail};
use globset::GlobBuilder;
use gomod_parser::{GoMod, Replacement};
use serde::Deserialize;

use crate::{
    inventory::Import,
    repo::{join_rel, rel_string},
    store::ImportKind,
};

#[derive(Debug, Default, Clone)]
pub struct ParsedGoMod {
    pub module: Option<String>,
    pub replaces: Vec<(String, String)>,
}

pub struct Item {
    pub file_id: i64,
    pub path: String,
    pub import_path: String,
    pub embed: bool,
    pub line: u32,
}

#[derive(Debug)]
pub struct Linked {
    pub src: i64,
    pub import: Import,
}

pub fn parse_go_mod(mod_dir: &str, text: &str) -> Result<ParsedGoMod> {
    let parsed = GoMod::from_str(text).map_err(|e| anyhow!("parsing go.mod: {e}"))?;
    let module = (!parsed.module.is_empty()).then_some(parsed.module);
    let replaces = parsed
        .replace
        .into_iter()
        .filter_map(|rep| match rep.replacement {
            Replacement::FilePath(path) => {
                let dir = join_rel(mod_dir, &path)?;
                Some((rep.module_path, dir))
            }
            Replacement::Module(_) => None,
        })
        .collect();
    Ok(ParsedGoMod { module, replaces })
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ParsedGoWork {
    pub uses: Vec<String>,
    pub local_replaces: Vec<(String, String)>,
    pub module_replaces: Vec<(String, String)>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GoWorkJson {
    #[serde(default)]
    r#use: Option<Vec<GoWorkUseJson>>,
    #[serde(default)]
    replace: Option<Vec<GoWorkReplaceJson>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GoWorkUseJson {
    disk_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GoWorkReplaceJson {
    old: GoWorkModuleJson,
    new: GoWorkModuleJson,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GoWorkModuleJson {
    path: String,
    #[serde(default)]
    version: String,
}

pub fn parse_go_work(root: &Path, rel: &str) -> Result<ParsedGoWork> {
    let abs = root.join(rel);
    let output = Command::new("go")
        .args(["work", "edit", "-json"])
        .arg(&abs)
        .output()
        .map_err(|e| anyhow!("running `go work edit -json`: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "parsing go.work via `go work edit -json`: {}",
            stderr.trim()
        );
    }
    let work_dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
    parse_go_work_json(work_dir, &String::from_utf8(output.stdout)?)
}

fn parse_go_work_json(work_dir: &str, json: &str) -> Result<ParsedGoWork> {
    let parsed: GoWorkJson =
        serde_json::from_str(json).map_err(|e| anyhow!("decoding `go work edit -json`: {e}"))?;
    let uses = parsed
        .r#use
        .unwrap_or_default()
        .into_iter()
        .filter_map(|u| join_rel(work_dir, &u.disk_path.replace('\\', "/")))
        .collect();
    let mut local_replaces = Vec::new();
    let mut module_replaces = Vec::new();
    for rep in parsed.replace.unwrap_or_default() {
        if rep.new.version.is_empty() {
            if let Some(dir) = join_rel(work_dir, &rep.new.path.replace('\\', "/")) {
                local_replaces.push((rep.old.path, dir));
            }
        } else {
            module_replaces.push((rep.old.path, rep.new.path));
        }
    }
    Ok(ParsedGoWork {
        uses,
        local_replaces,
        module_replaces,
    })
}

fn dir_under(dir: &str, prefix: &str) -> bool {
    prefix.is_empty()
        || dir == prefix
        || dir
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[derive(Debug, Default)]
pub struct Modules {
    pub modules: Vec<(String, String)>,
    pub errors: Vec<String>,
    pub work_errors: Vec<String>,
}

pub fn discover_modules(root: &Path, go_mods: &[&str], go_works: &[&str]) -> Modules {
    let mut out = Modules::default();
    let mut mods_by_dir: Vec<(String, ParsedGoMod)> = Vec::new();
    for rel in go_mods {
        let text = match std::fs::read_to_string(root.join(rel)) {
            Ok(text) => text,
            Err(e) => {
                out.errors.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let parsed = match parse_go_mod(dir, &text) {
            Ok(parsed) => parsed,
            Err(e) => {
                out.errors.push(format!("{rel}: {e:#}"));
                continue;
            }
        };
        mods_by_dir.push((dir.to_string(), parsed));
    }

    let mut works: Vec<(String, ParsedGoWork)> = Vec::new();
    for rel in go_works {
        let work_dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        match parse_go_work(root, rel) {
            Ok(parsed) => works.push((work_dir.to_string(), parsed)),
            Err(e) => out.work_errors.push(format!("{rel}: {e:#}")),
        }
    }

    let mut resolved: HashMap<String, String> = HashMap::new();
    let mut mod_replaces: Vec<(String, String)> = Vec::new();

    for (dir, parsed) in &mods_by_dir {
        let covering_work = works
            .iter()
            .filter(|(wdir, _)| dir_under(dir, wdir))
            .max_by_key(|(wdir, _)| wdir.len());
        let active = match covering_work {
            Some((_, work)) if !work.uses.is_empty() => {
                work.uses.iter().any(|u| u.as_str() == dir.as_str())
            }
            _ => true,
        };
        if !active {
            continue;
        }
        if let Some(m) = &parsed.module {
            resolved.entry(m.clone()).or_insert_with(|| dir.clone());
        }
        mod_replaces.extend(parsed.replaces.iter().cloned());
    }

    for (module_path, dir) in mod_replaces {
        resolved.insert(module_path, dir);
    }

    let mut seen_work_dirs: HashSet<&str> = HashSet::new();
    works.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(&b.0)));
    for (wdir, work) in &works {
        if !seen_work_dirs.insert(wdir.as_str()) {
            continue;
        }
        for (old_mod, new_dir) in &work.local_replaces {
            resolved.insert(old_mod.clone(), new_dir.clone());
        }
        for (old_mod, new_mod) in &work.module_replaces {
            if let Some(target_dir) = resolved.get(new_mod).cloned() {
                resolved.insert(old_mod.clone(), target_dir);
            } else {
                resolved.remove(old_mod);
            }
        }
    }

    out.modules = resolved.into_iter().collect();
    out.modules
        .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    out
}

pub fn main_packages(main_go_files: &[String], mod_dir: &str) -> Vec<String> {
    let mut dirs = BTreeSet::new();
    for rel in main_go_files {
        let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let under_mod = mod_dir.is_empty()
            || dir == mod_dir
            || dir
                .strip_prefix(mod_dir)
                .is_some_and(|r| r.starts_with('/'));
        if under_mod {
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
    let (all, pat) = raw
        .strip_prefix("all:")
        .map_or((false, raw), |rest| (true, rest));
    if pat.is_empty()
        || pat.starts_with('/')
        || pat.ends_with('/')
        || pat.split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return Vec::new();
    }
    let full = if src_dir.is_empty() {
        pat.to_string()
    } else {
        format!("{src_dir}/{pat}")
    };
    let Ok(glob) = GlobBuilder::new(&full).literal_separator(true).build() else {
        return Vec::new();
    };
    let matcher = glob.compile_matcher();
    let literal_prefix = full
        .find(['*', '?', '['])
        .map_or(full.as_str(), |idx| &full[..idx]);
    all_files
        .range::<str, _>((Bound::Included(literal_prefix), Bound::Unbounded))
        .take_while(|file| file.starts_with(literal_prefix))
        .filter(|file| {
            let ends = file
                .match_indices('/')
                .map(|(i, _)| i)
                .chain(std::iter::once(file.len()));
            for end in ends {
                if !matcher.is_match(&file[..end]) {
                    continue;
                }
                let below = file.get(end + 1..).unwrap_or_default();
                return all
                    || !below
                        .split('/')
                        .any(|name| name.starts_with('.') || name.starts_with('_'));
            }
            false
        })
        .cloned()
        .collect()
}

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
            join_rel(src_dir, spec)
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
    use std::collections::BTreeSet;

    use anyhow::Result;

    use super::{Item, link, parse_go_mod, resolve_go_embed};
    use crate::store::ImportKind;
    use anyhow::bail;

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
        if !edges
            .iter()
            .any(|e| e.import.target.as_deref() == Some("cmd/app/migrations/_hidden.sql"))
        {
            bail!("`migrations/*.sql` names cmd/app/migrations/_hidden.sql, so it is embedded");
        }
        Ok(())
    }

    #[test]
    fn go_embed_walks_directories_as_the_embed_package_documents() -> Result<()> {
        let files: BTreeSet<String> = [
            "server/image/logo.png",
            "server/image/.tempfile",
            "server/image/dir/photo.png",
            "server/image/dir/.tempfile",
            "server/image/_draft/a.png",
            "server/html/index.html",
        ]
        .map(String::from)
        .into();
        let embed = |pattern: &str| resolve_go_embed("server", pattern, &files);
        let want =
            |paths: &[&str]| -> Vec<String> { paths.iter().map(|p| p.to_string()).collect() };
        let star = embed("image/*");
        if star
            != want(&[
                "server/image/.tempfile",
                "server/image/_draft/a.png",
                "server/image/dir/photo.png",
                "server/image/logo.png",
            ])
        {
            bail!("image/*: {star:?}");
        }
        let dir = embed("image");
        if dir != want(&["server/image/dir/photo.png", "server/image/logo.png"]) {
            bail!("image: {dir:?}");
        }
        let all = embed("all:image");
        if all.len() != 5 || !all.contains(&"server/image/dir/.tempfile".to_string()) {
            bail!("all:image: {all:?}");
        }
        if embed("html/index.html") != want(&["server/html/index.html"]) || !embed(".").is_empty() {
            bail!("a file path names one file, and `.` is not a pattern");
        }
        Ok(())
    }

    #[test]
    fn go_relative_import_escaping_repo_root_is_unresolved() -> Result<()> {
        let files = vec![
            (1, "root.go".to_string(), false),
            (2, "pkg/a.go".to_string(), false),
        ];
        let items = vec![Item {
            file_id: 2,
            path: "pkg/a.go".to_string(),
            import_path: "../../../outside".to_string(),
            embed: false,
            line: 3,
        }];
        let edges = link(&files, &BTreeSet::new(), &items, &[]);
        if edges.iter().any(|e| e.import.target.is_some()) {
            bail!("escaping relative Go import resolved to root package: {edges:?}");
        }
        if !edges
            .iter()
            .any(|e| e.import.specifier == "../../../outside" && e.import.target.is_none())
        {
            bail!("escaping relative Go import missing unresolved edge: {edges:?}");
        }
        Ok(())
    }
}
