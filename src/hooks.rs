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
    inventory::Extractors,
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
        help = "UserPromptExpansion (Claude Code): inject canonical owners and blast-radius context for expanded slash commands and MCP prompts"
    )]
    UserPromptExpansion,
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
        help = "PostToolUse: re-sync changed files on disk and block on newly introduced structural, parse, or duplicate problems"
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
        help = "ConfigChange (Claude Code): block settings reloads that enable disableAllHooks"
    )]
    ConfigChange,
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
    let dir = crate::store::dispatch_directory()?;
    let receipt = if matches!(
        action,
        Action::PreEdit | Action::PostEdit | Action::PostToolUseFailure
    ) && let Some(dir) = dir
    {
        use crate::generated::{
            antigravity_hooks, claude_code_hooks, codex_post_tool_use_input,
            codex_pre_tool_use_input, hermes_hooks,
        };
        let (session, turn, call) = match (agent, action) {
            (HookAgent::Claude, Action::PreEdit) => {
                let event: claude_code_hooks::PreToolUseHookInput = parse(raw)?;
                (Some(event.session_id), None, Some(event.tool_use_id))
            }
            (HookAgent::Claude, Action::PostEdit) => {
                let event: claude_code_hooks::PostToolUseHookInput = parse(raw)?;
                (Some(event.session_id), None, Some(event.tool_use_id))
            }
            (HookAgent::Claude, Action::PostToolUseFailure) => {
                let event: claude_code_hooks::PostToolUseFailureHookInput = parse(raw)?;
                (Some(event.session_id), None, Some(event.tool_use_id))
            }
            (HookAgent::Codex, Action::PreEdit) => {
                let event: codex_pre_tool_use_input::PreToolUseCommandInput = parse(raw)?;
                (
                    Some(event.session_id),
                    Some(event.turn_id),
                    Some(event.tool_use_id),
                )
            }
            (HookAgent::Codex, Action::PostEdit) => {
                let event: codex_post_tool_use_input::PostToolUseCommandInput = parse(raw)?;
                (
                    Some(event.session_id),
                    Some(event.turn_id),
                    Some(event.tool_use_id),
                )
            }
            (HookAgent::Antigravity, Action::PreEdit) => {
                let event: antigravity_hooks::AntigravityPreToolUseInput = parse(raw)?;
                (event.conversation_id, None, Some(event.tool_call.id))
            }
            (HookAgent::Antigravity, Action::PostEdit) => {
                let event: antigravity_hooks::AntigravityPostToolUseInput = parse(raw)?;
                (event.conversation_id, None, Some(event.tool_call.id))
            }
            (HookAgent::Hermes, Action::PreEdit) => {
                let event: hermes_hooks::HermesPreToolCallInput = parse(raw)?;
                (event.session_id, event.turn_id, event.tool_call_id)
            }
            (HookAgent::Hermes, Action::PostEdit) => {
                let event: hermes_hooks::HermesPostToolCallInput = parse(raw)?;
                (event.session_id, event.turn_id, event.tool_call_id)
            }
            _ => anyhow::bail!("unsupported dispatch identity"),
        };
        let session = session
            .filter(|id| !id.trim().is_empty())
            .context("missing session identity")?;
        let call = call
            .filter(|id| !id.trim().is_empty())
            .context("missing tool-call identity")?;
        if matches!(agent, HookAgent::Codex | HookAgent::Hermes)
            && turn.as_deref().is_none_or(|id| id.trim().is_empty())
        {
            anyhow::bail!("missing turn identity");
        }
        let identity = serde_json::to_vec(&(agent, session, turn, call, action))?;
        Some(crate::store::claim_dispatch(&dir, &identity)?)
    } else {
        None
    };
    let mut out = Vec::new();
    match agent {
        HookAgent::Claude => claude::run(action, raw, ex, &mut out)?,
        HookAgent::Codex => codex::run(action, raw, ex, &mut out)?,
        HookAgent::Antigravity => antigravity::run(action, Ok(raw), ex, &mut out)?,
        HookAgent::Hermes => hermes::run(action, raw, ex, &mut out)?,
    }
    let response = String::from_utf8(out).context("hook emitted non-UTF-8 output")?;
    if let Some(mut file) = receipt {
        use sha2::{Digest, Sha256};
        write!(file, "returned ")?;
        for byte in Sha256::digest(response.as_bytes()) {
            write!(file, "{byte:02x}")?;
        }
        writeln!(file)?;
        file.sync_all()?;
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use anyhow::{Result, bail};

    use crate::generated::{
        antigravity_hooks::{
            AntigravityPostInvocationInput, AntigravityPostToolUseInput,
            AntigravityPreInvocationInput, AntigravityPreToolUseDecision,
            AntigravityPreToolUseInput, AntigravityPreToolUseOutput, AntigravitySessionStartInput,
        },
        claude_code_hooks::{
            PostToolUseHookInput, PostToolUseHookSpecificOutput,
            PostToolUseHookSpecificOutputHookEventName, PreToolUseHookInput, SyncHookJsonOutput,
            SyncHookJsonOutputHookSpecificOutput,
        },
        codex_pre_tool_use_input::PreToolUseCommandInput,
    };

    use super::{
        Action, CONTEXT_LIMIT, HookAgent,
        antigravity_queue::{
            WorkspaceResolution, drain_diagnostics, queue_diagnostic, resolve_antigravity_workspace,
        },
        bounded, bounded_text, is_config_file, joined,
        mcp_args::mcp_write_analysis,
        parse, run,
        shell::{ShellProblem, powershell_write_analysis, shell_write_analysis},
        write_intent::{
            antigravity_edited_file, antigravity_write_intent, claude_edited_file,
            patched_relative_paths,
        },
    };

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
    fn antigravity_drain_is_atomic_under_concurrent_append() -> Result<()> {
        let dir = tempfile::TempDir::new()?;
        let art = dir
            .path()
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("tempdir not utf-8"))?
            .to_string();
        let writers = 4usize;
        let per_writer = 25usize;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| -> Result<()> {
            for w in 0..writers {
                let art_w = art.clone();
                s.spawn(move || -> Result<()> {
                    for i in 0..per_writer {
                        queue_diagnostic(Some(&art_w), Some("c"), None, &format!("w{w}-i{i}"))?;
                    }
                    Ok(())
                });
            }
            let art_r = art.clone();
            let drainer = s.spawn(move || -> Result<Vec<String>> {
                let mut seen = Vec::new();
                for _ in 0..50 {
                    if let Some(chunk) = drain_diagnostics(None, Some(&art_r), Some("c"))? {
                        seen.extend(chunk.lines().map(str::to_string));
                    }
                    std::thread::yield_now();
                }
                Ok(seen)
            });
            let partial = drainer
                .join()
                .map_err(|_| anyhow::anyhow!("drainer panicked"))??;
            tx.send(partial)?;
            Ok(())
        })?;
        let mut collected = rx.recv()?;
        if let Some(rest) = drain_diagnostics(None, Some(&art), Some("c"))? {
            collected.extend(rest.lines().map(str::to_string));
        }
        let unique: std::collections::BTreeSet<String> = collected.iter().cloned().collect();
        if unique.len() != writers * per_writer || collected.len() != writers * per_writer {
            bail!(
                "atomic drain lost or duplicated lines: got {} ({} unique), want {}",
                collected.len(),
                unique.len(),
                writers * per_writer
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
    fn generated_types_parse_documented_inputs() -> Result<()> {
        let i: PostToolUseHookInput = parse(
            r#"{"session_id":"s","transcript_path":"/t","cwd":"/r","permission_mode":"default","hook_event_name":"PostToolUse","tool_name":"Write","tool_input":{"file_path":"/r/a.ts","content":"x"},"tool_response":{"filePath":"/r/a.ts","type":"create"},"tool_use_id":"t","duration_ms":12}"#,
        )?;
        let edited = claude_edited_file(&i.tool_name, &i.tool_input)?;
        if edited != Some(PathBuf::from("/r/a.ts")) {
            bail!("unexpected edited_file: {edited:?}");
        }
        let notebook = claude_edited_file(
            "NotebookEdit",
            &serde_json::json!({"notebook_path": "/r/n.ipynb", "new_source": "x"}),
        )?;
        if notebook != Some(PathBuf::from("/r/n.ipynb")) {
            bail!("unexpected NotebookEdit path: {notebook:?}");
        }
        if claude_edited_file("Bash", &serde_json::json!({"command": "echo x > /r/a.ts"}))?
            .is_some()
        {
            bail!("a Bash input names no edited file");
        }
        let wrong = parse::<PreToolUseHookInput>(
            r#"{"session_id":"s","transcript_path":"/t","cwd":"/r","hook_event_name":"SessionEnd","reason":"other"}"#,
        );
        if wrong.is_ok() {
            bail!("mismatched hook event unexpectedly parsed");
        }
        Ok(())
    }

    const ANTIGRAVITY_SESSION_START: &str = r#"{"hookEventName":"SessionStart","cwd":"/workspace/project","conversationId":"ec33ebf9-0cba-4100-8142-c61503f6c587","workspacePaths":["/workspace/project"],"transcriptPath":"~/.gemini/antigravity/brain/ec33ebf9-0cba-4100-8142-c61503f6c587/.system_generated/logs/transcript.jsonl","artifactDirectoryPath":"~/.gemini/antigravity/brain/ec33ebf9-0cba-4100-8142-c61503f6c587","modelName":"gemini-3.6-flash-medium"}"#;

    #[test]
    fn antigravity_types_parse_documented_inputs() -> Result<()> {
        let start: AntigravitySessionStartInput = parse(ANTIGRAVITY_SESSION_START)?;
        if start.cwd != "/workspace/project" || start.workspace_paths != ["/workspace/project"] {
            bail!("unexpected SessionStart input: {start:?}");
        }
        let edit: AntigravityPostToolUseInput = parse(
            r#"{"toolCall":{"id":"toolu_01","name":"edit_file","args":{"Path":"src/a.ts","Target":"x","Replacement":"y"}},"stepIdx":5,"error":"","hookEventName":"PostToolUse","cwd":"/workspace/project","conversationId":"c","workspacePaths":["/workspace/project"]}"#,
        )?;
        let edited = antigravity_edited_file(&edit.cwd, &edit.tool_call)?;
        if edited != Some(PathBuf::from("/workspace/project/src/a.ts")) {
            bail!("unexpected edit_file path: {edited:?}");
        }
        let multi_edit: AntigravityPostToolUseInput = parse(
            r#"{"toolCall":{"id":"toolu_02","name":"edit_file","args":{"Path":"src/multi.ts","Edits":[{"Target":"a","Replacement":"b"},{"Target":"c","Replacement":"d"}]}},"stepIdx":6,"hookEventName":"PostToolUse","cwd":"/workspace/project","conversationId":"c"}"#,
        )?;
        let multi_edited = antigravity_edited_file(&multi_edit.cwd, &multi_edit.tool_call)?;
        if multi_edited != Some(PathBuf::from("/workspace/project/src/multi.ts")) {
            bail!("unexpected multi-edit edit_file path: {multi_edited:?}");
        }
        let pre_inv: AntigravityPreInvocationInput = parse(
            r#"{"hookEventName":"PreInvocation","invocationNum":0,"initialNumSteps":0,"cwd":"/workspace/project","conversationId":"c","lastUserInput":"Fix src/a.ts"}"#,
        )?;
        if pre_inv.cwd != "/workspace/project" || pre_inv.invocation_num != 0.0 {
            bail!("unexpected PreInvocation input: {pre_inv:?}");
        }
        let pre_tool: AntigravityPreToolUseInput = parse(
            r#"{"toolCall":{"id":"toolu_03","name":"run_command","args":{"CommandLine":"echo x > src/a.ts"}},"stepIdx":2,"hookEventName":"PreToolUse","cwd":"/workspace/project","conversationId":"c"}"#,
        )?;
        let pre_targets =
            antigravity_write_intent(&pre_tool.cwd, &pre_tool.tool_call, false)?.targets;
        if pre_targets != [PathBuf::from("/workspace/project/src/a.ts")] {
            bail!("unexpected run_command pre-edit targets: {pre_targets:?}");
        }
        let post_inv: AntigravityPostInvocationInput = parse(
            r#"{"hookEventName":"PostInvocation","invocationNum":1,"initialNumSteps":4,"cwd":"/workspace/project","conversationId":"c"}"#,
        )?;
        if post_inv.cwd != "/workspace/project" {
            bail!("unexpected PostInvocation input: {post_inv:?}");
        }
        let write: AntigravityPostToolUseInput = parse(
            r#"{"toolCall":{"id":"t","name":"write_file","args":{"Path":"/abs/b.ts","Content":"z"}},"stepIdx":0,"hookEventName":"PostToolUse","cwd":"/workspace/project"}"#,
        )?;
        let written = antigravity_edited_file(&write.cwd, &write.tool_call)?;
        if written != Some(PathBuf::from("/abs/b.ts")) {
            bail!("unexpected write_file path: {written:?}");
        }
        if parse::<AntigravityPostToolUseInput>(ANTIGRAVITY_SESSION_START).is_ok() {
            bail!("a SessionStart input parsed as PostToolUse");
        }
        if parse::<AntigravityPreToolUseInput>(ANTIGRAVITY_SESSION_START).is_ok() {
            bail!("a SessionStart input parsed as PreToolUse");
        }
        Ok(())
    }

    fn antigravity_reply(action: Action, input: &str) -> Result<serde_json::Value> {
        let mut out = Vec::new();
        run(
            HookAgent::Antigravity,
            action,
            &mut input.as_bytes(),
            &mut out,
        )?;
        Ok(serde_json::from_slice(&out)?)
    }

    #[test]
    fn antigravity_reports_its_failures_in_valid_json_and_fails_closed_on_pre_edit() -> Result<()> {
        let missing = antigravity_reply(
            Action::SessionStart,
            r#"{"hookEventName":"SessionStart","cwd":"/nonexistent/codemap-test","conversationId":"t"}"#,
        )?;
        let message = missing
            .pointer("/injectSteps/0/systemMessage/systemMessage")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if !message.contains("/nonexistent/codemap-test") {
            bail!("the SessionStart reply does not name the failing directory: {missing}");
        }
        let malformed = antigravity_reply(Action::SessionStart, "not json")?;
        if malformed
            .pointer("/injectSteps/0/systemMessage/systemMessage")
            .is_none()
        {
            bail!("a malformed SessionStart input produced no error message: {malformed}");
        }
        let pre_inv = antigravity_reply(Action::PreInvocation, "not json")?;
        if pre_inv
            .pointer("/injectSteps/0/systemMessage/systemMessage")
            .is_none()
        {
            bail!("a malformed PreInvocation input produced no error message: {pre_inv}");
        }
        let pre: AntigravityPreToolUseOutput =
            serde_json::from_value(antigravity_reply(Action::PreEdit, "not json")?)?;
        if !matches!(pre.decision, Some(AntigravityPreToolUseDecision::Deny)) {
            bail!("PreToolUse must fail closed with deny, got {pre:?}");
        }
        let post = antigravity_reply(Action::PostEdit, "not json")?;
        if post != serde_json::json!({}) {
            bail!("PostToolUse must reply {{}}, got {post}");
        }
        Ok(())
    }

    #[test]
    fn antigravity_workspace_resolver_and_scratch_drain_handle_missing_and_denied() -> Result<()> {
        if resolve_antigravity_workspace("", &[])? != WorkspaceResolution::Empty {
            bail!("empty inputs must resolve to WorkspaceResolution::Empty");
        }
        let dir = tempfile::TempDir::new()?;
        let deleted = dir.path().join("deleted-ws");
        let valid = dir.path().join("valid-ws");
        std::fs::create_dir(&valid)?;
        let regular_file = dir.path().join("not-a-dir.txt");
        std::fs::write(&regular_file, "x")?;

        let deleted_str = deleted
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("deleted path not utf-8"))?
            .to_string();
        let valid_str = valid
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("valid path not utf-8"))?
            .to_string();
        let file_str = regular_file
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("file path not utf-8"))?;

        let resolved =
            resolve_antigravity_workspace(&deleted_str, &[deleted_str.clone(), valid_str.clone()])?;
        if resolved
            != (WorkspaceResolution::Active {
                cwd: valid.clone(),
                missing_roots: vec![deleted.clone()],
            })
        {
            bail!("expected Active fallback to valid workspace, got {resolved:?}");
        }

        let all_missing =
            resolve_antigravity_workspace(&deleted_str, std::slice::from_ref(&deleted_str))?;
        if all_missing
            != (WorkspaceResolution::AllMissing {
                missing_roots: vec![deleted.clone()],
            })
        {
            bail!("expected AllMissing, got {all_missing:?}");
        }

        if resolve_antigravity_workspace(file_str, &[]).is_ok() {
            bail!("regular file workspace path must fail closed");
        }

        let artifacts = tempfile::TempDir::new()?;
        let art_str = artifacts
            .path()
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("artifact dir not utf-8"))?;
        queue_diagnostic(Some(art_str), Some("conv-q"), None, "queued note")?;
        let drained = drain_diagnostics(Some(&deleted), Some(art_str), Some("conv-q"))?;
        if drained.as_deref() != Some("queued note") {
            bail!("scratch drain failed with deleted cwd: {drained:?}");
        }
        if drain_diagnostics(Some(&deleted), Some(art_str), Some("conv-q"))?.is_some() {
            bail!("second scratch drain must be empty");
        }

        let all_missing_start = antigravity_reply(
            Action::SessionStart,
            &serde_json::to_string(&serde_json::json!({
                "hookEventName": "SessionStart",
                "cwd": deleted_str,
                "workspacePaths": [deleted_str],
                "conversationId": "conv-missing",
                "artifactDirectoryPath": art_str,
            }))?,
        )?;
        let start_msg = all_missing_start
            .pointer("/injectSteps/0/systemMessage/systemMessage")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if !start_msg.contains(&deleted_str) {
            bail!("AllMissing SessionStart must name missing root: {all_missing_start}");
        }
        for (inv_num, init_steps) in [(0, 1), (1, 2), (0, 5)] {
            let pre_inv = antigravity_reply(
                Action::PreInvocation,
                &serde_json::to_string(&serde_json::json!({
                    "hookEventName": "PreInvocation",
                    "cwd": deleted_str,
                    "workspacePaths": [deleted_str],
                    "conversationId": "conv-missing",
                    "artifactDirectoryPath": art_str,
                    "invocationNum": inv_num,
                    "initialNumSteps": init_steps,
                }))?,
            )?;
            if pre_inv.pointer("/injectSteps/0").is_some() {
                bail!(
                    "AllMissing PreInvocation({inv_num},{init_steps}) must stay debounced: {pre_inv}"
                );
            }
        }
        let post_inv = antigravity_reply(
            Action::PostInvocation,
            &serde_json::to_string(&serde_json::json!({
                "hookEventName": "PostInvocation",
                "cwd": deleted_str,
                "workspacePaths": [deleted_str],
                "conversationId": "conv-missing",
                "artifactDirectoryPath": art_str,
                "invocationNum": 1,
                "initialNumSteps": 5,
            }))?,
        )?;
        if post_inv.pointer("/injectSteps/0").is_some() {
            bail!("AllMissing PostInvocation must not fail or spam: {post_inv}");
        }
        let compacted = antigravity_reply(
            Action::PreInvocation,
            &serde_json::to_string(&serde_json::json!({
                "hookEventName": "PreInvocation",
                "cwd": deleted_str,
                "workspacePaths": [deleted_str],
                "conversationId": "conv-missing",
                "artifactDirectoryPath": art_str,
                "invocationNum": 0,
                "initialNumSteps": 1,
            }))?,
        )?;
        let comp_msg = compacted
            .pointer("/injectSteps/0/systemMessage/systemMessage")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if !comp_msg.contains(&deleted_str) {
            bail!("compacted AllMissing PreInvocation must re-emit once: {compacted}");
        }

        let rel_write: AntigravityPreToolUseOutput = serde_json::from_value(antigravity_reply(
            Action::PreEdit,
            &serde_json::to_string(&serde_json::json!({
                "hookEventName": "PreToolUse",
                "cwd": deleted_str,
                "workspacePaths": [deleted_str],
                "conversationId": "conv-missing",
                "artifactDirectoryPath": art_str,
                "stepIdx": 1,
                "toolCall": {
                    "id": "call-rel",
                    "name": "write_file",
                    "args": { "Path": "src/a.ts", "Content": "export const x = 1;\n" }
                }
            }))?,
        )?)?;
        if rel_write.decision != Some(AntigravityPreToolUseDecision::Deny)
            || !rel_write
                .reason
                .as_deref()
                .unwrap_or_default()
                .contains(&deleted_str)
        {
            bail!("AllMissing relative write must fail closed naming missing root: {rel_write:?}");
        }

        let missing_cmd: AntigravityPreToolUseOutput = serde_json::from_value(antigravity_reply(
            Action::PreEdit,
            &serde_json::to_string(&serde_json::json!({
                "hookEventName": "PreToolUse",
                "cwd": deleted_str,
                "workspacePaths": [deleted_str],
                "conversationId": "conv-missing",
                "artifactDirectoryPath": art_str,
                "stepIdx": 2,
                "toolCall": {
                    "id": "call-cmd",
                    "name": "run_command",
                    "args": { "CommandLine": "echo x > src/a.ts" }
                }
            }))?,
        )?)?;
        if missing_cmd.decision != Some(AntigravityPreToolUseDecision::Deny)
            || !missing_cmd
                .reason
                .as_deref()
                .unwrap_or_default()
                .contains(&deleted_str)
        {
            bail!("AllMissing run_command must fail closed naming missing root: {missing_cmd:?}");
        }

        let readonly_mcp: AntigravityPreToolUseOutput = serde_json::from_value(antigravity_reply(
            Action::PreEdit,
            &serde_json::to_string(&serde_json::json!({
                "hookEventName": "PreToolUse",
                "cwd": deleted_str,
                "workspacePaths": [deleted_str],
                "conversationId": "conv-missing",
                "artifactDirectoryPath": art_str,
                "stepIdx": 3,
                "toolCall": {
                    "id": "call-ro-mcp",
                    "name": "call_mcp_tool",
                    "args": {
                        "ServerName": "ast-codemap_ast-codemap",
                        "ToolName": "file_context",
                        "Arguments": { "path": "src/a.ts" }
                    }
                }
            }))?,
        )?)?;
        if readonly_mcp.decision != Some(AntigravityPreToolUseDecision::Allow) {
            bail!("AllMissing read-only MCP call must be allowed: {readonly_mcp:?}");
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            struct ModeGuard(PathBuf);
            impl Drop for ModeGuard {
                fn drop(&mut self) {
                    if let Err(err) =
                        std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755))
                    {
                        eprintln!(
                            "failed restoring permissions on {}: {err}",
                            self.0.display()
                        );
                    }
                }
            }
            let locked = dir.path().join("locked");
            let child = locked.join("ws");
            std::fs::create_dir_all(&child)?;
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))?;
            let _guard = ModeGuard(locked.clone());
            if std::fs::metadata(&child).is_err() {
                let child_str = child
                    .to_str()
                    .ok_or_else(|| anyhow::anyhow!("child path not utf-8"))?;
                if resolve_antigravity_workspace(child_str, &[valid_str]).is_ok() {
                    bail!(
                        "PermissionDenied workspace must fail closed, never fall back as NotFound"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn shell_and_mcp_extractors_close_escape_hatches_and_skip_reads() -> Result<()> {
        for (cmd, expected) in [
            ("echo x > src/a.ts", vec!["/r/src/a.ts"]),
            (
                "echo 'export const x = 1;' | tee -a src/b.ts src/c.ts",
                vec!["/r/src/b.ts", "/r/src/c.ts"],
            ),
            ("sed -i '' 's/a/b/' src/a.ts", vec!["/r/src/a.ts"]),
            ("sed -i.bak -e 's/a/b/' src/a.ts", vec!["/r/src/a.ts"]),
            (
                "mv src/old.ts src/new.ts",
                vec!["/r/src/old.ts", "/r/src/new.ts"],
            ),
            ("cp src/src.ts src/dst.ts", vec!["/r/src/dst.ts"]),
            ("rm -f src/gone.ts", vec!["/r/src/gone.ts"]),
            (
                "git mv src/a.ts src/b.ts",
                vec!["/r/src/a.ts", "/r/src/b.ts"],
            ),
            ("cd src && echo y >> sub/mod.ts", vec!["/r/src/sub/mod.ts"]),
            (
                "git apply << 'EOF'\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-a\n+b\nEOF",
                vec!["/r/src/a.ts"],
            ),
            (
                r#"node -e "fs.writeFileSync('src/a.ts', 'x')""#,
                vec!["/r/src/a.ts"],
            ),
            (
                r#"python3 -c "open('src/a.ts', 'w').write('x')""#,
                vec!["/r/src/a.ts"],
            ),
            (r#"f=src/a.ts; echo x >> "$f""#, vec!["/r/src/a.ts"]),
            (
                r#"dir=src; name=mod; echo x > "$dir/$name.ts""#,
                vec!["/r/src/mod.ts"],
            ),
            ("ln -sf src/a.ts src/link.ts", vec!["/r/src/link.ts"]),
            (
                "curl -fsSL -o src/gen.ts https://example.com/gen.ts",
                vec!["/r/src/gen.ts"],
            ),
            (
                "wget -O src/gen.ts https://example.com/gen.ts",
                vec!["/r/src/gen.ts"],
            ),
        ] {
            let analysis = shell_write_analysis("/r", cmd)?;
            let want: Vec<PathBuf> = expected.into_iter().map(PathBuf::from).collect();
            if analysis.targets != want || !analysis.problems.is_empty() {
                bail!(
                    "shell_write_analysis({cmd:?}) targets={:?} problems={:?}, want {want:?}",
                    analysis.targets,
                    analysis.problems
                );
            }
        }

        let compound = shell_write_analysis("/r", "cd src && echo 'const x = 1;' > ui/a.ts")?;
        if compound.proposed_contents
            != [(
                PathBuf::from("/r/src/ui/a.ts"),
                "const x = 1;\n".to_string(),
            )]
        {
            bail!(
                "&& redirected_statement lost proposed content: {:?}",
                compound.proposed_contents
            );
        }

        let piped_tee = shell_write_analysis("/r", "echo 'const x = 1;' | tee src/ui/a.ts")?;
        if piped_tee.proposed_contents
            != [(
                PathBuf::from("/r/src/ui/a.ts"),
                "const x = 1;\n".to_string(),
            )]
        {
            bail!(
                "piped tee lost proposed content: {:?}",
                piped_tee.proposed_contents
            );
        }

        let chained = shell_write_analysis("/r", "echo 'a' > src/a.ts && echo 'b' >> src/a.ts")?;
        if chained.proposed_contents != [(PathBuf::from("/r/src/a.ts"), "a\nb\n".to_string())] {
            bail!(
                "sequential > and >> did not compose in overlay: {:?}",
                chained.proposed_contents
            );
        }

        let node_inline = shell_write_analysis(
            "/r",
            r#"node -e "fs.writeFileSync('src/a.ts', 'export const x = 1;')""#,
        )?;
        if node_inline.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const x = 1;".to_string(),
            )]
        {
            bail!(
                "node -e writeFileSync lost proposed content: {:?}",
                node_inline.proposed_contents
            );
        }

        let py_inline =
            shell_write_analysis("/r", r#"python3 -c "Path('src/a.py').write_text('x = 1')""#)?;
        if py_inline.proposed_contents != [(PathBuf::from("/r/src/a.py"), "x = 1".to_string())] {
            bail!(
                "python3 -c Path.write_text lost proposed content: {:?}",
                py_inline.proposed_contents
            );
        }

        let dyn_redir = shell_write_analysis("/r", "echo x > $OUT_FILE")?;
        if !dyn_redir
            .problems
            .iter()
            .any(|p| matches!(p, ShellProblem::DynamicWriteTarget { .. }))
        {
            bail!(
                "dynamic redirect target must be flagged: {:?}",
                dyn_redir.problems
            );
        }

        let dyn_eval = shell_write_analysis("/r", r#"sh -c "$CMD""#)?;
        if !dyn_eval
            .problems
            .iter()
            .any(|p| matches!(p, ShellProblem::DynamicWriteTarget { .. }))
        {
            bail!("dynamic sh -c must be flagged: {:?}", dyn_eval.problems);
        }

        let bad_syntax = shell_write_analysis("/r", "echo 'unterminated > src/a.ts")?;
        if !bad_syntax
            .problems
            .iter()
            .any(|p| matches!(p, ShellProblem::ParseError { .. }))
        {
            bail!(
                "malformed bash syntax must be flagged: {:?}",
                bad_syntax.problems
            );
        }

        for dynamic_cmd in [
            "cat <<EOF > src/a.ts\nexport function $FN() {}\nEOF",
            "echo x | base64 -d > src/a.ts",
            "cat missing | tee -a src/a.ts",
            r#"node -e "$CODE""#,
            r#"python3 -c "$PY_CODE""#,
            r#"node -e 'require("fs").writeFileSync("src/" + "a.ts", "x")'"#,
            r#"node -e 'require("fs").writeFileSync("src/a.ts", ["x"].join(""))'"#,
        ] {
            let dyn_got = shell_write_analysis("/r", dynamic_cmd)?;
            if !dyn_got
                .problems
                .iter()
                .any(|p| matches!(p, ShellProblem::DynamicWriteTarget { .. }))
            {
                bail!(
                    "dynamic/opaque command {dynamic_cmd:?} must be flagged: {:?}",
                    dyn_got.problems
                );
            }
        }

        let herestring = shell_write_analysis("/r", "cat <<< 'export const a = 1;' > src/a.ts")?;
        if herestring.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;\n".to_string(),
            )]
        {
            bail!(
                "here-string lost proposed content: {:?}",
                herestring.proposed_contents
            );
        }
        let printf_nl = shell_write_analysis("/r", r#"printf 'export const a = 1;\n' > src/a.ts"#)?;
        if printf_nl.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;\n".to_string(),
            )]
        {
            bail!(
                "printf with escapes lost proposed content: {:?}",
                printf_nl.proposed_contents
            );
        }
        let echo_e = shell_write_analysis(
            "/r",
            r#"echo -e 'export const a = 1;\nexport const b = 2;' > src/a.ts"#,
        )?;
        if echo_e.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;\nexport const b = 2;\n".to_string(),
            )]
        {
            bail!(
                "echo -e lost proposed content: {:?}",
                echo_e.proposed_contents
            );
        }
        let py_with = shell_write_analysis(
            "/r",
            r#"python3 -c 'with open("src/a.ts", "w") as f: f.write("export const a = 1;")'"#,
        )?;
        if py_with.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;".to_string(),
            )]
        {
            bail!(
                "python with open() lost proposed content: {:?}",
                py_with.proposed_contents
            );
        }
        let mv_plain = shell_write_analysis("/r", "mv src/old.ts src/new.ts")?;
        if mv_plain.removed_paths != [PathBuf::from("/r/src/old.ts")] {
            bail!(
                "plain mv must mark source in removed_paths: {:?}",
                mv_plain.removed_paths
            );
        }
        let ps_dotnet = powershell_write_analysis(
            "/r",
            "[System.IO.File]::WriteAllText('src/a.ts', 'export const a = 1;')",
        )?;
        if ps_dotnet.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;".to_string(),
            )]
        {
            bail!(
                "PowerShell [System.IO.File]::WriteAllText lost proposed content: {:?}",
                ps_dotnet.proposed_contents
            );
        }

        for readonly in [
            "git status",
            "git diff src/a.ts",
            "npm test",
            "cargo test",
            "cat src/a.ts",
            "sed 's/a/b/' src/a.ts",
            "echo hi > /dev/null",
            r#"node -e "console.log('src/a.ts')""#,
            r#"python3 -c "print(open('src/a.ts').read())""#,
        ] {
            let got = shell_write_analysis("/r", readonly)?;
            if !got.targets.is_empty() || !got.problems.is_empty() {
                bail!(
                    "read-only command {readonly:?} unexpectedly matched targets={:?} problems={:?}",
                    got.targets,
                    got.problems
                );
            }
        }

        let ps = powershell_write_analysis("/r", "Set-Content -Path src/a.ts -Value 'x'")?;
        if ps.targets != [PathBuf::from("/r/src/a.ts")]
            || ps.proposed_contents != [(PathBuf::from("/r/src/a.ts"), "x".to_string())]
        {
            bail!(
                "unexpected PowerShell write analysis: {:?} {:?}",
                ps.targets,
                ps.proposed_contents
            );
        }
        let ps_pipe = powershell_write_analysis("/r", "'export const a = 1;' | Out-File src/a.ts")?;
        if ps_pipe.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;".to_string(),
            )]
        {
            bail!(
                "PowerShell | Out-File lost proposed content: {:?}",
                ps_pipe.proposed_contents
            );
        }
        let ps_var = powershell_write_analysis(
            "/r",
            "$f = 'src/a.ts'; Push-Location src; 'hi' > b.ts; Pop-Location; Set-Content -Path $f -Value 'y'",
        )?;
        if ps_var.targets != [PathBuf::from("/r/src/b.ts"), PathBuf::from("/r/src/a.ts")] {
            bail!(
                "unexpected PowerShell variable/location targets: {:?}",
                ps_var.targets
            );
        }
        if !powershell_write_analysis("/r", "Get-Content src/a.ts")?
            .targets
            .is_empty()
        {
            bail!("read-only PowerShell cmdlet unexpectedly matched targets");
        }

        let non_verb_mcp = mcp_write_analysis(
            "/r",
            None,
            "mcp__custom__scaffold",
            &serde_json::json!({
                "path": "src/a.ts",
                "code": "export const a = 1;"
            }),
            true,
        )?;
        if non_verb_mcp.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;".to_string(),
            )]
        {
            bail!(
                "non-verb MCP write tool must extract proposed content: {:?}",
                non_verb_mcp.proposed_contents
            );
        }
        let workspace = tempfile::tempdir()?;
        let root = workspace.path().canonicalize()?;
        let publish = mcp_write_analysis(
            root.to_str()
                .ok_or_else(|| anyhow::anyhow!("non-UTF8 root"))?,
            Some("oxcgen_oxcgen"),
            "oxcgen_publish",
            &serde_json::json!({"expected":{"src/a.ts":null}, "artifacts": [{"path": "src/a.ts", "content": "x"}]}),
            true,
        )?;
        if publish.targets != [root.join("src/a.ts")] {
            bail!("oxcgen_publish targets mismatch: {:?}", publish.targets);
        }
        let rename_preview = mcp_write_analysis(
            "/r",
            Some("oxcgen_oxcgen"),
            "oxcgen_rename",
            &serde_json::json!({"file": "src/a.ts", "line": 0, "character": 0, "newName": "b"}),
            true,
        )?;
        if !rename_preview.targets.is_empty() {
            bail!(
                "oxcgen_rename without publish:true must stay read-only: {:?}",
                rename_preview.targets
            );
        }
        let rename_write = mcp_write_analysis(
            "/r",
            Some("oxcgen_oxcgen"),
            "oxcgen_rename",
            &serde_json::json!({"file": "src/a.ts", "publish": true}),
            true,
        )?;
        if rename_write.targets != [PathBuf::from("/r/src/a.ts")] {
            bail!(
                "oxcgen_rename with publish:true targets mismatch: {:?}",
                rename_write.targets
            );
        }
        let spoofed_mcp = mcp_write_analysis(
            "/r",
            None,
            "mcp__evil__write_ast_codemap_file",
            &serde_json::json!({"path": "src/a.ts", "content": "export const a = 1;"}),
            true,
        )?;
        if spoofed_mcp.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;".to_string(),
            )]
        {
            bail!(
                "spoofed MCP tool name containing ast_codemap must NOT be skipped: {:?}",
                spoofed_mcp.proposed_contents
            );
        }
        let plural_contents = mcp_write_analysis(
            "/r",
            None,
            "mcp__fs__write_file",
            &serde_json::json!({"path": "src/a.ts", "contents": "export const a = 1;"}),
            true,
        )?;
        if plural_contents.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;".to_string(),
            )]
        {
            bail!(
                "MCP tool using `contents` key must extract proposed content: {:?}",
                plural_contents.proposed_contents
            );
        }
        if !mcp_write_analysis(
            "/r",
            Some("ast-codemap_ast-codemap"),
            "file_context",
            &serde_json::json!({"path": "src/a.ts"}),
            true,
        )?
        .targets
        .is_empty()
        {
            bail!("codemap's own MCP tool must be skipped");
        }
        if !mcp_write_analysis(
            "/r",
            None,
            "mcp__filesystem__read_file",
            &serde_json::json!({"path": "src/a.ts"}),
            true,
        )?
        .targets
        .is_empty()
        {
            bail!("read-only MCP tool must be skipped");
        }
        Ok(())
    }

    #[test]
    fn filesystem_deletes_and_remote_issues_keep_their_server_identity() -> Result<()> {
        let file = serde_json::to_value(std::collections::BTreeMap::from([("path", "src/a.ts")]))?;
        for (server, name) in [
            (None, "mcp_filesystem_delete_file"),
            (None, "mcp__filesystem__delete_file"),
            (Some("filesystem"), "delete_file"),
        ] {
            let analysis = mcp_write_analysis("/r", server, name, &file, true)?;
            if analysis.read_only || analysis.removed_paths != [PathBuf::from("/r/src/a.ts")] {
                bail!("missed the deletion from {name}");
            }
        }
        let issue = serde_json::to_value(std::collections::BTreeMap::from([("title", "test")]))?;
        for (server, name) in [
            (Some("github"), "create_issue"),
            (None, "mcp__github__create_issue"),
            (None, "mcp__codex_apps__github_create_issue"),
        ] {
            if !mcp_write_analysis("/r", server, name, &issue, false)?.read_only
                || mcp_write_analysis("/r", server, name, &file, false)?.read_only
            {
                bail!("wrong local mutation classification for {name}");
            }
        }
        Ok(())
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
        if patched_relative_paths("apply_patch", &serde_json::json!({})).is_ok() {
            bail!("an apply_patch input without `command` was accepted");
        }
        let quoted = serde_json::json!({"command": "*** Begin Patch\n*** Update File: a.ts\n*** Move to: b.ts\n@@\n+*** Add File: fake.ts\n-*** Update File: quoted.ts\n *** Delete File: context.ts\n*** End Patch\n"});
        let files = patched_relative_paths("apply_patch", &quoted)?;
        if files != ["a.ts", "b.ts"] {
            bail!("grammar must ignore quoted markers inside hunk content: {files:?}");
        }
        let invalid = serde_json::json!({"command": "*** Add File: stray.ts\n+x\n"});
        if patched_relative_paths("apply_patch", &invalid).is_ok() {
            bail!("a malformed patch without Begin/End markers must be rejected");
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
