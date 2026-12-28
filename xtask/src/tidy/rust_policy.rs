use std::path::Path;

use anyhow::{Result, anyhow, bail};

use super::git_live_files;
use crate::repo_root;

const MAX_RUST_FILE_LINES: usize = 750;

fn rust_comment_count(root: tree_sitter::Node<'_>) -> usize {
    let mut cursor = root.walk();
    let mut count = 0;
    loop {
        if matches!(cursor.node().kind(), "line_comment" | "block_comment") {
            count += 1;
        } else if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return count;
            }
        }
    }
}

#[test]
fn rust_comments_stay_within_the_comment_budget() -> Result<()> {
    let root = repo_root()?;
    let budget_path = root.join("lint/comment-budget.json");
    let mut budget: std::collections::BTreeMap<String, usize> =
        serde_json::from_str(&std::fs::read_to_string(&budget_path)?)?;
    let tracked = git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into())?;
    let mut counts = std::collections::BTreeMap::new();
    for path in tracked.iter().filter(|path| path.ends_with(".rs")) {
        let source = std::fs::read_to_string(root.join(path))?;
        let tree = parser
            .parse(&source, None)
            .ok_or_else(|| anyhow!("tree-sitter-rust returned no tree for {path}"))?;
        counts.insert(path.clone(), rust_comment_count(tree.root_node()));
    }
    let update = std::env::var_os("CODEMAP_UPDATE_COMMENT_BUDGET").is_some();
    let mut problems = Vec::new();
    for (path, allowed) in &budget {
        if !tracked.contains(path) {
            problems.push(format!(
                "{path} has a budget entry but git tracks no such file"
            ));
        }
        if *allowed == 0 {
            problems.push(format!("{path} has a budget entry of 0; remove the entry"));
        }
    }
    for (path, count) in &counts {
        let allowed = budget.get(path).copied().unwrap_or(0);
        if *count > allowed {
            problems.push(format!(
                "{path} holds {count} comments and the budget allows {allowed}: delete the new comments, putting a decision in docs/adr/ and a workaround in an issue"
            ));
        } else if *count < allowed {
            if update {
                if *count == 0 {
                    budget.remove(path);
                } else {
                    budget.insert(path.clone(), *count);
                }
            } else {
                problems.push(format!(
                    "{path} holds {count} comments and the budget allows {allowed}: lower the entry (rerun with CODEMAP_UPDATE_COMMENT_BUDGET=1)"
                ));
            }
        }
    }
    if update {
        std::fs::write(
            &budget_path,
            format!("{}\n", serde_json::to_string_pretty(&budget)?),
        )?;
    }
    if !problems.is_empty() {
        bail!("lint/comment-budget.json:\n{}", problems.join("\n"));
    }
    Ok(())
}

#[test]
fn no_untyped_json_get_in_src() -> Result<()> {
    let root = repo_root()?;
    let live_src = git_live_files(
        root,
        &["ls-files", "-co", "--exclude-standard", "-z", "src/"],
    )?;
    let mut violations = Vec::new();
    for rel in live_src.iter().filter(|p| p.ends_with(".rs")) {
        let text = std::fs::read_to_string(root.join(rel))?;
        for (idx, line) in text.lines().enumerate() {
            if line.contains(".get(\"") {
                violations.push(format!("{rel}:{}: untyped .get(\"...\") lookup", idx + 1));
            }
        }
    }
    if !violations.is_empty() {
        bail!(
            "untyped JSON string-key .get(\"...\") found in src/:\n{}",
            violations.join("\n")
        );
    }
    Ok(())
}

fn rust_policy_call_callee<'a>(node: tree_sitter::Node<'a>, source: &'a str) -> Option<&'a str> {
    let fn_node = node.child_by_field_name("function")?;
    if fn_node.kind() == "generic_function" {
        return fn_node
            .child_by_field_name("function")?
            .utf8_text(source.as_bytes())
            .ok();
    }
    fn_node.utf8_text(source.as_bytes()).ok()
}

fn rust_policy_is_fallible_callee(callee: &str) -> bool {
    let compact: String = callee.chars().filter(|c| !c.is_whitespace()).collect();
    [
        "serde_json::from_str",
        "serde_json::from_slice",
        "serde_json::from_reader",
        "serde_json::from_value",
        "toml::from_str",
        "fs::read_to_string",
        "fs::read",
        "fs::metadata",
        "fs::write",
        "fs::remove_file",
        "fs::rename",
        "fs::create_dir_all",
    ]
    .iter()
    .any(|suffix| {
        compact == *suffix
            || compact == format!("std::{suffix}")
            || compact.ends_with(&format!("::{suffix}"))
    })
}

fn rust_policy_in_test_or_drop(node: tree_sitter::Node<'_>, source: &str) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        if parent.kind() == "impl_item"
            && parent
                .child_by_field_name("trait")
                .and_then(|t| t.utf8_text(source.as_bytes()).ok())
                == Some("Drop")
        {
            return true;
        }
        if matches!(parent.kind(), "mod_item" | "function_item") {
            let mut sibling = parent.prev_named_sibling();
            while let Some(attr) = sibling {
                if attr.kind() != "attribute_item" {
                    break;
                }
                if let Ok(text) = attr.utf8_text(source.as_bytes()) {
                    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                    if compact.contains("cfg(test)") || compact == "#[test]" {
                        return true;
                    }
                }
                sibling = attr.prev_named_sibling();
            }
        }
        current = parent.parent();
    }
    false
}

fn rust_policy_let_is_wildcard(node: tree_sitter::Node<'_>, source: &str) -> bool {
    if let Some(pat) = node.child_by_field_name("pattern") {
        return pat.utf8_text(source.as_bytes()).ok() == Some("_");
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|c| c.utf8_text(source.as_bytes()).ok() == Some("_"))
}

#[test]
fn rust_and_launcher_policy_invariants() -> Result<()> {
    let root = repo_root()?;
    let live_rs = git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    let mut parser = tree_sitter::Parser::new();
    let rust_lang: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
    parser.set_language(&rust_lang)?;
    let mut violations = Vec::new();
    for rel in live_rs.iter().filter(|p| p.ends_with(".rs")) {
        let content = std::fs::read_to_string(root.join(rel))?;
        let Some(tree) = parser.parse(&content, None) else {
            bail!("tree-sitter-rust failed to parse {rel}");
        };
        let is_src = rel.starts_with("src/");
        if is_src
            && let Some(name) = Path::new(rel).file_name().and_then(|n| n.to_str())
            && matches!(
                name,
                "shared.rs" | "common.rs" | "utils.rs" | "util.rs" | "helpers.rs" | "misc.rs"
            )
        {
            violations.push(format!(
                "{rel}: generic Rust module name {name:?} hides ownership; name the module after the domain it owns"
            ));
        }
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            let line = node.start_position().row + 1;
            match node.kind() {
                "inner_attribute_item" => {
                    let mut cursor = node.walk();
                    if let Some(attr) = node
                        .named_children(&mut cursor)
                        .find(|c| c.kind() == "attribute")
                        && attr
                            .named_child(0)
                            .and_then(|n| n.utf8_text(content.as_bytes()).ok())
                            == Some("allow")
                    {
                        violations.push(format!(
                            "{rel}:{line}: Rust inner allow attribute disallowed"
                        ));
                    }
                }
                "use_declaration" => {
                    let mut cursor = node.walk();
                    if node.named_children(&mut cursor).any(|c| {
                        c.kind() == "visibility_modifier"
                            && c.utf8_text(content.as_bytes()).ok() != Some("pub")
                    }) {
                        violations.push(format!(
                            "{rel}:{line}: Rust restricted-visibility re-export disallowed"
                        ));
                    }
                }
                "use_as_clause" => {
                    if let Some(alias) = node
                        .child_by_field_name("alias")
                        .and_then(|n| n.utf8_text(content.as_bytes()).ok())
                        && alias != "_"
                    {
                        violations.push(format!("{rel}:{line}: Rust use rename alias disallowed"));
                    }
                }
                "let_declaration"
                    if is_src
                        && rust_policy_let_is_wildcard(node, &content)
                        && !rust_policy_in_test_or_drop(node, &content)
                        && node.child_by_field_name("value").is_some_and(|v| {
                            matches!(v.kind(), "call_expression" | "await_expression")
                        }) =>
                {
                    violations.push(format!(
                        "{rel}:{line}: silent error/result discard via `let _ =` disallowed"
                    ));
                }
                "call_expression" if is_src && !rust_policy_in_test_or_drop(node, &content) => {
                    if let Some(fn_node) = node.child_by_field_name("function")
                        && fn_node.kind() == "field_expression"
                        && let Some(method) = fn_node
                            .child_by_field_name("field")
                            .and_then(|f| f.utf8_text(content.as_bytes()).ok())
                        && matches!(
                            method,
                            "unwrap_or_default" | "unwrap_or" | "unwrap_or_else" | "ok"
                        )
                        && let Some(receiver) = fn_node.child_by_field_name("value")
                        && receiver.kind() == "call_expression"
                        && let Some(callee) = rust_policy_call_callee(receiver, &content)
                        && rust_policy_is_fallible_callee(callee)
                    {
                        violations.push(format!(
                            "{rel}:{line}: swallowing `{callee}` errors via `.{method}(...)` disallowed"
                        ));
                    }
                }
                _ => {}
            }
            let mut cursor = node.walk();
            let children: Vec<tree_sitter::Node<'_>> = node.named_children(&mut cursor).collect();
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        }
    }
    for host in ["claude", "codex", "antigravity", "hermes"] {
        let launcher = format!("{host}/ast-codemap/scripts/codemap");
        let codemap_sh = std::fs::read_to_string(root.join(&launcher))?;
        if codemap_sh.contains("HOME:-/tmp") {
            violations.push(format!("{launcher}: unsafe /tmp HOME fallback"));
        }
    }
    if !violations.is_empty() {
        bail!("policy invariant violations:\n{}", violations.join("\n"));
    }
    Ok(())
}

fn find_rust_glob_imports(
    rel: &str,
    content: &str,
    parser: &mut tree_sitter::Parser,
) -> Result<Vec<String>> {
    let Some(tree) = parser.parse(content, None) else {
        bail!("tree-sitter-rust failed to parse {rel}");
    };
    let mut violations = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.kind() == "use_wildcard" {
            let line = node.start_position().row + 1;
            violations.push(format!("{rel}:{line}: wildcard glob import disallowed"));
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    Ok(violations)
}

#[test]
fn no_glob_imports_in_rust_tests() -> Result<()> {
    let root = repo_root()?;
    let live_rs = git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into())?;
    let mut violations = Vec::new();
    for rel in live_rs.iter().filter(|p| p.ends_with(".rs")) {
        let content = std::fs::read_to_string(root.join(rel))?;
        violations.extend(find_rust_glob_imports(rel, &content, &mut parser)?);
    }
    if !violations.is_empty() {
        bail!("Rust glob imports disallowed:\n{}", violations.join("\n"));
    }
    Ok(())
}

#[test]
fn glob_import_guard_rejects_wildcards() -> Result<()> {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into())?;
    for bad in [
        "use super::*;\n",
        "use std::collections::{self, *};\n",
        "#[cfg(test)]\nmod tests {\n    use crate::foo::*;\n}\n",
    ] {
        let hits = find_rust_glob_imports("probe.rs", bad, &mut parser)?;
        if hits.is_empty() {
            bail!("expected glob import guard to reject:\n{bad}");
        }
    }
    let clean = find_rust_glob_imports(
        "clean.rs",
        "use std::path::{Path, PathBuf};\nfn mul(a: usize, b: usize) -> usize { a * b }\n",
        &mut parser,
    )?;
    if !clean.is_empty() {
        bail!("unexpected glob import finding on clean code: {clean:?}");
    }
    Ok(())
}

#[test]
fn codemap_boundaries_cover_child_module_dirs() -> Result<()> {
    let root = repo_root()?;
    let cfg_path = root.join(".codemap.toml");
    let cfg = codemap::repo::Config::parse(&cfg_path, &std::fs::read_to_string(&cfg_path)?)?;
    let mut violations = Vec::new();
    for rule in &cfg.boundaries {
        for (field, patterns) in [("from", &rule.from), ("deny", &rule.deny)] {
            for pat in patterns {
                let Some(stem) = pat.strip_suffix(".rs") else {
                    continue;
                };
                if root.join(stem).is_dir() {
                    let glob = format!("{stem}/**");
                    if !patterns.iter().any(|entry| entry == &glob) {
                        violations.push(format!(
                            ".codemap.toml boundary {:?} {field} lists {pat:?} without {glob:?}",
                            rule.name
                        ));
                    }
                }
            }
        }
    }
    if !violations.is_empty() {
        bail!(
            "boundary child-directory coverage gaps:\n{}",
            violations.join("\n")
        );
    }
    Ok(())
}

#[test]
fn rust_files_place_tests_at_bottom_and_respect_size_budget() -> Result<()> {
    let root = repo_root()?;
    let live_rs = git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into())?;
    let mut violations = Vec::new();
    for rel in live_rs.iter().filter(|p| {
        p.ends_with(".rs")
            && (p.starts_with("src/") || p.starts_with("tests/") || p.starts_with("xtask/"))
    }) {
        let content = std::fs::read_to_string(root.join(rel))?;
        let lines = content.lines().count();
        if lines > MAX_RUST_FILE_LINES {
            violations.push(format!(
                "{rel}: {lines} lines exceeds the {MAX_RUST_FILE_LINES}-line file budget"
            ));
        }
        if !rel.starts_with("src/") {
            continue;
        }
        let Some(tree) = parser.parse(&content, None) else {
            bail!("tree-sitter-rust failed to parse {rel}");
        };
        let mut cursor = tree.root_node().walk();
        let mut saw_test_mod = false;
        for child in tree.root_node().named_children(&mut cursor) {
            if child.kind() == "attribute_item" {
                continue;
            }
            let is_cfg_test_mod = child.kind() == "mod_item" && {
                let mut attr = child.prev_named_sibling();
                let mut found = false;
                while let Some(prev) = attr {
                    if prev.kind() != "attribute_item" {
                        break;
                    }
                    if let Ok(text) = prev.utf8_text(content.as_bytes())
                        && text
                            .chars()
                            .filter(|c| !c.is_whitespace())
                            .collect::<String>()
                            .contains("cfg(test)")
                    {
                        found = true;
                        break;
                    }
                    attr = prev.prev_named_sibling();
                }
                found
            };
            if is_cfg_test_mod {
                saw_test_mod = true;
            } else if saw_test_mod {
                let line = child.start_position().row + 1;
                violations.push(format!(
                    "{rel}:{line}: production item appears after #[cfg(test)] mod"
                ));
            }
        }
    }
    if !violations.is_empty() {
        bail!(
            "Rust structure and file-size violations:\n{}",
            violations.join("\n")
        );
    }
    Ok(())
}
