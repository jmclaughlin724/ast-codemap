use std::{ffi::OsStr, io::Write, path::Path};

use anyhow::{Context, Result, bail};
use ignore::{Match, gitignore::GitignoreBuilder, overrides::OverrideBuilder};

use crate::{
    generated::{
        claude_code_hooks::{
            ConfigChangeHookInput, ConfigChangeHookInputSource, CwdChangedHookInput,
            CwdChangedHookSpecificOutput, CwdChangedHookSpecificOutputHookEventName,
            DirectoryAddedHookInput, FileChangedHookInput, HookPermissionDecision,
            PostCompactHookInput, PostToolBatchHookInput, PostToolBatchHookSpecificOutput,
            PostToolBatchHookSpecificOutputHookEventName, PostToolUseFailureHookInput,
            PostToolUseFailureHookSpecificOutput,
            PostToolUseFailureHookSpecificOutputHookEventName, PostToolUseHookInput,
            PostToolUseHookSpecificOutput, PostToolUseHookSpecificOutputHookEventName,
            PreCompactHookInput, PreSkillShellCommandHookInput,
            PreSkillShellCommandHookSpecificOutput,
            PreSkillShellCommandHookSpecificOutputHookEventName, PreToolUseHookInput,
            PreToolUseHookSpecificOutput, PreToolUseHookSpecificOutputHookEventName,
            SessionEndHookInput, SessionStartHookInput, SessionStartHookInputSource,
            SessionStartHookSpecificOutput, SessionStartHookSpecificOutputHookEventName,
            SubagentStartHookInput, SubagentStartHookSpecificOutput,
            SubagentStartHookSpecificOutputHookEventName, SyncHookJsonOutput,
            SyncHookJsonOutputDecision, SyncHookJsonOutputHookSpecificOutput,
            UserPromptExpansionHookInput, UserPromptExpansionHookSpecificOutput,
            UserPromptExpansionHookSpecificOutputHookEventName, UserPromptSubmitHookInput,
            UserPromptSubmitHookSpecificOutput, UserPromptSubmitHookSpecificOutputHookEventName,
        },
        claude_code_settings::ClaudeCodeSettings,
    },
    history,
    inventory::{self, Extractors},
    repo::Repo,
    store::Store,
};

use super::{
    Action, CONTEXT_LIMIT, Configured, HookAgent, bounded_text, clear_hook_seen, configured,
    is_config_file, parse,
    policy::{
        evaluate_invalid_config_pre_edit, evaluate_non_write_pre_tool, evaluate_post_edit,
        evaluate_pre_edit, evaluate_prompt_context, evaluate_subagent_start,
        repo_watch_paths_for_cwd, session_start_summary,
    },
    shell::{powershell_write_analysis, shell_write_analysis},
    write_intent::{IntentProblem, WriteIntent, claude_write_intent},
};

fn emit_json(stdout: &mut impl Write, output: &SyncHookJsonOutput) -> Result<()> {
    serde_json::to_writer(&mut *stdout, output)?;
    stdout.flush()?;
    Ok(())
}

fn is_git_head(repo: &Repo, changed: &Path) -> Result<bool> {
    let (Some(git_dir), Some(parent)) = (&repo.git_dir, changed.parent()) else {
        return Ok(false);
    };
    if changed.file_name() != Some(OsStr::new("HEAD")) {
        return Ok(false);
    }
    if parent == git_dir {
        return Ok(true);
    }
    match dunce::canonicalize(parent) {
        Ok(canonical) => Ok(canonical == *git_dir),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err).with_context(|| format!("resolving {}", parent.display())),
    }
}

fn is_inventory_input(repo: &Repo, rel: &str) -> Result<bool> {
    let rel_path = Path::new(rel);
    let Some(name) = rel_path.file_name().and_then(OsStr::to_str) else {
        return Ok(false);
    };
    if rel_path.starts_with(".git")
        || (rel_path.starts_with(crate::repo::STATE_DIR) && !is_config_file(rel_path))
    {
        return Ok(false);
    }
    let relevant = is_config_file(rel_path)
        || crate::owners::LOCATIONS.contains(&rel)
        || rel == ".gitattributes"
        || inventory::ManifestKind::from_name(name).is_some()
        || inventory::is_ts_config_name(name);
    if !relevant {
        return Ok(false);
    }
    let mut overrides = OverrideBuilder::new(&repo.root);
    for pattern in &repo.config.exclude {
        overrides
            .add(&format!("!{pattern}"))
            .with_context(|| format!("invalid exclude pattern {pattern:?}"))?;
    }
    if overrides.build()?.matched(rel_path, false).is_ignore() {
        return Ok(false);
    }
    let Some(git_dir) = &repo.git_dir else {
        return Ok(true);
    };
    let mut dir = rel_path.parent();
    while let Some(current) = dir {
        let gitignore = repo.root.join(current).join(".gitignore");
        if gitignore.is_file() {
            let mut builder = GitignoreBuilder::new(repo.root.join(current));
            if let Some(err) = builder.add(&gitignore) {
                return Err(err).with_context(|| format!("reading {}", gitignore.display()));
            }
            match builder
                .build()?
                .matched_path_or_any_parents(rel_path.strip_prefix(current)?, false)
            {
                Match::Ignore(_) => return Ok(false),
                Match::Whitelist(_) => return Ok(true),
                Match::None => {}
            }
        }
        dir = current.parent();
    }
    let exclude = git_dir.join("info").join("exclude");
    if exclude.is_file() {
        let mut builder = GitignoreBuilder::new(&repo.root);
        if let Some(err) = builder.add(&exclude) {
            return Err(err).with_context(|| format!("reading {}", exclude.display()));
        }
        if builder
            .build()?
            .matched_path_or_any_parents(rel_path, false)
            .is_ignore()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn run(
    action: Action,
    raw: &str,
    ex: &Extractors,
    stdout: &mut impl Write,
) -> Result<()> {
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
                    if matches!(
                        input.source,
                        SessionStartHookInputSource::Compact
                            | SessionStartHookInputSource::Clear
                            | SessionStartHookInputSource::Fork
                    ) {
                        clear_hook_seen(&mut store, &input.session_id)?;
                    }
                    let (text, watch) =
                        session_start_summary(&repo, &mut store, ex, HookAgent::Claude)?;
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
            emit_json(
                stdout,
                &SyncHookJsonOutput {
                    hook_specific_output: Some(
                        SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(
                            specific,
                        ),
                    ),
                    ..Default::default()
                },
            )?;
        }
        Action::History => {
            let input: SessionStartHookInput = parse(raw)?;
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                history::update(&repo, &mut store)?;
            }
        }
        Action::UserPromptSubmit => {
            let input: UserPromptSubmitHookInput = parse(raw)?;
            let context = match configured(&input.cwd)? {
                Configured::None => None,
                Configured::InvalidConfig { message, .. } => Some(bounded_text(
                    &format!("codemap configuration error: {message}"),
                    CONTEXT_LIMIT,
                )),
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    evaluate_prompt_context(
                        &repo,
                        &mut store,
                        ex,
                        &input.session_id,
                        &input.prompt,
                    )?
                }
            };
            if let Some(text) = context {
                emit_json(
                    stdout,
                    &SyncHookJsonOutput {
                        hook_specific_output: Some(
                            SyncHookJsonOutputHookSpecificOutput::UserPromptSubmitHookSpecificOutput(
                                UserPromptSubmitHookSpecificOutput {
                                    additional_context: Some(text),
                                    hook_event_name:
                                        UserPromptSubmitHookSpecificOutputHookEventName::UserPromptSubmit,
                                    session_title: None,
                                    suppress_original_prompt: None,
                                },
                            ),
                        ),
                        ..Default::default()
                    },
                )?;
            }
        }
        Action::UserPromptExpansion => {
            let input: UserPromptExpansionHookInput = parse(raw)?;
            let combined_prompt = if input.command_args.trim().is_empty() {
                input.prompt.clone()
            } else {
                format!("{}\n{}", input.command_args, input.prompt)
            };
            let context = match configured(&input.cwd)? {
                Configured::None => None,
                Configured::InvalidConfig { message, .. } => Some(bounded_text(
                    &format!("codemap configuration error: {message}"),
                    CONTEXT_LIMIT,
                )),
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    evaluate_prompt_context(
                        &repo,
                        &mut store,
                        ex,
                        &input.session_id,
                        &combined_prompt,
                    )?
                }
            };
            if let Some(text) = context {
                emit_json(
                    stdout,
                    &SyncHookJsonOutput {
                        hook_specific_output: Some(
                            SyncHookJsonOutputHookSpecificOutput::UserPromptExpansionHookSpecificOutput(
                                UserPromptExpansionHookSpecificOutput {
                                    additional_context: Some(text),
                                    hook_event_name:
                                        UserPromptExpansionHookSpecificOutputHookEventName::UserPromptExpansion,
                                    suppress_original_prompt: None,
                                },
                            ),
                        ),
                        ..Default::default()
                    },
                )?;
            }
        }
        Action::SubagentStart => {
            let input: SubagentStartHookInput = parse(raw)?;
            let context = match configured(&input.cwd)? {
                Configured::None => None,
                Configured::InvalidConfig { message, .. } => Some(bounded_text(
                    &format!("codemap configuration error: {message}"),
                    CONTEXT_LIMIT,
                )),
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    evaluate_subagent_start(
                        &repo,
                        &mut store,
                        ex,
                        HookAgent::Claude,
                        &input.agent_type,
                    )?
                }
            };
            if let Some(text) = context {
                emit_json(
                    stdout,
                    &SyncHookJsonOutput {
                        hook_specific_output: Some(
                            SyncHookJsonOutputHookSpecificOutput::SubagentStartHookSpecificOutput(
                                SubagentStartHookSpecificOutput {
                                    additional_context: Some(text),
                                    hook_event_name:
                                        SubagentStartHookSpecificOutputHookEventName::SubagentStart,
                                },
                            ),
                        ),
                        ..Default::default()
                    },
                )?;
            }
        }
        Action::PreEdit => {
            let input: PreToolUseHookInput = parse(raw)?;
            if matches!(
                input.tool_name.as_str(),
                "Grep" | "Glob" | "Agent" | "ExitPlanMode" | "AskUserQuestion" | "Workflow"
            ) {
                if let Configured::Repo(repo) = configured(&input.cwd)? {
                    let mut store = Store::open(&repo.db_path)?;
                    if let Some(text) = evaluate_non_write_pre_tool(
                        &repo,
                        &mut store,
                        ex,
                        &input.tool_name,
                        &input.tool_input,
                    )? {
                        emit_json(
                            stdout,
                            &SyncHookJsonOutput {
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
                            },
                        )?;
                    }
                }
                return Ok(());
            }
            let intent =
                claude_write_intent(&input.cwd, &input.tool_name, &input.tool_input, true)?;
            let outcome = match configured(&input.cwd)? {
                Configured::None => {
                    for (file, text) in &intent.proposed_contents {
                        if is_config_file(file)
                            && let Err(e) = crate::repo::Config::parse(file, text)
                        {
                            emit_json(
                                stdout,
                                &SyncHookJsonOutput {
                                    hook_specific_output: Some(
                                        SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(
                                            PreToolUseHookSpecificOutput {
                                                additional_context: None,
                                                hook_event_name:
                                                    PreToolUseHookSpecificOutputHookEventName::PreToolUse,
                                                permission_decision: Some(HookPermissionDecision::Deny),
                                                permission_decision_reason: Some(bounded_text(
                                                    &format!(
                                                        "codemap: proposed {} is invalid: {e:#}",
                                                        file.display()
                                                    ),
                                                    CONTEXT_LIMIT,
                                                )),
                                                updated_input: serde_json::Map::new(),
                                            },
                                        ),
                                    ),
                                    ..Default::default()
                                },
                            )?;
                            return Ok(());
                        }
                    }
                    return Ok(());
                }
                Configured::InvalidConfig { message, .. } => {
                    evaluate_invalid_config_pre_edit(&message, &intent)
                }
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    evaluate_pre_edit(&repo, &mut store, ex, &input.session_id, &intent, false)?
                }
            };
            if outcome.deny_reason.is_some() || outcome.context.is_some() {
                emit_json(
                    stdout,
                    &SyncHookJsonOutput {
                        hook_specific_output: Some(
                            SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(
                                PreToolUseHookSpecificOutput {
                                    additional_context: outcome.context,
                                    hook_event_name:
                                        PreToolUseHookSpecificOutputHookEventName::PreToolUse,
                                    permission_decision: outcome
                                        .deny_reason
                                        .as_ref()
                                        .map(|_| HookPermissionDecision::Deny),
                                    permission_decision_reason: outcome.deny_reason,
                                    updated_input: serde_json::Map::new(),
                                },
                            ),
                        ),
                        ..Default::default()
                    },
                )?;
            }
        }
        Action::PreSkillShellCommand => {
            let input: PreSkillShellCommandHookInput = parse(raw)?;
            let shell = if input.tool_name.eq_ignore_ascii_case("PowerShell") {
                powershell_write_analysis(&input.cwd, &input.tool_input.command)?
            } else {
                shell_write_analysis(&input.cwd, &input.tool_input.command)?
            };
            let intent = WriteIntent {
                read_only: shell.read_only,
                direct_file: None,
                targets: shell.targets,
                removed_paths: shell.removed_paths,
                proposed_contents: shell.proposed_contents,
                problems: shell
                    .problems
                    .into_iter()
                    .map(IntentProblem::Shell)
                    .collect(),
            };
            let outcome = match configured(&input.cwd)? {
                Configured::None => {
                    for (file, text) in &intent.proposed_contents {
                        if is_config_file(file)
                            && let Err(e) = crate::repo::Config::parse(file, text)
                        {
                            emit_json(
                                stdout,
                                &SyncHookJsonOutput {
                                    hook_specific_output: Some(
                                        SyncHookJsonOutputHookSpecificOutput::PreSkillShellCommandHookSpecificOutput(
                                            PreSkillShellCommandHookSpecificOutput {
                                                hook_event_name:
                                                    PreSkillShellCommandHookSpecificOutputHookEventName::PreSkillShellCommand,
                                                permission_decision: Some(
                                                    HookPermissionDecision::Deny,
                                                ),
                                                permission_decision_reason: Some(bounded_text(
                                                    &format!(
                                                        "codemap: proposed {} is invalid: {e:#}",
                                                        file.display()
                                                    ),
                                                    CONTEXT_LIMIT,
                                                )),
                                                updated_input: serde_json::Map::new(),
                                            },
                                        ),
                                    ),
                                    ..Default::default()
                                },
                            )?;
                            return Ok(());
                        }
                    }
                    return Ok(());
                }
                Configured::InvalidConfig { message, .. } => {
                    evaluate_invalid_config_pre_edit(&message, &intent)
                }
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    evaluate_pre_edit(&repo, &mut store, ex, &input.session_id, &intent, false)?
                }
            };
            if let Some(reason) = outcome.deny_reason {
                let full_reason = match outcome.context {
                    Some(divert) => bounded_text(&format!("{reason}\n{divert}"), CONTEXT_LIMIT),
                    None => reason,
                };
                emit_json(
                    stdout,
                    &SyncHookJsonOutput {
                        hook_specific_output: Some(
                            SyncHookJsonOutputHookSpecificOutput::PreSkillShellCommandHookSpecificOutput(
                                PreSkillShellCommandHookSpecificOutput {
                                    hook_event_name:
                                        PreSkillShellCommandHookSpecificOutputHookEventName::PreSkillShellCommand,
                                    permission_decision: Some(HookPermissionDecision::Deny),
                                    permission_decision_reason: Some(full_reason),
                                    updated_input: serde_json::Map::new(),
                                },
                            ),
                        ),
                        ..Default::default()
                    },
                )?;
            }
        }
        Action::PostEdit => {
            let input: PostToolUseHookInput = parse(raw)?;
            let intent =
                claude_write_intent(&input.cwd, &input.tool_name, &input.tool_input, false)?;
            match configured(&input.cwd)? {
                Configured::None => return Ok(()),
                Configured::InvalidConfig { message, .. } => {
                    let msg = bounded_text(
                        &format!("codemap configuration error: {message}"),
                        CONTEXT_LIMIT,
                    );
                    emit_json(
                        stdout,
                        &SyncHookJsonOutput {
                            decision: Some(SyncHookJsonOutputDecision::Block),
                            reason: Some(msg.clone()),
                            hook_specific_output: Some(
                                SyncHookJsonOutputHookSpecificOutput::PostToolUseHookSpecificOutput(
                                    PostToolUseHookSpecificOutput {
                                        additional_context: Some(msg),
                                        classifier_context: None,
                                        hook_event_name:
                                            PostToolUseHookSpecificOutputHookEventName::PostToolUse,
                                        updated_mcp_tool_output: None,
                                        updated_tool_output: None,
                                    },
                                ),
                            ),
                            ..Default::default()
                        },
                    )?;
                }
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    let outcome = evaluate_post_edit(
                        &repo,
                        &mut store,
                        ex,
                        &intent,
                        (HookAgent::Claude, &input.session_id, &input.tool_use_id),
                        !intent.read_only && intent.direct_file.is_none(),
                    )?;
                    if let Some(reason) = outcome.block_reason {
                        emit_json(
                            stdout,
                            &SyncHookJsonOutput {
                                decision: Some(SyncHookJsonOutputDecision::Block),
                                reason: Some(reason.clone()),
                                hook_specific_output: Some(
                                    SyncHookJsonOutputHookSpecificOutput::PostToolUseHookSpecificOutput(
                                        PostToolUseHookSpecificOutput {
                                            additional_context: Some(reason),
                                            classifier_context: None,
                                            hook_event_name:
                                                PostToolUseHookSpecificOutputHookEventName::PostToolUse,
                                            updated_mcp_tool_output: None,
                                            updated_tool_output: None,
                                        },
                                    ),
                                ),
                                ..Default::default()
                            },
                        )?;
                    }
                }
            }
        }
        Action::PostToolUseFailure => {
            let input: PostToolUseFailureHookInput = parse(raw)?;
            let is_write_tool = matches!(
                input.tool_name.as_str(),
                "Write" | "Edit" | "NotebookEdit" | "Bash" | "PowerShell" | "Monitor" | "REPL"
            ) || input.tool_name.starts_with("mcp__");
            let intent = if is_write_tool {
                claude_write_intent(&input.cwd, &input.tool_name, &input.tool_input, false)?
            } else {
                WriteIntent::default()
            };
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                let outcome = evaluate_post_edit(
                    &repo,
                    &mut store,
                    ex,
                    &intent,
                    (HookAgent::Claude, &input.session_id, &input.tool_use_id),
                    is_write_tool && !intent.read_only && intent.direct_file.is_none(),
                )?;
                if let Some(reason) = outcome.block_reason {
                    emit_json(
                        stdout,
                        &SyncHookJsonOutput {
                            hook_specific_output: Some(
                                SyncHookJsonOutputHookSpecificOutput::PostToolUseFailureHookSpecificOutput(
                                    PostToolUseFailureHookSpecificOutput {
                                        additional_context: Some(reason),
                                        hook_event_name:
                                            PostToolUseFailureHookSpecificOutputHookEventName::PostToolUseFailure,
                                    },
                                ),
                            ),
                            ..Default::default()
                        },
                    )?;
                }
            }
        }
        Action::PostToolBatch => {
            let input: PostToolBatchHookInput = parse(raw)?;
            let mut batch = WriteIntent::default();
            let mut inspect_unnamed = false;
            let mut operations = Vec::new();
            for call in &input.tool_calls {
                let is_write_tool = matches!(
                    call.tool_name.as_str(),
                    "Write" | "Edit" | "NotebookEdit" | "Bash" | "PowerShell" | "Monitor" | "REPL"
                ) || call.tool_name.starts_with("mcp__");
                if is_write_tool {
                    let intent =
                        claude_write_intent(&input.cwd, &call.tool_name, &call.tool_input, false)?;
                    if !intent.read_only {
                        inspect_unnamed |= intent.direct_file.is_none();
                        operations.push(&call.tool_use_id);
                    }
                    batch.targets.extend(intent.targets);
                    batch.proposed_contents.extend(intent.proposed_contents);
                }
            }
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                let outcome = evaluate_post_edit(
                    &repo,
                    &mut store,
                    ex,
                    &batch,
                    (
                        HookAgent::Claude,
                        &input.session_id,
                        &serde_json::to_string(&operations)?,
                    ),
                    inspect_unnamed,
                )?;
                if let Some(reason) = outcome.block_reason {
                    emit_json(
                        stdout,
                        &SyncHookJsonOutput {
                            hook_specific_output: Some(
                                SyncHookJsonOutputHookSpecificOutput::PostToolBatchHookSpecificOutput(
                                    PostToolBatchHookSpecificOutput {
                                        additional_context: Some(reason),
                                        hook_event_name:
                                            PostToolBatchHookSpecificOutputHookEventName::PostToolBatch,
                                    },
                                ),
                            ),
                            ..Default::default()
                        },
                    )?;
                }
            }
        }
        Action::PreCompact => {
            let input: PreCompactHookInput = parse(raw)?;
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                clear_hook_seen(&mut store, &input.session_id)?;
            }
        }
        Action::PostCompact => {
            let input: PostCompactHookInput = parse(raw)?;
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                clear_hook_seen(&mut store, &input.session_id)?;
            }
        }
        Action::CwdChanged => {
            let input: CwdChangedHookInput = parse(raw)?;
            let same_repo = match (configured(&input.old_cwd)?, configured(&input.new_cwd)?) {
                (Configured::Repo(old), Configured::Repo(new)) => old.root == new.root,
                (Configured::None, Configured::None) => true,
                _ => false,
            };
            if same_repo {
                return Ok(());
            }
            let watch = repo_watch_paths_for_cwd(&input.new_cwd, ex)?;
            emit_json(
                stdout,
                &SyncHookJsonOutput {
                    hook_specific_output: Some(
                        SyncHookJsonOutputHookSpecificOutput::CwdChangedHookSpecificOutput(
                            CwdChangedHookSpecificOutput {
                                hook_event_name:
                                    CwdChangedHookSpecificOutputHookEventName::CwdChanged,
                                watch_paths: watch,
                            },
                        ),
                    ),
                    ..Default::default()
                },
            )?;
        }
        Action::DirectoryAdded => {
            let input: DirectoryAddedHookInput = parse(raw)?;
            if let Configured::Repo(repo) = configured(&input.directory)? {
                let mut store = Store::open(&repo.db_path)?;
                inventory::sync(&repo, &mut store, ex)?;
            }
        }
        Action::ConfigChange => {
            let input: ConfigChangeHookInput = parse(raw)?;
            if input.source == ConfigChangeHookInputSource::PolicySettings {
                return Ok(());
            }
            if let Some(file_path) = input.file_path.as_deref()
                && !file_path.is_empty()
                && Path::new(file_path).is_file()
            {
                let text = std::fs::read_to_string(file_path)
                    .with_context(|| format!("reading settings file {file_path}"))?;
                let parsed: ClaudeCodeSettings = serde_json::from_str(&text)
                    .with_context(|| format!("parsing settings file {file_path}"))?;
                if parsed.disable_all_hooks == Some(true) {
                    emit_json(
                        stdout,
                        &SyncHookJsonOutput {
                            decision: Some(SyncHookJsonOutputDecision::Block),
                            reason: Some(format!(
                                "codemap blocked settings reload for {file_path}: disableAllHooks=true disables structural enforcement hooks"
                            )),
                            ..Default::default()
                        },
                    )?;
                }
            }
        }
        Action::FileChanged => {
            let input: FileChangedHookInput = parse(raw)?;
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let changed = Path::new(&input.file_path);
                if is_git_head(&repo, changed)? {
                    let mut store = Store::open(&repo.db_path)?;
                    inventory::sync(&repo, &mut store, ex)?;
                    history::update(&repo, &mut store)?;
                } else if let Some(rel) = repo.relative_or_uncreated(changed)?
                    && is_inventory_input(&repo, &rel)?
                {
                    let mut store = Store::open(&repo.db_path)?;
                    inventory::sync(&repo, &mut store, ex)?;
                }
            }
        }
        Action::SessionEnd => {
            let input: SessionEndHookInput = parse(raw)?;
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                clear_hook_seen(&mut store, &input.session_id)?;
            }
        }
        Action::PreInvocation | Action::PostInvocation => {
            bail!("codemap hook --agent claude does not handle {action:?} (Antigravity-only event)")
        }
    }
    Ok(())
}
