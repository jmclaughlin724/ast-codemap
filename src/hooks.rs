mod antigravity;
mod antigravity_queue;
mod claude;
mod codex;
mod hermes;
mod mcp_args;
pub mod policy;
mod shell;
mod write_intent;

use std::{
    collections::BTreeSet,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;

use crate::{
    generated::antigravity_hooks::AntigravityEditFileEdit,
    lang::Extractors,
    repo::{CONFIG_FILE, LOCAL_CONFIG_FILE, MissingConfig, Repo},
    store::Store,
};

pub const CONTEXT_LIMIT: usize = 10_000;
pub(crate) const SESSION_START_LIMIT: usize = 2_400;
pub(crate) const SESSION_START_MAX_MANIFESTS: usize = 6;
pub(crate) const HOOK_SEEN_ROWS: i64 = 10_000;

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum HookAgent {
    #[default]
    #[value(help = "Claude Code hook JSON wire format (default)")]
    Claude,
    #[value(help = "OpenAI Codex CLI hook JSON wire format")]
    Codex,
    #[value(
        help = "Google Antigravity command hook JSON wire format (`session-start`, `pre-invocation`, `pre-edit`, `post-edit`, and `post-invocation`)"
    )]
    Antigravity,
    #[value(
        help = "Hermes Agent native plugin hook JSON wire format (`session-start`, `user-prompt-submit`, `pre-edit`, `post-edit`, `pre-compact`, `post-compact`, and `session-end`)"
    )]
    Hermes,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    #[value(help = "SessionStart: refresh the index and describe the repository")]
    SessionStart,
    #[value(help = "SessionStart (async): bring commit history up to date")]
    History,
    #[value(
        help = "UserPromptSubmit: inject canonical owners and blast-radius context for paths and symbols referenced in the prompt"
    )]
    UserPromptSubmit,
    #[value(
        help = "SubagentStart: inject repository map and canonical-owner orientation into subagents before their first prompt"
    )]
    SubagentStart,
    #[value(
        help = "PreInvocation (Antigravity): refresh stale index on turn start, inject debounced context for referenced paths/symbols or post-compaction state, and drain queued notes"
    )]
    PreInvocation,
    #[value(
        help = "PreToolUse: fail-closed multi-file pre-write validation (config, boundaries, cycles, parse errors, duplicates, single-owner rules, re-exports, glob imports, indirect imports, pass-through wrappers, dynamic shell targets) plus blast-radius/divert context"
    )]
    PreEdit,
    #[value(
        help = "PreSkillShellCommand (Claude Code): fail-closed AST validation of shell commands embedded inside skills and slash commands"
    )]
    PreSkillShellCommand,
    #[value(
        help = "PostToolUse: re-sync changed files on disk and report newly introduced structural, parse, or duplicate problems"
    )]
    PostEdit,
    #[value(
        help = "PostToolUseFailure (Claude Code): re-sync after failed tool calls that may leave partial writes on disk and report introduced problems"
    )]
    PostToolUseFailure,
    #[value(
        help = "PostToolBatch (Claude Code): single atomic multi-file sync and verification after a parallel tool batch completes"
    )]
    PostToolBatch,
    #[value(
        help = "PostInvocation (Antigravity): inject queued post-edit diagnostics as a system message"
    )]
    PostInvocation,
    #[value(help = "PreCompact: clear hook_seen deduplication state before context compaction")]
    PreCompact,
    #[value(help = "PostCompact: clear hook_seen deduplication state after context compaction")]
    PostCompact,
    #[value(
        help = "CwdChanged (Claude Code): return updated FileChanged watchPaths for the new working directory"
    )]
    CwdChanged,
    #[value(help = "DirectoryAdded (Claude Code): sync newly added repository directories")]
    DirectoryAdded,
    #[value(
        help = "FileChanged (async): re-sync after HEAD or a watched configuration file changes"
    )]
    FileChanged,
    #[value(help = "SessionEnd: forget the session's PreToolUse notes")]
    SessionEnd,
}

pub(crate) fn bounded(lines: impl IntoIterator<Item = String>, limit: usize) -> String {
    let mut out = String::new();
    let mut out_len = 0;
    for line in lines {
        let line_len = line.chars().count();
        let extra = if out.is_empty() {
            line_len
        } else {
            line_len + 1
        };
        if out_len + extra > limit {
            if out.is_empty() && limit > 0 {
                const SUFFIX: &str = "... (truncated)";
                let suffix_len = SUFFIX.chars().count();
                if limit > suffix_len {
                    out.extend(line.chars().take(limit - suffix_len));
                    out.push_str(SUFFIX);
                } else {
                    out.extend(line.chars().take(limit));
                }
            }
            break;
        }
        if !out.is_empty() {
            out.push('\n');
            out_len += 1;
        }
        out.push_str(&line);
        out_len += line_len;
    }
    out
}

pub(crate) fn bounded_text(text: &str, limit: usize) -> String {
    bounded(text.lines().map(str::to_string), limit)
}

pub(crate) fn joined(items: &[String], budget: usize) -> String {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if !out.is_empty() && out.chars().count() + item.chars().count() + 2 > budget {
            return format!("{out}, and {} more", items.len() - i);
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(item);
    }
    out
}

pub(crate) fn parse<T: DeserializeOwned>(raw: &str) -> Result<T> {
    serde_json::from_str(raw).context("parsing hook input")
}

pub(crate) enum Configured {
    Repo(Box<Repo>),
    None,
    InvalidConfig {
        config: Option<PathBuf>,
        message: String,
    },
}

pub(crate) fn configured(cwd: impl AsRef<Path>) -> Result<Configured> {
    configured_with(cwd, false)
}

pub(crate) fn configured_with(cwd: impl AsRef<Path>, readonly: bool) -> Result<Configured> {
    let p = cwd.as_ref();
    let discovered = if readonly {
        Repo::discover_readonly(p)
    } else {
        Repo::discover(p)
    };
    match discovered {
        Ok(Some(repo)) => Ok(Configured::Repo(Box::new(repo))),
        Ok(None) => Ok(Configured::None),
        Err(e) if e.downcast_ref::<MissingConfig>().is_some() => Ok(Configured::None),
        Err(e) => Ok(Configured::InvalidConfig {
            config: crate::repo::config_file(p)?,
            message: format!("{e:#}"),
        }),
    }
}

pub(crate) fn codex_configured(cwd: &str, workspace_cwd: Option<&str>) -> Result<Configured> {
    codex_configured_with(cwd, workspace_cwd, false)
}

pub(crate) fn codex_configured_readonly(
    cwd: &str,
    workspace_cwd: Option<&str>,
) -> Result<Configured> {
    codex_configured_with(cwd, workspace_cwd, true)
}

fn codex_configured_with(
    cwd: &str,
    workspace_cwd: Option<&str>,
    readonly: bool,
) -> Result<Configured> {
    if let Some(ws) = workspace_cwd
        && !ws.is_empty()
    {
        match configured_with(ws, readonly)? {
            Configured::None => {}
            found => return Ok(found),
        }
    }
    configured_with(cwd, readonly)
}

pub(crate) fn context_window(session_id: &str, agent_id: Option<&str>) -> String {
    match agent_id {
        Some(agent) => format!("{session_id}/{agent}"),
        None => session_id.to_string(),
    }
}

fn clear_compacted_window(store: &mut Store, context: &str) -> Result<()> {
    store.write(|tx| {
        tx.execute("DELETE FROM hook_seen WHERE session_id = ?1", [context])?;
        Ok(())
    })
}

pub(crate) fn clear_hook_seen(store: &mut Store, context: &str) -> Result<()> {
    store.write(|tx| {
        tx.execute(
            "DELETE FROM hook_seen WHERE session_id = ?1
             OR substr(session_id, 1, length(?1) + 1) = ?1 || '/'",
            [context],
        )?;
        Ok(())
    })
}

pub(crate) fn is_config_file(path: &Path) -> bool {
    path.file_name() == Some(std::ffi::OsStr::new(CONFIG_FILE)) || path.ends_with(LOCAL_CONFIG_FILE)
}

pub(crate) fn dedup_paths(iter: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for path in iter {
        if seen.insert(path.clone()) {
            out.push(path);
        }
    }
    out
}

pub(crate) fn is_dev_null_or_fd(path: &str) -> bool {
    path.is_empty()
        || path == "-"
        || path == "/dev/null"
        || path == "/dev/stdout"
        || path == "/dev/stderr"
        || path.eq_ignore_ascii_case("nul")
        || path.eq_ignore_ascii_case("$null")
}

pub(crate) fn read_existing_for_append(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(existing) => Ok(existing),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(err).with_context(|| format!("reading {}", path.display())),
    }
}

pub(crate) fn apply_simultaneous_edits(
    content: &str,
    edits: &[AntigravityEditFileEdit],
) -> Option<String> {
    let mut matches: Vec<(usize, usize, &str)> = Vec::new();
    for edit in edits {
        if edit.target.is_empty() {
            return None;
        }
        let mut cursor = 0usize;
        let mut found_any = false;
        while let Some(offset) = content[cursor..].find(&edit.target) {
            let start = cursor + offset;
            let end = start + edit.target.len();
            matches.push((start, end, edit.replacement.as_str()));
            cursor = end;
            found_any = true;
        }
        if !found_any {
            return None;
        }
    }
    matches.sort_by_key(|(start, _, _)| *start);
    for pair in matches.windows(2) {
        if pair[1].0 < pair[0].1 {
            return None;
        }
    }
    let mut out = String::with_capacity(content.len());
    let mut cursor = 0usize;
    for (start, end, replacement) in matches {
        out.push_str(&content[cursor..start]);
        out.push_str(replacement);
        cursor = end;
    }
    out.push_str(&content[cursor..]);
    Some(out)
}

pub fn run(
    agent: HookAgent,
    action: Action,
    stdin: &mut impl Read,
    stdout: &mut impl Write,
) -> Result<()> {
    let ex = Extractors::new()?;
    run_with_extractors(agent, action, stdin, stdout, &ex)
}

pub fn run_with_extractors(
    agent: HookAgent,
    action: Action,
    stdin: &mut impl Read,
    stdout: &mut impl Write,
    ex: &Extractors,
) -> Result<()> {
    let mut raw = String::new();
    let read = stdin
        .read_to_string(&mut raw)
        .map(|_| ())
        .context("reading hook input");
    let response = read.and_then(|()| run_raw_with_extractors(agent, action, &raw, ex));
    match response {
        Ok(text) => stdout
            .write_all(text.as_bytes())
            .context("writing hook output"),
        Err(error) if agent == HookAgent::Antigravity => {
            antigravity::run(action, Err(error), ex, stdout)
        }
        Err(error) => Err(error),
    }
}

pub fn run_raw_with_extractors(
    agent: HookAgent,
    action: Action,
    raw: &str,
    ex: &Extractors,
) -> Result<String> {
    let mut out = Vec::new();
    match agent {
        HookAgent::Claude => claude::run(action, raw, ex, &mut out)?,
        HookAgent::Codex => codex::run(action, raw, ex, &mut out)?,
        HookAgent::Antigravity => antigravity::run(action, Ok(raw), ex, &mut out)?,
        HookAgent::Hermes => hermes::run(action, raw, ex, &mut out)?,
    }
    String::from_utf8(out).context("hook emitted non-UTF-8 output")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use anyhow::{Result, bail};

    use crate::generated::claude_code_hooks::{
        PostToolUseHookSpecificOutput, PostToolUseHookSpecificOutputHookEventName,
        SyncHookJsonOutput, SyncHookJsonOutputHookSpecificOutput,
    };

    use super::{CONTEXT_LIMIT, bounded, bounded_text, is_config_file, joined};

    #[test]
    fn bounded_stops_at_the_limit() -> Result<()> {
        let s = bounded(["abc".to_string(), "defg".to_string(), "h".to_string()], 8);
        if s != "abc\ndefg" {
            bail!("unexpected bounded output: {s:?}");
        }
        let len = bounded((0..10_000).map(|i| format!("line {i}")), CONTEXT_LIMIT)
            .chars()
            .count();
        if len > CONTEXT_LIMIT {
            bail!("bounded length {len} exceeded {CONTEXT_LIMIT}");
        }
        let oversized = "x".repeat(CONTEXT_LIMIT + 500);
        let trunc = bounded_text(&oversized, CONTEXT_LIMIT);
        if trunc.is_empty()
            || trunc.chars().count() > CONTEXT_LIMIT
            || !trunc.ends_with("... (truncated)")
        {
            bail!(
                "oversized single line was not bounded cleanly: len={}",
                trunc.chars().count()
            );
        }
        let multi = format!("{}\n{}", "a".repeat(6_000), "b".repeat(6_000));
        let multi_bounded = bounded_text(&multi, CONTEXT_LIMIT);
        if multi_bounded != "a".repeat(6_000) {
            bail!(
                "multiline bounded_text dropped first line: len={}",
                multi_bounded.len()
            );
        }
        Ok(())
    }

    #[test]
    fn joined_counts_the_rest() -> Result<()> {
        let items: Vec<String> = ["aaaa", "bbbb", "cccc"].map(String::from).to_vec();
        if joined(&items, 10) != "aaaa, bbbb, and 1 more" {
            bail!("unexpected joined(10): {}", joined(&items, 10));
        }
        if joined(&items, 100) != "aaaa, bbbb, cccc" {
            bail!("unexpected joined(100): {}", joined(&items, 100));
        }
        Ok(())
    }

    #[test]
    fn config_files_are_matched_by_path_component() -> Result<()> {
        for (path, want) in [
            ("/r/.codemap.toml", true),
            ("/r/sub/.codemap.toml", true),
            ("/r/.codemap/config.toml", true),
            ("/r/docs/example.codemap.toml", false),
            ("/r/x.codemap/config.toml", false),
            ("/r/config.toml", false),
        ] {
            if is_config_file(Path::new(path)) != want {
                bail!("is_config_file({path}) must be {want}");
            }
        }
        Ok(())
    }

    #[test]
    fn output_serializes_only_the_fields_set() -> Result<()> {
        let o = SyncHookJsonOutput {
            hook_specific_output: Some(
                SyncHookJsonOutputHookSpecificOutput::PostToolUseHookSpecificOutput(
                    PostToolUseHookSpecificOutput {
                        additional_context: Some("x".into()),
                        classifier_context: None,
                        hook_event_name: PostToolUseHookSpecificOutputHookEventName::PostToolUse,
                        updated_mcp_tool_output: None,
                        updated_tool_output: None,
                    },
                ),
            ),
            ..Default::default()
        };
        let serialized = serde_json::to_string(&o)?;
        let expected =
            r#"{"hookSpecificOutput":{"additionalContext":"x","hookEventName":"PostToolUse"}}"#;
        if serialized != expected {
            bail!("unexpected serialized output: {serialized}");
        }
        Ok(())
    }
}
