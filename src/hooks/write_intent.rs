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
        codex_tools::{CodexApplyPatchToolInput, CodexBashToolInput},
        hermes_hooks::{
            HermesExecuteCodeArgs, HermesPatchArgs, HermesTerminalArgs, HermesWriteFileArgs,
        },
    },
    repo::Repo,
};

use super::{
    apply_simultaneous_edits, dedup_paths,
    mcp_args::mcp_write_analysis,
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

enum PatchChangeLine {
    Context(String),
    Remove(String),
    Add(String),
}

struct PatchChunk {
    lines: Vec<PatchChangeLine>,
}

fn extract_patch_chunks(change_tree: &Tree, source: &str) -> Result<Vec<PatchChunk>> {
    let mut chunks: Vec<PatchChunk> = Vec::new();
    for child in &change_tree.children {
        let Node::Tree(sub) = child else {
            continue;
        };
        match sub.data.as_str() {
            "change_context" => {
                chunks.push(PatchChunk { lines: Vec::new() });
            }
            "change_line" => {
                if chunks.is_empty() {
                    chunks.push(PatchChunk { lines: Vec::new() });
                }
                let raw_line = match (sub.meta().container_start_pos, sub.meta().container_end_pos)
                {
                    (Some(start), Some(end)) => source.get(start..end).ok_or_else(|| {
                        anyhow!("apply_patch change_line span {start}..{end} out of bounds")
                    })?,
                    _ => bail!("apply_patch change_line missing source span"),
                };
                let stripped = raw_line.trim_end_matches('\n');
                let entry = if let Some(rest) = stripped.strip_prefix('+') {
                    PatchChangeLine::Add(rest.to_string())
                } else if let Some(rest) = stripped.strip_prefix('-') {
                    PatchChangeLine::Remove(rest.to_string())
                } else if let Some(rest) = stripped.strip_prefix(' ') {
                    PatchChangeLine::Context(rest.to_string())
                } else {
                    PatchChangeLine::Context(stripped.to_string())
                };
                if let Some(chunk) = chunks.last_mut() {
                    chunk.lines.push(entry);
                }
            }
            _ => {}
        }
    }
    Ok(chunks)
}

fn apply_patch_chunks(existing: &str, chunks: &[PatchChunk]) -> Option<String> {
    let trailing_nl = existing.ends_with('\n');
    let mut lines: Vec<String> = existing.lines().map(str::to_string).collect();
    let mut cursor = 0usize;
    for chunk in chunks {
        if chunk.lines.is_empty() {
            continue;
        }
        let pattern: Vec<&str> = chunk
            .lines
            .iter()
            .filter_map(|l| match l {
                PatchChangeLine::Context(s) | PatchChangeLine::Remove(s) => Some(s.as_str()),
                PatchChangeLine::Add(_) => None,
            })
            .collect();
        let replacement: Vec<String> = chunk
            .lines
            .iter()
            .filter_map(|l| match l {
                PatchChangeLine::Context(s) | PatchChangeLine::Add(s) => Some(s.clone()),
                PatchChangeLine::Remove(_) => None,
            })
            .collect();
        if pattern.is_empty() {
            let insert_at = cursor.min(lines.len());
            let count = replacement.len();
            lines.splice(insert_at..insert_at, replacement);
            cursor = insert_at + count;
            continue;
        }
        let find_from = |start: usize| -> Option<usize> {
            if pattern.len() > lines.len() {
                return None;
            }
            (start..=lines.len() - pattern.len()).find(|&idx| {
                pattern
                    .iter()
                    .enumerate()
                    .all(|(off, pat)| lines[idx + off] == *pat)
            })
        };
        let pos = find_from(cursor).or_else(|| find_from(0))?;
        let count = replacement.len();
        lines.splice(pos..pos + pattern.len(), replacement);
        cursor = pos + count;
    }
    let mut out = lines.join("\n");
    if (trailing_nl || !out.is_empty()) && !out.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

fn resolve_codex_path(
    repo: Option<&Repo>,
    cwd: &str,
    workspace_cwd: Option<&str>,
    rel: &str,
) -> Result<PathBuf> {
    let from_cwd = Path::new(cwd).join(rel);
    if let Some(repo) = repo {
        if repo.relative_or_uncreated(&from_cwd)?.is_some() {
            return Ok(from_cwd);
        }
        if let Some(ws) = workspace_cwd
            && !ws.is_empty()
        {
            let from_ws = Path::new(ws).join(rel);
            if repo.relative_or_uncreated(&from_ws)?.is_some() {
                return Ok(from_ws);
            }
        }
    }
    Ok(from_cwd)
}

fn resolve_codex_candidate(
    repo: &Repo,
    cwd: &str,
    workspace_cwd: Option<&str>,
    path: PathBuf,
) -> Result<PathBuf> {
    if repo.relative_or_uncreated(&path)?.is_some() {
        return Ok(path);
    }
    if let Ok(rel) = path.strip_prefix(cwd)
        && let Some(ws) = workspace_cwd
        && !ws.is_empty()
    {
        let from_ws = Path::new(ws).join(rel);
        if repo.relative_or_uncreated(&from_ws)?.is_some() {
            return Ok(from_ws);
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

#[cfg(test)]
pub fn patched_relative_paths(
    tool_name: &str,
    tool_input: &serde_json::Value,
) -> Result<Vec<String>> {
    if tool_name != "apply_patch" {
        return Ok(Vec::new());
    }
    let decoded: CodexApplyPatchToolInput = serde_json::from_value(tool_input.clone())
        .context("apply_patch tool_input has no string `command`")?;
    let normalized = decoded.command.replace("\r\n", "\n");
    let tree = apply_patch_parser()?
        .parse(&normalized)
        .map_err(|e| anyhow!("parsing Codex apply_patch via apply_patch.lark: {e}"))?;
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
    let decoded: CodexApplyPatchToolInput = serde_json::from_value(tool_input.clone())
        .context("apply_patch tool_input has no string `command`")?;
    let normalized = decoded.command.replace("\r\n", "\n");
    let tree = apply_patch_parser()?
        .parse(&normalized)
        .map_err(|e| anyhow!("parsing Codex apply_patch via apply_patch.lark: {e}"))?;
    let mut intent = WriteIntent::default();
    let mut staged: HashMap<PathBuf, String> = HashMap::new();
    let mut staged_order: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<&Tree> = vec![&tree];
    while let Some(node) = stack.pop() {
        match node.data.as_str() {
            "add_hunk" => {
                if let Some(rel) = first_filename(node) {
                    let abs = resolve_codex_path(repo, cwd, workspace_cwd, &rel)?;
                    intent.targets.push(abs.clone());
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
                        if !staged.contains_key(&abs) {
                            staged_order.push(abs.clone());
                        }
                        staged.insert(abs, content);
                    }
                }
            }
            "delete_hunk" => {
                if let Some(rel) = first_filename(node) {
                    let abs = resolve_codex_path(repo, cwd, workspace_cwd, &rel)?;
                    intent.targets.push(abs.clone());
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
                    let dst_abs = match move_rel {
                        Some(m) => {
                            let dest = resolve_codex_path(repo, cwd, workspace_cwd, &m)?;
                            intent.targets.push(dest.clone());
                            intent.removed_paths.push(src_abs.clone());
                            dest
                        }
                        None => src_abs.clone(),
                    };
                    if compute_contents {
                        let existing = match staged.get(&src_abs) {
                            Some(prev) => prev.clone(),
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
                        if !staged.contains_key(&dst_abs) {
                            staged_order.push(dst_abs.clone());
                        }
                        staged.insert(dst_abs, updated);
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
    intent.targets = dedup_paths(intent.targets);
    intent.removed_paths = dedup_paths(intent.removed_paths);
    for path in staged_order {
        if let Some(content) = staged.remove(&path) {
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

pub fn claude_write_intent(
    cwd: &str,
    tool_name: &str,
    tool_input: &serde_json::Value,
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
        "Bash" => {
            let decoded: BashInput = serde_json::from_value(tool_input.clone())?;
            let shell = shell_write_analysis(cwd, &decoded.command)?;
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
        "PowerShell" => {
            let decoded: BashInput = serde_json::from_value(tool_input.clone())?;
            let shell = powershell_write_analysis(cwd, &decoded.command)?;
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
        "Monitor" => {
            let decoded: MonitorInput = serde_json::from_value(tool_input.clone())?;
            match decoded.command.as_deref() {
                Some(cmd) => {
                    let shell = shell_write_analysis(cwd, cmd)?;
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
                None => Ok(WriteIntent::default()),
            }
        }
        "REPL" => Ok(WriteIntent::default()),
        name if name.starts_with("mcp__") => {
            let mcp = mcp_write_analysis(cwd, None, name, tool_input, compute_contents)?;
            Ok(WriteIntent {
                read_only: mcp.read_only,
                direct_file: None,
                targets: mcp.targets,
                removed_paths: mcp.removed_paths,
                proposed_contents: mcp.proposed_contents,
                problems: Vec::new(),
            })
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
            let decoded: CodexBashToolInput = serde_json::from_value(tool_input.clone())?;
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
            let mcp = mcp_write_analysis(cwd, None, name, tool_input, compute_contents)?;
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
                read_only: mcp.read_only,
                direct_file: None,
                targets,
                removed_paths: match repo {
                    Some(r) => resolve_codex_candidates(r, cwd, workspace_cwd, mcp.removed_paths)?,
                    None => mcp.removed_paths,
                },
                proposed_contents,
                problems: Vec::new(),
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
            Ok(WriteIntent {
                read_only: mcp.read_only,
                direct_file: None,
                targets: mcp.targets,
                removed_paths: mcp.removed_paths,
                proposed_contents: mcp.proposed_contents,
                problems: Vec::new(),
            })
        }
        name if name.starts_with("mcp_") => {
            let mcp = mcp_write_analysis(cwd, None, name, &args, compute_contents)?;
            Ok(WriteIntent {
                read_only: mcp.read_only,
                direct_file: None,
                targets: mcp.targets,
                removed_paths: mcp.removed_paths,
                proposed_contents: mcp.proposed_contents,
                problems: Vec::new(),
            })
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
            Ok(WriteIntent {
                read_only: mcp.read_only,
                direct_file: None,
                targets: mcp.targets,
                removed_paths: mcp.removed_paths,
                proposed_contents: mcp.proposed_contents,
                problems: Vec::new(),
            })
        }
        _ => Ok(WriteIntent::default()),
    }
}
