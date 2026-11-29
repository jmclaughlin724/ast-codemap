//! Rust file edges from the module tree.
//!
//! Crate roots are the targets `cargo metadata --no-deps` reports (`src_path`). Module files follow
//! the Rust Reference, "Module Source Filenames" (doc.rust-lang.org/reference/items/modules.html):
//! `mod x;` in a crate root or `mod.rs` file maps to `x.rs` or `x/mod.rs` beside it, in any other
//! file `f.rs` to `f/x.rs` or `f/x/mod.rs`, and each enclosing inline module (`mod a { mod x; }`)
//! adds its name as a directory. `#[path]` attributes are not followed.
//! A `use` path links to the deepest module file it names (`use crate::a::b::Item` → the file of
//! `crate::a::b`), including paths into other workspace library crates; `self` and `super` count
//! from the inline module the `use` is in.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use cargo_metadata::Metadata;

use crate::{
    inventory::{Import, RustItem, RustItemKind},
    repo::rel_string,
    store::ImportKind,
};

/// `cargo metadata --no-deps` for every workspace reachable from `manifests` (work-tree relative
/// Cargo.toml paths), one run per workspace.
pub fn workspaces(root: &Path, manifests: &[&str]) -> Result<Vec<Metadata>> {
    let mut sorted: Vec<&str> = manifests.to_vec();
    sorted.sort_by_key(|m| (m.matches('/').count(), *m));
    let mut covered: HashSet<PathBuf> = HashSet::new();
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
        covered.extend(
            meta.packages
                .iter()
                .map(|p| p.manifest_path.clone().into_std_path_buf()),
        );
        covered.insert(meta.workspace_root.join("Cargo.toml").into_std_path_buf());
        out.push(meta);
    }
    Ok(out)
}

/// A crate as `use` paths name it: a cargo target inside the work tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crate {
    /// Crate name as written in paths (cargo turns `-` in target names into `_`).
    pub name: String,
    /// Root source file, work-tree relative.
    pub root: String,
    /// Library or proc-macro target (nameable from other crates).
    pub lib: bool,
}

pub fn crates(root: &Path, workspaces: &[Metadata]) -> Vec<Crate> {
    let mut out: Vec<Crate> = workspaces
        .iter()
        .flat_map(|w| &w.packages)
        .flat_map(|p| &p.targets)
        .filter_map(|t| {
            Some(Crate {
                name: t.name.replace('-', "_"),
                root: t
                    .src_path
                    .as_std_path()
                    .strip_prefix(root)
                    .ok()
                    .and_then(rel_string)?,
                lib: t.is_lib() || t.is_proc_macro(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.root.cmp(&b.root));
    out.dedup();
    out
}

/// A stored [`RustItem`] with the file it was extracted from.
pub struct Item {
    pub file_id: i64,
    pub path: String,
    pub item: RustItem,
}

/// An import of the file `src` (a file id).
#[derive(Debug)]
pub struct Linked {
    pub src: i64,
    pub import: Import,
}

/// A module: its crate (index into the crate list) and path from the crate root.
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

/// A file module reached while walking a crate's module tree.
struct Reached {
    file: String,
    module: Module,
}

fn is_mod_rs(file: &str, roots: &HashSet<&str>) -> bool {
    roots.contains(file) || file.ends_with("/mod.rs") || file == "mod.rs"
}

/// Candidate files for `mod name;` declared in `file` inside the inline modules `inline`.
pub fn mod_candidates(file: &str, inline: &[String], name: &str, mod_rs: bool) -> [String; 2] {
    let dir = file.rsplit_once('/').map_or("", |(d, _)| d);
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    if !mod_rs {
        parts.push(
            file.rsplit('/')
                .next()
                .unwrap_or(file)
                .trim_end_matches(".rs"),
        );
    }
    parts.extend(inline.iter().map(String::as_str));
    let base = parts.join("/");
    let join = |p: String| {
        if base.is_empty() {
            p
        } else {
            format!("{base}/{p}")
        }
    };
    [join(format!("{name}.rs")), join(format!("{name}/mod.rs"))]
}

/// Resolve `mod` and `use` items into file edges.
pub fn link(files: &HashSet<String>, items: &[Item], crates: &[Crate]) -> Vec<Linked> {
    let roots: HashSet<&str> = crates.iter().map(|c| c.root.as_str()).collect();
    let mut by_file: HashMap<&str, Vec<&Item>> = HashMap::new();
    for item in items {
        by_file.entry(item.path.as_str()).or_default().push(item);
    }

    // Walk each crate's module tree from its root. `file_of` maps every module (file modules and
    // the inline modules inside them) to the file that holds it.
    let mut module_of: HashMap<String, Module> = HashMap::new();
    let mut file_of: HashMap<Module, String> = HashMap::new();
    let mut edges = Vec::new();
    // A file reachable from two crates (for example lib.rs and main.rs both declaring `mod x;`)
    // keeps the module path of the first crate that reaches it.
    for (krate, c) in crates.iter().enumerate() {
        let mut queue = VecDeque::from([Reached {
            file: c.root.clone(),
            module: Module {
                krate,
                path: Vec::new(),
            },
        }]);
        while let Some(Reached { file, module }) = queue.pop_front() {
            if !files.contains(&file) || file_of.contains_key(&module) {
                continue;
            }
            module_of
                .entry(file.clone())
                .or_insert_with(|| module.clone());
            file_of.insert(module.clone(), file.clone());
            let mod_rs = is_mod_rs(&file, &roots);
            for i in by_file.get(file.as_str()).into_iter().flatten() {
                for depth in 1..=i.item.inline.len() {
                    file_of
                        .entry(module.child(&i.item.inline[..depth]))
                        .or_insert_with(|| file.clone());
                }
                if i.item.kind != RustItemKind::Mod {
                    continue;
                }
                let Some(child) = mod_candidates(&file, &i.item.inline, &i.item.text, mod_rs)
                    .into_iter()
                    .find(|c| files.contains(c))
                else {
                    continue;
                };
                edges.push(Linked {
                    src: i.file_id,
                    import: Import {
                        specifier: i.item.text.clone(),
                        target: Some(child.clone()),
                        kind: ImportKind::Mod,
                        line: i.item.line,
                        external: false,
                    },
                });
                let path =
                    module.child(&[i.item.inline.clone(), vec![i.item.text.clone()]].concat());
                queue.push_back(Reached {
                    file: child,
                    module: path,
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
    for i in items.iter().filter(|i| i.item.kind == RustItemKind::Use) {
        let Some(file_module) = module_of.get(&i.path) else {
            continue;
        };
        let here = file_module.child(&i.item.inline);
        let segs: Vec<&str> = i.item.text.split("::").collect();
        let Some(first) = segs.first().copied() else {
            continue;
        };
        let supers = segs.iter().take_while(|s| **s == "super").count();
        let (mut base, rest): (Module, &[&str]) = match first {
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
            name if libs.contains_key(name) => (
                Module {
                    krate: libs[name],
                    path: Vec::new(),
                },
                &segs[1..],
            ),
            _ => {
                edges.push(Linked {
                    src: i.file_id,
                    import: Import {
                        specifier: i.item.text.clone(),
                        target: None,
                        kind: ImportKind::Use,
                        line: i.item.line,
                        external: true,
                    },
                });
                continue;
            }
        };
        let mut target = file_of.get(&base).cloned();
        for s in rest {
            base.path.push((*s).to_string());
            match file_of.get(&base) {
                Some(f) => target = Some(f.clone()),
                None => break,
            }
        }
        if let Some(t) = target.filter(|t| *t != i.path) {
            edges.push(Linked {
                src: i.file_id,
                import: Import {
                    specifier: i.item.text.clone(),
                    target: Some(t),
                    kind: ImportKind::Use,
                    line: i.item.line,
                    external: false,
                },
            });
        }
    }
    edges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: i64, path: &str, kind: RustItemKind, inline: &[&str], text: &str) -> Item {
        Item {
            file_id: id,
            path: path.to_string(),
            item: RustItem {
                kind,
                inline: inline.iter().map(|s| s.to_string()).collect(),
                text: text.to_string(),
                line: 1,
            },
        }
    }

    #[test]
    fn module_file_rules() {
        let none: &[String] = &[];
        assert_eq!(
            mod_candidates("src/lib.rs", none, "a", true),
            ["src/a.rs".to_string(), "src/a/mod.rs".to_string()]
        );
        assert_eq!(
            mod_candidates("src/a.rs", none, "b", false),
            ["src/a/b.rs".to_string(), "src/a/b/mod.rs".to_string()]
        );
        assert_eq!(
            mod_candidates("src/a/mod.rs", none, "b", true),
            ["src/a/b.rs".to_string(), "src/a/b/mod.rs".to_string()]
        );
        // Reference example: `mod inline { mod inner; }` in src/a/b.rs is src/a/b/inline/inner.rs.
        assert_eq!(
            mod_candidates("src/a/b.rs", &["inline".to_string()], "inner", false),
            [
                "src/a/b/inline/inner.rs".to_string(),
                "src/a/b/inline/inner/mod.rs".to_string()
            ]
        );
        assert_eq!(
            mod_candidates("lib.rs", &["lang".to_string()], "js", true),
            ["lang/js.rs".to_string(), "lang/js/mod.rs".to_string()]
        );
    }

    #[test]
    fn links_mods_uses_inline_modules_and_workspace_crates() {
        let files: HashSet<String> = [
            "core/src/lib.rs",
            "core/src/a.rs",
            "core/src/a/b.rs",
            "core/src/lang/js.rs",
            "cli/src/main.rs",
        ]
        .map(String::from)
        .into();
        let crates = vec![
            Crate {
                name: "core".into(),
                root: "core/src/lib.rs".into(),
                lib: true,
            },
            Crate {
                name: "cli".into(),
                root: "cli/src/main.rs".into(),
                lib: false,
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
        ];
        let edges = link(&files, &items, &crates);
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
        ] {
            assert!(got.iter().any(|g| g == want), "missing {want:?} in {got:?}");
        }
        // `use super::Thing` inside `mod tests {}` in a.rs names a.rs itself: no edge to lib.rs.
        assert!(
            !got.iter().any(|g| g.starts_with("2 super::Thing")),
            "{got:?}"
        );
    }
}
