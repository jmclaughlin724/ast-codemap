use std::collections::HashSet;

use super::{Item, Linked, Module, ModuleIndex};
use crate::facts::{Import, ImportKind, RustItemKind};

fn resolve_lib(index: &ModuleIndex<'_>, krate_idx: usize, name: &str) -> Option<usize> {
    if let Some(c) = index.crates.get(krate_idx)
        && !c.deps.is_empty()
        && let Some((_, actual)) = c.deps.iter().find(|(alias, _)| alias == name)
        && let Some(&target_idx) = index.libs.get(actual.as_str())
    {
        return Some(target_idx);
    }
    index.libs.get(name).copied()
}

fn external_use(i: &Item, clean: &str) -> Linked {
    Linked {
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
    }
}

pub(super) fn resolve_use_item(
    i: &Item,
    index: &ModuleIndex<'_>,
    seen_edges: &mut HashSet<(i64, Option<String>, u32, String)>,
    edges: &mut Vec<Linked>,
) {
    let Some(file_module) = index.module_of.get(&i.path) else {
        return;
    };
    let is_path = i.item.kind == RustItemKind::Path;
    let inline_names: Vec<String> = i.item.inline.iter().map(|m| m.name.clone()).collect();
    let here = file_module.child(&inline_names);
    let leading_colon = i.item.text.starts_with("::");
    let clean = i.item.text.trim_start_matches("::");
    let segs: Vec<&str> = clean.split("::").filter(|s| !s.is_empty()).collect();
    let Some(first) = segs.first().copied() else {
        return;
    };
    let supers = segs.iter().take_while(|s| **s == "super").count();
    let (mut base, rest): (Module, &[&str]) = if leading_colon {
        if let Some(lib_idx) = resolve_lib(index, here.krate, first) {
            (
                Module {
                    krate: lib_idx,
                    path: Vec::new(),
                },
                &segs[1..],
            )
        } else {
            if !is_path {
                edges.push(external_use(i, clean));
            }
            return;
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
            name if index.file_of.contains_key(&here.child(&[name.to_string()])) => {
                (here.clone(), &segs[..])
            }
            name => match resolve_lib(index, here.krate, name) {
                Some(krate) => (
                    Module {
                        krate,
                        path: Vec::new(),
                    },
                    &segs[1..],
                ),
                None => {
                    if !is_path {
                        edges.push(external_use(i, clean));
                    }
                    return;
                }
            },
        }
    };
    let mut target = index.file_of.get(&base).cloned();
    let mut consumed = 0usize;
    for (idx, s) in rest.iter().enumerate() {
        if *s == "*" {
            break;
        }
        base.path.push((*s).to_string());
        match index.file_of.get(&base) {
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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::super::{Crate, Item, link, mod_candidates, path_attr_target};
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
