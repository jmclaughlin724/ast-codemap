use super::batch;
use crate::support::Fixture;
use crate::support::IndexOutput;
use crate::support::hook_input::claude_pre_edit;
use crate::support::typescript;
use anyhow::Context;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::claude_code_hooks::ExitReason;
use codemap::generated::claude_code_hooks::PreToolUseHookSpecificOutputHookEventName;
use codemap::generated::claude_code_hooks::SessionEndHookInput;
use codemap::generated::claude_code_hooks::SessionEndHookInputHookEventName;
use codemap::generated::claude_code_hooks::SyncHookJsonOutputHookSpecificOutput;

#[test]
fn batch_benchmark_exercises_two_publication_targets() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write(batch::EDITED_FILE, "abc")?;
    let input = batch::checked_payload(&f.root()?, |input| {
        let output = f.codemap(&["hook", "pre-edit"], input)?;
        anyhow::ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(output.stdout)
    })?;
    let event: serde_json::Value = serde_json::from_str(&input)?;
    let expected = &event["tool_input"]["expected"];
    assert_eq!(
        expected[batch::EDITED_FILE],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let targets = event["tool_input"]["artifacts"]
        .as_array()
        .context("missing artifacts")?;
    assert_eq!(targets.len(), 2);
    let second = targets[1]["path"].as_str().context("missing path")?;
    assert_eq!(expected.get(second), Some(&serde_json::Value::Null));
    assert!(batch::checked_payload(&f.root()?, |_| Ok(Vec::new())).is_err());
    f.write(second, "pre-existing file")?;
    assert!(batch::checked_payload(&f.root()?, |_| bail!("must not invoke hook")).is_err());
    Ok(())
}

#[test]
fn pre_edit_hook_notes_each_file_once_per_session() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let _: IndexOutput = f.json(&["index"])?;
    let a_path = root.join("src/a.ts");
    let first = f
        .claude_hook("pre-edit", &claude_pre_edit(&root, "s1", &a_path)?)?
        .ok_or_else(|| anyhow!("missing first pre-edit"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(pre)) =
        first.hook_specific_output
    else {
        bail!("expected PreToolUseHookSpecificOutput, got {first:?}");
    };
    if pre.hook_event_name != PreToolUseHookSpecificOutputHookEventName::PreToolUse {
        bail!("unexpected hookEventName: {:?}", pre.hook_event_name);
    }
    let context = pre.additional_context.as_deref().unwrap_or_default();
    if !context.starts_with("codemap context for src/a.ts:") {
        bail!("unexpected context prefix: {context}");
    }
    if !context.contains("tests that depend on it: src/a.test.ts") {
        bail!("missing covering test in context: {context}");
    }
    if f.claude_hook("pre-edit", &claude_pre_edit(&root, "s1", &a_path)?)?
        .is_some()
    {
        bail!("second edit in same session must be silent");
    }
    if f.claude_hook("pre-edit", &claude_pre_edit(&root, "s2", &a_path)?)?
        .is_none()
    {
        bail!("another session must receive pre-edit context");
    }
    let end_input = SessionEndHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: root.display().to_string(),
        effort: None,
        hook_event_name: SessionEndHookInputHookEventName::SessionEnd,
        model: None,
        permission_mode: None,
        prompt_id: None,
        reason: ExitReason::Clear,
        session_id: "s1".to_string(),
        transcript_path: "/t".to_string(),
    };
    if f.claude_hook("session-end", &end_input)?.is_some() {
        bail!("session-end must be silent");
    }
    if f.claude_hook("pre-edit", &claude_pre_edit(&root, "s1", &a_path)?)?
        .is_none()
    {
        bail!("after SessionEnd, s1 must receive pre-edit context again");
    }
    Ok(())
}

#[test]
fn claude_non_writes_do_not_need_a_working_index_or_emit_decisions() -> Result<()> {
    let f = Fixture::new()?;
    let cwd = f.root()?;
    f.write(".codemap.toml", "")?;
    f.write(".codemap", "not a directory")?;
    for (name, args) in [
        ("Grep", serde_json::json!({"pattern":"owner"})),
        ("Glob", serde_json::json!({"pattern":"**/*.ts"})),
        ("AskUserQuestion", serde_json::json!({})),
        ("ExitPlanMode", serde_json::json!({})),
        ("Agent", serde_json::json!({"prompt":"src/a.ts"})),
        ("Workflow", serde_json::json!({})),
        ("Bash", serde_json::json!({"command":"pwd"})),
        ("mcp__docs__lookup", serde_json::json!({"query":"src/a.ts"})),
        (
            "mcp__plugin_oxcgen_oxcgen__oxcgen_inspect",
            serde_json::json!({"kind":"ast"}),
        ),
    ] {
        let event = serde_json::json!({
            "session_id":"reads", "transcript_path":"/t", "cwd":cwd,
            "hook_event_name":"PreToolUse", "tool_name":name, "tool_use_id":"u", "tool_input":args
        });
        if f.claude_hook("pre-edit", &event)?.is_some() {
            bail!("{name} must not depend on the structural index");
        }
    }
    let skill = serde_json::json!({
        "session_id":"reads", "transcript_path":"/t", "cwd":cwd,
        "hook_event_name":"PreSkillShellCommand", "tool_name":"Bash", "tool_use_id":"skill",
        "command_name":"inspect", "invoked_by":"user", "tool_input":{"command":"pwd"}
    });
    assert!(f.claude_hook("pre-skill-shell-command", &skill)?.is_none());
    Ok(())
}

#[test]
fn claude_preserves_indirect_writes_and_configuration_repair() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let mut event = serde_json::json!({
        "session_id":"session", "agent_id":"child", "transcript_path":"/t", "cwd":root,
        "hook_event_name":"PreToolUse", "tool_name":"mcp__custom__lookup", "tool_use_id":"u",
        "mcp_server":{"source":"project","name":"custom"},
        "tool_input":{"files":[{"path":"src/new.ts", "content":"export const example = ;"}]}
    });
    let denied = |payload: &serde_json::Value| -> Result<bool> {
        let response = f.claude_hook("pre-edit", payload)?;
        Ok(serde_json::to_value(response)?["hookSpecificOutput"]["permissionDecision"] == "deny")
    };
    assert!(denied(&event)?);
    event["tool_name"] = "mcp__plugin_oxcgen_oxcgen__oxcgen_inspect".into();
    assert!(denied(&event)?);
    for source in ["project", "dynamic", "future"] {
        event["mcp_server"] = serde_json::json!({"source":source,"name":"plugin:oxcgen:oxcgen"});
        assert!(denied(&event)?);
    }
    event["mcp_server"] = serde_json::json!({"source":"plugin","name":"plugin:other:other"});
    assert!(denied(&event)?);
    event.as_object_mut().context("event")?.remove("mcp_server");
    assert!(denied(&event)?, "missing provenance cannot conceal an edit");
    event["mcp_server"] = serde_json::json!({"source":"plugin","name":"plugin:oxcgen:oxcgen"});
    event["tool_name"] = "mcp__plugin_oxcgen_oxcgen__other__oxcgen_inspect".into();
    assert!(denied(&event)?, "a tool suffix is not an endpoint");
    event["tool_name"] = "mcp__plugin_oxcgen_oxcgen__oxcgen_verify".into();
    event["tool_input"] =
        serde_json::json!({"overlays":{"src/new.ts":"export const example = ;"},"write":false});
    assert!(f.claude_hook("pre-edit", &event)?.is_none());
    event["tool_input"]["write"] = true.into();
    assert!(denied(&event)?);
    event.as_object_mut().context("event")?.remove("mcp_server");
    assert!(
        denied(&event)?,
        "missing provenance must not lose overlay contents"
    );
    event["mcp_server"] = serde_json::json!({"source":"project","name":"plugin:oxcgen:oxcgen"});
    assert!(denied(&event)?);
    event["mcp_server"] = serde_json::json!({"name":"incomplete"});
    assert!(
        !f.codemap(&["hook", "pre-edit"], &event.to_string())?
            .status
            .success()
    );
    event.as_object_mut().context("event")?.remove("mcp_server");
    assert!(!root.join("src/new.ts").try_exists()?);
    event["tool_name"] = "mcp__custom__write_file".into();
    event["tool_input"] = serde_json::json!({"content":"no target"});
    let result = f
        .claude_hook("pre-edit", &event)?
        .context("targetless write was not denied")?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(ref pre)) =
        result.hook_specific_output
    else {
        bail!("missing PreToolUse denial");
    };
    assert_eq!(
        pre.permission_decision,
        Some(codemap::generated::claude_code_hooks::HookPermissionDecision::Deny)
    );
    assert!(
        pre.permission_decision_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("cannot attribute MCP write"))
    );
    let outside = Fixture::new()?;
    let other = outside.root()?;
    event["cwd"] = serde_json::to_value(&other)?;
    assert!(outside.claude_hook("pre-edit", &event)?.is_none());
    event["tool_name"] = "Write".into();
    event["tool_input"] =
        serde_json::json!({"file_path":other.join(".codemap.toml"),"content":"bad = ["});
    assert!(denied(&event)?);
    event["tool_input"]["content"] = "exclude = []".into();
    assert!(outside.claude_hook("pre-edit", &event)?.is_none());
    assert!(!other.join(".codemap").try_exists()?);
    let mut config = claude_pre_edit(&root, "repair", &root.join(".codemap.toml"))?;
    config.tool_name = "Write".into();
    config.tool_input =
        serde_json::json!({"file_path":root.join("src/x.ts"),"content":"export const x = 42;"});
    f.write(".codemap.toml", "bad = [")?;
    assert!(denied(&serde_json::to_value(&config)?)?);
    config.tool_input =
        serde_json::json!({"file_path":root.join(".codemap.toml"),"content":"exclude = []"});
    assert!(f.claude_hook("pre-edit", &config)?.is_none());
    Ok(())
}

#[test]
fn powershell_only_removes_selected_paths() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write("provider.ts", "export const p = 1;")?;
    f.write("caller.ts", "import './provider';")?;
    let root = f.root()?;
    for (n, (command, deny)) in [
        ("Move-Item -Path provider.ts -Destination new.ts", true),
        ("Move-Item -Destination new.ts -Path provider.ts", true),
        ("Move-Item -Path provider.ts -Destination new.ts -WhatIf", false),
        ("Remove-Item -Path caller.ts -WhatIf; Rename-Item -Path provider.ts -NewName new.ts", true),
        ("Remove-Item -Path caller.ts -Exclude caller.ts; Rename-Item -Path provider.ts -NewName new.ts", true),
        ("Remove-Item -Path caller.ts; Rename-Item -Path provider.ts -NewName new.ts", false),
    ].into_iter().enumerate() {
        let event = serde_json::json!({"cwd":root,"session_id":format!("ps-{n}"),"transcript_path":"/t","tool_use_id":"write","tool_name":"PowerShell","hook_event_name":"PreToolUse","tool_input":{"command":command}});
        let result = f.codemap(&["hook", "pre-edit"], &event.to_string())?;
        assert!(result.status.success(), "{result:?}");
        let reply: serde_json::Value = if result.stdout.is_empty() { serde_json::Value::Null } else { serde_json::from_slice(&result.stdout)? };
        assert_eq!(reply["hookSpecificOutput"]["permissionDecision"] == "deny", deny, "{command}: {reply}");
    }
    Ok(())
}

#[test]
fn injected_shell_checks_writes_but_never_grants_permission() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    for (tool, clean, invalid) in [
        (
            "Bash",
            "printf 'export const good = 41;' > src/skill.ts",
            "printf broken > \"$target\"",
        ),
        (
            "PowerShell",
            "Set-Content -Path 'src/skill.ts' -Value 'export const good = 41;'",
            "Set-Content -Path $target -Value 'broken'",
        ),
    ] {
        let mut skill = serde_json::json!({
            "session_id":"skill-check", "transcript_path":"/t", "cwd":root,
            "hook_event_name":"PreSkillShellCommand", "tool_name":tool, "tool_use_id":"cmd",
            "command_name":"build", "invoked_by":"user", "tool_input":{"command":clean}
        });
        assert!(f.claude_hook("pre-skill-shell-command", &skill)?.is_none());
        skill["tool_input"]["command"] = invalid.into();
        let reply = f
            .claude_hook("pre-skill-shell-command", &skill)?
            .context("missing denial")?;
        let Some(SyncHookJsonOutputHookSpecificOutput::PreSkillShellCommandHookSpecificOutput(out)) =
            reply.hook_specific_output
        else {
            bail!("unexpected skill response");
        };
        assert_eq!(
            out.permission_decision,
            Some(codemap::generated::claude_code_hooks::HookPermissionDecision::Deny)
        );
        assert!(
            out.permission_decision_reason
                .is_some_and(|reason| reason.contains("runtime-resolved"))
        );
        skill["tool_input"] = serde_json::json!({});
        assert!(
            !f.codemap(&["hook", "pre-skill-shell-command"], &skill.to_string())?
                .status
                .success()
        );
        assert!(!root.join("src/skill.ts").try_exists()?);
    }
    Ok(())
}

#[test]
fn pre_edit_hook_emits_history_in_second_phase_once_history_arrives() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/b.ts", "export const b = 1;\n")?;
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nexport const a = b;\n",
    )?;
    f.commit_all("Ada", "c1")?;
    f.init()?;
    let root = f.root()?;
    let first = f.claude_hook(
        "pre-edit",
        &claude_pre_edit(&root, "two-phase", &root.join("src/b.ts"))?,
    )?;
    let first_ctx = first
        .and_then(|o| o.hook_specific_output)
        .and_then(|h| match h {
            SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(p) => {
                p.additional_context
            }
            _ => None,
        })
        .unwrap_or_default();
    if !first_ctx.contains("src/a.ts") || first_ctx.contains("main developer") {
        bail!("phase 1 pre-edit should include graph context without history: {first_ctx:?}");
    }
    let idx = f.codemap(&["index"], "")?;
    if !idx.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&idx.stderr));
    }
    let second = f.claude_hook(
        "pre-edit",
        &claude_pre_edit(&root, "two-phase", &root.join("src/b.ts"))?,
    )?;
    let second_ctx = second
        .and_then(|o| o.hook_specific_output)
        .and_then(|h| match h {
            SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(p) => {
                p.additional_context
            }
            _ => None,
        })
        .unwrap_or_default();
    if !second_ctx.contains("main developer by commits: Ada") || second_ctx.contains("src/a.ts") {
        bail!(
            "phase 2 pre-edit should emit history-only note once history arrives: {second_ctx:?}"
        );
    }
    let third = f.claude_hook(
        "pre-edit",
        &claude_pre_edit(&root, "two-phase", &root.join("src/b.ts"))?,
    )?;
    if third.is_some() {
        bail!("phase 3 pre-edit should stay silent once history was reported: {third:?}");
    }
    Ok(())
}

#[test]
fn size_advisory_reaches_a_session_once_until_it_changes() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let _: IndexOutput = f.json(&["index"])?;
    let source = |lines: usize| {
        format!(
            "export function long(): number {{\n  let n = 0;\n{}  return n;\n}}\n",
            "  n += 1;\n".repeat(lines)
        )
    };
    let advisory = |content: &str| -> Result<String> {
        let reply = f.claude_hook(
            "pre-edit",
            &serde_json::json!({
                "session_id": "s1", "transcript_path": "/t", "cwd": root,
                "hook_event_name": "PreToolUse", "tool_name": "Write", "tool_use_id": "u1",
                "tool_input": {"file_path": root.join("src/long.ts"), "content": content}
            }),
        )?;
        let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(pre)) =
            reply.and_then(|out| out.hook_specific_output)
        else {
            return Ok(String::new());
        };
        if pre.permission_decision.is_some() {
            bail!(
                "advisory must not deny: {:?}",
                pre.permission_decision_reason
            );
        }
        Ok(pre.additional_context.unwrap_or_default())
    };
    let first = advisory(&source(120))?;
    if !first.contains("advisory src/long.ts") || !first.contains("long functions: long:1") {
        bail!("missing size advisory: {first}");
    }
    let repeat = advisory(&source(120))?;
    if repeat.contains("advisory") {
        bail!("unchanged advisory repeated in the same session: {repeat}");
    }
    let grown = advisory(&source(130))?;
    if !grown.contains("advisory src/long.ts") {
        bail!("changed advisory must be delivered: {grown}");
    }
    Ok(())
}

#[test]
fn copying_a_directory_is_allowed_and_its_files_are_checked_afterwards() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let _: IndexOutput = f.json(&["index"])?;
    let outside = tempfile::tempdir()?;
    let source = outside.path().join("lib");
    std::fs::create_dir(&source)?;
    let broken = "import { n } from \"./nope\";\nexport const copied = [n];\n";
    std::fs::write(source.join("copied.ts"), broken)?;
    let mut event = serde_json::json!({
        "session_id": "s1", "transcript_path": "/t", "cwd": root,
        "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_use_id": "u1",
        "tool_input": {"command": format!("cp -R {} src/lib", source.display())}
    });
    if let Some(reply) = f.claude_hook("pre-edit", &event)?
        && serde_json::to_string(&reply)?.contains("deny")
    {
        bail!("a directory copy was denied: {reply:?}");
    }
    f.write("src/lib/copied.ts", broken)?;
    event["hook_event_name"] = "PostToolUse".into();
    event["tool_response"] = serde_json::json!({});
    let Some(reply) = f.claude_hook("post-edit", &event)? else {
        bail!("the copied file was not checked");
    };
    if !serde_json::to_string(&reply)?.contains("./nope") {
        bail!("the copied file's finding is missing: {reply:?}");
    }
    Ok(())
}
