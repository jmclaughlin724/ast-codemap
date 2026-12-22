use std::{collections::HashMap, path::Path};

use anyhow::{Context, Result};
use tree_sitter::{Language, Node, Parser, Query, QueryCursor, StreamingIterator};
use tree_sitter_tags::{TagsConfiguration, TagsContext};

use crate::{
    inventory::{
        BodySyntax, Extracted, GoItem, ImportBinding, Indirection, IndirectionKind, Lines,
        ParseError, PythonItem, RustInlineMod, RustItem, RustItemKind, Symbol, SymbolKind,
    },
    repo::Lang,
};

#[derive(Default)]
struct ImportFacts {
    indirections: Vec<Indirection>,
    bindings: Vec<ImportBinding>,
}

struct RustQueries {
    mod_decl: Query,
    use_decl: Query,
    scoped_path: Query,
    macro_inv: Query,
    string_lit: Query,
    attr_item: Query,
    extern_crate: Query,
}

struct PythonQueries {
    import_stmt: Query,
    import_from: Query,
    test_fn: Query,
}

struct GoQueries {
    import_spec: Query,
    embed_comment: Query,
    package_clause: Query,
}

pub struct Configs {
    rust_lang: Language,
    python_lang: Language,
    go_lang: Language,
    rust_tags: TagsConfiguration,
    python_tags: TagsConfiguration,
    go_tags: TagsConfiguration,
    rust_queries: RustQueries,
    python_queries: PythonQueries,
    go_queries: GoQueries,
}

impl Configs {
    pub fn new() -> Result<Configs> {
        let rust_lang: Language = tree_sitter_rust::LANGUAGE.into();
        let python_lang: Language = tree_sitter_python::LANGUAGE.into();
        let go_lang: Language = tree_sitter_go::LANGUAGE.into();
        let rust_tags =
            TagsConfiguration::new(rust_lang.clone(), tree_sitter_rust::TAGS_QUERY, "")?;
        let python_tags =
            TagsConfiguration::new(python_lang.clone(), tree_sitter_python::TAGS_QUERY, "")?;
        let go_tags = TagsConfiguration::new(go_lang.clone(), tree_sitter_go::TAGS_QUERY, "")?;

        let rust_queries = RustQueries {
            mod_decl: Query::new(
                &rust_lang,
                "(mod_item name: (identifier) @name !body) @item",
            )?,
            use_decl: Query::new(&rust_lang, "(use_declaration argument: (_) @arg)")?,
            scoped_path: Query::new(
                &rust_lang,
                "[(scoped_identifier) (scoped_type_identifier)] @path",
            )?,
            macro_inv: Query::new(
                &rust_lang,
                "(macro_invocation macro: (_) @mac (token_tree) @tt) @inv",
            )?,
            string_lit: Query::new(&rust_lang, "(string_literal) @str")?,
            attr_item: Query::new(&rust_lang, "(attribute_item) @attr")?,
            extern_crate: Query::new(
                &rust_lang,
                "(extern_crate_declaration name: (identifier) @name) @decl",
            )?,
        };
        let python_queries = PythonQueries {
            import_stmt: Query::new(&python_lang, "(import_statement) @imp")?,
            import_from: Query::new(&python_lang, "(import_from_statement) @from")?,
            test_fn: Query::new(
                &python_lang,
                "(function_definition name: (identifier) @name)",
            )?,
        };
        let go_queries = GoQueries {
            import_spec: Query::new(&go_lang, "(import_spec path: (_) @path)")?,
            embed_comment: Query::new(&go_lang, "(comment) @comment")?,
            package_clause: Query::new(&go_lang, "(package_clause (package_identifier) @pkg)")?,
        };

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
    tags_ctx: TagsContext,
}

impl Default for Worker {
    fn default() -> Worker {
        Worker {
            parser: Parser::new(),
            cursor: QueryCursor::new(),
            tags_ctx: TagsContext::new(),
        }
    }
}

fn slice<'a>(src: &'a str, node: Node<'_>) -> &'a str {
    src.get(node.byte_range()).unwrap_or_default()
}

fn rust_is_public(node: Node<'_>, src: &str) -> bool {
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

fn rust_attribute<'t, 's>(attr_item: Node<'t>, src: &'s str) -> Option<(Node<'t>, &'s str)> {
    let attr = attr_item
        .named_child(0)
        .filter(|n| n.kind() == "attribute")?;
    let path = attr.named_child(0)?;
    let name = match path.kind() {
        "identifier" => slice(src, path),
        "scoped_identifier" => slice(src, path.child_by_field_name("name")?),
        _ => return None,
    };
    Some((attr, name))
}

fn rust_attr_is_test(attr_item: Node<'_>, src: &str) -> bool {
    let Some((attr, name)) = rust_attribute(attr_item, src) else {
        return false;
    };
    match name {
        "test" => true,
        "cfg" => attr.child_by_field_name("arguments").is_some_and(|args| {
            match cfg_predicates(args).as_slice() {
                [predicate] => cfg_requires_test(predicate, src),
                _ => false,
            }
        }),
        _ => false,
    }
}

fn cfg_predicates(tree: Node<'_>) -> Vec<Vec<Node<'_>>> {
    let mut cursor = tree.walk();
    let mut predicates: Vec<Vec<Node<'_>>> = vec![Vec::new()];
    for token in tree.children(&mut cursor) {
        match token.kind() {
            "(" | ")" => {}
            "," => predicates.push(Vec::new()),
            _ => {
                if let Some(last) = predicates.last_mut() {
                    last.push(token);
                }
            }
        }
    }
    predicates.retain(|p| !p.is_empty());
    predicates
}

fn cfg_requires_test(predicate: &[Node<'_>], src: &str) -> bool {
    match predicate {
        [name] => slice(src, *name) == "test",
        [name, args] if args.kind() == "token_tree" => {
            let parts = cfg_predicates(*args);
            match slice(src, *name) {
                "all" => parts.iter().any(|p| cfg_requires_test(p, src)),
                "any" => !parts.is_empty() && parts.iter().all(|p| cfg_requires_test(p, src)),
                _ => false,
            }
        }
        _ => false,
    }
}

fn rust_path_attr(item: Node<'_>, src: &str) -> Option<String> {
    let mut prev = item.prev_named_sibling();
    while let Some(sib) = prev {
        match sib.kind() {
            "attribute_item" => {
                if let Some((attr, "path")) = rust_attribute(sib, src)
                    && let Some(value) = attr.child_by_field_name("value")
                {
                    return rust_unquote_string(slice(src, value));
                }
            }
            "line_comment" | "block_comment" => {}
            _ => return None,
        }
        prev = sib.prev_named_sibling();
    }
    None
}

fn rust_inline_path_attr(mod_item: Node<'_>, src: &str) -> Option<String> {
    if let Some(outer) = rust_path_attr(mod_item, src) {
        return Some(outer);
    }
    let body = mod_item.child_by_field_name("body")?;
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        match child.kind() {
            "inner_attribute_item" => {
                if let Some((attr, "path")) = rust_attribute(child, src)
                    && let Some(value) = attr.child_by_field_name("value")
                {
                    return rust_unquote_string(slice(src, value));
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
    }
    None
}

fn rust_inline_ancestry(mut node: Node<'_>, src: &str) -> Vec<RustInlineMod> {
    let mut mods = Vec::new();
    while let Some(parent) = node.parent() {
        if parent.kind() == "mod_item"
            && parent.child_by_field_name("body").is_some()
            && let Some(name) = parent.child_by_field_name("name")
        {
            mods.push(RustInlineMod {
                name: slice(src, name).to_string(),
                path: rust_inline_path_attr(parent, src),
            });
        }
        node = parent;
    }
    mods.reverse();
    mods
}

fn rust_test_only(mut node: Node<'_>, src: &str) -> bool {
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

fn rust_macro_is_exported(node: Node<'_>, src: &str) -> bool {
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

fn rust_node_kind(node: Node<'_>) -> Option<SymbolKind> {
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

fn go_node_kind(node: Node<'_>) -> Option<SymbolKind> {
    if node.kind() != "type_spec" {
        return None;
    }
    let ty = node.child_by_field_name("type")?;
    Some(match ty.kind() {
        "struct_type" => SymbolKind::Struct,
        "interface_type" => SymbolKind::Interface,
        _ => SymbolKind::Type,
    })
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

fn is_direct_py_class_body(node: Node<'_>) -> bool {
    node.kind() == "block"
        && node.parent().is_some_and(|cls| {
            cls.kind() == "class_definition"
                && cls.parent().is_some_and(|p| {
                    p.kind() == "module"
                        || (p.kind() == "decorated_definition"
                            && p.parent().is_some_and(|gp| gp.kind() == "module"))
                })
        })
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

    let (tags_iter, _had_err) = worker
        .tags_ctx
        .generate_tags(tags_cfg, src.as_bytes(), None)?;
    let mut public_functions = Vec::new();
    let mut by_name_span: HashMap<(usize, usize), (SymbolKind, Symbol, bool)> = HashMap::new();
    for tag_res in tags_iter {
        let tag = tag_res?;
        if !tag.is_definition {
            continue;
        }
        let Some(name) = src.get(tag.name_range.clone()) else {
            continue;
        };
        let raw_kind = tags_cfg.syntax_type_name(tag.syntax_type_id);
        let node = root
            .descendant_for_byte_range(tag.range.start, tag.range.end)
            .unwrap_or(root);
        let tagged = || {
            raw_kind.parse::<SymbolKind>().with_context(|| {
                format!("the {lang} tags.scm capture definition.{raw_kind} names no symbol kind")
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
        let signature = src
            .get(tag.line_range.clone())
            .unwrap_or_default()
            .trim()
            .to_string();
        let test_only = lang == Lang::Rust && rust_test_only(node, src);
        let sym = Symbol {
            name: name.to_string(),
            kind,
            line: lines.line_of(tag.name_range.start),
            end_line: lines.line_of(tag.range.end.saturating_sub(1).max(tag.range.start)),
            exported,
            test_only,
            signature,
            body_hash: body_syntax.normalized_body_hash(
                src,
                tag.range.clone(),
                tag.name_range.clone(),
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
                visibility.end_byte()..tag.range.end,
                tag.name_range.clone(),
                kind,
            );
            if !private_body.is_empty() {
                public_functions.push((name.to_string(), sym.line, private_body));
            }
        }
        let key = (tag.name_range.start, tag.name_range.end);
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
            crate::inventory::cohesion::Bindings::Rust { public_functions }
        } else {
            crate::inventory::cohesion::Bindings::SyntaxOnly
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

fn extract_rust_queries(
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

fn is_inside_use_declaration(mut node: Node<'_>) -> bool {
    while let Some(p) = node.parent() {
        if p.kind() == "use_declaration" {
            return true;
        }
        node = p;
    }
    false
}

fn rust_segments(node: Node<'_>, src: &str) -> Vec<String> {
    let text: String = slice(src, node)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let leading = text.starts_with("::");
    let mut segs: Vec<String> = text
        .split("::")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if leading && let Some(first) = segs.first_mut() {
        *first = format!("::{first}");
    }
    segs
}

fn expand_use(
    node: Node<'_>,
    src: &str,
    prefix: &[String],
    alias: Option<&str>,
    out: &mut Vec<(Vec<String>, Option<String>)>,
) {
    let joined = |extra: Vec<String>| {
        let mut p = prefix.to_vec();
        p.extend(
            extra
                .into_iter()
                .filter(|s| s != "self" || prefix.is_empty()),
        );
        p
    };
    match node.kind() {
        "scoped_identifier" | "identifier" | "self" | "crate" | "super" => {
            out.push((joined(rust_segments(node, src)), alias.map(str::to_string)));
        }
        "use_as_clause" => {
            if let Some(path) = node.child_by_field_name("path") {
                let alias = node
                    .child_by_field_name("alias")
                    .map(|name| slice(src, name).trim());
                expand_use(path, src, prefix, alias, out);
            }
        }
        "use_wildcard" => {
            if let Some(path) = node.named_child(0) {
                let mut expanded = Vec::new();
                expand_use(path, src, prefix, None, &mut expanded);
                for (mut p, _) in expanded {
                    p.push("*".to_string());
                    out.push((p, None));
                }
            } else {
                let mut p = prefix.to_vec();
                p.push("*".to_string());
                out.push((p, None));
            }
        }
        "use_list" => {
            let mut walker = node.walk();
            for child in node.named_children(&mut walker) {
                expand_use(child, src, prefix, None, out);
            }
        }
        "scoped_use_list" => {
            let next = node
                .child_by_field_name("path")
                .map(|p| joined(rust_segments(p, src)))
                .unwrap_or_else(|| prefix.to_vec());
            if let Some(list) = node.child_by_field_name("list") {
                expand_use(list, src, &next, None, out);
            }
        }
        _ => {}
    }
}

fn py_condition_is_type_checking(cond: Node<'_>, src: &str) -> bool {
    let text: String = slice(src, cond)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    text == "TYPE_CHECKING" || text.ends_with(".TYPE_CHECKING")
}

fn py_in_type_checking(mut node: Node<'_>, src: &str) -> bool {
    while let Some(parent) = node.parent() {
        if matches!(parent.kind(), "if_statement" | "elif_clause")
            && parent
                .child_by_field_name("condition")
                .is_some_and(|c| py_condition_is_type_checking(c, src))
            && parent
                .child_by_field_name("consequence")
                .is_some_and(|cons| {
                    node.start_byte() >= cons.start_byte() && node.end_byte() <= cons.end_byte()
                })
        {
            return true;
        }
        node = parent;
    }
    false
}

fn extract_python_queries(
    root: Node<'_>,
    src: &str,
    lines: &Lines,
    queries: &PythonQueries,
    cursor: &mut QueryCursor,
    python_items: &mut Vec<PythonItem>,
    bindings: &mut Vec<ImportBinding>,
) -> bool {
    let bytes = src.as_bytes();
    let mut matches = cursor.matches(&queries.import_stmt, root, bytes);
    while let Some(m) = matches.next() {
        if let Some(cap) = m.captures().first() {
            let node = cap.node;
            let type_only = py_in_type_checking(node, src);
            let line = lines.line_of(node.start_byte());
            let mut c = node.walk();
            for child in node.named_children(&mut c) {
                let (mod_name, bound) = match child.kind() {
                    "dotted_name" => {
                        let module = slice(src, child).trim().to_string();
                        let bound = module.split('.').next().unwrap_or_default().to_string();
                        (module, bound)
                    }
                    "aliased_import" => (
                        child
                            .child_by_field_name("name")
                            .map(|n| slice(src, n).trim().to_string())
                            .unwrap_or_default(),
                        child
                            .child_by_field_name("alias")
                            .map(|n| slice(src, n).trim().to_string())
                            .unwrap_or_default(),
                    ),
                    _ => continue,
                };
                if !mod_name.is_empty() && !bound.is_empty() {
                    bindings.push(ImportBinding {
                        name: bound,
                        origin: mod_name.clone(),
                        line,
                    });
                }
                if !mod_name.is_empty() {
                    python_items.push(PythonItem {
                        module: mod_name,
                        names: Vec::new(),
                        level: 0,
                        type_only,
                        line,
                    });
                }
            }
        }
    }

    let mut matches = cursor.matches(&queries.import_from, root, bytes);
    while let Some(m) = matches.next() {
        if let Some(cap) = m.captures().first() {
            let node = cap.node;
            let type_only = py_in_type_checking(node, src);
            let line = lines.line_of(node.start_byte());
            let mut level: u32 = 0;
            let mut module = String::new();
            if let Some(mod_node) = node.child_by_field_name("module_name") {
                match mod_node.kind() {
                    "dotted_name" => module = slice(src, mod_node).trim().to_string(),
                    "relative_import" => {
                        let mut c = mod_node.walk();
                        for part in mod_node.named_children(&mut c) {
                            match part.kind() {
                                "import_prefix" => {
                                    level = u32::try_from(
                                        slice(src, part).chars().filter(|&ch| ch == '.').count(),
                                    )
                                    .unwrap_or(1);
                                }
                                "dotted_name" => module = slice(src, part).trim().to_string(),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            let mut names = Vec::new();
            let mut c = node.walk();
            let mod_id = node.child_by_field_name("module_name").map(|n| n.id());
            for child in node.named_children(&mut c) {
                if Some(child.id()) == mod_id {
                    continue;
                }
                match child.kind() {
                    "dotted_name" => {
                        let n = slice(src, child).trim();
                        if !n.is_empty() {
                            names.push(n.to_string());
                            bindings.push(ImportBinding {
                                name: n.to_string(),
                                origin: n.to_string(),
                                line,
                            });
                        }
                    }
                    "aliased_import" => {
                        if let Some(n) = child.child_by_field_name("name") {
                            let s = slice(src, n).trim();
                            if !s.is_empty() {
                                names.push(s.to_string());
                                if let Some(alias) = child.child_by_field_name("alias") {
                                    bindings.push(ImportBinding {
                                        name: slice(src, alias).trim().to_string(),
                                        origin: s.to_string(),
                                        line,
                                    });
                                }
                            }
                        }
                    }
                    "wildcard_import" => names.push("*".to_string()),
                    _ => {}
                }
            }
            python_items.push(PythonItem {
                module,
                names,
                level,
                type_only,
                line,
            });
        }
    }

    let mut matches = cursor.matches(&queries.test_fn, root, bytes);
    while let Some(m) = matches.next() {
        if let Some(cap) = m.captures().first()
            && slice(src, cap.node).starts_with("test_")
        {
            return true;
        }
    }
    false
}

fn go_unquote(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('`') && s.ends_with('`')))
    {
        Some(s[1..s.len() - 1].to_string())
    } else {
        None
    }
}

fn extract_go_queries(
    root: Node<'_>,
    src: &str,
    lines: &Lines,
    queries: &GoQueries,
    cursor: &mut QueryCursor,
    go_items: &mut Vec<GoItem>,
    indirections: &mut Vec<Indirection>,
) -> bool {
    let bytes = src.as_bytes();
    let mut is_main = false;
    let mut pkg_matches = cursor.matches(&queries.package_clause, root, bytes);
    while let Some(m) = pkg_matches.next() {
        if m.captures().iter().any(|c| slice(src, c.node) == "main") {
            is_main = true;
            break;
        }
    }
    let mut matches = cursor.matches(&queries.import_spec, root, bytes);
    while let Some(m) = matches.next() {
        if let Some(cap) = m.captures().first()
            && let Some(path) = go_unquote(slice(src, cap.node))
        {
            if cap
                .node
                .parent()
                .and_then(|spec| spec.child_by_field_name("name"))
                .is_some_and(|name| name.kind() == "dot")
            {
                indirections.push(Indirection {
                    kind: IndirectionKind::GlobImport,
                    name: "*".to_string(),
                    specifier: path.clone(),
                    line: lines.line_of(cap.node.start_byte()),
                });
            }
            go_items.push(GoItem {
                path,
                embed: false,
                line: lines.line_of(cap.node.start_byte()),
            });
        }
    }

    let mut matches = cursor.matches(&queries.embed_comment, root, bytes);
    while let Some(m) = matches.next() {
        if let Some(cap) = m.captures().first() {
            let node = cap.node;
            let raw = slice(src, node);
            if let Some(rest) = raw
                .strip_prefix("//go:embed")
                .filter(|r| r.starts_with([' ', '\t']))
            {
                let mut next = node.next_named_sibling();
                while let Some(sib) = next {
                    if sib.kind() == "comment" {
                        next = sib.next_named_sibling();
                    } else {
                        if sib.kind() == "var_declaration" {
                            let line = lines.line_of(node.start_byte());
                            for pat in parse_go_embed_patterns(rest) {
                                go_items.push(GoItem {
                                    path: pat,
                                    embed: true,
                                    line,
                                });
                            }
                        }
                        break;
                    }
                }
            }
        }
    }
    is_main
}

fn rust_unquote_string(raw: &str) -> Option<String> {
    if let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return Some(inner.to_string());
    }
    if let Some(rest) = raw.strip_prefix('r') {
        let hashes = rest.bytes().take_while(|&b| b == b'#').count();
        let after = &rest[hashes..];
        let end_marker = format!("\"{}", "#".repeat(hashes));
        if let Some(inner) = after
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix(&end_marker))
        {
            return Some(inner.to_string());
        }
    }
    None
}

fn rust_macro_string_arg(tt: Node<'_>, src: &str, arg_index: usize) -> Option<String> {
    let mut cur_arg: usize = 0;
    let mut tokens_in_arg: usize = 0;
    let mut literal: Option<String> = None;
    let mut cursor = tt.walk();
    for child in tt.children(&mut cursor) {
        let kind = child.kind();
        if matches!(kind, "(" | ")" | "[" | "]" | "{" | "}") {
            continue;
        }
        if kind == "," {
            if cur_arg == arg_index {
                return (tokens_in_arg == 1).then_some(literal).flatten();
            }
            cur_arg += 1;
            tokens_in_arg = 0;
            literal = None;
            continue;
        }
        if cur_arg == arg_index {
            tokens_in_arg += 1;
            if matches!(kind, "string_literal" | "raw_string_literal") {
                literal = rust_unquote_string(slice(src, child));
            }
        }
    }
    if cur_arg == arg_index && tokens_in_arg == 1 {
        literal
    } else {
        None
    }
}

fn parse_go_embed_patterns(rest: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' || ch == '`' {
            let quote = ch;
            chars.next();
            let mut pat = String::new();
            while let Some(c) = chars.next() {
                if c == quote {
                    break;
                }
                if quote == '"'
                    && c == '\\'
                    && let Some(esc) = chars.next()
                {
                    pat.push(esc);
                } else {
                    pat.push(c);
                }
            }
            if !pat.is_empty() {
                out.push(pat);
            }
        } else {
            let mut pat = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                pat.push(c);
                chars.next();
            }
            if !pat.is_empty() {
                out.push(pat);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use anyhow::Result;

    use super::{Configs, Worker, extract};
    use crate::inventory::{Extracted, RustInlineMod, RustItem, RustItemKind};
    use crate::repo::Lang;
    use anyhow::bail;

    fn symbols(x: &Extracted) -> Vec<String> {
        x.symbols
            .iter()
            .map(|s| format!("{} {} {}", s.name, s.kind, s.exported))
            .collect()
    }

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

    #[test]
    fn python_and_go_extract_symbols_and_imports() -> Result<()> {
        let py = extract(
            Lang::Python,
            Path::new("pkg/models.py"),
            "from typing import TYPE_CHECKING\nfrom . import sibling\nif TYPE_CHECKING:\n    from pkg import views\ndef public(\n    x: int,\n) -> int:\n    return x\n\ndef _private():\n    pass\n\nclass Model:\n    def save(self):\n        pass\n",
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        let py_syms = symbols(&py);
        if py_syms
            != [
                "public function true",
                "_private function false",
                "Model class true",
                "save method true",
            ]
        {
            bail!("unexpected python symbols: {py_syms:?}");
        }
        if !py
            .python_items
            .iter()
            .any(|i| i.level == 1 && i.names == ["sibling"] && !i.type_only && i.line == 2)
        {
            bail!("missing relative python import: {:?}", py.python_items);
        }
        if !py
            .python_items
            .iter()
            .any(|i| i.module == "pkg" && i.names == ["views"] && i.type_only && i.line == 4)
        {
            bail!("missing TYPE_CHECKING import: {:?}", py.python_items);
        }

        let go = extract(
            Lang::Go,
            Path::new("server.go"),
            "package p\n\nimport (\n    \"fmt\"\n    \"example.com/app/internal/auth\"\n)\n\ntype Server struct {\n    Port int\n    secret string\n}\n\nfunc Exported(a int) error { return nil }\nfunc internal() {}\n",
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        let go_syms = symbols(&go);
        for want in [
            "Server struct true",
            "Exported function true",
            "internal function false",
        ] {
            if !go_syms.iter().any(|s| s == want) {
                bail!("missing {want}: {go_syms:?}");
            }
        }
        if go.go_items.len() != 2
            || go.go_items[0].path != "fmt"
            || go.go_items[1].path != "example.com/app/internal/auth"
        {
            bail!("unexpected go_items: {:?}", go.go_items);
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
    fn recovered_syntax_errors_are_reported_with_their_line() -> Result<()> {
        let x = extract(
            Lang::Python,
            Path::new("pkg/a.py"),
            "def ok():\n    pass\n\ndef broken(:\n    pass\n",
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        if !x.parsed || !x.symbols.iter().any(|s| s.name == "ok") {
            bail!(
                "the file must stay indexed: parsed {}, symbols {:?}",
                x.parsed,
                symbols(&x)
            );
        }
        if !x.parse_errors.iter().any(|e| e.line == 4) {
            bail!("expected an error at line 4: {:?}", x.parse_errors);
        }
        let clean = extract(
            Lang::Python,
            Path::new("pkg/b.py"),
            "def ok():\n    pass\n",
            &Configs::new()?,
            &mut Worker::default(),
        )?;
        if !clean.parse_errors.is_empty() {
            bail!("a clean file has no errors: {:?}", clean.parse_errors);
        }
        Ok(())
    }

    #[test]
    fn go_test_files_are_decided_by_their_name() -> Result<()> {
        let src = "package db\n\nimport \"testing\"\n\nfunc TestConnection(t *testing.T) {}\n";
        if extract(
            Lang::Go,
            Path::new("db/conn.go"),
            src,
            &Configs::new()?,
            &mut Worker::default(),
        )?
        .has_tests
        {
            bail!("db/conn.go is not a test file");
        }
        if !extract(
            Lang::Go,
            Path::new("db/conn_test.go"),
            src,
            &Configs::new()?,
            &mut Worker::default(),
        )?
        .has_tests
        {
            bail!("db/conn_test.go is a test file");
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
