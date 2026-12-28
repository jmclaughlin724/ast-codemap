use anyhow::Result;
use tree_sitter::{Language, Node, Query, QueryCursor, StreamingIterator};

use super::slice;
use crate::facts::{ImportBinding, Lines, PythonItem};

pub(super) struct PythonQueries {
    import_stmt: Query,
    import_from: Query,
    test_fn: Query,
}

impl PythonQueries {
    pub(super) fn new(python_lang: &Language) -> Result<PythonQueries> {
        Ok(PythonQueries {
            import_stmt: Query::new(python_lang, "(import_statement) @imp")?,
            import_from: Query::new(python_lang, "(import_from_statement) @from")?,
            test_fn: Query::new(
                python_lang,
                "(function_definition name: (identifier) @name)",
            )?,
        })
    }
}

pub(super) fn is_direct_py_class_body(node: Node<'_>) -> bool {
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

pub(super) fn extract_python_queries(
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
    fn python_extracts_symbols_and_imports() -> Result<()> {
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
}
