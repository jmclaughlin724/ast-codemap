use tree_sitter::Node;

use super::slice;
use crate::facts::RustInlineMod;

pub(super) fn rust_attribute<'t, 's>(
    attr_item: Node<'t>,
    src: &'s str,
) -> Option<(Node<'t>, &'s str)> {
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

pub(super) fn rust_attr_is_test(attr_item: Node<'_>, src: &str) -> bool {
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

pub(super) fn rust_path_attr(item: Node<'_>, src: &str) -> Option<String> {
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

pub(super) fn rust_inline_ancestry(mut node: Node<'_>, src: &str) -> Vec<RustInlineMod> {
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

pub(super) fn is_inside_use_declaration(mut node: Node<'_>) -> bool {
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

pub(super) fn expand_use(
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

pub(super) fn rust_macro_string_arg(tt: Node<'_>, src: &str, arg_index: usize) -> Option<String> {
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
