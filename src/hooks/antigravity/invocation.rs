use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::{
    generated::antigravity_hooks::{AntigravityPreInvocationInput, AntigravitySessionStartInput},
    history,
    hooks::{
        CONTEXT_LIMIT, Configured, HookAgent,
        antigravity_queue::{
            AntigravityPreInvocationState, WorkspaceResolution, antigravity_pre_invocation_file,
            drain_diagnostics, load_pre_invocation_state, resolve_antigravity_workspace,
            save_pre_invocation_state,
        },
        bounded_text, clear_hook_seen, configured, parse,
        policy::{evaluate_prompt_context, session_start_summary},
    },
    lang::Extractors,
    project,
    repo::{Config, Repo},
    store::{Store, get_meta},
};

use super::format_paths;

fn format_missing_workspace_notice(
    missing_roots: &[PathBuf],
    active_cwd: Option<&Path>,
) -> Option<(String, String)> {
    if missing_roots.is_empty() {
        return None;
    }
    let listed = format_paths(missing_roots);
    let text = match active_cwd {
        Some(active) => format!(
            "codemap: workspace path(s) do not exist ({listed}); using active workspace {}",
            active.display()
        ),
        None => format!(
            "codemap: workspace path(s) do not exist ({listed}); no active workspace is available"
        ),
    };
    let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
    Some((text, hash))
}

fn repo_config_stamp(repo_root: &Path) -> Result<Option<String>> {
    let Some(cfg) = Config::find_path(repo_root)? else {
        return Ok(None);
    };
    let meta = std::fs::metadata(&cfg)
        .with_context(|| format!("reading metadata of {}", cfg.display()))?;
    let mtime = meta
        .modified()
        .with_context(|| format!("reading modified time of {}", cfg.display()))?
        .duration_since(std::time::UNIX_EPOCH)
        .with_context(|| format!("computing modified timestamp of {}", cfg.display()))?
        .as_nanos();
    Ok(Some(format!("{}:{}:{mtime}", cfg.display(), meta.len())))
}

fn repo_head_stamp(repo: &Repo) -> Result<Option<String>> {
    let git = project::git_state(repo)?;
    Ok(Some(format!(
        "{}:{}",
        git.branch.unwrap_or_default(),
        git.head.unwrap_or_default()
    )))
}

pub(super) fn antigravity_session_start(raw: &str, ex: &Extractors) -> Result<Option<String>> {
    let input: AntigravitySessionStartInput = parse(raw)?;
    match resolve_antigravity_workspace(&input.cwd, &input.workspace_paths)? {
        WorkspaceResolution::Empty => Ok(None),
        WorkspaceResolution::AllMissing { missing_roots } => {
            let Some((notice, notice_hash)) = format_missing_workspace_notice(&missing_roots, None)
            else {
                return Ok(None);
            };
            let state = AntigravityPreInvocationState {
                last_initial_num_steps: Some(0.0),
                last_head: None,
                last_config_stamp: None,
                last_session_briefing_injected: false,
                last_user_input_hash: None,
                last_invalid_config_hash: None,
                last_missing_workspace_hash: Some(notice_hash),
            };
            save_pre_invocation_state(
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
                None,
                &state,
            )?;
            Ok(Some(bounded_text(&notice, CONTEXT_LIMIT)))
        }
        WorkspaceResolution::Active { cwd, missing_roots } => {
            let missing_notice = format_missing_workspace_notice(&missing_roots, Some(&cwd));
            let missing_hash = missing_notice.as_ref().map(|(_, h)| h.clone());
            Ok(match configured(&cwd)? {
                Configured::None => {
                    if let Some((notice, _)) = missing_notice {
                        let state = AntigravityPreInvocationState {
                            last_initial_num_steps: Some(0.0),
                            last_head: None,
                            last_config_stamp: None,
                            last_session_briefing_injected: false,
                            last_user_input_hash: None,
                            last_invalid_config_hash: None,
                            last_missing_workspace_hash: missing_hash,
                        };
                        save_pre_invocation_state(
                            input.artifact_directory_path.as_deref(),
                            input.conversation_id.as_deref(),
                            None,
                            &state,
                        )?;
                        Some(bounded_text(&notice, CONTEXT_LIMIT))
                    } else {
                        None
                    }
                }
                Configured::InvalidConfig { message, .. } => {
                    let mut parts = vec![format!("codemap configuration error: {message}")];
                    if let Some((notice, _)) = missing_notice {
                        parts.push(notice);
                    }
                    let text = bounded_text(&parts.join("\n"), CONTEXT_LIMIT);
                    let mut store = if antigravity_pre_invocation_file(
                        input.artifact_directory_path.as_deref(),
                    )
                    .is_some()
                    {
                        None
                    } else {
                        crate::repo::discover_writable_db(&cwd)?
                            .map(|db_path| Store::open(&db_path))
                            .transpose()?
                    };
                    let state = AntigravityPreInvocationState {
                        last_initial_num_steps: Some(0.0),
                        last_head: None,
                        last_config_stamp: None,
                        last_session_briefing_injected: true,
                        last_user_input_hash: None,
                        last_invalid_config_hash: Some(
                            blake3::hash(message.as_bytes()).to_hex().to_string(),
                        ),
                        last_missing_workspace_hash: missing_hash,
                    };
                    save_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        store.as_mut(),
                        &state,
                    )?;
                    Some(text)
                }
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    let (mut text, _watch) =
                        session_start_summary(&repo, &mut store, ex, HookAgent::Antigravity)?;
                    if get_meta(store.conn(), "history_head")?.is_some()
                        && let Err(e) = history::update(&repo, &mut store)
                    {
                        text.push_str(&format!(
                            "\ncodemap could not update the commit history: {e:#}"
                        ));
                    }
                    if let Some((notice, _)) = missing_notice {
                        text.push('\n');
                        text.push_str(&notice);
                    }
                    let state = AntigravityPreInvocationState {
                        last_initial_num_steps: Some(0.0),
                        last_head: repo_head_stamp(&repo)?,
                        last_config_stamp: repo_config_stamp(&repo.root)?,
                        last_session_briefing_injected: true,
                        last_user_input_hash: None,
                        last_invalid_config_hash: None,
                        last_missing_workspace_hash: missing_hash,
                    };
                    save_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        Some(&mut store),
                        &state,
                    )?;
                    Some(bounded_text(&text, CONTEXT_LIMIT))
                }
            })
        }
    }
}

pub(super) fn antigravity_pre_invocation(raw: &str, ex: &Extractors) -> Result<Option<String>> {
    let input: AntigravityPreInvocationInput = parse(raw)?;
    let resolution = resolve_antigravity_workspace(&input.cwd, &input.workspace_paths)?;
    let queued = drain_diagnostics(
        resolution.active_cwd(),
        &input.workspace_paths,
        input.artifact_directory_path.as_deref(),
        input.conversation_id.as_deref(),
    )?;
    if input.invocation_num != 0.0 {
        return Ok(queued);
    }
    let mut parts = Vec::new();
    if let Some(q) = queued {
        parts.push(q);
    }
    match resolution {
        WorkspaceResolution::Empty => {}
        WorkspaceResolution::AllMissing { missing_roots } => {
            let mut state = load_pre_invocation_state(
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
                None,
            )?;
            let compacted = state
                .last_initial_num_steps
                .is_some_and(|prev| input.initial_num_steps < prev);
            if let Some((notice, notice_hash)) =
                format_missing_workspace_notice(&missing_roots, None)
            {
                if compacted
                    || state.last_missing_workspace_hash.as_deref() != Some(notice_hash.as_str())
                {
                    parts.push(notice);
                }
                state.last_missing_workspace_hash = Some(notice_hash);
            }
            state.last_initial_num_steps = Some(input.initial_num_steps);
            save_pre_invocation_state(
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
                None,
                &state,
            )?;
        }
        WorkspaceResolution::Active { cwd, missing_roots } => {
            let missing_notice = format_missing_workspace_notice(&missing_roots, Some(&cwd));
            match configured(&cwd)? {
                Configured::None => {
                    if missing_notice.is_some()
                        || antigravity_pre_invocation_file(input.artifact_directory_path.as_deref())
                            .is_some()
                    {
                        let mut state = load_pre_invocation_state(
                            input.artifact_directory_path.as_deref(),
                            input.conversation_id.as_deref(),
                            None,
                        )?;
                        let compacted = state
                            .last_initial_num_steps
                            .is_some_and(|prev| input.initial_num_steps < prev);
                        let should_save =
                            missing_notice.is_some() || state.last_missing_workspace_hash.is_some();
                        if let Some((notice, notice_hash)) = missing_notice {
                            if compacted
                                || state.last_missing_workspace_hash.as_deref()
                                    != Some(notice_hash.as_str())
                            {
                                parts.push(notice);
                            }
                            state.last_missing_workspace_hash = Some(notice_hash);
                        } else {
                            state.last_missing_workspace_hash = None;
                        }
                        if should_save {
                            state.last_initial_num_steps = Some(input.initial_num_steps);
                            save_pre_invocation_state(
                                input.artifact_directory_path.as_deref(),
                                input.conversation_id.as_deref(),
                                None,
                                &state,
                            )?;
                        }
                    }
                }
                Configured::InvalidConfig { message, .. } => {
                    let mut store = if antigravity_pre_invocation_file(
                        input.artifact_directory_path.as_deref(),
                    )
                    .is_some()
                    {
                        None
                    } else {
                        crate::repo::discover_writable_db(&cwd)?
                            .map(|db_path| Store::open(&db_path))
                            .transpose()?
                    };
                    let mut state = load_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        store.as_ref(),
                    )?;
                    let err_hash = blake3::hash(message.as_bytes()).to_hex().to_string();
                    let compacted = state
                        .last_initial_num_steps
                        .is_some_and(|prev| input.initial_num_steps < prev);
                    if compacted
                        || state.last_invalid_config_hash.as_deref() != Some(err_hash.as_str())
                    {
                        parts.push(bounded_text(
                            &format!("codemap configuration error: {message}"),
                            CONTEXT_LIMIT,
                        ));
                    }
                    if let Some((notice, notice_hash)) = missing_notice {
                        if compacted
                            || state.last_missing_workspace_hash.as_deref()
                                != Some(notice_hash.as_str())
                        {
                            parts.push(notice);
                        }
                        state.last_missing_workspace_hash = Some(notice_hash);
                    } else {
                        state.last_missing_workspace_hash = None;
                    }
                    state.last_initial_num_steps = Some(input.initial_num_steps);
                    state.last_invalid_config_hash = Some(err_hash);
                    save_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        store.as_mut(),
                        &state,
                    )?;
                }
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    let mut state = load_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        Some(&store),
                    )?;
                    let head_stamp = repo_head_stamp(&repo)?;
                    let cfg_stamp = repo_config_stamp(&repo.root)?;
                    let compacted = state
                        .last_initial_num_steps
                        .is_some_and(|prev| input.initial_num_steps < prev);
                    let session_id = input
                        .conversation_id
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("default");
                    if compacted {
                        clear_hook_seen(&mut store, session_id)?;
                    }
                    let state_changed = !state.last_session_briefing_injected
                        || compacted
                        || state.last_head != head_stamp
                        || state.last_config_stamp != cfg_stamp;
                    if state_changed {
                        let (summary, _watch) =
                            session_start_summary(&repo, &mut store, ex, HookAgent::Antigravity)?;
                        parts.push(summary);
                        state.last_session_briefing_injected = true;
                        state.last_head = head_stamp;
                        state.last_config_stamp = cfg_stamp;
                    }
                    if let Some((notice, notice_hash)) = missing_notice {
                        if compacted
                            || state.last_missing_workspace_hash.as_deref()
                                != Some(notice_hash.as_str())
                        {
                            parts.push(notice);
                        }
                        state.last_missing_workspace_hash = Some(notice_hash);
                    } else {
                        state.last_missing_workspace_hash = None;
                    }
                    state.last_invalid_config_hash = None;
                    state.last_initial_num_steps = Some(input.initial_num_steps);
                    if let Some(prompt) = input.last_user_input.as_deref().filter(|s| !s.is_empty())
                    {
                        let prompt_hash = blake3::hash(prompt.as_bytes()).to_hex().to_string();
                        if compacted
                            || state.last_user_input_hash.as_deref() != Some(prompt_hash.as_str())
                        {
                            if let Some(prompt_ctx) =
                                evaluate_prompt_context(&repo, &mut store, ex, session_id, prompt)?
                            {
                                parts.push(prompt_ctx);
                            }
                            state.last_user_input_hash = Some(prompt_hash);
                        }
                    }
                    save_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        Some(&mut store),
                        &state,
                    )?;
                }
            }
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(bounded_text(&parts.join("\n"), CONTEXT_LIMIT)))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use anyhow::{Result, bail};

    use crate::{
        generated::antigravity_hooks::{
            AntigravityPreToolUseDecision, AntigravityPreToolUseOutput,
        },
        hooks::{
            Action, HookAgent,
            antigravity_queue::{
                WorkspaceResolution, drain_diagnostics, queue_diagnostic,
                resolve_antigravity_workspace,
            },
            run,
        },
    };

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
        queue_diagnostic(Some(art_str), Some("conv-q"), None, None, "queued note")?;
        let drained = drain_diagnostics(Some(&deleted), &[], Some(art_str), Some("conv-q"))?;
        if drained.as_deref() != Some("queued note") {
            bail!("scratch drain failed with deleted cwd: {drained:?}");
        }
        if drain_diagnostics(Some(&deleted), &[], Some(art_str), Some("conv-q"))?.is_some() {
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
}
