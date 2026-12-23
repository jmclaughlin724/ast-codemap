use std::io::Write;

use anyhow::{Result, bail};

use crate::{
    generated::{
        codex_post_compact_input::PostCompactCommandInput,
        codex_post_tool_use_input::PostToolUseCommandInput,
        codex_post_tool_use_output::{
            self, PostToolUseCommandOutput, PostToolUseHookSpecificOutputWire,
            PostToolUseHookSpecificOutputWireHookEventName,
        },
        codex_pre_compact_input::PreCompactCommandInput,
        codex_pre_tool_use_input::PreToolUseCommandInput,
        codex_pre_tool_use_output::{
            PreToolUseCommandOutput, PreToolUseDecisionWire, PreToolUseHookSpecificOutputWire,
            PreToolUseHookSpecificOutputWireHookEventName, PreToolUsePermissionDecisionWire,
        },
        codex_session_end_input::SessionEndCommandInput,
        codex_session_start_input::{SessionStartCommandInput, SessionStartCommandInputSource},
        codex_session_start_output::{
            SessionStartCommandOutput, SessionStartHookSpecificOutputWire,
            SessionStartHookSpecificOutputWireHookEventName,
        },
        codex_subagent_start_input::SubagentStartCommandInput,
        codex_subagent_start_output::{
            SubagentStartCommandOutput, SubagentStartHookSpecificOutputWire,
            SubagentStartHookSpecificOutputWireHookEventName,
        },
        codex_user_prompt_submit_input::UserPromptSubmitCommandInput,
        codex_user_prompt_submit_output::{
            UserPromptSubmitCommandOutput, UserPromptSubmitHookSpecificOutputWire,
            UserPromptSubmitHookSpecificOutputWireHookEventName,
        },
    },
    inventory::Extractors,
    store::Store,
};

use super::{
    Action, CONTEXT_LIMIT, Configured, HookAgent, bounded_text, clear_hook_seen, codex_configured,
    codex_configured_readonly, is_config_file, parse,
    policy::{
        evaluate_invalid_config_pre_edit, evaluate_non_write_pre_tool, evaluate_post_edit,
        evaluate_pre_edit, evaluate_prompt_context, evaluate_subagent_start, session_start_summary,
    },
    write_intent::codex_write_intent,
};

fn emit_json(stdout: &mut impl Write, v: &impl serde::Serialize) -> Result<()> {
    serde_json::to_writer(&mut *stdout, v)?;
    writeln!(stdout)?;
    Ok(())
}

pub(crate) fn run(
    action: Action,
    raw: &str,
    ex: &Extractors,
    stdout: &mut impl Write,
) -> Result<()> {
    match action {
        Action::SessionStart => {
            let input: SessionStartCommandInput = parse(raw)?;
            let Configured::Repo(repo) = configured_start(&input.cwd)? else {
                return Ok(());
            };
            let mut store = Store::open(&repo.db_path)?;
            if matches!(
                input.source,
                SessionStartCommandInputSource::Compact
                    | SessionStartCommandInputSource::Clear
                    | SessionStartCommandInputSource::Fork
            ) {
                clear_hook_seen(&mut store, &input.session_id)?;
            }
            let (summary, _) = session_start_summary(&repo, &mut store, ex, HookAgent::Codex)?;
            emit_json(
                stdout,
                &SessionStartCommandOutput {
                    continue_: true,
                    hook_specific_output: Some(SessionStartHookSpecificOutputWire {
                        additional_context: Some(summary),
                        hook_event_name:
                            SessionStartHookSpecificOutputWireHookEventName::SessionStart,
                    }),
                    stop_reason: None,
                    suppress_output: false,
                    system_message: None,
                },
            )?;
        }
        Action::UserPromptSubmit => {
            let input: UserPromptSubmitCommandInput = parse(raw)?;
            let Configured::Repo(repo) = configured_start(&input.cwd)? else {
                return Ok(());
            };
            let mut store = Store::open(&repo.db_path)?;
            if let Some(context) =
                evaluate_prompt_context(&repo, &mut store, ex, &input.session_id, &input.prompt)?
            {
                emit_json(
                    stdout,
                    &UserPromptSubmitCommandOutput {
                        continue_: true,
                        decision: None,
                        hook_specific_output: Some(UserPromptSubmitHookSpecificOutputWire {
                            additional_context: Some(context),
                            hook_event_name:
                                UserPromptSubmitHookSpecificOutputWireHookEventName::UserPromptSubmit,
                        }),
                        reason: None,
                        stop_reason: None,
                        suppress_output: false,
                        system_message: None,
                    },
                )?;
            }
        }
        Action::SubagentStart => {
            let input: SubagentStartCommandInput = parse(raw)?;
            let Configured::Repo(repo) = configured_start(&input.cwd)? else {
                return Ok(());
            };
            let mut store = Store::open(&repo.db_path)?;
            if let Some(context) =
                evaluate_subagent_start(&repo, &mut store, ex, HookAgent::Codex, &input.agent_type)?
            {
                emit_json(
                    stdout,
                    &SubagentStartCommandOutput {
                        continue_: true,
                        hook_specific_output: Some(SubagentStartHookSpecificOutputWire {
                            additional_context: Some(context),
                            hook_event_name:
                                SubagentStartHookSpecificOutputWireHookEventName::SubagentStart,
                        }),
                        stop_reason: None,
                        suppress_output: false,
                        system_message: None,
                    },
                )?;
            }
        }
        Action::PreEdit => {
            let input: PreToolUseCommandInput = parse(raw)?;
            let readonly = input.review_only == Some(true);
            if input.tool_target_is_remote == Some(true) && input.tool_name.starts_with("mcp__") {
                return Ok(());
            }
            let compute_contents = input.tool_target_is_remote != Some(true);
            let cfg = if readonly {
                codex_configured_readonly(&input.cwd, input.workspace_cwd.as_deref())?
            } else {
                codex_configured(&input.cwd, input.workspace_cwd.as_deref())?
            };
            if input.tool_name == "spawn_agent" {
                if let Configured::Repo(repo) = cfg
                    && let Some(mut store) = (if readonly {
                        Store::open_readonly(&repo.db_path)?
                    } else {
                        Some(Store::open(&repo.db_path)?)
                    })
                    && let Some(context) = evaluate_non_write_pre_tool(
                        &repo,
                        &mut store,
                        ex,
                        &input.tool_name,
                        &input.tool_input,
                    )?
                {
                    emit_pre_edit(stdout, None, Some(context))?;
                }
                return Ok(());
            }
            match cfg {
                Configured::None => {
                    let intent = codex_write_intent(
                        None,
                        &input.cwd,
                        input.workspace_cwd.as_deref(),
                        &input.tool_name,
                        &input.tool_input,
                        compute_contents,
                    )?;
                    for (file, text) in &intent.proposed_contents {
                        if is_config_file(file)
                            && let Err(e) = crate::repo::Config::parse(file, text)
                        {
                            emit_pre_edit(
                                stdout,
                                Some(bounded_text(
                                    &format!(
                                        "codemap: proposed {} is invalid: {e:#}",
                                        file.display()
                                    ),
                                    CONTEXT_LIMIT,
                                )),
                                None,
                            )?;
                            return Ok(());
                        }
                    }
                }
                Configured::InvalidConfig { message, .. } => {
                    let intent = codex_write_intent(
                        None,
                        &input.cwd,
                        input.workspace_cwd.as_deref(),
                        &input.tool_name,
                        &input.tool_input,
                        compute_contents,
                    )?;
                    let outcome = evaluate_invalid_config_pre_edit(&message, &intent);
                    emit_pre_edit(stdout, outcome.deny_reason, outcome.context)?;
                }
                Configured::Repo(repo) => {
                    let intent = codex_write_intent(
                        Some(&repo),
                        &input.cwd,
                        input.workspace_cwd.as_deref(),
                        &input.tool_name,
                        &input.tool_input,
                        compute_contents,
                    )?;
                    let Some(mut store) = (if readonly {
                        Store::open_readonly(&repo.db_path)?
                    } else {
                        Some(Store::open(&repo.db_path)?)
                    }) else {
                        if !intent.problems.is_empty() {
                            let detail = intent
                                .problems
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join("; ");
                            emit_pre_edit(
                                stdout,
                                Some(bounded_text(&format!("codemap: {detail}"), CONTEXT_LIMIT)),
                                None,
                            )?;
                            return Ok(());
                        }
                        for (file, text) in &intent.proposed_contents {
                            if is_config_file(file)
                                && let Err(e) = crate::repo::Config::parse(file, text)
                            {
                                emit_pre_edit(
                                    stdout,
                                    Some(bounded_text(
                                        &format!(
                                            "codemap: proposed {} is invalid: {e:#}",
                                            file.display()
                                        ),
                                        CONTEXT_LIMIT,
                                    )),
                                    None,
                                )?;
                                return Ok(());
                            }
                        }
                        return Ok(());
                    };
                    let outcome = evaluate_pre_edit(
                        &repo,
                        &mut store,
                        ex,
                        &input.session_id,
                        &intent,
                        readonly,
                    )?;
                    emit_pre_edit(stdout, outcome.deny_reason, outcome.context)?;
                }
            }
        }
        Action::PostEdit => {
            let input: PostToolUseCommandInput = parse(raw)?;
            if input.tool_target_is_remote == Some(true) {
                return Ok(());
            }
            match codex_configured(&input.cwd, input.workspace_cwd.as_deref())? {
                Configured::None => {}
                Configured::InvalidConfig { message, .. } => {
                    let reason = bounded_text(
                        &format!("codemap: .codemap.toml is invalid: {message}"),
                        CONTEXT_LIMIT,
                    );
                    emit_json(
                        stdout,
                        &PostToolUseCommandOutput {
                            continue_: true,
                            decision: Some(codex_post_tool_use_output::BlockDecisionWire::Block),
                            hook_specific_output: Some(PostToolUseHookSpecificOutputWire {
                                additional_context: Some(reason.clone()),
                                hook_event_name:
                                    PostToolUseHookSpecificOutputWireHookEventName::PostToolUse,
                                updated_mcp_tool_output: None,
                            }),
                            reason: Some(reason),
                            stop_reason: None,
                            suppress_output: false,
                            system_message: None,
                        },
                    )?;
                }
                Configured::Repo(repo) => {
                    let intent = codex_write_intent(
                        Some(&repo),
                        &input.cwd,
                        input.workspace_cwd.as_deref(),
                        &input.tool_name,
                        &input.tool_input,
                        false,
                    )?;
                    let mut store = Store::open(&repo.db_path)?;
                    let outcome = evaluate_post_edit(
                        &repo,
                        &mut store,
                        ex,
                        &intent,
                        (HookAgent::Codex, &input.session_id, &input.tool_use_id),
                        !intent.read_only && intent.direct_file.is_none(),
                    )?;
                    if let Some(reason) = outcome.block_reason {
                        emit_json(
                            stdout,
                            &PostToolUseCommandOutput {
                                continue_: true,
                                decision: Some(
                                    codex_post_tool_use_output::BlockDecisionWire::Block,
                                ),
                                hook_specific_output: Some(PostToolUseHookSpecificOutputWire {
                                    additional_context: Some(reason.clone()),
                                    hook_event_name:
                                        PostToolUseHookSpecificOutputWireHookEventName::PostToolUse,
                                    updated_mcp_tool_output: None,
                                }),
                                reason: Some(reason),
                                stop_reason: None,
                                suppress_output: false,
                                system_message: None,
                            },
                        )?;
                    }
                }
            }
        }
        Action::PreCompact => {
            let input: PreCompactCommandInput = parse(raw)?;
            if let Configured::Repo(repo) = configured_start(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                clear_hook_seen(&mut store, &input.session_id)?;
            }
        }
        Action::PostCompact => {
            let input: PostCompactCommandInput = parse(raw)?;
            if let Configured::Repo(repo) = configured_start(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                clear_hook_seen(&mut store, &input.session_id)?;
            }
        }
        Action::SessionEnd => {
            let input: SessionEndCommandInput = parse(raw)?;
            if let Configured::Repo(repo) = configured_start(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                clear_hook_seen(&mut store, &input.session_id)?;
            }
        }
        Action::FileChanged => {
            bail!("Codex has no FileChanged event")
        }
        other => bail!(
            "codemap hook --agent codex handles session-start, user-prompt-submit, subagent-start, pre-edit, post-edit, pre-compact, post-compact and session-end, not {other:?}"
        ),
    }
    Ok(())
}

fn configured_start(cwd: &str) -> Result<Configured> {
    super::configured(cwd)
}

fn emit_pre_edit(
    stdout: &mut impl Write,
    deny_reason: Option<String>,
    context: Option<String>,
) -> Result<()> {
    if let Some(reason) = deny_reason {
        emit_json(
            stdout,
            &PreToolUseCommandOutput {
                continue_: true,
                decision: Some(PreToolUseDecisionWire::Block),
                hook_specific_output: Some(PreToolUseHookSpecificOutputWire {
                    additional_context: context,
                    hook_event_name: PreToolUseHookSpecificOutputWireHookEventName::PreToolUse,
                    permission_decision: Some(PreToolUsePermissionDecisionWire::Deny),
                    permission_decision_reason: Some(reason.clone()),
                    updated_input: None,
                }),
                reason: Some(reason),
                stop_reason: None,
                suppress_output: false,
                system_message: None,
            },
        )?;
    } else if let Some(note) = context {
        emit_json(
            stdout,
            &PreToolUseCommandOutput {
                continue_: true,
                decision: None,
                hook_specific_output: Some(PreToolUseHookSpecificOutputWire {
                    additional_context: Some(note),
                    hook_event_name: PreToolUseHookSpecificOutputWireHookEventName::PreToolUse,
                    permission_decision: None,
                    permission_decision_reason: None,
                    updated_input: None,
                }),
                reason: None,
                stop_reason: None,
                suppress_output: false,
                system_message: None,
            },
        )?;
    }
    Ok(())
}
