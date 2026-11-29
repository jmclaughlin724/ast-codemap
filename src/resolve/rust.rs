//! Rust file edges from the module tree.
//!
//! Crate roots come from `cargo metadata --no-deps` (every target's `src_path`). Module files follow
//! the Rust Reference, "Module Source Filenames": `mod x;` in a crate root or `mod.rs` file maps to
//! `x.rs` or `x/mod.rs` beside it; in any other file `f.rs` it maps to `f/x.rs` or `f/x/mod.rs`.
//! `#[path]` attributes and `mod` declarations nested in inline modules are not followed.
//! A `use` path links to the deepest module file it names (`use crate::a::b::Item` → the file of
//! `crate::a::b`), including paths into other workspace library crates.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{
    inventory::{Import, RustItemKind},
    repo::rel_string,
    store::ImportKind,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CrateRoot {
    /// Crate name as written in paths (`-` replaced by `_`).
    pub name: String,
    /// Root source file, work-tree relative.
    pub root: String,
    /// Library target (nameable from other crates).
    pub lib: bool,
}

/// Crate roots for every workspace reachable from `manifests` (work-tree relative Cargo.toml paths).
pub fn crate_roots(root: &Path, manifests: &[&str]) -> Result<Vec<CrateRoot>> {
    let mut sorted: Vec<&str> = manifests.to_vec();
    sorted.sort_by_key(|m| (m.matches('/').count(), *m));
    let mut covered: HashSet<std::path::PathBuf> = HashSet::new();
    let mut out = Vec::new();
    for manifest in sorted {
        let abs = root.join(manifest);
        if covered.contains(&abs) {
            continue;
        }
        let meta = cargo_metadata::MetadataCommand::new()
            .manifest_path(&abs)
            .no_deps()
            .exec()
            .with_context(|| format!("cargo metadata for {manifest}"))?;
        for pkg in meta.packages {
            covered.insert(pkg.manifest_path.clone().into_std_path_buf());
            for target in &pkg.targets {
                let Some(rel) = target
                    .src_path
                    .as_std_path()
                    .strip_prefix(root)
                    .ok()
                    .and_then(rel_string)
                else {
                    continue;
                };
                out.push(CrateRoot {
                    name: target.name.replace('-', "_"),
                    root: rel,
                    lib: target.is_lib() || target.is_proc_macro(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.root.cmp(&b.root));
    out.dedup();
    Ok(out)
}

pub struct Item {
    pub file_id: i64,
    pub path: String,
    pub kind: RustItemKind,
    pub text: String,
    pub line: u32,
}

#[derive(Clone)]
struct Module {
    krate: usize,
    path: Vec<String>,
}

fn is_mod_rs(file: &str, roots: &HashSet<&str>) -> bool {
    roots.contains(file) || file.ends_with("/mod.rs") || file == "mod.rs"
}

/// Candidate files for `mod name;` declared in `file`.
pub fn mod_candidates(file: &str, name: &str, mod_rs: bool) -> [String; 2] {
    let dir = file.rsplit_once('/').map_or("", |(d, _)| d);
    let base = if mod_rs {
        dir.to_string()
    } else {
        let stem = file
            .rsplit('/')
            .next()
            .unwrap_or(file)
            .trim_end_matches(".rs");
        if dir.is_empty() {
            stem.to_string()
        } else {
            format!("{dir}/{stem}")
        }
    };
    let join = |p: &str| {
        if base.is_empty() {
            p.to_string()
        } else {
            format!("{base}/{p}")
        }
    };
    [join(&format!("{name}.rs")), join(&format!("{name}/mod.rs"))]
}

/// Resolve `mod` and `use` items into file edges (`(source file id, import)`).
pub fn link(files: &HashSet<String>, items: &[Item], crates: &[CrateRoot]) -> Vec<(i64, Import)> {
    let roots: HashSet<&str> = crates.iter().map(|c| c.root.as_str()).collect();
    let mut by_file: HashMap<&str, Vec<&Item>> = HashMap::new();
    for item in items {
        by_file.entry(item.path.as_str()).or_default().push(item);
    }
    let ids: HashMap<&str, i64> = items.iter().map(|i| (i.path.as_str(), i.file_id)).collect();

    // Walk each crate's module tree from its root.
    let mut module_of: HashMap<String, Module> = HashMap::new();
    let mut file_of: HashMap<(usize, Vec<String>), String> = HashMap::new();
    let mut edges = Vec::new();
    // A file reachable from two crates (for example lib.rs and main.rs both declaring `mod x;`)
    // keeps the module path of the first crate that reaches it.
    for (krate, c) in crates.iter().enumerate() {
        let mut queue = VecDeque::from([(c.root.clone(), Vec::<String>::new())]);
        while let Some((file, path)) = queue.pop_front() {
            if !files.contains(&file) || file_of.contains_key(&(krate, path.clone())) {
                continue;
            }
            module_of.entry(file.clone()).or_insert(Module {
                krate,
                path: path.clone(),
            });
            file_of.insert((krate, path.clone()), file.clone());
            let mod_rs = is_mod_rs(&file, &roots);
            for item in by_file
                .get(file.as_str())
                .into_iter()
                .flatten()
                .filter(|i| i.kind == RustItemKind::Mod)
            {
                let Some(child) = mod_candidates(&file, &item.text, mod_rs)
                    .into_iter()
                    .find(|c| files.contains(c))
                else {
                    continue;
                };
                if let Some(&src) = ids.get(file.as_str()) {
                    edges.push((
                        src,
                        Import {
                            specifier: item.text.clone(),
                            target: Some(child.clone()),
                            kind: ImportKind::Mod,
                            line: item.line,
                            external: false,
                        },
                    ));
                }
                let mut child_path = path.clone();
                child_path.push(item.text.clone());
                queue.push_back((child, child_path));
            }
        }
    }

    let libs: HashMap<&str, usize> = crates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.lib)
        .map(|(i, c)| (c.name.as_str(), i))
        .collect();
    for item in items.iter().filter(|i| i.kind == RustItemKind::Use) {
        let Some(module) = module_of.get(&item.path) else {
            continue;
        };
        let segs: Vec<&str> = item.text.split("::").collect();
        let Some(first) = segs.first().copied() else {
            continue;
        };
        let (krate, mut base, rest): (usize, Vec<String>, &[&str]) = match first {
            "crate" => (module.krate, Vec::new(), &segs[1..]),
            "self" => (module.krate, module.path.clone(), &segs[1..]),
            "super" => {
                let mut b = module.path.clone();
                let n = segs.iter().take_while(|s| **s == "super").count();
                for _ in 0..n {
                    b.pop();
                }
                (module.krate, b, &segs[n..])
            }
            name if file_of.contains_key(&(
                module.krate,
                [module.path.as_slice(), &[name.to_string()]].concat(),
            )) =>
            {
                (module.krate, module.path.clone(), &segs[..])
            }
            name if libs.contains_key(name) => (libs[name], Vec::new(), &segs[1..]),
            _ => {
                edges.push((
                    item.file_id,
                    Import {
                        specifier: item.text.clone(),
                        target: None,
                        kind: ImportKind::Use,
                        line: item.line,
                        external: true,
                    },
                ));
                continue;
            }
        };
        let mut target = file_of.get(&(krate, base.clone())).cloned();
        for s in rest {
            base.push((*s).to_string());
            match file_of.get(&(krate, base.clone())) {
                Some(f) => target = Some(f.clone()),
                None => break,
            }
        }
        if let Some(t) = target.filter(|t| *t != item.path) {
            edges.push((
                item.file_id,
                Import {
                    specifier: item.text.clone(),
                    target: Some(t),
                    kind: ImportKind::Use,
                    line: item.line,
                    external: false,
                },
            ));
        }
    }
    edges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: i64, path: &str, kind: RustItemKind, text: &str) -> Item {
        Item {
            file_id: id,
            path: path.to_string(),
            kind,
            text: text.to_string(),
            line: 1,
        }
    }

    #[test]
    fn module_file_rules() {
        assert_eq!(
            mod_candidates("src/lib.rs", "a", true),
            ["src/a.rs".to_string(), "src/a/mod.rs".to_string()]
        );
        assert_eq!(
            mod_candidates("src/a.rs", "b", false),
            ["src/a/b.rs".to_string(), "src/a/b/mod.rs".to_string()]
        );
        assert_eq!(
            mod_candidates("src/a/mod.rs", "b", true),
            ["src/a/b.rs".to_string(), "src/a/b/mod.rs".to_string()]
        );
    }

    #[test]
    fn links_mods_uses_and_workspace_crates() {
        let files: HashSet<String> = [
            "core/src/lib.rs",
            "core/src/a.rs",
            "core/src/a/b.rs",
            "cli/src/main.rs",
        ]
        .map(String::from)
        .into();
        let crates = vec![
            CrateRoot {
                name: "core".into(),
                root: "core/src/lib.rs".into(),
                lib: true,
            },
            CrateRoot {
                name: "cli".into(),
                root: "cli/src/main.rs".into(),
                lib: false,
            },
        ];
        let items = vec![
            item(1, "core/src/lib.rs", RustItemKind::Mod, "a"),
            item(2, "core/src/a.rs", RustItemKind::Mod, "b"),
            item(3, "core/src/a/b.rs", RustItemKind::Use, "super::Thing"),
            item(3, "core/src/a/b.rs", RustItemKind::Use, "crate::Root"),
            item(1, "core/src/lib.rs", RustItemKind::Use, "a::b::Deep"),
            item(4, "cli/src/main.rs", RustItemKind::Use, "core::a::b::Deep"),
            item(4, "cli/src/main.rs", RustItemKind::Use, "std::io"),
        ];
        let edges = link(&files, &items, &crates);
        let got: HashSet<(i64, &str, Option<&str>, ImportKind)> = edges
            .iter()
            .map(|(s, i)| (*s, i.specifier.as_str(), i.target.as_deref(), i.kind))
            .collect();
        for want in [
            (1, "a", Some("core/src/a.rs"), ImportKind::Mod),
            (2, "b", Some("core/src/a/b.rs"), ImportKind::Mod),
            (3, "super::Thing", Some("core/src/a.rs"), ImportKind::Use),
            (3, "crate::Root", Some("core/src/lib.rs"), ImportKind::Use),
            (1, "a::b::Deep", Some("core/src/a/b.rs"), ImportKind::Use),
            (
                4,
                "core::a::b::Deep",
                Some("core/src/a/b.rs"),
                ImportKind::Use,
            ),
            (4, "std::io", None, ImportKind::Use),
        ] {
            assert!(got.contains(&want), "missing {want:?} in {got:?}");
        }
    }
}
