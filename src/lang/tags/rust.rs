use anyhow::Result;
use tree_sitter::{Language, Node, Query, QueryCursor, StreamingIterator};

use super::{
    ImportFacts,
    rust_use::{
        expand_use, is_inside_use_declaration, rust_attr_is_test, rust_attribute,
        rust_inline_ancestry, rust_macro_string_arg, rust_path_attr,
    },
    slice,
};
use crate::facts::{
    ImportBinding, Indirection, IndirectionKind, Lines, RustItem, RustItemKind, SymbolKind,
};

pub(super) struct RustQueries {
    mod_decl: Query,
    use_decl: Query,
    scoped_path: Query,
    macro_inv: Query,
    string_lit: Query,
    attr_item: Query,
    extern_crate: Query,
}

impl RustQueries {
    pub(super) fn new(rust_lang: &Language) -> Result<RustQueries> {
        Ok(RustQueries {
            mod_decl: Query::new(rust_lang, "(mod_item name: (identifier) @name !body) @item")?,
            use_decl: Query::new(rust_lang, "(use_declaration argument: (_) @arg)")?,
            scoped_path: Query::new(
                rust_lang,
                "[(scoped_identifier) (scoped_type_identifier)] @path",
            )?,
            macro_inv: Query::new(
                rust_lang,
                "(macro_invocation macro: (_) @mac (token_tree) @tt) @inv",
            )?,
            string_lit: Query::new(rust_lang, "(string_literal) @str")?,
            attr_item: Query::new(rust_lang, "(attribute_item) @attr")?,
            extern_crate: Query::new(
                rust_lang,
                "(extern_crate_declaration name: (identifier) @name) @decl",
            )?,
        })
    }
}

pub(super) fn rust_is_public(node: Node<'_>, src: &str) -> bool {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "visibility_modifier" {
            return slice(src, child).trim() == "pub";
        }
    }
    false
}

fn rust_has_visibility(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|child| child.kind() == "visibility_modifier")
}

pub(super) fn rust_test_only(mut node: Node<'_>, src: &str) -> bool {
    while let Some(parent) = node.parent() {
        if matches!(parent.kind(), "source_file" | "declaration_list" | "block") {
            let mut prev = node.prev_named_sibling();
            while let Some(sib) = prev {
                match sib.kind() {
                    "attribute_item" => {
                        if rust_attr_is_test(sib, src) {
                            return true;
                        }
                    }
                    "line_comment" | "block_comment" => {}
                    _ => break,
                }
                prev = sib.prev_named_sibling();
            }
        }
        node = parent;
    }
    false
}

pub(super) fn rust_macro_is_exported(node: Node<'_>, src: &str) -> bool {
    let mut prev = node.prev_named_sibling();
    while let Some(sib) = prev {
        match sib.kind() {
            "attribute_item" => {
                if let Some((_, "macro_export")) = rust_attribute(sib, src) {
                    return true;
                }
            }
            "line_comment" | "block_comment" => {}
            _ => return false,
        }
        prev = sib.prev_named_sibling();
    }
    false
}

pub(super) fn rust_node_kind(node: Node<'_>) -> Option<SymbolKind> {
    Some(match node.kind() {
        "struct_item" => SymbolKind::Struct,
        "enum_item" => SymbolKind::Enum,
        "union_item" => SymbolKind::Union,
        "type_item" => SymbolKind::Type,
        "trait_item" => SymbolKind::Trait,
        "mod_item" => SymbolKind::Module,
        "macro_definition" => SymbolKind::Macro,
        "function_item" => {
            let is_method = node.parent().is_some_and(|parent| {
                parent.kind() == "declaration_list"
                    && parent
                        .parent()
                        .is_some_and(|gp| matches!(gp.kind(), "impl_item" | "trait_item"))
            });
            if is_method {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            }
        }
        _ => return None,
    })
}

pub(super) fn extract_rust_queries(
    root: Node<'_>,
    src: &str,
    lines: &Lines,
    queries: &RustQueries,
    cursor: &mut QueryCursor,
    rust_items: &mut Vec<RustItem>,
    facts: &mut ImportFacts,
) -> bool {
    let bytes = src.as_bytes();
    let mut matches = cursor.matches(&queries.extern_crate, root, bytes);
    while let Some(m) = matches.next() {
        let mut name_node = None;
        let mut decl_node = None;
        for c in m.captures() {
            match c.index {
                0 => name_node = Some(c.node),
                1 => decl_node = Some(c.node),
                _ => {}
            }
        }
        if let (Some(name), Some(decl)) = (name_node, decl_node)
            && rust_has_visibility(decl)
        {
            let crate_name = slice(src, name).to_string();
            facts.indirections.push(Indirection {
                kind: IndirectionKind::ReExport,
                name: crate_name.clone(),
                specifier: crate_name,
                line: lines.line_of(decl.start_byte()),
            });
        }
    }

    let mut matches = cursor.matches(&queries.mod_decl, root, bytes);
    while let Some(m) = matches.next() {
        let mut name_node = None;
        let mut item_node = None;
        for c in m.captures() {
            match c.index {
                0 => name_node = Some(c.node),
                1 => item_node = Some(c.node),
                _ => {}
            }
        }
        if let Some(n) = name_node {
            let inline = rust_inline_ancestry(n, src);
            let line = lines.line_of(n.start_byte());
            if let Some(path) = item_node.and_then(|item| rust_path_attr(item, src)) {
                rust_items.push(RustItem {
                    kind: RustItemKind::ModPath,
                    inline: inline.clone(),
                    text: path,
                    line,
                });
            }
            rust_items.push(RustItem {
                kind: RustItemKind::Mod,
                inline,
                text: slice(src, n).to_string(),
                line,
            });
        }
    }

    let mut matches = cursor.matches(&queries.use_decl, root, bytes);
    while let Some(m) = matches.next() {
        if let Some(cap) = m.captures().first() {
            let arg = cap.node;
            let line = lines.line_of(arg.start_byte());
            let inline = rust_inline_ancestry(arg, src);
            let reexport = arg.parent().is_some_and(rust_has_visibility);
            let mut paths = Vec::new();
            expand_use(arg, src, &[], None, &mut paths);
            for (p, alias) in paths.into_iter().filter(|(p, _)| !p.is_empty()) {
                let text = p.join("::");
                if let Some(last) = p.last() {
                    if reexport || last == "*" {
                        facts.indirections.push(Indirection {
                            kind: if reexport {
                                IndirectionKind::ReExport
                            } else {
                                IndirectionKind::GlobImport
                            },
                            name: last.clone(),
                            specifier: text.clone(),
                            line,
                        });
                    }
                    let bound = alias.unwrap_or_else(|| last.clone());
                    if inline.is_empty() && !matches!(last.as_str(), "*" | "self") && bound != "_" {
                        facts.bindings.push(ImportBinding {
                            name: bound,
                            origin: last.clone(),
                            line,
                        });
                    }
                }
                rust_items.push(RustItem {
                    kind: RustItemKind::Use,
                    inline: inline.clone(),
                    text,
                    line,
                });
            }
        }
    }

    let mut matches = cursor.matches(&queries.scoped_path, root, bytes);
    while let Some(m) = matches.next() {
        if let Some(cap) = m.captures().first() {
            let node = cap.node;
            if node
                .parent()
                .is_some_and(|p| matches!(p.kind(), "scoped_identifier" | "scoped_type_identifier"))
            {
                continue;
            }
            if is_inside_use_declaration(node) {
                continue;
            }
            let raw = slice(src, node);
            let clean: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
            let leading_colon = clean.starts_with("::");
            let segs: Vec<&str> = clean.split("::").filter(|s| !s.is_empty()).collect();
            if segs.len() >= 2 {
                let text = if leading_colon {
                    format!("::{}", segs.join("::"))
                } else {
                    segs.join("::")
                };
                rust_items.push(RustItem {
                    kind: RustItemKind::Path,
                    inline: rust_inline_ancestry(node, src),
                    text,
                    line: lines.line_of(node.start_byte()),
                });
            }
        }
    }

    let mut matches = cursor.matches(&queries.macro_inv, root, bytes);
    while let Some(m) = matches.next() {
        let mut mac_node = None;
        let mut tt_node = None;
        let mut inv_node = None;
        for c in m.captures() {
            match c.index {
                0 => mac_node = Some(c.node),
                1 => tt_node = Some(c.node),
                2 => inv_node = Some(c.node),
                _ => {}
            }
        }
        if let (Some(mac), Some(tt), Some(inv)) = (mac_node, tt_node, inv_node) {
            let mpath: String = slice(src, mac)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let (qualifier, tail) = mpath.rsplit_once("::").unwrap_or(("", mpath.as_str()));
            let from_std = matches!(qualifier, "" | "std" | "core" | "::std" | "::core");
            let from_sqlx = matches!(qualifier, "" | "sqlx" | "::sqlx");
            let found = match tail {
                "include_str" | "include_bytes" | "include" if from_std => {
                    Some((RustItemKind::Include, 0))
                }
                "query_file"
                | "query_file_unchecked"
                | "query_file_scalar"
                | "query_file_scalar_unchecked"
                    if from_sqlx =>
                {
                    Some((RustItemKind::ManifestInclude, 0))
                }
                "query_file_as" | "query_file_as_unchecked" if from_sqlx => {
                    Some((RustItemKind::ManifestInclude, 1))
                }
                _ => None,
            };
            if let Some((kind, arg)) = found
                && let Some(path) = rust_macro_string_arg(tt, src, arg)
            {
                rust_items.push(RustItem {
                    kind,
                    inline: rust_inline_ancestry(inv, src),
                    text: path,
                    line: lines.line_of(inv.start_byte()),
                });
            }
        }
    }

    let mut matches = cursor.matches(&queries.string_lit, root, bytes);
    while let Some(m) = matches.next() {
        if let Some(cap) = m.captures().first() {
            let text = slice(src, cap.node);
            if let Some(inner) = text.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
                && let Some(bin) = inner.strip_prefix("CARGO_BIN_EXE_")
                && !bin.is_empty()
            {
                rust_items.push(RustItem {
                    kind: RustItemKind::BinExe,
                    inline: rust_inline_ancestry(cap.node, src),
                    text: bin.to_string(),
                    line: lines.line_of(cap.node.start_byte()),
                });
            }
        }
    }

    let mut matches = cursor.matches(&queries.attr_item, root, bytes);
    while let Some(m) = matches.next() {
        if let Some(cap) = m.captures().first()
            && rust_attr_is_test(cap.node, src)
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use anyhow::{Result, bail};

    use crate::{
        facts::{Extracted, RustInlineMod, RustItem, RustItemKind},
        lang::tags::{Configs, Worker, extract},
        repo::Lang,
    };

    fn symbols(x: &Extracted) -> Vec<String> {
        x.symbols
            .iter()
            .map(|s| format!("{} {} {}", s.name, s.kind, s.exported))
            .collect()
    }

    fn rust_item(kind: RustItemKind, inline: &[&str], text: &str, line: u32) -> RustItem {
        RustItem {
            kind,
            inline: inline
                .iter()
                .map(|s| RustInlineMod {
                    name: (*s).to_string(),
                    path: None,
                })
                .collect(),
            text: text.to_string(),
            line,
        }
    }

    #[test]
    fn rust_methods_visibility_mods_uses_and_tests() -> Result<()> {
        let x = extract(
            Lang::Rust,
            Path::new("src/lib.rs"),
            "pub type Id = usize;\nmod util;\nmod inline { pub fn x() {} mod nested; use super::util; }\nuse crate::{a, b::{c, d as e}, self};\nuse super::*;\npub(crate) struct S;\npub struct T {\n    pub count: usize,\n    secret: bool,\n}\nimpl T {\n    pub fn open(\n        a: usize,\n        b: usize,\n    ) -> Self { T { count: a + b, secret: false } }\n    fn close(&self) {}\n}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn it_works() { let _ = crate::util::run(); }\n}\n",
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        let syms = symbols(&x);
        for want in [
            "Id type true",
            "S struct false",
            "T struct true",
            "open method true",
            "close method false",
        ] {
            if !syms.iter().any(|s| s == want) {
                bail!("missing {want}: {syms:?}");
            }
        }
        if !x.has_tests {
            bail!("expected has_tests = true");
        }
        let items = &x.rust_items;
        for expected in [
            rust_item(RustItemKind::Mod, &[], "util", 2),
            rust_item(RustItemKind::Mod, &["inline"], "nested", 3),
            rust_item(RustItemKind::Use, &["inline"], "super::util", 3),
            rust_item(RustItemKind::Use, &[], "crate::a", 4),
            rust_item(RustItemKind::Use, &[], "crate::b::c", 4),
            rust_item(RustItemKind::Use, &[], "crate::b::d", 4),
            rust_item(RustItemKind::Use, &[], "crate", 4),
            rust_item(RustItemKind::Use, &[], "super::*", 5),
            rust_item(RustItemKind::Path, &["tests"], "crate::util::run", 21),
        ] {
            if !items.contains(&expected) {
                bail!("missing rust item {expected:?} in {items:?}");
            }
        }
        let skel = x.skeleton.as_deref().unwrap_or_default();
        if !skel.contains("pub type Id = usize;") || skel.contains("it_works") {
            bail!("unexpected skeleton: {skel}");
        }
        Ok(())
    }

    #[test]
    fn rust_test_attributes_are_read_from_the_attribute_tree() -> Result<()> {
        for (src, want) in [
            ("#[cfg(test)]\nmod tests {}\n", true),
            ("#[cfg(all(test, unix))]\nmod tests {}\n", true),
            ("#[cfg(any(test, feature = \"x\"))]\nmod maybe {}\n", false),
            ("#[cfg(not(test))]\nmod prod {}\n", false),
            ("#[cfg(feature = \"test\")]\nmod feature {}\n", false),
            ("#[tokio::test]\nasync fn t() {}\n", true),
            (
                "#[tokio::test(flavor = \"multi_thread\")]\nasync fn t() {}\n",
                true,
            ),
        ] {
            if extract(
                Lang::Rust,
                Path::new("src/lib.rs"),
                src,
                &Configs::new()?,
                &mut Worker::default(),
            )?
            .has_tests
                != want
            {
                bail!("has_tests of {src:?} must be {want}");
            }
        }
        Ok(())
    }

    #[test]
    fn rust_file_macros_and_path_attributes_become_items() -> Result<()> {
        let x = extract(
            Lang::Rust,
            Path::new("src/a/b.rs"),
            "#[path = \"foo.rs\"]\nmod c;\nmod inline {\n    #[path = \"other.rs\"]\n    mod inner;\n}\n#[path = \"thread_files\"]\nmod thread {\n    #[path = \"tls.rs\"]\n    mod local_data;\n    mod plain_child;\n}\nmod inner_attr_mod {\n    #![path = \"inner_dir\"]\n    mod leaf;\n}\nfn f() {\n    include!(\"gen.rs\");\n    sqlx::query_file_unchecked!(\"q/a.sql\");\n    sqlx::query_file_as_unchecked!(Row, \"q/b.sql\");\n    other::query_file!(\"q/c.sql\");\n}\n",
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        let thread_inline = vec![RustInlineMod {
            name: "thread".to_string(),
            path: Some("thread_files".to_string()),
        }];
        let inner_attr_inline = vec![RustInlineMod {
            name: "inner_attr_mod".to_string(),
            path: Some("inner_dir".to_string()),
        }];
        for expected in [
            rust_item(RustItemKind::ModPath, &[], "foo.rs", 2),
            rust_item(RustItemKind::Mod, &[], "c", 2),
            rust_item(RustItemKind::ModPath, &["inline"], "other.rs", 5),
            RustItem {
                kind: RustItemKind::ModPath,
                inline: thread_inline.clone(),
                text: "tls.rs".to_string(),
                line: 10,
            },
            RustItem {
                kind: RustItemKind::Mod,
                inline: thread_inline.clone(),
                text: "local_data".to_string(),
                line: 10,
            },
            RustItem {
                kind: RustItemKind::Mod,
                inline: thread_inline,
                text: "plain_child".to_string(),
                line: 11,
            },
            RustItem {
                kind: RustItemKind::Mod,
                inline: inner_attr_inline,
                text: "leaf".to_string(),
                line: 15,
            },
            rust_item(RustItemKind::Include, &[], "gen.rs", 18),
            rust_item(RustItemKind::ManifestInclude, &[], "q/a.sql", 19),
            rust_item(RustItemKind::ManifestInclude, &[], "q/b.sql", 20),
        ] {
            if !x.rust_items.contains(&expected) {
                bail!("missing {expected:?} in {:?}", x.rust_items);
            }
        }
        if x.rust_items.iter().any(|i| i.text == "q/c.sql") {
            bail!(
                "`other::query_file!` is not sqlx's macro: {:?}",
                x.rust_items
            );
        }
        Ok(())
    }

    #[test]
    fn rust_inline_mod_free_functions_are_functions_not_methods() -> Result<()> {
        let src = "\
pub fn top() {}
pub mod inner {
    pub fn helper() {}
    pub struct S;
    impl S {
        pub fn on_impl(&self) {}
    }
    pub trait T {
        fn on_trait(&self) {}
    }
}
";
        let x = extract(
            Lang::Rust,
            Path::new("src/lib.rs"),
            src,
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        let syms = symbols(&x);
        for want in [
            "top function true",
            "inner module true",
            "helper function true",
            "on_impl method true",
            "on_trait method false",
        ] {
            if !syms.iter().any(|s| s == want) {
                bail!("missing {want} in {syms:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn rust_macro_export_is_marked_exported() -> Result<()> {
        let src = "\
#[macro_export]
macro_rules! exported_mac {
    () => {};
}

macro_rules! private_mac {
    () => {};
}
";
        let x = extract(
            Lang::Rust,
            Path::new("src/lib.rs"),
            src,
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        let syms = symbols(&x);
        for want in ["exported_mac macro true", "private_mac macro false"] {
            if !syms.iter().any(|s| s == want) {
                bail!("missing {want} in {syms:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn rust_path_attr_and_cfg_test_skip_intervening_comments() -> Result<()> {
        let src = "\
#[path = \"custom/target.rs\"]
// intervening line comment
/* intervening block comment */
mod custom_mod;

#[cfg(test)]
// intervening test comment
mod tests {
    pub fn should_not_leak(value: i64) -> i64 { value * 3 + value / 2 + 17 }
}

pub fn live_fn() {}
";
        let x = extract(
            Lang::Rust,
            Path::new("src/lib.rs"),
            src,
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        let has_path = x
            .rust_items
            .iter()
            .any(|item| item.kind == RustItemKind::ModPath && item.text == "custom/target.rs");
        if !has_path {
            bail!(
                "rust_path_attr failed across intervening comments: {:?}",
                x.rust_items
            );
        }
        let test_symbol = x
            .symbols
            .iter()
            .find(|symbol| symbol.name == "should_not_leak")
            .ok_or_else(|| anyhow::anyhow!("inline test symbol was not indexed"))?;
        if !test_symbol.exported || !test_symbol.test_only || test_symbol.body_hash.is_empty() {
            bail!(
                "inline test symbol lost metadata: exported={}, test_only={}, hash={}",
                test_symbol.exported,
                test_symbol.test_only,
                test_symbol.body_hash
            );
        }
        let skel = x.skeleton.as_deref().unwrap_or_default();
        if skel.contains("should_not_leak") || !skel.contains("pub fn live_fn()") {
            bail!("cfg(test) mod leaked into skeleton across intervening comment: {skel:?}");
        }
        Ok(())
    }
}
