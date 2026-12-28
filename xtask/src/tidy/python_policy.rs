use anyhow::{Result, anyhow, bail};
use serde::Deserialize;

use super::git_live_files;
use crate::repo_root;

const PYTHON_SUPPRESSION_TERMS: [&str; 4] = ["noqa", "type:ignore", "pyright:", "pylint:"];

fn python_suppression_comments(
    parser: &mut tree_sitter::Parser,
    source: &str,
) -> Result<Vec<String>> {
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| anyhow!("tree-sitter-python returned no tree"))?;
    let mut found = Vec::new();
    let mut cursor = tree.root_node().walk();
    loop {
        let node = cursor.node();
        if node.kind() == "comment" {
            let text = node.utf8_text(source.as_bytes())?;
            let compact = text
                .chars()
                .filter(|character| !character.is_whitespace())
                .collect::<String>()
                .to_lowercase();
            if PYTHON_SUPPRESSION_TERMS
                .iter()
                .any(|term| compact.contains(term))
            {
                found.push(format!("{}: {text}", node.start_position().row + 1));
            }
        } else if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return Ok(found);
            }
        }
    }
}

#[test]
fn python_files_are_type_checked_and_hold_no_suppression_comments() -> Result<()> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct PyrightConfig {
        include: Vec<String>,
        venv_path: String,
        venv: String,
        extra_paths: Vec<String>,
        enable_type_ignore_comments: bool,
    }
    let root = repo_root()?;
    let pyright: PyrightConfig =
        serde_json::from_str(&std::fs::read_to_string(root.join("pyrightconfig.json"))?)?;
    let mut problems = Vec::new();
    if pyright.enable_type_ignore_comments {
        problems.push("pyrightconfig.json: enableTypeIgnoreComments must be false".to_string());
    }
    if pyright.venv_path != "target/python"
        || pyright.venv != "venv"
        || pyright.extra_paths != ["target/python/hermes-imports"]
    {
        problems.push(
            "pyrightconfig.json: use target/python/venv and the pinned target/python/hermes-imports packages"
                .to_string(),
        );
    }
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_python::LANGUAGE.into())?;
    let tracked = git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    for path in tracked
        .iter()
        .filter(|path| path.ends_with(".py") || path.ends_with(".pyi"))
    {
        if !pyright
            .include
            .iter()
            .any(|dir| path.starts_with(&format!("{dir}/")))
        {
            problems.push(format!(
                "{path}: no pyrightconfig.json include entry covers this file, so Pyright does not check it"
            ));
        }
        let source = std::fs::read_to_string(root.join(path))?;
        for hit in python_suppression_comments(&mut parser, &source)? {
            problems.push(format!(
                "{path}:{hit}: a suppression comment hides a Ruff or Pyright finding; fix the cause"
            ));
        }
    }
    if !problems.is_empty() {
        bail!("{}", problems.join("\n"));
    }
    Ok(())
}

#[test]
fn python_suppression_guard_reads_comments_and_not_strings() -> Result<()> {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_python::LANGUAGE.into())?;
    for refused in [
        "import os  # noqa: F401\n",
        "import os  # NOQA\n",
        "value = 1  # type: ignore\n",
        "value = 1  # type:ignore[assignment]\n",
        "value = 1  # pyright: ignore\n",
        "#pyright: basic\nvalue = 1\n",
        "value = 1  # pylint: disable=invalid-name\n",
    ] {
        let found = python_suppression_comments(&mut parser, refused)?;
        if found.len() != 1 {
            bail!("expected one suppression comment in {refused:?}, found {found:?}");
        }
    }
    for allowed in [
        "value = \"# noqa\"\n",
        "value = '''\n# pyright: ignore\n'''\n",
        "value = 1\n",
    ] {
        let found = python_suppression_comments(&mut parser, allowed)?;
        if !found.is_empty() {
            bail!("expected no suppression comment in {allowed:?}, found {found:?}");
        }
    }
    Ok(())
}
