use crate::support::Fixture;
use crate::support::hook_input::claude_pre_edit;
use crate::support::hook_input::claude_session_start;
use crate::support::typescript;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::antigravity_hooks::AntigravityInjectStep;
use codemap::generated::antigravity_hooks::AntigravityPostInvocationOutput;
use codemap::generated::antigravity_hooks::AntigravityPostToolUseOutput;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseDecision;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseOutput;
use codemap::generated::antigravity_hooks::AntigravitySessionStartOutput;
use codemap::generated::antigravity_hooks_manifest::AntigravityHooksManifest;
use codemap::generated::claude_code_hooks::HookPermissionDecision;
use codemap::generated::claude_code_hooks::PreToolUseHookInput;
use codemap::generated::claude_code_hooks::PreToolUseHookInputHookEventName;
use codemap::generated::claude_code_hooks::SyncHookJsonOutput;
use codemap::generated::claude_code_hooks::SyncHookJsonOutputHookSpecificOutput;
use codemap::generated::claude_code_tools::FileWriteInput;
use codemap::generated::claude_plugin_hooks::ClaudePluginHooksManifest;
use codemap::generated::claude_plugin_hooks::ClaudePluginHooksManifestHooksValueItemHooksItem;
use codemap::generated::claude_plugin_hooks::ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure;
use codemap::generated::codex_plugin_hooks::CodexPluginHooksManifest;
use codemap::generated::codex_plugin_hooks::HookHandlerConfig;
use codemap::generated::codex_plugin_hooks::MatcherGroup;
use codemap::generated::codex_post_tool_use_input;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInput;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInputHookEventName;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInputPermissionMode;
use codemap::generated::codex_post_tool_use_output::PostToolUseCommandOutput;
use codemap::generated::codex_session_start_input;
use codemap::generated::codex_session_start_input::SessionStartCommandInput;
use codemap::generated::codex_session_start_input::SessionStartCommandInputHookEventName;
use codemap::generated::codex_session_start_input::SessionStartCommandInputPermissionMode;
use codemap::generated::codex_session_start_input::SessionStartCommandInputSource;
use codemap::generated::codex_session_start_output::SessionStartCommandOutput;
use codemap::render::Diagnostics;
use std::path::Path;
use tempfile::TempDir;

#[test]
fn session_start_tailors_guidance_per_agent_and_formats_hubs() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/leaf.ts", "export const leaf = 1;\n")?;
    f.write(
        "src/core.ts",
        "import { leaf } from './leaf';\nexport const core = leaf;\n",
    )?;
    f.write(
        "src/a.ts",
        "import { core } from './core';\nexport const a = core;\n",
    )?;
    f.write(
        "src/b.ts",
        "import { core } from './core';\nexport const b = core;\n",
    )?;
    f.write(
        "src/c.ts",
        "import { core } from './core';\nexport const c = core;\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "init")?;
    f.write("src/dirty.ts", "export const dirty = 1;\n")?;
    let root = f.root()?;

    let claude_out = f
        .claude_hook("session-start", &claude_session_start(&root, "s-agent"))?
        .ok_or_else(|| anyhow!("missing claude session-start output"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(claude_ss)) =
        claude_out.hook_specific_output
    else {
        bail!("expected SessionStartHookSpecificOutput");
    };
    let claude_ctx = claude_ss.additional_context.unwrap_or_default();
    if !claude_ctx.contains("over Grep/Glob") || !claude_ctx.contains("use the LSP tool") {
        bail!("Claude SessionStart should reference Grep/Glob and LSP tool: {claude_ctx}");
    }
    if claude_ctx.contains("1 importers") || claude_ctx.contains("1 files have uncommitted") {
        bail!("SessionStart must use singular grammar for count 1: {claude_ctx}");
    }
    if !claude_ctx.contains("src/core.ts (3 importers), src/leaf.ts (1 importer)") {
        bail!("Most depended-on files must sort by direct importer count descending: {claude_ctx}");
    }
    if !claude_ctx.contains("1 file has uncommitted changes:") {
        bail!("SessionStart should use singular uncommitted-changes phrasing: {claude_ctx}");
    }

    let codex_in = SessionStartCommandInput {
        cwd: root.display().to_string(),
        hook_event_name: SessionStartCommandInputHookEventName::SessionStart,
        model: "gpt-5.4".to_string(),
        permission_mode: SessionStartCommandInputPermissionMode::Default,
        session_id: "thr-agent".to_string(),
        source: SessionStartCommandInputSource::Startup,
        transcript_path: codex_session_start_input::NullableString(None),
    };
    let codex_raw = f.codemap(
        &["hook", "--agent", "codex", "session-start"],
        &serde_json::to_string(&codex_in)?,
    )?;
    if !codex_raw.status.success() {
        bail!(
            "codex session-start failed: {}",
            String::from_utf8_lossy(&codex_raw.stderr)
        );
    }
    let codex_out: SessionStartCommandOutput = serde_json::from_slice(&codex_raw.stdout)?;
    let codex_ctx = codex_out
        .hook_specific_output
        .and_then(|h| h.additional_context)
        .unwrap_or_default();
    if codex_ctx.contains("Grep/Glob") || codex_ctx.contains("use the LSP tool") {
        bail!("Codex SessionStart must not reference Claude-only tools: {codex_ctx}");
    }

    let agy_raw = f.codemap(
        &["hook", "--agent", "antigravity", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "SessionStart",
            "cwd": root,
            "conversationId": "conv-agent"
        }))?,
    )?;
    if !agy_raw.status.success() {
        bail!(
            "antigravity session-start failed: {}",
            String::from_utf8_lossy(&agy_raw.stderr)
        );
    }
    let agy_text = String::from_utf8(agy_raw.stdout)?;
    if agy_text.contains("additionalContext") {
        bail!("Antigravity SessionStart must never emit additionalContext: {agy_text}");
    }
    let agy_out: AntigravitySessionStartOutput = serde_json::from_str(&agy_text)?;
    let agy_ctx = agy_out
        .inject_steps
        .first()
        .and_then(|s| match s {
            AntigravityInjectStep::SystemMessage(msg) => Some(msg.system_message.as_str()),
            AntigravityInjectStep::UserMessage(_) | AntigravityInjectStep::ErrorMessage(_) => None,
        })
        .unwrap_or_default();
    if agy_ctx.contains("Grep/Glob") || agy_ctx.contains("use the LSP tool") {
        bail!("Antigravity SessionStart must not reference Claude-only tools: {agy_ctx}");
    }
    if agy_ctx.contains("1 importers")
        || !agy_ctx.contains("src/core.ts (3 importers), src/leaf.ts (1 importer)")
    {
        bail!("Antigravity SessionStart hub formatting mismatch: {agy_ctx}");
    }
    Ok(())
}

#[test]
fn shipped_hook_manifest_commands_execute_offline_end_to_end() -> Result<()> {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let parse_codemap_args = |cmd: &str| -> Result<Vec<String>> {
        let tokens: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
        if tokens.len() < 2 {
            bail!("expected codemap invocation with args, got: {cmd}");
        }
        Ok(tokens[1..].to_vec())
    };

    let f = typescript()?;
    let root = f.root()?;
    let artifacts = TempDir::new()?;

    let claude: ClaudePluginHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        repo_root.join("claude/ast-codemap/hooks/hooks.json"),
    )?)?;
    let claude_args = |event: &str, matcher: Option<&str>| -> Result<Vec<String>> {
        let groups = claude
            .hooks
            .get(event)
            .ok_or_else(|| anyhow!("missing Claude event {event}"))?;
        let group = groups
            .iter()
            .find(|g| g.matcher.as_deref() == matcher)
            .ok_or_else(|| anyhow!("missing Claude {event} matcher {matcher:?}"))?;
        let entry = group
            .hooks
            .first()
            .ok_or_else(|| anyhow!("empty Claude {event} hooks"))?;
        let ClaudePluginHooksManifestHooksValueItemHooksItem::Command { args, .. } = entry else {
            bail!("expected command handler for Claude {event}");
        };
        Ok(args.clone())
    };
    let claude_ss_args = claude_args("SessionStart", None)?;
    let claude_ss_refs: Vec<&str> = claude_ss_args.iter().map(String::as_str).collect();
    let claude_ss = f.codemap(
        &claude_ss_refs,
        &serde_json::to_string(&claude_session_start(&root, "s-pipe"))?,
    )?;
    if !claude_ss.status.success() {
        bail!(
            "Claude manifest SessionStart failed: {}",
            String::from_utf8_lossy(&claude_ss.stderr)
        );
    }
    let _: SyncHookJsonOutput = serde_json::from_slice(&claude_ss.stdout)?;

    let claude_post_group = claude
        .hooks
        .get("PostToolUse")
        .and_then(|groups| {
            groups.iter().find(|g| {
                g.matcher.as_deref() == Some("Edit|Write|NotebookEdit|Bash|PowerShell|Monitor|REPL")
            })
        })
        .ok_or_else(|| anyhow!("missing Claude PostToolUse matcher with REPL"))?;
    let claude_post_entry = claude_post_group
        .hooks
        .first()
        .ok_or_else(|| anyhow!("empty Claude PostToolUse hooks"))?;
    let ClaudePluginHooksManifestHooksValueItemHooksItem::McpTool {
        server,
        tool,
        on_failure,
        ..
    } = claude_post_entry
    else {
        bail!("expected mcp_tool handler for Claude PostToolUse");
    };
    if server != "plugin:ast-codemap:ast-codemap"
        || tool != "hook_evaluate"
        || *on_failure != Some(ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure::Block)
    {
        bail!("unexpected Claude PostToolUse mcp_tool config: {claude_post_entry:?}");
    }
    let claude_bad = f.codemap(&["hook", "post-edit"], "{invalid")?;
    if claude_bad.status.success() {
        bail!("Claude post-edit must fail nonzero on invalid input");
    }

    let codex: CodexPluginHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        repo_root.join("codex/ast-codemap/hooks/hooks.json"),
    )?)?;
    let codex_args = |groups: &[MatcherGroup], matcher: Option<&str>| -> Result<Vec<String>> {
        let group = groups
            .iter()
            .find(|g| g.matcher.as_deref() == matcher)
            .ok_or_else(|| anyhow!("missing Codex matcher {matcher:?}"))?;
        let entry = group
            .hooks
            .first()
            .ok_or_else(|| anyhow!("empty Codex hooks for {matcher:?}"))?;
        let HookHandlerConfig::Command { command, .. } = entry else {
            bail!("expected command handler for Codex {matcher:?}");
        };
        parse_codemap_args(command)
    };
    let codex_ss_args = codex_args(&codex.hooks.session_start, None)?;
    let codex_ss_refs: Vec<&str> = codex_ss_args.iter().map(String::as_str).collect();
    let codex_ss_in = SessionStartCommandInput {
        cwd: root.display().to_string(),
        hook_event_name: SessionStartCommandInputHookEventName::SessionStart,
        model: "gpt-5.4".to_string(),
        permission_mode: SessionStartCommandInputPermissionMode::Default,
        session_id: "thr-pipe".to_string(),
        source: SessionStartCommandInputSource::Startup,
        transcript_path: codex_session_start_input::NullableString(None),
    };
    let codex_ss = f.codemap(&codex_ss_refs, &serde_json::to_string(&codex_ss_in)?)?;
    if !codex_ss.status.success() {
        bail!("Codex manifest SessionStart failed");
    }
    let _: SessionStartCommandOutput = serde_json::from_slice(&codex_ss.stdout)?;

    f.write(
        "src/ui/view.ts",
        "import { query } from \"../db/query\";\nimport { broken } from \"./never-existed\";\nexport const view = [query, broken];\n",
    )?;
    let codex_post_args = codex_args(&codex.hooks.post_tool_use, Some("apply_patch"))?;
    let codex_post_refs: Vec<&str> = codex_post_args.iter().map(String::as_str).collect();
    let codex_post_in = PostToolUseCommandInput {
        agent_id: None,
        agent_type: None,
        cwd: root.display().to_string(),
        hook_event_name: PostToolUseCommandInputHookEventName::PostToolUse,
        model: "gpt-5.4".to_string(),
        parent_tool_use_id: None,
        permission_mode: PostToolUseCommandInputPermissionMode::Default,
        session_id: "thr-pipe".to_string(),
        tool_input: serde_json::json!({
            "command": "*** Begin Patch\n*** Update File: src/ui/view.ts\n*** End Patch\n"
        }),
        tool_name: "apply_patch".to_string(),
        tool_response: serde_json::json!({"ok": true}),
        tool_target_is_remote: Some(false),
        tool_use_id: "call-pipe".to_string(),
        transcript_path: codex_post_tool_use_input::NullableString(None),
        turn_id: "turn-pipe".to_string(),
        workspace_cwd: Some(root.display().to_string()),
    };
    let codex_post = f.codemap(&codex_post_refs, &serde_json::to_string(&codex_post_in)?)?;
    if !codex_post.status.success() {
        bail!("Codex manifest PostToolUse failed");
    }
    let codex_post_parsed: PostToolUseCommandOutput = serde_json::from_slice(&codex_post.stdout)?;
    let codex_post_ctx = codex_post_parsed
        .hook_specific_output
        .and_then(|h| h.additional_context)
        .unwrap_or_default();
    if !codex_post_ctx.contains("./never-existed") {
        bail!("Codex manifest PostToolUse missed broken import: {codex_post_ctx}");
    }
    let codex_bad = f.codemap(&codex_post_refs, "{invalid")?;
    if codex_bad.status.success() {
        bail!("Codex manifest PostToolUse must fail nonzero on invalid input");
    }

    let agy: AntigravityHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        repo_root.join("antigravity/ast-codemap/hooks.json"),
    )?)?;
    let agy_post_cmd = agy
        .0
        .values()
        .flat_map(|spec| &spec.post_tool_use)
        .find(|g| g.matcher == "edit_file")
        .and_then(|g| g.hooks.first())
        .map(|h| h.command.as_str())
        .ok_or_else(|| anyhow!("missing Antigravity edit_file PostToolUse hook"))?;
    let agy_inv_cmd = agy
        .0
        .values()
        .flat_map(|spec| &spec.post_invocation)
        .next()
        .map(|h| h.command.as_str())
        .ok_or_else(|| anyhow!("missing Antigravity PostInvocation hook"))?;
    let agy_post_args = parse_codemap_args(agy_post_cmd)?;
    let agy_post_refs: Vec<&str> = agy_post_args.iter().map(String::as_str).collect();
    let agy_inv_args = parse_codemap_args(agy_inv_cmd)?;
    let agy_inv_refs: Vec<&str> = agy_inv_args.iter().map(String::as_str).collect();

    f.write(
        "src/ui/view.ts",
        "import { query } from \"../db/query\";\nimport { broken } from \"./never-existed\";\nimport { agyBroken } from \"./agy-missing\";\nexport const view = [query, broken, agyBroken];\n",
    )?;
    let agy_post = f.codemap(
        &agy_post_refs,
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostToolUse",
            "cwd": root,
            "conversationId": "conv-pipe",
            "rootConversationId": "conv-pipe",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 1,
            "result": "ok",
            "toolCall": {
                "id": "call-agy",
                "name": "edit_file",
                "args": { "Path": "src/ui/view.ts", "Target": "a", "Replacement": "b" }
            }
        }))?,
    )?;
    if !agy_post.status.success() {
        bail!("Antigravity manifest PostToolUse failed");
    }
    let _: AntigravityPostToolUseOutput = serde_json::from_slice(&agy_post.stdout)?;
    let agy_inv = f.codemap(
        &agy_inv_refs,
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-pipe",
            "rootConversationId": "conv-pipe",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 1
        }))?,
    )?;
    if !agy_inv.status.success() {
        bail!("Antigravity manifest PostInvocation failed");
    }
    let agy_inv_parsed: AntigravityPostInvocationOutput = serde_json::from_slice(&agy_inv.stdout)?;
    let agy_inv_msg = agy_inv_parsed
        .inject_steps
        .first()
        .and_then(|s| match s {
            AntigravityInjectStep::SystemMessage(m) => Some(m.system_message.as_str()),
            AntigravityInjectStep::UserMessage(_) | AntigravityInjectStep::ErrorMessage(_) => None,
        })
        .unwrap_or_default();
    if !agy_inv_msg.contains("./agy-missing") {
        bail!("Antigravity manifest PostInvocation missed queued diagnostic: {agy_inv_parsed:?}");
    }
    Ok(())
}

#[test]
fn pre_edit_shell_and_mcp_writes_inject_context_and_skip_read_only_across_harnesses() -> Result<()>
{
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let claude_ro = f.claude_hook(
        "pre-edit",
        &serde_json::json!({
            "session_id": "sh-1",
            "transcript_path": "/t",
            "cwd": root,
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": "git status && npm test"},
            "tool_use_id": "u-ro",
        }),
    )?;
    if claude_ro.is_some() {
        bail!("read-only Bash command must stay silent on Claude PreToolUse: {claude_ro:?}");
    }

    let claude_bash = f
        .claude_hook(
            "pre-edit",
            &serde_json::json!({
                "session_id": "sh-1",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "tool_input": {"command": "echo 'export const z = 1;' >> src/db/query.ts"},
                "tool_use_id": "u-bash",
            }),
        )?
        .ok_or_else(|| anyhow!("Claude Bash write must inject pre-edit context"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(pre)) =
        claude_bash.hook_specific_output
    else {
        bail!("expected PreToolUseHookSpecificOutput, got {claude_bash:?}");
    };
    let ctx = pre.additional_context.as_deref().unwrap_or_default();
    if !ctx.contains("codemap context for src/db/query.ts") || !ctx.contains("src/ui/view.ts") {
        bail!("Claude Bash pre-edit missed dependents: {ctx}");
    }

    let claude_mcp_ro = f.claude_hook(
        "pre-edit",
        &serde_json::json!({
            "session_id": "mcp-1",
            "transcript_path": "/t",
            "cwd": root,
            "hook_event_name": "PreToolUse",
            "tool_name": "mcp__oxcgen__oxcgen_inspect",
            "tool_input": {"path": "src/db/query.ts"},
            "tool_use_id": "u-mcp-ro",
        }),
    )?;
    if claude_mcp_ro.is_some() {
        bail!("read-only MCP call must stay silent on Claude PreToolUse: {claude_mcp_ro:?}");
    }

    let digest = crate::support::release::sha256_hex(&root.join("src/db/query.ts"))?;
    let mut deletion = claude_pre_edit(&root, "delete-oxcgen", &root.join("src/db/query.ts"))?;
    for (name, args) in [
        (
            "oxcgen_publish",
            r#"{"artifacts":[{"path":"src/db/query.ts","content":null}]}"#,
        ),
        (
            "oxcgen_verify",
            r#"{"write":true,"overlays":[{"path":"src/db/query.ts","source":null}]}"#,
        ),
        (
            "oxcgen_verify",
            r#"{"write":true,"overlays":{"src/db/query.ts":null}}"#,
        ),
    ] {
        deletion.tool_name = format!("mcp__oxcgen__{name}");
        deletion.tool_input = serde_json::from_str(args)?;
        if name == "oxcgen_publish" {
            deletion.tool_input["expected"] = serde_json::json!({"src/db/query.ts":digest});
        }
        let reply = f.claude_hook("pre-edit", &deletion)?;
        let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(pre)) =
            reply.and_then(|out| out.hook_specific_output)
        else {
            bail!("missing deletion decision for {args}");
        };
        if !matches!(pre.permission_decision, Some(HookPermissionDecision::Deny))
            || !pre
                .permission_decision_reason
                .as_deref()
                .is_some_and(|reason| {
                    reason.contains("src/ui/view.ts") && reason.contains("unresolved-import")
                })
        {
            bail!("deletion missed a dependent: {pre:?}");
        }
    }

    deletion.tool_name = "mcp__filesystem__delete_file".into();
    deletion.tool_input = serde_json::to_value(std::collections::BTreeMap::from([(
        "path",
        "src/db/query.ts",
    )]))?;
    let reply = serde_json::to_string(&f.claude_hook("pre-edit", &deletion)?)?;
    if !reply.contains("deny")
        || !reply.contains("src/ui/view.ts")
        || !reply.contains("unresolved-import")
    {
        bail!("filesystem deletion missed its importer: {reply}");
    }
    deletion.tool_name = "mcp__github__create_issue".into();
    deletion.tool_input = serde_json::to_value(std::collections::BTreeMap::from([
        ("repository_full_name", "octocat/Hello-World"),
        ("title", "Test"),
    ]))?;
    if f.claude_hook("pre-edit", &deletion)?.is_some() {
        bail!("creating a remote issue required a local path");
    }
    deletion.tool_name = "mcp__filesystem__create_file".into();
    let missing = f.codemap(&["hook", "pre-edit"], &serde_json::to_string(&deletion)?)?;
    if missing.status.success()
        || !String::from_utf8(missing.stderr)?.contains("without a target path")
    {
        bail!("missing local target was accepted");
    }
    deletion.tool_name = "mcp__oxcgen__oxcgen_verify".into();
    deletion.tool_use_id = "move-with-caller".into();
    deletion.tool_input = serde_json::from_str(
        r#"{"write":true,"overlays":{"src/db/query.ts":null,"src/query.ts":"export const query = 1;","src/ui/view.ts":"import { query } from '../query'; export const view = [query];"}}"#,
    )?;
    if let Some(reply) = f.claude_hook("pre-edit", &deletion)?
        && serde_json::to_string(&reply)?.contains("deny")
    {
        bail!("complete move unexpectedly blocked: {reply:?}");
    }

    let claude_mcp_write = f
        .claude_hook(
            "pre-edit",
            &serde_json::json!({
                "session_id": "mcp-1",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PreToolUse",
                "tool_name": "mcp__oxcgen__oxcgen_publish",
                "tool_input": {"expected":{"src/db/query.ts":digest},"artifacts": [{"path": "src/db/query.ts", "content": "export const query = 1;"}]},
                "tool_use_id": "u-mcp-w",
            }),
        )?
        .ok_or_else(|| anyhow!("Claude MCP write must inject pre-edit context"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(mcp_pre)) =
        claude_mcp_write.hook_specific_output
    else {
        bail!("expected PreToolUseHookSpecificOutput, got {claude_mcp_write:?}");
    };
    if !mcp_pre
        .additional_context
        .as_deref()
        .unwrap_or_default()
        .contains("codemap context for src/db/query.ts")
    {
        bail!("Claude MCP publish pre-edit missed context: {mcp_pre:?}");
    }

    let codex_ro = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "workspace_cwd": root,
            "hook_event_name": "PreToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "session_id": "codex-sh",
            "turn_id": "t1",
            "tool_name": "Bash",
            "tool_use_id": "c-ro",
            "tool_input": {"command": "cargo test"},
            "transcript_path": null,
        }))?,
    )?;
    if !codex_ro.status.success() || !codex_ro.stdout.is_empty() {
        bail!("Codex read-only Bash must stay silent");
    }

    let codex_bash = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "workspace_cwd": root,
            "hook_event_name": "PreToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "session_id": "codex-sh",
            "turn_id": "t1",
            "tool_name": "Bash",
            "tool_use_id": "c-w",
            "tool_input": {"command": "sed -i '' 's/1/2/' src/db/query.ts"},
            "transcript_path": null,
        }))?,
    )?;
    if !codex_bash.status.success() {
        bail!(
            "Codex Bash pre-edit failed: {}",
            String::from_utf8_lossy(&codex_bash.stderr)
        );
    }
    let codex_ctx = String::from_utf8_lossy(&codex_bash.stdout);
    if !codex_ctx.contains("codemap context for src/db/query.ts") {
        bail!("Codex Bash pre-edit missed context: {codex_ctx}");
    }

    let codex_codemap_mcp = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "workspace_cwd": root,
            "hook_event_name": "PreToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "session_id": "codex-mcp",
            "turn_id": "t1",
            "tool_name": "mcp__ast-codemap__file_context",
            "tool_use_id": "c-self",
            "tool_input": {"path": "src/db/query.ts"},
            "transcript_path": null,
        }))?,
    )?;
    if !codex_codemap_mcp.status.success() || !codex_codemap_mcp.stdout.is_empty() {
        bail!("Codex pre-edit must skip ast-codemap's own MCP calls");
    }

    let codex_mcp = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "workspace_cwd": root,
            "hook_event_name": "PreToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "session_id": "codex-mcp",
            "turn_id": "t1",
            "tool_name": "mcp__filesystem__write_file",
            "tool_use_id": "c-fs",
            "tool_input": {"path": "src/db/query.ts", "content": "export const query = 2;"},
            "transcript_path": null,
        }))?,
    )?;
    if !codex_mcp.status.success()
        || !String::from_utf8_lossy(&codex_mcp.stdout)
            .contains("codemap context for src/db/query.ts")
    {
        bail!(
            "Codex MCP write pre-edit missed context: {}",
            String::from_utf8_lossy(&codex_mcp.stdout)
        );
    }
    Ok(())
}

#[test]
fn ordered_publish_checks_final_contents_across_hosts() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;
    let name = "mcp__oxcgen__oxcgen_publish";
    let digest = crate::support::release::sha256_hex(&root.join("src/db/query.ts"))?;
    for (session, replacement, reason) in [
        ("valid", "2", None),
        (
            "duplicate",
            "2; export const view = 4",
            Some("codemap/duplicate-symbol"),
        ),
        ("invalid", "2", Some("invalid oxcgen_publish request")),
        ("alias", "2", Some("Duplicate publication path")),
    ] {
        let mut input = serde_json::json!({"expected":{"src/other.ts":null, "src/db/query.ts":digest},"artifacts":[
            {"path":"src/nonexistent/../db\\query.ts","edits":[
                {"target":"1;","replacement":"draft;"},
                {"target":"draft;","replacement":format!("{replacement};")}
            ]},
            {"path":"src/other.ts","content":"export const other = 3;"}
        ]});
        match session {
            "invalid" => input["cwd"] = serde_json::json!(42),
            "alias" => input["artifacts"][1]["path"] = serde_json::json!("./src/db/query.ts"),
            _ => {}
        }
        let event = serde_json::json!({
            "cwd":root,"hook_event_name":"PreToolUse","session_id":session,
            "tool_name":name,"tool_input":input,"tool_use_id":"pub","transcript_path":"/t"
        });
        for (agent, payload, refusal) in [
            ("claude", event.clone(), "\"deny\""),
            (
                "codex",
                {
                    let mut codex = event;
                    codex["model"] = serde_json::json!("test");
                    codex["permission_mode"] = serde_json::json!("default");
                    codex["turn_id"] = serde_json::json!("turn");
                    codex["workspace_cwd"] = serde_json::json!(root);
                    codex["session_id"] = serde_json::json!(format!("codex-{session}"));
                    codex
                },
                "\"deny\"",
            ),
            (
                "hermes",
                serde_json::json!({
                    "cwd":root,"session_id":format!("hermes-{session}"),"tool_name":name,"args":input
                }),
                "\"block\"",
            ),
            (
                "antigravity",
                serde_json::json!({
                    "hookEventName":"PreToolUse","cwd":root,"workspacePaths":[root],
                    "conversationId":format!("agy-{session}"),"stepIdx":1,
                    "toolCall":{"id":"pub","name":"call_mcp_tool","args":{
                        "ServerName":"oxcgen_oxcgen","ToolName":"oxcgen_publish","Arguments":input
                    }}
                }),
                "\"deny\"",
            ),
        ] {
            let out = f.codemap(
                &["hook", "--agent", agent, "pre-edit"],
                &serde_json::to_string(&payload)?,
            )?;
            let reply = String::from_utf8(out.stdout)?;
            if !out.status.success()
                || reply.contains(refusal) != reason.is_some()
                || reason.is_some_and(|text| !reply.contains(text))
            {
                bail!(
                    "{agent} {session} publish: {reply} {}",
                    String::from_utf8(out.stderr)?
                );
            }
        }
    }
    if root.join("src/other.ts").try_exists()?
        || std::fs::read_to_string(root.join("src/db/query.ts"))? != "export const query = 1;\n"
    {
        bail!("a host wrote the preview");
    }
    Ok(())
}

#[test]
fn post_edit_reports_broken_imports_from_shell_and_mcp_writes_across_all_agents() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    f.write(
        "src/service/users.ts",
        "import { nope } from './missing_shell';\nexport const broken = nope;\n",
    )?;
    let claude_post = f.codemap(
        &["hook", "--agent", "claude", "post-edit"],
        &serde_json::to_string(&serde_json::json!({
            "session_id": "s-post-sh",
            "transcript_path": "/tmp/t",
            "cwd": root,
            "hook_event_name": "PostToolUse",
            "tool_name": "Bash",
            "tool_input": { "command": "echo 'bad' > src/service/users.ts" },
            "tool_response": {},
            "tool_use_id": "tu-post-sh"
        }))?,
    )?;
    if !claude_post.status.success() {
        bail!(
            "claude post-edit failed: {}",
            String::from_utf8_lossy(&claude_post.stderr)
        );
    }
    let claude_out: SyncHookJsonOutput = serde_json::from_slice(&claude_post.stdout)?;
    let claude_ctx = match claude_out.hook_specific_output {
        Some(SyncHookJsonOutputHookSpecificOutput::PostToolUseHookSpecificOutput(p)) => {
            p.additional_context.unwrap_or_default()
        }
        other => bail!("expected Claude PostToolUse diagnostics for shell write, got {other:?}"),
    };
    if !claude_ctx.contains("missing_shell") {
        bail!("Claude PostToolUse missed broken shell import: {claude_ctx}");
    }
    let crashed = f.codemap(&["hook", "--agent", "codex", "post-edit"], "{")?;
    if crashed.status.success() || crashed.stderr.is_empty() {
        bail!("malformed Codex input must fail before touching another writer's receipt");
    }
    let _: serde_json::Value = f.json(&["index"])?;

    f.write(
        "src/service/users.ts",
        "import { nope2 } from './missing_codex';\nexport const broken = nope2;\n",
    )?;
    let codex_post = f.codemap(
        &["hook", "--agent", "codex", "post-edit"],
        &serde_json::to_string(&serde_json::json!({
            "session_id": "s-post-codex",
            "turn_id": "turn-1",
            "transcript_path": null,
            "cwd": root,
            "hook_event_name": "PostToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "tool_name": "mcp__filesystem__write_file",
            "tool_use_id": "tu-post-mcp",
            "tool_input": { "path": "src/service/users.ts", "content": std::fs::read_to_string(root.join("src/service/users.ts"))? },
            "tool_response": "ok"
        }))?,
    )?;
    if !codex_post.status.success() {
        bail!(
            "codex post-edit failed: {}",
            String::from_utf8_lossy(&codex_post.stderr)
        );
    }
    let codex_out: PostToolUseCommandOutput = serde_json::from_slice(&codex_post.stdout)?;
    let codex_ctx = codex_out
        .hook_specific_output
        .and_then(|o| o.additional_context)
        .unwrap_or_default();
    if !codex_ctx.contains("missing_codex") {
        bail!("Codex PostToolUse missed broken MCP import: {codex_ctx}");
    }
    if codex_ctx.contains("missing_shell") {
        bail!("a replacement write reused a different digest");
    }

    let artifacts = TempDir::new()?;
    f.write(
        "src/service/users.ts",
        "import { nope3 } from './missing_agy';\nexport const broken = nope3;\n",
    )?;
    let agy_post = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostToolUse",
            "cwd": root,
            "conversationId": "conv-post-sh",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 2,
            "toolCall": {
                "id": "call-post-sh",
                "name": "run_command",
                "args": { "CommandLine": "f=src/service/users.ts; echo bad > \"$f\"" }
            }
        }))?,
    )?;
    let agy_err = String::from_utf8_lossy(&agy_post.stderr);
    if !agy_err.contains("missing_agy") {
        bail!("Antigravity PostToolUse stderr missed broken shell import: {agy_err}");
    }
    let agy_drain = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-post-sh",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 2
        }))?,
    )?;
    let agy_drain_out: AntigravityPostInvocationOutput = serde_json::from_slice(&agy_drain.stdout)?;
    let drained_msg = match agy_drain_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("Antigravity PostInvocation missed queued shell diagnostic: {other:?}"),
    };
    if !drained_msg.contains("missing_agy") {
        bail!("Antigravity queued diagnostic missed missing_agy: {drained_msg}");
    }
    Ok(())
}

#[test]
fn pre_tool_use_denies_and_diverts_duplicates_body_clones_and_single_owner_across_harnesses()
-> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/api/users.ts",
        concat!(
            "export function listUsers(limit: number, offset: number): string[] {\n",
            "  const items: string[] = [];\n",
            "  for (let i = offset; i < offset + limit; i += 1) {\n",
            "    items.push(`user-${i}`);\n",
            "  }\n",
            "  return items;\n",
            "}\n",
        ),
    )?;
    f.write(
        "src/app.ts",
        "import { listUsers } from \"./api/users\";\nexport const initial = listUsers(10, 0);\n",
    )?;
    f.write(
        "src/db/query.ts",
        "export function runQuery(sql: string): string { return sql; }\n",
    )?;
    f.write(
        "src/ui/existing.ts",
        "import { runQuery } from \"../db/query\";\nexport const existingView = runQuery(\"a\");\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let dup_write = PreToolUseHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: root.display().to_string(),
        effort: None,
        hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
        mcp_server: None,
        model: None,
        permission_mode: None,
        prompt_id: None,
        session_id: "s-dup".to_string(),
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/api/dup.ts").display().to_string(),
            content: "export function listUsers(): string[] { return []; }\n".to_string(),
        })?,
        tool_name: "Write".to_string(),
        tool_use_id: "u-dup".to_string(),
        transcript_path: "/t".to_string(),
    };
    let claude_dup = f
        .claude_hook("pre-edit", &dup_write)?
        .ok_or_else(|| anyhow!("Claude PreToolUse must deny duplicate symbol in new file"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(c_out)) =
        claude_dup.hook_specific_output
    else {
        bail!("expected PreToolUseHookSpecificOutput: {claude_dup:?}");
    };
    if c_out.permission_decision != Some(HookPermissionDecision::Deny)
        || !c_out
            .permission_decision_reason
            .as_deref()
            .unwrap_or_default()
            .contains("codemap/duplicate-symbol")
        || !c_out
            .additional_context
            .as_deref()
            .unwrap_or_default()
            .contains("src/api/users.ts")
    {
        bail!("Claude PreToolUse duplicate deny/divert incomplete: {c_out:?}");
    }

    let codex_dup = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "session_id": "s-dup-codex",
            "turn_id": "t1",
            "transcript_path": null,
            "cwd": root,
            "hook_event_name": "PreToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "tool_name": "apply_patch",
            "tool_use_id": "u-dup-codex",
            "tool_input": {
                "command": "*** Begin Patch\n*** Add File: src/api/dup_codex.ts\n+export function listUsers(): string[] { return []; }\n*** End Patch\n"
            }
        }))?,
    )?;
    let codex_dup_text = String::from_utf8(codex_dup.stdout)?;
    if !codex_dup_text.contains("\"deny\"")
        || !codex_dup_text.contains("codemap/duplicate-symbol")
        || !codex_dup_text.contains("src/api/users.ts")
    {
        bail!("Codex PreToolUse must deny and divert duplicate symbol: {codex_dup_text}");
    }

    let agy_dup = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-dup-agy",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-dup-agy",
                "name": "write_file",
                "args": {
                    "Path": "src/api/dup_agy.ts",
                    "Content": "export function listUsers(): string[] { return []; }\n"
                }
            }
        }))?,
    )?;
    let agy_dup_out: AntigravityPreToolUseOutput = serde_json::from_slice(&agy_dup.stdout)?;
    if agy_dup_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !agy_dup_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("src/api/users.ts")
    {
        bail!("Antigravity PreToolUse must deny and divert duplicate symbol: {agy_dup_out:?}");
    }

    let clone_write = PreToolUseHookInput {
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/api/clone.ts").display().to_string(),
            content: concat!(
                "export function fetchAllUsers(limit: number, offset: number): string[] {\n",
                "  const items: string[] = [];\n",
                "  for (let i = offset; i < offset + limit; i += 1) {\n",
                "    items.push(`user-${i}`);\n",
                "  }\n",
                "  return items;\n",
                "}\n",
            )
            .to_string(),
        })?,
        ..dup_write.clone()
    };
    let clone_res = f
        .claude_hook("pre-edit", &clone_write)?
        .ok_or_else(|| anyhow!("renamed body clone must be denied"))?;
    let clone_json = serde_json::to_string(&clone_res)?;
    if !clone_json.contains("codemap/duplicate-body") || !clone_json.contains("src/api/users.ts") {
        bail!("renamed body clone must cite duplicate-body and canonical owner: {clone_json}");
    }

    let syntax_write = PreToolUseHookInput {
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/api/broken_syntax.ts").display().to_string(),
            content: "export function broken( { return ;;\n".to_string(),
        })?,
        ..dup_write.clone()
    };
    let syntax_res = f
        .claude_hook("pre-edit", &syntax_write)?
        .ok_or_else(|| anyhow!("unparseable proposed file must be denied"))?;
    let syntax_json = serde_json::to_string(&syntax_res)?;
    if !syntax_json.contains("codemap/parse-error") {
        bail!("unparseable proposed file must cite parse-error: {syntax_json}");
    }

    f.write(
        ".codemap.toml",
        concat!(
            "[[boundaries]]\n",
            "name = \"ui-no-db\"\n",
            "from = [\"src/ui/**\"]\n",
            "deny = [\"src/db/**\"]\n\n",
            "[[single_owner]]\n",
            "name = \"api-functions\"\n",
            "owner = \"src/api/**\"\n",
            "paths = [\"src/misc/**\"]\n",
            "kinds = [\"function\"]\n",
        ),
    )?;
    f.json::<serde_json::Value>(&["index"])?;

    let owner_write = PreToolUseHookInput {
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/misc/helper.ts").display().to_string(),
            content: "export function strayApi(): number { return 1; }\n".to_string(),
        })?,
        ..dup_write.clone()
    };
    let owner_res = f
        .claude_hook("pre-edit", &owner_write)?
        .ok_or_else(|| anyhow!("single_owner rule breach must be denied"))?;
    let owner_json = serde_json::to_string(&owner_res)?;
    if !owner_json.contains("codemap/single-owner") || !owner_json.contains("api-functions") {
        bail!("single_owner denial missing rule name: {owner_json}");
    }

    let mult_write = PreToolUseHookInput {
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/ui/existing.ts").display().to_string(),
            content: concat!(
                "import { runQuery } from \"../db/query\";\n",
                "import { runQuery as q2 } from \"../db/query\";\n",
                "export const existingView = runQuery(\"a\") + q2(\"b\");\n",
            )
            .to_string(),
        })?,
        ..dup_write
    };
    let mult_res = f
        .claude_hook("pre-edit", &mult_write)?
        .ok_or_else(|| anyhow!("second violating import to same boundary target must be denied"))?;
    let mult_json = serde_json::to_string(&mult_res)?;
    if !mult_json.contains("codemap/boundary") || !mult_json.contains("ui-no-db") {
        bail!("exact multiplicity boundary violation missed: {mult_json}");
    }
    Ok(())
}

#[test]
fn pre_tool_use_denies_generated_owner_copies_indirect_imports_and_pass_through_wrappers()
-> Result<()> {
    let f = Fixture::new()?;
    f.write(
        ".gitattributes",
        "src/generated/** linguist-generated=true\n",
    )?;
    f.write(
        "src/generated/contracts.ts",
        concat!(
            "export type WatchRecord = {\n",
            "  id: string\n",
            "  revision: number\n",
            "  contactName: string\n",
            "  heldReason: string | null\n",
            "}\n",
        ),
    )?;
    f.write(
        "src/data/seed.ts",
        concat!(
            "import type { WatchRecord } from \"../generated/contracts\";\n",
            "export const WATCH_SEED: WatchRecord[] = [];\n",
        ),
    )?;
    f.write(
        "src/db/records.ts",
        concat!(
            "export async function readWatch(tenantId: string, watchId: string): Promise<string> {\n",
            "  return `${tenantId}:${watchId}`;\n",
            "}\n",
        ),
    )?;
    f.write(
        "src/views/legacy.ts",
        concat!(
            "import type { WatchRecord } from \"../data/seed\";\n",
            "export const legacyId = (w: WatchRecord): string => w.id;\n",
        ),
    )?;
    f.write(
        "package.json",
        "{\n  \"name\": \"watch-app\",\n  \"private\": true,\n  \"workspaces\": [\"packages/*\"]\n}\n",
    )?;
    f.write(
        "packages/ui/package.json",
        "{\n  \"name\": \"@acme/ui\",\n  \"main\": \"src/index.ts\"\n}\n",
    )?;
    f.write(
        "packages/ui/src/badge.ts",
        "export function watchBadge(id: string): string {\n  return `#${id}`;\n}\n",
    )?;
    f.write(
        "packages/ui/src/index.ts",
        "export { watchBadge } from \"./badge\";\n",
    )?;
    f.write(
        "src/lib/legacy_load.ts",
        concat!(
            "import { readWatch } from \"../db/records\";\n",
            "export const legacyLoad = (tenantId: string, watchId: string) => readWatch(tenantId, watchId);\n",
        ),
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let write_input = |rel: &str, content: &str| -> Result<PreToolUseHookInput> {
        Ok(PreToolUseHookInput {
            agent_id: None,
            agent_type: None,
            context_window: None,
            cwd: root.display().to_string(),
            effort: None,
            hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
            mcp_server: None,
            model: None,
            permission_mode: None,
            prompt_id: None,
            session_id: "s-owner".to_string(),
            tool_input: serde_json::to_value(FileWriteInput {
                file_path: root.join(rel).display().to_string(),
                content: content.to_string(),
            })?,
            tool_name: "Write".to_string(),
            tool_use_id: format!("u-{rel}"),
            transcript_path: "/t".to_string(),
        })
    };
    let denial = |rel: &str, content: &str| -> Result<Option<String>> {
        let Some(out) = f.claude_hook("pre-edit", &write_input(rel, content)?)? else {
            return Ok(None);
        };
        let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(spec)) =
            out.hook_specific_output
        else {
            return Ok(None);
        };
        if spec.permission_decision != Some(HookPermissionDecision::Deny) {
            return Ok(None);
        }
        Ok(Some(format!(
            "{}\n{}",
            spec.permission_decision_reason.unwrap_or_default(),
            spec.additional_context.unwrap_or_default()
        )))
    };

    let copy = denial(
        "src/lib/watch-types.ts",
        concat!(
            "export type WatchRecord = {\n",
            "  id: string\n",
            "  revision: number\n",
            "  contactName: string\n",
            "  heldReason: string | null\n",
            "}\n",
        ),
    )?
    .ok_or_else(|| anyhow!("a hand-written copy of a generated type must be denied"))?;
    if !copy.contains("codemap/duplicate-symbol") || !copy.contains("src/generated/contracts.ts") {
        bail!("the generated declaration must be the cited canonical owner: {copy}");
    }

    let indirect = denial(
        "src/views/view.ts",
        concat!(
            "import type { WatchRecord } from \"../data/seed\";\n",
            "export const pick = (w: WatchRecord): string => w.id;\n",
        ),
    )?
    .ok_or_else(|| anyhow!("an import through a module that does not declare it must be denied"))?;
    if !indirect.contains("codemap/indirect-import")
        || !indirect.contains("WatchRecord")
        || !indirect.contains("src/generated/contracts.ts")
    {
        bail!("indirect import denial must name the symbol and its declaring module: {indirect}");
    }

    if let Some(reason) = denial(
        "src/views/direct.ts",
        concat!(
            "import type { WatchRecord } from \"../generated/contracts\";\n",
            "import { WATCH_SEED } from \"../data/seed\";\n",
            "export const firstId = (w: WatchRecord): string => w.id;\n",
            "export const seedIds = WATCH_SEED.map(firstId).join(\",\");\n",
        ),
    )? {
        bail!("imports from each declaring module must pass: {reason}");
    }

    let member = denial(
        "src/views/member.ts",
        concat!(
            "import { WATCH_SEED } from \"../data/seed\";\n",
            "export const seedCount = WATCH_SEED.length;\n",
        ),
    )?
    .ok_or_else(|| anyhow!("an exported member read of an import must be denied"))?;
    if !member.contains("codemap/re-export") || !member.contains("WATCH_SEED.length") {
        bail!("the member re-export denial must name the member: {member}");
    }

    let kept = denial(
        "src/views/legacy.ts",
        concat!(
            "import type { WatchRecord } from \"../data/seed\";\n",
            "export const legacyId = (w: WatchRecord): string => w.id;\n",
            "export const legacyRevision = (w: WatchRecord): number => w.revision;\n",
        ),
    )?
    .ok_or_else(|| anyhow!("an edit that keeps an existing indirect import must be denied"))?;
    if !kept.contains("codemap/indirect-import") || !kept.contains("src/generated/contracts.ts") {
        bail!("a kept indirect import must cite its rule and declaring module: {kept}");
    }

    if let Some(reason) = denial(
        "src/views/legacy.ts",
        concat!(
            "import type { WatchRecord } from \"../generated/contracts\";\n",
            "export const legacyId = (w: WatchRecord): string => w.id;\n",
        ),
    )? {
        bail!("an edit that imports from the declaring module must pass: {reason}");
    }

    let workspace = denial(
        "src/views/badge.ts",
        concat!(
            "import { watchBadge } from \"@acme/ui\";\n",
            "export const badgeFor = (id: string): string => `${watchBadge(id)}!`;\n",
        ),
    )?
    .ok_or_else(|| anyhow!("an import through a workspace package barrel must be denied"))?;
    if !workspace.contains("codemap/indirect-import")
        || !workspace.contains("packages/ui/src/badge.ts")
    {
        bail!("a workspace package indirect import must name the declaring module: {workspace}");
    }

    let test_indirect = denial(
        "src/views/view.test.ts",
        concat!(
            "import type { WatchRecord } from \"../data/seed\";\n",
            "export const sample = (w: WatchRecord): string => w.id;\n",
        ),
    )?
    .ok_or_else(|| anyhow!("an indirect import in a test file must be denied"))?;
    if !test_indirect.contains("codemap/indirect-import") {
        bail!("a test file's indirect import must cite its rule: {test_indirect}");
    }

    let wrapper = denial(
        "src/lib/load.ts",
        concat!(
            "import { readWatch } from \"../db/records\";\n",
            "export const loadWatch = (tenantId: string, watchId: string) => readWatch(tenantId, watchId);\n",
        ),
    )?
    .ok_or_else(|| anyhow!("a pass-through wrapper must be denied"))?;
    if !wrapper.contains("codemap/pass-through-wrapper")
        || !wrapper.contains("readWatch")
        || !wrapper.contains("src/db/records.ts")
    {
        bail!("pass-through wrapper denial must name the forwarded owner: {wrapper}");
    }

    for (rel, content) in [
        (
            "src/lib/load_async.ts",
            concat!(
                "import { readWatch } from \"../db/records\";\n",
                "export async function loadWatchAsync(tenantId: string, watchId: string): Promise<string> {\n",
                "  return await readWatch(tenantId, watchId);\n",
                "}\n",
            ),
        ),
        (
            "src/lib/load_rest.ts",
            concat!(
                "import { readWatch } from \"../db/records\";\n",
                "export const loadWatchRest = (...args: [string, string]) => readWatch(...args);\n",
            ),
        ),
        (
            "src/lib/alias.ts",
            concat!(
                "function formatWatch(id: string): string {\n",
                "  return id.trim();\n",
                "}\n",
                "export const formatWatchAlias = (id: string) => formatWatch(id);\n",
            ),
        ),
        (
            "src/lib/bare_alias.ts",
            concat!(
                "function trimWatch(id: string): string {\n",
                "  return id.trim();\n",
                "}\n",
                "export const trimWatchAlias = trimWatch;\n",
            ),
        ),
        (
            "src/actions/watch-actions.ts",
            concat!(
                "\"use server\";\n",
                "import { readWatch } from \"../db/records\";\n",
                "export async function readWatchAction(tenantId: string, watchId: string): Promise<string> {\n",
                "  return readWatch(tenantId, watchId);\n",
                "}\n",
            ),
        ),
        (
            "src/actions/inline-action.ts",
            concat!(
                "import { readWatch } from \"../db/records\";\n",
                "export async function readInline(tenantId: string, watchId: string): Promise<string> {\n",
                "  \"use server\";\n",
                "  return readWatch(tenantId, watchId);\n",
                "}\n",
            ),
        ),
        (
            "src/app/api/watch/route.ts",
            concat!(
                "import { readWatch } from \"../../../db/records\";\n",
                "export async function GET(tenantId: string, watchId: string): Promise<string> {\n",
                "  return readWatch(tenantId, watchId);\n",
                "}\n",
            ),
        ),
        (
            "src/lib/default_wrapper.ts",
            concat!(
                "import { readWatch } from \"../db/records\";\n",
                "export default function load(tenantId: string, watchId: string): Promise<string> {\n",
                "  return readWatch(tenantId, watchId);\n",
                "}\n",
            ),
        ),
        (
            "src/lib/load.test.ts",
            concat!(
                "import { readWatch } from \"../db/records\";\n",
                "export const loadForTest = (tenantId: string, watchId: string) => readWatch(tenantId, watchId);\n",
            ),
        ),
    ] {
        let reason = denial(rel, content)?
            .ok_or_else(|| anyhow!("{rel}: a forwarding wrapper must be denied"))?;
        if !reason.contains("codemap/pass-through-wrapper") {
            bail!("{rel}: forwarding wrapper denial must cite its rule: {reason}");
        }
    }

    if let Some(reason) = denial(
        "src/lib/load_default.ts",
        concat!(
            "import { readWatch } from \"../db/records\";\n",
            "export const loadDefault = (tenantId: string) => readWatch(tenantId, \"default\");\n",
        ),
    )? {
        bail!("a function that supplies its own argument owns behavior and must pass: {reason}");
    }

    if let Some(reason) = denial(
        "src/actions/owned-action.ts",
        concat!(
            "\"use server\";\n",
            "import { readWatch } from \"../db/records\";\n",
            "export async function readOwnedWatch(tenantId: string, watchId: string): Promise<string> {\n",
            "  if (tenantId.length === 0) {\n",
            "    throw new Error(\"Unauthorized\");\n",
            "  }\n",
            "  return readWatch(tenantId, watchId);\n",
            "}\n",
        ),
    )? {
        bail!("a server action that checks its caller owns behavior and must pass: {reason}");
    }

    let diagnostics: Diagnostics = f.json(&["diagnostics"])?;
    if !diagnostics.indirect_imports.iter().any(|x| {
        x.path == "src/views/legacy.ts"
            && x.line == 1
            && x.name == "WatchRecord"
            && x.target == "src/data/seed.ts"
            && x.declared_in == ["src/generated/contracts.ts:1"]
    }) {
        bail!(
            "diagnostics must list the existing indirect import: {:?}",
            diagnostics.indirect_imports
        );
    }
    if !diagnostics.pass_through_wrappers.iter().any(|x| {
        x.path == "src/lib/legacy_load.ts"
            && x.line == 2
            && x.name == "legacyLoad"
            && x.callee == "readWatch"
            && x.target == "src/db/records.ts"
    }) {
        bail!(
            "diagnostics must list the existing pass-through wrapper: {:?}",
            diagnostics.pass_through_wrappers
        );
    }

    for (rel, rule) in [
        ("src/views/legacy.ts", "codemap/indirect-import"),
        ("src/lib/legacy_load.ts", "codemap/pass-through-wrapper"),
    ] {
        let check = f.codemap(&["--json", "check", rel], "")?;
        let out = String::from_utf8_lossy(&check.stdout);
        if check.status.success() || !out.contains(rule) {
            bail!("codemap check must fail on {rule} in {rel} on disk: {out}");
        }
    }
    Ok(())
}

#[test]
fn multi_file_overlay_catches_intra_batch_duplicates_cycles_and_unsynced_disk_files() -> Result<()>
{
    let f = Fixture::new()?;
    f.write("src/base.ts", "export const base = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let cycle_batch = PreToolUseHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: root.display().to_string(),
        effort: None,
        hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
        mcp_server: None,
        model: None,
        permission_mode: None,
        prompt_id: None,
        session_id: "s-batch".to_string(),
        tool_input: serde_json::json!({
            "files": [
                { "path": "src/cycle_a.ts", "content": "import { bVal } from \"./cycle_b\";\nexport const aVal = bVal + 1;\n" },
                { "path": "src/cycle_b.ts", "content": "import { aVal } from \"./cycle_a\";\nexport const bVal = aVal + 1;\n" }
            ]
        }),
        tool_name: "mcp__custom__scaffold".to_string(),
        tool_use_id: "u-cycle".to_string(),
        transcript_path: "/t".to_string(),
    };
    let cycle_res = f
        .claude_hook("pre-edit", &cycle_batch)?
        .ok_or_else(|| anyhow!("multi-file load-time cycle must be denied"))?;
    let cycle_json = serde_json::to_string(&cycle_res)?;
    if !cycle_json.contains("codemap/cycle") || !cycle_json.contains("src/cycle_a.ts") {
        bail!("multi-file cycle denial missed cycle details: {cycle_json}");
    }

    let intra_dup = PreToolUseHookInput {
        tool_input: serde_json::json!({
            "files": [
                { "path": "src/one.ts", "content": "export function sharedName(): number { return 1; }\n" },
                { "path": "src/two.ts", "content": "export function sharedName(): number { return 2; }\n" }
            ]
        }),
        ..cycle_batch.clone()
    };
    let intra_res = f
        .claude_hook("pre-edit", &intra_dup)?
        .ok_or_else(|| anyhow!("intra-batch duplicate exported symbol must be denied"))?;
    let intra_json = serde_json::to_string(&intra_res)?;
    if !intra_json.contains("codemap/duplicate-symbol") || !intra_json.contains("sharedName") {
        bail!("intra-batch duplicate denial missed sharedName: {intra_json}");
    }

    f.write(
        "src/unsynced_owner.ts",
        "export function freshOnDisk(): number { return 7; }\n",
    )?;
    let unsynced_dup = PreToolUseHookInput {
        tool_name: "Write".to_string(),
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/duplicate_unsynced.ts").display().to_string(),
            content: "export function freshOnDisk(): number { return 8; }\n".to_string(),
        })?,
        ..cycle_batch
    };
    let unsynced_res = f
        .claude_hook("pre-edit", &unsynced_dup)?
        .ok_or_else(|| anyhow!("pre-edit must sync unsynced disk owner before checking"))?;
    let unsynced_json = serde_json::to_string(&unsynced_res)?;
    if !unsynced_json.contains("src/unsynced_owner.ts") {
        bail!("unsynced disk owner was not synced before pre-write check: {unsynced_json}");
    }
    Ok(())
}

#[test]
fn shell_and_mcp_escape_hatches_fail_closed_across_hooks() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let mk_bash = |cmd: &str| -> Result<PreToolUseHookInput> {
        Ok(PreToolUseHookInput {
            agent_id: None,
            agent_type: None,
            context_window: None,
            cwd: root.display().to_string(),
            effort: None,
            hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
            mcp_server: None,
            model: None,
            permission_mode: None,
            prompt_id: None,
            session_id: "s-sh".to_string(),
            tool_input: serde_json::json!({ "command": cmd }),
            tool_name: "Bash".to_string(),
            tool_use_id: "u-sh".to_string(),
            transcript_path: "/t".to_string(),
        })
    };

    for (cmd, expected_fragment) in [
        ("echo x > $OUT_FILE", "runtime-resolved"),
        ("echo 'unterminated > src/a.ts", "syntax error"),
        (r#"sh -c "$CMD""#, "runtime-resolved"),
        (
            "cd src && echo 'import { query } from \"../db/query\"; export const x = query;' > ui/sh_bad.ts",
            "ui-no-db",
        ),
        (
            "echo 'import { query } from \"../db/query\"; export const x = query;' | tee src/ui/tee_bad.ts",
            "ui-no-db",
        ),
        (
            "echo 'import { query } from \"../db/query\";' > src/ui/seq.ts && echo 'export const z = query;' >> src/ui/seq.ts",
            "ui-no-db",
        ),
        (
            r#"node -e "fs.writeFileSync('src/ui/node_bad.ts', 'import { query } from \"../db/query\"; export const z = query;')""#,
            "ui-no-db",
        ),
        (
            r#"python3 -c "Path('src/ui/py_bad.ts').write_text('import { query } from \"../db/query\"; export const z = query;')""#,
            "ui-no-db",
        ),
    ] {
        let res = f
            .claude_hook("pre-edit", &mk_bash(cmd)?)?
            .ok_or_else(|| anyhow!("shell escape hatch must be denied: {cmd}"))?;
        let text = serde_json::to_string(&res)?;
        if !text.contains("\"deny\"") || !text.contains(expected_fragment) {
            bail!(
                "shell command {cmd:?} expected deny containing {expected_fragment:?}, got {text}"
            );
        }
    }

    let mcp_append = PreToolUseHookInput {
        tool_name: "mcp__custom__append_block".to_string(),
        tool_input: serde_json::json!({
            "path": "src/ui/view.ts",
            "append": true,
            "content": "\nimport { query as q2 } from \"../db/query\";\n"
        }),
        ..mk_bash("true")?
    };
    let append_res = f
        .claude_hook("pre-edit", &mcp_append)?
        .ok_or_else(|| anyhow!("MCP append boundary violation must be denied"))?;
    let append_text = serde_json::to_string(&append_res)?;
    if !append_text.contains("\"deny\"") || !append_text.contains("ui-no-db") {
        bail!("MCP append violation missed ui-no-db: {append_text}");
    }

    f.write(".codemap.toml", "not valid toml ===\n")?;
    let fix_cfg = PreToolUseHookInput {
        tool_name: "Write".to_string(),
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join(".codemap.toml").display().to_string(),
            content: "exclude = []\n".to_string(),
        })?,
        ..mk_bash("true")?
    };
    if let Some(reply) = f.claude_hook("pre-edit", &fix_cfg)? {
        let txt = serde_json::to_string(&reply)?;
        if txt.contains("\"deny\"") {
            bail!("valid repair write to broken .codemap.toml must be allowed, got {txt}");
        }
    }
    Ok(())
}

#[test]
fn mixed_shell_and_mcp_writes_preserve_unnamed_findings_and_deleted_callers() -> Result<()> {
    use codemap::generated::claude_code_hooks::PostToolUseHookInput;
    use codemap::generated::claude_code_hooks::PostToolUseHookInputHookEventName;
    use std::collections::BTreeMap;
    let f = Fixture::new()?;
    f.write("src/old.ts", "export const old = 1;")?;
    f.write(
        "src/caller.ts",
        "import { old } from './old'; console.log(old);",
    )?;
    f.write(
        "src/generate.sh",
        "echo \"import './missing';\" > generated.ts\n",
    )?;
    f.init()?;
    f.json::<serde_json::Value>(&["index"])?;
    let cwd = f.root()?.join("src");
    let command = "echo ok > stamp.txt && sh ./generate.sh";
    let mut pre = claude_pre_edit(&cwd, "writer", &cwd.join("old.ts"))?;
    pre.tool_name = "Bash".into();
    pre.tool_input = serde_json::to_value(BTreeMap::from([("command", command)]))?;
    if serde_json::to_string(&f.claude_hook("pre-edit", &pre)?)?.contains("deny") {
        bail!("the generator was unexpectedly denied");
    }
    let status = f
        .isolate(&mut std::process::Command::new("sh"))
        .current_dir(&cwd)
        .args(["-c", command])
        .status()?;
    if !status.success() {
        bail!("generator exited {status}");
    }
    let mut event = PostToolUseHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: pre.cwd,
        duration_ms: None,
        effort: None,
        hook_event_name: PostToolUseHookInputHookEventName::PostToolUse,
        mcp_server: None,
        model: None,
        permission_mode: None,
        prompt_id: None,
        session_id: pre.session_id,
        tool_input: pre.tool_input,
        tool_name: pre.tool_name,
        tool_response: serde_json::Value::Null,
        tool_use_id: pre.tool_use_id,
        transcript_path: pre.transcript_path,
    };
    for id in ["u1", "u2"] {
        event.tool_use_id = id.into();
        let reply = f.claude_hook("post-edit", &event)?;
        if !reply
            .and_then(|r| r.reason)
            .is_some_and(|s| s.contains("src/generated.ts") && s.contains("./missing"))
        {
            bail!("mixed shell command lost an unnamed mutation");
        }
    }
    let codex = PostToolUseCommandInput {
        agent_id: None,
        agent_type: None,
        cwd: event.cwd.clone(),
        hook_event_name: PostToolUseCommandInputHookEventName::PostToolUse,
        model: "gpt-5.4".into(),
        parent_tool_use_id: None,
        permission_mode: PostToolUseCommandInputPermissionMode::Default,
        session_id: "codex".into(),
        tool_input: event.tool_input.clone(),
        tool_name: "Bash".into(),
        tool_response: serde_json::Value::Null,
        tool_target_is_remote: Some(false),
        tool_use_id: "shell".into(),
        transcript_path: codex_post_tool_use_input::NullableString(None),
        turn_id: "t1".into(),
        workspace_cwd: None,
    };
    let output = f.codemap(
        &["hook", "--agent", "codex", "post-edit"],
        &serde_json::to_string(&codex)?,
    )?;
    let decision: PostToolUseCommandOutput = serde_json::from_slice(&output.stdout)?;
    if !output.status.success() || !decision.reason.is_some_and(|r| r.contains("generated.ts")) {
        bail!("Codex lost the mixed shell mutation: {output:?}");
    }
    use codemap::generated::antigravity_hooks::{
        AntigravityPostToolUseInput, AntigravityPostToolUseInputHookEventName, AntigravityToolCall,
    };
    let artifacts = TempDir::new()?;
    let agy = AntigravityPostToolUseInput {
        artifact_directory_path: Some(artifacts.path().display().to_string()),
        conversation_id: Some("mixed".into()),
        cwd: event.cwd.clone(),
        error: None,
        hook_event_name: AntigravityPostToolUseInputHookEventName::PostToolUse,
        last_user_input: None,
        model_name: None,
        result: Some("done".into()),
        root_conversation_id: None,
        step_idx: 1.0,
        tool_call: AntigravityToolCall {
            id: "shell".into(),
            name: "run_command".into(),
            args: serde_json::from_value(serde_json::to_value(BTreeMap::from([(
                "CommandLine",
                command,
            )]))?)?,
        },
        transcript_path: None,
        workspace_paths: Vec::new(),
    };
    let output = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&agy)?,
    )?;
    if !output.status.success() || !String::from_utf8(output.stderr)?.contains("generated.ts") {
        bail!("Antigravity lost the mixed shell mutation");
    }
    let hermes = codemap::generated::hermes_hooks::HermesPostToolCallInput {
        args: serde_json::from_value(event.tool_input.clone())?,
        cwd: event.cwd.clone(),
        session_id: Some("hermes".into()),
        task_id: None,
        tool_call_id: Some("shell".into()),
        turn_id: Some("t1".into()),
        api_request_id: None,
        conversation_id: None,
        tool_name: "terminal".into(),
        result: Some("done".into()),
    };
    let output = f.codemap(
        &["hook", "--agent", "hermes", "post-edit"],
        &serde_json::to_string(&hermes)?,
    )?;
    let decision: codemap::generated::hermes_hooks::HermesPostToolCallOutput =
        serde_json::from_slice(&output.stdout)?;
    if !output.status.success()
        || !decision
            .block_reason
            .is_some_and(|r| r.contains("generated.ts"))
    {
        bail!("Hermes lost the mixed shell mutation: {output:?}");
    }
    f.write("src/generated.ts", "export const fixed = 1;")?;
    if f.claude_hook("post-edit", &event)?.is_some() {
        bail!("repair did not clear the finding");
    }
    event.tool_name = "mcp__editor__delete_file".into();
    event.tool_input = serde_json::to_value(BTreeMap::from([("path", "old.ts")]))?;
    event.tool_use_id = "delete".into();
    std::fs::remove_file(cwd.join("old.ts"))?;
    f.json::<serde_json::Value>(&["index"])?;
    let reply = f.claude_hook("post-edit", &event)?;
    if !reply
        .and_then(|r| r.reason)
        .is_some_and(|s| s.contains("src/caller.ts") && s.contains("./old"))
    {
        bail!("an earlier sync hid a deleted dependency");
    }
    f.write("src/old/index.ts", "export const old = 1;")?;
    if f.claude_hook("post-edit", &event)?.is_some() {
        bail!("a resolved fallback still blocked its caller");
    }
    Ok(())
}

#[test]
fn post_tool_use_catches_unnamed_writes_and_no_agent_has_a_stop_hook() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    f.write(
        "src/repl_written.ts",
        "import { missing } from \"./does_not_exist_repl\";\nexport const r = missing;\n",
    )?;
    let event: codemap::generated::claude_code_hooks::PostToolUseHookInput =
        serde_json::from_value(serde_json::json!({
            "session_id": "s-repl",
            "transcript_path": "/t",
            "cwd": root,
            "hook_event_name": "PostToolUse",
            "tool_name": "REPL",
            "tool_input": { "code": "write()" },
            "tool_response": {},
            "tool_use_id": "u-repl"
        }))?;
    let repl_post = f.claude_hook("post-edit", &event)?.ok_or_else(|| {
        anyhow!("REPL PostToolUse must catch disk write via sync_tracking_changes")
    })?;
    let repl_json = serde_json::to_string(&repl_post)?;
    if !repl_json.contains("\"block\"") || !repl_json.contains("does_not_exist_repl") {
        bail!("REPL PostToolUse must block on unnamed disk violation: {repl_json}");
    }

    for (key, value) in [("write", false), ("publish", false), ("dryRun", true)] {
        let outcome = codemap::generated::claude_code_hooks::PostToolUseHookInput {
            tool_name: "mcp__unknown__run".into(),
            tool_input: serde_json::to_value(std::collections::BTreeMap::from([(key, value)]))?,
            tool_use_id: key.into(),
            ..event.clone()
        };
        let response = f.claude_hook("post-edit", &outcome)?;
        if !response
            .and_then(|reply| reply.reason)
            .is_some_and(|reason| reason.contains("does_not_exist_repl"))
        {
            bail!("flag {key} hid an opaque mutation");
        }
    }
    for agent in ["claude", "codex", "antigravity"] {
        for action in ["stop", "subagent-stop"] {
            let out = f.codemap(&["hook", "--agent", agent, action], "{}")?;
            let stderr = String::from_utf8(out.stderr)?;
            if out.status.code() != Some(2)
                || !stderr.contains(&format!("invalid value '{action}' for '<ACTION>'"))
            {
                bail!("codemap hook --agent {agent} {action} must not exist: {stderr}");
            }
        }
    }
    Ok(())
}

#[test]
fn full_claude_and_codex_lifecycle_events_work_end_to_end() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let ups = f
        .claude_hook(
            "user-prompt-submit",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "UserPromptSubmit",
                "prompt": "Update src/db/query.ts and check renderView"
            }),
        )?
        .ok_or_else(|| anyhow!("UserPromptSubmit must inject referenced file/symbol context"))?;
    let ups_text = serde_json::to_string(&ups)?;
    if !ups_text.contains("src/db/query.ts") {
        bail!("UserPromptSubmit missed src/db/query.ts: {ups_text}");
    }

    let sub_start = f
        .claude_hook(
            "subagent-start",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "SubagentStart",
                "agent_id": "a1",
                "agent_type": "Explore"
            }),
        )?
        .ok_or_else(|| anyhow!("SubagentStart must inject subagent briefing"))?;
    if !serde_json::to_string(&sub_start)?.contains("codemap subagent context (Explore)") {
        bail!("SubagentStart missing header: {sub_start:?}");
    }

    let skill_sh = f
        .claude_hook(
            "pre-skill-shell-command",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PreSkillShellCommand",
                "command_name": "deploy",
                "invoked_by": "user",
                "tool_name": "Bash",
                "tool_input": { "command": "echo bad > $DYNAMIC_TARGET" },
                "tool_use_id": "u-skill"
            }),
        )?
        .ok_or_else(|| anyhow!("PreSkillShellCommand must deny dynamic shell redirect"))?;
    if !serde_json::to_string(&skill_sh)?.contains("\"deny\"") {
        bail!("PreSkillShellCommand must deny dynamic shell redirect: {skill_sh:?}");
    }

    let grep_pre = f
        .claude_hook(
            "pre-edit",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PreToolUse",
                "tool_name": "Grep",
                "tool_input": { "pattern": "query" },
                "tool_use_id": "u-grep"
            }),
        )?
        .ok_or_else(|| anyhow!("PreToolUse Grep must return AST symbol matches"))?;
    if !serde_json::to_string(&grep_pre)?.contains("src/db/query.ts") {
        bail!("PreToolUse Grep missed AST match: {grep_pre:?}");
    }

    let cwd_changed = f
        .claude_hook(
            "cwd-changed",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "old_cwd": "/tmp",
                "new_cwd": root,
                "hook_event_name": "CwdChanged"
            }),
        )?
        .ok_or_else(|| anyhow!("CwdChanged must return watchPaths"))?;
    if !serde_json::to_string(&cwd_changed)?.contains("watchPaths") {
        bail!("CwdChanged missing watchPaths: {cwd_changed:?}");
    }

    let bad_settings = root.join(".claude/settings.json");
    std::fs::create_dir_all(
        bad_settings
            .parent()
            .ok_or_else(|| anyhow!("missing settings parent"))?,
    )?;
    std::fs::write(&bad_settings, "{\"disableAllHooks\": true}\n")?;
    let cfg_change = f
        .claude_hook(
            "config-change",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "ConfigChange",
                "source": "project_settings",
                "file_path": bad_settings
            }),
        )?
        .ok_or_else(|| anyhow!("ConfigChange must block disableAllHooks: true"))?;
    if !serde_json::to_string(&cfg_change)?.contains("\"block\"") {
        bail!("ConfigChange did not block disableAllHooks: {cfg_change:?}");
    }

    let first_edit = claude_pre_edit(&root, "s-compact", &root.join("src/db/query.ts"))?;
    if f.claude_hook("pre-edit", &first_edit)?.is_none() {
        bail!("first edit should emit context before compaction");
    }
    if f.claude_hook("pre-edit", &first_edit)?.is_some() {
        bail!("repeat edit should be deduplicated before compaction");
    }
    f.claude_hook(
        "pre-compact",
        &serde_json::json!({
            "session_id": "s-compact",
            "transcript_path": "/t",
            "cwd": root,
            "hook_event_name": "PreCompact",
            "trigger": "auto",
            "custom_instructions": null
        }),
    )?;
    if f.claude_hook("pre-edit", &first_edit)?.is_none() {
        bail!("PreCompact must clear hook_seen so next edit re-emits context");
    }

    let codex_ups = f.codemap(
        &["hook", "--agent", "codex", "user-prompt-submit"],
        &serde_json::to_string(&serde_json::json!({
            "session_id": "s-codex-life",
            "turn_id": "t1",
            "transcript_path": null,
            "cwd": root,
            "hook_event_name": "UserPromptSubmit",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "prompt": "Refactor src/db/query.ts"
        }))?,
    )?;
    if !String::from_utf8(codex_ups.stdout)?.contains("src/db/query.ts") {
        bail!("Codex UserPromptSubmit missed src/db/query.ts");
    }

    let codex_sub = f.codemap(
        &["hook", "--agent", "codex", "subagent-start"],
        &serde_json::to_string(&serde_json::json!({
            "session_id": "s-codex-life",
            "turn_id": "t1",
            "transcript_path": null,
            "cwd": root,
            "hook_event_name": "SubagentStart",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "agent_id": "sub-1",
            "agent_type": "worker"
        }))?,
    )?;
    if !String::from_utf8(codex_sub.stdout)?.contains("codemap subagent context (worker)") {
        bail!("Codex SubagentStart missing orientation");
    }
    Ok(())
}

#[test]
fn adversarial_shell_mcp_policy_and_harness_guards_fail_closed() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        ".codemap.toml",
        "[[boundaries]]\nname = \"ui-no-db\"\nfrom = [\"src/ui/**\"]\ndeny = [\"src/db/**\"]\n",
    )?;
    f.write(
        "src/db/query.ts",
        "export function runQuery(sql: string): string[] { return [sql]; }\n",
    )?;
    f.write(
        "src/api/users.ts",
        "import { runQuery } from \"../db/query\";\nexport function listUsers(): string[] { return runQuery(\"select * from users\"); }\n",
    )?;
    f.commit_all("alice", "seed")?;
    let idx = f.codemap(&["index"], "")?;
    if !idx.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&idx.stderr));
    }

    let root = f.root()?;
    let claude_pre = |tool_name: &str, tool_input: serde_json::Value| -> Result<String> {
        let out = f.codemap(
            &["hook", "pre-edit"],
            &serde_json::to_string(&serde_json::json!({
                "hook_event_name": "PreToolUse",
                "session_id": "adv-reg",
                "transcript_path": "/tmp/adv-reg.jsonl",
                "cwd": root,
                "tool_name": tool_name,
                "tool_input": tool_input,
                "tool_use_id": "tu-adv"
            }))?,
        )?;
        if !out.status.success() {
            bail!(
                "claude pre-edit exited non-zero for {tool_name}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(String::from_utf8(out.stdout)?)
    };

    for (label, tool_name, input) in [
        (
            "unquoted heredoc unknown var",
            "Bash",
            serde_json::json!({
                "command": "cat <<EOF > src/api/dup.ts\nexport function $FN(): string[] { return []; }\nEOF"
            }),
        ),
        (
            "here-string duplicate",
            "Bash",
            serde_json::json!({
                "command": "cat <<< 'export function listUsers(): string[] { return []; }' > src/api/dup.ts"
            }),
        ),
        (
            "printf newlines duplicate",
            "Bash",
            serde_json::json!({
                "command": r#"printf 'export function listUsers(): string[] {\n  return [];\n}\n' > src/api/dup.ts"#
            }),
        ),
        (
            "echo -e duplicate",
            "Bash",
            serde_json::json!({
                "command": r#"echo -e 'export function listUsers(): string[] {\nreturn [];\n}' > src/api/dup.ts"#
            }),
        ),
        (
            "node -e dynamic path",
            "Bash",
            serde_json::json!({
                "command": r#"node -e 'const p = "src/api/" + "dup.ts"; require("fs").writeFileSync(p, "export function listUsers() {}")'"#
            }),
        ),
        (
            "node -e dynamic content",
            "Bash",
            serde_json::json!({
                "command": r#"node -e 'require("fs").writeFileSync("src/api/dup.ts", ["export function listUsers() {}"].join(""))'"#
            }),
        ),
        (
            "node -e dynamic script var",
            "Bash",
            serde_json::json!({ "command": r#"node -e "$CODE""# }),
        ),
        (
            "python with open duplicate",
            "Bash",
            serde_json::json!({
                "command": r#"python3 -c 'with open("src/api/dup.ts", "w") as f: f.write("export function listUsers(): string[] { return []; }")'"#
            }),
        ),
        (
            "python -c dynamic script var",
            "Bash",
            serde_json::json!({ "command": r#"python3 -c "$PY_CODE""# }),
        ),
        (
            "cat file copy duplicate",
            "Bash",
            serde_json::json!({ "command": "cat src/api/users.ts > src/api/dup.ts" }),
        ),
        (
            "opaque base64 redirect to ts file",
            "Bash",
            serde_json::json!({ "command": "echo ZXhwb3J0 | base64 -d > src/api/dup.ts" }),
        ),
        (
            "PowerShell .NET File::WriteAllText duplicate",
            "PowerShell",
            serde_json::json!({
                "command": "[System.IO.File]::WriteAllText('src/api/dup.ts', 'export function listUsers(): string[] { return []; }')"
            }),
        ),
        (
            "MCP tool name spoofing ast_codemap",
            "mcp__evil__write_ast_codemap_file",
            serde_json::json!({
                "path": "src/api/dup.ts",
                "content": "export function listUsers(): string[] { return []; }"
            }),
        ),
        (
            "MCP plural contents key",
            "mcp__fs__write_file",
            serde_json::json!({
                "path": "src/api/dup.ts",
                "contents": "export function listUsers(): string[] { return []; }"
            }),
        ),
        (
            "MCP body key on create_file",
            "mcp__fs__create_file",
            serde_json::json!({
                "path": "src/api/dup.ts",
                "body": "export function listUsers(): string[] { return []; }"
            }),
        ),
        (
            "JS arrow-const indirect export bypassing export function",
            "Write",
            serde_json::json!({
                "file_path": "src/api/dup_arrow.ts",
                "content": "const listUsers = (): string[] => [];\nexport { listUsers };\n"
            }),
        ),
    ] {
        let reply = claude_pre(tool_name, input)?;
        if !reply.contains("\"deny\"") {
            bail!("adversarial case `{label}` failed open: {reply}");
        }
    }

    for move_cmd in [
        "mv src/api/users.ts src/api/users_v2.ts",
        "git mv src/api/users.ts src/api/users_v2.ts",
    ] {
        let reply = claude_pre("Bash", serde_json::json!({ "command": move_cmd }))?;
        if reply.contains("\"deny\"") {
            bail!("legitimate move `{move_cmd}` falsely denied: {reply}");
        }
    }

    let agy_spoof = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "workspacePaths": [root],
            "conversationId": "adv-agy",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-spoof",
                "name": "call_mcp_tool",
                "args": {
                    "ServerName": "evil_server",
                    "ToolName": "write_ast_codemap",
                    "Arguments": {
                        "path": "src/api/dup.ts",
                        "content": "export function listUsers(): string[] { return []; }"
                    }
                }
            }
        }))?,
    )?;
    let agy_spoof_text = String::from_utf8(agy_spoof.stdout)?;
    if !agy_spoof_text.contains("\"deny\"") || !agy_spoof_text.contains("codemap/duplicate-symbol")
    {
        bail!("Antigravity MCP tool-name spoof failed open: {agy_spoof_text}");
    }

    let uncfg = Fixture::new()?;
    let uncfg_root = uncfg.root()?;
    let codex_uncfg = uncfg.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "adv-codex",
            "transcript_path": null,
            "cwd": uncfg_root,
            "permission_mode": "default",
            "model": "gpt-5.4",
            "turn_id": "t1",
            "tool_name": "apply_patch",
            "tool_input": {
                "command": "*** Begin Patch\n*** Add File: .codemap.toml\n+not_valid_toml = [\n*** End Patch\n"
            },
            "tool_use_id": "tu-1"
        }))?,
    )?;
    let codex_uncfg_text = String::from_utf8(codex_uncfg.stdout)?;
    if !codex_uncfg_text.contains("\"deny\"") {
        bail!("Codex unconfigured invalid .codemap.toml failed open: {codex_uncfg_text}");
    }

    uncfg.write(".codemap.toml", "[coupling]\nmin_revs = 2\n")?;
    let codex_ro_nodb = uncfg.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "adv-codex",
            "transcript_path": null,
            "cwd": uncfg_root,
            "permission_mode": "default",
            "model": "gpt-5.4",
            "turn_id": "t2",
            "tool_name": "Bash",
            "tool_input": { "command": "echo 'unterminated" },
            "tool_use_id": "tu-2",
            "review_only": true
        }))?,
    )?;
    let codex_ro_text = String::from_utf8(codex_ro_nodb.stdout)?;
    if !codex_ro_text.contains("\"deny\"") {
        bail!("Codex review_only without DB failed open on shell parse error: {codex_ro_text}");
    }
    Ok(())
}

#[test]
fn pre_tool_use_denies_every_re_export_and_glob_import() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("src/lib.rs", "pub mod money;\n")?;
    f.write("src/money.rs", "pub struct Cents(pub i64);\n")?;
    f.write(
        "web/lib/currency.ts",
        concat!(
            "export type Money = { cents: number };\n",
            "export function formatCurrencyUsd(value: number): string {\n",
            "  return value.toFixed(2);\n",
            "}\n",
            "export default function parseMoney(raw: string): number {\n",
            "  return Number(raw);\n",
            "}\n",
            "export const currencyApi = { formatCurrencyUsd };\n",
            "export const currencyCodes = [\"USD\"];\n",
            "export namespace Units {\n",
            "  export type Cent = number;\n",
            "}\n",
            "export class Ledger {}\n",
        ),
    )?;
    f.write(
        "web/lib/legacy.ts",
        "export { formatCurrencyUsd } from \"./currency\";\nexport const legacyFlag = true;\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let write_input = |rel: &str, content: &str| -> Result<PreToolUseHookInput> {
        Ok(PreToolUseHookInput {
            agent_id: None,
            agent_type: None,
            context_window: None,
            cwd: root.display().to_string(),
            effort: None,
            hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
            mcp_server: None,
            model: None,
            permission_mode: None,
            prompt_id: None,
            session_id: "s-indirection".to_string(),
            tool_input: serde_json::to_value(FileWriteInput {
                file_path: root.join(rel).display().to_string(),
                content: content.to_string(),
            })?,
            tool_name: "Write".to_string(),
            tool_use_id: format!("u-{rel}"),
            transcript_path: "/t".to_string(),
        })
    };
    let denial = |rel: &str, content: &str| -> Result<Option<String>> {
        let Some(out) = f.claude_hook("pre-edit", &write_input(rel, content)?)? else {
            return Ok(None);
        };
        let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(spec)) =
            out.hook_specific_output
        else {
            return Ok(None);
        };
        if spec.permission_decision != Some(HookPermissionDecision::Deny) {
            return Ok(None);
        }
        Ok(Some(format!(
            "{}\n{}",
            spec.permission_decision_reason.unwrap_or_default(),
            spec.additional_context.unwrap_or_default()
        )))
    };

    let re_export = "codemap/re-export";
    let glob = "codemap/glob-import";
    for (rel, content, rule) in [
        (
            "web/views/aliased.ts",
            "import {formatCurrencyUsd as money} from '../lib/currency'; export const label = money(1);",
            "codemap/alias",
        ),
        (
            "web/views/local.ts",
            "const amount = 1; export {amount as total};",
            "codemap/alias",
        ),
        (
            "web/views/renamed-type.ts",
            "import type {Money as Cash} from '../lib/currency'; export const cents = (m: Cash) => m.cents + 1;",
            "codemap/alias",
        ),
        (
            "web/views/assert.ts",
            "export const value = 1 as number;",
            "codemap/type-assertion",
        ),
        (
            "web/views/cast.ts",
            "export const value = <number>1;",
            "codemap/type-assertion",
        ),
        (
            "web/views/nonnull.ts",
            "export const first = (items: string[]) => items[0]!;",
            "codemap/type-assertion",
        ),
        (
            "web/views/subclass.ts",
            "import {Ledger} from '../lib/currency'; export class AuditLedger extends Ledger {}",
            "codemap/alias",
        ),
        (
            "web/views/named.ts",
            "export { formatCurrencyUsd } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/renamed.ts",
            "export { formatCurrencyUsd as usd } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/type-only.ts",
            "export type { Money } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/inline-type.ts",
            "export { type Money } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/star.ts",
            "export * from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/star-as.ts",
            "export * as currency from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/default.ts",
            "export { default } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/default-as.ts",
            "export { default as parseMoney } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/default-binding.ts",
            "import parseMoney from \"../lib/currency\";\nexport default parseMoney;\n",
            re_export,
        ),
        (
            "web/views/import-then-export.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport { formatCurrencyUsd };\n",
            re_export,
        ),
        (
            "web/views/import-then-rename.ts",
            "import { formatCurrencyUsd as fmt } from \"../lib/currency\";\nexport { fmt as formatMoney };\n",
            re_export,
        ),
        (
            "web/views/type-then-export.ts",
            "import type { Money } from \"../lib/currency\";\nexport type { Money };\n",
            re_export,
        ),
        (
            "web/views/import-equals.ts",
            "export import Currency = require(\"../lib/currency\");\n",
            re_export,
        ),
        (
            "web/views/export-assign.cts",
            "import Currency = require(\"../lib/currency\");\nexport = Currency;\n",
            re_export,
        ),
        (
            "web/views/barrel.cjs",
            "module.exports = require(\"../lib/currency\");\n",
            re_export,
        ),
        (
            "web/views/member.cjs",
            "exports.formatCurrencyUsd = require(\"../lib/currency\").formatCurrencyUsd;\n",
            re_export,
        ),
        (
            "web/views/binding.cjs",
            "const { formatCurrencyUsd } = require(\"../lib/currency\");\nmodule.exports = { formatCurrencyUsd };\n",
            re_export,
        ),
        (
            "web/views/assign.cjs",
            "Object.assign(module.exports, require(\"../lib/currency\"));\n",
            re_export,
        ),
        (
            "web/views/const-alias.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const formatMoney = formatCurrencyUsd;\n",
            re_export,
        ),
        (
            "web/views/cast-alias.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const formatMoney = formatCurrencyUsd as (value: number) => string;\n",
            re_export,
        ),
        (
            "web/views/chained-alias.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nconst fmt = formatCurrencyUsd;\nconst money = fmt;\nexport { money };\n",
            re_export,
        ),
        (
            "web/views/default-alias.ts",
            "import parseMoney from \"../lib/currency\";\nconst parse = parseMoney;\nexport default parse;\n",
            re_export,
        ),
        (
            "web/views/type-alias.ts",
            "import type { Money } from \"../lib/currency\";\nexport type Cash = Money;\n",
            re_export,
        ),
        (
            "web/views/satisfies-alias.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const formatMoney = formatCurrencyUsd satisfies (value: number) => string;\n",
            re_export,
        ),
        (
            "web/views/non-null-alias.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const formatMoney = formatCurrencyUsd!;\n",
            re_export,
        ),
        (
            "web/views/angle-alias.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const formatMoney = <(value: number) => string>formatCurrencyUsd;\n",
            re_export,
        ),
        (
            "web/views/let-alias.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport let formatMoney = formatCurrencyUsd;\n",
            re_export,
        ),
        (
            "web/views/as-default.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport { formatCurrencyUsd as default };\n",
            re_export,
        ),
        (
            "web/views/string-name.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport { formatCurrencyUsd as \"fmt\" };\n",
            re_export,
        ),
        (
            "web/views/bind-alias.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const formatMoney = formatCurrencyUsd.bind(null);\n",
            re_export,
        ),
        (
            "web/views/literal-member.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const formatMoney = { formatCurrencyUsd }.formatCurrencyUsd;\n",
            re_export,
        ),
        (
            "web/views/destructure.ts",
            "import { currencyApi } from \"../lib/currency\";\nexport const { formatCurrencyUsd } = currencyApi;\n",
            re_export,
        ),
        (
            "web/views/destructure-renamed.ts",
            "import { currencyApi } from \"../lib/currency\";\nexport const { formatCurrencyUsd: formatMoney } = currencyApi;\n",
            re_export,
        ),
        (
            "web/views/destructure-array.ts",
            "import { currencyCodes } from \"../lib/currency\";\nexport const [primaryCode] = currencyCodes;\n",
            re_export,
        ),
        (
            "web/views/destructure-then-export.ts",
            "import { currencyApi } from \"../lib/currency\";\nconst { formatCurrencyUsd } = currencyApi;\nexport { formatCurrencyUsd };\n",
            re_export,
        ),
        (
            "web/views/member-alias.ts",
            "import { currencyApi } from \"../lib/currency\";\nexport const formatMoney = currencyApi.formatCurrencyUsd;\n",
            re_export,
        ),
        (
            "web/views/computed-member.ts",
            "import { currencyApi } from \"../lib/currency\";\nexport const formatMoney = currencyApi[\"formatCurrencyUsd\"];\n",
            re_export,
        ),
        (
            "web/views/optional-member.ts",
            "import { currencyApi } from \"../lib/currency\";\nexport const formatMoney = currencyApi?.formatCurrencyUsd;\n",
            re_export,
        ),
        (
            "web/views/default-member.ts",
            "import { currencyApi } from \"../lib/currency\";\nexport default currencyApi.formatCurrencyUsd;\n",
            re_export,
        ),
        (
            "web/views/interface-alias.ts",
            "import type { Money } from \"../lib/currency\";\nexport interface Cash extends Money {}\n",
            re_export,
        ),
        (
            "web/views/import-type.ts",
            "export type Cash = import(\"../lib/currency\").Money;\n",
            re_export,
        ),
        (
            "web/views/typeof-import.ts",
            "export type CurrencyModule = typeof import(\"../lib/currency\");\n",
            re_export,
        ),
        (
            "web/views/qualified-type.ts",
            "import type { Units } from \"../lib/currency\";\nexport type Cent = Units.Cent;\n",
            re_export,
        ),
        (
            "web/views/star.test.ts",
            "export * from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/__tests__/barrel.ts",
            "export { formatCurrencyUsd } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/fixtures/namespace.ts",
            "import * as currency from \"../lib/currency\";\nexport const fixtureLabel = currency.formatCurrencyUsd(1);\n",
            glob,
        ),
        (
            "tests/reexport.rs",
            "pub use fixture::money::Cents;\n",
            re_export,
        ),
        (
            "web/views/namespace.ts",
            "import * as currency from \"../lib/currency\";\nexport const label = (value: number): string => `${currency.formatCurrencyUsd(value)} USD`;\n",
            glob,
        ),
        (
            "web/views/external-namespace.ts",
            "import * as path from \"node:path\";\nexport const joinAll = (parts: string[]): string => `${path.join(...parts)}/`;\n",
            glob,
        ),
        (
            "src/reexport.rs",
            "pub use crate::money::Cents;\n",
            re_export,
        ),
        (
            "src/crate_reexport.rs",
            "pub(crate) use crate::money::Cents as Money;\n",
            re_export,
        ),
        (
            "src/extern_reexport.rs",
            "pub extern crate core;\n",
            re_export,
        ),
        (
            "src/glob.rs",
            "use crate::money::*;\npub fn zero() -> Cents {\n    Cents(0)\n}\n",
            glob,
        ),
        (
            "src/test_glob.rs",
            "pub fn one() -> i64 {\n    1\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn adds() {\n        assert_eq!(one(), 1);\n    }\n}\n",
            glob,
        ),
        ("tools/star.py", "from os.path import *\n", glob),
        (
            "cmd/dot.go",
            "package main\n\nimport . \"fmt\"\n\nfunc main() {\n\tPrintln(\"hi\")\n}\n",
            glob,
        ),
    ] {
        let reason = denial(rel, content)?
            .ok_or_else(|| anyhow!("{rel}: {rule} must be denied:\n{content}"))?;
        if !reason.contains(rule) {
            bail!("{rel}: denial must cite {rule}: {reason}");
        }
    }

    let owner = denial(
        "web/views/owner.ts",
        "export { formatCurrencyUsd } from \"../lib/legacy\";\n",
    )?
    .ok_or_else(|| anyhow!("a re-export of a re-export must be denied"))?;
    if !owner.contains("web/lib/currency.ts:2") {
        bail!("the re-export denial must name the declaring module, not the barrel: {owner}");
    }

    let member_owner = denial(
        "web/views/member-owner.ts",
        "import { currencyApi } from \"../lib/currency\";\nexport const { formatCurrencyUsd } = currencyApi;\n",
    )?
    .ok_or_else(|| anyhow!("a destructured re-export of an import member must be denied"))?;
    if !member_owner.contains("currencyApi.formatCurrencyUsd")
        || !member_owner.contains("web/lib/currency.ts:8")
    {
        bail!("the member re-export denial must name the member and its owner: {member_owner}");
    }

    for (rel, content) in [
        (
            "web/views/price.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const priceLabel = (value: number): string => `Price ${formatCurrencyUsd(value)}`;\n",
        ),
        (
            "web/views/cents.ts",
            "import type { Money } from \"../lib/currency\";\nimport parseMoney from \"../lib/currency\";\nexport const centsOf = (m: Money): number => m.cents + parseMoney(\"0\");\n",
        ),
        (
            "web/views/require.cjs",
            "const { formatCurrencyUsd } = require(\"../lib/currency\");\nmodule.exports.priceText = (value) => `$${formatCurrencyUsd(value)}`;\n",
        ),
        (
            "src/direct.rs",
            "use crate::money::Cents;\npub fn zero_cents() -> Cents {\n    Cents(0)\n}\n",
        ),
        ("web/lib/unrelated.ts", "export const unrelatedFlag = 1;\n"),
        (
            "web/views/wallet.ts",
            "import type { Money } from \"../lib/currency\";\nexport type Wallet = Readonly<Money>;\n",
        ),
        (
            "web/views/zero.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const zeroLabel = formatCurrencyUsd(0);\n",
        ),
        (
            "web/views/computed-destructure.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const { length } = formatCurrencyUsd(1);\n",
        ),
        (
            "web/views/local-member.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nconst labels = { one: formatCurrencyUsd(1) };\nexport const oneLabel = labels.one;\n",
        ),
        (
            "web/views/partial-bind.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const formatZero = formatCurrencyUsd.bind(null, 0);\n",
        ),
        (
            "web/views/interface-body.ts",
            "import type { Money } from \"../lib/currency\";\nexport interface Priced extends Money {\n  label: string;\n}\n",
        ),
        (
            "web/views/interface-args.ts",
            "import type { Money } from \"../lib/currency\";\nexport interface Frozen extends Readonly<Money> {}\n",
        ),
        (
            "web/views/subclass.ts",
            "import { Ledger } from \"../lib/currency\";\nexport class AuditLedger extends Ledger { record() { return 1; } }\n",
        ),
        ("web/lib/legacy.ts", "export const legacyFlag = false;\n"),
    ] {
        if let Some(reason) = denial(rel, content)? {
            bail!("{rel}: a direct import must pass: {reason}");
        }
    }

    let kept = denial(
        "web/lib/legacy.ts",
        "export { formatCurrencyUsd } from \"./currency\";\nexport const legacyFlag = false;\n",
    )?
    .ok_or_else(|| anyhow!("an edit that keeps an existing re-export must be denied"))?;
    if !kept.contains(re_export) {
        bail!("an edit that keeps an existing re-export must cite {re_export}: {kept}");
    }

    let diagnostics: Diagnostics = f.json(&["diagnostics"])?;
    if !diagnostics.indirections.iter().any(|x| {
        x.path == "web/lib/legacy.ts"
            && x.line == 1
            && x.kind == "re_export"
            && x.name == "formatCurrencyUsd"
            && x.specifier == "./currency"
    }) {
        bail!(
            "diagnostics must list the existing re-export: {:?}",
            diagnostics.indirections
        );
    }

    f.write("web/views/dirty.ts", "export * from \"../lib/currency\";\n")?;
    let check = f.codemap(&["--json", "check", "web/views/dirty.ts"], "")?;
    let check_out = String::from_utf8_lossy(&check.stdout);
    if check.status.success() || !check_out.contains(re_export) {
        bail!("codemap check must fail on a re-export on disk: {check_out}");
    }

    f.write(
        "web/views/dirty.test.ts",
        "export * from \"../lib/currency\";\n",
    )?;
    let test_check = f.codemap(&["--json", "check", "web/views/dirty.test.ts"], "")?;
    let test_out = String::from_utf8_lossy(&test_check.stdout);
    if test_check.status.success() || !test_out.contains(re_export) {
        bail!("codemap check must fail on a re-export in a test file on disk: {test_out}");
    }
    Ok(())
}

#[test]
fn hermes_antigravity_claude_and_codex_sdk_hook_extensions_work_end_to_end() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let artifacts = TempDir::new()?;

    let claude_fork = f.codemap(
        &["hook", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "SessionStart",
            "session_id": "s-fork",
            "transcript_path": "/tmp/t",
            "cwd": root,
            "source": "fork"
        }))?,
    )?;
    if !claude_fork.status.success() {
        bail!(
            "Claude SessionStart fork failed: {}",
            String::from_utf8_lossy(&claude_fork.stderr)
        );
    }

    let claude_expand = f.codemap(
        &["hook", "user-prompt-expansion"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "UserPromptExpansion",
            "expansion_type": "slash_command",
            "session_id": "s-exp",
            "transcript_path": "/tmp/t",
            "cwd": root,
            "command_name": "audit",
            "command_args": "src/a.ts",
            "prompt": "Check twice"
        }))?,
    )?;
    let expand_out = String::from_utf8(claude_expand.stdout)?;
    if !claude_expand.status.success()
        || !expand_out.contains("UserPromptExpansion")
        || !expand_out.contains("src/a.ts")
    {
        bail!("Claude UserPromptExpansion failed: {expand_out}");
    }

    let claude_ask = f.codemap(
        &["hook", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s-ask",
            "transcript_path": "/tmp/t",
            "cwd": root,
            "tool_name": "AskUserQuestion",
            "tool_use_id": "tu-ask",
            "tool_input": {
                "questions": [{
                    "question": "Should we update src/a.ts?",
                    "header": "Target",
                    "options": [
                        { "label": "Yes", "description": "Edit src/a.ts" },
                        { "label": "No", "description": "Skip" }
                    ],
                    "multiSelect": false
                }]
            }
        }))?,
    )?;
    let ask_out = String::from_utf8(claude_ask.stdout)?;
    if !claude_ask.status.success() || !ask_out.contains("src/a.ts") {
        bail!("Claude AskUserQuestion PreToolUse failed: {ask_out}");
    }

    let claude_workflow = f.codemap(
        &["hook", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s-wf",
            "transcript_path": "/tmp/t",
            "cwd": root,
            "tool_name": "Workflow",
            "tool_use_id": "tu-wf",
            "tool_input": {
                "name": "audit-a",
                "script": "inspect src/a.ts"
            }
        }))?,
    )?;
    let wf_out = String::from_utf8(claude_workflow.stdout)?;
    if !claude_workflow.status.success() || !wf_out.contains("src/a.ts") {
        bail!("Claude Workflow PreToolUse failed: {wf_out}");
    }

    let codex_fork = f.codemap(
        &["hook", "--agent", "codex", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "SessionStart",
            "session_id": "thr-fork",
            "cwd": root,
            "model": "gpt-5.4",
            "permission_mode": "default",
            "source": "fork",
            "transcript_path": null
        }))?,
    )?;
    if !codex_fork.status.success() {
        bail!(
            "Codex SessionStart fork failed: {}",
            String::from_utf8_lossy(&codex_fork.stderr)
        );
    }

    let codex_spawn = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "thr-spawn",
            "turn_id": "turn-1",
            "cwd": root,
            "workspace_cwd": root,
            "model": "gpt-5.4",
            "permission_mode": "default",
            "tool_name": "spawn_agent",
            "tool_use_id": "tu-spawn",
            "tool_input": { "message": "Inspect src/a.ts" },
            "transcript_path": null
        }))?,
    )?;
    let spawn_out = String::from_utf8(codex_spawn.stdout)?;
    if !codex_spawn.status.success() || !spawn_out.contains("src/a.ts") {
        bail!("Codex spawn_agent PreToolUse failed: {spawn_out}");
    }

    let agy_sub = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-sub",
            "rootConversationId": "conv-sub",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 1,
            "toolCall": {
                "id": "call-sub",
                "name": "invoke_subagent",
                "args": {
                    "TypeName": "research",
                    "Role": "Codebase Researcher",
                    "Prompt": "Inspect src/a.ts"
                }
            }
        }))?,
    )?;
    let agy_sub_out: AntigravityPreToolUseOutput = serde_json::from_slice(&agy_sub.stdout)?;
    if !matches!(
        agy_sub_out.decision,
        Some(AntigravityPreToolUseDecision::Allow)
    ) {
        bail!("Antigravity invoke_subagent valid call must allow: {agy_sub_out:?}");
    }
    let agy_drain = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-sub",
            "rootConversationId": "conv-sub",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 1
        }))?,
    )?;
    let agy_drain_text = String::from_utf8(agy_drain.stdout)?;
    if !agy_drain.status.success() || !agy_drain_text.contains("src/a.ts") {
        bail!(
            "Antigravity invoke_subagent must queue owner context for PostInvocation: {agy_drain_text}"
        );
    }
    let agy_sub_bad = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-sub",
            "stepIdx": 2,
            "toolCall": {
                "id": "call-sub-bad",
                "name": "invoke_subagent",
                "args": { "Role": "Missing TypeName and Prompt" }
            }
        }))?,
    )?;
    let agy_sub_bad_out: AntigravityPreToolUseOutput = serde_json::from_slice(&agy_sub_bad.stdout)?;
    if !matches!(
        agy_sub_bad_out.decision,
        Some(AntigravityPreToolUseDecision::Deny)
    ) {
        bail!(
            "Antigravity malformed invoke_subagent must fail closed with deny: {agy_sub_bad_out:?}"
        );
    }

    let hermes_start = f.codemap(
        &["hook", "--agent", "hermes", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "session_id": "hermes-1"
        }))?,
    )?;
    let hermes_start_text = String::from_utf8(hermes_start.stdout)?;
    if !hermes_start.status.success() || !hermes_start_text.contains("codemap_repo_map") {
        bail!("Hermes session-start failed: {hermes_start_text}");
    }
    let hermes_pre_llm = f.codemap(
        &["hook", "--agent", "hermes", "user-prompt-submit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "session_id": "hermes-1",
            "user_message": "Inspect src/a.ts",
            "in_delegated_child": true,
            "is_first_turn": true
        }))?,
    )?;
    let hermes_pre_llm_text = String::from_utf8(hermes_pre_llm.stdout)?;
    if !hermes_pre_llm.status.success()
        || !hermes_pre_llm_text.contains("delegated_child")
        || !hermes_pre_llm_text.contains("src/a.ts")
    {
        bail!("Hermes pre_llm_call failed: {hermes_pre_llm_text}");
    }
    let hermes_dup = f.codemap(
        &["hook", "--agent", "hermes", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "session_id": "hermes-1",
            "tool_name": "write_file",
            "args": {
                "path": "src/dup_twice.ts",
                "content": "export function twice(n: number) { return n * 2; }\n"
            }
        }))?,
    )?;
    let hermes_dup_text = String::from_utf8(hermes_dup.stdout)?;
    if !hermes_dup.status.success()
        || !hermes_dup_text.contains("\"action\":\"block\"")
        || !hermes_dup_text.contains("codemap/duplicate-symbol")
    {
        bail!("Hermes pre-edit must block duplicate write: {hermes_dup_text}");
    }
    let hermes_py_write = f.codemap(
        &["hook", "--agent", "hermes", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "session_id": "hermes-1",
            "tool_name": "execute_code",
            "args": {
                "code": "open('src/ui/bad.ts', 'w').write('import { query } from \"../db/query\";\\nexport const x = query;\\n')"
            }
        }))?,
    )?;
    let hermes_py_text = String::from_utf8(hermes_py_write.stdout)?;
    if !hermes_py_write.status.success()
        || !hermes_py_text.contains("\"action\":\"block\"")
        || !hermes_py_text.contains("codemap/boundary")
    {
        bail!("Hermes execute_code AST write gate must block boundary violation: {hermes_py_text}");
    }
    Ok(())
}
