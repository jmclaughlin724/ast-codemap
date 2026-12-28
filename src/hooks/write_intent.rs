mod host_tools;
mod patch_apply;
mod v4a_patch;

use std::{io::ErrorKind, path::PathBuf};

use anyhow::{Context, Result};

use crate::{generated::antigravity_hooks::AntigravityToolCall, repo::Repo};

use super::{mcp_args::McpWriteAnalysis, shell::ShellProblem};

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

pub(super) fn apply_single_file_replace(
    intent: &mut WriteIntent,
    path: PathBuf,
    tool_label: &str,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
) -> Result<()> {
    if old_string.is_empty() {
        intent.problems.push(IntentProblem::InvalidEdit {
            path,
            detail: format!("{tool_label} `old_string` must not be empty"),
        });
        return Ok(());
    }
    let content = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            intent.problems.push(IntentProblem::InvalidEdit {
                path,
                detail: format!("{tool_label} targets a nonexistent file"),
            });
            return Ok(());
        }
        Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
    };
    if !content.contains(old_string) {
        intent.problems.push(IntentProblem::InvalidEdit {
            path,
            detail: format!("{tool_label} `old_string` does not match file contents"),
        });
        return Ok(());
    }
    let updated = if replace_all {
        content.replace(old_string, new_string)
    } else {
        content.replacen(old_string, new_string, 1)
    };
    intent.proposed_contents.push((path, updated));
    Ok(())
}

pub(super) fn claude_shell_intent(
    cwd: &str,
    tool_name: &str,
    command: &str,
    compute_contents: bool,
) -> Result<WriteIntent> {
    host_tools::claude_shell_intent(cwd, tool_name, command, compute_contents)
}

pub fn claude_write_intent(
    cwd: &str,
    tool_name: &str,
    tool_input: &serde_json::Value,
    server: Option<&crate::generated::claude_code_hooks::McpServerProvenance>,
    compute_contents: bool,
) -> Result<WriteIntent> {
    host_tools::claude_write_intent(cwd, tool_name, tool_input, server, compute_contents)
}

pub fn codex_write_intent(
    repo: Option<&Repo>,
    cwd: &str,
    workspace_cwd: Option<&str>,
    tool_name: &str,
    tool_input: &serde_json::Value,
    compute_contents: bool,
) -> Result<WriteIntent> {
    host_tools::codex_write_intent(
        repo,
        cwd,
        workspace_cwd,
        tool_name,
        tool_input,
        compute_contents,
    )
}

pub fn antigravity_write_intent(
    cwd: &str,
    call: &AntigravityToolCall,
    compute_contents: bool,
) -> Result<WriteIntent> {
    host_tools::antigravity_write_intent(cwd, call, compute_contents)
}

pub fn hermes_write_intent(
    cwd: &str,
    tool_name: &str,
    args: &serde_json::Value,
    compute_contents: bool,
) -> Result<WriteIntent> {
    host_tools::hermes_write_intent(cwd, tool_name, args, compute_contents)
}
