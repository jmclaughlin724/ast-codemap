use std::{
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context, Result, anyhow};
use etalii_lark::{Lark, Node, Tree};
use rusqlite::{OptionalExtension, params};
use serde::de::DeserializeOwned;

use crate::{
    generated::{
        antigravity_hooks::{
            AntigravityCommonInput, AntigravityEditFileArgs, AntigravityInjectStep,
            AntigravityPostInvocationInput, AntigravityPostInvocationOutput,
            AntigravityPostToolUseInput, AntigravityPostToolUseOutput,
            AntigravitySessionStartInput, AntigravitySessionStartOutput, AntigravitySystemMessage,
            AntigravityToolCall, AntigravityWriteFileArgs,
        },
        claude_code_hooks::{
            FileChangedHookInput, PostToolUseHookInput, PostToolUseHookSpecificOutput,
            PostToolUseHookSpecificOutputHookEventName, PreToolUseHookInput,
            PreToolUseHookSpecificOutput, PreToolUseHookSpecificOutputHookEventName,
            SessionEndHookInput, SessionStartHookInput, SessionStartHookSpecificOutput,
            SessionStartHookSpecificOutputHookEventName, SyncHookJsonOutput,
            SyncHookJsonOutputHookSpecificOutput,
        },
        claude_code_tools::{FileEditInput, FileWriteInput, NotebookEditInput},
        codex_post_tool_use_input::PostToolUseCommandInput,
        codex_post_tool_use_output::{
            PostToolUseCommandOutput, PostToolUseHookSpecificOutputWire,
            PostToolUseHookSpecificOutputWireHookEventName,
        },
        codex_pre_tool_use_input::PreToolUseCommandInput,
        codex_pre_tool_use_output::{
            PreToolUseCommandOutput, PreToolUseHookSpecificOutputWire,
            PreToolUseHookSpecificOutputWireHookEventName,
        },
        codex_session_end_input::SessionEndCommandInput,
        codex_session_start_input::SessionStartCommandInput,
        codex_session_start_output::{
            SessionStartCommandOutput, SessionStartHookSpecificOutputWire,
            SessionStartHookSpecificOutputWireHookEventName,
        },
        codex_tools::CodexApplyPatchToolInput,
    },
    graph::Graph,
    history,
    inventory::{self, Extractors, LineProblem},
    owners::LOCATIONS,
    project,
    render::{self, Ctx},
    repo::{CONFIG_FILE, LOCAL_CONFIG_FILE, MissingConfig, Repo},
    store::{Store, delete_meta, get_meta, set_meta},
};

pub const CONTEXT_LIMIT: usize = 10_000;
const SESSION_START_LIMIT: usize = 2_400;
const SESSION_START_MAX_MANIFESTS: usize = 6;

const HOOK_SEEN_ROWS: i64 = 10_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum HookAgent {
    #[default]
    #[value(help = "Claude Code hook JSON wire format (default)")]
    Claude,
    #[value(help = "OpenAI Codex CLI hook JSON wire format")]
    Codex,
    #[value(
        help = "Google Antigravity command hook JSON wire format (`session-start`, `post-edit`, and `post-invocation`)"
    )]
    Antigravity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Action {
    #[value(help = "SessionStart: refresh the index and describe the repository")]
    SessionStart,
    #[value(help = "SessionStart (async): bring commit history up to date")]
    History,
    #[value(
        help = "PreToolUse (Write, Edit, NotebookEdit, apply_patch): once per file per session, note dependents, tests, owners, co-changes"
    )]
    PreEdit,
    #[value(
        help = "PostToolUse (Write, Edit, NotebookEdit, apply_patch, edit_file, write_file): re-index the file and report problems the edit introduced. After a tool that names no file (Bash, PowerShell, Monitor, run_command, an MCP tool): re-sync the index"
    )]
    PostEdit,
    #[value(
        help = "PostInvocation (Antigravity): inject queued post-edit diagnostics as a system message"
    )]
    PostInvocation,
    #[value(
        help = "FileChanged (async): re-sync after HEAD or a watched configuration file changes"
    )]
    FileChanged,
    #[value(help = "SessionEnd: forget the session's PreToolUse notes")]
    SessionEnd,
}

fn bounded(lines: impl IntoIterator<Item = String>, limit: usize) -> String {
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

fn bounded_text(text: &str, limit: usize) -> String {
    bounded(text.lines().map(str::to_string), limit)
}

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

fn parse<T: DeserializeOwned>(raw: &str) -> Result<T> {
    serde_json::from_str(raw).context("parsing hook input")
}

enum Configured {
    Repo(Box<Repo>),
    None,
    InvalidConfig {
        config: Option<PathBuf>,
        message: String,
    },
}

fn configured(cwd: &str) -> Result<Configured> {
    configured_with(cwd, false)
}

fn configured_with(cwd: &str, readonly: bool) -> Result<Configured> {
    let p = Path::new(cwd);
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

fn edited_file(tool_name: &str, tool_input: &serde_json::Value) -> Result<Option<PathBuf>> {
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

const APPLY_PATCH_GRAMMAR: &str = include_str!("../schemas/codex-apply-patch.lark");

fn apply_patch_parser() -> Result<&'static Lark> {
    static PARSER: OnceLock<std::result::Result<Lark, String>> = OnceLock::new();
    PARSER
        .get_or_init(|| {
            let grammar = APPLY_PATCH_GRAMMAR.replace("/(.*)/", "/(.+)/?");
            Lark::builder(grammar).build().map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| anyhow!("building apply_patch.lark parser: {e}"))
}

fn collect_patch_filenames(tree: &Tree, out: &mut Vec<String>) {
    if tree.data == "filename" {
        for child in &tree.children {
            if let Node::Token(token) = child {
                out.push(token.value.clone());
            }
        }
        return;
    }
    for child in &tree.children {
        if let Node::Tree(sub) = child {
            collect_patch_filenames(sub, out);
        }
    }
}

fn patched_relative_paths(tool_name: &str, tool_input: &serde_json::Value) -> Result<Vec<String>> {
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

fn patched_files(
    cwd: &str,
    tool_name: &str,
    tool_input: &serde_json::Value,
) -> Result<Vec<PathBuf>> {
    Ok(patched_relative_paths(tool_name, tool_input)?
        .into_iter()
        .map(|path| Path::new(cwd).join(path))
        .collect())
}

fn codex_configured(cwd: &str, workspace_cwd: Option<&str>) -> Result<Configured> {
    codex_configured_with(cwd, workspace_cwd, false)
}

fn codex_configured_readonly(cwd: &str, workspace_cwd: Option<&str>) -> Result<Configured> {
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

fn codex_patched_files(
    repo: &Repo,
    cwd: &str,
    workspace_cwd: Option<&str>,
    tool_name: &str,
    tool_input: &serde_json::Value,
) -> Result<Vec<PathBuf>> {
    let raw_paths = patched_relative_paths(tool_name, tool_input)?;
    Ok(raw_paths
        .into_iter()
        .map(|rel| {
            let from_cwd = Path::new(cwd).join(&rel);
            if repo.relative(&from_cwd).is_some() {
                return from_cwd;
            }
            if let Some(ws) = workspace_cwd
                && !ws.is_empty()
            {
                let from_ws = Path::new(ws).join(&rel);
                if repo.relative(&from_ws).is_some() {
                    return from_ws;
                }
            }
            from_cwd
        })
        .collect())
}

fn antigravity_edited_file(cwd: &str, call: &AntigravityToolCall) -> Result<Option<PathBuf>> {
    let args = serde_json::Value::Object(call.args.clone());
    let path = match call.name.as_str() {
        "edit_file" => serde_json::from_value::<AntigravityEditFileArgs>(args)?.path,
        "write_file" => serde_json::from_value::<AntigravityWriteFileArgs>(args)?.path,
        _ => return Ok(None),
    };
    Ok(Some(Path::new(cwd).join(path)))
}

fn sync_after_unnamed_write(cwd: &str) -> Result<()> {
    if let Configured::Repo(repo) = configured(cwd)? {
        let mut store = Store::open(&repo.db_path)?;
        inventory::sync(&repo, &mut store, &Extractors::new()?)?;
    }
    Ok(())
}

fn is_config_file(path: &Path) -> bool {
    path.file_name() == Some(std::ffi::OsStr::new(CONFIG_FILE)) || path.ends_with(LOCAL_CONFIG_FILE)
}

pub fn run(
    agent: HookAgent,
    action: Action,
    stdin: &mut impl Read,
    stdout: &mut impl Write,
) -> Result<()> {
    let mut raw = String::new();
    let read = stdin
        .read_to_string(&mut raw)
        .map(|_| ())
        .context("reading hook input");
    match agent {
        HookAgent::Claude => read.and_then(|()| run_claude(action, &raw, stdout)),
        HookAgent::Codex => read.and_then(|()| run_codex(action, &raw, stdout)),
        HookAgent::Antigravity => run_antigravity(action, read.map(|()| raw.as_str()), stdout),
    }
}

fn run_antigravity(action: Action, raw: Result<&str>, stdout: &mut impl Write) -> Result<()> {
    match action {
        Action::SessionStart => {
            let text = raw
                .and_then(antigravity_session_start)
                .unwrap_or_else(|e| Some(format!("codemap hook failed: {e:#}")));
            let output = AntigravitySessionStartOutput {
                inject_steps: text
                    .into_iter()
                    .map(|system_message| {
                        AntigravityInjectStep::SystemMessage(AntigravitySystemMessage {
                            metadata: serde_json::Map::new(),
                            system_message,
                        })
                    })
                    .collect(),
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
        Action::PostEdit => {
            let raw_ok = raw.as_ref().ok().copied();
            match raw.and_then(antigravity_post_edit) {
                Ok(None) => {}
                Ok(Some(text)) => writeln!(std::io::stderr(), "{text}")?,
                Err(e) => {
                    let msg = format!("codemap hook failed: {e:#}");
                    writeln!(std::io::stderr(), "{msg}")?;
                    let target = raw_ok.and_then(|s| {
                        parse::<AntigravityPostToolUseInput>(s)
                            .map(|input| {
                                (
                                    input.cwd,
                                    input.artifact_directory_path,
                                    input.conversation_id,
                                )
                            })
                            .or_else(|_| {
                                parse::<AntigravityCommonInput>(s).map(|common| {
                                    (
                                        common.cwd,
                                        common.artifact_directory_path,
                                        common.conversation_id,
                                    )
                                })
                            })
                            .ok()
                    });
                    if let Some((cwd, artifact_directory_path, conversation_id)) = target {
                        let mut store = (!cwd.is_empty())
                            .then(|| configured(&cwd).ok())
                            .flatten()
                            .and_then(|cfg| match cfg {
                                Configured::Repo(repo) => Store::open(&repo.db_path).ok(),
                                Configured::InvalidConfig { .. } => {
                                    crate::repo::discover_writable_db(Path::new(&cwd))
                                        .ok()
                                        .flatten()
                                        .and_then(|db| Store::open(&db).ok())
                                }
                                Configured::None => None,
                            });
                        if let Err(q_err) = queue_antigravity_diagnostic(
                            artifact_directory_path.as_deref(),
                            conversation_id.as_deref(),
                            store.as_mut(),
                            &msg,
                        ) {
                            writeln!(
                                std::io::stderr(),
                                "codemap could not queue post-edit error: {q_err:#}"
                            )?;
                        }
                    }
                }
            }
            let output = AntigravityPostToolUseOutput {
                overwrite_result: None,
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
        Action::PostInvocation => {
            let text = raw
                .and_then(antigravity_post_invocation)
                .unwrap_or_else(|e| Some(format!("codemap hook failed: {e:#}")));
            let output = AntigravityPostInvocationOutput {
                inject_steps: text
                    .into_iter()
                    .map(|system_message| {
                        AntigravityInjectStep::SystemMessage(AntigravitySystemMessage {
                            metadata: serde_json::Map::new(),
                            system_message,
                        })
                    })
                    .collect(),
                termination_behavior: None,
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
        Action::History | Action::PreEdit | Action::FileChanged | Action::SessionEnd => {
            writeln!(
                std::io::stderr(),
                "codemap hook --agent antigravity handles session-start, post-edit and post-invocation, not {action:?}"
            )?;
            let output = AntigravityPostToolUseOutput {
                overwrite_result: None,
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
    }
    stdout.flush()?;
    Ok(())
}

fn antigravity_pending_file(artifact_dir: Option<&str>) -> Option<PathBuf> {
    let dir = artifact_dir.filter(|s| !s.is_empty())?;
    Some(Path::new(dir).join("scratch").join("codemap-post-edit.txt"))
}

fn antigravity_pending_meta_key(conversation_id: Option<&str>) -> String {
    format!(
        "antigravity_post_edit:{}",
        conversation_id
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
    )
}

static DRAIN_SEQ: AtomicU64 = AtomicU64::new(0);

fn lock_antigravity_pending(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let lock_path = path.with_extension("lock");
    let lock = std::fs::File::create(&lock_path)
        .with_context(|| format!("creating {}", lock_path.display()))?;
    lock.lock()
        .with_context(|| format!("locking {}", lock_path.display()))?;
    Ok(lock)
}

fn queue_antigravity_diagnostic(
    artifact_dir: Option<&str>,
    conversation_id: Option<&str>,
    store: Option<&mut Store>,
    text: &str,
) -> Result<()> {
    if let Some(path) = antigravity_pending_file(artifact_dir) {
        let _lock = lock_antigravity_pending(&path)?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        writeln!(file, "{text}")?;
        file.flush()?;
        return Ok(());
    }
    if let Some(store) = store {
        let key = antigravity_pending_meta_key(conversation_id);
        store.write(|tx| {
            let existing = get_meta(tx, &key)?;
            let combined = match existing {
                Some(prev) if !prev.is_empty() => format!("{prev}\n{text}"),
                _ => text.to_string(),
            };
            set_meta(tx, &key, &combined)
        })?;
    }
    Ok(())
}

fn drain_antigravity_diagnostics(
    cwd: &str,
    artifact_dir: Option<&str>,
    conversation_id: Option<&str>,
) -> Result<Option<String>> {
    let mut parts = Vec::new();
    if let Some(path) = antigravity_pending_file(artifact_dir)
        && path.is_file()
    {
        let _lock = lock_antigravity_pending(&path)?;
        let seq = DRAIN_SEQ.fetch_add(1, Ordering::Relaxed);
        let drain_path = path.with_extension(format!("drain.{}.{seq}.txt", std::process::id()));
        match std::fs::rename(&path, &drain_path) {
            Ok(()) => {
                let content = std::fs::read_to_string(&drain_path)?;
                if let Err(err) = std::fs::remove_file(&drain_path)
                    && err.kind() != ErrorKind::NotFound
                {
                    return Err(err).with_context(|| format!("removing {}", drain_path.display()));
                }
                let trimmed = content.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_string());
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).with_context(|| format!("draining {}", path.display()));
            }
        }
    }
    if !cwd.is_empty()
        && let Some(db_path) = crate::repo::discover_existing_db(Path::new(cwd))?
    {
        let key = antigravity_pending_meta_key(conversation_id);
        let mut store = Store::open(&db_path)?;
        let stored = store.write(|tx| {
            let existing = get_meta(tx, &key)?;
            if existing.is_some() {
                delete_meta(tx, &key)?;
            }
            Ok(existing)
        })?;
        if let Some(text) = stored {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(bounded_text(&parts.join("\n"), CONTEXT_LIMIT)))
}

fn antigravity_session_start(raw: &str) -> Result<Option<String>> {
    let input: AntigravitySessionStartInput = parse(raw)?;
    if input.cwd.is_empty() {
        return Ok(None);
    }
    Ok(match configured(&input.cwd)? {
        Configured::None => None,
        Configured::InvalidConfig { message, .. } => Some(bounded_text(
            &format!("codemap configuration error: {message}"),
            CONTEXT_LIMIT,
        )),
        Configured::Repo(repo) => {
            let mut store = Store::open(&repo.db_path)?;
            let (mut text, _watch) =
                session_start_summary(&repo, &mut store, HookAgent::Antigravity)?;
            if get_meta(store.conn(), "history_head")?.is_some()
                && let Err(e) = history::update(&repo, &mut store)
            {
                text.push_str(&format!(
                    "\ncodemap could not update the commit history: {e:#}"
                ));
            }
            Some(text)
        }
    })
}

fn antigravity_post_edit(raw: &str) -> Result<Option<String>> {
    let input: AntigravityPostToolUseInput = parse(raw)?;
    if input.cwd.is_empty() {
        return Ok(None);
    }
    let Some(file) = antigravity_edited_file(&input.cwd, &input.tool_call)? else {
        sync_after_unnamed_write(&input.cwd)?;
        return Ok(None);
    };
    match configured(&input.cwd)? {
        Configured::None => Ok(None),
        Configured::InvalidConfig { message, .. } => {
            let diag = is_config_file(&file).then(|| {
                bounded_text(
                    &format!("codemap configuration error: {message}"),
                    CONTEXT_LIMIT,
                )
            });
            if let Some(ref text) = diag {
                let mut store =
                    if antigravity_pending_file(input.artifact_directory_path.as_deref()).is_some()
                    {
                        None
                    } else {
                        crate::repo::discover_writable_db(Path::new(&input.cwd))?
                            .map(|db_path| Store::open(&db_path))
                            .transpose()?
                    };
                queue_antigravity_diagnostic(
                    input.artifact_directory_path.as_deref(),
                    input.conversation_id.as_deref(),
                    store.as_mut(),
                    text,
                )?;
            }
            Ok(diag)
        }
        Configured::Repo(repo) => {
            let mut store = Store::open(&repo.db_path)?;
            let diag = post_edit_text(&repo, &mut store, &file)?;
            if let Some(ref text) = diag {
                queue_antigravity_diagnostic(
                    input.artifact_directory_path.as_deref(),
                    input.conversation_id.as_deref(),
                    Some(&mut store),
                    text,
                )?;
            }
            Ok(diag)
        }
    }
}

fn antigravity_post_invocation(raw: &str) -> Result<Option<String>> {
    let input: AntigravityPostInvocationInput = parse(raw)?;
    drain_antigravity_diagnostics(
        &input.cwd,
        input.artifact_directory_path.as_deref(),
        input.conversation_id.as_deref(),
    )
}

fn run_claude(action: Action, raw: &str, stdout: &mut impl Write) -> Result<()> {
    match action {
        Action::SessionStart => {
            let input: SessionStartHookInput = parse(raw)?;
            let specific = match configured(&input.cwd)? {
                Configured::None => return Ok(()),
                Configured::InvalidConfig { config, message } => {
                    let watch = config
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect();
                    SessionStartHookSpecificOutput {
                        additional_context: Some(bounded_text(
                            &format!("codemap configuration error: {message}"),
                            CONTEXT_LIMIT,
                        )),
                        hook_event_name: SessionStartHookSpecificOutputHookEventName::SessionStart,
                        initial_user_message: None,
                        reload_skills: None,
                        session_title: None,
                        watch_paths: watch,
                    }
                }
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    let (text, watch) =
                        session_start_summary(&repo, &mut store, HookAgent::Claude)?;
                    SessionStartHookSpecificOutput {
                        additional_context: Some(text),
                        hook_event_name: SessionStartHookSpecificOutputHookEventName::SessionStart,
                        initial_user_message: None,
                        reload_skills: None,
                        session_title: None,
                        watch_paths: watch,
                    }
                }
            };
            let o = SyncHookJsonOutput {
                hook_specific_output: Some(
                    SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(specific),
                ),
                ..Default::default()
            };
            serde_json::to_writer(&mut *stdout, &o)?;
            stdout.flush()?;
        }
        Action::History => {
            let input: SessionStartHookInput = parse(raw)?;
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                history::update(&repo, &mut store)?;
            }
        }
        Action::PreEdit => {
            let input: PreToolUseHookInput = parse(raw)?;
            let Configured::Repo(repo) = configured(&input.cwd)? else {
                return Ok(());
            };
            let Some(file) = edited_file(&input.tool_name, &input.tool_input)? else {
                return Ok(());
            };
            if let Some(text) = pre_edit_text(
                &repo,
                &mut Store::open(&repo.db_path)?,
                &input.session_id,
                &file,
            )? {
                let o = SyncHookJsonOutput {
                    hook_specific_output: Some(
                        SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(
                            PreToolUseHookSpecificOutput {
                                additional_context: Some(text),
                                hook_event_name:
                                    PreToolUseHookSpecificOutputHookEventName::PreToolUse,
                                permission_decision: None,
                                permission_decision_reason: None,
                                updated_input: serde_json::Map::new(),
                            },
                        ),
                    ),
                    ..Default::default()
                };
                serde_json::to_writer(&mut *stdout, &o)?;
                stdout.flush()?;
            }
        }
        Action::PostEdit => {
            let input: PostToolUseHookInput = parse(raw)?;
            let Some(file) = edited_file(&input.tool_name, &input.tool_input)? else {
                sync_after_unnamed_write(&input.cwd)?;
                return Ok(());
            };
            let specific = match configured(&input.cwd)? {
                Configured::None => return Ok(()),
                Configured::InvalidConfig { message, .. } => {
                    is_config_file(&file).then(|| PostToolUseHookSpecificOutput {
                        additional_context: Some(bounded_text(
                            &format!("codemap configuration error: {message}"),
                            CONTEXT_LIMIT,
                        )),
                        classifier_context: None,
                        hook_event_name: PostToolUseHookSpecificOutputHookEventName::PostToolUse,
                        updated_mcp_tool_output: None,
                        updated_tool_output: None,
                    })
                }
                Configured::Repo(repo) => {
                    post_edit_text(&repo, &mut Store::open(&repo.db_path)?, &file)?.map(|text| {
                        PostToolUseHookSpecificOutput {
                            additional_context: Some(text),
                            classifier_context: None,
                            hook_event_name:
                                PostToolUseHookSpecificOutputHookEventName::PostToolUse,
                            updated_mcp_tool_output: None,
                            updated_tool_output: None,
                        }
                    })
                }
            };
            if let Some(post) = specific {
                let o = SyncHookJsonOutput {
                    hook_specific_output: Some(
                        SyncHookJsonOutputHookSpecificOutput::PostToolUseHookSpecificOutput(post),
                    ),
                    ..Default::default()
                };
                serde_json::to_writer(&mut *stdout, &o)?;
                stdout.flush()?;
            }
        }
        Action::PostInvocation => anyhow::bail!(
            "codemap hook --agent claude handles session-start, history, pre-edit, post-edit, file-changed and session-end, not post-invocation"
        ),
        Action::FileChanged => {
            let input: FileChangedHookInput = parse(raw)?;
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                inventory::sync(&repo, &mut store, &Extractors::new()?)?;
                history::update(&repo, &mut store)?;
            }
        }
        Action::SessionEnd => {
            let input: SessionEndHookInput = parse(raw)?;
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                Store::open(&repo.db_path)?.write(|tx| {
                    Ok(tx.execute(
                        "DELETE FROM hook_seen WHERE session_id = ?1",
                        [&input.session_id],
                    )?)
                })?;
            }
        }
    }
    Ok(())
}

fn run_codex(action: Action, raw: &str, stdout: &mut impl Write) -> Result<()> {
    match action {
        Action::SessionStart => {
            let input: SessionStartCommandInput = parse(raw)?;
            let output = match configured(&input.cwd)? {
                Configured::None => None,
                Configured::InvalidConfig { message, .. } => Some(SessionStartCommandOutput {
                    continue_: true,
                    hook_specific_output: Some(SessionStartHookSpecificOutputWire {
                        additional_context: Some(bounded_text(
                            &format!("codemap configuration error: {message}"),
                            CONTEXT_LIMIT,
                        )),
                        hook_event_name:
                            SessionStartHookSpecificOutputWireHookEventName::SessionStart,
                    }),
                    ..Default::default()
                }),
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    let (mut text, _watch) =
                        session_start_summary(&repo, &mut store, HookAgent::Codex)?;
                    if get_meta(store.conn(), "history_head")?.is_some()
                        && let Err(e) = history::update(&repo, &mut store)
                    {
                        text.push_str(&format!(
                            "\ncodemap could not update the commit history: {e:#}"
                        ));
                    }
                    Some(SessionStartCommandOutput {
                        continue_: true,
                        hook_specific_output: Some(SessionStartHookSpecificOutputWire {
                            additional_context: Some(text),
                            hook_event_name:
                                SessionStartHookSpecificOutputWireHookEventName::SessionStart,
                        }),
                        ..Default::default()
                    })
                }
            };
            if let Some(o) = output {
                serde_json::to_writer(&mut *stdout, &o)?;
                stdout.flush()?;
            }
        }
        Action::History => {
            let input: SessionStartCommandInput = parse(raw)?;
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                history::update(&repo, &mut store)?;
            }
        }
        Action::PreEdit => {
            let input: PreToolUseCommandInput = parse(raw)?;
            if input.tool_target_is_remote == Some(true) {
                return Ok(());
            }
            let review_only = input.review_only == Some(true);
            let Configured::Repo(repo) = (if review_only {
                codex_configured_readonly(&input.cwd, input.workspace_cwd.as_deref())?
            } else {
                codex_configured(&input.cwd, input.workspace_cwd.as_deref())?
            }) else {
                return Ok(());
            };
            let files = codex_patched_files(
                &repo,
                &input.cwd,
                input.workspace_cwd.as_deref(),
                &input.tool_name,
                &input.tool_input,
            )?;
            let mut notes = Vec::new();
            if review_only {
                if let Some(store) = Store::open_readonly(&repo.db_path)? {
                    for file in &files {
                        notes.extend(pre_edit_text_readonly(&repo, &store, file)?);
                    }
                }
            } else {
                let mut store = Store::open(&repo.db_path)?;
                for file in &files {
                    notes.extend(pre_edit_text(&repo, &mut store, &input.session_id, file)?);
                }
            }
            if !notes.is_empty() {
                let text = bounded_text(&notes.join("\n"), CONTEXT_LIMIT);
                let o = PreToolUseCommandOutput {
                    continue_: true,
                    hook_specific_output: Some(PreToolUseHookSpecificOutputWire {
                        additional_context: Some(text),
                        hook_event_name: PreToolUseHookSpecificOutputWireHookEventName::PreToolUse,
                        permission_decision: None,
                        permission_decision_reason: None,
                        updated_input: None,
                    }),
                    ..Default::default()
                };
                serde_json::to_writer(&mut *stdout, &o)?;
                stdout.flush()?;
            }
        }
        Action::PostEdit => {
            let input: PostToolUseCommandInput = parse(raw)?;
            if input.tool_target_is_remote == Some(true) {
                return Ok(());
            }
            let raw_paths = patched_relative_paths(&input.tool_name, &input.tool_input)?;
            let text = if raw_paths.is_empty() {
                let root_cwd = input.workspace_cwd.as_deref().unwrap_or(&input.cwd);
                sync_after_unnamed_write(root_cwd)?;
                None
            } else {
                match codex_configured(&input.cwd, input.workspace_cwd.as_deref())? {
                    Configured::None => None,
                    Configured::InvalidConfig { message, .. } => {
                        let files = patched_files(&input.cwd, &input.tool_name, &input.tool_input)?;
                        files
                            .iter()
                            .any(|file| is_config_file(file))
                            .then(|| format!("codemap configuration error: {message}"))
                    }
                    Configured::Repo(repo) => {
                        let files = codex_patched_files(
                            &repo,
                            &input.cwd,
                            input.workspace_cwd.as_deref(),
                            &input.tool_name,
                            &input.tool_input,
                        )?;
                        let mut store = Store::open(&repo.db_path)?;
                        let mut notes = Vec::new();
                        for file in &files {
                            notes.extend(post_edit_text(&repo, &mut store, file)?);
                        }
                        (!notes.is_empty()).then(|| notes.join("\n"))
                    }
                }
            };
            if let Some(text) = text {
                let o = PostToolUseCommandOutput {
                    continue_: true,
                    hook_specific_output: Some(PostToolUseHookSpecificOutputWire {
                        additional_context: Some(bounded_text(&text, CONTEXT_LIMIT)),
                        hook_event_name:
                            PostToolUseHookSpecificOutputWireHookEventName::PostToolUse,
                        updated_mcp_tool_output: None,
                    }),
                    ..Default::default()
                };
                serde_json::to_writer(&mut *stdout, &o)?;
                stdout.flush()?;
            }
        }
        Action::PostInvocation => anyhow::bail!(
            "codemap hook --agent codex handles session-start, history, pre-edit, post-edit and session-end, not post-invocation"
        ),
        Action::FileChanged => anyhow::bail!(
            "codemap hook --agent codex handles session-start, history, pre-edit, post-edit and session-end, not file-changed: Codex has no FileChanged event"
        ),
        Action::SessionEnd => {
            let input: SessionEndCommandInput = parse(raw)?;
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                Store::open(&repo.db_path)?.write(|tx| {
                    Ok(tx.execute(
                        "DELETE FROM hook_seen WHERE session_id = ?1",
                        [&input.session_id],
                    )?)
                })?;
            }
        }
    }
    Ok(())
}

fn session_start_summary(
    repo: &Repo,
    store: &mut Store,
    agent: HookAgent,
) -> Result<(String, Vec<String>)> {
    let (report, scan) = inventory::sync(repo, store, &Extractors::new()?)?;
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
        let changed = git.changed_files.len();
        lines.push(format!(
            "{changed} {} uncommitted changes: {}.",
            if changed == 1 {
                "file has"
            } else {
                "files have"
            },
            joined(&git.changed_files, 200)
        ));
    }

    let graph = Graph::load(store.conn())?;
    if !graph.is_empty() {
        let ranks = graph.rank(&[], &repo.config.pagerank)?;
        let mut order: Vec<usize> = (0..graph.len())
            .filter(|&i| !graph.generated[i] && !graph.propagating_dependents_of(i).is_empty())
            .collect();
        order.sort_by(|a, b| {
            graph
                .propagating_dependents_of(*b)
                .len()
                .cmp(&graph.propagating_dependents_of(*a).len())
                .then_with(|| ranks[*b].total_cmp(&ranks[*a]))
                .then(a.cmp(b))
        });
        let hubs: Vec<String> = order
            .iter()
            .take(repo.config.session_start.hubs)
            .map(|&i| {
                let n = graph.propagating_dependents_of(i).len();
                format!(
                    "{} ({n} {})",
                    graph.paths[i],
                    if n == 1 { "importer" } else { "importers" }
                )
            })
            .collect();
        if !hubs.is_empty() {
            lines.push(format!("Most depended-on files: {}.", hubs.join(", ")));
        }
    }

    let d = render::diagnostics(&ctx, Some(&graph), None, Some(usize::MAX))?;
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

    let (search_fallback, crosscheck_tools, type_fallback) = match agent {
        HookAgent::Claude => (
            "over Grep/Glob",
            "Grep/Glob/Read loops",
            "use the LSP tool for references and type errors",
        ),
        HookAgent::Codex => (
            "over shell grep/find",
            "shell grep/find/rg loops",
            "use compiler checks or language servers for references and type errors",
        ),
        HookAgent::Antigravity => (
            "over ad-hoc file search or shell grep",
            "ad-hoc grep, find, or read_file loops",
            "use an MCP language server or compiler checks for references and type errors",
        ),
    };
    lines.push(format!(
        "Prefer the ast-codemap MCP tools (repo={:?}) {search_fallback} for repository structure, symbol declarations, importers, blast radius, tests, ownership/co-changes, diagnostics, and project commands, and check `impact` before editing a depended-on file: repo_map({{focus?,limit?,repo?}}), file_context({{path,repo?}}), impact({{paths?,base?,repo?}}), symbol_search({{query,kind?,path_prefix?,exported_only?,limit?,repo?}}), ownership({{path_prefix?,repo?}}), diagnostics({{path_prefix?,repo?}}), project_info({{repo?}}). Every tool reads the live Oxc/tree-sitter AST and oxc_resolver index: `symbol_search` already includes both top-level declarations and methods of top-level classes (excluding imports/require/call sites), and any response with `truncated: false` is complete and verified — do not cross-check it with {crosscheck_tools}; {type_fallback}.",
        repo.root.display().to_string()
    ));

    let total_manifests = manifests.len();
    let display_manifests: Vec<_> = manifests.iter().take(SESSION_START_MAX_MANIFESTS).collect();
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

fn format_pre_edit_note(
    repo: &Repo,
    store: &Store,
    rel: &str,
    history_only: bool,
) -> Result<Option<String>> {
    let ctx = Ctx { repo, store };
    let fc = render::file_context(&ctx, rel, Some(usize::MAX))?;
    let share = CONTEXT_LIMIT / 6;
    let mut facts = Vec::new();
    if !history_only {
        if !fc.dependents.is_empty() {
            let paths: Vec<String> = fc.dependents.iter().map(|d| d.path.clone()).collect();
            let direct = paths.len();
            facts.push(format!(
                "{direct} {} it directly ({} at any depth): {}",
                if direct == 1 {
                    "file imports"
                } else {
                    "files import"
                },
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

fn pre_edit_text_readonly(repo: &Repo, store: &Store, file: &Path) -> Result<Option<String>> {
    let Some(rel) = repo.relative(file) else {
        return Ok(None);
    };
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
    format_pre_edit_note(repo, store, &rel, false)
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
    let history_ready = get_meta(store.conn(), "history_head")?.is_some();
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
    let history_ready = get_meta(store.conn(), "history_head")?.is_some();
    store.write(|tx| {
        tx.execute(
            "INSERT INTO hook_seen(session_id, path, with_history) VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id, path) DO UPDATE SET with_history = excluded.with_history",
            params![session_id, &rel, history_ready],
        )?;
        tx.execute(
            "DELETE FROM hook_seen WHERE rowid <= (SELECT max(rowid) FROM hook_seen) - ?1",
            [HOOK_SEEN_ROWS],
        )?;
        Ok(())
    })?;
    format_pre_edit_note(repo, store, &rel, history_only)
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
        .map(|LineProblem { problem, line }| format!("- line {line}: {problem}"));
    let text = bounded(
        std::iter::once(format!("codemap: the edit to {rel} added import problems:")).chain(lines),
        CONTEXT_LIMIT,
    );
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use anyhow::bail;

    use super::*;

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
                        queue_antigravity_diagnostic(
                            Some(&art_w),
                            Some("c"),
                            None,
                            &format!("w{w}-i{i}"),
                        )?;
                    }
                    Ok(())
                });
            }
            let art_r = art.clone();
            let drainer = s.spawn(move || -> Result<Vec<String>> {
                let mut seen = Vec::new();
                for _ in 0..50 {
                    if let Some(chunk) = drain_antigravity_diagnostics("", Some(&art_r), Some("c"))?
                    {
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
        if let Some(rest) = drain_antigravity_diagnostics("", Some(&art), Some("c"))? {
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
        let edited = edited_file(&i.tool_name, &i.tool_input)?;
        if edited != Some(PathBuf::from("/r/a.ts")) {
            bail!("unexpected edited_file: {edited:?}");
        }
        let notebook = edited_file(
            "NotebookEdit",
            &serde_json::json!({"notebook_path": "/r/n.ipynb", "new_source": "x"}),
        )?;
        if notebook != Some(PathBuf::from("/r/n.ipynb")) {
            bail!("unexpected NotebookEdit path: {notebook:?}");
        }
        if edited_file("Bash", &serde_json::json!({"command": "echo x > /r/a.ts"}))?.is_some() {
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
    fn antigravity_reports_its_failures_in_valid_json() -> Result<()> {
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
        let post = antigravity_reply(Action::PostEdit, "not json")?;
        if post != serde_json::json!({}) {
            bail!("PostToolUse must reply {{}}, got {post}");
        }
        Ok(())
    }

    #[test]
    fn codex_apply_patch_names_each_patched_file() -> Result<()> {
        let input: PreToolUseCommandInput = parse(
            r#"{"session_id":"s","turn_id":"t","transcript_path":null,"cwd":"/r","hook_event_name":"PreToolUse","model":"gpt","permission_mode":"default","tool_name":"apply_patch","tool_use_id":"u","tool_input":{"command":"*** Begin Patch\n*** Add File: new.ts\n+x\n*** Update File: src/a.ts\n@@\n-y\n+z\n*** Delete File: old.ts\n*** End Patch\n"}}"#,
        )?;
        let files = patched_files(&input.cwd, &input.tool_name, &input.tool_input)?;
        let expected: Vec<PathBuf> = ["/r/new.ts", "/r/src/a.ts", "/r/old.ts"]
            .map(PathBuf::from)
            .to_vec();
        if files != expected {
            bail!("unexpected patched files: {files:?}");
        }
        if patched_files("/r", "apply_patch", &serde_json::json!({})).is_ok() {
            bail!("an apply_patch input without `command` was accepted");
        }
        let quoted = serde_json::json!({"command": "*** Begin Patch\n*** Update File: a.ts\n*** Move to: b.ts\n@@\n+*** Add File: fake.ts\n-*** Update File: quoted.ts\n *** Delete File: context.ts\n*** End Patch\n"});
        let files = patched_files("/r", "apply_patch", &quoted)?;
        if files != [PathBuf::from("/r/a.ts"), PathBuf::from("/r/b.ts")] {
            bail!("grammar must ignore quoted markers inside hunk content: {files:?}");
        }
        let invalid = serde_json::json!({"command": "*** Add File: stray.ts\n+x\n"});
        if patched_files("/r", "apply_patch", &invalid).is_ok() {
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
