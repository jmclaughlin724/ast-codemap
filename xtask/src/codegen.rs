use std::{io::ErrorKind, path::PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use codemap::generated::{
    antigravity_hooks_manifest::{AntigravityCommandHook, AntigravityHooksManifest},
    claude_plugin_hooks::{
        ClaudePluginHooksManifest, ClaudePluginHooksManifestHooksValueItemHooksItem,
        ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure,
    },
    codex_plugin_hooks::{
        CodexPluginHooksManifest, HookFailurePolicy, HookHandlerConfig, MatcherGroup,
    },
};

use crate::repo_root;

struct Generated {
    path: PathBuf,
    text: String,
}

#[test]
fn docs_reference_is_current() -> Result<()> {
    let root = repo_root()?;
    let dir = root.join("docs/_generated");
    let mut expected: Vec<Generated> = Vec::new();
    let render_md_table = |headers: &[&str], rows: &[Vec<String>]| -> String {
        let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count().max(3)).collect();
        for row in rows {
            for (idx, cell) in row.iter().enumerate() {
                if let Some(w) = widths.get_mut(idx) {
                    *w = (*w).max(cell.chars().count());
                }
            }
        }
        let mut out = String::new();
        out.push('|');
        for (idx, header) in headers.iter().enumerate() {
            let w = widths.get(idx).copied().unwrap_or(3);
            let pad = w.saturating_sub(header.chars().count());
            out.push(' ');
            out.push_str(header);
            for _ in 0..pad {
                out.push(' ');
            }
            out.push_str(" |");
        }
        out.push('\n');
        out.push('|');
        for w in &widths {
            out.push(' ');
            for _ in 0..*w {
                out.push('-');
            }
            out.push_str(" |");
        }
        out.push('\n');
        for row in rows {
            out.push('|');
            for (idx, cell) in row.iter().enumerate() {
                let w = widths.get(idx).copied().unwrap_or(3);
                let pad = w.saturating_sub(cell.chars().count());
                out.push(' ');
                out.push_str(cell);
                for _ in 0..pad {
                    out.push(' ');
                }
                out.push_str(" |");
            }
            out.push('\n');
        }
        out
    };
    let root = repo_root()?;
    let mut hook_rows: Vec<Vec<String>> = Vec::new();
    let format_invocation = |command: &str, args: &[String]| -> String {
        if args.is_empty() {
            format!("`{}`", command.replace('|', "\\|"))
        } else {
            let joined = format!("{command} {}", args.join(" "));
            format!("`{}`", joined.replace('|', "\\|"))
        }
    };
    let format_notes = |is_async: bool,
                        has_windows: bool,
                        blocks_on_failure: bool,
                        timeout_label: Option<String>|
     -> String {
        let mut notes: Vec<String> = Vec::new();
        if is_async {
            notes.push("async".to_string());
        }
        if has_windows {
            notes.push("has `commandWindows`".to_string());
        }
        if blocks_on_failure {
            notes.push("`onFailure: block`".to_string());
        }
        if let Some(timeout) = timeout_label {
            notes.push(format!("`timeout: {timeout}`"));
        }
        if notes.is_empty() {
            "—".to_string()
        } else {
            notes.join(", ")
        }
    };

    let claude_manifest: ClaudePluginHooksManifest = serde_json::from_str(
        &std::fs::read_to_string(root.join("claude/ast-codemap/hooks/hooks.json"))?,
    )?;
    let mut claude_events: Vec<_> = claude_manifest.hooks.iter().collect();
    claude_events.sort_by_key(|(event, _)| *event);
    for (event, groups) in claude_events {
        for group in groups {
            let matcher = group.matcher.as_deref().map_or_else(
                || "—".to_string(),
                |m| format!("`{}`", m.replace('|', "\\|")),
            );
            for entry in &group.hooks {
                match entry {
                    ClaudePluginHooksManifestHooksValueItemHooksItem::Command {
                        command,
                        args,
                        async_,
                        on_failure,
                        timeout,
                        ..
                    } => {
                        hook_rows.push(vec![
                            "Claude Code".to_string(),
                            format!("`{event}`"),
                            matcher.clone(),
                            format_invocation(command, args),
                            format_notes(
                                *async_ == Some(true),
                                false,
                                *on_failure
                                    == Some(
                                        ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure::Block,
                                    ),
                                timeout.map(|t| format!("{t}s")),
                            ),
                        ]);
                    }
                    ClaudePluginHooksManifestHooksValueItemHooksItem::McpTool {
                        server,
                        tool,
                        input,
                        on_failure,
                        timeout,
                        ..
                    } => {
                        let action = input
                            .get("action")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("unknown");
                        hook_rows.push(vec![
                            "Claude Code".to_string(),
                            format!("`{event}`"),
                            matcher.clone(),
                            format!("`mcp_tool {server}/{tool} ({action})`"),
                            format_notes(
                                false,
                                false,
                                *on_failure
                                    == Some(
                                        ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure::Block,
                                    ),
                                timeout.map(|t| format!("{t}s")),
                            ),
                        ]);
                    }
                    _ => {}
                }
            }
        }
    }

    let codex_manifest: CodexPluginHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        root.join("codex/ast-codemap/hooks/hooks.json"),
    )?)?;
    let codex_events: [(&str, &[MatcherGroup]); 8] = [
        ("PostCompact", &codex_manifest.hooks.post_compact),
        ("PostToolUse", &codex_manifest.hooks.post_tool_use),
        ("PreCompact", &codex_manifest.hooks.pre_compact),
        ("PreToolUse", &codex_manifest.hooks.pre_tool_use),
        ("SessionEnd", &codex_manifest.hooks.session_end),
        ("SessionStart", &codex_manifest.hooks.session_start),
        ("SubagentStart", &codex_manifest.hooks.subagent_start),
        ("UserPromptSubmit", &codex_manifest.hooks.user_prompt_submit),
    ];
    for (event, groups) in codex_events {
        for group in groups {
            let matcher = group.matcher.as_deref().map_or_else(
                || "—".to_string(),
                |m| format!("`{}`", m.replace('|', "\\|")),
            );
            for entry in &group.hooks {
                match entry {
                    HookHandlerConfig::Command {
                        command,
                        command_windows,
                        async_,
                        on_failure,
                        timeout,
                        ..
                    } => {
                        hook_rows.push(vec![
                            "OpenAI Codex".to_string(),
                            format!("`{event}`"),
                            matcher.clone(),
                            format_invocation(command, &[]),
                            format_notes(
                                *async_,
                                command_windows.is_some(),
                                *on_failure == Some(HookFailurePolicy::Block),
                                timeout.map(|t| format!("{t}s")),
                            ),
                        ]);
                    }
                    HookHandlerConfig::McpTool {
                        server,
                        tool,
                        input,
                        on_failure,
                        timeout,
                        ..
                    } => {
                        let action = input
                            .get("action")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("unknown");
                        hook_rows.push(vec![
                            "OpenAI Codex".to_string(),
                            format!("`{event}`"),
                            matcher.clone(),
                            format!("`mcp_tool {server}/{tool} ({action})`"),
                            format_notes(
                                false,
                                false,
                                *on_failure == Some(HookFailurePolicy::Block),
                                timeout.map(|t| format!("{t}s")),
                            ),
                        ]);
                    }
                    HookHandlerConfig::Prompt | HookHandlerConfig::Agent => {}
                }
            }
        }
    }

    let agy_manifest: AntigravityHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        root.join("antigravity/ast-codemap/hooks.json"),
    )?)?;
    let mut agy_entries: Vec<_> = agy_manifest.0.iter().collect();
    agy_entries.sort_by_key(|(name, _)| *name);
    let push_agy_direct =
        |rows: &mut Vec<Vec<String>>, event: &str, hooks: &[AntigravityCommandHook]| {
            for entry in hooks {
                rows.push(vec![
                    "Google Antigravity".to_string(),
                    format!("`{event}`"),
                    "—".to_string(),
                    format_invocation(&entry.command, &[]),
                    format_notes(false, false, false, entry.timeout.map(|t| format!("{t}s"))),
                ]);
            }
        };
    for (_, spec) in agy_entries {
        for group in &spec.pre_tool_use {
            let m = format!("`{}`", group.matcher.replace('|', "\\|"));
            for entry in &group.hooks {
                hook_rows.push(vec![
                    "Google Antigravity".to_string(),
                    "`PreToolUse`".to_string(),
                    m.clone(),
                    format_invocation(&entry.command, &[]),
                    format_notes(false, false, false, entry.timeout.map(|t| format!("{t}s"))),
                ]);
            }
        }
        for group in &spec.post_tool_use {
            let m = format!("`{}`", group.matcher.replace('|', "\\|"));
            for entry in &group.hooks {
                hook_rows.push(vec![
                    "Google Antigravity".to_string(),
                    "`PostToolUse`".to_string(),
                    m.clone(),
                    format_invocation(&entry.command, &[]),
                    format_notes(false, false, false, entry.timeout.map(|t| format!("{t}s"))),
                ]);
            }
        }
        push_agy_direct(&mut hook_rows, "PreInvocation", &spec.pre_invocation);
        push_agy_direct(&mut hook_rows, "PostInvocation", &spec.post_invocation);
        push_agy_direct(&mut hook_rows, "SessionStart", &spec.session_start);
    }

    let hermes_manifest_raw = std::fs::read_to_string(root.join("hermes/ast-codemap/plugin.yaml"))?;
    let mut section = "";
    for raw_line in hermes_manifest_raw.lines() {
        let trimmed = raw_line.trim();
        if trimmed == "provides_hooks:" {
            section = "hooks";
            continue;
        }
        if trimmed == "provides_middleware:" {
            section = "middleware";
            continue;
        }
        if !raw_line.starts_with(' ') && !trimmed.is_empty() {
            section = "";
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            if section == "hooks" {
                let (matcher, invocation, notes) = match item {
                    "pre_tool_call" => (
                        "`write_file\\|patch\\|terminal\\|execute_code\\|search_files\\|delegate_task\\|mcp__*`",
                        "`./scripts/codemap hook --agent hermes pre-edit`",
                        "fail-closed `block` + divert",
                    ),
                    "transform_tool_result" => (
                        "`write_file\\|patch\\|terminal\\|execute_code\\|mcp__*`",
                        "`./scripts/codemap hook --agent hermes post-edit`",
                        "appends diagnostics + emits event",
                    ),
                    "pre_llm_call" => (
                        "—",
                        "`./scripts/codemap hook --agent hermes user-prompt-submit`",
                        "prompt + delegated-child context",
                    ),
                    "post_compaction" => (
                        "—",
                        "`./scripts/codemap hook --agent hermes post-compact`",
                        "clears `hook_seen`",
                    ),
                    "on_session_start" => (
                        "—",
                        "`./scripts/codemap hook --agent hermes session-start`",
                        "refreshes index briefing",
                    ),
                    "on_session_end" | "on_session_reset" => (
                        "—",
                        "`./scripts/codemap hook --agent hermes session-end`",
                        "clears `hook_seen`",
                    ),
                    _ => ("—", "`hermes/ast-codemap/__init__.py`", "native hook"),
                };
                hook_rows.push(vec![
                    "Nous Hermes Agent".to_string(),
                    format!("`{item}`"),
                    matcher.to_string(),
                    invocation.to_string(),
                    notes.to_string(),
                ]);
            } else if section == "middleware" {
                hook_rows.push(vec![
                    "Nous Hermes Agent".to_string(),
                    format!("`middleware:{item}`"),
                    "—".to_string(),
                    "`hermes/ast-codemap/__init__.py`".to_string(),
                    "native `PluginMiddleware`".to_string(),
                ]);
            }
        }
    }
    expected.push(Generated {
        path: dir.join("_hooks_matrix.md"),
        text: render_md_table(
            &["Agent", "Event", "Matcher", "Invocation", "Notes"],
            &hook_rows,
        ),
    });
    let kinds = |load_time: bool| {
        <codemap::store::ImportKind as strum::IntoEnumIterator>::iter()
            .filter(|kind| kind.is_load_time() == load_time)
            .map(|kind| format!("`{kind}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    expected.push(Generated {
        path: dir.join("_edge-kinds.md"),
        text: format!(
            "An edge's `kind` is one of these. Load-time kinds, which can form an import cycle: {}. Other kinds, which cannot: {}.\n",
            kinds(true),
            kinds(false)
        ),
    });
    let update = std::env::var_os("CODEMAP_UPDATE_DOCS").is_some();
    let mut stale = Vec::new();
    for g in &expected {
        let on_disk = match std::fs::read_to_string(&g.path) {
            Ok(text) => Some(text),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => return Err(err).with_context(|| format!("reading {}", g.path.display())),
        };
        if on_disk.as_deref() != Some(g.text.as_str()) {
            if update {
                if let Some(parent) = g.path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&g.path, &g.text)?;
            } else {
                stale.push(g.path.display().to_string());
            }
        }
    }
    if !stale.is_empty() {
        bail!("stale docs reference files (rerun with CODEMAP_UPDATE_DOCS=1): {stale:?}");
    }
    Ok(())
}

fn check_portable_schema_value(value: &serde_json::Value, path: &str, issues: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::Array(types)) = map.get("type") {
                issues.push(format!("{path}: nullable/multi-type array {types:?}"));
            }
            if let Some(serde_json::Value::String(fmt)) = map.get("format")
                && matches!(
                    fmt.as_str(),
                    "uint"
                        | "uint8"
                        | "uint16"
                        | "uint32"
                        | "uint64"
                        | "int"
                        | "int32"
                        | "int64"
                        | "double"
                        | "float"
                )
            {
                issues.push(format!("{path}: non-standard JSON Schema format {fmt:?}"));
            }
            for (k, v) in map {
                check_portable_schema_value(v, &format!("{path}.{k}"), issues);
            }
        }
        serde_json::Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                check_portable_schema_value(item, &format!("{path}[{idx}]"), issues);
            }
        }
        _ => {}
    }
}

#[test]
fn mcp_tool_schemas_have_no_nullable_type_arrays_or_nonstandard_formats() -> Result<()> {
    let mut issues = Vec::new();
    for tool in codemap::mcp::CodeMap::list_tools() {
        let name = tool.name.as_ref();
        check_portable_schema_value(
            &serde_json::Value::Object(tool.input_schema.as_ref().clone()),
            &format!("{name}.inputSchema"),
            &mut issues,
        );
        if let Some(output) = &tool.output_schema {
            check_portable_schema_value(
                &serde_json::Value::Object(output.as_ref().clone()),
                &format!("{name}.outputSchema"),
                &mut issues,
            );
        }
    }
    let root = repo_root()?;
    for rel in [
        "docs/_generated/config.schema.json",
        "schemas/reports/visual-widgets.schema.json",
    ] {
        let val: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.join(rel))?)?;
        check_portable_schema_value(&val, rel, &mut issues);
    }
    if !issues.is_empty() {
        bail!(
            "non-portable JSON Schema constructs:\n{}",
            issues.join("\n")
        );
    }
    Ok(())
}

#[test]
fn diagnostics_schema_fields_are_documented() -> Result<()> {
    let root = repo_root()?;
    let schema: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(
        root.join("docs/_generated/tools/diagnostics.output.schema.json"),
    )?)?;
    let props = schema
        .as_object()
        .and_then(|o| o.get("properties"))
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| anyhow!("diagnostics.output.schema.json missing properties"))?;
    let desc = std::fs::read_to_string(root.join("docs/_generated/tools/_diagnostics.md"))?;
    let missing: Vec<&str> = props
        .keys()
        .map(String::as_str)
        .filter(|key| !matches!(*key, "path_prefix" | "truncated"))
        .filter(|key| !desc.contains(key))
        .collect();
    if !missing.is_empty() {
        bail!("_diagnostics.md omits Diagnostics output fields: {missing:?}");
    }
    Ok(())
}
