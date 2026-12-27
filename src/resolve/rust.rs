use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};

use cargo_metadata::Metadata;

use crate::{
    facts::ImportKind,
    facts::{Import, RustInlineMod, RustItem, RustItemKind},
    repo::{join_rel, rel_string},
};

pub struct WorkspacesResult {
    pub workspaces: Vec<Metadata>,
    pub notes: Vec<String>,
}

pub fn workspaces(root: &Path, manifests: &[&str]) -> WorkspacesResult {
    let mut sorted: Vec<&str> = manifests.to_vec();
    sorted.sort_by_key(|m| (m.matches('/').count(), *m));
    let mut covered: HashSet<PathBuf> = HashSet::new();
    let mut out = Vec::new();
    let mut notes = Vec::new();
    for manifest in sorted {
        let abs = root.join(manifest);
        if covered.contains(&abs) {
            continue;
        }
        match cargo_metadata::MetadataCommand::new()
            .manifest_path(&abs)
            .no_deps()
            .exec()
        {
            Ok(meta) => {
                covered.extend(
                    meta.packages
                        .iter()
                        .map(|p| p.manifest_path.clone().into_std_path_buf()),
                );
                covered.insert(meta.workspace_root.join("Cargo.toml").into_std_path_buf());
                out.push(meta);
            }
            Err(e) => {
                notes.push(format!(
                    "Rust module edges unavailable for {manifest}: {e:#}"
                ));
            }
        }
    }
    WorkspacesResult {
        workspaces: out,
        notes,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crate {
    pub name: String,
    pub root: String,
    pub manifest_dir: String,
    pub lib: bool,
    pub bin_name: Option<String>,
    pub deps: Vec<(String, String)>,
}

pub fn crates(root: &Path, workspaces: &[Metadata]) -> Vec<Crate> {
    let mut out: Vec<Crate> = workspaces
        .iter()
        .flat_map(|w| &w.packages)
        .flat_map(|p| {
            let mut deps: Vec<(String, String)> = p
                .dependencies
                .iter()
                .map(|d| {
                    let alias = d
                        .rename
                        .as_deref()
                        .unwrap_or(d.name.as_str())
                        .replace('-', "_");
                    let actual = d.name.replace('-', "_");
                    (alias, actual)
                })
                .collect();
            for t in &p.targets {
                if t.is_lib() || t.is_proc_macro() {
                    let lib_name = t.name.replace('-', "_");
                    deps.push((lib_name.clone(), lib_name));
                }
            }
            let manifest_dir = p
                .manifest_path
                .parent()
                .and_then(|d| d.as_std_path().strip_prefix(root).ok())
                .and_then(rel_string)
                .unwrap_or_default();
            p.targets.iter().filter_map(move |t| {
                Some(Crate {
                    name: t.name.replace('-', "_"),
                    root: t
                        .src_path
                        .as_std_path()
                        .strip_prefix(root)
                        .ok()
                        .and_then(rel_string)?,
                    manifest_dir: manifest_dir.clone(),
                    lib: t.is_lib() || t.is_proc_macro(),
                    bin_name: t.is_bin().then(|| t.name.clone()),
                    deps: deps.clone(),
                })
            })
        })
        .collect();
    out.sort_by(|a, b| a.root.cmp(&b.root));
    out.dedup_by(|a, b| a.root == b.root && a.name == b.name);
    out
}

pub struct Item {
    pub file_id: i64,
    pub path: String,
    pub item: RustItem,
}

#[derive(Debug)]
pub struct Linked {
    pub src: i64,
    pub import: Import,
}

impl Linked {
    pub(crate) fn is_recursive_module(&self) -> bool {
        self.import.kind == ImportKind::Mod && self.import.target.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Module {
    krate: usize,
    path: Vec<String>,
}

impl Module {
    fn child(&self, names: &[String]) -> Module {
        Module {
            krate: self.krate,
            path: [self.path.as_slice(), names].concat(),
        }
    }
}

struct Reached<'a> {
    file: String,
    module: Module,
    ancestors: Vec<&'a str>,
}

fn is_mod_rs(file: &str, roots: &HashSet<&str>) -> bool {
    roots.contains(file) || file.ends_with("/mod.rs") || file == "mod.rs"
}

fn inline_base_dir(file: &str, inline: &[RustInlineMod], mod_rs: bool) -> Option<String> {
    let mut base = file
        .rsplit_once('/')
        .map_or(String::new(), |(d, _)| d.to_string());
    let stem = file
        .rsplit('/')
        .next()
        .unwrap_or(file)
        .trim_end_matches(".rs");
    for (idx, m) in inline.iter().enumerate() {
        if let Some(p) = &m.path {
            base = join_rel(&base, p)?;
        } else {
            if idx == 0 && !mod_rs {
                base = join_rel(&base, stem)?;
            }
            base = join_rel(&base, &m.name)?;
        }
    }
    Some(base)
}

pub fn mod_candidates(
    file: &str,
    inline: &[RustInlineMod],
    name: &str,
    mod_rs: bool,
) -> Option<[String; 2]> {
    let mut base = inline_base_dir(file, inline, mod_rs)?;
    if inline.is_empty() && !mod_rs {
        let stem = file
            .rsplit('/')
            .next()
            .unwrap_or(file)
            .trim_end_matches(".rs");
        base = join_rel(&base, stem)?;
    }
    Some([
        join_rel(&base, &format!("{name}.rs"))?,
        join_rel(&base, &format!("{name}/mod.rs"))?,
    ])
}

pub fn path_attr_target(
    file: &str,
    inline: &[RustInlineMod],
    path: &str,
    mod_rs: bool,
) -> Option<String> {
    let base = inline_base_dir(file, inline, mod_rs)?;
    join_rel(&base, path)
}

fn nearest_manifest_dir<'a>(path: &str, manifest_dirs: &'a [String]) -> &'a str {
    let mut dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    loop {
        if let Some(found) = manifest_dirs.iter().find(|d| d.as_str() == dir) {
            return found.as_str();
        }
        if dir.is_empty() {
            return "";
        }
        dir = dir.rsplit_once('/').map_or("", |(p, _)| p);
    }
}

pub fn link(
    files: &HashSet<String>,
    all_files: &HashSet<String>,
    items: &[Item],
    crates: &[Crate],
    cargo_manifest_dirs: &[String],
) -> Vec<Linked> {
    let roots: HashSet<&str> = crates.iter().map(|c| c.root.as_str()).collect();
    let mut by_file: HashMap<&str, Vec<&Item>> = HashMap::new();
    for item in items {
        by_file.entry(item.path.as_str()).or_default().push(item);
    }

    let mut module_of: HashMap<String, Module> = HashMap::new();
    let mut file_of: HashMap<Module, String> = HashMap::new();
    let mut edges = Vec::new();
    for (krate, c) in crates.iter().enumerate() {
        let mut queue = VecDeque::from([Reached {
            file: c.root.clone(),
            module: Module {
                krate,
                path: Vec::new(),
            },
            ancestors: Vec::new(),
        }]);
        while let Some(Reached {
            file,
            module,
            mut ancestors,
        }) = queue.pop_front()
        {
            let Some(source) = files.get(&file) else {
                continue;
            };
            if file_of.contains_key(&module) {
                continue;
            }
            ancestors.push(source.as_str());
            module_of
                .entry(file.clone())
                .or_insert_with(|| module.clone());
            file_of.insert(module.clone(), file.clone());
            let mod_rs = is_mod_rs(&file, &roots);
            let entries = by_file.get(file.as_str()).map_or(&[][..], Vec::as_slice);
            let mod_paths: HashMap<(u32, &[RustInlineMod]), &str> = entries
                .iter()
                .filter(|i| i.item.kind == RustItemKind::ModPath)
                .map(|i| {
                    (
                        (i.item.line, i.item.inline.as_slice()),
                        i.item.text.as_str(),
                    )
                })
                .collect();
            for i in entries {
                let inline_names: Vec<String> =
                    i.item.inline.iter().map(|m| m.name.clone()).collect();
                for depth in 1..=inline_names.len() {
                    file_of
                        .entry(module.child(&inline_names[..depth]))
                        .or_insert_with(|| file.clone());
                }
                if i.item.kind != RustItemKind::Mod {
                    continue;
                }
                let child = match mod_paths.get(&(i.item.line, i.item.inline.as_slice())) {
                    Some(path) => path_attr_target(&file, &i.item.inline, path, mod_rs)
                        .filter(|c| files.contains(c)),
                    None => mod_candidates(&file, &i.item.inline, &i.item.text, mod_rs)
                        .into_iter()
                        .flatten()
                        .find(|c| files.contains(c)),
                };
                let Some(child) = child else {
                    continue;
                };
                let recursive = ancestors.contains(&child.as_str());
                edges.push(Linked {
                    src: i.file_id,
                    import: Import {
                        specifier: i.item.text.clone(),
                        target: (!recursive).then(|| child.clone()),
                        kind: ImportKind::Mod,
                        line: i.item.line,
                        external: false,
                        weight: 1,
                        symbols: String::new(),
                    },
                });
                if recursive {
                    continue;
                }
                let path = module.child(&[inline_names, vec![i.item.text.clone()]].concat());
                queue.push_back(Reached {
                    file: child,
                    module: path,
                    ancestors: ancestors.clone(),
                });
            }
        }
    }

    let libs: HashMap<&str, usize> = crates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.lib)
        .map(|(i, c)| (c.name.as_str(), i))
        .collect();
    let bins: HashMap<&str, &str> = crates
        .iter()
        .filter_map(|c| c.bin_name.as_deref().map(|b| (b, c.root.as_str())))
        .collect();

    let resolve_lib = |krate_idx: usize, name: &str| -> Option<usize> {
        if let Some(c) = crates.get(krate_idx)
            && !c.deps.is_empty()
            && let Some((_, actual)) = c.deps.iter().find(|(alias, _)| alias == name)
            && let Some(&target_idx) = libs.get(actual.as_str())
        {
            return Some(target_idx);
        }
        libs.get(name).copied()
    };

    let mut seen_edges: HashSet<(i64, Option<String>, u32, String)> = HashSet::new();

    for i in items {
        match i.item.kind {
            RustItemKind::Mod | RustItemKind::ModPath => continue,
            RustItemKind::BinExe => {
                if let Some(&bin_root) = bins.get(i.item.text.as_str())
                    && files.contains(bin_root)
                    && bin_root != i.path
                {
                    let key = (
                        i.file_id,
                        Some(bin_root.to_string()),
                        i.item.line,
                        i.item.text.clone(),
                    );
                    if seen_edges.insert(key) {
                        edges.push(Linked {
                            src: i.file_id,
                            import: Import {
                                specifier: format!("CARGO_BIN_EXE_{}", i.item.text),
                                target: Some(bin_root.to_string()),
                                kind: ImportKind::Use,
                                line: i.item.line,
                                external: false,
                                weight: 1,
                                symbols: "*".to_string(),
                            },
                        });
                    }
                }
                continue;
            }
            RustItemKind::Include => {
                let src_dir = i.path.rsplit_once('/').map_or("", |(d, _)| d);
                let target = join_rel(src_dir, &i.item.text)
                    .filter(|t| !t.is_empty())
                    .filter(|t| *t != i.path && all_files.contains(t));
                let key = (i.file_id, target.clone(), i.item.line, i.item.text.clone());
                if seen_edges.insert(key) {
                    edges.push(Linked {
                        src: i.file_id,
                        import: Import {
                            specifier: i.item.text.clone(),
                            target,
                            kind: ImportKind::Include,
                            line: i.item.line,
                            external: false,
                            weight: 1,
                            symbols: String::new(),
                        },
                    });
                }
                continue;
            }
            RustItemKind::ManifestInclude => {
                let manifest_dir = module_of
                    .get(&i.path)
                    .and_then(|m| crates.get(m.krate))
                    .map(|c| c.manifest_dir.as_str())
                    .unwrap_or_else(|| nearest_manifest_dir(&i.path, cargo_manifest_dirs));
                let target = join_rel(manifest_dir, &i.item.text)
                    .filter(|t| !t.is_empty())
                    .filter(|t| *t != i.path && all_files.contains(t));
                let key = (i.file_id, target.clone(), i.item.line, i.item.text.clone());
                if seen_edges.insert(key) {
                    edges.push(Linked {
                        src: i.file_id,
                        import: Import {
                            specifier: i.item.text.clone(),
                            target,
                            kind: ImportKind::Include,
                            line: i.item.line,
                            external: false,
                            weight: 1,
                            symbols: String::new(),
                        },
                    });
                }
                continue;
            }
            RustItemKind::Use | RustItemKind::Path => {}
        }

        let Some(file_module) = module_of.get(&i.path) else {
            continue;
        };
        let is_path = i.item.kind == RustItemKind::Path;
        let inline_names: Vec<String> = i.item.inline.iter().map(|m| m.name.clone()).collect();
        let here = file_module.child(&inline_names);
        let leading_colon = i.item.text.starts_with("::");
        let clean = i.item.text.trim_start_matches("::");
        let segs: Vec<&str> = clean.split("::").filter(|s| !s.is_empty()).collect();
        let Some(first) = segs.first().copied() else {
            continue;
        };
        let supers = segs.iter().take_while(|s| **s == "super").count();
        let (mut base, rest): (Module, &[&str]) = if leading_colon {
            if let Some(lib_idx) = resolve_lib(here.krate, first) {
                (
                    Module {
                        krate: lib_idx,
                        path: Vec::new(),
                    },
                    &segs[1..],
                )
            } else {
                if !is_path {
                    edges.push(Linked {
                        src: i.file_id,
                        import: Import {
                            specifier: clean.to_string(),
                            target: None,
                            kind: ImportKind::Use,
                            line: i.item.line,
                            external: true,
                            weight: 1,
                            symbols: String::new(),
                        },
                    });
                }
                continue;
            }
        } else {
            match first {
                "crate" => (
                    Module {
                        krate: here.krate,
                        path: Vec::new(),
                    },
                    &segs[1..],
                ),
                "self" => (here.clone(), &segs[1..]),
                "super" => {
                    let keep = here.path.len().saturating_sub(supers);
                    (
                        Module {
                            krate: here.krate,
                            path: here.path[..keep].to_vec(),
                        },
                        &segs[supers..],
                    )
                }
                name if file_of.contains_key(&here.child(&[name.to_string()])) => {
                    (here.clone(), &segs[..])
                }
                name => match resolve_lib(here.krate, name) {
                    Some(krate) => (
                        Module {
                            krate,
                            path: Vec::new(),
                        },
                        &segs[1..],
                    ),
                    None => {
                        if !is_path {
                            edges.push(Linked {
                                src: i.file_id,
                                import: Import {
                                    specifier: clean.to_string(),
                                    target: None,
                                    kind: ImportKind::Use,
                                    line: i.item.line,
                                    external: true,
                                    weight: 1,
                                    symbols: String::new(),
                                },
                            });
                        }
                        continue;
                    }
                },
            }
        };
        let mut target = file_of.get(&base).cloned();
        let mut consumed = 0usize;
        for (idx, s) in rest.iter().enumerate() {
            if *s == "*" {
                break;
            }
            base.path.push((*s).to_string());
            match file_of.get(&base) {
                Some(f) => {
                    target = Some(f.clone());
                    consumed = idx + 1;
                }
                None => break,
            }
        }
        let trailing_sym = rest.get(consumed).copied().unwrap_or_default().to_string();
        if let Some(t) = target.filter(|t| *t != i.path) {
            let key = (i.file_id, Some(t.clone()), i.item.line, clean.to_string());
            if seen_edges.insert(key) {
                edges.push(Linked {
                    src: i.file_id,
                    import: Import {
                        specifier: clean.to_string(),
                        target: Some(t),
                        kind: ImportKind::Use,
                        line: i.item.line,
                        external: false,
                        weight: 1,
                        symbols: trailing_sym,
                    },
                });
            }
        }
    }
    edges
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{Crate, Item, link, mod_candidates, path_attr_target};
    use crate::facts::{RustInlineMod, RustItem, RustItemKind};

    fn inline_mod(name: &str, path: Option<&str>) -> RustInlineMod {
        RustInlineMod {
            name: name.to_string(),
            path: path.map(str::to_string),
        }
    }

    fn item(id: i64, path: &str, kind: RustItemKind, inline: &[&str], text: &str) -> Item {
        Item {
            file_id: id,
            path: path.to_string(),
            item: RustItem {
                kind,
                inline: inline.iter().map(|s| inline_mod(s, None)).collect(),
                text: text.to_string(),
                line: 1,
            },
        }
    }

    #[test]
    fn rust_recursion_is_branch_local() {
        let files = HashSet::from([
            "lib.rs".to_string(),
            "shared.rs".to_string(),
            "leaf.rs".to_string(),
        ]);
        let crates = [Crate {
            name: "fixture".into(),
            root: "lib.rs".into(),
            manifest_dir: String::new(),
            lib: true,
            bin_name: None,
            deps: Vec::new(),
        }];
        let mut items = vec![
            item(1, "lib.rs", RustItemKind::ModPath, &[], "shared.rs"),
            item(1, "lib.rs", RustItemKind::Mod, &[], "left"),
            item(1, "lib.rs", RustItemKind::Mod, &[], "right"),
            item(2, "shared.rs", RustItemKind::ModPath, &[], "leaf.rs"),
            item(2, "shared.rs", RustItemKind::Mod, &[], "inner"),
        ];
        let reused = link(&files, &files, &items, &crates, &[]);
        assert_eq!(reused.iter().filter(|edge| edge.src == 2).count(), 2);
        assert!(reused.iter().all(|edge| edge.import.target.is_some()));
        for path in ["lib.rs", "leaf.rs"] {
            items.truncate(5);
            items.push(item(3, "leaf.rs", RustItemKind::ModPath, &[], path));
            items.push(item(3, "leaf.rs", RustItemKind::Mod, &[], "again"));
            let edges = link(&files, &files, &items, &crates, &[]);
            assert_eq!(
                edges
                    .iter()
                    .filter(|edge| edge.src == 3 && edge.import.target.is_none())
                    .count(),
                2
            );
        }
    }

    #[test]
    fn module_file_rules() -> anyhow::Result<()> {
        use anyhow::bail;
        let none: &[RustInlineMod] = &[];
        let inline = [inline_mod("inline", None)];
        let lang = [inline_mod("lang", None)];
        let thread = [inline_mod("thread", Some("thread_files"))];
        let nested_both = [
            inline_mod("thread", Some("thread_files")),
            inline_mod("sub", Some("sub_dir")),
        ];
        let nested_inner_path = [
            inline_mod("plain", None),
            inline_mod("inner", Some("custom")),
        ];
        let checks: Vec<(Option<[String; 2]>, [&str; 2])> = vec![
            (
                mod_candidates("src/lib.rs", none, "a", true),
                ["src/a.rs", "src/a/mod.rs"],
            ),
            (
                mod_candidates("src/a.rs", none, "b", false),
                ["src/a/b.rs", "src/a/b/mod.rs"],
            ),
            (
                mod_candidates("src/a/mod.rs", none, "b", true),
                ["src/a/b.rs", "src/a/b/mod.rs"],
            ),
            (
                mod_candidates("src/a/b.rs", &inline, "inner", false),
                ["src/a/b/inline/inner.rs", "src/a/b/inline/inner/mod.rs"],
            ),
            (
                mod_candidates("lib.rs", &lang, "js", true),
                ["lang/js.rs", "lang/js/mod.rs"],
            ),
            (
                mod_candidates("src/a/b.rs", &thread, "plain_child", false),
                [
                    "src/a/thread_files/plain_child.rs",
                    "src/a/thread_files/plain_child/mod.rs",
                ],
            ),
            (
                mod_candidates("src/a/mod.rs", &thread, "plain_child", true),
                [
                    "src/a/thread_files/plain_child.rs",
                    "src/a/thread_files/plain_child/mod.rs",
                ],
            ),
            (
                mod_candidates("src/a/b.rs", &nested_both, "leaf", false),
                [
                    "src/a/thread_files/sub_dir/leaf.rs",
                    "src/a/thread_files/sub_dir/leaf/mod.rs",
                ],
            ),
            (
                mod_candidates("src/a/b.rs", &nested_inner_path, "item", false),
                [
                    "src/a/b/plain/custom/item.rs",
                    "src/a/b/plain/custom/item/mod.rs",
                ],
            ),
        ];
        for (got, want) in checks {
            let want = Some(want.map(String::from));
            if got != want {
                bail!("mod_candidates mismatch: got {got:?}, want {want:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn path_attributes_follow_the_reference() -> anyhow::Result<()> {
        use anyhow::bail;
        let none: &[RustInlineMod] = &[];
        let inline = [inline_mod("inline", None)];
        let thread = [inline_mod("thread", Some("thread_files"))];
        let nested_both = [
            inline_mod("thread", Some("thread_files")),
            inline_mod("sub", Some("sub_dir")),
        ];
        let nested_inner_path = [
            inline_mod("plain", None),
            inline_mod("inner", Some("custom")),
        ];
        for (file, within, path, mod_rs, want) in [
            ("src/a/b.rs", none, "foo.rs", false, "src/a/foo.rs"),
            ("src/a/mod.rs", none, "foo.rs", true, "src/a/foo.rs"),
            (
                "src/a/b.rs",
                &inline[..],
                "other.rs",
                false,
                "src/a/b/inline/other.rs",
            ),
            (
                "src/a/mod.rs",
                &inline[..],
                "other.rs",
                true,
                "src/a/inline/other.rs",
            ),
            (
                "src/a/b.rs",
                &thread[..],
                "tls.rs",
                false,
                "src/a/thread_files/tls.rs",
            ),
            (
                "src/a/mod.rs",
                &thread[..],
                "tls.rs",
                true,
                "src/a/thread_files/tls.rs",
            ),
            (
                "src/lib.rs",
                &thread[..],
                "tls.rs",
                true,
                "src/thread_files/tls.rs",
            ),
            (
                "src/a/b.rs",
                &nested_both[..],
                "leaf.rs",
                false,
                "src/a/thread_files/sub_dir/leaf.rs",
            ),
            (
                "src/a/b.rs",
                &nested_inner_path[..],
                "item.rs",
                false,
                "src/a/b/plain/custom/item.rs",
            ),
        ] {
            let got = path_attr_target(file, within, path, mod_rs);
            if got.as_deref() != Some(want) {
                bail!("#[path = {path:?}] in {file} {within:?}: got {got:?}, want {want}");
            }
        }
        let files: HashSet<String> = [
            "src/lib.rs",
            "src/impls/unix.rs",
            "src/thread_files/tls.rs",
            "src/thread_files/plain_child.rs",
        ]
        .map(String::from)
        .into();
        let crates = vec![Crate {
            name: "app".to_string(),
            root: "src/lib.rs".to_string(),
            manifest_dir: String::new(),
            lib: true,
            bin_name: None,
            deps: Vec::new(),
        }];
        let items = vec![
            item(1, "src/lib.rs", RustItemKind::ModPath, &[], "impls/unix.rs"),
            item(1, "src/lib.rs", RustItemKind::Mod, &[], "sys"),
            Item {
                file_id: 1,
                path: "src/lib.rs".to_string(),
                item: RustItem {
                    kind: RustItemKind::ModPath,
                    inline: thread.to_vec(),
                    text: "tls.rs".to_string(),
                    line: 3,
                },
            },
            Item {
                file_id: 1,
                path: "src/lib.rs".to_string(),
                item: RustItem {
                    kind: RustItemKind::Mod,
                    inline: thread.to_vec(),
                    text: "local_data".to_string(),
                    line: 3,
                },
            },
            Item {
                file_id: 1,
                path: "src/lib.rs".to_string(),
                item: RustItem {
                    kind: RustItemKind::Mod,
                    inline: thread.to_vec(),
                    text: "plain_child".to_string(),
                    line: 4,
                },
            },
        ];
        let edges = link(&files, &files, &items, &crates, &[]);
        for want in [
            "src/impls/unix.rs",
            "src/thread_files/tls.rs",
            "src/thread_files/plain_child.rs",
        ] {
            if !edges
                .iter()
                .any(|e| e.import.target.as_deref() == Some(want))
            {
                bail!("expected link to {want}: {edges:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn links_mods_uses_paths_bin_exe_and_workspace_crates() -> anyhow::Result<()> {
        let files: HashSet<String> = [
            "core/src/lib.rs",
            "core/src/a.rs",
            "core/src/a/b.rs",
            "core/src/lang/js.rs",
            "cli/src/main.rs",
            "cli/tests/it.rs",
        ]
        .map(String::from)
        .into();
        let crates = vec![
            Crate {
                name: "core".into(),
                root: "core/src/lib.rs".into(),
                manifest_dir: "core".into(),
                lib: true,
                bin_name: None,
                deps: Vec::new(),
            },
            Crate {
                name: "cli".into(),
                root: "cli/src/main.rs".into(),
                manifest_dir: "cli".into(),
                lib: false,
                bin_name: Some("cli".into()),
                deps: vec![("core".into(), "core".into())],
            },
            Crate {
                name: "it".into(),
                root: "cli/tests/it.rs".into(),
                manifest_dir: "cli".into(),
                lib: false,
                bin_name: None,
                deps: vec![("core".into(), "core".into())],
            },
        ];
        let items = vec![
            item(1, "core/src/lib.rs", RustItemKind::Mod, &[], "a"),
            item(1, "core/src/lib.rs", RustItemKind::Mod, &["lang"], "js"),
            item(2, "core/src/a.rs", RustItemKind::Mod, &[], "b"),
            item(
                2,
                "core/src/a.rs",
                RustItemKind::Use,
                &["tests"],
                "super::Thing",
            ),
            item(3, "core/src/a/b.rs", RustItemKind::Use, &[], "super::Thing"),
            item(3, "core/src/a/b.rs", RustItemKind::Use, &[], "crate::Root"),
            item(
                3,
                "core/src/a/b.rs",
                RustItemKind::Use,
                &[],
                "crate::lang::js::parse",
            ),
            item(1, "core/src/lib.rs", RustItemKind::Use, &[], "a::b::Deep"),
            item(
                5,
                "cli/src/main.rs",
                RustItemKind::Use,
                &[],
                "core::a::b::Deep",
            ),
            item(5, "cli/src/main.rs", RustItemKind::Use, &[], "std::io"),
            item(
                6,
                "cli/tests/it.rs",
                RustItemKind::Path,
                &[],
                "core::a::helper",
            ),
            item(
                6,
                "cli/tests/it.rs",
                RustItemKind::Path,
                &[],
                "Config::default",
            ),
            item(6, "cli/tests/it.rs", RustItemKind::BinExe, &[], "cli"),
            item(
                1,
                "core/src/lib.rs",
                RustItemKind::Include,
                &[],
                "schema.sql",
            ),
            item(
                5,
                "cli/src/main.rs",
                RustItemKind::ManifestInclude,
                &[],
                "queries/users.sql",
            ),
        ];
        let mut all_files = files.clone();
        all_files.insert("core/src/schema.sql".into());
        all_files.insert("cli/queries/users.sql".into());
        let manifest_dirs = vec!["core".into(), "cli".into()];
        let edges = link(&files, &all_files, &items, &crates, &manifest_dirs);
        let got: Vec<String> = edges
            .iter()
            .map(|e| {
                format!(
                    "{} {} {:?} {}",
                    e.src, e.import.specifier, e.import.target, e.import.kind
                )
            })
            .collect();
        for want in [
            "1 a Some(\"core/src/a.rs\") mod",
            "1 js Some(\"core/src/lang/js.rs\") mod",
            "2 b Some(\"core/src/a/b.rs\") mod",
            "3 super::Thing Some(\"core/src/a.rs\") use",
            "3 crate::Root Some(\"core/src/lib.rs\") use",
            "3 crate::lang::js::parse Some(\"core/src/lang/js.rs\") use",
            "1 a::b::Deep Some(\"core/src/a/b.rs\") use",
            "5 core::a::b::Deep Some(\"core/src/a/b.rs\") use",
            "5 std::io None use",
            "6 core::a::helper Some(\"core/src/a.rs\") use",
            "6 CARGO_BIN_EXE_cli Some(\"cli/src/main.rs\") use",
            "1 schema.sql Some(\"core/src/schema.sql\") include",
            "5 queries/users.sql Some(\"cli/queries/users.sql\") include",
        ] {
            if !got.iter().any(|g| g == want) {
                anyhow::bail!("missing {want:?} in {got:?}");
            }
        }
        if got.iter().any(|g| g.contains("Config::default")) {
            anyhow::bail!("Config::default should not link: {got:?}");
        }
        if got.iter().any(|g| g.starts_with("2 super::Thing")) {
            anyhow::bail!("inline test super::Thing should not self-link: {got:?}");
        }
        Ok(())
    }
}
