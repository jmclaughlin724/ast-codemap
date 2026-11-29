//! Rust, Python, and Go extraction with tree-sitter-tags and each grammar's bundled `TAGS_QUERY`
//! (the code-navigation captures GitHub uses: `@definition.function`, `@definition.method`, ...).
//!
//! Export rules follow each language's definition: Rust `pub` (not `pub(...)`), Python names without
//! a leading underscore (PEP 8), Go identifiers whose first character is upper case (Go spec).

use anyhow::{Context, Result};
use tree_sitter::{Node, Parser, Query, QueryCursor, StreamingIterator};
use tree_sitter_tags::{TagsConfiguration, TagsContext};

use crate::{
    inventory::{Extracted, Lines, RustItem, RustItemKind, Symbol},
    repo::Lang,
};

/// Shared, read-only query configurations (one per process).
pub struct Configs {
    rust: TagsConfiguration,
    python: TagsConfiguration,
    go: TagsConfiguration,
    rust_use: Query,
}

impl Configs {
    pub fn new() -> Result<Configs> {
        let rust = tree_sitter_rust::LANGUAGE.into();
        Ok(Configs {
            rust: TagsConfiguration::new(
                tree_sitter_rust::LANGUAGE.into(),
                tree_sitter_rust::TAGS_QUERY,
                "",
            )
            .context("rust tags query")?,
            python: TagsConfiguration::new(
                tree_sitter_python::LANGUAGE.into(),
                tree_sitter_python::TAGS_QUERY,
                "",
            )
            .context("python tags query")?,
            go: TagsConfiguration::new(
                tree_sitter_go::LANGUAGE.into(),
                tree_sitter_go::TAGS_QUERY,
                "",
            )
            .context("go tags query")?,
            rust_use: Query::new(&rust, "(use_declaration argument: (_) @path)")
                .context("rust use query")?,
        })
    }
}

/// Per-thread parser state.
pub struct Worker {
    tags: TagsContext,
    parser: Parser,
}

impl Worker {
    pub fn new() -> Worker {
        Worker {
            tags: TagsContext::new(),
            parser: Parser::new(),
        }
    }
}

impl Default for Worker {
    fn default() -> Self {
        Worker::new()
    }
}

pub fn extract(lang: Lang, src: &str, configs: &Configs, worker: &mut Worker) -> Result<Extracted> {
    let config = match lang {
        Lang::Rust => &configs.rust,
        Lang::Python => &configs.python,
        Lang::Go => &configs.go,
        Lang::TypeScript | Lang::JavaScript => anyhow::bail!("{lang} is extracted by oxc"),
    };
    let lines = Lines::new(src);
    let bytes = src.as_bytes();
    let (tags, _has_error) = worker.tags.generate_tags(config, bytes, None)?;
    let mut symbols = Vec::new();
    let mut rust_items = Vec::new();
    for tag in tags {
        let tag = tag?;
        if !tag.is_definition {
            continue;
        }
        let Some(name) = src.get(tag.name_range.clone()) else {
            continue;
        };
        let node_text = src.get(tag.range.clone()).unwrap_or_default();
        let kind = config.syntax_type_name(tag.syntax_type_id);
        let line = lines.line_of(tag.name_range.start);
        if lang == Lang::Rust && kind == "module" && node_text.trim_end().ends_with(';') {
            rust_items.push(RustItem {
                kind: RustItemKind::Mod,
                text: name.to_string(),
                line,
            });
        }
        let exported = match lang {
            Lang::Rust => node_text
                .strip_prefix("pub")
                .is_some_and(|rest| !rest.starts_with('(')),
            Lang::Python => !name.starts_with('_'),
            Lang::Go => name.chars().next().is_some_and(char::is_uppercase),
            Lang::TypeScript | Lang::JavaScript => false,
        };
        symbols.push(Symbol {
            name: name.to_string(),
            kind: kind.to_string(),
            line,
            end_line: lines.line_of(tag.range.end.saturating_sub(1).max(tag.range.start)),
            exported,
            signature: src
                .get(tag.line_range.clone())
                .unwrap_or_default()
                .trim()
                .to_string(),
        });
    }
    if lang == Lang::Rust {
        rust_items.extend(rust_uses(src, configs, worker, &lines)?);
    }
    Ok(Extracted {
        parsed: true,
        symbols,
        imports: Vec::new(),
        skeleton: None,
        rust_items,
    })
}

/// Every path a Rust `use` declaration names, with groups expanded:
/// `use crate::a::{b, c::d as e, self};` gives `crate::a::b`, `crate::a::c::d`, and `crate::a`.
fn rust_uses(
    src: &str,
    configs: &Configs,
    worker: &mut Worker,
    lines: &Lines,
) -> Result<Vec<RustItem>> {
    worker.parser.set_language(&configs.rust.language)?;
    let tree = worker
        .parser
        .parse(src, None)
        .context("parsing Rust use declarations")?;
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&configs.rust_use, tree.root_node(), src.as_bytes());
    let mut out = Vec::new();
    while let Some(m) = matches.next() {
        for capture in m.captures() {
            let mut paths = Vec::new();
            expand(capture.node, src, &[], &mut paths);
            let line = lines.line_of(capture.node.start_byte());
            out.extend(
                paths
                    .into_iter()
                    .filter(|p| !p.is_empty())
                    .map(|p| RustItem {
                        kind: RustItemKind::Use,
                        text: p.join("::"),
                        line,
                    }),
            );
        }
    }
    Ok(out)
}

fn segments(node: Node<'_>, src: &str) -> Vec<String> {
    let text: String = src
        .get(node.byte_range())
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    text.split("::")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn expand(node: Node<'_>, src: &str, prefix: &[String], out: &mut Vec<Vec<String>>) {
    let joined = |extra: Vec<String>| {
        let mut p = prefix.to_vec();
        // `a::{self}` names `a` itself.
        p.extend(
            extra
                .into_iter()
                .filter(|s| s != "self" || prefix.is_empty()),
        );
        p
    };
    match node.kind() {
        "scoped_identifier" | "identifier" | "self" | "crate" | "super" => {
            out.push(joined(segments(node, src)))
        }
        "use_as_clause" => {
            if let Some(path) = node.child_by_field_name("path") {
                expand(path, src, prefix, out);
            }
        }
        "use_wildcard" => {
            if let Some(path) = node.named_child(0) {
                expand(path, src, prefix, out);
            } else {
                out.push(prefix.to_vec());
            }
        }
        "use_list" => {
            let mut walker = node.walk();
            for child in node.named_children(&mut walker) {
                expand(child, src, prefix, out);
            }
        }
        "scoped_use_list" => {
            let next = node
                .child_by_field_name("path")
                .map(|p| joined(segments(p, src)))
                .unwrap_or_else(|| prefix.to_vec());
            if let Some(list) = node.child_by_field_name("list") {
                expand(list, src, &next, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(lang: Lang, src: &str) -> Extracted {
        extract(lang, src, &Configs::new().unwrap(), &mut Worker::new()).unwrap()
    }

    #[test]
    fn rust_methods_visibility_mods_and_uses() {
        let x = run(
            Lang::Rust,
            "mod util;\nmod inline { pub fn x() {} }\nuse crate::{a, b::{c, d as e}, self};\nuse super::*;\npub(crate) struct S;\npub struct T;\nimpl T {\n    pub fn open() -> Self { T }\n    fn close(&self) {}\n}\n",
        );
        let syms: Vec<(&str, &str, bool)> = x
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str(), s.exported))
            .collect();
        assert!(syms.contains(&("S", "class", false)), "{syms:?}");
        assert!(syms.contains(&("T", "class", true)), "{syms:?}");
        assert!(syms.contains(&("open", "method", true)), "{syms:?}");
        assert!(syms.contains(&("close", "method", false)), "{syms:?}");
        let items: Vec<(RustItemKind, &str)> = x
            .rust_items
            .iter()
            .map(|i| (i.kind, i.text.as_str()))
            .collect();
        assert!(items.contains(&(RustItemKind::Mod, "util")), "{items:?}");
        assert!(!items.contains(&(RustItemKind::Mod, "inline")), "{items:?}");
        for p in ["crate::a", "crate::b::c", "crate::b::d", "crate", "super"] {
            assert!(
                items.contains(&(RustItemKind::Use, p)),
                "missing {p}: {items:?}"
            );
        }
        let open = x.symbols.iter().find(|s| s.name == "open").unwrap();
        assert_eq!(open.signature, "pub fn open() -> Self { T }");
        assert_eq!(open.line, 8);
    }

    #[test]
    fn python_and_go_export_rules() {
        let py = run(
            Lang::Python,
            "def public():\n    pass\n\ndef _private():\n    pass\n\nclass Model:\n    def save(self):\n        pass\n",
        );
        let exported: Vec<(&str, bool)> = py
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.exported))
            .collect();
        assert_eq!(
            exported,
            vec![
                ("public", true),
                ("_private", false),
                ("Model", true),
                ("save", true)
            ]
        );
        let go = run(
            Lang::Go,
            "package p\n\nfunc Exported() {}\nfunc internal() {}\n",
        );
        let exported: Vec<(&str, bool)> = go
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.exported))
            .collect();
        assert_eq!(exported, vec![("Exported", true), ("internal", false)]);
    }
}
