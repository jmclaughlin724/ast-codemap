mod invocation;

use std::{
    collections::BTreeSet,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow, bail};

use crate::{
    generated::antigravity_hooks::{
        AntigravityInjectStep, AntigravityInvokeSubagentArgs, AntigravityPostInvocationInput,
        AntigravityPostInvocationOutput, AntigravityPostToolUseInput, AntigravityPostToolUseOutput,
        AntigravityPreInvocationOutput, AntigravityPreToolUseDecision, AntigravityPreToolUseInput,
        AntigravityPreToolUseOutput, AntigravityRunCommandArgs, AntigravitySessionStartOutput,
        AntigravitySystemMessage,
    },
    lang::Extractors,
    repo::Config,
    store::Store,
};

use super::{
    Action, CONTEXT_LIMIT, Configured, HookAgent,
    antigravity_queue::{
        WorkspaceResolution, drain_diagnostics, queue_diagnostic, queue_hook_error,
        resolve_antigravity_workspace,
    },
    bounded_text, configured, is_config_file, parse,
    policy::{
        PostEditCall, evaluate_invalid_config_pre_edit, evaluate_post_edit, evaluate_pre_edit,
        evaluate_prompt_context,
    },
    write_intent::{WriteIntent, antigravity_write_intent},
};

fn allow_output() -> AntigravityPreToolUseOutput {
    AntigravityPreToolUseOutput {
        decision: Some(AntigravityPreToolUseDecision::Allow),
        overwrite: serde_json::Map::new(),
        permission_overrides: Vec::new(),
        reason: None,
    }
}

fn deny_output(reason: String) -> AntigravityPreToolUseOutput {
    AntigravityPreToolUseOutput {
        decision: Some(AntigravityPreToolUseDecision::Deny),
        overwrite: serde_json::Map::new(),
        permission_overrides: Vec::new(),
        reason: Some(bounded_text(&reason, CONTEXT_LIMIT)),
    }
}

pub(super) fn format_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn evaluate_configured_pre_edit(
    dir: &Path,
    intent: &WriteIntent,
    ex: &Extractors,
    session_id: &str,
    artifact_dir: Option<&str>,
    conversation_id: Option<&str>,
) -> Result<AntigravityPreToolUseOutput> {
    match configured(dir)? {
        Configured::None => {
            for (file, text) in &intent.proposed_contents {
                if is_config_file(file)
                    && let Err(e) = Config::parse(file, text)
                {
                    return Ok(deny_output(format!(
                        "codemap: proposed {} is invalid: {e:#}",
                        file.display()
                    )));
                }
            }
            Ok(allow_output())
        }
        Configured::InvalidConfig { message, .. } => {
            let outcome = evaluate_invalid_config_pre_edit(&message, intent);
            Ok(match outcome.deny_reason {
                Some(reason) => deny_output(reason),
                None => allow_output(),
            })
        }
        Configured::Repo(repo) => {
            let mut store = Store::open(&repo.db_path)?;
            let outcome = evaluate_pre_edit(&repo, &mut store, ex, session_id, intent, false)?;
            if let Some(reason) = outcome.deny_reason {
                let full_reason = match outcome.context {
                    Some(divert) => format!("{reason}\n{divert}"),
                    None => reason,
                };
                return Ok(deny_output(full_reason));
            }
            if let Some(note) = outcome.context {
                queue_diagnostic(
                    artifact_dir,
                    conversation_id,
                    Some(&repo.root),
                    Some(&mut store),
                    &note,
                )?;
            }
            Ok(allow_output())
        }
    }
}

fn antigravity_pre_edit(raw: &str, ex: &Extractors) -> Result<AntigravityPreToolUseOutput> {
    let input: AntigravityPreToolUseInput = parse(raw)?;
    let resolution = resolve_antigravity_workspace(&input.cwd, &input.workspace_paths)?;
    if matches!(resolution, WorkspaceResolution::Empty) {
        return Ok(deny_output(
            "codemap: Antigravity PreToolUse input is missing cwd/workspacePaths".to_string(),
        ));
    }
    if input.tool_call.name == "invoke_subagent" {
        let repo_state = match resolution.active_cwd() {
            Some(active_cwd) => configured(active_cwd)?,
            None => Configured::None,
        };
        if let Configured::InvalidConfig { message, .. } = repo_state {
            return Ok(deny_output(format!(
                "codemap: .codemap.toml is invalid ({message}); fix the configuration file before invoking subagents"
            )));
        }
        if input.tool_call.args.is_empty() {
            return Ok(deny_output(
                "codemap: invoke_subagent requires nonempty TypeName, Role and Prompt (or nonempty Subagents)"
                    .to_string(),
            ));
        }
        let has_subagents = input.tool_call.args.contains_key("Subagents");
        let has_known_key = has_subagents
            || ["TypeName", "Role", "Prompt", "Model", "Workspace"]
                .iter()
                .any(|key| input.tool_call.args.contains_key(*key));
        if !has_known_key {
            if let Configured::Repo(repo) = repo_state {
                let mut store = Store::open(&repo.db_path)?;
                queue_diagnostic(
                    input.artifact_directory_path.as_deref(),
                    input.conversation_id.as_deref(),
                    Some(&repo.root),
                    Some(&mut store),
                    "codemap: invoke_subagent arguments used an unrecognized wire shape; allowed delegation without prompt owner enrichment",
                )?;
            }
            return Ok(allow_output());
        }
        let decoded = match serde_json::from_value::<AntigravityInvokeSubagentArgs>(
            serde_json::Value::Object(input.tool_call.args),
        ) {
            Ok(decoded) => decoded,
            Err(err) => {
                return Ok(deny_output(format!(
                    "codemap: invalid invoke_subagent arguments ({err}); expected nonempty TypeName, Role and Prompt (or nonempty Subagents)"
                )));
            }
        };
        let agents: Vec<(&str, &str, &str)> = if has_subagents {
            decoded
                .subagents
                .iter()
                .map(|agent| {
                    (
                        agent.type_name.as_str(),
                        agent.role.as_str(),
                        agent.prompt.as_str(),
                    )
                })
                .collect()
        } else {
            match (
                decoded.type_name.as_deref(),
                decoded.role.as_deref(),
                decoded.prompt.as_deref(),
            ) {
                (Some(type_name), Some(role), Some(prompt)) => vec![(type_name, role, prompt)],
                _ => Vec::new(),
            }
        };
        if agents.is_empty()
            || agents.iter().any(|(type_name, role, prompt)| {
                type_name.trim().is_empty() || role.trim().is_empty() || prompt.trim().is_empty()
            })
        {
            return Ok(deny_output(
                "codemap: invoke_subagent requires nonempty TypeName, Role and Prompt (or nonempty Subagents)"
                    .to_string(),
            ));
        }
        return match repo_state {
            Configured::None | Configured::InvalidConfig { .. } => Ok(allow_output()),
            Configured::Repo(repo) => {
                let mut store = Store::open(&repo.db_path)?;
                let prompt = agents
                    .iter()
                    .flat_map(|(_, role, prompt)| [*role, *prompt])
                    .collect::<Vec<_>>()
                    .join("\n");
                let session_id = input
                    .conversation_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("default");
                if let Some(note) =
                    evaluate_prompt_context(&repo, &mut store, ex, session_id, &prompt)?
                {
                    queue_diagnostic(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        Some(&repo.root),
                        Some(&mut store),
                        &note,
                    )?;
                }
                Ok(allow_output())
            }
        };
    }
    if let WorkspaceResolution::AllMissing { missing_roots } = &resolution
        && input.tool_call.name == "run_command"
    {
        if input.tool_call.args.is_empty() {
            bail!("Antigravity run_command hook payload has empty args");
        }
        let _decoded: AntigravityRunCommandArgs =
            serde_json::from_value(serde_json::Value::Object(input.tool_call.args.clone()))?;
        return Ok(deny_output(format!(
            "codemap: cannot validate run_command because workspace directory does not exist ({})",
            format_paths(missing_roots)
        )));
    }
    let cwd_for_intent = match resolution.active_cwd() {
        Some(dir) => dir
            .to_str()
            .ok_or_else(|| anyhow!("workspace path {} is not valid UTF-8", dir.display()))?,
        None => "",
    };
    let intent = antigravity_write_intent(cwd_for_intent, &input.tool_call, true)?;
    if let WorkspaceResolution::AllMissing { missing_roots } = &resolution {
        let relative_target = intent
            .targets
            .iter()
            .chain(intent.removed_paths.iter())
            .chain(intent.proposed_contents.iter().map(|(p, _)| p))
            .find(|p| !p.is_absolute());
        if let Some(rel) = relative_target {
            return Ok(deny_output(format!(
                "codemap: cannot validate relative path {} because workspace directory does not exist ({})",
                rel.display(),
                format_paths(missing_roots)
            )));
        }
    }
    let session_id = input
        .conversation_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("default");
    let has_any_path = !intent.targets.is_empty()
        || !intent.removed_paths.is_empty()
        || !intent.proposed_contents.is_empty();
    if !has_any_path {
        if let Some(active_cwd) = resolution.active_cwd() {
            return evaluate_configured_pre_edit(
                active_cwd,
                &intent,
                ex,
                session_id,
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
            );
        }
        if !intent.problems.is_empty() {
            let detail = intent
                .problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ");
            return Ok(deny_output(format!("codemap: {detail}")));
        }
        return Ok(allow_output());
    }
    let groups = super::policy::target_router::TargetGroups::from_pre_edit(&intent)?;
    for (_, message, bucket) in &groups.invalids {
        let outcome = evaluate_invalid_config_pre_edit(message, bucket);
        if let Some(reason) = outcome.deny_reason {
            return Ok(deny_output(reason));
        }
    }
    for (repo, bucket) in &groups.repos {
        let mut store = Store::open(&repo.db_path)?;
        let outcome = evaluate_pre_edit(repo, &mut store, ex, session_id, bucket, false)?;
        if let Some(reason) = outcome.deny_reason {
            let full_reason = match outcome.context {
                Some(divert) => format!("{reason}\n{divert}"),
                None => reason,
            };
            return Ok(deny_output(full_reason));
        }
        if let Some(note) = outcome.context {
            queue_diagnostic(
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
                Some(&repo.root),
                Some(&mut store),
                &note,
            )?;
        }
    }
    for (file, text) in &groups.unconfigured_proposed {
        if is_config_file(file)
            && let Err(e) = Config::parse(file, text)
        {
            return Ok(deny_output(format!(
                "codemap: proposed {} is invalid: {e:#}",
                file.display()
            )));
        }
    }
    if groups.repos.is_empty()
        && groups.invalids.is_empty()
        && !intent.problems.is_empty()
        && let Some(active_cwd) = resolution.active_cwd()
    {
        return evaluate_configured_pre_edit(
            active_cwd,
            &intent,
            ex,
            session_id,
            input.artifact_directory_path.as_deref(),
            input.conversation_id.as_deref(),
        );
    }
    Ok(allow_output())
}

fn antigravity_post_edit(raw: &str, ex: &Extractors) -> Result<Option<String>> {
    let input: AntigravityPostToolUseInput = parse(raw)?;
    let resolution = resolve_antigravity_workspace(&input.cwd, &input.workspace_paths)?;
    if matches!(resolution, WorkspaceResolution::Empty) {
        return Ok(None);
    }
    if matches!(resolution, WorkspaceResolution::AllMissing { .. })
        && input.tool_call.name == "run_command"
    {
        return Ok(None);
    }
    let cwd_for_intent = match resolution.active_cwd() {
        Some(dir) => dir
            .to_str()
            .ok_or_else(|| anyhow!("workspace path {} is not valid UTF-8", dir.display()))?,
        None => "",
    };
    let intent = antigravity_write_intent(cwd_for_intent, &input.tool_call, false)?;
    let groups = super::policy::target_router::TargetGroups::from_post_edit(
        &intent,
        resolution.active_cwd(),
    )?;
    let mut messages = Vec::new();
    let mut seen_messages = BTreeSet::new();
    for (dir, message, _) in &groups.invalids {
        let text = bounded_text(
            &format!("codemap configuration error: {message}"),
            CONTEXT_LIMIT,
        );
        let mut store = if input
            .artifact_directory_path
            .as_deref()
            .is_some_and(|s| !s.is_empty())
        {
            None
        } else {
            crate::repo::discover_writable_db(dir)?
                .map(|db_path| Store::open(&db_path))
                .transpose()?
        };
        queue_diagnostic(
            input.artifact_directory_path.as_deref(),
            input.conversation_id.as_deref(),
            Some(dir),
            store.as_mut(),
            &text,
        )?;
        if seen_messages.insert(text.clone()) {
            messages.push(text);
        }
    }
    for (repo, bucket) in &groups.repos {
        let mut store = Store::open(&repo.db_path)?;
        let session_id = input.conversation_id.as_deref().unwrap_or("");
        let outcome = evaluate_post_edit(
            repo,
            &mut store,
            ex,
            bucket,
            &PostEditCall {
                agent: HookAgent::Antigravity,
                session_id,
                context: session_id,
                tool_id: &input.tool_call.id,
                batch: false,
            },
            !intent.read_only && intent.direct_file.is_none(),
        )?;
        if let Some(text) = outcome.block_reason {
            queue_diagnostic(
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
                Some(&repo.root),
                Some(&mut store),
                &text,
            )?;
            if seen_messages.insert(text.clone()) {
                messages.push(text);
            }
        }
    }
    if messages.is_empty() {
        return Ok(None);
    }
    Ok(Some(bounded_text(&messages.join("\n"), CONTEXT_LIMIT)))
}

fn antigravity_post_invocation(raw: &str) -> Result<Option<String>> {
    let input: AntigravityPostInvocationInput = parse(raw)?;
    let resolution = resolve_antigravity_workspace(&input.cwd, &input.workspace_paths)?;
    drain_diagnostics(
        resolution.active_cwd(),
        &input.workspace_paths,
        input.artifact_directory_path.as_deref(),
        input.conversation_id.as_deref(),
    )
}

pub(crate) fn run(
    action: Action,
    raw: Result<&str>,
    ex: &Extractors,
    stdout: &mut impl Write,
) -> Result<()> {
    match action {
        Action::SessionStart => {
            let text = raw
                .and_then(|r| invocation::antigravity_session_start(r, ex))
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
        Action::PreInvocation => {
            let text = raw
                .and_then(|r| invocation::antigravity_pre_invocation(r, ex))
                .unwrap_or_else(|e| Some(format!("codemap hook failed: {e:#}")));
            let output = AntigravityPreInvocationOutput {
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
        Action::PreEdit => {
            let raw_ok = raw.as_ref().ok().copied();
            let output = match raw.and_then(|r| antigravity_pre_edit(r, ex)) {
                Ok(out) => out,
                Err(e) => {
                    let msg = format!("codemap hook failed: {e:#}");
                    writeln!(std::io::stderr(), "{msg}")?;
                    if let Err(q_err) = queue_hook_error(raw_ok, &msg) {
                        writeln!(
                            std::io::stderr(),
                            "codemap could not queue pre-edit error: {q_err:#}"
                        )?;
                    }
                    deny_output(msg)
                }
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
        Action::PostEdit => {
            let raw_ok = raw.as_ref().ok().copied();
            match raw.and_then(|r| antigravity_post_edit(r, ex)) {
                Ok(None) => {}
                Ok(Some(text)) => writeln!(std::io::stderr(), "{text}")?,
                Err(e) => {
                    let msg = format!("codemap hook failed: {e:#}");
                    writeln!(std::io::stderr(), "{msg}")?;
                    if let Err(q_err) = queue_hook_error(raw_ok, &msg) {
                        writeln!(
                            std::io::stderr(),
                            "codemap could not queue post-edit error: {q_err:#}"
                        )?;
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
        Action::History
        | Action::UserPromptSubmit
        | Action::SubagentStart
        | Action::PreSkillShellCommand
        | Action::PostToolUseFailure
        | Action::PostToolBatch
        | Action::PreCompact
        | Action::PostCompact
        | Action::CwdChanged
        | Action::DirectoryAdded
        | Action::FileChanged
        | Action::SessionEnd => {
            let msg = format!(
                "codemap hook --agent antigravity handles session-start, pre-invocation, pre-edit, post-edit and post-invocation, not {action:?}"
            );
            writeln!(std::io::stderr(), "{msg}")?;
            let output = AntigravityPostToolUseOutput {
                overwrite_result: None,
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
    }
    stdout.flush()?;
    Ok(())
}
