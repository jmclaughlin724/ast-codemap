use std::{
    collections::{BTreeMap, HashMap},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use anyhow::{Context, Result, anyhow, bail};
use etalii_lark::{Lark, Node, Tree};

use crate::{generated::codex_tools::CodexCommandToolInput, hooks::dedup_paths, repo::Repo};

use super::{IntentProblem, WriteIntent};

const APPLY_PATCH_GRAMMAR: &str = include_str!("../../../schemas/codex-apply-patch.lark");

fn apply_patch_parser() -> Result<&'static Lark> {
    static PARSER: OnceLock<std::result::Result<Lark, String>> = OnceLock::new();
    PARSER
        .get_or_init(|| {
            let grammar = APPLY_PATCH_GRAMMAR.replace("/(.*)/", "/(.+)/?");
            Lark::builder(grammar)
                .propagate_positions(true)
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| anyhow!("building apply_patch.lark parser: {e}"))
}

fn tree_tokens(tree: &Tree) -> String {
    let mut out = String::new();
    for child in &tree.children {
        match child {
            Node::Token(tok) => out.push_str(&tok.value),
            Node::Tree(sub) => out.push_str(&tree_tokens(sub)),
            Node::Missing => {}
        }
    }
    out
}

fn first_filename(tree: &Tree) -> Option<String> {
    if tree.data == "filename" {
        return Some(tree_tokens(tree));
    }
    for child in &tree.children {
        if let Node::Tree(sub) = child
            && let Some(found) = first_filename(sub)
        {
            return Some(found);
        }
    }
    None
}

fn resolve_codex_path(
    repo: Option<&Repo>,
    cwd: &str,
    workspace_cwd: Option<&str>,
    rel: &str,
) -> Result<PathBuf> {
    let from_cwd = Path::new(cwd).join(rel);
    if let Some(repo) = repo {
        return resolve_codex_candidate(repo, cwd, workspace_cwd, from_cwd);
    }
    Ok(from_cwd)
}

pub(super) fn resolve_codex_candidate(
    repo: &Repo,
    cwd: &str,
    workspace_cwd: Option<&str>,
    path: PathBuf,
) -> Result<PathBuf> {
    if let Some(rel) = repo.relative_or_uncreated(&path)? {
        return Ok(repo.root.join(rel));
    }
    if let Ok(rel) = path.strip_prefix(cwd)
        && let Some(ws) = workspace_cwd
        && !ws.is_empty()
    {
        let from_ws = Path::new(ws).join(rel);
        if let Some(rel) = repo.relative_or_uncreated(&from_ws)? {
            return Ok(repo.root.join(rel));
        }
    }
    Ok(path)
}

pub(super) fn resolve_codex_candidates(
    repo: &Repo,
    cwd: &str,
    workspace_cwd: Option<&str>,
    candidates: Vec<PathBuf>,
) -> Result<Vec<PathBuf>> {
    Ok(dedup_paths(
        candidates
            .into_iter()
            .map(|path| resolve_codex_candidate(repo, cwd, workspace_cwd, path))
            .collect::<Result<Vec<_>>>()?,
    ))
}

fn parse_codex_patch(tool_input: &serde_json::Value) -> Result<(String, Tree)> {
    let decoded: CodexCommandToolInput = serde::Deserialize::deserialize(tool_input)
        .context("apply_patch tool_input has no string `command`")?;
    let normalized = decoded.command.replace("\r\n", "\n");
    let tree = apply_patch_parser()?
        .parse(&normalized)
        .map_err(|e| anyhow!("parsing Codex apply_patch via apply_patch.lark: {e}"))?;
    Ok((normalized, tree))
}

pub(super) fn apply_patch_write_intent(
    repo: Option<&Repo>,
    cwd: &str,
    workspace_cwd: Option<&str>,
    tool_input: &serde_json::Value,
    compute_contents: bool,
) -> Result<WriteIntent> {
    let (normalized, tree) = parse_codex_patch(tool_input)?;
    let live_fs = match std::fs::symlink_metadata(cwd) {
        Ok(meta) => meta.is_dir(),
        Err(_) => false,
    };
    let mut intent = WriteIntent::default();
    let mut staged: HashMap<PathBuf, (PathBuf, String)> = HashMap::new();
    let mut staged_order: Vec<PathBuf> = Vec::new();
    let mut active_keys: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let mut stack: Vec<&Tree> = vec![&tree];
    let key_for = |abs: &Path| -> Result<(PathBuf, bool)> {
        if live_fs {
            let id = crate::repo::fs_identity::entry_identity(abs)?;
            Ok((id.key, id.non_dir_ancestor))
        } else {
            Ok((abs.to_path_buf(), false))
        }
    };
    while let Some(node) = stack.pop() {
        match node.data.as_str() {
            "add_hunk" => {
                if let Some(rel) = first_filename(node) {
                    let abs = resolve_codex_path(repo, cwd, workspace_cwd, &rel)?;
                    intent.targets.push(abs.clone());
                    let (key, non_dir) = key_for(&abs)?;
                    if non_dir {
                        intent.problems.push(IntentProblem::InvalidEdit {
                            path: abs,
                            detail: "apply_patch adds file under a non-directory ancestor"
                                .to_string(),
                        });
                        continue;
                    }
                    if active_keys.contains_key(&key) {
                        intent.problems.push(IntentProblem::InvalidEdit {
                            path: abs,
                            detail: "apply_patch adds colliding path twice".to_string(),
                        });
                        continue;
                    }
                    active_keys.insert(key.clone(), abs.clone());
                    if compute_contents {
                        let mut added_lines = Vec::new();
                        for child in &node.children {
                            if let Node::Tree(sub) = child
                                && sub.data == "line"
                            {
                                let body = match (
                                    sub.meta().container_start_pos,
                                    sub.meta().container_end_pos,
                                ) {
                                    (Some(start), Some(end)) => {
                                        let raw_line =
                                            normalized.get(start..end).ok_or_else(|| {
                                                anyhow!(
                                                    "apply_patch add_hunk span {start}..{end} out of bounds"
                                                )
                                            })?;
                                        let trimmed = raw_line.trim_end_matches('\n');
                                        trimmed.strip_prefix('+').ok_or_else(|| {
                                            anyhow!(
                                                "apply_patch add_hunk line missing '+' prefix: {trimmed:?}"
                                            )
                                        })?
                                    }
                                    _ => bail!("apply_patch add_hunk line missing source span"),
                                };
                                added_lines.push(body.to_string());
                            }
                        }
                        let mut content = added_lines.join("\n");
                        if !content.is_empty() {
                            content.push('\n');
                        }
                        if !staged.contains_key(&key) {
                            staged_order.push(key.clone());
                        }
                        staged.insert(key, (abs, content));
                    }
                }
            }
            "delete_hunk" => {
                if let Some(rel) = first_filename(node) {
                    let abs = resolve_codex_path(repo, cwd, workspace_cwd, &rel)?;
                    intent.targets.push(abs.clone());
                    let (key, _) = key_for(&abs)?;
                    active_keys.remove(&key);
                    staged.remove(&key);
                    intent.removed_paths.push(abs);
                }
            }
            "update_hunk" => {
                let mut src_rel: Option<String> = None;
                let mut move_rel: Option<String> = None;
                let mut change_node: Option<&Tree> = None;
                for child in &node.children {
                    if let Node::Tree(sub) = child {
                        match sub.data.as_str() {
                            "filename" if src_rel.is_none() => src_rel = Some(tree_tokens(sub)),
                            "change_move" => move_rel = first_filename(sub),
                            "change" => change_node = Some(sub),
                            _ => {}
                        }
                    }
                }
                if let Some(rel) = src_rel {
                    let src_abs = resolve_codex_path(repo, cwd, workspace_cwd, &rel)?;
                    intent.targets.push(src_abs.clone());
                    let (src_key, _) = key_for(&src_abs)?;
                    let dst_abs = match move_rel {
                        Some(m) => {
                            let dest = resolve_codex_path(repo, cwd, workspace_cwd, &m)?;
                            intent.targets.push(dest.clone());
                            intent.removed_paths.push(src_abs.clone());
                            dest
                        }
                        None => src_abs.clone(),
                    };
                    let (dst_key, dst_non_dir) = key_for(&dst_abs)?;
                    if dst_non_dir {
                        intent.problems.push(IntentProblem::InvalidEdit {
                            path: dst_abs,
                            detail: "apply_patch targets a non-directory ancestor".to_string(),
                        });
                        continue;
                    }
                    if dst_key != src_key {
                        active_keys.remove(&src_key);
                    }
                    active_keys.insert(dst_key.clone(), dst_abs.clone());
                    if compute_contents {
                        let existing = match staged.get(&src_key) {
                            Some((_, prev)) => prev.clone(),
                            None => match std::fs::read_to_string(&src_abs) {
                                Ok(text) => text,
                                Err(err) if err.kind() == ErrorKind::NotFound => {
                                    intent.problems.push(IntentProblem::InvalidEdit {
                                        path: src_abs.clone(),
                                        detail: "apply_patch updates a nonexistent file"
                                            .to_string(),
                                    });
                                    continue;
                                }
                                Err(err) => {
                                    return Err(err)
                                        .with_context(|| format!("reading {}", src_abs.display()));
                                }
                            },
                        };
                        let updated = match change_node {
                            Some(change) => {
                                let chunks =
                                    super::patch_apply::extract_patch_chunks(change, &normalized)?;
                                match super::patch_apply::apply_patch_chunks(&existing, &chunks) {
                                    Some(patched) => patched,
                                    None => {
                                        intent.problems.push(IntentProblem::InvalidEdit {
                                            path: dst_abs.clone(),
                                            detail: "apply_patch hunk did not match file contents"
                                                .to_string(),
                                        });
                                        continue;
                                    }
                                }
                            }
                            None => existing,
                        };
                        if dst_key != src_key {
                            staged.remove(&src_key);
                        }
                        if !staged.contains_key(&dst_key) {
                            staged_order.push(dst_key.clone());
                        }
                        staged.insert(dst_key, (dst_abs, updated));
                    }
                }
            }
            _ => {
                for child in node.children.iter().rev() {
                    if let Node::Tree(sub) = child {
                        stack.push(sub);
                    }
                }
            }
        }
    }
    for (key, abs) in &active_keys {
        if key
            .ancestors()
            .skip(1)
            .any(|anc| active_keys.contains_key(anc))
        {
            intent.problems.push(IntentProblem::InvalidEdit {
                path: abs.clone(),
                detail: "apply_patch file collides with parent path".to_string(),
            });
        }
    }
    intent.targets = dedup_paths(intent.targets);
    intent.removed_paths = dedup_paths(intent.removed_paths);
    for key in staged_order {
        if let Some((path, content)) = staged.remove(&key) {
            intent.proposed_contents.push((path, content));
        }
    }
    Ok(intent)
}

#[cfg(test)]
mod tests {
    use anyhow::{Result, anyhow, bail};
    use etalii_lark::{Node, Tree};
    use serde_json::json;

    use crate::{
        generated::codex_pre_tool_use_input::PreToolUseCommandInput,
        hooks::{
            parse,
            write_intent::{codex_write_intent, hermes_write_intent},
        },
    };

    use super::{parse_codex_patch, tree_tokens};

    fn collect_patch_filenames(tree: &Tree, out: &mut Vec<String>) {
        if tree.data == "filename" {
            out.push(tree_tokens(tree));
            return;
        }
        for child in &tree.children {
            if let Node::Tree(sub) = child {
                collect_patch_filenames(sub, out);
            }
        }
    }

    fn patched_relative_paths(
        tool_name: &str,
        tool_input: &serde_json::Value,
    ) -> Result<Vec<String>> {
        if tool_name != "apply_patch" {
            return Ok(Vec::new());
        }
        let (_, tree) = parse_codex_patch(tool_input)?;
        let mut files = Vec::new();
        collect_patch_filenames(&tree, &mut files);
        Ok(files)
    }

    #[test]
    fn codex_apply_patch_names_each_patched_file() -> Result<()> {
        let input: PreToolUseCommandInput = parse(
            r#"{"session_id":"s","turn_id":"t","transcript_path":null,"cwd":"/r","hook_event_name":"PreToolUse","model":"gpt","permission_mode":"default","tool_name":"apply_patch","tool_use_id":"u","tool_input":{"command":"*** Begin Patch\n*** Add File: new.ts\n+x\n*** Update File: src/a.ts\n@@\n-y\n+z\n*** Delete File: old.ts\n*** End Patch\n"}}"#,
        )?;
        let files = patched_relative_paths(&input.tool_name, &input.tool_input)?;
        if files != ["new.ts", "src/a.ts", "old.ts"] {
            bail!("unexpected patched files: {files:?}");
        }
        if patched_relative_paths("apply_patch", &json!({})).is_ok() {
            bail!("an apply_patch input without `command` was accepted");
        }
        let quoted = json!({"command": "*** Begin Patch\n*** Update File: a.ts\n*** Move to: b.ts\n@@\n+*** Add File: fake.ts\n-*** Update File: quoted.ts\n *** Delete File: context.ts\n*** End Patch\n"});
        let files = patched_relative_paths("apply_patch", &quoted)?;
        if files != ["a.ts", "b.ts"] {
            bail!("grammar must ignore quoted markers inside hunk content: {files:?}");
        }
        let invalid = json!({"command": "*** Add File: stray.ts\n+x\n"});
        if patched_relative_paths("apply_patch", &invalid).is_ok() {
            bail!("a malformed patch without Begin/End markers must be rejected");
        }
        Ok(())
    }

    #[test]
    fn patch_anchors_and_order_preserve_proposed_bytes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let cwd = root
            .path()
            .to_str()
            .ok_or_else(|| anyhow!("non-UTF8 fixture"))?;
        let file = root.path().join("sample.txt");
        let original = "first\nsame\nsecond\nsame\n";
        std::fs::write(&file, original)?;
        for (changes, expected) in [
            ("@@ second\n-same\n+new", Some("first\nsame\nsecond\nnew\n")),
            (
                "@@\n-same\n+new\n*** End of File",
                Some("first\nsame\nsecond\nnew\n"),
            ),
            ("@@ missing\n-same\n+new", None),
            ("@@\n+more", Some("first\nsame\nsecond\nsame\nmore\n")),
            (
                "@@ first\n-same\n+x\n@@ second\n-same\n+y",
                Some("first\nx\nsecond\ny\n"),
            ),
            ("@@ second\n-same\n+x\n@@\n-first\n+y", None),
            ("@@ second\n-missing\n+x", None),
        ] {
            let patch =
                format!("*** Begin Patch\n*** Update File: sample.txt\n{changes}\n*** End Patch\n");
            for intent in [
                codex_write_intent(
                    None,
                    cwd,
                    None,
                    "apply_patch",
                    &json!({"command":patch}),
                    true,
                )?,
                hermes_write_intent(cwd, "patch", &json!({"patch":patch}), true)?,
            ] {
                assert_eq!(intent.problems.is_empty(), expected.is_some(), "{patch}");
                assert_eq!(
                    intent.proposed_contents,
                    expected
                        .map(|text| (file.clone(), text.to_owned()))
                        .into_iter()
                        .collect::<Vec<_>>(),
                    "{patch}"
                );
            }
        }
        assert_eq!(std::fs::read_to_string(file)?, original);
        Ok(())
    }

    #[test]
    fn patch_fuzzy_unicode_crlf_and_trailing_blank_lines_match_codex() -> Result<()> {
        let root = tempfile::tempdir()?;
        let cwd = root
            .path()
            .to_str()
            .ok_or_else(|| anyhow!("non-UTF8 fixture"))?;

        let fuzzy_file = root.path().join("fuzzy.ts");
        let fuzzy_original = "function demo() {\n    const label = \u{201C}foo\u{2014}bar\u{201D};\u{00A0}\n    const value = 1;\n}\n";
        std::fs::write(&fuzzy_file, fuzzy_original)?;
        let fuzzy_patch = "*** Begin Patch\n*** Update File: fuzzy.ts\n@@ function demo() {\n const label = \"foo-bar\";\n-  const value = 1;\n+    const value = 2;\n*** End Patch\n";
        let fuzzy_expected = "function demo() {\n    const label = \u{201C}foo\u{2014}bar\u{201D};\u{00A0}\n    const value = 2;\n}\n";
        for intent in [
            codex_write_intent(
                None,
                cwd,
                None,
                "apply_patch",
                &json!({"command": fuzzy_patch}),
                true,
            )?,
            hermes_write_intent(cwd, "patch", &json!({"patch": fuzzy_patch}), true)?,
        ] {
            assert!(intent.problems.is_empty(), "{:?}", intent.problems);
            assert_eq!(
                intent.proposed_contents,
                vec![(fuzzy_file.clone(), fuzzy_expected.to_owned())]
            );
        }

        let crlf_file = root.path().join("crlf.txt");
        std::fs::write(&crlf_file, "first\r\nsame\r\n")?;
        let crlf_patch =
            "*** Begin Patch\n*** Update File: crlf.txt\n@@\n first\n-same\n+next\n*** End Patch\n";
        for intent in [
            codex_write_intent(
                None,
                cwd,
                None,
                "apply_patch",
                &json!({"command": crlf_patch}),
                true,
            )?,
            hermes_write_intent(cwd, "patch", &json!({"patch": crlf_patch}), true)?,
        ] {
            assert!(intent.problems.is_empty(), "{:?}", intent.problems);
            assert_eq!(
                intent.proposed_contents,
                vec![(crlf_file.clone(), "first\r\nnext\r\n".to_owned())]
            );
        }

        let blank_file = root.path().join("blank.txt");
        std::fs::write(&blank_file, "first\nsame\n\n")?;
        let blank_patch = "*** Begin Patch\n*** Update File: blank.txt\n@@\n first\n-same\n+next\n*** End Patch\n";
        let blank_intent = codex_write_intent(
            None,
            cwd,
            None,
            "apply_patch",
            &json!({"command": blank_patch}),
            true,
        )?;
        assert!(
            blank_intent.problems.is_empty(),
            "{:?}",
            blank_intent.problems
        );
        assert_eq!(
            blank_intent.proposed_contents,
            vec![(blank_file, "first\nnext\n\n".to_owned())]
        );

        let eof_file = root.path().join("eof.txt");
        std::fs::write(&eof_file, "alpha\nbeta\n")?;
        let eof_patch = "*** Begin Patch\n*** Update File: eof.txt\n@@\n alpha\n-beta\n+gamma\n \n*** End of File\n*** End Patch\n";
        let eof_intent = codex_write_intent(
            None,
            cwd,
            None,
            "apply_patch",
            &json!({"command": eof_patch}),
            true,
        )?;
        assert!(eof_intent.problems.is_empty(), "{:?}", eof_intent.problems);
        assert_eq!(
            eof_intent.proposed_contents,
            vec![(eof_file, "alpha\ngamma\n".to_owned())]
        );
        Ok(())
    }
}
