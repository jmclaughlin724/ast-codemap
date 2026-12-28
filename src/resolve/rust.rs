mod use_links;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};

use cargo_metadata::Metadata;

use crate::{
    facts::{Import, ImportKind, RustInlineMod, RustItem, RustItemKind},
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

struct ModuleIndex<'a> {
    crates: &'a [Crate],
    libs: HashMap<&'a str, usize>,
    module_of: HashMap<String, Module>,
    file_of: HashMap<Module, String>,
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
    let index = ModuleIndex {
        crates,
        libs,
        module_of,
        file_of,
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
                let manifest_dir = index
                    .module_of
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
            RustItemKind::Use | RustItemKind::Path => {
                use_links::resolve_use_item(i, &index, &mut seen_edges, &mut edges);
            }
        }
    }
    edges
}
