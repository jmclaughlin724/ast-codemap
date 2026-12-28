use crate::support::typescript;
use anyhow::Result;
use anyhow::bail;
use codemap::generated::antigravity_hooks::AntigravityInjectStep;
use codemap::generated::antigravity_hooks::AntigravityPostInvocationOutput;
use codemap::generated::antigravity_hooks::AntigravityPreInvocationOutput;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseDecision;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseOutput;
use codemap::generated::antigravity_hooks::AntigravitySessionStartOutput;
use std::path::PathBuf;
use tempfile::TempDir;

#[test]
fn antigravity_pre_tool_use_gates_shell_heredoc_and_mcp_content_and_reports_corrupt_state()
-> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let artifacts = TempDir::new()?;
    f.json::<serde_json::Value>(&["index"])?;

    let sh_bad_cfg = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-sh-gate",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 1,
            "toolCall": {
                "id": "call-sh-cfg",
                "name": "run_command",
                "args": {
                    "CommandLine": "cat << 'EOF' > .codemap.toml\n[bogus_section]\nflag = true\nEOF"
                }
            }
        }))?,
    )?;
    let sh_cfg_out: AntigravityPreToolUseOutput = serde_json::from_slice(&sh_bad_cfg.stdout)?;
    if sh_cfg_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !sh_cfg_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("invalid")
    {
        bail!("shell heredoc writing invalid .codemap.toml must be denied: {sh_cfg_out:?}");
    }

    let sh_bnd = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-sh-gate",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 2,
            "toolCall": {
                "id": "call-sh-bnd",
                "name": "run_command",
                "args": {
                    "CommandLine": "cat << 'EOF' > src/ui/bad.ts\nimport { query } from '../db/query';\nexport const v = query;\nEOF"
                }
            }
        }))?,
    )?;
    let sh_bnd_out: AntigravityPreToolUseOutput = serde_json::from_slice(&sh_bnd.stdout)?;
    if sh_bnd_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !sh_bnd_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("ui-no-db")
    {
        bail!("shell heredoc breaking boundaries must be denied: {sh_bnd_out:?}");
    }

    let mcp_bnd = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-sh-gate",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 3,
            "toolCall": {
                "id": "call-mcp-bnd",
                "name": "call_mcp_tool",
                "args": {
                    "ServerName": "oxcgen_oxcgen",
                    "ToolName": "oxcgen_publish",
                    "Arguments": {
                        "expected": {"src/ui/mcp_bad.ts":null},
                        "artifacts": [{
                            "path": "src/ui/mcp_bad.ts",
                            "content": "import { query } from '../db/query';\nexport const x = query;\n"
                        }]
                    }
                }
            }
        }))?,
    )?;
    let mcp_bnd_out: AntigravityPreToolUseOutput = serde_json::from_slice(&mcp_bnd.stdout)?;
    if mcp_bnd_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !mcp_bnd_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("ui-no-db")
    {
        bail!("MCP write content breaking boundaries must be denied: {mcp_bnd_out:?}");
    }

    let scratch = artifacts.path().join("scratch");
    std::fs::create_dir_all(&scratch)?;
    std::fs::write(scratch.join("codemap-pre-invocation.json"), "{corrupt json")?;
    let corrupt_pre_inv = f.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root,
            "conversationId": "conv-corrupt",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 1
        }))?,
    )?;
    let corrupt_out: AntigravityPreInvocationOutput =
        serde_json::from_slice(&corrupt_pre_inv.stdout)?;
    let corrupt_msg = match corrupt_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("corrupt PreInvocation state must report visibly, got {other:?}"),
    };
    if !corrupt_msg.contains("codemap hook failed:")
        || !corrupt_msg.contains("codemap-pre-invocation.json")
    {
        bail!("unexpected corrupt state message: {corrupt_msg}");
    }
    Ok(())
}

#[test]
fn antigravity_multi_workspace_deleted_cwd_falls_back_routes_targets_and_debounces() -> Result<()> {
    let repo_b = typescript()?;
    let root_b = repo_b.root()?;
    let scratch_parent = TempDir::new()?;
    let deleted_a = scratch_parent.path().join("deleted-workspace-a");
    let deleted_a_str = deleted_a
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("deleted path not utf-8"))?
        .to_string();
    let artifacts = TempDir::new()?;

    let start = repo_b.codemap(
        &["hook", "--agent", "antigravity", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "SessionStart",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
        }))?,
    )?;
    if !start.status.success() {
        bail!(
            "multi-workspace session-start failed: {}",
            String::from_utf8_lossy(&start.stderr)
        );
    }
    let start_out: AntigravitySessionStartOutput = serde_json::from_slice(&start.stdout)?;
    let start_msg = match start_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("expected SessionStart briefing for workspace B, got {other:?}"),
    };
    if !start_msg.contains("codemap indexed")
        || !start_msg.contains(&deleted_a_str)
        || start_msg.contains("codemap hook failed")
    {
        bail!("SessionStart did not fall back cleanly to workspace B: {start_msg}");
    }

    for (inv_num, init_steps) in [(0, 1), (1, 2), (0, 4)] {
        let pre_inv = repo_b.codemap(
            &["hook", "--agent", "antigravity", "pre-invocation"],
            &serde_json::to_string(&serde_json::json!({
                "hookEventName": "PreInvocation",
                "cwd": deleted_a_str,
                "workspacePaths": [deleted_a_str, root_b],
                "conversationId": "conv-multi-ws",
                "artifactDirectoryPath": artifacts.path(),
                "invocationNum": inv_num,
                "initialNumSteps": init_steps,
            }))?,
        )?;
        let pre_out: AntigravityPreInvocationOutput = serde_json::from_slice(&pre_inv.stdout)?;
        if !pre_out.inject_steps.is_empty() {
            bail!(
                "PreInvocation({inv_num},{init_steps}) must debounce without error spam: {pre_out:?}"
            );
        }
    }

    let post_inv = repo_b.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 4,
        }))?,
    )?;
    let post_inv_out: AntigravityPostInvocationOutput = serde_json::from_slice(&post_inv.stdout)?;
    if !post_inv_out.inject_steps.is_empty() {
        bail!("PostInvocation must not touch SQLite or emit errors: {post_inv_out:?}");
    }

    let bad_target = PathBuf::from(&root_b).join("src/ui/cross_ws_bad.ts");
    let pre_deny = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 5,
            "toolCall": {
                "id": "call-bad-b",
                "name": "write_file",
                "args": {
                    "Path": bad_target,
                    "Content": "import { query } from \"../db/query\";\nexport const leaked = query;\n"
                }
            }
        }))?,
    )?;
    let pre_deny_out: AntigravityPreToolUseOutput = serde_json::from_slice(&pre_deny.stdout)?;
    if pre_deny_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !pre_deny_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("ui-no-db")
    {
        bail!("boundary violation in workspace B must be denied: {pre_deny_out:?}");
    }

    let clean_target = PathBuf::from(&root_b).join("src/ui/cross_ws_ok.ts");
    let pre_allow = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 6,
            "toolCall": {
                "id": "call-ok-b",
                "name": "write_file",
                "args": {
                    "Path": clean_target,
                    "Content": "export const okLabel = \"ready\";\n"
                }
            }
        }))?,
    )?;
    let pre_allow_out: AntigravityPreToolUseOutput = serde_json::from_slice(&pre_allow.stdout)?;
    if pre_allow_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("clean absolute edit in workspace B must be allowed: {pre_allow_out:?}");
    }

    std::fs::write(&clean_target, "export const broken = (\n")?;
    let post_edit = repo_b.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 7,
            "toolCall": {
                "id": "call-post-b",
                "name": "write_file",
                "args": {
                    "Path": clean_target,
                    "Content": "export const broken = (\n"
                }
            }
        }))?,
    )?;
    if !post_edit.status.success() {
        bail!(
            "PostToolUse failed: {}",
            String::from_utf8_lossy(&post_edit.stderr)
        );
    }
    let post_drain = repo_b.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 2,
            "initialNumSteps": 7,
        }))?,
    )?;
    let post_drain_out: AntigravityPostInvocationOutput =
        serde_json::from_slice(&post_drain.stdout)?;
    let drained_msg = match post_drain_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => {
            bail!("PostInvocation must drain queued parse error from workspace B, got {other:?}")
        }
    };
    if !drained_msg.contains("codemap/parse-error") {
        bail!("queued PostToolUse diagnostic missed parse error: {drained_msg}");
    }
    std::fs::remove_file(&clean_target)?;

    let cleared = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root_b,
            "workspacePaths": [root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 8,
        }))?,
    )?;
    let cleared_out: AntigravityPreInvocationOutput = serde_json::from_slice(&cleared.stdout)?;
    if !cleared_out.inject_steps.is_empty() {
        bail!("clearing missing root must not inject unexpected steps: {cleared_out:?}");
    }
    let reappeared = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 9,
        }))?,
    )?;
    let reappeared_out: AntigravityPreInvocationOutput =
        serde_json::from_slice(&reappeared.stdout)?;
    let reappeared_msg = match reappeared_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("re-appearing missing root must notify once after clearing, got {other:?}"),
    };
    if !reappeared_msg.contains(&deleted_a_str) {
        bail!("re-appeared missing workspace notice missed path: {reappeared_msg}");
    }
    Ok(())
}

#[test]
fn antigravity_all_missing_routes_absolute_targets_and_fails_closed_on_relative_and_permission_denied()
-> Result<()> {
    let repo_b = typescript()?;
    let root_b = repo_b.root()?;
    repo_b.json::<serde_json::Value>(&["index"])?;
    let scratch_parent = TempDir::new()?;
    let deleted_a = scratch_parent.path().join("gone-a");
    let deleted_a_str = deleted_a
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("deleted path not utf-8"))?
        .to_string();
    let artifacts = TempDir::new()?;

    let bad_abs = PathBuf::from(&root_b).join("src/ui/from_all_missing_bad.ts");
    let abs_deny = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str],
            "conversationId": "conv-all-missing",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 1,
            "toolCall": {
                "id": "call-abs-bad",
                "name": "write_file",
                "args": {
                    "Path": bad_abs,
                    "Content": "import { query } from \"../db/query\";\nexport const bad = query;\n"
                }
            }
        }))?,
    )?;
    let abs_deny_out: AntigravityPreToolUseOutput = serde_json::from_slice(&abs_deny.stdout)?;
    if abs_deny_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !abs_deny_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("ui-no-db")
    {
        bail!(
            "AllMissing absolute write violating target repo boundary must deny: {abs_deny_out:?}"
        );
    }

    let ok_abs = PathBuf::from(&root_b).join("src/ui/from_all_missing_ok.ts");
    let abs_ok = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str],
            "conversationId": "conv-all-missing",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 2,
            "toolCall": {
                "id": "call-abs-ok",
                "name": "write_file",
                "args": {
                    "Path": ok_abs,
                    "Content": "export const good = 42;\n"
                }
            }
        }))?,
    )?;
    let abs_ok_out: AntigravityPreToolUseOutput = serde_json::from_slice(&abs_ok.stdout)?;
    if abs_ok_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("AllMissing clean absolute write to valid repo must allow: {abs_ok_out:?}");
    }

    let rel_deny = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str],
            "conversationId": "conv-all-missing",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 3,
            "toolCall": {
                "id": "call-rel-deny",
                "name": "edit_file",
                "args": {
                    "Path": "src/ui/view.ts",
                    "Target": "a",
                    "Replacement": "b"
                }
            }
        }))?,
    )?;
    let rel_deny_out: AntigravityPreToolUseOutput = serde_json::from_slice(&rel_deny.stdout)?;
    if rel_deny_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !rel_deny_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains(&deleted_a_str)
    {
        bail!(
            "AllMissing relative edit_file must fail closed naming missing cwd: {rel_deny_out:?}"
        );
    }

    let cmd_deny = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str],
            "conversationId": "conv-all-missing",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 4,
            "toolCall": {
                "id": "call-cmd-deny",
                "name": "run_command",
                "args": {
                    "CommandLine": "echo x > src/ui/view.ts"
                }
            }
        }))?,
    )?;
    let cmd_deny_out: AntigravityPreToolUseOutput = serde_json::from_slice(&cmd_deny.stdout)?;
    if cmd_deny_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !cmd_deny_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains(&deleted_a_str)
    {
        bail!("AllMissing run_command must fail closed naming missing cwd: {cmd_deny_out:?}");
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = scratch_parent.path().join("locked-parent");
        let inaccessible_ws = locked.join("ws");
        std::fs::create_dir_all(&inaccessible_ws)?;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))?;
        let _guard = crate::support::ModeGuard(locked.clone());
        if std::fs::metadata(&inaccessible_ws).is_err() {
            let denied_pre = repo_b.codemap(
                &["hook", "--agent", "antigravity", "pre-edit"],
                &serde_json::to_string(&serde_json::json!({
                    "hookEventName": "PreToolUse",
                    "cwd": inaccessible_ws,
                    "workspacePaths": [inaccessible_ws, root_b],
                    "conversationId": "conv-perm",
                    "artifactDirectoryPath": artifacts.path(),
                    "stepIdx": 1,
                    "toolCall": {
                        "id": "call-perm",
                        "name": "write_file",
                        "args": {
                            "Path": ok_abs,
                            "Content": "export const good = 42;\n"
                        }
                    }
                }))?,
            )?;
            let denied_out: AntigravityPreToolUseOutput =
                serde_json::from_slice(&denied_pre.stdout)?;
            if denied_out.decision != Some(AntigravityPreToolUseDecision::Deny)
                || !denied_out
                    .reason
                    .as_deref()
                    .unwrap_or_default()
                    .contains("codemap hook failed")
            {
                bail!(
                    "PermissionDenied workspace must fail closed instead of falling back: {denied_out:?}"
                );
            }
        }
    }
    Ok(())
}
