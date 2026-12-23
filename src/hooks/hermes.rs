use std::io::Write;

use anyhow::{Result, bail};

use crate::{
    generated::hermes_hooks::{
        HermesPostToolCallInput, HermesPostToolCallOutput, HermesPreLlmCallInput,
        HermesPreLlmCallOutput, HermesPreToolCallAction, HermesPreToolCallInput,
        HermesPreToolCallOutput, HermesSessionEventInput, HermesSessionStartOutput,
    },
    inventory::Extractors,
    repo::Config,
    store::Store,
};

use super::{
    Action, CONTEXT_LIMIT, Configured, HookAgent, bounded_text, clear_hook_seen, configured,
    is_config_file, parse,
    policy::{
        PostEditCall, evaluate_invalid_config_pre_edit, evaluate_non_write_pre_tool,
        evaluate_post_edit, evaluate_pre_edit, evaluate_prompt_context, evaluate_subagent_start,
        session_start_summary,
    },
    write_intent::hermes_write_intent,
};

fn emit_json(stdout: &mut impl Write, value: &impl serde::Serialize) -> Result<()> {
    serde_json::to_writer(&mut *stdout, value)?;
    writeln!(stdout)?;
    Ok(())
}

fn effective_session_id<'a>(session_id: Option<&'a str>, task_id: Option<&'a str>) -> &'a str {
    session_id
        .filter(|s| !s.is_empty())
        .or_else(|| task_id.filter(|s| !s.is_empty()))
        .unwrap_or("default")
}

pub(crate) fn run(
    action: Action,
    raw: &str,
    ex: &Extractors,
    stdout: &mut impl Write,
) -> Result<()> {
    match action {
        Action::SessionStart => {
            let input: HermesSessionEventInput = parse(raw)?;
            let content = match configured(&input.cwd)? {
                Configured::None => None,
                Configured::InvalidConfig { message, .. } => Some(bounded_text(
                    &format!("codemap configuration error: {message}"),
                    CONTEXT_LIMIT,
                )),
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    let (summary, _watch) =
                        session_start_summary(&repo, &mut store, ex, HookAgent::Hermes)?;
                    Some(summary)
                }
            };
            emit_json(stdout, &HermesSessionStartOutput { content })?;
        }
        Action::UserPromptSubmit => {
            let input: HermesPreLlmCallInput = parse(raw)?;
            let session_id = effective_session_id(input.session_id.as_deref(), None);
            let context = match configured(&input.cwd)? {
                Configured::None => None,
                Configured::InvalidConfig { message, .. } => Some(bounded_text(
                    &format!("codemap configuration error: {message}"),
                    CONTEXT_LIMIT,
                )),
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    let mut parts = Vec::new();
                    if input.in_delegated_child == Some(true)
                        && input.is_first_turn == Some(true)
                        && let Some(sub_ctx) = evaluate_subagent_start(
                            &repo,
                            &mut store,
                            ex,
                            HookAgent::Hermes,
                            "delegated_child",
                        )?
                    {
                        parts.push(sub_ctx);
                    }
                    if let Some(prompt) = input
                        .user_message
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        && let Some(prompt_ctx) =
                            evaluate_prompt_context(&repo, &mut store, ex, session_id, prompt)?
                    {
                        parts.push(prompt_ctx);
                    }
                    (!parts.is_empty()).then(|| bounded_text(&parts.join("\n"), CONTEXT_LIMIT))
                }
            };
            emit_json(stdout, &HermesPreLlmCallOutput { context })?;
        }
        Action::PreEdit => {
            let input: HermesPreToolCallInput = parse(raw)?;
            let args_value = serde_json::Value::Object(input.args);
            if matches!(input.tool_name.as_str(), "search_files" | "delegate_task") {
                let additional_context = match configured(&input.cwd)? {
                    Configured::Repo(repo) => {
                        let mut store = Store::open(&repo.db_path)?;
                        evaluate_non_write_pre_tool(
                            &repo,
                            &mut store,
                            ex,
                            effective_session_id(
                                input.session_id.as_deref(),
                                input.task_id.as_deref(),
                            ),
                            &input.tool_name,
                            &args_value,
                        )?
                    }
                    Configured::None | Configured::InvalidConfig { .. } => None,
                };
                emit_json(
                    stdout,
                    &HermesPreToolCallOutput {
                        action: None,
                        additional_context,
                        message: None,
                    },
                )?;
                return Ok(());
            }
            let intent = hermes_write_intent(&input.cwd, &input.tool_name, &args_value, true)?;
            let outcome = match configured(&input.cwd)? {
                Configured::None => {
                    for (file, text) in &intent.proposed_contents {
                        if is_config_file(file)
                            && let Err(e) = Config::parse(file, text)
                        {
                            emit_json(
                                stdout,
                                &HermesPreToolCallOutput {
                                    action: Some(HermesPreToolCallAction::Block),
                                    additional_context: None,
                                    message: Some(bounded_text(
                                        &format!(
                                            "codemap: proposed {} is invalid: {e:#}",
                                            file.display()
                                        ),
                                        CONTEXT_LIMIT,
                                    )),
                                },
                            )?;
                            return Ok(());
                        }
                    }
                    emit_json(
                        stdout,
                        &HermesPreToolCallOutput {
                            action: None,
                            additional_context: None,
                            message: None,
                        },
                    )?;
                    return Ok(());
                }
                Configured::InvalidConfig { message, .. } => {
                    evaluate_invalid_config_pre_edit(&message, &intent)
                }
                Configured::Repo(repo) => {
                    let session_id =
                        effective_session_id(input.session_id.as_deref(), input.task_id.as_deref());
                    let mut store = Store::open(&repo.db_path)?;
                    evaluate_pre_edit(&repo, &mut store, ex, session_id, &intent, false)?
                }
            };
            if let Some(reason) = outcome.deny_reason {
                let full_message = match outcome.context {
                    Some(divert) => bounded_text(&format!("{reason}\n{divert}"), CONTEXT_LIMIT),
                    None => reason,
                };
                emit_json(
                    stdout,
                    &HermesPreToolCallOutput {
                        action: Some(HermesPreToolCallAction::Block),
                        additional_context: None,
                        message: Some(full_message),
                    },
                )?;
            } else {
                emit_json(
                    stdout,
                    &HermesPreToolCallOutput {
                        action: None,
                        additional_context: outcome.context,
                        message: None,
                    },
                )?;
            }
        }
        Action::PostEdit => {
            let input: HermesPostToolCallInput = parse(raw)?;
            let args_value = serde_json::Value::Object(input.args);
            let intent = hermes_write_intent(&input.cwd, &input.tool_name, &args_value, false)?;
            let output = match configured(&input.cwd)? {
                Configured::None => HermesPostToolCallOutput {
                    additional_context: None,
                    block_reason: None,
                },
                Configured::InvalidConfig { message, .. } => HermesPostToolCallOutput {
                    additional_context: None,
                    block_reason: Some(bounded_text(
                        &format!("codemap configuration error: {message}"),
                        CONTEXT_LIMIT,
                    )),
                },
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    let session_id = input
                        .session_id
                        .as_deref()
                        .filter(|id| *id != "default")
                        .unwrap_or("");
                    let outcome = evaluate_post_edit(
                        &repo,
                        &mut store,
                        ex,
                        &intent,
                        &PostEditCall {
                            agent: HookAgent::Hermes,
                            session_id,
                            context: session_id,
                            tool_id: input.tool_call_id.as_deref().unwrap_or(""),
                            batch: false,
                        },
                        !intent.read_only && intent.direct_file.is_none(),
                    )?;
                    HermesPostToolCallOutput {
                        additional_context: None,
                        block_reason: outcome.block_reason,
                    }
                }
            };
            emit_json(stdout, &output)?;
        }
        Action::PreCompact | Action::PostCompact | Action::SessionEnd => {
            let input: HermesSessionEventInput = parse(raw)?;
            let session_id = effective_session_id(input.session_id.as_deref(), None);
            if let Configured::Repo(repo) = configured(&input.cwd)? {
                let mut store = Store::open(&repo.db_path)?;
                clear_hook_seen(&mut store, session_id)?;
            }
            emit_json(stdout, &serde_json::json!({}))?;
        }
        other => bail!(
            "codemap hook --agent hermes handles session-start, user-prompt-submit, pre-edit, post-edit, pre-compact, post-compact and session-end, not {other:?}"
        ),
    }
    Ok(())
}
