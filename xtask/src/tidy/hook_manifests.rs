use anyhow::{Context, Result, bail};
use codemap::generated::{
    antigravity_hooks_manifest::AntigravityHooksManifest,
    claude_plugin_hooks::{
        ClaudePluginHooksManifest, ClaudePluginHooksManifestHooksValueItemHooksItem,
        ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure,
    },
    codex_plugin_hooks::{CodexPluginHooksManifest, HookFailurePolicy, HookHandlerConfig},
};
use codemap::hooks::{Action, HookAgent};
use codemap::mcp::{HookEvaluateArgs, HookPayloadInput};

use crate::repo_root;

fn verify_hook_input(
    host: HookAgent,
    event: &str,
    input: &serde_json::Map<String, serde_json::Value>,
    schema: &serde_json::Value,
) -> Result<()> {
    let args: HookEvaluateArgs = serde_json::from_value(serde_json::Value::Object(input.clone()))?;
    let action = match event {
        "UserPromptSubmit" => Action::UserPromptSubmit,
        "SubagentStart" => Action::SubagentStart,
        "PreToolUse" => Action::PreEdit,
        "PreSkillShellCommand" => Action::PreSkillShellCommand,
        "PostToolUse" => Action::PostEdit,
        "PostToolUseFailure" => Action::PostToolUseFailure,
        "PostToolBatch" => Action::PostToolBatch,
        "PreCompact" => Action::PreCompact,
        "PostCompact" => Action::PostCompact,
        "CwdChanged" => Action::CwdChanged,
        _ => bail!("unexpected MCP hook event: {event}"),
    };
    if args.agent != host || args.action != action || !args.extra.is_empty() {
        bail!("{host:?} {event}: unexpected MCP routing or extra arguments");
    }
    if schema
        .pointer("/properties/hook_event_name/const")
        .and_then(serde_json::Value::as_str)
        != Some(event)
    {
        bail!("{host:?} {event}: wrong host schema");
    }
    let Some(HookPayloadInput::Object(payload)) = args.payload else {
        bail!("{host:?} {event}: expected a structured hook payload");
    };
    let required = schema
        .get("required")
        .and_then(serde_json::Value::as_array)
        .context("missing required hook fields")?;
    for field in required {
        let key = field.as_str().context("invalid required hook field")?;
        let placeholder = format!("${{{key}}}");
        if payload.get(key).and_then(serde_json::Value::as_str) != Some(placeholder.as_str()) {
            bail!("{host:?} {event}: expected payload.{key} to forward {placeholder}");
        }
    }
    let properties = schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .context("missing hook input properties")?;
    for (key, value) in &payload {
        if !properties.contains_key(key) || value != &format!("${{{key}}}") {
            bail!("{host:?} {event}: unknown or misrouted payload field {key}");
        }
    }
    Ok(())
}

#[test]
fn hook_manifests_cover_mcp_tools_and_codex_limits() -> Result<()> {
    let root = repo_root()?;
    let claude: ClaudePluginHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        root.join("claude/ast-codemap/hooks/hooks.json"),
    )?)?;
    let claude_schema: serde_json::Value = serde_json::from_slice(&std::fs::read(
        root.join("schemas/claude-code-hooks.schema.json"),
    )?)?;
    for event in [
        "ConfigChange",
        "Stop",
        "SubagentStop",
        "UserPromptExpansion",
    ] {
        if claude.hooks.contains_key(event) {
            bail!("Claude plugin must not own {event}");
        }
    }
    if !matches!(claude.hooks.get("PostToolBatch").map(Vec::as_slice), Some([group]) if group.matcher.is_none() && group.hooks.len() == 1)
    {
        bail!("Claude must reconcile each tool batch once");
    }
    for (event, groups) in &claude.hooks {
        for group in groups {
            for entry in &group.hooks {
                let (on_failure, is_async) = match entry {
                    ClaudePluginHooksManifestHooksValueItemHooksItem::Command {
                        command,
                        args,
                        async_,
                        async_rewake,
                        on_failure,
                        ..
                    } => {
                        let expected = match event.as_str() {
                            "PreToolUse" => "pre-edit",
                            "PreSkillShellCommand" => "pre-skill-shell-command",
                            "PostToolUse" => "post-edit",
                            "PostToolUseFailure" => "post-tool-use-failure",
                            "PostToolBatch" => "post-tool-batch",
                            "UserPromptSubmit" => "user-prompt-submit",
                            "PreCompact" => "pre-compact",
                            "PostCompact" => "post-compact",
                            "SessionStart" if *async_ == Some(true) => "history",
                            "SessionStart" => "session-start",
                            "DirectoryAdded" => "directory-added",
                            "FileChanged" => "file-changed",
                            "SessionEnd" => "session-end",
                            other => bail!("unexpected Claude command hook: {other}"),
                        };
                        if command != "${CLAUDE_PLUGIN_ROOT}/scripts/codemap"
                            || args != &["hook", expected]
                        {
                            bail!(
                                "Claude {event} must use the plugin launcher with action {expected}"
                            );
                        }
                        (
                            *on_failure,
                            *async_ == Some(true) || *async_rewake == Some(true),
                        )
                    }
                    ClaudePluginHooksManifestHooksValueItemHooksItem::McpTool {
                        server,
                        tool,
                        input,
                        on_failure,
                        ..
                    } => {
                        if !matches!(event.as_str(), "SubagentStart" | "CwdChanged")
                            || server != "plugin:ast-codemap:ast-codemap"
                            || tool != "hook_evaluate"
                        {
                            bail!("unexpected Claude mcp_tool target on {event}: {server}/{tool}");
                        }
                        let schema = claude_schema
                            .get("definitions")
                            .and_then(|definitions| definitions.get(format!("{event}HookInput")))
                            .with_context(|| format!("missing Claude {event} schema"))?;
                        verify_hook_input(HookAgent::Claude, event, input, schema)?;
                        (*on_failure, false)
                    }
                    other => bail!("unexpected Claude hook handler on {event}: {other:?}"),
                };
                let expects_block = matches!(event.as_str(), "PreToolUse" | "PreSkillShellCommand");
                if expects_block {
                    if on_failure
                        != Some(ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure::Block)
                    {
                        bail!("Claude {event} must set onFailure: block: {group:?}");
                    }
                } else if on_failure
                    == Some(ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure::Block)
                {
                    bail!("Claude {event} must not set onFailure: block: {group:?}");
                }
                if is_async
                    && (on_failure.is_some()
                        || !matches!(event.as_str(), "FileChanged" | "SessionStart"))
                {
                    bail!(
                        "only Claude history and file refresh may be asynchronous, without onFailure: {group:?}"
                    );
                }
            }
        }
    }

    for event in [
        "PreToolUse",
        "PreSkillShellCommand",
        "PostToolUse",
        "PostToolUseFailure",
    ] {
        let groups = claude
            .hooks
            .get(event)
            .with_context(|| format!("missing Claude {event}"))?;
        let mut tools = std::collections::BTreeSet::new();
        let mut mcp = false;
        for group in groups {
            if group.hooks.len() != 1 {
                bail!("expected one Claude {event} handler per route");
            }
            let matcher = group.matcher.as_deref().context("missing tool matcher")?;
            if matcher == "^mcp__(?!plugin_ast-codemap_ast-codemap__).*$" {
                if mcp {
                    bail!("duplicate Claude {event} MCP routing");
                }
                mcp = true;
            } else {
                for tool in matcher.split(['|', ',']).map(str::trim) {
                    if !tools.insert(tool) {
                        bail!("duplicate Claude {event} route for {tool}");
                    }
                }
            }
        }
        let mut expected = std::collections::BTreeSet::from(["Bash", "PowerShell"]);
        if event != "PreSkillShellCommand" {
            expected.extend(["Edit", "Write", "NotebookEdit", "Monitor"]);
        }
        if matches!(event, "PostToolUse" | "PostToolUseFailure") {
            expected.insert("REPL");
        }
        if tools != expected || mcp != (event != "PreSkillShellCommand") {
            bail!("Claude {event} must cover only structural write surfaces: {tools:?}, MCP={mcp}");
        }
    }

    let codex: CodexPluginHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        root.join("codex/ast-codemap/hooks/hooks.json"),
    )?)?;
    let codex_pre_matchers: Vec<&str> = codex
        .hooks
        .pre_tool_use
        .iter()
        .filter_map(|group| group.matcher.as_deref())
        .collect();
    for want in ["apply_patch", "Bash", "spawn_agent", "^mcp__.*$"] {
        if !codex_pre_matchers.contains(&want) {
            bail!("Codex pre-edit must match {want}: {codex_pre_matchers:?}");
        }
    }
    for (event, name, groups) in [
        (
            "UserPromptSubmit",
            "user-prompt-submit",
            &codex.hooks.user_prompt_submit,
        ),
        (
            "SubagentStart",
            "subagent-start",
            &codex.hooks.subagent_start,
        ),
        ("PreCompact", "pre-compact", &codex.hooks.pre_compact),
        ("PostCompact", "post-compact", &codex.hooks.post_compact),
    ] {
        if groups.is_empty() {
            bail!("Codex {event} must be configured");
        }
        for group in groups {
            for entry in &group.hooks {
                if event != "SubagentStart" {
                    let HookHandlerConfig::Command {
                        command, async_, ..
                    } = entry
                    else {
                        bail!("Codex {event} must preserve optional agent_id via native input");
                    };
                    if *async_
                        || command
                            != &format!(
                                "\"$PLUGIN_ROOT/scripts/codemap\" hook --agent codex {name}"
                            )
                    {
                        bail!("Codex {event} must dispatch synchronously to {name}");
                    }
                    continue;
                }
                let HookHandlerConfig::McpTool {
                    server,
                    tool,
                    input,
                    ..
                } = entry
                else {
                    bail!("Codex {event} must use mcp_tool handler: {entry:?}");
                };
                if server != "ast-codemap" || tool != "hook_evaluate" {
                    bail!("unexpected Codex mcp_tool target on {event}: {server}/{tool}");
                }
                let schema: serde_json::Value = serde_json::from_slice(&std::fs::read(
                    root.join(format!("schemas/codex-{name}-input.schema.json")),
                )?)?;
                verify_hook_input(HookAgent::Codex, event, input, &schema)?;
            }
        }
    }
    let codex_post_matchers: Vec<&str> = codex
        .hooks
        .post_tool_use
        .iter()
        .filter_map(|group| group.matcher.as_deref())
        .collect();
    for want in ["apply_patch", "Bash", "^mcp__.*$"] {
        if !codex_post_matchers.contains(&want) {
            bail!("Codex post-edit must match {want}: {codex_post_matchers:?}");
        }
    }
    for (event, groups) in [
        ("PreToolUse", &codex.hooks.pre_tool_use),
        ("PostToolUse", &codex.hooks.post_tool_use),
    ] {
        if groups.is_empty() {
            bail!("Codex {event} must be configured");
        }
        for group in groups {
            for entry in &group.hooks {
                let HookHandlerConfig::Command {
                    on_failure, async_, ..
                } = entry
                else {
                    bail!("Codex {event} must use command handlers");
                };
                if *async_ || *on_failure != Some(HookFailurePolicy::Block) {
                    bail!("Codex {event} must be synchronous with onFailure: block: {group:?}");
                }
            }
        }
    }
    for (event, groups) in [
        ("SessionStart", &codex.hooks.session_start),
        ("UserPromptSubmit", &codex.hooks.user_prompt_submit),
        ("SubagentStart", &codex.hooks.subagent_start),
        ("PreCompact", &codex.hooks.pre_compact),
        ("PostCompact", &codex.hooks.post_compact),
        ("SessionEnd", &codex.hooks.session_end),
    ] {
        for group in groups {
            for entry in &group.hooks {
                if let HookHandlerConfig::Command { on_failure, .. } = entry
                    && *on_failure == Some(HookFailurePolicy::Block)
                {
                    bail!("Codex {event} must not set onFailure: block: {group:?}");
                }
            }
        }
    }
    let timeouts: Vec<u64> = codex
        .hooks
        .session_end
        .iter()
        .flat_map(|group| &group.hooks)
        .filter_map(|entry| match entry {
            HookHandlerConfig::Command { timeout, .. } => *timeout,
            _ => None,
        })
        .collect();
    if timeouts.is_empty() || timeouts.iter().any(|t| *t > 3) {
        bail!("Codex caps SessionEnd at 3 s: {timeouts:?}");
    }

    let antigravity: AntigravityHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        root.join("antigravity/ast-codemap/hooks.json"),
    )?)?;
    let has_session_start = antigravity
        .0
        .values()
        .any(|spec| !spec.session_start.is_empty());
    let has_pre_invocation = antigravity
        .0
        .values()
        .any(|spec| !spec.pre_invocation.is_empty());
    let has_post_invocation = antigravity
        .0
        .values()
        .any(|spec| !spec.post_invocation.is_empty());
    if !has_session_start || !has_pre_invocation || !has_post_invocation {
        bail!(
            "Antigravity hooks.json must declare SessionStart, PreInvocation, and PostInvocation: {antigravity:?}"
        );
    }
    let antigravity_pre: Vec<&str> = antigravity
        .0
        .values()
        .flat_map(|spec| &spec.pre_tool_use)
        .filter(|group| group.hooks.iter().any(|h| h.command.ends_with(" pre-edit")))
        .map(|group| group.matcher.as_str())
        .collect();
    let antigravity_post: Vec<&str> = antigravity
        .0
        .values()
        .flat_map(|spec| &spec.post_tool_use)
        .filter(|group| {
            group
                .hooks
                .iter()
                .any(|h| h.command.ends_with(" post-edit"))
        })
        .map(|group| group.matcher.as_str())
        .collect();
    for want in [
        "edit_file",
        "write_file",
        "run_command",
        "call_mcp_tool",
        "^mcp_.*$",
    ] {
        if !antigravity_pre.contains(&want) {
            bail!("Antigravity pre-edit must match {want}: {antigravity_pre:?}");
        }
        if !antigravity_post.contains(&want) {
            bail!("Antigravity post-edit must match {want}: {antigravity_post:?}");
        }
    }
    Ok(())
}
