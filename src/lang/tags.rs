//! Single-pass Tree-sitter AST extraction for Rust, Python, and Go.
//!
//! Parses each source file once to extract:
//! * symbols with language-native kinds (`struct`, `enum`, `trait`, `function`, `method`, ...)
//!   and complete normalized multi-line signatures (never truncated at one line or leaking bodies);
//! * structural skeletons (structs with public fields, enums with variants, traits/interfaces,
//!   and `impl` / `class` blocks grouping their exported methods);
//! * raw cross-file import items for `resolve::rust`, `resolve::python`, and `resolve::go`.

use anyhow::Result;
use tree_sitter::{Language, Node, Parser};

use crate::{
    inventory::{Extracted, GoItem, Lines, PythonItem, RustItem, RustItemKind, Symbol},
    repo::Lang,
};

/// Shared, read-only Tree-sitter languages (one per process).
pub struct Configs {
    rust: Language,
    python: Language,
    go: Language,
}

impl Configs {
    pub fn new() -> Result<Configs> {
        Ok(Configs {
            rust: tree_sitter_rust::LANGUAGE.into(),
            python: tree_sitter_python::LANGUAGE.into(),
            go: tree_sitter_go::LANGUAGE.into(),
        })
    }
}

/// Per-thread Tree-sitter parser state.
pub struct Worker {
    parser: Parser,
}

impl Worker {
    pub fn new() -> Worker {
        Worker {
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
    let language = match lang {
        Lang::Rust => &configs.rust,
        Lang::Python => &configs.python,
        Lang::Go => &configs.go,
        Lang::TypeScript | Lang::JavaScript | Lang::Sql => {
            anyhow::bail!("{lang} is not extracted by tree-sitter")
        }
    };
    worker.parser.set_language(language)?;
    let Some(tree) = worker.parser.parse(src, None) else {
        return Ok(Extracted::unparsed("syntax error"));
    };
    let lines = Lines::new(src);
    let root = tree.root_node();
    let out = match lang {
        Lang::Rust => extract_rust(root, src, &lines),
        Lang::Python => extract_python(root, src, &lines),
        Lang::Go => extract_go(root, src, &lines),
        Lang::TypeScript | Lang::JavaScript | Lang::Sql => unreachable!(),
    };
    if root.has_error()
        && out.symbols.is_empty()
        && out.rust_items.is_empty()
        && out.python_items.is_empty()
        && out.go_items.is_empty()
    {
        return Ok(Extracted::unparsed("syntax error"));
    }
    Ok(out)
}

fn slice<'a>(src: &'a str, node: Node<'_>) -> &'a str {
    src.get(node.byte_range()).unwrap_or_default()
}

fn normalize_ws(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_space = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

fn header_before(src: &str, node: Node<'_>, body: Option<Node<'_>>) -> String {
    let start = node.start_byte();
    let end = body.map_or(node.end_byte(), |b| b.start_byte());
    let raw = src.get(start..end).unwrap_or_default();
    normalize_ws(raw)
}

// =============================================================================================
// Rust

fn rust_is_public(node: Node<'_>, src: &str) -> bool {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "visibility_modifier" {
            let text = slice(src, child).trim();
            return text == "pub";
        }
    }
    false
}

fn rust_item_name<'t, 's>(node: Node<'t>, src: &'s str) -> Option<(Node<'t>, &'s str)> {
    let n = node.child_by_field_name("name")?;
    Some((n, slice(src, n)))
}

fn rust_attr_is_test(attr_text: &str) -> bool {
    let compact: String = attr_text.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains("cfg(test)")
        || compact == "#[test]"
        || compact.ends_with("::test]")
        || compact.contains("::test(")
}

fn rust_skeleton_struct(node: Node<'_>, src: &str) -> String {
    let body = node.child_by_field_name("body");
    let head = header_before(src, node, body);
    let Some(body) = body else {
        return normalize_ws(slice(src, node));
    };
    if body.kind() == "ordered_field_declaration_list" {
        return normalize_ws(slice(src, node));
    }
    let mut fields = Vec::new();
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if child.kind() == "field_declaration" && rust_is_public(child, src) {
            fields.push(format!("  {},", normalize_ws(slice(src, child))));
        }
    }
    if fields.is_empty() {
        format!("{head} {{ ... }}")
    } else {
        format!("{head} {{\n{}\n}}", fields.join("\n"))
    }
}

fn rust_skeleton_enum(node: Node<'_>, src: &str) -> String {
    let body = node.child_by_field_name("body");
    let head = header_before(src, node, body);
    let Some(body) = body else {
        return head;
    };
    let mut variants = Vec::new();
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if child.kind() == "enum_variant"
            && let Some(name) = child.child_by_field_name("name")
        {
            variants.push(slice(src, name).to_string());
        }
    }
    if variants.is_empty() {
        format!("{head} {{}}")
    } else {
        format!("{head} {{ {} }}", variants.join(", "))
    }
}

fn rust_skeleton_trait(node: Node<'_>, src: &str) -> String {
    let body = node.child_by_field_name("body");
    let head = header_before(src, node, body);
    let Some(body) = body else {
        return head;
    };
    let mut members = Vec::new();
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if matches!(child.kind(), "function_item" | "function_signature_item") {
            let sig = header_before(src, child, child.child_by_field_name("body"));
            members.push(format!("  {sig};"));
        } else if child.kind() == "associated_type" {
            members.push(format!("  {}", normalize_ws(slice(src, child))));
        }
    }
    if members.is_empty() {
        format!("{head} {{}}")
    } else {
        format!("{head} {{\n{}\n}}", members.join("\n"))
    }
}

fn extract_rust(root: Node<'_>, src: &str, lines: &Lines) -> Extracted {
    let mut symbols = Vec::new();
    let mut rust_items = Vec::new();
    let mut exported_skel: Vec<String> = Vec::new();
    let mut fallback_skel: Vec<String> = Vec::new();
    let mut has_tests = false;

    let mut ctx = RustWalk {
        src,
        lines,
        symbols: &mut symbols,
        rust_items: &mut rust_items,
        exported_skel: &mut exported_skel,
        fallback_skel: &mut fallback_skel,
        has_tests: &mut has_tests,
    };
    ctx.walk_container(root, &[], false);

    let skel_lines = if exported_skel.is_empty() {
        fallback_skel
    } else {
        exported_skel
    };
    let skeleton = (!skel_lines.is_empty()).then(|| skel_lines.join("\n"));

    Extracted {
        parsed: true,
        unparsed_reason: None,
        has_tests,
        symbols,
        imports: Vec::new(),
        skeleton,
        rust_items,
        python_items: Vec::new(),
        go_items: Vec::new(),
        sql_items: Vec::new(),
    }
}

struct RustWalk<'a> {
    src: &'a str,
    lines: &'a Lines,
    symbols: &'a mut Vec<Symbol>,
    rust_items: &'a mut Vec<RustItem>,
    exported_skel: &'a mut Vec<String>,
    fallback_skel: &'a mut Vec<String>,
    has_tests: &'a mut bool,
}

impl RustWalk<'_> {
    fn walk_container(&mut self, container: Node<'_>, inline: &[String], in_test_mod: bool) {
        let mut cursor = container.walk();
        let mut next_is_test = false;
        for child in container.named_children(&mut cursor) {
            if child.kind() == "attribute_item" {
                if rust_attr_is_test(slice(self.src, child)) {
                    *self.has_tests = true;
                    next_is_test = true;
                }
                continue;
            }
            if child.kind() == "line_comment" || child.kind() == "block_comment" {
                continue;
            }
            let item_is_test = in_test_mod || next_is_test;
            next_is_test = false;
            self.visit_item(child, inline, item_is_test);
        }
    }

    fn visit_item(&mut self, node: Node<'_>, inline: &[String], in_test_mod: bool) {
        match node.kind() {
            "struct_item" | "enum_item" | "union_item" | "type_item" | "trait_item"
            | "const_item" | "static_item" | "function_item" | "macro_definition" => {
                let kind = match node.kind() {
                    "struct_item" => "struct",
                    "enum_item" => "enum",
                    "union_item" => "union",
                    "type_item" => "type",
                    "trait_item" => "trait",
                    "const_item" => "const",
                    "static_item" => "static",
                    "function_item" => "function",
                    "macro_definition" => "macro",
                    _ => unreachable!(),
                };
                if let Some((name_node, name)) = rust_item_name(node, self.src) {
                    let exported = if node.kind() == "macro_definition" {
                        false
                    } else {
                        rust_is_public(node, self.src)
                    };
                    let sig = match node.kind() {
                        "function_item" => {
                            header_before(self.src, node, node.child_by_field_name("body"))
                        }
                        "struct_item" | "enum_item" | "union_item" | "trait_item" => {
                            header_before(self.src, node, node.child_by_field_name("body"))
                        }
                        "const_item" | "static_item" => {
                            let h =
                                header_before(self.src, node, node.child_by_field_name("value"));
                            format!("{};", h.trim_end_matches('=').trim_end())
                        }
                        "type_item" => normalize_ws(slice(self.src, node)),
                        "macro_definition" => format!("macro_rules! {name}"),
                        _ => normalize_ws(slice(self.src, node)),
                    };
                    self.symbols.push(Symbol {
                        name: name.to_string(),
                        kind: kind.to_string(),
                        line: self.lines.line_of(name_node.start_byte()),
                        end_line: self
                            .lines
                            .line_of(node.end_byte().saturating_sub(1).max(node.start_byte())),
                        exported,
                        signature: sig.clone(),
                    });
                    if inline.is_empty() && !in_test_mod {
                        let skel_entry = match node.kind() {
                            "struct_item" => rust_skeleton_struct(node, self.src),
                            "enum_item" => rust_skeleton_enum(node, self.src),
                            "trait_item" => rust_skeleton_trait(node, self.src),
                            _ => sig,
                        };
                        if exported {
                            self.exported_skel.push(skel_entry);
                        } else {
                            self.fallback_skel.push(skel_entry);
                        }
                    }
                }
                if node.kind() == "trait_item"
                    && let Some(body) = node.child_by_field_name("body")
                {
                    let trait_exported = rust_is_public(node, self.src);
                    let mut c = body.walk();
                    for member in body.named_children(&mut c) {
                        if matches!(member.kind(), "function_item" | "function_signature_item")
                            && let Some((mn, mname)) = rust_item_name(member, self.src)
                        {
                            let sig =
                                header_before(self.src, member, member.child_by_field_name("body"));
                            self.symbols.push(Symbol {
                                name: mname.to_string(),
                                kind: "method".to_string(),
                                line: self.lines.line_of(mn.start_byte()),
                                end_line: self.lines.line_of(
                                    member.end_byte().saturating_sub(1).max(member.start_byte()),
                                ),
                                exported: trait_exported,
                                signature: sig,
                            });
                        }
                    }
                }
                self.scan_expr_paths(node, inline);
            }
            "impl_item" => {
                let body = node.child_by_field_name("body");
                let impl_head = header_before(self.src, node, body);
                let is_trait_impl = node.child_by_field_name("trait").is_some();
                let mut pub_methods = Vec::new();
                let mut all_methods = Vec::new();
                if let Some(body) = body {
                    let mut c = body.walk();
                    let mut next_is_test = false;
                    for member in body.named_children(&mut c) {
                        if member.kind() == "attribute_item" {
                            if rust_attr_is_test(slice(self.src, member)) {
                                *self.has_tests = true;
                                next_is_test = true;
                            }
                            continue;
                        }
                        if member.kind() == "function_item" {
                            let is_test = in_test_mod || next_is_test;
                            next_is_test = false;
                            if let Some((mn, mname)) = rust_item_name(member, self.src) {
                                let exported = is_trait_impl || rust_is_public(member, self.src);
                                let sig = header_before(
                                    self.src,
                                    member,
                                    member.child_by_field_name("body"),
                                );
                                self.symbols.push(Symbol {
                                    name: mname.to_string(),
                                    kind: "method".to_string(),
                                    line: self.lines.line_of(mn.start_byte()),
                                    end_line: self.lines.line_of(
                                        member
                                            .end_byte()
                                            .saturating_sub(1)
                                            .max(member.start_byte()),
                                    ),
                                    exported,
                                    signature: sig.clone(),
                                });
                                if !is_test {
                                    if exported {
                                        pub_methods.push(format!("  {sig};"));
                                    }
                                    all_methods.push(format!("  {sig};"));
                                }
                            }
                        } else {
                            next_is_test = false;
                        }
                    }
                }
                if inline.is_empty() && !in_test_mod {
                    if !pub_methods.is_empty() {
                        self.exported_skel
                            .push(format!("{impl_head} {{\n{}\n}}", pub_methods.join("\n")));
                    } else if !all_methods.is_empty() {
                        self.fallback_skel
                            .push(format!("{impl_head} {{\n{}\n}}", all_methods.join("\n")));
                    }
                }
                self.scan_expr_paths(node, inline);
            }
            "mod_item" => {
                if let Some((name_node, name)) = rust_item_name(node, self.src) {
                    let exported = rust_is_public(node, self.src);
                    let line = self.lines.line_of(name_node.start_byte());
                    let sig = header_before(self.src, node, node.child_by_field_name("body"));
                    self.symbols.push(Symbol {
                        name: name.to_string(),
                        kind: "module".to_string(),
                        line,
                        end_line: self
                            .lines
                            .line_of(node.end_byte().saturating_sub(1).max(node.start_byte())),
                        exported,
                        signature: sig.clone(),
                    });
                    if let Some(body) = node.child_by_field_name("body") {
                        let mut next_inline = inline.to_vec();
                        next_inline.push(name.to_string());
                        self.walk_container(body, &next_inline, in_test_mod);
                    } else {
                        self.rust_items.push(RustItem {
                            kind: RustItemKind::Mod,
                            inline: inline.to_vec(),
                            text: name.to_string(),
                            line,
                        });
                        if inline.is_empty() && !in_test_mod && exported {
                            self.exported_skel.push(sig);
                        }
                    }
                }
            }
            "use_declaration" => {
                if let Some(arg) = node.child_by_field_name("argument") {
                    let line = self.lines.line_of(arg.start_byte());
                    let mut paths = Vec::new();
                    expand_use(arg, self.src, &[], &mut paths);
                    for p in paths.into_iter().filter(|p| !p.is_empty()) {
                        self.rust_items.push(RustItem {
                            kind: RustItemKind::Use,
                            inline: inline.to_vec(),
                            text: p.join("::"),
                            line,
                        });
                    }
                }
            }
            _ => {
                self.scan_expr_paths(node, inline);
            }
        }
    }

    /// Recursively scan expressions/types for nested `use_declaration`, inline `scoped_identifier`
    /// paths (`codemap::cli::Cli`, `crate::db::query`), `scoped_type_identifier`, and
    /// `CARGO_BIN_EXE_<name>` references.
    fn scan_expr_paths(&mut self, node: Node<'_>, inline: &[String]) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "use_declaration" => {
                    if let Some(arg) = child.child_by_field_name("argument") {
                        let line = self.lines.line_of(arg.start_byte());
                        let mut paths = Vec::new();
                        expand_use(arg, self.src, &[], &mut paths);
                        for p in paths.into_iter().filter(|p| !p.is_empty()) {
                            self.rust_items.push(RustItem {
                                kind: RustItemKind::Use,
                                inline: inline.to_vec(),
                                text: p.join("::"),
                                line,
                            });
                        }
                    }
                }
                "attribute_item" => {
                    if rust_attr_is_test(slice(self.src, child)) {
                        *self.has_tests = true;
                    }
                }
                "scoped_identifier" | "scoped_type_identifier" => {
                    let raw = slice(self.src, child);
                    let clean: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
                    let leading_colon = clean.starts_with("::");
                    let segs: Vec<&str> = clean.split("::").filter(|s| !s.is_empty()).collect();
                    if segs.len() >= 2 {
                        let text = if leading_colon {
                            format!("::{}", segs.join("::"))
                        } else {
                            segs.join("::")
                        };
                        self.rust_items.push(RustItem {
                            kind: RustItemKind::Path,
                            inline: inline.to_vec(),
                            text,
                            line: self.lines.line_of(child.start_byte()),
                        });
                    }
                    // Do not recurse into sub-prefixes of the same scoped path, but do scan type
                    // arguments inside generic_type if any exist.
                }
                "macro_invocation" => {
                    if let Some(mac) = child.child_by_field_name("macro") {
                        let mpath: String = slice(self.src, mac)
                            .chars()
                            .filter(|c| !c.is_whitespace())
                            .collect();
                        let tail = mpath.rsplit("::").next().unwrap_or(mpath.as_str());
                        if let Some(tt) = child
                            .named_children(&mut child.walk())
                            .find(|n| n.kind() == "token_tree")
                        {
                            let line = self.lines.line_of(child.start_byte());
                            match tail {
                                "include_str" | "include_bytes"
                                    if matches!(
                                        mpath.as_str(),
                                        "include_str"
                                            | "std::include_str"
                                            | "core::include_str"
                                            | "::std::include_str"
                                            | "::core::include_str"
                                            | "include_bytes"
                                            | "std::include_bytes"
                                            | "core::include_bytes"
                                            | "::std::include_bytes"
                                            | "::core::include_bytes"
                                    ) =>
                                {
                                    if let Some(path) = rust_macro_string_arg(tt, self.src, 0) {
                                        self.rust_items.push(RustItem {
                                            kind: RustItemKind::Include,
                                            inline: inline.to_vec(),
                                            text: path,
                                            line,
                                        });
                                    }
                                }
                                "query_file" | "query_file_scalar" => {
                                    if let Some(path) = rust_macro_string_arg(tt, self.src, 0) {
                                        self.rust_items.push(RustItem {
                                            kind: RustItemKind::ManifestInclude,
                                            inline: inline.to_vec(),
                                            text: path,
                                            line,
                                        });
                                    }
                                }
                                "query_file_as" => {
                                    if let Some(path) = rust_macro_string_arg(tt, self.src, 1) {
                                        self.rust_items.push(RustItem {
                                            kind: RustItemKind::ManifestInclude,
                                            inline: inline.to_vec(),
                                            text: path,
                                            line,
                                        });
                                    }
                                }
                                _ => {}
                            }
                            self.scan_expr_paths(tt, inline);
                        }
                    }
                }
                "string_literal" => {
                    let text = slice(self.src, child);
                    if let Some(inner) = text.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
                        && let Some(bin) = inner.strip_prefix("CARGO_BIN_EXE_")
                        && !bin.is_empty()
                    {
                        self.rust_items.push(RustItem {
                            kind: RustItemKind::BinExe,
                            inline: inline.to_vec(),
                            text: bin.to_string(),
                            line: self.lines.line_of(child.start_byte()),
                        });
                    }
                }
                "mod_item" => {
                    self.visit_item(child, inline, false);
                }
                _ => {
                    self.scan_expr_paths(child, inline);
                }
            }
        }
    }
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

fn expand_use(node: Node<'_>, src: &str, prefix: &[String], out: &mut Vec<Vec<String>>) {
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
            out.push(joined(rust_segments(node, src)));
        }
        "use_as_clause" => {
            if let Some(path) = node.child_by_field_name("path") {
                expand_use(path, src, prefix, out);
            }
        }
        "use_wildcard" => {
            if let Some(path) = node.named_child(0) {
                let mut expanded = Vec::new();
                expand_use(path, src, prefix, &mut expanded);
                for mut p in expanded {
                    p.push("*".to_string());
                    out.push(p);
                }
            } else {
                let mut p = prefix.to_vec();
                p.push("*".to_string());
                out.push(p);
            }
        }
        "use_list" => {
            let mut walker = node.walk();
            for child in node.named_children(&mut walker) {
                expand_use(child, src, prefix, out);
            }
        }
        "scoped_use_list" => {
            let next = node
                .child_by_field_name("path")
                .map(|p| joined(rust_segments(p, src)))
                .unwrap_or_else(|| prefix.to_vec());
            if let Some(list) = node.child_by_field_name("list") {
                expand_use(list, src, &next, out);
            }
        }
        _ => {}
    }
}

// =============================================================================================
// Python

fn py_condition_is_type_checking(cond: Node<'_>, src: &str) -> bool {
    let text: String = slice(src, cond)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    text == "TYPE_CHECKING" || text.ends_with(".TYPE_CHECKING")
}

fn py_header(node: Node<'_>, src: &str) -> String {
    let body = node.child_by_field_name("body");
    let start = node.start_byte();
    let end = body.map_or(node.end_byte(), |b| b.start_byte());
    normalize_ws(src.get(start..end).unwrap_or_default())
}

fn extract_python(root: Node<'_>, src: &str, lines: &Lines) -> Extracted {
    let mut symbols = Vec::new();
    let mut python_items = Vec::new();
    let mut exported_skel = Vec::new();
    let mut fallback_skel = Vec::new();

    let mut ctx = PyWalk {
        src,
        lines,
        symbols: &mut symbols,
        python_items: &mut python_items,
        exported_skel: &mut exported_skel,
        fallback_skel: &mut fallback_skel,
    };
    ctx.walk_block(root, true, false, false);

    let skel = if exported_skel.is_empty() {
        fallback_skel
    } else {
        exported_skel
    };
    let skeleton = (!skel.is_empty()).then(|| skel.join("\n"));

    Extracted {
        parsed: true,
        unparsed_reason: None,
        has_tests: false,
        symbols,
        imports: Vec::new(),
        skeleton,
        rust_items: Vec::new(),
        python_items,
        go_items: Vec::new(),
        sql_items: Vec::new(),
    }
}

struct PyWalk<'a> {
    src: &'a str,
    lines: &'a Lines,
    symbols: &'a mut Vec<Symbol>,
    python_items: &'a mut Vec<PythonItem>,
    exported_skel: &'a mut Vec<String>,
    fallback_skel: &'a mut Vec<String>,
}

impl PyWalk<'_> {
    fn walk_block(&mut self, block: Node<'_>, top_level: bool, in_class: bool, type_only: bool) {
        let mut cursor = block.walk();
        for child in block.named_children(&mut cursor) {
            self.visit_stmt(child, top_level, in_class, type_only);
        }
    }

    fn visit_stmt(&mut self, node: Node<'_>, top_level: bool, in_class: bool, type_only: bool) {
        let target = if node.kind() == "decorated_definition" {
            node.child_by_field_name("definition").unwrap_or(node)
        } else {
            node
        };
        match target.kind() {
            "class_definition" => {
                if let Some(name_node) = target.child_by_field_name("name") {
                    let name = slice(self.src, name_node);
                    let exported = !name.starts_with('_');
                    let head = py_header(target, self.src);
                    self.symbols.push(Symbol {
                        name: name.to_string(),
                        kind: "class".to_string(),
                        line: self.lines.line_of(name_node.start_byte()),
                        end_line: self
                            .lines
                            .line_of(target.end_byte().saturating_sub(1).max(target.start_byte())),
                        exported,
                        signature: head.clone(),
                    });
                    let mut methods_skel = Vec::new();
                    if let Some(body) = target.child_by_field_name("body") {
                        let mut c = body.walk();
                        for member in body.named_children(&mut c) {
                            let m = if member.kind() == "decorated_definition" {
                                member.child_by_field_name("definition").unwrap_or(member)
                            } else {
                                member
                            };
                            if m.kind() == "function_definition"
                                && let Some(mn) = m.child_by_field_name("name")
                            {
                                let mname = slice(self.src, mn);
                                let m_exported = !mname.starts_with('_');
                                let msig = py_header(m, self.src);
                                self.symbols.push(Symbol {
                                    name: mname.to_string(),
                                    kind: "method".to_string(),
                                    line: self.lines.line_of(mn.start_byte()),
                                    end_line: self.lines.line_of(
                                        m.end_byte().saturating_sub(1).max(m.start_byte()),
                                    ),
                                    exported: m_exported,
                                    signature: msig.clone(),
                                });
                                if m_exported || mname == "__init__" {
                                    methods_skel.push(format!("  {msig}"));
                                }
                                if let Some(mbody) = m.child_by_field_name("body") {
                                    self.scan_imports_only(mbody, type_only);
                                }
                            } else {
                                self.visit_stmt(member, false, true, type_only);
                            }
                        }
                    }
                    if top_level {
                        let entry = if methods_skel.is_empty() {
                            head
                        } else {
                            format!("{head}\n{}", methods_skel.join("\n"))
                        };
                        if exported {
                            self.exported_skel.push(entry);
                        } else {
                            self.fallback_skel.push(entry);
                        }
                    }
                }
            }
            "function_definition" => {
                if let Some(name_node) = target.child_by_field_name("name") {
                    let name = slice(self.src, name_node);
                    let exported = !name.starts_with('_');
                    let sig = py_header(target, self.src);
                    self.symbols.push(Symbol {
                        name: name.to_string(),
                        kind: if in_class { "method" } else { "function" }.to_string(),
                        line: self.lines.line_of(name_node.start_byte()),
                        end_line: self
                            .lines
                            .line_of(target.end_byte().saturating_sub(1).max(target.start_byte())),
                        exported,
                        signature: sig.clone(),
                    });
                    if top_level {
                        if exported {
                            self.exported_skel.push(sig);
                        } else {
                            self.fallback_skel.push(sig);
                        }
                    }
                }
                if let Some(body) = target.child_by_field_name("body") {
                    self.scan_imports_only(body, type_only);
                }
            }
            "expression_statement" if top_level => {
                if let Some(assign) = target.named_child(0)
                    && assign.kind() == "assignment"
                    && let Some(left) = assign.child_by_field_name("left")
                    && left.kind() == "identifier"
                {
                    let name = slice(self.src, left);
                    let exported = !name.starts_with('_');
                    let sig = self
                        .lines
                        .text(self.src, left.start_byte())
                        .trim()
                        .to_string();
                    self.symbols.push(Symbol {
                        name: name.to_string(),
                        kind: "variable".to_string(),
                        line: self.lines.line_of(left.start_byte()),
                        end_line: self
                            .lines
                            .line_of(assign.end_byte().saturating_sub(1).max(assign.start_byte())),
                        exported,
                        signature: sig,
                    });
                }
            }
            "import_statement" => self.record_import_stmt(target, type_only),
            "import_from_statement" => self.record_import_from_stmt(target, type_only),
            "if_statement" => {
                let is_tc = type_only
                    || target
                        .child_by_field_name("condition")
                        .is_some_and(|c| py_condition_is_type_checking(c, self.src));
                if let Some(cons) = target.child_by_field_name("consequence") {
                    self.walk_block(cons, top_level, in_class, is_tc);
                }
                let mut c = target.walk();
                for child in target.named_children(&mut c) {
                    if matches!(child.kind(), "elif_clause" | "else_clause") {
                        let branch_tc = type_only
                            || (child.kind() == "elif_clause"
                                && child.child_by_field_name("condition").is_some_and(|cond| {
                                    py_condition_is_type_checking(cond, self.src)
                                }));
                        if let Some(cons) = child.child_by_field_name("consequence") {
                            self.walk_block(cons, top_level, in_class, branch_tc);
                        } else if let Some(body) = child.child_by_field_name("body") {
                            self.walk_block(body, top_level, in_class, branch_tc);
                        }
                    }
                }
            }
            "try_statement" | "with_statement" | "for_statement" | "while_statement" => {
                self.scan_imports_only(target, type_only);
            }
            _ => {}
        }
    }

    fn scan_imports_only(&mut self, node: Node<'_>, type_only: bool) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "import_statement" => self.record_import_stmt(child, type_only),
                "import_from_statement" => self.record_import_from_stmt(child, type_only),
                "if_statement" => {
                    let is_tc = type_only
                        || child
                            .child_by_field_name("condition")
                            .is_some_and(|c| py_condition_is_type_checking(c, self.src));
                    if let Some(cons) = child.child_by_field_name("consequence") {
                        self.scan_imports_only(cons, is_tc);
                    }
                    let mut c = child.walk();
                    for alt in child.named_children(&mut c) {
                        if matches!(alt.kind(), "elif_clause" | "else_clause") {
                            self.scan_imports_only(alt, type_only);
                        }
                    }
                }
                _ => self.scan_imports_only(child, type_only),
            }
        }
    }

    fn record_import_stmt(&mut self, node: Node<'_>, type_only: bool) {
        let line = self.lines.line_of(node.start_byte());
        let mut c = node.walk();
        for child in node.named_children(&mut c) {
            let mod_name = match child.kind() {
                "dotted_name" => slice(self.src, child).trim().to_string(),
                "aliased_import" => child
                    .child_by_field_name("name")
                    .map(|n| slice(self.src, n).trim().to_string())
                    .unwrap_or_default(),
                _ => continue,
            };
            if !mod_name.is_empty() {
                self.python_items.push(PythonItem {
                    module: mod_name,
                    names: Vec::new(),
                    level: 0,
                    type_only,
                    line,
                });
            }
        }
    }

    fn record_import_from_stmt(&mut self, node: Node<'_>, type_only: bool) {
        let line = self.lines.line_of(node.start_byte());
        let mut level: u32 = 0;
        let mut module = String::new();
        if let Some(mod_node) = node.child_by_field_name("module_name") {
            match mod_node.kind() {
                "dotted_name" => module = slice(self.src, mod_node).trim().to_string(),
                "relative_import" => {
                    let mut c = mod_node.walk();
                    for part in mod_node.named_children(&mut c) {
                        match part.kind() {
                            "import_prefix" => {
                                level = u32::try_from(
                                    slice(self.src, part)
                                        .chars()
                                        .filter(|&ch| ch == '.')
                                        .count(),
                                )
                                .unwrap_or(1);
                            }
                            "dotted_name" => module = slice(self.src, part).trim().to_string(),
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
                    let n = slice(self.src, child).trim();
                    if !n.is_empty() {
                        names.push(n.to_string());
                    }
                }
                "aliased_import" => {
                    if let Some(n) = child.child_by_field_name("name") {
                        let s = slice(self.src, n).trim();
                        if !s.is_empty() {
                            names.push(s.to_string());
                        }
                    }
                }
                "wildcard_import" => names.push("*".to_string()),
                _ => {}
            }
        }
        self.python_items.push(PythonItem {
            module,
            names,
            level,
            type_only,
            line,
        });
    }
}

// =============================================================================================
// Go

fn go_is_exported(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase)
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

fn go_struct_skeleton(spec: Node<'_>, src: &str) -> String {
    let Some(name_node) = spec.child_by_field_name("name") else {
        return normalize_ws(slice(src, spec));
    };
    let name = slice(src, name_node);
    let Some(ty) = spec.child_by_field_name("type") else {
        return format!("type {name}");
    };
    let mut fields = Vec::new();
    let mut c = ty.walk();
    for child in ty.named_children(&mut c) {
        if child.kind() == "field_declaration_list" {
            let mut fc = child.walk();
            for field in child.named_children(&mut fc) {
                if field.kind() == "field_declaration" {
                    let field_text = normalize_ws(slice(src, field));
                    let first_ident = field
                        .child_by_field_name("name")
                        .map(|n| slice(src, n))
                        .unwrap_or(field_text.split_whitespace().next().unwrap_or_default());
                    if go_is_exported(first_ident.trim_start_matches('*')) {
                        fields.push(format!("  {field_text}"));
                    }
                }
            }
        }
    }
    if fields.is_empty() {
        format!("type {name} struct {{ ... }}")
    } else {
        format!("type {name} struct {{\n{}\n}}", fields.join("\n"))
    }
}

fn go_interface_skeleton(spec: Node<'_>, src: &str) -> String {
    let Some(name_node) = spec.child_by_field_name("name") else {
        return normalize_ws(slice(src, spec));
    };
    let name = slice(src, name_node);
    let Some(ty) = spec.child_by_field_name("type") else {
        return format!("type {name}");
    };
    let mut methods = Vec::new();
    let mut c = ty.walk();
    for child in ty.named_children(&mut c) {
        if matches!(child.kind(), "method_elem" | "method_spec" | "type_elem") {
            methods.push(format!("  {}", normalize_ws(slice(src, child))));
        }
    }
    if methods.is_empty() {
        format!("type {name} interface {{}}")
    } else {
        format!("type {name} interface {{\n{}\n}}", methods.join("\n"))
    }
}

fn extract_go(root: Node<'_>, src: &str, lines: &Lines) -> Extracted {
    let mut symbols = Vec::new();
    let mut go_items = Vec::new();
    let mut exported_skel = Vec::new();
    let mut fallback_skel = Vec::new();

    let mut cursor = root.walk();
    let mut pending_embeds: Vec<(String, u32)> = Vec::new();
    for child in root.named_children(&mut cursor) {
        if child.kind() == "comment" {
            let raw = slice(src, child);
            if let Some(rest) = raw
                .strip_prefix("//go:embed")
                .filter(|r| r.starts_with([' ', '\t']))
            {
                let line = lines.line_of(child.start_byte());
                for pat in parse_go_embed_patterns(rest) {
                    pending_embeds.push((pat, line));
                }
            }
            continue;
        }
        if child.kind() == "var_declaration" {
            for (pat, line) in pending_embeds.drain(..) {
                go_items.push(GoItem {
                    path: pat,
                    embed: true,
                    line,
                });
            }
        } else {
            pending_embeds.clear();
        }
        match child.kind() {
            "import_declaration" => collect_go_imports(child, src, lines, &mut go_items),
            "function_declaration" => {
                if let Some(name_node) = child.child_by_field_name("name") {
                    let name = slice(self_src(src), name_node);
                    let exported = go_is_exported(name);
                    let sig = header_before(src, child, child.child_by_field_name("body"));
                    symbols.push(Symbol {
                        name: name.to_string(),
                        kind: "function".to_string(),
                        line: lines.line_of(name_node.start_byte()),
                        end_line: lines
                            .line_of(child.end_byte().saturating_sub(1).max(child.start_byte())),
                        exported,
                        signature: sig.clone(),
                    });
                    if exported {
                        exported_skel.push(sig);
                    } else {
                        fallback_skel.push(sig);
                    }
                }
            }
            "method_declaration" => {
                if let Some(name_node) = child.child_by_field_name("name") {
                    let name = slice(src, name_node);
                    let exported = go_is_exported(name);
                    let sig = header_before(src, child, child.child_by_field_name("body"));
                    symbols.push(Symbol {
                        name: name.to_string(),
                        kind: "method".to_string(),
                        line: lines.line_of(name_node.start_byte()),
                        end_line: lines
                            .line_of(child.end_byte().saturating_sub(1).max(child.start_byte())),
                        exported,
                        signature: sig.clone(),
                    });
                    if exported {
                        exported_skel.push(sig);
                    } else {
                        fallback_skel.push(sig);
                    }
                }
            }
            "type_declaration" => {
                let mut tc = child.walk();
                for spec in child.named_children(&mut tc) {
                    if spec.kind() != "type_spec" {
                        continue;
                    }
                    let Some(name_node) = spec.child_by_field_name("name") else {
                        continue;
                    };
                    let name = slice(src, name_node);
                    let exported = go_is_exported(name);
                    let ty_kind = spec.child_by_field_name("type").map(|t| t.kind());
                    let (kind, skel_text) = match ty_kind {
                        Some("struct_type") => ("struct", go_struct_skeleton(spec, src)),
                        Some("interface_type") => ("interface", go_interface_skeleton(spec, src)),
                        _ => ("type", format!("type {}", normalize_ws(slice(src, spec)))),
                    };
                    let sig = match ty_kind {
                        Some("struct_type") => format!("type {name} struct"),
                        Some("interface_type") => format!("type {name} interface"),
                        _ => skel_text.clone(),
                    };
                    symbols.push(Symbol {
                        name: name.to_string(),
                        kind: kind.to_string(),
                        line: lines.line_of(name_node.start_byte()),
                        end_line: lines
                            .line_of(spec.end_byte().saturating_sub(1).max(spec.start_byte())),
                        exported,
                        signature: sig,
                    });
                    if exported {
                        exported_skel.push(skel_text);
                    } else {
                        fallback_skel.push(skel_text);
                    }
                }
            }
            "const_declaration" | "var_declaration" => {
                let kind = if child.kind() == "const_declaration" {
                    "const"
                } else {
                    "variable"
                };
                let kw = if child.kind() == "const_declaration" {
                    "const"
                } else {
                    "var"
                };
                let mut sc = child.walk();
                for spec in child.named_children(&mut sc) {
                    if !matches!(spec.kind(), "const_spec" | "var_spec") {
                        continue;
                    }
                    let Some(name_node) = spec.child_by_field_name("name") else {
                        continue;
                    };
                    let name = slice(src, name_node);
                    let exported = go_is_exported(name);
                    let sig = format!("{kw} {}", normalize_ws(slice(src, spec)));
                    symbols.push(Symbol {
                        name: name.to_string(),
                        kind: kind.to_string(),
                        line: lines.line_of(name_node.start_byte()),
                        end_line: lines
                            .line_of(spec.end_byte().saturating_sub(1).max(spec.start_byte())),
                        exported,
                        signature: sig.clone(),
                    });
                    if exported {
                        exported_skel.push(sig);
                    }
                }
            }
            _ => {}
        }
    }

    let skel = if exported_skel.is_empty() {
        fallback_skel
    } else {
        exported_skel
    };
    let skeleton = (!skel.is_empty()).then(|| skel.join("\n"));

    Extracted {
        parsed: true,
        unparsed_reason: None,
        has_tests: false,
        symbols,
        imports: Vec::new(),
        skeleton,
        rust_items: Vec::new(),
        python_items: Vec::new(),
        go_items,
        sql_items: Vec::new(),
    }
}

fn self_src(src: &str) -> &str {
    src
}

fn collect_go_imports(node: Node<'_>, src: &str, lines: &Lines, out: &mut Vec<GoItem>) {
    let mut c = node.walk();
    for child in node.named_children(&mut c) {
        if child.kind() == "import_spec" {
            if let Some(path_node) = child.child_by_field_name("path")
                && let Some(path) = go_unquote(slice(src, path_node))
            {
                out.push(GoItem {
                    path,
                    embed: false,
                    line: lines.line_of(path_node.start_byte()),
                });
            }
        } else {
            collect_go_imports(child, src, lines, out);
        }
    }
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

/// Extract the `arg_index`-th comma-separated argument inside a Rust macro `token_tree` when it is
/// a plain string literal (never a nested macro call like `concat!(...)`).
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

/// Parse space-separated patterns on a `//go:embed` directive line (supporting `"..."` and
/// `` `...` `` quoted patterns per `pkg.go.dev/embed`).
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
    use super::*;

    fn run(lang: Lang, src: &str) -> Extracted {
        extract(lang, src, &Configs::new().unwrap(), &mut Worker::new()).unwrap()
    }

    fn symbols(x: &Extracted) -> Vec<String> {
        x.symbols
            .iter()
            .map(|s| format!("{} {} {}", s.name, s.kind, s.exported))
            .collect()
    }

    fn rust_item(kind: RustItemKind, inline: &[&str], text: &str, line: u32) -> RustItem {
        RustItem {
            kind,
            inline: inline.iter().map(|s| s.to_string()).collect(),
            text: text.to_string(),
            line,
        }
    }

    #[test]
    fn rust_methods_visibility_mods_uses_and_multiline_signatures() {
        let x = run(
            Lang::Rust,
            "pub const VERSION: u32 = 2;\npub type Id = usize;\nmod util;\nmod inline { pub fn x() {} mod nested; use super::util; }\nuse crate::{a, b::{c, d as e}, self};\nuse super::*;\npub(crate) struct S;\npub struct T {\n    pub count: usize,\n    secret: bool,\n}\nimpl T {\n    pub fn open(\n        a: usize,\n        b: usize,\n    ) -> Self { T { count: a + b, secret: false } }\n    fn close(&self) {}\n}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn it_works() { let _ = crate::util::run(); }\n}\n",
        );
        let syms = symbols(&x);
        for want in [
            "VERSION const true",
            "Id type true",
            "S struct false",
            "T struct true",
            "open method true",
            "close method false",
        ] {
            assert!(syms.iter().any(|s| s == want), "missing {want}: {syms:?}");
        }
        assert!(x.has_tests);
        let items = &x.rust_items;
        assert!(items.contains(&rust_item(RustItemKind::Mod, &[], "util", 3)));
        assert!(items.contains(&rust_item(RustItemKind::Mod, &["inline"], "nested", 4)));
        assert!(
            !items
                .iter()
                .any(|i| i.kind == RustItemKind::Mod && i.text == "inline")
        );
        assert!(items.contains(&rust_item(RustItemKind::Use, &["inline"], "super::util", 4)));
        for p in ["crate::a", "crate::b::c", "crate::b::d", "crate"] {
            assert!(
                items.contains(&rust_item(RustItemKind::Use, &[], p, 5)),
                "missing {p}: {items:?}"
            );
        }
        assert!(items.contains(&rust_item(RustItemKind::Use, &[], "super::*", 6)));
        assert!(
            items.contains(&rust_item(
                RustItemKind::Path,
                &["tests"],
                "crate::util::run",
                22
            )),
            "inline scoped_identifier path missing: {items:?}"
        );
        let open = x.symbols.iter().find(|s| s.name == "open").unwrap();
        assert_eq!(open.signature, "pub fn open( a: usize, b: usize, ) -> Self");
        let skel = x.skeleton.as_deref().unwrap();
        assert!(skel.contains("pub const VERSION: u32;"), "{skel}");
        assert!(skel.contains("pub type Id = usize;"), "{skel}");
        assert!(skel.contains("pub count: usize"), "{skel}");
        assert!(!skel.contains("secret: bool"), "{skel}");
        assert!(skel.contains("impl T {"), "{skel}");
        assert!(skel.contains("pub fn open("), "{skel}");
        assert!(!skel.contains("it_works"), "{skel}");
    }

    #[test]
    fn python_and_go_extract_symbols_skeletons_and_imports() {
        let py = run(
            Lang::Python,
            "from typing import TYPE_CHECKING\nfrom . import sibling\nif TYPE_CHECKING:\n    from pkg import views\ndef public(\n    x: int,\n) -> int:\n    return x\n\ndef _private():\n    pass\n\nclass Model:\n    def save(self):\n        pass\n",
        );
        assert_eq!(
            symbols(&py),
            [
                "public function true",
                "_private function false",
                "Model class true",
                "save method true"
            ]
        );
        assert!(
            py.python_items
                .iter()
                .any(|i| i.level == 1 && i.names == ["sibling"] && !i.type_only && i.line == 2),
            "{:?}",
            py.python_items
        );
        assert!(
            py.python_items
                .iter()
                .any(|i| i.module == "pkg" && i.names == ["views"] && i.type_only && i.line == 4),
            "{:?}",
            py.python_items
        );
        let py_skel = py.skeleton.as_deref().unwrap();
        assert!(
            py_skel.contains("def public( x: int, ) -> int:"),
            "{py_skel}"
        );
        assert!(
            py_skel.contains("class Model:\n  def save(self):"),
            "{py_skel}"
        );

        let go = run(
            Lang::Go,
            "package p\n\nimport (\n    \"fmt\"\n    \"example.com/app/internal/auth\"\n)\n\ntype Server struct {\n    Port int\n    secret string\n}\n\nfunc Exported(a int) error { return nil }\nfunc internal() {}\n",
        );
        let go_syms = symbols(&go);
        assert!(
            go_syms.contains(&"Server struct true".to_string()),
            "{go_syms:?}"
        );
        assert!(
            go_syms.contains(&"Exported function true".to_string()),
            "{go_syms:?}"
        );
        assert!(
            go_syms.contains(&"internal function false".to_string()),
            "{go_syms:?}"
        );
        assert_eq!(go.go_items.len(), 2);
        assert_eq!(go.go_items[0].path, "fmt");
        assert_eq!(go.go_items[1].path, "example.com/app/internal/auth");
        let go_skel = go.skeleton.as_deref().unwrap();
        assert!(go_skel.contains("Port int"), "{go_skel}");
        assert!(!go_skel.contains("secret string"), "{go_skel}");
        assert!(go_skel.contains("func Exported(a int) error"), "{go_skel}");
        assert!(!go_skel.contains("return nil"), "{go_skel}");
    }
}
