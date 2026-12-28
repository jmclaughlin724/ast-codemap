use anyhow::Result;
use tree_sitter::{Language, Node, Query, QueryCursor, StreamingIterator};

use super::slice;
use crate::facts::{GoItem, Indirection, IndirectionKind, Lines, SymbolKind};

pub(super) struct GoQueries {
    import_spec: Query,
    embed_comment: Query,
    package_clause: Query,
}

impl GoQueries {
    pub(super) fn new(go_lang: &Language) -> Result<GoQueries> {
        Ok(GoQueries {
            import_spec: Query::new(go_lang, "(import_spec path: (_) @path)")?,
            embed_comment: Query::new(go_lang, "(comment) @comment")?,
            package_clause: Query::new(go_lang, "(package_clause (package_identifier) @pkg)")?,
        })
    }
}

pub(super) fn go_node_kind(node: Node<'_>) -> Option<SymbolKind> {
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

pub(super) fn extract_go_queries(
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use anyhow::{Result, bail};

    use crate::{
        facts::Extracted,
        lang::tags::{Configs, Worker, extract},
        repo::Lang,
    };

    fn symbols(x: &Extracted) -> Vec<String> {
        x.symbols
            .iter()
            .map(|s| format!("{} {} {}", s.name, s.kind, s.exported))
            .collect()
    }

    #[test]
    fn go_extracts_symbols_and_imports() -> Result<()> {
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
}
