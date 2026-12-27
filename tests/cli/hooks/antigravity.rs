use crate::support::Fixture;
use crate::support::typescript;
use anyhow::Result;
use anyhow::bail;
use codemap::generated::antigravity_hooks::AntigravityInjectStep;
use codemap::generated::antigravity_hooks::AntigravityPostInvocationOutput;
use codemap::generated::antigravity_hooks::AntigravityPostToolUseOutput;
use codemap::generated::antigravity_hooks::AntigravityPreInvocationOutput;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseDecision;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseOutput;
use codemap::generated::antigravity_hooks::AntigravitySessionStartOutput;
use std::path::PathBuf;
use tempfile::TempDir;

#[test]
fn antigravity_drains_only_named_workspaces_and_conversation_once() -> Result<()> {
    for with_artifacts in [false, true] {
        let a = typescript()?;
        let b = typescript()?;
        let active = a.root()?;
        let target = b.root()?;
        let artifacts = TempDir::new()?;
        b.json::<serde_json::Value>(&["index"])?;
        b.write("src/a.ts", "import './missing-in-b';\n")?;
        let mut post = serde_json::json!({
            "hookEventName":"PostToolUse", "cwd":active, "workspacePaths":[active,target],
            "conversationId":"current", "stepIdx":1,
            "toolCall":{"id":"edit-b", "name":"edit_file", "args":{
                "Path":target.join("src/a.ts"), "Target":"1", "Replacement":"2"
            }}
        });
        if with_artifacts {
            post["artifactDirectoryPath"] = serde_json::json!(artifacts.path());
        }
        let out = a.codemap(
            &["hook", "--agent", "antigravity", "post-edit"],
            &post.to_string(),
        )?;
        assert!(out.status.success() && String::from_utf8(out.stderr)?.contains("missing-in-b"));
        for (conversation, include_b, expected) in [
            ("other", true, false),
            ("current", false, false),
            ("current", true, true),
            ("current", true, false),
        ] {
            let mut invocation = serde_json::json!({
                "hookEventName":"PostInvocation", "cwd":active, "conversationId":conversation,
                "invocationNum":1, "initialNumSteps":0
            });
            if with_artifacts {
                invocation["artifactDirectoryPath"] = serde_json::json!(artifacts.path());
            }
            if include_b {
                invocation["workspacePaths"] = serde_json::json!([active, target, target]);
            }
            let out = a.codemap(
                &["hook", "--agent", "antigravity", "post-invocation"],
                &invocation.to_string(),
            )?;
            assert!(out.status.success());
            let result: AntigravityPostInvocationOutput = serde_json::from_slice(&out.stdout)?;
            assert_eq!(
                result.inject_steps.len(),
                usize::from(expected),
                "{with_artifacts} {conversation} {include_b}: {result:?}"
            );
            assert_eq!(
                String::from_utf8(out.stdout)?.contains("missing-in-b"),
                expected
            );
        }
    }
    Ok(())
}

#[test]
fn antigravity_post_edit_accepts_single_and_multi_edit_file_payloads() -> Result<()> {
    let f = Fixture::new()?;
    let root = f.root()?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.write("src/b.ts", "export const b = 2;\n")?;
    f.init()?;
    let idx = f.codemap(&["index"], "")?;
    if !idx.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&idx.stderr));
    }

    f.write(
        "src/a.ts",
        "import { x } from './missing-single';\nexport const a = 1;\n",
    )?;
    let artifacts = TempDir::new()?;
    let single_payload = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-single",
        "artifactDirectoryPath": artifacts.path(),
        "stepIdx": 1,
        "toolCall": {
            "id": "call-1",
            "name": "edit_file",
            "args": { "Path": "src/a.ts", "Target": "1", "Replacement": "2" }
        }
    });
    let out1 = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&single_payload)?,
    )?;
    if !out1.status.success() || String::from_utf8_lossy(&out1.stdout).trim() != "{}" {
        bail!(
            "single edit_file failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out1.stdout),
            String::from_utf8_lossy(&out1.stderr)
        );
    }
    if !String::from_utf8_lossy(&out1.stderr).contains("./missing-single") {
        bail!(
            "single edit_file missed diagnostic: {}",
            String::from_utf8_lossy(&out1.stderr)
        );
    }

    f.write(
        "src/b.ts",
        "import { y } from './missing-multi';\nexport const b = 2;\n",
    )?;
    let multi_payload = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-single",
        "artifactDirectoryPath": artifacts.path(),
        "stepIdx": 2,
        "toolCall": {
            "id": "call-2",
            "name": "edit_file",
            "args": {
                "Path": "src/b.ts",
                "Edits": [
                    { "Target": "export const b = 2;", "Replacement": "export const b = 3;" }
                ]
            }
        }
    });
    let out2 = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&multi_payload)?,
    )?;
    if !out2.status.success() || String::from_utf8_lossy(&out2.stdout).trim() != "{}" {
        bail!(
            "multi edit_file failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out2.stdout),
            String::from_utf8_lossy(&out2.stderr)
        );
    }
    if !String::from_utf8_lossy(&out2.stderr).contains("./missing-multi") {
        bail!(
            "multi edit_file missed diagnostic: {}",
            String::from_utf8_lossy(&out2.stderr)
        );
    }

    let post_inv_payload = serde_json::json!({
        "hookEventName": "PostInvocation",
        "cwd": root,
        "conversationId": "conv-single",
        "artifactDirectoryPath": artifacts.path(),
        "invocationNum": 1,
        "initialNumSteps": 0
    });
    let inv_out = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&post_inv_payload)?,
    )?;
    if !inv_out.status.success() {
        bail!(
            "post-invocation failed: {}",
            String::from_utf8_lossy(&inv_out.stderr)
        );
    }
    let inv_json: serde_json::Value = serde_json::from_slice(&inv_out.stdout)?;
    let msg = inv_json
        .pointer("/injectSteps/0/systemMessage/systemMessage")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if !msg.contains("./missing-single") || !msg.contains("./missing-multi") {
        bail!("post-invocation systemMessage missed queued diagnostics: {inv_json}");
    }

    let inv_again = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&post_inv_payload)?,
    )?;
    let again_json: serde_json::Value = serde_json::from_slice(&inv_again.stdout)?;
    if again_json != serde_json::json!({}) {
        bail!("second post-invocation must drain queue and return {{}}, got {again_json}");
    }
    Ok(())
}

#[test]
fn antigravity_post_edit_errors_queue_for_post_invocation_with_typed_output() -> Result<()> {
    let f = Fixture::new()?;
    let root = f.root()?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.init()?;
    let artifacts = TempDir::new()?;

    let bad_edit = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-err",
        "rootConversationId": "conv-err",
        "artifactDirectoryPath": artifacts.path(),
        "stepIdx": 1,
        "result": "edited",
        "toolCall": {
            "id": "call-bad",
            "name": "edit_file",
            "args": { "Target": "1", "Replacement": "2" }
        }
    });
    let out = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&bad_edit)?,
    )?;
    if !out.status.success() {
        bail!(
            "Antigravity post-edit must exit 0: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let stdout_text = String::from_utf8(out.stdout)?;
    if stdout_text.trim() != "{}" || stdout_text.contains("additionalContext") {
        bail!("Antigravity post-edit must emit strict empty JSON object, got: {stdout_text}");
    }
    let parsed_post: AntigravityPostToolUseOutput = serde_json::from_str(&stdout_text)?;
    if parsed_post.overwrite_result.is_some() {
        bail!("Antigravity post-edit error must not overwrite tool result");
    }

    let inv_out = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-err",
            "rootConversationId": "conv-err",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 0
        }))?,
    )?;
    if !inv_out.status.success() {
        bail!(
            "Antigravity post-invocation failed: {}",
            String::from_utf8_lossy(&inv_out.stderr)
        );
    }
    let inv_parsed: AntigravityPostInvocationOutput = serde_json::from_slice(&inv_out.stdout)?;
    let msg = inv_parsed
        .inject_steps
        .first()
        .and_then(|s| match s {
            AntigravityInjectStep::SystemMessage(m) => Some(m.system_message.as_str()),
            AntigravityInjectStep::UserMessage(_) | AntigravityInjectStep::ErrorMessage(_) => None,
        })
        .unwrap_or_default();
    if !msg.contains("codemap hook failed:") {
        bail!("PostInvocation must deliver queued PostEdit failure to agent, got: {inv_parsed:?}");
    }

    let malformed_tool_call = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-fallback",
        "rootConversationId": "conv-fallback",
        "artifactDirectoryPath": artifacts.path(),
        "stepIdx": 2,
        "toolCall": "schema-drift"
    });
    let fallback_out = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&malformed_tool_call)?,
    )?;
    if !fallback_out.status.success() || String::from_utf8(fallback_out.stdout)?.trim() != "{}" {
        bail!("Antigravity post-edit fallback must still exit 0 with {{}}");
    }
    let fallback_inv = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-fallback",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 2,
            "initialNumSteps": 1
        }))?,
    )?;
    if !fallback_inv.status.success() {
        bail!("Antigravity fallback post-invocation failed");
    }
    let fallback_parsed: AntigravityPostInvocationOutput =
        serde_json::from_slice(&fallback_inv.stdout)?;
    let fallback_msg = fallback_parsed
        .inject_steps
        .first()
        .and_then(|s| match s {
            AntigravityInjectStep::SystemMessage(m) => Some(m.system_message.as_str()),
            AntigravityInjectStep::UserMessage(_) | AntigravityInjectStep::ErrorMessage(_) => None,
        })
        .unwrap_or_default();
    if !fallback_msg.contains("codemap hook failed:") {
        bail!(
            "AntigravityCommonInput fallback must queue toolCall parse errors, got: {fallback_parsed:?}"
        );
    }
    Ok(())
}

#[test]
fn antigravity_invalid_config_surfaces_without_artifact_dir() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.commit_all("Ada", "init")?;
    f.init()?;
    f.write(".codemap.toml", "not valid toml = [\n")?;

    let root = f.root()?;
    let post = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostToolUse",
            "cwd": root,
            "conversationId": "conv-no-art",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-1",
                "name": "write_file",
                "args": { "Path": ".codemap.toml", "Content": "not valid toml = [\n" }
            }
        }))?,
    )?;
    if !post.status.success() {
        bail!("antigravity post-edit failed on invalid config");
    }
    let inv = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-no-art",
            "invocationNum": 1,
            "initialNumSteps": 1
        }))?,
    )?;
    if !inv.status.success() {
        bail!("antigravity post-invocation failed on invalid config");
    }
    let parsed: AntigravityPostInvocationOutput = serde_json::from_slice(&inv.stdout)?;
    let msg = parsed
        .inject_steps
        .first()
        .and_then(|s| match s {
            AntigravityInjectStep::SystemMessage(m) => Some(m.system_message.as_str()),
            AntigravityInjectStep::UserMessage(_) | AntigravityInjectStep::ErrorMessage(_) => None,
        })
        .unwrap_or_default();
    if !msg.contains("codemap configuration error") {
        bail!("antigravity lost InvalidConfig without artifactDirectoryPath: {parsed:?}");
    }
    Ok(())
}

#[test]
fn antigravity_pre_invocation_debounces_and_refreshes_after_compaction_or_prompt_refs() -> Result<()>
{
    let f = typescript()?;
    let root = f.root()?;
    let artifacts = TempDir::new()?;

    let start = f.codemap(
        &["hook", "--agent", "antigravity", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "SessionStart",
            "cwd": root,
            "conversationId": "conv-pre-inv",
            "artifactDirectoryPath": artifacts.path(),
        }))?,
    )?;
    if !start.status.success() {
        bail!(
            "antigravity session-start failed: {}",
            String::from_utf8_lossy(&start.stderr)
        );
    }
    let start_out: AntigravitySessionStartOutput = serde_json::from_slice(&start.stdout)?;
    let start_msg = match start_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("session-start must inject startup briefing, got {other:?}"),
    };
    if !start_msg.contains("codemap indexed")
        || !start_msg.contains("Prefer the ast-codemap MCP tools")
        || start_msg.contains("repo_map({")
    {
        bail!("unexpected Antigravity SessionStart briefing: {start_msg}");
    }

    let turn1_clean = f.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root,
            "conversationId": "conv-pre-inv",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 1,
            "lastUserInput": "Explain how this repo is structured",
        }))?,
    )?;
    let turn1_parsed: AntigravityPreInvocationOutput = serde_json::from_slice(&turn1_clean.stdout)?;
    if !turn1_parsed.inject_steps.is_empty() {
        bail!("turn 1 after SessionStart must not duplicate startup briefing: {turn1_parsed:?}");
    }

    let turn2_ref = f.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root,
            "conversationId": "conv-pre-inv",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 5,
            "lastUserInput": "Please refactor `src/db/query.ts:1` carefully",
        }))?,
    )?;
    let turn2_parsed: AntigravityPreInvocationOutput = serde_json::from_slice(&turn2_ref.stdout)?;
    let turn2_msg = match turn2_parsed.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("expected systemMessage for referenced file, got {other:?}"),
    };
    if !turn2_msg.contains("codemap context for src/db/query.ts") {
        bail!("PreInvocation missed referenced file context: {turn2_msg}");
    }

    let mid_turn = f.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root,
            "conversationId": "conv-pre-inv",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 8,
            "lastUserInput": "Please refactor `src/db/query.ts:1` carefully",
        }))?,
    )?;
    let mid_parsed: AntigravityPreInvocationOutput = serde_json::from_slice(&mid_turn.stdout)?;
    if !mid_parsed.inject_steps.is_empty() {
        bail!("invocationNum > 0 must debounce silently: {mid_parsed:?}");
    }

    let compacted = f.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root,
            "conversationId": "conv-pre-inv",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 2,
            "lastUserInput": "Continue refactoring",
        }))?,
    )?;
    let comp_parsed: AntigravityPreInvocationOutput = serde_json::from_slice(&compacted.stdout)?;
    let comp_msg = match comp_parsed.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("compaction drop must re-inject orientation, got {other:?}"),
    };
    if !comp_msg.contains("codemap indexed") {
        bail!("post-compaction PreInvocation missed orientation briefing: {comp_msg}");
    }
    Ok(())
}

#[test]
fn antigravity_pre_tool_use_checks_every_subagent_spec() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let artifacts = TempDir::new()?;
    f.json::<serde_json::Value>(&["index"])?;
    let first =
        serde_json::json!({"TypeName":"research", "Role":"reader", "Prompt":"Inspect src/a.ts"});
    for (agents, expected) in [
        (
            serde_json::json!([first, {"TypeName":"review", "Role":"reader", "Prompt":"Review src/b.ts"}]),
            AntigravityPreToolUseDecision::Allow,
        ),
        (serde_json::json!([]), AntigravityPreToolUseDecision::Deny),
        (
            serde_json::json!([first, {"TypeName":" ", "Role":"review", "Prompt":"Inspect"}]),
            AntigravityPreToolUseDecision::Deny,
        ),
        (
            serde_json::json!([first, {"TypeName":"review"}]),
            AntigravityPreToolUseDecision::Deny,
        ),
    ] {
        let output = f.codemap(
            &["hook", "--agent", "antigravity", "pre-edit"],
            &serde_json::to_string(&serde_json::json!({
                "hookEventName":"PreToolUse", "cwd":root, "conversationId":"batch", "stepIdx":0,
                "artifactDirectoryPath":artifacts.path(),
                "toolCall":{"id":"delegate", "name":"invoke_subagent", "args":{"Subagents":agents}}
            }))?,
        )?;
        let reply: AntigravityPreToolUseOutput = serde_json::from_slice(&output.stdout)?;
        if !output.status.success() || reply.decision != Some(expected) {
            bail!("unexpected subagent decision for {agents}: {reply:?}");
        }
    }
    Ok(())
}

#[test]
fn antigravity_pre_tool_use_gates_invalid_config_and_boundaries_and_queues_blast_radius()
-> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let artifacts = TempDir::new()?;
    f.json::<serde_json::Value>(&["index"])?;

    let bad_cfg = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-pre-tool",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 1,
            "toolCall": {
                "id": "call-cfg",
                "name": "write_file",
                "args": {
                    "Path": ".codemap.toml",
                    "Content": "[unknown_section]\nfoo = 1\n"
                }
            }
        }))?,
    )?;
    let bad_cfg_out: AntigravityPreToolUseOutput = serde_json::from_slice(&bad_cfg.stdout)?;
    if bad_cfg_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !bad_cfg_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("invalid")
    {
        bail!("invalid .codemap.toml write must be denied: {bad_cfg_out:?}");
    }

    let boundary_deny = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-pre-tool",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 2,
            "toolCall": {
                "id": "call-bnd",
                "name": "write_file",
                "args": {
                    "Path": "src/ui/new_view.ts",
                    "Content": "import { query } from \"../db/query\";\nexport const v = query;\n"
                }
            }
        }))?,
    )?;
    let boundary_out: AntigravityPreToolUseOutput = serde_json::from_slice(&boundary_deny.stdout)?;
    if boundary_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !boundary_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("ui-no-db")
    {
        bail!("proposed boundary violation must be denied: {boundary_out:?}");
    }

    let ro_cmd = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-pre-tool",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 3,
            "toolCall": {
                "id": "call-ro",
                "name": "run_command",
                "args": {"CommandLine": "git status"}
            }
        }))?,
    )?;
    let ro_out: AntigravityPreToolUseOutput = serde_json::from_slice(&ro_cmd.stdout)?;
    if ro_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("read-only run_command must allow: {ro_out:?}");
    }

    let self_mcp = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-pre-tool",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 4,
            "toolCall": {
                "id": "call-self",
                "name": "call_mcp_tool",
                "args": {
                    "ServerName": "ast-codemap_ast-codemap",
                    "ToolName": "file_context",
                    "Arguments": {"path": "src/db/query.ts"}
                }
            }
        }))?,
    )?;
    let self_out: AntigravityPreToolUseOutput = serde_json::from_slice(&self_mcp.stdout)?;
    if self_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("ast-codemap call_mcp_tool must allow: {self_out:?}");
    }

    let drain_empty = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-pre-tool",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 4,
        }))?,
    )?;
    let drain_empty_out: AntigravityPostInvocationOutput =
        serde_json::from_slice(&drain_empty.stdout)?;
    if !drain_empty_out.inject_steps.is_empty() {
        bail!("read-only/self tools must not queue notes: {drain_empty_out:?}");
    }

    let write_cmd = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-pre-tool",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 5,
            "toolCall": {
                "id": "call-sh",
                "name": "run_command",
                "args": {"CommandLine": "echo '//' >> src/db/query.ts"}
            }
        }))?,
    )?;
    let write_out: AntigravityPreToolUseOutput = serde_json::from_slice(&write_cmd.stdout)?;
    if write_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("advisory shell write must allow: {write_out:?}");
    }

    let drained = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-pre-tool",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 5,
        }))?,
    )?;
    let drained_out: AntigravityPostInvocationOutput = serde_json::from_slice(&drained.stdout)?;
    let msg = match drained_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("expected queued blast-radius systemMessage, got {other:?}"),
    };
    if !msg.contains("codemap context for src/db/query.ts") || !msg.contains("src/ui/view.ts") {
        bail!("queued blast-radius note missed dependents: {msg}");
    }

    let mut publish = serde_json::json!({
        "hookEventName": "PreToolUse",
        "cwd": root,
        "conversationId": "conv-pre-mcp-invalid",
        "artifactDirectoryPath": artifacts.path(),
        "stepIdx": 1,
        "toolCall": {
            "id": "call-mcp-pub",
            "name": "call_mcp_tool",
            "args": {
                "ServerName": "oxcgen_oxcgen",
                "ToolName": "oxcgen_publish",
                "Arguments": {"expected":{"src/db/query.ts": crate::support::release::sha256_hex(&root.join("src/db/query.ts"))?}, "artifacts": [{"path": "src/db/query.ts"}]}
            }
        }
    });
    let command = ["hook", "--agent", "antigravity", "pre-edit"];
    let invalid = f.codemap(&command, &serde_json::to_string(&publish)?)?;
    let denied: AntigravityPreToolUseOutput = serde_json::from_slice(&invalid.stdout)?;
    if !invalid.status.success()
        || denied.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !denied
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("requires content or non-empty edits"))
    {
        bail!("malformed artifact did not receive a specific denial: {denied:?}");
    }
    publish["conversationId"] = serde_json::json!("conv-pre-mcp");
    publish["toolCall"]["args"]["Arguments"]["artifacts"][0]["content"] =
        serde_json::json!("export const query = 2;\n");
    let mcp_write = f.codemap(&command, &serde_json::to_string(&publish)?)?;
    let mcp_out: AntigravityPreToolUseOutput = serde_json::from_slice(&mcp_write.stdout)?;
    if mcp_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("advisory MCP write must allow: {mcp_out:?}");
    }
    let drained_mcp = f.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root,
            "conversationId": "conv-pre-mcp",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 2,
        }))?,
    )?;
    let drained_mcp_out: AntigravityPreInvocationOutput =
        serde_json::from_slice(&drained_mcp.stdout)?;
    let mcp_msg = match drained_mcp_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("PreInvocation must drain queued MCP blast-radius note, got {other:?}"),
    };
    if !mcp_msg.contains("codemap context for src/db/query.ts") {
        bail!("MCP queued blast-radius note missed query.ts: {mcp_msg}");
    }
    Ok(())
}

#[test]
fn antigravity_pre_tool_use_gates_boundaries_across_rust_python_and_go() -> Result<()> {
    let rust_f = Fixture::new()?;
    rust_f.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    rust_f.write("src/lib.rs", "pub mod db;\npub mod ui;\n")?;
    rust_f.write("src/db/mod.rs", "pub fn query() -> usize { 1 }\n")?;
    rust_f.write("src/ui/mod.rs", "pub fn render() -> usize { 2 }\n")?;
    rust_f.write(
        ".codemap.toml",
        "[[boundaries]]\nname = \"rust-ui-no-db\"\nfrom = [\"src/ui/**\"]\ndeny = [\"src/db/**\"]\n",
    )?;
    rust_f.commit_all("Ada", "rust init")?;
    rust_f.json::<serde_json::Value>(&["index"])?;
    let rust_root = rust_f.root()?;
    let rust_deny = rust_f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": rust_root,
            "conversationId": "conv-rust-bnd",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-rust-bnd",
                "name": "write_file",
                "args": {
                    "Path": "src/ui/mod.rs",
                    "Content": "use crate::db::query;\npub fn render() -> usize { query() }\n"
                }
            }
        }))?,
    )?;
    let rust_out: AntigravityPreToolUseOutput = serde_json::from_slice(&rust_deny.stdout)?;
    if rust_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !rust_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("rust-ui-no-db")
    {
        bail!("Rust boundary violation must be denied: {rust_out:?}");
    }
    let rust_allow = rust_f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": rust_root,
            "conversationId": "conv-rust-ok",
            "stepIdx": 2,
            "toolCall": {
                "id": "call-rust-ok",
                "name": "write_file",
                "args": {
                    "Path": "src/ui/mod.rs",
                    "Content": "pub fn render() -> usize { 42 }\n"
                }
            }
        }))?,
    )?;
    let rust_allow_out: AntigravityPreToolUseOutput = serde_json::from_slice(&rust_allow.stdout)?;
    if rust_allow_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("compliant Rust write must allow: {rust_allow_out:?}");
    }

    let py_f = Fixture::new()?;
    py_f.write(
        "pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )?;
    py_f.write("app/__init__.py", "")?;
    py_f.write("app/db/__init__.py", "")?;
    py_f.write("app/db/query.py", "def run():\n    return 1\n")?;
    py_f.write("app/ui/__init__.py", "")?;
    py_f.write("app/ui/view.py", "def render():\n    return 2\n")?;
    py_f.write(
        ".codemap.toml",
        "[[boundaries]]\nname = \"py-ui-no-db\"\nfrom = [\"app/ui/**\"]\ndeny = [\"app/db/**\"]\n",
    )?;
    py_f.commit_all("Ada", "py init")?;
    py_f.json::<serde_json::Value>(&["index"])?;
    let py_root = py_f.root()?;
    let py_deny = py_f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": py_root,
            "conversationId": "conv-py-bnd",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-py-bnd",
                "name": "write_file",
                "args": {
                    "Path": "app/ui/view.py",
                    "Content": "from app.db.query import run\n\ndef render():\n    return run()\n"
                }
            }
        }))?,
    )?;
    let py_out: AntigravityPreToolUseOutput = serde_json::from_slice(&py_deny.stdout)?;
    if py_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !py_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("py-ui-no-db")
    {
        bail!("Python boundary violation must be denied: {py_out:?}");
    }

    let go_f = Fixture::new()?;
    go_f.write("go.mod", "module example.com/demo\n\ngo 1.24\n")?;
    go_f.write(
        "db/query.go",
        "package db\n\nfunc Query() int { return 1 }\n",
    )?;
    go_f.write(
        "ui/view.go",
        "package ui\n\nfunc Render() int { return 2 }\n",
    )?;
    go_f.write(
        ".codemap.toml",
        "[[boundaries]]\nname = \"go-ui-no-db\"\nfrom = [\"ui/**\"]\ndeny = [\"db/**\"]\n",
    )?;
    go_f.commit_all("Ada", "go init")?;
    go_f.json::<serde_json::Value>(&["index"])?;
    let go_root = go_f.root()?;
    let go_deny = go_f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": go_root,
            "conversationId": "conv-go-bnd",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-go-bnd",
                "name": "write_file",
                "args": {
                    "Path": "ui/view.go",
                    "Content": "package ui\n\nimport \"example.com/demo/db\"\n\nfunc Render() int { return db.Query() }\n"
                }
            }
        }))?,
    )?;
    let go_out: AntigravityPreToolUseOutput = serde_json::from_slice(&go_deny.stdout)?;
    if go_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !go_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("go-ui-no-db")
    {
        bail!("Go boundary violation must be denied: {go_out:?}");
    }
    Ok(())
}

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
        let locked = scratch_parent.path().join("locked-parent");
        let inaccessible_ws = locked.join("ws");
        std::fs::create_dir_all(&inaccessible_ws)?;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))?;
        let _guard = ModeGuard(locked.clone());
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
