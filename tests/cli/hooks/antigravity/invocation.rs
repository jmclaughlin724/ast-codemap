use crate::support::Fixture;
use crate::support::typescript;
use anyhow::Result;
use anyhow::bail;
use codemap::generated::antigravity_hooks::AntigravityInjectStep;
use codemap::generated::antigravity_hooks::AntigravityPostInvocationOutput;
use codemap::generated::antigravity_hooks::AntigravityPostToolUseOutput;
use codemap::generated::antigravity_hooks::AntigravityPreInvocationOutput;
use codemap::generated::antigravity_hooks::AntigravitySessionStartOutput;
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
