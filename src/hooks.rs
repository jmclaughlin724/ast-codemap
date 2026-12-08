//! Lifecycle hook handlers (`codemap hook [--agent <agent>] <action>`).
//!
//! Supports Claude Code (`--agent claude`, default), OpenAI Codex (`--agent codex`), Google
//! Antigravity (`--agent antigravity`), and Nous Hermes Agent (`--agent hermes`). Claude Code
//! input/output types are generated from `@anthropic-ai/claude-agent-sdk` (see `generated`).
//! `additionalContext` is capped at 10,000 characters, so every note is built to stay under it.
//! Outside a git work tree or without `.codemap.toml` (or `.codemap/config.toml`), the handlers
//! stay silent (or emit `{}` where the harness requires a JSON object on stdout).

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::{
    generated::{
        claude_code_hooks::{self as hooks, SyncHookJsonOutputHookSpecificOutput as Specific},
        claude_code_tools::{FileEditInput, FileWriteInput},
    },
    graph::Graph,
    history,
    inventory::{self, Extractors, LineProblem, Problem},
    owners::LOCATIONS,
    project,
    render::{self, Ctx},
    repo::{CONFIG_FILE, LOCAL_CONFIG_FILE, MissingConfig, Repo},
    store::Store,
};

/// Claude Code's limit for `additionalContext` (hooks.md, "JSON output").
pub const CONTEXT_LIMIT: usize = 10_000;
/// Tighter budget for `SessionStart` briefings so Turn-0 context stays lean (~500 tokens).
const SESSION_START_LIMIT: usize = 2_400;
/// Maximum manifests printed inline in `SessionStart` (rest are available via `project_info`).
const SESSION_START_MAX_MANIFESTS: usize = 6;

/// Agent harness whose hook JSON wire format `codemap hook` reads and writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum HookAgent {
    /// Claude Code hook JSON wire format (default).
    #[default]
    Claude,
    /// OpenAI Codex CLI hook JSON wire format.
    Codex,
    /// Google Antigravity lifecycle hook JSON wire format.
    Antigravity,
    /// Nous Hermes Agent shell-hook JSON wire format.
    Hermes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Action {
    /// SessionStart: refresh the index and describe the repository.
    SessionStart,
    /// SessionStart (async): bring commit history up to date.
    History,
    /// PreToolUse Write|Edit: once per file per session, note dependents, tests, owners, co-changes.
    PreEdit,
    /// PostToolUse Write|Edit: re-index the file and report problems the edit introduced.
    PostEdit,
    /// FileChanged (async): re-sync after HEAD or a watched configuration file changes.
    FileChanged,
    /// SessionEnd: forget the session's PreToolUse notes.
    SessionEnd,
}

/// Lines joined with newlines, stopping before the total would pass `limit` characters.
fn bounded(lines: impl IntoIterator<Item = String>, limit: usize) -> String {
    let mut out = String::new();
    for line in lines {
        let extra = if out.is_empty() {
            line.chars().count()
        } else {
            line.chars().count() + 1
        };
        if out.chars().count() + extra > limit {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&line);
    }
    out
}

/// Items joined with ", " until `budget` characters, with a count of the rest.
fn joined(items: &[String], budget: usize) -> String {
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

/// The hook input for `action`, parsed as the generated type for the event that action handles,
/// so a mismatched event or a malformed input is an error.
fn parse<T: DeserializeOwned>(raw: &str) -> Result<T> {
    serde_json::from_str(raw).context("parsing hook input")
}

enum Configured {
    Repo(Box<Repo>),
    None,
    InvalidConfig { cwd: PathBuf, message: String },
}

/// Discover the configured repository containing `cwd`. Outside a git work tree or without a
/// config file returns `Configured::None`; a malformed config file returns `InvalidConfig` so
/// hooks degrade gracefully instead of crashing every tool use.
fn configured(cwd: &str) -> Result<Configured> {
    let p = Path::new(cwd);
    match Repo::discover(p) {
        Ok(Some(repo)) => Ok(Configured::Repo(Box::new(repo))),
        Ok(None) => Ok(Configured::None),
        Err(e) if e.downcast_ref::<MissingConfig>().is_some() => Ok(Configured::None),
        Err(e) => Ok(Configured::InvalidConfig {
            cwd: p.to_path_buf(),
            message: format!("{e:#}"),
        }),
    }
}

/// The `file_path` of an `Edit` or `Write` tool input (generated from the Agent SDK's tool types).
fn edited_file(tool_name: &str, tool_input: &serde_json::Value) -> Result<Option<PathBuf>> {
    Ok(match tool_name {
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

fn is_config_file(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.ends_with(CONFIG_FILE) || s.ends_with(LOCAL_CONFIG_FILE)
}

fn resolve_tool_path(cwd: &str, raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        p
    } else {
        Path::new(cwd).join(p)
    }
}

/// Extract the first target file from a Codex `apply_patch` payload (`*** Update File:` / `*** Add File:`).
fn patch_file_path(text: &str) -> Option<&str> {
    for line in text.lines() {
        let trimmed = line.trim();
        for prefix in ["*** Update File:", "*** Add File:", "*** Delete File:"] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let path = rest.trim();
                if !path.is_empty() {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Extract the edited file path from Codex, Antigravity, or Hermes tool inputs.
fn generic_edited_file(cwd: &str, tool_input: Option<&Value>) -> Option<PathBuf> {
    let val = tool_input?;
    if let Some(s) = val.as_str() {
        return patch_file_path(s).map(|p| resolve_tool_path(cwd, p));
    }
    let obj = val.as_object()?;
    for key in ["file_path", "Path", "path", "TargetFile"] {
        if let Some(s) = obj.get(key).and_then(Value::as_str)
            && !s.is_empty()
        {
            return Some(resolve_tool_path(cwd, s));
        }
    }
    for key in ["input", "patch", "diff"] {
        if let Some(s) = obj.get(key).and_then(Value::as_str)
            && let Some(p) = patch_file_path(s)
        {
            return Some(resolve_tool_path(cwd, p));
        }
    }
    None
}

fn write_json(stdout: &mut impl Write, value: &Value) -> Result<()> {
    serde_json::to_writer(&mut *stdout, value)?;
    stdout.flush()?;
    Ok(())
}

pub fn run(
    agent: HookAgent,
    action: Action,
    stdin: &mut impl Read,
    stdout: &mut impl Write,
) -> Result<()> {
    let mut raw = String::new();
    stdin
        .read_to_string(&mut raw)
        .context("reading hook input")?;
    match agent {
        HookAgent::Claude => run_claude(action, &raw, stdout),
        HookAgent::Codex => run_codex(action, &raw, stdout),
        HookAgent::Antigravity => run_antigravity(action, &raw, stdout),
        HookAgent::Hermes => run_hermes(action, &raw, stdout),
    }
}

fn run_claude(action: Action, raw: &str, stdout: &mut impl Write) -> Result<()> {
    let output = match action {
        Action::SessionStart | Action::History => {
            let input: hooks::SessionStartHookInput = parse(raw)?;
            match configured(&input.cwd)? {
                Configured::None => return Ok(()),
                Configured::InvalidConfig { cwd, message } => {
                    if action == Action::SessionStart {
                        let watch = vec![cwd.join(CONFIG_FILE).display().to_string()];
                        Some(Specific::SessionStartHookSpecificOutput(
                            hooks::SessionStartHookSpecificOutput {
                                additional_context: Some(bounded(
                                    [format!("codemap configuration error: {message}")],
                                    CONTEXT_LIMIT,
                                )),
                                hook_event_name:
                                    hooks::SessionStartHookSpecificOutputHookEventName::SessionStart,
                                initial_user_message: None,
                                reload_skills: None,
                                session_title: None,
                                watch_paths: watch,
                            },
                        ))
                    } else {
                        None
                    }
                }
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    if action == Action::History {
                        history::update(&repo, &mut store)?;
                        None
                    } else {
                        let (text, watch) = session_start_summary(&repo, &mut store)?;
                        Some(Specific::SessionStartHookSpecificOutput(
                            hooks::SessionStartHookSpecificOutput {
                                additional_context: Some(text),
                                hook_event_name:
                                    hooks::SessionStartHookSpecificOutputHookEventName::SessionStart,
                                initial_user_message: None,
                                reload_skills: None,
                                session_title: None,
                                watch_paths: watch,
                            },
                        ))
                    }
                }
            }
        }
        Action::PreEdit => {
            let input: hooks::PreToolUseHookInput = parse(raw)?;
            let Configured::Repo(repo) = configured(&input.cwd)? else {
                return Ok(());
            };
            let Some(file) = edited_file(&input.tool_name, &input.tool_input)? else {
                return Ok(());
            };
            pre_edit_text(
                &repo,
                &mut Store::open(&repo.db_path)?,
                &input.session_id,
                &file,
            )?
            .map(|text| {
                Specific::PreToolUseHookSpecificOutput(hooks::PreToolUseHookSpecificOutput {
                    additional_context: Some(text),
                    hook_event_name: hooks::PreToolUseHookSpecificOutputHookEventName::PreToolUse,
                    permission_decision: None,
                    permission_decision_reason: None,
                    updated_input: serde_json::Map::new(),
                })
            })
        }
        Action::PostEdit => {
            let input: hooks::PostToolUseHookInput = parse(raw)?;
            let Some(file) = edited_file(&input.tool_name, &input.tool_input)? else {
                return Ok(());
            };
            match configured(&input.cwd)? {
                Configured::None => return Ok(()),
                Configured::InvalidConfig { message, .. } => {
                    if is_config_file(&file) {
                        Some(Specific::PostToolUseHookSpecificOutput(
                            hooks::PostToolUseHookSpecificOutput {
                                additional_context: Some(bounded(
                                    [format!("codemap configuration error: {message}")],
                                    CONTEXT_LIMIT,
                                )),
                                classifier_context: None,
                                hook_event_name:
                                    hooks::PostToolUseHookSpecificOutputHookEventName::PostToolUse,
                                updated_mcp_tool_output: None,
                                updated_tool_output: None,
                            },
                        ))
                    } else {
                        None
                    }
                }
                Configured::Repo(repo) => {
                    post_edit_text(&repo, &mut Store::open(&repo.db_path)?, &file)?.map(|text| {
                        Specific::PostToolUseHookSpecificOutput(
                            hooks::PostToolUseHookSpecificOutput {
                                additional_context: Some(text),
                                classifier_context: None,
                                hook_event_name:
                                    hooks::PostToolUseHookSpecificOutputHookEventName::PostToolUse,
                                updated_mcp_tool_output: None,
                                updated_tool_output: None,
                            },
                        )
                    })
                }
            }
        }
        Action::FileChanged => {
            let input: hooks::FileChangedHookInput = parse(raw)?;
            let Configured::Repo(repo) = configured(&input.cwd)? else {
                return Ok(());
            };
            let mut store = Store::open(&repo.db_path)?;
            inventory::sync(&repo, &mut store, &Extractors::new()?)?;
            history::update(&repo, &mut store)?;
            None
        }
        Action::SessionEnd => {
            let input: hooks::SessionEndHookInput = parse(raw)?;
            let Configured::Repo(repo) = configured(&input.cwd)? else {
                return Ok(());
            };
            Store::open(&repo.db_path)?.write(|tx| {
                Ok(tx.execute(
                    "DELETE FROM hook_seen WHERE session_id = ?1",
                    [&input.session_id],
                )?)
            })?;
            None
        }
    };
    if let Some(specific) = output {
        let o = hooks::SyncHookJsonOutput {
            hook_specific_output: Some(specific),
            ..Default::default()
        };
        serde_json::to_writer(&mut *stdout, &o)?;
        stdout.flush()?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct CodexHookInput {
    cwd: String,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    tool_input: Option<Value>,
}

fn run_codex(action: Action, raw: &str, stdout: &mut impl Write) -> Result<()> {
    let input: CodexHookInput = parse(raw)?;
    let session_id = input.session_id.as_deref().unwrap_or("codex");
    let out: Option<Value> = match action {
        Action::SessionStart => match configured(&input.cwd)? {
            Configured::None => None,
            Configured::InvalidConfig { message, .. } => Some(json!({
                "continue": true,
                "hookSpecificOutput": {
                    "hookEventName": "SessionStart",
                    "additionalContext": bounded([format!("codemap configuration error: {message}")], CONTEXT_LIMIT),
                }
            })),
            Configured::Repo(repo) => {
                let mut store = Store::open(&repo.db_path)?;
                let (text, _watch) = session_start_summary(&repo, &mut store)?;
                if store.meta("history_head")?.is_some() {
                    let _ = history::update(&repo, &mut store);
                }
                Some(json!({
                    "continue": true,
                    "hookSpecificOutput": {
                        "hookEventName": "SessionStart",
                        "additionalContext": text,
                    }
                }))
            }
        },
        Action::History => {
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                history::update(&repo, &mut store)?;
            }
            None
        }
        Action::PreEdit => {
            let Configured::Repo(repo) = configured(&input.cwd)? else {
                return Ok(());
            };
            let Some(file) = generic_edited_file(&input.cwd, input.tool_input.as_ref()) else {
                return Ok(());
            };
            pre_edit_text(&repo, &mut Store::open(&repo.db_path)?, session_id, &file)?.map(|text| {
                json!({
                    "continue": true,
                    "hookSpecificOutput": {
                        "hookEventName": "PreToolUse",
                        "additionalContext": text,
                    }
                })
            })
        }
        Action::PostEdit => {
            let Some(file) = generic_edited_file(&input.cwd, input.tool_input.as_ref()) else {
                return Ok(());
            };
            match configured(&input.cwd)? {
                Configured::None => None,
                Configured::InvalidConfig { message, .. } => is_config_file(&file).then(|| {
                    json!({
                        "continue": true,
                        "hookSpecificOutput": {
                            "hookEventName": "PostToolUse",
                            "additionalContext": bounded([format!("codemap configuration error: {message}")], CONTEXT_LIMIT),
                        }
                    })
                }),
                Configured::Repo(repo) => {
                    post_edit_text(&repo, &mut Store::open(&repo.db_path)?, &file)?.map(|text| {
                        json!({
                            "continue": true,
                            "hookSpecificOutput": {
                                "hookEventName": "PostToolUse",
                                "additionalContext": text,
                            }
                        })
                    })
                }
            }
        }
        Action::FileChanged => {
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                inventory::sync(&repo, &mut store, &Extractors::new()?)?;
                history::update(&repo, &mut store)?;
            }
            None
        }
        Action::SessionEnd => {
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                Store::open(&repo.db_path)?.write(|tx| {
                    Ok(tx.execute("DELETE FROM hook_seen WHERE session_id = ?1", [session_id])?)
                })?;
            }
            None
        }
    };
    if let Some(value) = out {
        write_json(stdout, &value)?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AntigravityToolCall {
    #[serde(default)]
    args: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AntigravityHookInput {
    #[serde(default)]
    conversation_id: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    workspace_paths: Vec<String>,
    #[serde(default)]
    tool_call: Option<AntigravityToolCall>,
}

fn run_antigravity(action: Action, raw: &str, stdout: &mut impl Write) -> Result<()> {
    let input: AntigravityHookInput = parse(raw)?;
    let cwd = input
        .cwd
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| input.workspace_paths.first().map(String::as_str))
        .unwrap_or("");
    let session_id = input.conversation_id.as_deref().unwrap_or("antigravity");
    let response = match action {
        Action::PreEdit => json!({ "decision": "allow" }),
        Action::SessionStart => {
            if cwd.is_empty() {
                json!({})
            } else {
                match configured(cwd)? {
                    Configured::None => json!({}),
                    Configured::InvalidConfig { message, .. } => json!({
                        "injectSteps": [{
                            "systemMessage": {
                                "systemMessage": bounded([format!("codemap configuration error: {message}")], CONTEXT_LIMIT),
                            }
                        }]
                    }),
                    Configured::Repo(repo) => {
                        let mut store = Store::open(&repo.db_path)?;
                        let (text, _watch) = session_start_summary(&repo, &mut store)?;
                        if store.meta("history_head")?.is_some() {
                            let _ = history::update(&repo, &mut store);
                        }
                        json!({
                            "injectSteps": [{
                                "systemMessage": {
                                    "systemMessage": text,
                                }
                            }]
                        })
                    }
                }
            }
        }
        Action::PostEdit => {
            if !cwd.is_empty()
                && let Some(file) =
                    generic_edited_file(cwd, input.tool_call.as_ref().and_then(|t| t.args.as_ref()))
                && let Configured::Repo(repo) = configured(cwd)?
            {
                let mut store = Store::open(&repo.db_path)?;
                let _ = inventory::sync_file(&repo, &mut store, &Extractors::new()?, &file);
            }
            json!({})
        }
        Action::History => {
            if !cwd.is_empty()
                && let Configured::Repo(repo) = configured(cwd)?
            {
                let mut store = Store::open(&repo.db_path)?;
                history::update(&repo, &mut store)?;
            }
            json!({})
        }
        Action::FileChanged => {
            if !cwd.is_empty()
                && let Configured::Repo(repo) = configured(cwd)?
            {
                let mut store = Store::open(&repo.db_path)?;
                inventory::sync(&repo, &mut store, &Extractors::new()?)?;
                history::update(&repo, &mut store)?;
            }
            json!({})
        }
        Action::SessionEnd => {
            if !cwd.is_empty()
                && let Configured::Repo(repo) = configured(cwd)?
            {
                Store::open(&repo.db_path)?.write(|tx| {
                    Ok(tx.execute("DELETE FROM hook_seen WHERE session_id = ?1", [session_id])?)
                })?;
            }
            json!({})
        }
    };
    write_json(stdout, &response)
}

const HERMES_SESSION_MARKER: &str = "__hermes_session_start__";

#[derive(Deserialize)]
struct HermesHookInput {
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    tool_input: Option<Value>,
}

fn run_hermes(action: Action, raw: &str, stdout: &mut impl Write) -> Result<()> {
    let input: HermesHookInput = parse(raw)?;
    let cwd = input.cwd.as_deref().unwrap_or("");
    let session_id = input.session_id.as_deref().unwrap_or("");
    let response = match action {
        Action::SessionStart => {
            if cwd.is_empty() {
                json!({})
            } else {
                match configured(cwd)? {
                    Configured::None => json!({}),
                    Configured::InvalidConfig { message, .. } => json!({
                        "context": bounded([format!("codemap configuration error: {message}")], CONTEXT_LIMIT),
                    }),
                    Configured::Repo(repo) => {
                        let mut store = Store::open(&repo.db_path)?;
                        if !session_id.is_empty() {
                            let seen: Option<i64> = store
                                .conn()
                                .query_row(
                                    "SELECT 1 FROM hook_seen WHERE session_id = ?1 AND path = ?2",
                                    params![session_id, HERMES_SESSION_MARKER],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            if seen.is_some() {
                                return write_json(stdout, &json!({}));
                            }
                        }
                        let (text, _watch) = session_start_summary(&repo, &mut store)?;
                        if store.meta("history_head")?.is_some() {
                            let _ = history::update(&repo, &mut store);
                        }
                        if !session_id.is_empty() {
                            store.write(|tx| {
                                tx.execute(
                                    "INSERT INTO hook_seen(session_id, path, with_history) VALUES (?1, ?2, 1)
                                     ON CONFLICT(session_id, path) DO NOTHING",
                                    params![session_id, HERMES_SESSION_MARKER],
                                )?;
                                Ok(())
                            })?;
                        }
                        json!({ "context": text })
                    }
                }
            }
        }
        Action::PostEdit => {
            if !cwd.is_empty()
                && let Some(file) = generic_edited_file(cwd, input.tool_input.as_ref())
                && let Configured::Repo(repo) = configured(cwd)?
            {
                let mut store = Store::open(&repo.db_path)?;
                let _ = inventory::sync_file(&repo, &mut store, &Extractors::new()?, &file);
            }
            json!({})
        }
        Action::PreEdit => json!({}),
        Action::History => {
            if !cwd.is_empty()
                && let Configured::Repo(repo) = configured(cwd)?
            {
                let mut store = Store::open(&repo.db_path)?;
                history::update(&repo, &mut store)?;
            }
            json!({})
        }
        Action::FileChanged => {
            if !cwd.is_empty()
                && let Configured::Repo(repo) = configured(cwd)?
            {
                let mut store = Store::open(&repo.db_path)?;
                inventory::sync(&repo, &mut store, &Extractors::new()?)?;
                history::update(&repo, &mut store)?;
            }
            json!({})
        }
        Action::SessionEnd => {
            if !cwd.is_empty()
                && !session_id.is_empty()
                && let Configured::Repo(repo) = configured(cwd)?
            {
                Store::open(&repo.db_path)?.write(|tx| {
                    Ok(tx.execute("DELETE FROM hook_seen WHERE session_id = ?1", [session_id])?)
                })?;
            }
            json!({})
        }
    };
    write_json(stdout, &response)
}

fn is_fixture_manifest(rel: &str) -> bool {
    rel.starts_with("fixtures/")
        || rel.contains("/fixtures/")
        || rel.starts_with("examples/")
        || rel.contains("/examples/")
        || rel.starts_with("test/")
        || rel.contains("/test/")
        || rel.starts_with("tests/")
        || rel.contains("/tests/")
        || rel.contains("/__tests__/")
}

fn session_start_summary(repo: &Repo, store: &mut Store) -> Result<(String, Vec<String>)> {
    // One filesystem scan and one graph load feed sync, manifests, hubs, diagnostics, and watches.
    let (report, scan) = inventory::sync_with_scan(repo, store, &Extractors::new()?)?;
    let ctx = Ctx { repo, store };
    let git = project::git_state(repo)?;
    let manifests = project::manifests_from_scan(repo, store, &scan.manifests)?;

    let mut header = format!(
        "codemap indexed {} source files in {}",
        report.files,
        repo.root.display()
    );
    if report.unparsed > 0 {
        let mut stmt = store.conn().prepare(
            "SELECT coalesce(unparsed_reason, 'parse error'), count(*)
             FROM files
             WHERE lang IS NOT NULL AND parsed = 0
             GROUP BY 1
             ORDER BY 2 DESC, 1 ASC",
        )?;
        let breakdown: Vec<String> = stmt
            .query_map([], |r| {
                Ok(format!(
                    "{} {}",
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(0)?
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        if breakdown.is_empty() {
            header.push_str(&format!(" ({} unparsed)", report.unparsed));
        } else {
            header.push_str(&format!(
                " ({} unparsed: {})",
                report.unparsed,
                breakdown.join(", ")
            ));
        }
    }
    header.push('.');

    let mut lines = vec![header];
    match (&git.branch, &git.head) {
        (Some(b), Some(h)) => lines.push(format!("Branch {b} at {h}.")),
        (None, Some(h)) => lines.push(format!("Detached HEAD at {h}.")),
        _ => {}
    }
    if !git.changed_files.is_empty() {
        lines.push(format!(
            "{} files have uncommitted changes: {}.",
            git.changed_files.len(),
            joined(&git.changed_files, 200)
        ));
    }

    let graph = Graph::load(store.conn())?;
    if !graph.is_empty() {
        let ranks = graph.rank(&[], &repo.config.pagerank)?;
        let mut order: Vec<usize> = (0..graph.len())
            .filter(|&i| !graph.generated[i] && !graph.propagating_dependents_of(i).is_empty())
            .collect();
        order.sort_by(|a, b| ranks[*b].total_cmp(&ranks[*a]).then(a.cmp(b)));
        let hubs: Vec<String> = order
            .iter()
            .take(repo.config.session_start.hubs)
            .map(|&i| {
                format!(
                    "{} ({} importers)",
                    graph.paths[i],
                    graph.propagating_dependents_of(i).len()
                )
            })
            .collect();
        if !hubs.is_empty() {
            lines.push(format!("Most depended-on files: {}.", hubs.join(", ")));
        }
    }

    let d = render::diagnostics_with_graph(&ctx, Some(&graph), None, Some(usize::MAX))?;
    let mut diag_line = format!(
        "Import cycles: {}. Boundary violations: {}. Unresolved relative imports: {}.",
        d.import_cycles.len(),
        d.boundary_violations.len(),
        d.unresolved_imports.len()
    );
    if !d.unparsed_files.is_empty() {
        diag_line.push_str(&format!(" Unparsed files: {}.", d.unparsed_files.len()));
    }
    lines.push(diag_line);
    for note in &d.index_notes {
        lines.push(format!("{note}."));
    }

    lines.push(format!(
        "The ast-codemap MCP tools (repo={:?}) answer structure, blast radius, tests, symbols, owners, co-changes, and project commands directly without broad grep sweeps: repo_map({{focus?,limit?,repo?}}), file_context({{path,repo?}}), impact({{paths?,base?,repo?}}), symbol_search({{query,kind?,path_prefix?,exported_only?,limit?,repo?}}), ownership({{path_prefix?,repo?}}), diagnostics({{path_prefix?,repo?}}), project_info({{repo?}}); use the LSP tool for references and type errors.",
        repo.root.display().to_string()
    ));

    let total_manifests = manifests.len();
    let display_manifests: Vec<_> = if total_manifests > SESSION_START_MAX_MANIFESTS {
        let non_fixture: Vec<_> = manifests
            .iter()
            .filter(|m| !is_fixture_manifest(&m.path))
            .collect();
        if non_fixture.is_empty() {
            manifests.iter().take(SESSION_START_MAX_MANIFESTS).collect()
        } else {
            non_fixture
                .into_iter()
                .take(SESSION_START_MAX_MANIFESTS)
                .collect()
        }
    } else {
        manifests.iter().collect()
    };
    let script_budget = 120usize;
    for m in &display_manifests {
        let mut parts = vec![format!(
            "{} ({}{})",
            m.path,
            m.ecosystem,
            m.name
                .as_deref()
                .map(|n| format!(" {n}"))
                .unwrap_or_default()
        )];
        if let Some(r) = &m.runner {
            parts.push(format!("runner {r}"));
        }
        if !m.scripts.is_empty() {
            parts.push(format!(
                "scripts {}",
                joined(
                    &m.scripts.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
                    script_budget
                )
            ));
        }
        lines.push(format!("Manifest {}.", parts.join(", ")));
    }
    if total_manifests > display_manifests.len() {
        lines.push(format!(
            "(+ {} more manifests; call project_info for all.)",
            total_manifests - display_manifests.len()
        ));
    }

    let mut watch: Vec<String> = vec![repo.git_dir.join("HEAD").display().to_string()];
    if let Some(cfg) = crate::repo::Config::find_path(&repo.root) {
        watch.push(cfg.display().to_string());
    } else {
        watch.push(repo.root.join(CONFIG_FILE).display().to_string());
    }
    for rel in LOCATIONS.iter().chain([".gitattributes"].iter()) {
        let p = repo.root.join(rel);
        if p.is_file() {
            watch.push(p.display().to_string());
        }
    }
    for m in &scan.manifests {
        watch.push(repo.root.join(&m.rel).display().to_string());
    }
    for ts in &scan.ts_configs {
        watch.push(repo.root.join(&ts.rel).display().to_string());
    }
    Ok((bounded(lines, SESSION_START_LIMIT), watch))
}

fn pre_edit_text(
    repo: &Repo,
    store: &mut Store,
    session_id: &str,
    file: &Path,
) -> Result<Option<String>> {
    let Some(rel) = repo.relative(file) else {
        return Ok(None);
    };
    let history_ready = store.meta("history_head")?.is_some();
    let seen_with_history: Option<bool> = store
        .conn()
        .query_row(
            "SELECT with_history FROM hook_seen WHERE session_id = ?1 AND path = ?2",
            params![session_id, &rel],
            |r| r.get(0),
        )
        .optional()?;
    let history_only = match seen_with_history {
        Some(true) => return Ok(None),
        Some(false) if !history_ready => return Ok(None),
        Some(false) => true,
        None => false,
    };
    inventory::sync(repo, store, &Extractors::new()?)?;
    let indexed: bool =
        store
            .conn()
            .query_row("SELECT count(*) FROM files WHERE path = ?1", [&rel], |r| {
                r.get::<_, i64>(0)
            })?
            > 0;
    if !indexed {
        return Ok(None);
    }
    let history_ready = store.meta("history_head")?.is_some();
    store.write(|tx| {
        tx.execute(
            "INSERT INTO hook_seen(session_id, path, with_history) VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id, path) DO UPDATE SET with_history = excluded.with_history",
            params![session_id, &rel, history_ready],
        )?;
        Ok(())
    })?;
    let ctx = Ctx { repo, store };
    let fc = render::file_context(&ctx, &rel, Some(usize::MAX))?;
    let share = CONTEXT_LIMIT / 6;
    let mut facts = Vec::new();
    if !history_only {
        if !fc.dependents.is_empty() {
            let paths: Vec<String> = fc.dependents.iter().map(|d| d.path.clone()).collect();
            facts.push(format!(
                "{} files import it directly ({} at any depth): {}",
                paths.len(),
                fc.transitive_dependents,
                joined(&paths, share)
            ));
        }
        if !fc.tests.is_empty() {
            facts.push(format!(
                "tests that depend on it: {}",
                joined(&fc.tests, share)
            ));
        }
        if let Some(o) = &fc.codeowners
            && !o.owners.is_empty()
        {
            facts.push(format!("CODEOWNERS: {}", o.owners.join(" ")));
        }
    }
    if let Some(d) = &fc.main_developer {
        facts.push(format!(
            "main developer by commits: {} ({} of {})",
            d.name, d.revisions, d.total_revisions
        ));
    }
    if !fc.co_changes.is_empty() {
        let pairs: Vec<String> = fc
            .co_changes
            .iter()
            .map(|c| format!("{} ({}% of commits)", c.path, c.strength.degree))
            .collect();
        facts.push(format!(
            "usually changes together with: {}",
            joined(&pairs, share)
        ));
    }
    if facts.is_empty() {
        return Ok(None);
    }
    let text = bounded(
        std::iter::once(format!("codemap context for {rel}:"))
            .chain(facts.into_iter().map(|f| format!("- {f}"))),
        CONTEXT_LIMIT,
    );
    Ok(Some(text))
}

fn post_edit_text(repo: &Repo, store: &mut Store, file: &Path) -> Result<Option<String>> {
    let Some(rel) = repo.relative(file) else {
        return Ok(None);
    };
    let added = inventory::sync_file(repo, store, &Extractors::new()?, file)?;
    if added.is_empty() {
        return Ok(None);
    }
    let lines = added
        .into_iter()
        .map(|LineProblem { problem, line }| match problem {
            Problem::Unresolved { specifier } => {
                format!("- line {line}: import {specifier:?} does not resolve to a file")
            }
            Problem::Boundary { rule, target } => format!(
                "- line {line}: importing {target} breaks the .codemap.toml boundary rule {rule:?}"
            ),
        });
    let text = bounded(
        std::iter::once(format!("codemap: the edit to {rel} added import problems:")).chain(lines),
        CONTEXT_LIMIT,
    );
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_stops_at_the_limit() {
        let s = bounded(["abc".to_string(), "defg".to_string(), "h".to_string()], 8);
        assert_eq!(s, "abc\ndefg");
        assert!(
            bounded((0..10_000).map(|i| format!("line {i}")), CONTEXT_LIMIT)
                .chars()
                .count()
                <= CONTEXT_LIMIT
        );
    }

    #[test]
    fn joined_counts_the_rest() {
        let items: Vec<String> = ["aaaa", "bbbb", "cccc"].map(String::from).to_vec();
        assert_eq!(joined(&items, 10), "aaaa, bbbb, and 1 more");
        assert_eq!(joined(&items, 100), "aaaa, bbbb, cccc");
    }

    #[test]
    fn generated_types_parse_documented_inputs() {
        let i: hooks::PostToolUseHookInput = parse(
            r#"{"session_id":"s","transcript_path":"/t","cwd":"/r","permission_mode":"default","hook_event_name":"PostToolUse","tool_name":"Write","tool_input":{"file_path":"/r/a.ts","content":"x"},"tool_response":{"filePath":"/r/a.ts","type":"create"},"tool_use_id":"t","duration_ms":12}"#,
        )
        .unwrap();
        assert_eq!(
            edited_file(&i.tool_name, &i.tool_input).unwrap(),
            Some(PathBuf::from("/r/a.ts"))
        );
        let wrong = parse::<hooks::PreToolUseHookInput>(
            r#"{"session_id":"s","transcript_path":"/t","cwd":"/r","hook_event_name":"SessionEnd","reason":"other"}"#,
        );
        assert!(wrong.is_err());
    }

    #[test]
    fn output_serializes_only_the_fields_set() {
        let o = hooks::SyncHookJsonOutput {
            hook_specific_output: Some(Specific::PostToolUseHookSpecificOutput(
                hooks::PostToolUseHookSpecificOutput {
                    additional_context: Some("x".into()),
                    classifier_context: None,
                    hook_event_name: hooks::PostToolUseHookSpecificOutputHookEventName::PostToolUse,
                    updated_mcp_tool_output: None,
                    updated_tool_output: None,
                },
            )),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&o).unwrap(),
            r#"{"hookSpecificOutput":{"additionalContext":"x","hookEventName":"PostToolUse"}}"#
        );
    }
}
