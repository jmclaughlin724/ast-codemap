mod go;
mod python;
mod rust;
mod rust_use;

use std::{collections::HashMap, path::Path};

use anyhow::{Context, Result};
use tree_sitter::{Language, Node, Parser, Query, QueryCursor, StreamingIterator};

use self::{
    go::{GoQueries, extract_go_queries, go_node_kind},
    python::{PythonQueries, extract_python_queries, is_direct_py_class_body},
    rust::{
        RustQueries, extract_rust_queries, rust_is_public, rust_macro_is_exported, rust_node_kind,
        rust_test_only,
    },
};
use crate::{
    facts::{
        BodySyntax, Extracted, ImportBinding, Indirection, IndirectionKind, Lines, ParseError,
        Symbol, SymbolKind,
    },
    repo::Lang,
};

#[derive(Default)]
pub(super) struct ImportFacts {
    pub(super) indirections: Vec<Indirection>,
    pub(super) bindings: Vec<ImportBinding>,
}

struct CompiledTagsQuery {
    query: Query,
    name_idx: u32,
    def_kinds: Vec<Option<String>>,
}

impl CompiledTagsQuery {
    fn new(lang: &Language, source: &str) -> Result<CompiledTagsQuery> {
        let mut query = Query::new(lang, source)?;
        let capture_names: Vec<String> = query
            .capture_names()
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        let mut def_kinds = Vec::with_capacity(capture_names.len());
        let mut name_idx = None;
        for (idx, name) in capture_names.iter().enumerate() {
            if name == "name" {
                name_idx = Some(u32::try_from(idx)?);
                def_kinds.push(None);
            } else if let Some(kind) = name.strip_prefix("definition.") {
                def_kinds.push(Some(kind.to_string()));
            } else {
                query.disable_capture(name);
                def_kinds.push(None);
            }
        }
        let name_idx = name_idx.context("TAGS_QUERY is missing @name capture")?;
        Ok(CompiledTagsQuery {
            query,
            name_idx,
            def_kinds,
        })
    }
}

pub struct Configs {
    rust_lang: Language,
    python_lang: Language,
    go_lang: Language,
    rust_tags: CompiledTagsQuery,
    python_tags: CompiledTagsQuery,
    go_tags: CompiledTagsQuery,
    rust_queries: RustQueries,
    python_queries: PythonQueries,
    go_queries: GoQueries,
}

impl Configs {
    pub fn new() -> Result<Configs> {
        let rust_lang: Language = tree_sitter_rust::LANGUAGE.into();
        let python_lang: Language = tree_sitter_python::LANGUAGE.into();
        let go_lang: Language = tree_sitter_go::LANGUAGE.into();
        let rust_tags = CompiledTagsQuery::new(&rust_lang, tree_sitter_rust::TAGS_QUERY)?;
        let python_tags = CompiledTagsQuery::new(&python_lang, tree_sitter_python::TAGS_QUERY)?;
        let go_tags = CompiledTagsQuery::new(&go_lang, tree_sitter_go::TAGS_QUERY)?;
        let rust_queries = RustQueries::new(&rust_lang)?;
        let python_queries = PythonQueries::new(&python_lang)?;
        let go_queries = GoQueries::new(&go_lang)?;

        Ok(Configs {
            rust_lang,
            python_lang,
            go_lang,
            rust_tags,
            python_tags,
            go_tags,
            rust_queries,
            python_queries,
            go_queries,
        })
    }
}

pub struct Worker {
    parser: Parser,
    cursor: QueryCursor,
}

impl Default for Worker {
    fn default() -> Worker {
        Worker {
            parser: Parser::new(),
            cursor: QueryCursor::new(),
        }
    }
}

pub(super) fn slice<'a>(src: &'a str, node: Node<'_>) -> &'a str {
    src.get(node.byte_range()).unwrap_or_default()
}

fn is_direct_declaration_member(lang: Lang, node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return true;
    };
    match lang {
        Lang::Rust => {
            if parent.kind() == "source_file" {
                true
            } else if parent.kind() == "declaration_list" {
                parent.parent().is_some_and(|gp| {
                    matches!(gp.kind(), "impl_item" | "trait_item")
                        && gp.parent().is_some_and(|ggp| ggp.kind() == "source_file")
                })
            } else {
                false
            }
        }
        Lang::Python => {
            if parent.kind() == "module" {
                true
            } else if parent.kind() == "decorated_definition" {
                parent
                    .parent()
                    .is_some_and(|gp| gp.kind() == "module" || is_direct_py_class_body(gp))
            } else {
                is_direct_py_class_body(parent)
            }
        }
        Lang::Go => {
            parent.kind() == "source_file"
                || (parent.kind() == "type_declaration"
                    && parent.parent().is_some_and(|gp| gp.kind() == "source_file"))
        }
        Lang::TypeScript | Lang::JavaScript => false,
    }
}

fn collect_body_syntax(lang: Lang, root: Node<'_>) -> BodySyntax {
    let mut comments = Vec::new();
    let mut literals = Vec::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        let kind = node.kind();
        let is_comment = match lang {
            Lang::Rust => matches!(kind, "line_comment" | "block_comment"),
            Lang::Python | Lang::Go => kind == "comment",
            Lang::TypeScript | Lang::JavaScript => false,
        };
        if is_comment {
            comments.push(node.byte_range());
            continue;
        }
        let is_literal = match lang {
            Lang::Rust => matches!(
                kind,
                "string_literal" | "raw_string_literal" | "char_literal"
            ),
            Lang::Python => kind == "string",
            Lang::Go => matches!(
                kind,
                "raw_string_literal" | "interpreted_string_literal" | "rune_literal"
            ),
            Lang::TypeScript | Lang::JavaScript => false,
        };
        if is_literal {
            literals.push(node.byte_range());
        }
        let mut cursor = node.walk();
        pending.extend(node.children(&mut cursor));
    }
    BodySyntax::new(comments, literals)
}

pub fn extract(
    lang: Lang,
    abs: &Path,
    src: &str,
    configs: &Configs,
    worker: &mut Worker,
) -> Result<Extracted> {
    let (language, tags_cfg) = match lang {
        Lang::Rust => (&configs.rust_lang, &configs.rust_tags),
        Lang::Python => (&configs.python_lang, &configs.python_tags),
        Lang::Go => (&configs.go_lang, &configs.go_tags),
        Lang::TypeScript | Lang::JavaScript => {
            anyhow::bail!("{lang} is not extracted by tree-sitter")
        }
    };

    worker.parser.set_language(language)?;
    let Some(tree) = worker.parser.parse(src, None) else {
        return Ok(Extracted::unparsed("syntax error"));
    };
    let lines = Lines::new(src);
    let root = tree.root_node();
    let body_syntax = collect_body_syntax(lang, root);

    let mut public_functions = Vec::new();
    let mut by_name_span: HashMap<(usize, usize), (SymbolKind, Symbol, bool)> = HashMap::new();
    {
        let mut matches = worker.cursor.matches(&tags_cfg.query, root, src.as_bytes());
        while let Some(m) = matches.next() {
            let mut name_node = None;
            let mut def_capture: Option<(Node<'_>, &str)> = None;
            for capture in m.captures() {
                if capture.index == tags_cfg.name_idx {
                    name_node = Some(capture.node);
                } else if let Some(Some(raw_kind)) =
                    tags_cfg.def_kinds.get(usize::try_from(capture.index)?)
                {
                    def_capture = Some((capture.node, raw_kind.as_str()));
                }
            }
            let (Some(name_node), Some((def_node, raw_kind))) = (name_node, def_capture) else {
                continue;
            };
            let range = def_node.byte_range();
            let name_range = name_node.byte_range();
            let Some(name) = src.get(name_range.clone()) else {
                continue;
            };
            let node = root
                .descendant_for_byte_range(range.start, range.end)
                .unwrap_or(def_node);
            let tagged = || {
                raw_kind.parse::<SymbolKind>().with_context(|| {
                    format!(
                        "the {lang} tags.scm capture definition.{raw_kind} names no symbol kind"
                    )
                })
            };
            let kind = match lang {
                Lang::Rust => rust_node_kind(node).map_or_else(tagged, Ok)?,
                Lang::Python => {
                    if raw_kind == "function"
                        && (node.parent().is_some_and(is_direct_py_class_body)
                            || node.parent().is_some_and(|p| {
                                p.kind() == "decorated_definition"
                                    && p.parent().is_some_and(is_direct_py_class_body)
                            }))
                    {
                        SymbolKind::Method
                    } else {
                        tagged()?
                    }
                }
                Lang::Go => go_node_kind(node).map_or_else(tagged, Ok)?,
                Lang::TypeScript | Lang::JavaScript => tagged()?,
            };
            let exported = match lang {
                Lang::Rust => {
                    if node.kind() == "macro_definition" {
                        rust_macro_is_exported(node, src)
                    } else if kind == SymbolKind::Method {
                        let trait_impl = node.parent().and_then(|p| p.parent()).is_some_and(|gp| {
                            gp.kind() == "impl_item" && gp.child_by_field_name("trait").is_some()
                        });
                        trait_impl || rust_is_public(node, src)
                    } else {
                        rust_is_public(node, src)
                    }
                }
                Lang::Python => !name.starts_with('_'),
                Lang::Go => name.chars().next().is_some_and(char::is_uppercase),
                Lang::TypeScript | Lang::JavaScript => false,
            };
            let signature = lines.text(src, name_range.start).trim().to_string();
            let test_only = lang == Lang::Rust && rust_test_only(node, src);
            let sym = Symbol {
                name: name.to_string(),
                kind,
                line: lines.line_of(name_range.start),
                end_line: lines.line_of(range.end.saturating_sub(1).max(name_range.start)),
                exported,
                test_only,
                signature,
                body_hash: body_syntax.normalized_body_hash(
                    src,
                    range.clone(),
                    name_range.clone(),
                    kind,
                ),
            };
            let include_in_skel = is_direct_declaration_member(lang, node) && !test_only;
            if lang == Lang::Rust
                && include_in_skel
                && kind == SymbolKind::Function
                && exported
                && let Some(visibility) = node.named_child(0)
                && visibility.kind() == "visibility_modifier"
            {
                let private_body = body_syntax.normalized_body_hash(
                    src,
                    visibility.end_byte()..range.end,
                    name_range.clone(),
                    kind,
                );
                if !private_body.is_empty() {
                    public_functions.push((name.to_string(), sym.line, private_body));
                }
            }
            let key = (name_range.start, name_range.end);
            let replace = match by_name_span.get(&key) {
                None => true,
                Some((existing_kind, _, _)) => {
                    *existing_kind == SymbolKind::Function && kind == SymbolKind::Method
                }
            };
            if replace {
                by_name_span.insert(key, (kind, sym, include_in_skel));
            }
        }
    }

    let mut entries: Vec<(Symbol, bool)> = by_name_span
        .into_values()
        .map(|(_, sym, skel)| (sym, skel))
        .collect();
    entries.sort_by(|a, b| {
        a.0.line
            .cmp(&b.0.line)
            .then_with(|| a.0.name.cmp(&b.0.name))
    });

    let mut exported_skel = Vec::new();
    let mut fallback_skel = Vec::new();
    let mut symbols = Vec::with_capacity(entries.len());
    for (sym, include_in_skel) in entries {
        if include_in_skel && !sym.signature.is_empty() {
            if sym.exported {
                exported_skel.push(sym.signature.clone());
            } else {
                fallback_skel.push(sym.signature.clone());
            }
        }
        symbols.push(sym);
    }

    let mut rust_items = Vec::new();
    let mut python_items = Vec::new();
    let mut go_items = Vec::new();
    let mut facts = ImportFacts::default();
    let mut has_tests = false;
    let mut go_is_main = false;

    match lang {
        Lang::Rust => {
            has_tests = extract_rust_queries(
                root,
                src,
                &lines,
                &configs.rust_queries,
                &mut worker.cursor,
                &mut rust_items,
                &mut facts,
            );
        }
        Lang::Python => {
            has_tests = extract_python_queries(
                root,
                src,
                &lines,
                &configs.python_queries,
                &mut worker.cursor,
                &mut python_items,
                &mut facts.bindings,
            );
            for item in &python_items {
                if item.names.iter().any(|name| name == "*") {
                    facts.indirections.push(Indirection {
                        kind: IndirectionKind::GlobImport,
                        name: "*".to_string(),
                        specifier: format!(
                            "{}{}",
                            ".".repeat(usize::try_from(item.level)?),
                            item.module
                        ),
                        line: item.line,
                    });
                }
            }
        }
        Lang::Go => {
            go_is_main = extract_go_queries(
                root,
                src,
                &lines,
                &configs.go_queries,
                &mut worker.cursor,
                &mut go_items,
                &mut facts.indirections,
            );
            has_tests = abs
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with("_test.go"));
        }
        Lang::TypeScript | Lang::JavaScript => {}
    }

    if root.has_error()
        && symbols.is_empty()
        && rust_items.is_empty()
        && python_items.is_empty()
        && go_items.is_empty()
    {
        return Ok(Extracted::unparsed("syntax error"));
    }

    let skel_lines = if exported_skel.is_empty() {
        fallback_skel
    } else {
        exported_skel
    };
    let skeleton = (!skel_lines.is_empty()).then(|| skel_lines.join("\n"));

    Ok(Extracted {
        parsed: true,
        unparsed_reason: None,
        parse_errors: syntax_errors(root, &lines),
        bindings: if lang == Lang::Rust {
            crate::facts::Bindings::Rust { public_functions }
        } else {
            crate::facts::Bindings::SyntaxOnly
        },
        callable_variables: std::collections::BTreeSet::new(),
        has_tests,
        go_is_main,
        symbols,
        imports: Vec::new(),
        forwarders: Vec::new(),
        indirections: facts.indirections,
        import_bindings: facts.bindings,
        skeleton,
        rust_items,
        python_items,
        go_items,
    })
}

fn syntax_errors(root: Node<'_>, lines: &Lines) -> Vec<ParseError> {
    let mut out = Vec::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.is_error() {
            out.push(ParseError {
                line: lines.line_of(node.start_byte()),
                reason: "syntax error".to_string(),
            });
        } else if node.is_missing() {
            out.push(ParseError {
                line: lines.line_of(node.start_byte()),
                reason: format!("syntax error: missing {}", node.kind()),
            });
        } else if node.has_error() {
            let mut cursor = node.walk();
            pending.extend(node.children(&mut cursor));
        }
    }
    out.sort_by_key(|e| e.line);
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use anyhow::{Result, bail};

    use super::{Configs, Worker, extract};
    use crate::facts::Extracted;
    use crate::repo::Lang;

    fn assert_same_body_hash(x: &Extracted, first_name: &str, second_name: &str) -> Result<()> {
        let first = x
            .symbols
            .iter()
            .find(|symbol| symbol.name == first_name)
            .map(|symbol| symbol.body_hash.as_str())
            .unwrap_or_default();
        let second = x
            .symbols
            .iter()
            .find(|symbol| symbol.name == second_name)
            .map(|symbol| symbol.body_hash.as_str())
            .unwrap_or_default();
        if first.is_empty() || first != second {
            bail!("body normalization differs: first={first}, second={second}");
        }
        Ok(())
    }

    #[test]
    fn body_hashes_use_tree_sitter_comment_and_literal_nodes() -> Result<()> {
        let rust = extract(
            Lang::Rust,
            Path::new("src/lib.rs"),
            "pub fn first<'a>(value: &'a str) -> &'a str {\n let pattern = r#\"https?://example.com/a b\"#;\n /* outer /* nested */ outer */\n if value.len() > pattern.len() { value } else { \"a sufficiently long default\" }\n}\npub fn second<'a>(value: &'a str) -> &'a str {\n let pattern = r#\"https?://example.com/a b\"#;\n if value.len() > pattern.len() { value } else { \"a sufficiently long default\" }\n}\n",
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        assert_same_body_hash(&rust, "first", "second")?;

        let python = extract(
            Lang::Python,
            Path::new("src/a.py"),
            "def first(value):\n    pattern = \"\"\"https?://example.com/a # b\"\"\"\n    # first comment\n    return value if len(value) > len(pattern) else \"a sufficiently long default\"\ndef second(value):\n    pattern = \"\"\"https?://example.com/a # b\"\"\"\n    return value if len(value) > len(pattern) else \"a sufficiently long default\"\n",
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        assert_same_body_hash(&python, "first", "second")?;

        let go = extract(
            Lang::Go,
            Path::new("src/a.go"),
            "package sample\nfunc first(value string) string {\n pattern := `https://example.com/a\\b\\`\n // first comment\n if len(value) > len(pattern) { return value }\n return \"a sufficiently long default\"\n}\nfunc second(value string) string {\n pattern := `https://example.com/a\\b\\`\n if len(value) > len(pattern) { return value }\n return \"a sufficiently long default\"\n}\n",
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        assert_same_body_hash(&go, "first", "second")?;
        Ok(())
    }
}
