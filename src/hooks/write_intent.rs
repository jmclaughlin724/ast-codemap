use std::{
    collections::HashMap,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use anyhow::{Context, Result, anyhow, bail};
use etalii_lark::{Lark, Node, Tree};

use crate::{
    generated::{
        antigravity_hooks::{
            AntigravityCallMcpToolArgs, AntigravityEditFileArgs, AntigravityRunCommandArgs,
            AntigravityToolCall, AntigravityWriteFileArgs,
        },
        claude_code_tools::{
            BashInput, FileEditInput, FileWriteInput, MonitorInput, NotebookEditInput,
        },
        codex_tools::CodexCommandToolInput,
        hermes_hooks::{
            HermesExecuteCodeArgs, HermesPatchArgs, HermesTerminalArgs, HermesWriteFileArgs,
        },
    },
    repo::Repo,
};

use super::{
    apply_simultaneous_edits, dedup_paths,
    mcp_args::{McpWriteAnalysis, mcp_write_analysis},
    read_existing_for_append,
    shell::{ShellProblem, powershell_write_analysis, python_write_analysis, shell_write_analysis},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntentProblem {
    Shell(ShellProblem),
    InvalidEdit { path: PathBuf, detail: String },
}

impl std::fmt::Display for IntentProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IntentProblem::Shell(p) => write!(f, "{p}"),
            IntentProblem::InvalidEdit { path, detail } => {
                write!(f, "invalid edit payload for {}: {detail}", path.display())
            }
        }
    }
}

#[derive(Default)]
pub struct WriteIntent {
    pub read_only: bool,
    pub direct_file: Option<PathBuf>,
    pub targets: Vec<PathBuf>,
    pub removed_paths: Vec<PathBuf>,
    pub proposed_contents: Vec<(PathBuf, String)>,
    pub problems: Vec<IntentProblem>,
}

impl WriteIntent {
    pub(super) fn has_proposal(&self) -> bool {
        !self.targets.is_empty()
            || !self.proposed_contents.is_empty()
            || !self.removed_paths.is_empty()
            || !self.problems.is_empty()
    }
}

impl From<McpWriteAnalysis> for WriteIntent {
    fn from(mcp: McpWriteAnalysis) -> Self {
        Self {
            read_only: mcp.read_only,
            direct_file: None,
            targets: mcp.targets,
            removed_paths: mcp.removed_paths,
            proposed_contents: mcp.proposed_contents,
            problems: mcp
                .invalid_edit
                .into_iter()
                .map(|(path, detail)| IntentProblem::InvalidEdit { path, detail })
                .collect(),
        }
    }
}

const APPLY_PATCH_GRAMMAR: &str = include_str!("../../schemas/codex-apply-patch.lark");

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

#[cfg(test)]
mod tests {
    use super::{codex_write_intent, hermes_write_intent};
    use anyhow::{Result, anyhow};
    use serde_json::json;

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

#[derive(Clone, Copy)]
enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }
}

struct SourceLine {
    text: String,
    ending: Option<LineEnding>,
}

struct SourceFile {
    lines: Vec<SourceLine>,
    preferred_ending: LineEnding,
}

impl SourceFile {
    fn parse(contents: &str) -> Self {
        let mut lines = Vec::new();
        let mut preferred_ending = None;
        let mut line_start = 0usize;
        let mut cursor = 0usize;
        let bytes = contents.as_bytes();
        while cursor < bytes.len() {
            let (ending, ending_len) = match bytes.get(cursor) {
                Some(b'\r') if bytes.get(cursor + 1) == Some(&b'\n') => (LineEnding::CrLf, 2),
                Some(b'\r') => (LineEnding::Cr, 1),
                Some(b'\n') => (LineEnding::Lf, 1),
                _ => {
                    cursor += 1;
                    continue;
                }
            };
            preferred_ending.get_or_insert(ending);
            if let Some(slice) = contents.get(line_start..cursor) {
                lines.push(SourceLine {
                    text: slice.to_owned(),
                    ending: Some(ending),
                });
            }
            cursor += ending_len;
            line_start = cursor;
        }
        if line_start < contents.len()
            && let Some(slice) = contents.get(line_start..)
        {
            lines.push(SourceLine {
                text: slice.to_owned(),
                ending: None,
            });
        }
        Self {
            lines,
            preferred_ending: preferred_ending.unwrap_or(LineEnding::Lf),
        }
    }

    fn line_texts(&self) -> Vec<String> {
        self.lines.iter().map(|line| line.text.clone()).collect()
    }

    fn apply_replacements(&mut self, replacements: &[(usize, usize, Vec<String>)]) -> Option<()> {
        let mut source_lines = std::mem::take(&mut self.lines).into_iter();
        let mut new_lines = Vec::new();
        let mut source_index = 0usize;
        for (start_idx, old_len, new_segment) in replacements {
            let skip = start_idx.checked_sub(source_index)?;
            new_lines.extend(source_lines.by_ref().take(skip));
            for _ in source_lines.by_ref().take(*old_len) {}
            new_lines.extend(new_segment.iter().map(|text| SourceLine {
                text: text.clone(),
                ending: Some(self.preferred_ending),
            }));
            source_index = start_idx.checked_add(*old_len)?;
        }
        new_lines.extend(source_lines);
        for line in &mut new_lines {
            line.ending.get_or_insert(self.preferred_ending);
        }
        self.lines = new_lines;
        Some(())
    }

    fn into_contents(self) -> String {
        let mut contents = String::new();
        for line in self.lines {
            contents.push_str(&line.text);
            if let Some(ending) = line.ending {
                contents.push_str(ending.as_str());
            }
        }
        contents
    }
}

#[derive(Default)]
struct PatchChunk {
    anchor: Option<String>,
    old_lines: Vec<String>,
    new_lines: Vec<String>,
    context_line_indices: Vec<(usize, usize)>,
    has_lines: bool,
    eof: bool,
}

fn normalise_patch_line(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| match c {
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
            | '\u{2212}' => '-',
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
            '\u{00A0}' | '\u{2002}' | '\u{2003}' | '\u{2004}' | '\u{2005}' | '\u{2006}'
            | '\u{2007}' | '\u{2008}' | '\u{2009}' | '\u{200A}' | '\u{202F}' | '\u{205F}'
            | '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}

fn seek_sequence(lines: &[String], pattern: &[String], start: usize, eof: bool) -> Option<usize> {
    if pattern.is_empty() {
        return Some(start);
    }
    let max_start = lines.len().checked_sub(pattern.len())?;
    let search_start = if eof { max_start.max(start) } else { start };
    if search_start > max_start {
        return None;
    }
    for i in search_start..=max_start {
        if lines.get(i..i + pattern.len()) == Some(pattern) {
            return Some(i);
        }
    }
    for i in search_start..=max_start {
        if lines.get(i..i + pattern.len()).is_some_and(|window| {
            window
                .iter()
                .zip(pattern)
                .all(|(lhs, rhs)| lhs.trim_end() == rhs.trim_end())
        }) {
            return Some(i);
        }
    }
    for i in search_start..=max_start {
        if lines.get(i..i + pattern.len()).is_some_and(|window| {
            window
                .iter()
                .zip(pattern)
                .all(|(lhs, rhs)| lhs.trim() == rhs.trim())
        }) {
            return Some(i);
        }
    }
    for i in search_start..=max_start {
        if lines.get(i..i + pattern.len()).is_some_and(|window| {
            window
                .iter()
                .zip(pattern)
                .all(|(lhs, rhs)| normalise_patch_line(lhs) == normalise_patch_line(rhs))
        }) {
            return Some(i);
        }
    }
    None
}

fn extract_patch_chunks(change_tree: &Tree, source: &str) -> Result<Vec<PatchChunk>> {
    let mut chunks: Vec<PatchChunk> = Vec::new();
    for child in &change_tree.children {
        let Node::Tree(sub) = child else {
            continue;
        };
        match sub.data.as_str() {
            "change_context" => {
                let start = sub
                    .meta()
                    .container_start_pos
                    .context("missing hunk start")?;
                let end = sub.meta().container_end_pos.context("missing hunk end")?;
                let header = source
                    .get(start..end)
                    .context("invalid hunk span")?
                    .trim_end_matches('\n');
                chunks.push(PatchChunk {
                    anchor: match header {
                        "@@" => None,
                        _ => Some(
                            header
                                .strip_prefix("@@ ")
                                .context("invalid hunk context")?
                                .to_owned(),
                        ),
                    },
                    ..PatchChunk::default()
                });
            }
            "eof_line" => {
                chunks.last_mut().context("EOF without a hunk")?.eof = true;
            }
            "change_line" => {
                if chunks.is_empty() {
                    chunks.push(PatchChunk::default());
                }
                let raw_line = match (sub.meta().container_start_pos, sub.meta().container_end_pos)
                {
                    (Some(start), Some(end)) => source.get(start..end).ok_or_else(|| {
                        anyhow!("apply_patch change_line span {start}..{end} out of bounds")
                    })?,
                    _ => bail!("apply_patch change_line missing source span"),
                };
                let stripped = raw_line.trim_end_matches('\n');
                if let Some(chunk) = chunks.last_mut() {
                    chunk.has_lines = true;
                    if let Some(rest) = stripped.strip_prefix('+') {
                        chunk.new_lines.push(rest.to_string());
                    } else if let Some(rest) = stripped.strip_prefix('-') {
                        chunk.old_lines.push(rest.to_string());
                    } else {
                        let text = stripped.strip_prefix(' ').unwrap_or(stripped).to_string();
                        chunk
                            .context_line_indices
                            .push((chunk.old_lines.len(), chunk.new_lines.len()));
                        chunk.old_lines.push(text.clone());
                        chunk.new_lines.push(text);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(chunks)
}

fn apply_patch_chunks(existing: &str, chunks: &[PatchChunk]) -> Option<String> {
    let mut source_file = SourceFile::parse(existing);
    let original_lines = source_file.line_texts();
    let mut replacements: Vec<(usize, usize, Vec<String>)> = Vec::new();
    let mut line_index = 0usize;
    for chunk in chunks {
        if !chunk.has_lines {
            return None;
        }
        if let Some(anchor) = &chunk.anchor {
            let idx = seek_sequence(
                &original_lines,
                std::slice::from_ref(anchor),
                line_index,
                false,
            )?;
            line_index = idx + 1;
        }
        if chunk.old_lines.is_empty() {
            replacements.push((original_lines.len(), 0, chunk.new_lines.clone()));
            continue;
        }
        let mut pattern: &[String] = &chunk.old_lines;
        let mut new_slice: &[String] = &chunk.new_lines;
        let mut found = seek_sequence(&original_lines, pattern, line_index, chunk.eof);
        if found.is_none() && pattern.last().is_some_and(String::is_empty) {
            pattern = pattern.get(..pattern.len().checked_sub(1)?)?;
            if new_slice.last().is_some_and(String::is_empty) {
                new_slice = new_slice.get(..new_slice.len().checked_sub(1)?)?;
            }
            found = seek_sequence(&original_lines, pattern, line_index, chunk.eof);
        }
        let start_idx = found?;
        let mut old_start = 0usize;
        let mut new_start = 0usize;
        for &(old_context, new_context) in &chunk.context_line_indices {
            if old_context >= pattern.len() || new_context >= new_slice.len() {
                break;
            }
            if old_start != old_context || new_start != new_context {
                replacements.push((
                    start_idx + old_start,
                    old_context.checked_sub(old_start)?,
                    new_slice.get(new_start..new_context)?.to_vec(),
                ));
            }
            old_start = old_context + 1;
            new_start = new_context + 1;
        }
        if old_start != pattern.len() || new_start != new_slice.len() {
            replacements.push((
                start_idx + old_start,
                pattern.len().checked_sub(old_start)?,
                new_slice.get(new_start..)?.to_vec(),
            ));
        }
        line_index = start_idx + pattern.len();
    }
    replacements.sort_by_key(|(index, _, _)| *index);
    source_file.apply_replacements(&replacements)?;
    Some(source_file.into_contents())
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

fn resolve_codex_candidate(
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

pub fn resolve_codex_candidates(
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

#[cfg(test)]
pub fn patched_relative_paths(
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

#[cfg(test)]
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

pub fn apply_patch_write_intent(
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
    let mut active_keys: std::collections::BTreeMap<PathBuf, PathBuf> =
        std::collections::BTreeMap::new();
    let mut stack: Vec<&Tree> = vec![&tree];
    let key_for = |abs: &Path| -> Result<(PathBuf, bool)> {
        if live_fs {
            let id = crate::repo::entry_identity(abs)?;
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
                                let chunks = extract_patch_chunks(change, &normalized)?;
                                match apply_patch_chunks(&existing, &chunks) {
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
pub fn claude_edited_file(
    tool_name: &str,
    tool_input: &serde_json::Value,
) -> Result<Option<PathBuf>> {
    Ok(match tool_name {
        "NotebookEdit" => Some(
            serde_json::from_value::<NotebookEditInput>(tool_input.clone())?
                .notebook_path
                .into(),
        ),
        "Edit" => Some(
            serde_json::from_value::<FileEditInput>(tool_input.clone())?
                .file_path
                .into(),
        ),
        "Write" => Some(
            serde_json::from_value::<FileWriteInput>(tool_input.clone())?
                .file_path
                .into(),
        ),
        _ => None,
    })
}

pub(super) fn claude_shell_intent(
    cwd: &str,
    tool_name: &str,
    command: &str,
    compute_contents: bool,
) -> Result<WriteIntent> {
    let shell = match tool_name {
        "Bash" | "Monitor" => shell_write_analysis(cwd, command)?,
        "PowerShell" => powershell_write_analysis(cwd, command)?,
        _ => bail!("unsupported Claude shell {tool_name:?}"),
    };
    Ok(WriteIntent {
        read_only: shell.read_only,
        direct_file: None,
        targets: shell.targets,
        removed_paths: shell.removed_paths,
        proposed_contents: if compute_contents {
            shell.proposed_contents
        } else {
            Vec::new()
        },
        problems: shell
            .problems
            .into_iter()
            .map(IntentProblem::Shell)
            .collect(),
    })
}

pub fn claude_write_intent(
    cwd: &str,
    tool_name: &str,
    tool_input: &serde_json::Value,
    server: Option<&crate::generated::claude_code_hooks::McpServerProvenance>,
    compute_contents: bool,
) -> Result<WriteIntent> {
    match tool_name {
        "Write" => {
            let decoded: FileWriteInput = serde_json::from_value(tool_input.clone())?;
            let path = Path::new(cwd).join(&decoded.file_path);
            Ok(WriteIntent {
                read_only: false,
                direct_file: Some(path.clone()),
                targets: vec![path.clone()],
                removed_paths: Vec::new(),
                proposed_contents: vec![(path, decoded.content)],
                problems: Vec::new(),
            })
        }
        "Edit" => {
            let decoded: FileEditInput = serde_json::from_value(tool_input.clone())?;
            let path = Path::new(cwd).join(&decoded.file_path);
            let mut intent = WriteIntent {
                read_only: false,
                direct_file: Some(path.clone()),
                targets: vec![path.clone()],
                removed_paths: Vec::new(),
                proposed_contents: Vec::new(),
                problems: Vec::new(),
            };
            if compute_contents {
                if decoded.old_string.is_empty() {
                    intent.problems.push(IntentProblem::InvalidEdit {
                        path,
                        detail: "Edit `old_string` must not be empty".to_string(),
                    });
                    return Ok(intent);
                }
                let content = match std::fs::read_to_string(&path) {
                    Ok(text) => text,
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        intent.problems.push(IntentProblem::InvalidEdit {
                            path,
                            detail: "Edit targets a nonexistent file".to_string(),
                        });
                        return Ok(intent);
                    }
                    Err(err) => {
                        return Err(err).with_context(|| format!("reading {}", path.display()));
                    }
                };
                if !content.contains(&decoded.old_string) {
                    intent.problems.push(IntentProblem::InvalidEdit {
                        path,
                        detail: "Edit `old_string` does not match file contents".to_string(),
                    });
                    return Ok(intent);
                }
                let updated = if decoded.replace_all == Some(true) {
                    content.replace(&decoded.old_string, &decoded.new_string)
                } else {
                    content.replacen(&decoded.old_string, &decoded.new_string, 1)
                };
                intent.proposed_contents.push((path, updated));
            }
            Ok(intent)
        }
        "NotebookEdit" => {
            let decoded: NotebookEditInput = serde_json::from_value(tool_input.clone())?;
            let path = Path::new(cwd).join(&decoded.notebook_path);
            Ok(WriteIntent {
                read_only: false,
                direct_file: Some(path.clone()),
                targets: vec![path],
                removed_paths: Vec::new(),
                proposed_contents: Vec::new(),
                problems: Vec::new(),
            })
        }
        "Bash" | "PowerShell" => {
            let decoded: BashInput = serde_json::from_value(tool_input.clone())?;
            claude_shell_intent(cwd, tool_name, &decoded.command, compute_contents)
        }
        "Monitor" => {
            let decoded: MonitorInput = serde_json::from_value(tool_input.clone())?;
            match decoded.command.as_deref() {
                Some(cmd) => claude_shell_intent(cwd, tool_name, cmd, compute_contents),
                None => Ok(WriteIntent {
                    read_only: true,
                    ..WriteIntent::default()
                }),
            }
        }
        "REPL" => Ok(WriteIntent::default()),
        name if name.starts_with("mcp__") => {
            let (namespace, operation) =
                super::mcp_args::claude_mcp_endpoint(name, server, compute_contents);
            Ok(mcp_write_analysis(cwd, namespace, operation, tool_input, compute_contents)?.into())
        }
        other => bail!("unsupported Claude tool {other:?} in edit hook"),
    }
}

pub fn codex_write_intent(
    repo: Option<&Repo>,
    cwd: &str,
    workspace_cwd: Option<&str>,
    tool_name: &str,
    tool_input: &serde_json::Value,
    compute_contents: bool,
) -> Result<WriteIntent> {
    match tool_name {
        "apply_patch" => {
            apply_patch_write_intent(repo, cwd, workspace_cwd, tool_input, compute_contents)
        }
        "Bash" => {
            let decoded: CodexCommandToolInput = serde::Deserialize::deserialize(tool_input)?;
            let shell = shell_write_analysis(cwd, &decoded.command)?;
            let targets = match repo {
                Some(r) => resolve_codex_candidates(r, cwd, workspace_cwd, shell.targets)?,
                None => shell.targets,
            };
            let removed_paths = match repo {
                Some(r) => resolve_codex_candidates(r, cwd, workspace_cwd, shell.removed_paths)?,
                None => shell.removed_paths,
            };
            let proposed_contents = if compute_contents {
                shell
                    .proposed_contents
                    .into_iter()
                    .map(|(p, c)| {
                        let resolved = match repo {
                            Some(r) => resolve_codex_candidate(r, cwd, workspace_cwd, p)?,
                            None => p,
                        };
                        Ok((resolved, c))
                    })
                    .collect::<Result<Vec<_>>>()?
            } else {
                Vec::new()
            };
            Ok(WriteIntent {
                read_only: shell.read_only,
                direct_file: None,
                targets,
                removed_paths,
                proposed_contents,
                problems: shell
                    .problems
                    .into_iter()
                    .map(IntentProblem::Shell)
                    .collect(),
            })
        }
        name if name.starts_with("mcp__") => {
            let mcp = WriteIntent::from(mcp_write_analysis(
                cwd,
                None,
                name,
                tool_input,
                compute_contents,
            )?);
            let targets = match repo {
                Some(r) => resolve_codex_candidates(r, cwd, workspace_cwd, mcp.targets)?,
                None => mcp.targets,
            };
            let proposed_contents = mcp
                .proposed_contents
                .into_iter()
                .map(|(p, c)| {
                    let resolved = match repo {
                        Some(r) => resolve_codex_candidate(r, cwd, workspace_cwd, p)?,
                        None => p,
                    };
                    Ok((resolved, c))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(WriteIntent {
                targets,
                removed_paths: match repo {
                    Some(r) => resolve_codex_candidates(r, cwd, workspace_cwd, mcp.removed_paths)?,
                    None => mcp.removed_paths,
                },
                proposed_contents,
                ..mcp
            })
        }
        other => bail!("unsupported Codex tool {other:?} in edit hook"),
    }
}

#[cfg(test)]
pub fn antigravity_edited_file(cwd: &str, call: &AntigravityToolCall) -> Result<Option<PathBuf>> {
    let args = serde_json::Value::Object(call.args.clone());
    let path = match call.name.as_str() {
        "edit_file" => serde_json::from_value::<AntigravityEditFileArgs>(args)?.path,
        "write_file" => serde_json::from_value::<AntigravityWriteFileArgs>(args)?.path,
        _ => return Ok(None),
    };
    Ok(Some(Path::new(cwd).join(path)))
}

pub fn antigravity_write_intent(
    cwd: &str,
    call: &AntigravityToolCall,
    compute_contents: bool,
) -> Result<WriteIntent> {
    let args = serde_json::Value::Object(call.args.clone());
    match call.name.as_str() {
        "write_file" => {
            let decoded: AntigravityWriteFileArgs = serde_json::from_value(args)?;
            let file = Path::new(cwd).join(&decoded.path);
            let mut proposed_contents = Vec::new();
            if decoded.append != Some(true)
                || (compute_contents && (file.is_absolute() || !cwd.is_empty()))
            {
                let proposed = if decoded.append == Some(true) {
                    let existing = read_existing_for_append(&file)?;
                    format!("{existing}{}", decoded.content)
                } else {
                    decoded.content
                };
                proposed_contents.push((file.clone(), proposed));
            }
            Ok(WriteIntent {
                read_only: false,
                direct_file: Some(file.clone()),
                targets: vec![file],
                removed_paths: Vec::new(),
                proposed_contents,
                problems: Vec::new(),
            })
        }
        "edit_file" => {
            let decoded: AntigravityEditFileArgs = serde_json::from_value(args)?;
            let file = Path::new(cwd).join(&decoded.path);
            let mut intent = WriteIntent {
                read_only: false,
                direct_file: Some(file.clone()),
                targets: vec![file.clone()],
                removed_paths: Vec::new(),
                proposed_contents: Vec::new(),
                problems: Vec::new(),
            };
            if compute_contents && (file.is_absolute() || !cwd.is_empty()) {
                let content = match std::fs::read_to_string(&file) {
                    Ok(text) => text,
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        intent.problems.push(IntentProblem::InvalidEdit {
                            path: file,
                            detail: "edit_file targets a nonexistent file".to_string(),
                        });
                        return Ok(intent);
                    }
                    Err(err) => {
                        return Err(err).with_context(|| format!("reading {}", file.display()));
                    }
                };
                if !decoded.edits.is_empty() {
                    match apply_simultaneous_edits(&content, &decoded.edits) {
                        Some(updated) => intent.proposed_contents.push((file, updated)),
                        None => intent.problems.push(IntentProblem::InvalidEdit {
                            path: file,
                            detail: "edit_file `Edits` contains empty, unmatched, or overlapping targets"
                                .to_string(),
                        }),
                    }
                    return Ok(intent);
                }
                let (Some(target), Some(replacement)) = (&decoded.target, &decoded.replacement)
                else {
                    intent.problems.push(IntentProblem::InvalidEdit {
                        path: file,
                        detail:
                            "edit_file requires either `Edits` or both `Target` and `Replacement`"
                                .to_string(),
                    });
                    return Ok(intent);
                };
                if target.is_empty() || !content.contains(target) {
                    intent.problems.push(IntentProblem::InvalidEdit {
                        path: file,
                        detail: "edit_file `Target` is empty or does not match file contents"
                            .to_string(),
                    });
                    return Ok(intent);
                }
                intent
                    .proposed_contents
                    .push((file, content.replace(target, replacement)));
            }
            Ok(intent)
        }
        "run_command" => {
            if call.args.is_empty() {
                if !compute_contents {
                    return Ok(WriteIntent::default());
                }
                bail!("Antigravity run_command hook payload has empty args");
            }
            let decoded: AntigravityRunCommandArgs = serde_json::from_value(args)?;
            let shell = shell_write_analysis(cwd, &decoded.command_line)?;
            Ok(WriteIntent {
                read_only: shell.read_only,
                direct_file: None,
                targets: shell.targets,
                removed_paths: shell.removed_paths,
                proposed_contents: if compute_contents {
                    shell.proposed_contents
                } else {
                    Vec::new()
                },
                problems: shell
                    .problems
                    .into_iter()
                    .map(IntentProblem::Shell)
                    .collect(),
            })
        }
        "call_mcp_tool" => {
            if call.args.is_empty() {
                if !compute_contents {
                    return Ok(WriteIntent::default());
                }
                bail!("Antigravity call_mcp_tool hook payload has empty args");
            }
            let decoded: AntigravityCallMcpToolArgs = serde_json::from_value(args)?;
            let inner = serde_json::Value::Object(decoded.arguments);
            let mcp = mcp_write_analysis(
                cwd,
                Some(&decoded.server_name),
                &decoded.tool_name,
                &inner,
                compute_contents,
            )?;
            Ok(mcp.into())
        }
        name if name.starts_with("mcp_") => {
            let mcp = mcp_write_analysis(cwd, None, name, &args, compute_contents)?;
            Ok(mcp.into())
        }
        other => bail!("unsupported Antigravity tool {other:?} in edit hook"),
    }
}

pub fn hermes_write_intent(
    cwd: &str,
    tool_name: &str,
    args: &serde_json::Value,
    compute_contents: bool,
) -> Result<WriteIntent> {
    match tool_name {
        "write_file" => {
            let decoded: HermesWriteFileArgs = serde_json::from_value(args.clone())?;
            let path = Path::new(cwd).join(&decoded.path);
            Ok(WriteIntent {
                read_only: false,
                direct_file: Some(path.clone()),
                targets: vec![path.clone()],
                removed_paths: Vec::new(),
                proposed_contents: vec![(path, decoded.content)],
                problems: Vec::new(),
            })
        }
        "patch" => {
            let decoded: HermesPatchArgs = serde_json::from_value(args.clone())?;
            if let Some(patch_text) = decoded.patch.as_deref()
                && !patch_text.trim().is_empty()
            {
                return apply_patch_write_intent(
                    None,
                    cwd,
                    None,
                    &serde_json::json!({ "command": patch_text }),
                    compute_contents,
                );
            }
            let Some(raw_path) = decoded.path.as_deref().filter(|p| !p.is_empty()) else {
                bail!("Hermes patch call requires either `patch` (V4A) or `path`");
            };
            let path = Path::new(cwd).join(raw_path);
            let mut intent = WriteIntent {
                read_only: false,
                direct_file: Some(path.clone()),
                targets: vec![path.clone()],
                removed_paths: Vec::new(),
                proposed_contents: Vec::new(),
                problems: Vec::new(),
            };
            if compute_contents {
                let (Some(old_string), Some(new_string)) =
                    (decoded.old_string.as_deref(), decoded.new_string.as_deref())
                else {
                    intent.problems.push(IntentProblem::InvalidEdit {
                        path,
                        detail: "patch replace mode requires `old_string` and `new_string`"
                            .to_string(),
                    });
                    return Ok(intent);
                };
                if old_string.is_empty() {
                    intent.problems.push(IntentProblem::InvalidEdit {
                        path,
                        detail: "patch `old_string` must not be empty".to_string(),
                    });
                    return Ok(intent);
                }
                let content = match std::fs::read_to_string(&path) {
                    Ok(text) => text,
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        intent.problems.push(IntentProblem::InvalidEdit {
                            path,
                            detail: "patch targets a nonexistent file".to_string(),
                        });
                        return Ok(intent);
                    }
                    Err(err) => {
                        return Err(err).with_context(|| format!("reading {}", path.display()));
                    }
                };
                if !content.contains(old_string) {
                    intent.problems.push(IntentProblem::InvalidEdit {
                        path,
                        detail: "patch `old_string` does not match file contents".to_string(),
                    });
                    return Ok(intent);
                }
                let updated = if decoded.replace_all == Some(true) {
                    content.replace(old_string, new_string)
                } else {
                    content.replacen(old_string, new_string, 1)
                };
                intent.proposed_contents.push((path, updated));
            }
            Ok(intent)
        }
        "terminal" => {
            let decoded: HermesTerminalArgs = serde_json::from_value(args.clone())?;
            let effective_cwd = decoded
                .workdir
                .as_deref()
                .filter(|d| !d.is_empty())
                .unwrap_or(cwd);
            let shell = shell_write_analysis(effective_cwd, &decoded.command)?;
            Ok(WriteIntent {
                read_only: shell.read_only,
                direct_file: None,
                targets: shell.targets,
                removed_paths: shell.removed_paths,
                proposed_contents: if compute_contents {
                    shell.proposed_contents
                } else {
                    Vec::new()
                },
                problems: shell
                    .problems
                    .into_iter()
                    .map(IntentProblem::Shell)
                    .collect(),
            })
        }
        "execute_code" => {
            let decoded: HermesExecuteCodeArgs = serde_json::from_value(args.clone())?;
            let py = python_write_analysis(cwd, &decoded.code)?;
            Ok(WriteIntent {
                read_only: false,
                direct_file: None,
                targets: py.targets,
                removed_paths: py.removed_paths,
                proposed_contents: if compute_contents {
                    py.proposed_contents
                } else {
                    Vec::new()
                },
                problems: py.problems.into_iter().map(IntentProblem::Shell).collect(),
            })
        }
        name if name.starts_with("mcp__")
            && !name.starts_with("mcp__ast-codemap__")
            && !name.starts_with("mcp__ast_codemap__") =>
        {
            let mcp = mcp_write_analysis(cwd, None, name, args, compute_contents)?;
            Ok(mcp.into())
        }
        _ => Ok(WriteIntent::default()),
    }
}
