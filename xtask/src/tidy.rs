use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, anyhow, bail};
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
use serde::Deserialize;

use crate::repo_root;

fn crate_version(root: &Path) -> Result<String> {
    #[derive(Deserialize)]
    struct RootPkg {
        version: String,
    }
    #[derive(Deserialize)]
    struct RootManifest {
        package: RootPkg,
    }
    let manifest: RootManifest =
        toml::from_str(&std::fs::read_to_string(root.join("Cargo.toml"))?)?;
    Ok(manifest.package.version)
}

fn git_live_files(root: &Path, args: &[&str]) -> Result<std::collections::BTreeSet<String>> {
    let listed = Command::new("git").args(args).current_dir(root).output()?;
    if !listed.status.success() {
        bail!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&listed.stderr)
        );
    }
    let deleted_out = Command::new("git")
        .args(["ls-files", "-d", "-z"])
        .current_dir(root)
        .output()?;
    if !deleted_out.status.success() {
        bail!(
            "git ls-files -d -z failed: {}",
            String::from_utf8_lossy(&deleted_out.stderr)
        );
    }
    let deleted: std::collections::BTreeSet<String> = String::from_utf8(deleted_out.stdout)?
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect();
    Ok(String::from_utf8(listed.stdout)?
        .split('\0')
        .filter(|path| !path.is_empty() && !deleted.contains(*path))
        .map(str::to_string)
        .collect())
}

fn verify_hook_input(
    host: HookAgent,
    event: &str,
    input: &serde_json::Map<String, serde_json::Value>,
    schema: &serde_json::Value,
) -> Result<()> {
    let args: HookEvaluateArgs = serde_json::from_value(serde_json::Value::Object(input.clone()))?;
    let action = match event {
        "UserPromptSubmit" => Action::UserPromptSubmit,
        "UserPromptExpansion" => Action::UserPromptExpansion,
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
    if payload.len() != required.len() {
        bail!("{host:?} {event}: unexpected payload fields");
    }
    Ok(())
}

#[test]
fn collapsed_or_redirected_hook_fields_are_rejected() -> Result<()> {
    let root = repo_root()?;
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(
        root.join("claude/ast-codemap/hooks/hooks.json"),
    )?)?;
    let schemas: serde_json::Value = serde_json::from_slice(&std::fs::read(
        root.join("schemas/claude-code-hooks.schema.json"),
    )?)?;
    let schema = schemas
        .pointer("/definitions/PreToolUseHookInput")
        .context("missing PreToolUse contract")?;
    let original = manifest
        .pointer("/hooks/PreToolUse/0/hooks/0/input")
        .and_then(serde_json::Value::as_object)
        .context("missing PreToolUse MCP input")?;
    verify_hook_input(HookAgent::Claude, "PreToolUse", original, schema)?;
    for replacement in [None, Some("${tool_name}"), Some("")] {
        let mut input = original.clone();
        let payload = input
            .get_mut("payload")
            .and_then(serde_json::Value::as_object_mut)
            .context("missing payload")?;
        payload.remove("tool_input");
        if let Some(value) = replacement {
            payload.insert("tool_input".into(), value.into());
        }
        if verify_hook_input(HookAgent::Claude, "PreToolUse", &input, schema).is_ok() {
            bail!("accepted a broken PreToolUse tool_input mapping");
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
    let claude_block_events = [
        "PreToolUse",
        "PreSkillShellCommand",
        "PostToolUse",
        "PostToolUseFailure",
        "ConfigChange",
    ];
    if !claude.hooks.contains_key("UserPromptExpansion") {
        bail!("Claude hooks.json must register UserPromptExpansion");
    }
    for (event, groups) in &claude.hooks {
        for group in groups {
            for entry in &group.hooks {
                let (on_failure, is_async) = match entry {
                    ClaudePluginHooksManifestHooksValueItemHooksItem::Command {
                        async_,
                        async_rewake,
                        on_failure,
                        ..
                    } => (
                        *on_failure,
                        *async_ == Some(true) || *async_rewake == Some(true),
                    ),
                    ClaudePluginHooksManifestHooksValueItemHooksItem::McpTool {
                        server,
                        tool,
                        input,
                        on_failure,
                        ..
                    } => {
                        if server != "plugin:ast-codemap:ast-codemap" || tool != "hook_evaluate" {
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
                let expects_block = claude_block_events.contains(&event.as_str());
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
                if is_async && on_failure.is_some() {
                    bail!("Claude async hook {event} must not set onFailure: {group:?}");
                }
            }
        }
    }

    let claude_pre_matchers: Vec<&str> = claude
        .hooks
        .get("PreToolUse")
        .into_iter()
        .flatten()
        .filter_map(|group| group.matcher.as_deref())
        .collect();
    for want in [
        "Edit|Write|NotebookEdit|Bash|PowerShell|Monitor",
        "Grep|Glob|Agent|ExitPlanMode|AskUserQuestion|Workflow",
        "^mcp__(?!plugin_ast-codemap_ast-codemap__).*$",
    ] {
        if !claude_pre_matchers.contains(&want) {
            bail!("Claude PreToolUse must match {want}: {claude_pre_matchers:?}");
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

fn rust_comment_count(root: tree_sitter::Node<'_>) -> usize {
    let mut cursor = root.walk();
    let mut count = 0;
    loop {
        if matches!(cursor.node().kind(), "line_comment" | "block_comment") {
            count += 1;
        } else if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return count;
            }
        }
    }
}

#[test]
fn rust_comments_stay_within_the_comment_budget() -> Result<()> {
    let root = repo_root()?;
    let budget_path = root.join("lint/comment-budget.json");
    let mut budget: std::collections::BTreeMap<String, usize> =
        serde_json::from_str(&std::fs::read_to_string(&budget_path)?)?;
    let tracked = git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into())?;
    let mut counts = std::collections::BTreeMap::new();
    for path in tracked.iter().filter(|path| path.ends_with(".rs")) {
        let source = std::fs::read_to_string(root.join(path))?;
        let tree = parser
            .parse(&source, None)
            .ok_or_else(|| anyhow!("tree-sitter-rust returned no tree for {path}"))?;
        counts.insert(path.clone(), rust_comment_count(tree.root_node()));
    }
    let update = std::env::var_os("CODEMAP_UPDATE_COMMENT_BUDGET").is_some();
    let mut problems = Vec::new();
    for (path, allowed) in &budget {
        if !tracked.contains(path) {
            problems.push(format!(
                "{path} has a budget entry but git tracks no such file"
            ));
        }
        if *allowed == 0 {
            problems.push(format!("{path} has a budget entry of 0; remove the entry"));
        }
    }
    for (path, count) in &counts {
        let allowed = budget.get(path).copied().unwrap_or(0);
        if *count > allowed {
            problems.push(format!(
                "{path} holds {count} comments and the budget allows {allowed}: delete the new comments, putting a decision in docs/adr/ and a workaround in an issue"
            ));
        } else if *count < allowed {
            if update {
                if *count == 0 {
                    budget.remove(path);
                } else {
                    budget.insert(path.clone(), *count);
                }
            } else {
                problems.push(format!(
                    "{path} holds {count} comments and the budget allows {allowed}: lower the entry (rerun with CODEMAP_UPDATE_COMMENT_BUDGET=1)"
                ));
            }
        }
    }
    if update {
        std::fs::write(
            &budget_path,
            format!("{}\n", serde_json::to_string_pretty(&budget)?),
        )?;
    }
    if !problems.is_empty() {
        bail!("lint/comment-budget.json:\n{}", problems.join("\n"));
    }
    Ok(())
}

fn git_ignores_exclude_entry(root: &std::path::Path, entry: &str) -> Result<bool> {
    let pathspec = if root.join(entry).exists() {
        entry.to_string()
    } else {
        format!("{}/", entry.trim_end_matches('/'))
    };
    Ok(Command::new("git")
        .args(["check-ignore", "--quiet", "--", &pathspec])
        .current_dir(root)
        .status()?
        .success())
}

#[test]
fn tsconfig_exclude_check_reads_an_absent_folder_as_a_folder() -> Result<()> {
    let root = repo_root()?;
    for ignored in ["node_modules", "absent-folder/node_modules", "dist"] {
        if !git_ignores_exclude_entry(root, ignored)? {
            bail!("{ignored} is gitignored, on disk or not");
        }
    }
    for tracked in ["src", "xtask", "absent-folder", "absent-folder/src"] {
        if git_ignores_exclude_entry(root, tracked)? {
            bail!("{tracked} is not gitignored");
        }
    }
    Ok(())
}

const PYTHON_SUPPRESSION_TERMS: [&str; 4] = ["noqa", "type:ignore", "pyright:", "pylint:"];

fn python_suppression_comments(
    parser: &mut tree_sitter::Parser,
    source: &str,
) -> Result<Vec<String>> {
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| anyhow!("tree-sitter-python returned no tree"))?;
    let mut found = Vec::new();
    let mut cursor = tree.root_node().walk();
    loop {
        let node = cursor.node();
        if node.kind() == "comment" {
            let text = node.utf8_text(source.as_bytes())?;
            let compact = text
                .chars()
                .filter(|character| !character.is_whitespace())
                .collect::<String>()
                .to_lowercase();
            if PYTHON_SUPPRESSION_TERMS
                .iter()
                .any(|term| compact.contains(term))
            {
                found.push(format!("{}: {text}", node.start_position().row + 1));
            }
        } else if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return Ok(found);
            }
        }
    }
}

#[test]
fn python_files_are_type_checked_and_hold_no_suppression_comments() -> Result<()> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct PyrightConfig {
        include: Vec<String>,
        venv_path: String,
        venv: String,
        extra_paths: Vec<String>,
        enable_type_ignore_comments: bool,
    }
    let root = repo_root()?;
    let pyright: PyrightConfig =
        serde_json::from_str(&std::fs::read_to_string(root.join("pyrightconfig.json"))?)?;
    let mut problems = Vec::new();
    if pyright.enable_type_ignore_comments {
        problems.push("pyrightconfig.json: enableTypeIgnoreComments must be false".to_string());
    }
    if pyright.venv_path != "target/python"
        || pyright.venv != "venv"
        || pyright.extra_paths != ["target/python/hermes-imports"]
    {
        problems.push(
            "pyrightconfig.json: use target/python/venv and the verified target/python/hermes-imports packages"
                .to_string(),
        );
    }
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_python::LANGUAGE.into())?;
    let tracked = git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    for path in tracked
        .iter()
        .filter(|path| path.ends_with(".py") || path.ends_with(".pyi"))
    {
        if !pyright
            .include
            .iter()
            .any(|dir| path.starts_with(&format!("{dir}/")))
        {
            problems.push(format!(
                "{path}: no pyrightconfig.json include entry covers this file, so Pyright does not check it"
            ));
        }
        let source = std::fs::read_to_string(root.join(path))?;
        for hit in python_suppression_comments(&mut parser, &source)? {
            problems.push(format!(
                "{path}:{hit}: a suppression comment hides a Ruff or Pyright finding; fix the cause"
            ));
        }
    }
    if !problems.is_empty() {
        bail!("{}", problems.join("\n"));
    }
    Ok(())
}

#[test]
fn python_suppression_guard_reads_comments_and_not_strings() -> Result<()> {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_python::LANGUAGE.into())?;
    for refused in [
        "import os  # noqa: F401\n",
        "import os  # NOQA\n",
        "value = 1  # type: ignore\n",
        "value = 1  # type:ignore[assignment]\n",
        "value = 1  # pyright: ignore\n",
        "#pyright: basic\nvalue = 1\n",
        "value = 1  # pylint: disable=invalid-name\n",
    ] {
        let found = python_suppression_comments(&mut parser, refused)?;
        if found.len() != 1 {
            bail!("expected one suppression comment in {refused:?}, found {found:?}");
        }
    }
    for allowed in [
        "value = \"# noqa\"\n",
        "value = '''\n# pyright: ignore\n'''\n",
        "value = 1\n",
    ] {
        let found = python_suppression_comments(&mut parser, allowed)?;
        if !found.is_empty() {
            bail!("expected no suppression comment in {allowed:?}, found {found:?}");
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct VersionedManifest {
    version: String,
}

#[derive(Deserialize)]
struct CargoLock {
    package: Vec<CargoLockPackage>,
}

#[derive(Deserialize)]
struct CargoLockPackage {
    name: String,
    version: String,
}

#[derive(Deserialize)]
struct OgCard {
    file: String,
    width: u32,
    height: u32,
}

#[derive(Deserialize)]
struct OgManifest {
    cards: Vec<OgCard>,
}

#[test]
fn plugin_manifests_and_versions_are_consistent() -> Result<()> {
    let root = repo_root()?;
    let version = crate_version(root)?;

    for required in [
        "LICENSE",
        "README.md",
        "assets/logo.svg",
        "assets/icon.png",
        "claude/ast-codemap/scripts/codemap",
        "codex/ast-codemap/scripts/codemap",
        "antigravity/ast-codemap/scripts/codemap",
        "hermes/ast-codemap/scripts/codemap",
        "skills/ast-codemap/SKILL.md",
        "antigravity/ast-codemap/plugin.json",
    ] {
        if !root.join(required).is_file() {
            bail!("missing required file {required}");
        }
    }

    for npm_file in [
        "package.json",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "bun.lock",
    ] {
        let path = root.join("claude/ast-codemap").join(npm_file);
        if path.exists() {
            bail!(
                "{} would make Claude Code install npm packages into the plugin",
                path.display()
            );
        }
    }

    {
        let icon = "assets/icon.png";
        let bytes = std::fs::read(root.join(icon))?;
        if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
            bail!("{icon} must be a valid PNG");
        }
        let width = u32::from_be_bytes(bytes[16..20].try_into()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into()?);
        if width != height {
            bail!("{icon} must be square ({width}x{height})");
        }
        if !(512..=2048).contains(&width) {
            bail!("{icon} dimensions {width}x{height} must be within 512..=2048");
        }
    }

    let mut versioned_manifests: Vec<String> = vec!["plugin.json".into(), "server.json".into()];
    let mut json_manifests: Vec<String> = vec![
        "mcp.json".into(),
        "glama.json".into(),
        ".claude-plugin/marketplace.json".into(),
        ".agents/plugins/marketplace.json".into(),
    ];
    for plugin_folder in [
        "claude/ast-codemap",
        "codex/ast-codemap",
        "antigravity/ast-codemap",
        "hermes/ast-codemap",
    ] {
        let mut stack = vec![root.join(plugin_folder)];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir)? {
                let path = entry?.path();
                let rel = path
                    .strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/");
                let file_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                if path.is_dir() {
                    if matches!(file_name, "results" | "target" | "node_modules") {
                        bail!("dev or output directory must not live inside plugin folder: {rel}");
                    }
                    if file_name == "evals" && plugin_folder != "claude/ast-codemap" {
                        bail!(
                            "evals directory must not live inside non-Claude plugin folder: {rel}"
                        );
                    }
                    stack.push(path);
                    continue;
                }
                if matches!(
                    file_name,
                    "package.json"
                        | "package-lock.json"
                        | "npm-shrinkwrap.json"
                        | "bun.lock"
                        | "report.html"
                        | "aggregate-result.json"
                        | "latest.json"
                ) || file_name.contains(".cases.")
                {
                    bail!("dev or output artifact must not live inside plugin folder: {rel}");
                }
                if file_name == "plugin.json" {
                    versioned_manifests.push(rel);
                } else if file_name.ends_with(".json") {
                    json_manifests.push(rel);
                }
            }
        }
    }
    versioned_manifests.sort();
    json_manifests.sort();

    for superseded in [
        "hermes/ast-codemap/plugin.json",
        "hermes/ast-codemap/mcp.json",
    ] {
        if root.join(superseded).exists() {
            bail!("superseded Hermes portable manifest must not exist: {superseded}");
        }
    }
    let hermes_yaml = std::fs::read_to_string(root.join("hermes/ast-codemap/plugin.yaml"))
        .context("missing native hermes/ast-codemap/plugin.yaml")?;
    if !hermes_yaml.contains("manifest_version: 2")
        || !hermes_yaml.contains("api_version: 1")
        || !hermes_yaml.contains(&format!("version: \"{version}\""))
    {
        bail!(
            "hermes/ast-codemap/plugin.yaml must declare manifest_version: 2, api_version: 1, and version: \"{version}\""
        );
    }
    if !root.join("hermes/ast-codemap/__init__.py").is_file()
        || !root.join("hermes/ast-codemap/desktop/plugin.js").is_file()
    {
        bail!("hermes/ast-codemap must provide __init__.py and desktop/plugin.js");
    }
    if !json_manifests
        .iter()
        .any(|p| p == "antigravity/ast-codemap/hooks.json")
    {
        bail!("antigravity/ast-codemap/hooks.json must be discovered and JSON-checked");
    }

    for versioned in &versioned_manifests {
        let raw = std::fs::read_to_string(root.join(versioned))?;
        let val: VersionedManifest =
            serde_json::from_str(&raw).with_context(|| format!("invalid JSON in {versioned}"))?;
        if val.version != version {
            bail!(
                "{versioned} version ({}) must match Cargo.toml ({version})",
                val.version
            );
        }
    }

    for json_file in &json_manifests {
        let raw = std::fs::read_to_string(root.join(json_file))?;
        let _: serde_json::Value =
            serde_json::from_str(&raw).with_context(|| format!("invalid JSON in {json_file}"))?;
    }

    let lock_raw = std::fs::read_to_string(root.join("Cargo.lock"))?;
    let lock: CargoLock = toml::from_str(&lock_raw).context("Cargo.lock must be valid TOML")?;
    let lock_ver = lock
        .package
        .iter()
        .find(|p| p.name == "ast-codemap")
        .map(|p| p.version.as_str());
    if lock_ver != Some(version.as_str()) {
        bail!("Cargo.lock ast-codemap version ({lock_ver:?}) must match Cargo.toml ({version})");
    }

    let changelog_rel = format!("docs/changelog/v{}.mdx", version.replace('.', "-"));
    let changelog_raw = std::fs::read_to_string(root.join(&changelog_rel))
        .with_context(|| format!("missing changelog {changelog_rel} for v{version}"))?;
    if !changelog_raw.contains(&format!("version: {version}")) {
        bail!("{changelog_rel} frontmatter must declare `version: {version}`");
    }
    if changelog_raw
        .lines()
        .any(|line| line.trim() == "draft: true")
    {
        bail!("{changelog_rel} must not set `draft: true` once v{version} is active");
    }
    let desc = changelog_raw
        .lines()
        .find_map(|l| l.strip_prefix("description:"))
        .map(|s| s.trim().trim_matches('"').trim_matches('\''))
        .ok_or_else(|| anyhow!("{changelog_rel} frontmatter missing description:"))?;
    if !(70..=155).contains(&desc.chars().count()) {
        bail!(
            "{changelog_rel} description must be 70..=155 chars for blume audit (got {}): {desc}",
            desc.chars().count()
        );
    }

    let og_manifest_raw = std::fs::read_to_string(root.join("public/og/manifest.json"))
        .context("cannot read public/og/manifest.json")?;
    let og_manifest: OgManifest = serde_json::from_str(&og_manifest_raw)?;
    if og_manifest.cards.len() != 3 {
        bail!(
            "expected 3 Open Graph cards in manifest, got {}",
            og_manifest.cards.len()
        );
    }
    for card in &og_manifest.cards {
        let bytes = std::fs::read(root.join("public/og").join(&card.file))
            .with_context(|| format!("missing public/og/{}", card.file))?;
        if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
            bail!("public/og/{} must be a valid PNG", card.file);
        }
        let width = u32::from_be_bytes(bytes[16..20].try_into()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into()?);
        if (width, height) != (card.width, card.height) {
            bail!(
                "public/og/{} dimensions ({width}x{height}) must be {}x{}",
                card.file,
                card.width,
                card.height
            );
        }
    }
    Ok(())
}

#[test]
fn docs_and_diagrams_match_engine_capabilities() -> Result<()> {
    let root = repo_root()?;
    let current_db = format!("index-v{}.sqlite3", codemap::store::SCHEMA_VERSION);

    for rel in [
        "README.md",
        "docs/configuration.mdx",
        "docs/how-it-works.mdx",
        "docs/benchmarks.mdx",
        "evals.yaml",
    ] {
        let raw = std::fs::read_to_string(root.join(rel))?;
        if !raw.contains(&current_db) {
            bail!("{rel} must reference current SQLite schema `{current_db}`");
        }
    }

    let current_changelog = format!(
        "docs/changelog/v{}.mdx",
        crate_version(root)?.replace('.', "-")
    );
    let pkg_version = crate_version(root)?;
    let current_semver = parse_strict_semver(&pkg_version)
        .ok_or_else(|| anyhow!("invalid root Cargo.toml version"))?;
    let mut active_files: Vec<PathBuf> = [
        "README.md",
        "antigravity/ast-codemap/README.md",
        "blume.config.ts",
        "docs/changelog/index.mdx",
        current_changelog.as_str(),
        "evals.yaml",
        "skills/ast-codemap/SKILL.md",
    ]
    .into_iter()
    .map(|p| root.join(p))
    .collect();
    for entry in std::fs::read_dir(root.join("docs/changelog"))? {
        let path = entry?.path();
        if let Some(name) = path.file_name().and_then(|s| s.to_str())
            && let Some(stem) = name.strip_prefix('v').and_then(|s| s.strip_suffix(".mdx"))
            && let Some(ver) = parse_strict_semver(&stem.replace('-', "."))
            && ver > current_semver
        {
            active_files.push(path);
        }
    }
    for (dir, exts) in [
        ("components", &["astro", "ts"][..]),
        ("docs", &["mdx"][..]),
        ("docs/images", &["svg"][..]),
        ("marketing", &["md", "txt"][..]),
    ] {
        let mut stack = vec![root.join(dir)];
        while let Some(cur) = stack.pop() {
            if !cur.is_dir() {
                continue;
            }
            for entry in std::fs::read_dir(&cur)? {
                let path = entry?.path();
                if path.is_dir() {
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default();
                    if name != "_generated" && name != "adr" && name != "changelog" {
                        stack.push(path);
                    }
                    continue;
                }
                if path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| exts.contains(&e))
                {
                    active_files.push(path);
                }
            }
        }
    }
    active_files.sort();

    for path in &active_files {
        let rel = path
            .strip_prefix(root)?
            .to_string_lossy()
            .replace('\\', "/");
        let raw = std::fs::read_to_string(path)?;
        if rel.ends_with(".md") || rel.ends_with(".mdx") {
            let mut open_fence: Option<(char, usize, usize)> = None;
            for (idx, line) in raw.lines().enumerate() {
                let trimmed = line.trim_start();
                let first = trimmed.chars().next();
                if matches!(first, Some('`' | '~')) {
                    let ch = first.unwrap_or('`');
                    let len = trimmed.chars().take_while(|&c| c == ch).count();
                    if len >= 3 {
                        let rest = trimmed.get(len..).unwrap_or_default().trim();
                        match open_fence {
                            None => open_fence = Some((ch, len, idx + 1)),
                            Some((open_ch, open_len, _))
                                if open_ch == ch && len >= open_len && rest.is_empty() =>
                            {
                                open_fence = None;
                            }
                            _ => {}
                        }
                    }
                }
            }
            if let Some((ch, len, line_no)) = open_fence {
                bail!(
                    "{rel}:{line_no} has an unclosed Markdown code fence ({})",
                    std::iter::repeat_n(ch, len).collect::<String>()
                );
            }
        }

        for (idx, line) in raw.lines().enumerate() {
            let line_no = idx + 1;
            for old_ver in 1..codemap::store::SCHEMA_VERSION {
                if line.contains(&format!("SQLite v{old_ver}")) {
                    bail!("{rel}:{line_no} references stale `SQLite v{old_ver}`: {line}");
                }
                let old_db = format!("index-v{old_ver}.sqlite3");
                if line.contains(&old_db) {
                    let lower = line.to_ascii_lowercase();
                    if !line.contains(&current_db) && !lower.contains("stale") {
                        bail!(
                            "{rel}:{line_no} references stale `{old_db}` outside a cleanup note: {line}"
                        );
                    }
                }
            }
            if rel != "docs/upstream-compatibility.mdx" && line.contains("sqlparser") {
                bail!("{rel}:{line_no} references removed `sqlparser`: {line}");
            }
            if line.contains("AST-detected Test*") {
                bail!("{rel}:{line_no} makes false Go AST test-detection claim: {line}");
            }
            if line.contains("out of blast radius and cycle") {
                bail!(
                    "{rel}:{line_no} falsely claims `import type` is excluded from blast radius: {line}"
                );
            }
            if line.contains("codemap-interactive-demo.html") {
                bail!("{rel}:{line_no} references retired `codemap-interactive-demo.html`: {line}");
            }
            if line.contains("hermes plugins install jmclaughlin724/ast-codemap")
                && !line.contains(
                    "hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap",
                )
            {
                bail!("{rel}:{line_no} uses broken root Hermes install path: {line}");
            }
            if line.contains("CodexApplyPatchToolInput") || line.contains("CodexBashToolInput") {
                bail!("{rel}:{line_no} use `CodexCommandToolInput` for command payloads: {line}");
            }
            if line.contains("**init**.py") {
                bail!(
                    "{rel}:{line_no} contains oxfmt-corrupted `**init**.py` (wrap in backticks `__init__.py`): {line}"
                );
            }
            if line.contains("`src/hooks/mod.rs`") {
                bail!(
                    "{rel}:{line_no} references deleted `src/hooks/mod.rs` (moved to `src/hooks.rs` + `src/hooks/` per ADR-0017): {line}"
                );
            }
        }
        if rel.starts_with("docs/changelog/v")
            && let Some(missing_ref) = first_missing_repo_path_ref(root, &raw, true)?
        {
            bail!(
                "{rel}:{} references non-existent repository path `{}`",
                missing_ref.0,
                missing_ref.1
            );
        }
        if rel.starts_with("docs/")
            && !rel.starts_with("docs/changelog/")
            && rel.ends_with(".mdx")
            && rel != "docs/upstream-compatibility.mdx"
            && let Some(missing_ref) = first_missing_repo_path_ref(root, &raw, false)?
        {
            bail!(
                "{rel}:{} references non-existent repository path `{}`",
                missing_ref.0,
                missing_ref.1
            );
        }
    }

    for svg_rel in [
        "docs/images/architecture-pipeline.svg",
        "docs/images/architecture-pipeline-dark.svg",
    ] {
        let svg = std::fs::read_to_string(root.join(svg_rel))?;
        if !contains_word(&svg, "LSP") {
            bail!("{svg_rel} must include `LSP` (`codemap lsp`) in Stage 4 delivery");
        }
    }

    let skill_raw = std::fs::read_to_string(root.join("skills/ast-codemap/SKILL.md"))?;
    for required in ["parse_errors", ".codemap/config.toml", "codemap lsp"] {
        if !skill_raw.contains(required) {
            bail!("skills/ast-codemap/SKILL.md must mention `{required}`");
        }
    }

    let config_doc = std::fs::read_to_string(root.join("docs/configuration.mdx"))?;
    let ver = codemap::store::SCHEMA_VERSION;
    for required in [
        format!("index-v{ver}.lock"),
        format!("index-v{ver}.sync.lock"),
        format!("index-v{ver}.sqlite3-wal"),
        format!("index-v{ver}.sqlite3-shm"),
    ] {
        if !config_doc.contains(&required) {
            bail!("docs/configuration.mdx must document `.codemap/{required}`");
        }
    }

    let usage_doc = std::fs::read_to_string(root.join("docs/usage-guide.mdx"))?;
    if usage_doc.contains("history_note") {
        bail!(
            "docs/usage-guide.mdx must reference `diagnostics.index_notes`, not internal `history_note`"
        );
    }

    let evals_yaml = std::fs::read_to_string(root.join("evals.yaml"))?;
    if !evals_yaml.contains("hooks.json") {
        bail!("evals.yaml must include `hooks.json` in the Antigravity bundle files");
    }

    let integrations_doc = format!(
        "{}\n{}",
        std::fs::read_to_string(root.join("docs/integrations.mdx"))?,
        std::fs::read_to_string(root.join("docs/upstream-compatibility.mdx"))?,
    );

    let lock_raw = std::fs::read_to_string(root.join("Cargo.lock"))?;
    let lock: CargoLock = toml::from_str(&lock_raw).context("Cargo.lock must be valid TOML")?;
    let lock_versions = |name: &str| -> Vec<&str> {
        lock.package
            .iter()
            .filter(|p| p.name == name)
            .map(|p| p.version.as_str())
            .collect()
    };
    let deny_raw = std::fs::read_to_string(root.join("deny.toml"))?;
    for crate_name in ["typify", "rmcp"] {
        for ver in lock_versions(crate_name) {
            if !deny_raw.contains(&format!("{crate_name} {ver}")) {
                bail!("deny.toml must cite pinned `{crate_name} {ver}` from Cargo.lock");
            }
        }
    }
    for (crate_name, expected_prefix, var_token) in [
        ("rmcp", "rmcp@", "{{rmcp_version}}"),
        ("schemars", "schemars@", "{{schemars_version}}"),
        (
            "nodejs_package_json",
            "`nodejs_package_json` `",
            "{{nodejs_package_json_version}}",
        ),
        (
            "deno_package_json",
            "`deno_package_json` `",
            "{{deno_package_json_version}}",
        ),
        ("criterion", "`criterion` `", "{{criterion_version}}"),
        ("typify", "`typify` `", "{{typify_version}}"),
    ] {
        let versions = lock_versions(crate_name);
        if versions.is_empty() {
            bail!("Cargo.lock missing crate `{crate_name}`");
        }
        if !integrations_doc.contains(&format!("{expected_prefix}{var_token}")) {
            bail!(
                "docs/integrations.mdx must derive `{crate_name}` via `{expected_prefix}{var_token}` instead of hand-rolling its version"
            );
        }
        for ver in &versions {
            if integrations_doc.contains(&format!("{expected_prefix}{ver}")) {
                bail!(
                    "docs/integrations.mdx must not hand-roll `{expected_prefix}{ver}`; use `{expected_prefix}{var_token}`"
                );
            }
        }
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PackageJsonDeps {
        #[serde(default)]
        dependencies: std::collections::BTreeMap<String, String>,
        #[serde(default)]
        dev_dependencies: std::collections::BTreeMap<String, String>,
    }
    let pkg_json: PackageJsonDeps =
        serde_json::from_str(&std::fs::read_to_string(root.join("package.json"))?)?;
    let schemas_pkg_json: PackageJsonDeps =
        serde_json::from_str(&std::fs::read_to_string(root.join("schemas/package.json"))?)?;
    for forbidden in ["typescript", "knip"] {
        if pkg_json.dependencies.contains_key(forbidden)
            || pkg_json.dev_dependencies.contains_key(forbidden)
        {
            bail!("package.json must not declare `{forbidden}`; use `tsrs` and `oxcgen` directly");
        }
    }
    for (dep_name, expected_prefix, var_token, raw_ver) in [
        (
            "@anthropic-ai/claude-agent-sdk",
            "@anthropic-ai/claude-agent-sdk@",
            "{{claude_sdk_version}}",
            pkg_json
                .dev_dependencies
                .get("@anthropic-ai/claude-agent-sdk"),
        ),
        (
            "@openai/codex-sdk",
            "@openai/codex-sdk@",
            "{{codex_sdk_version}}",
            pkg_json.dev_dependencies.get("@openai/codex-sdk"),
        ),
        (
            "ajv",
            "ajv@",
            "{{ajv_version}}",
            pkg_json.dev_dependencies.get("ajv"),
        ),
        (
            "oxlint",
            "oxlint `",
            "{{oxlint_version}}",
            pkg_json.dev_dependencies.get("oxlint"),
        ),
        (
            "oxcgen",
            "oxcgen ",
            "{{oxcgen_version}}",
            pkg_json.dev_dependencies.get("oxcgen"),
        ),
        (
            "tsrs",
            "tsrs `",
            "{{tsrs_version}}",
            pkg_json.dev_dependencies.get("tsrs"),
        ),
        (
            "blume",
            "blume@",
            "{{blume_version}}",
            pkg_json.dependencies.get("blume"),
        ),
        (
            "ts-json-schema-generator",
            "ts-json-schema-generator@",
            "{{ts_json_schema_generator_version}}",
            schemas_pkg_json
                .dev_dependencies
                .get("ts-json-schema-generator"),
        ),
    ] {
        let ver = raw_ver
            .ok_or_else(|| anyhow!("manifest missing dependency {dep_name}"))?
            .trim_start_matches(['^', '~']);
        if !integrations_doc.contains(&format!("{expected_prefix}{var_token}")) {
            bail!(
                "docs/integrations.mdx must derive `{dep_name}` via `{expected_prefix}{var_token}` instead of hand-rolling its version"
            );
        }
        if integrations_doc.contains(&format!("{expected_prefix}{ver}")) {
            bail!(
                "docs/integrations.mdx must not hand-roll `{expected_prefix}{ver}`; use `{expected_prefix}{var_token}`"
            );
        }
    }

    for rel in [
        "README.md",
        "docs/index.mdx",
        "docs/how-it-works.mdx",
        "docs/usage-guide.mdx",
        "skills/ast-codemap/SKILL.md",
        "blume.config.ts",
        "components/VisualOverview.astro",
    ] {
        let raw = std::fs::read_to_string(root.join(rel))?;
        for &lang in codemap::repo::Lang::ALL {
            let name = lang.display_name();
            if !contains_word(&raw, name) {
                bail!("{rel} is missing supported language `{name}` from codemap::repo::Lang::ALL");
            }
        }
    }

    let schema_sql = std::fs::read_to_string(root.join("src/schema.sql"))?;
    let how_it_works_doc = std::fs::read_to_string(root.join("docs/how-it-works.mdx"))?;
    for line in schema_sql.lines() {
        let trimmed = line.trim();
        let rest = trimmed
            .strip_prefix("CREATE TABLE IF NOT EXISTS ")
            .or_else(|| trimmed.strip_prefix("CREATE VIRTUAL TABLE IF NOT EXISTS "));
        if let Some(after) = rest
            && let Some(table_name) = after.split([' ', '(']).next()
            && !table_name.is_empty()
            && !how_it_works_doc.contains(&format!("`{table_name}`"))
        {
            bail!(
                "docs/how-it-works.mdx SQLite table layout is missing table `{table_name}` from src/schema.sql"
            );
        }
    }

    let hermes_yaml = std::fs::read_to_string(root.join("hermes/ast-codemap/plugin.yaml"))?;
    let mut in_hermes_hooks = false;
    let mut hermes_hooks: Vec<String> = Vec::new();
    for line in hermes_yaml.lines() {
        let trimmed = line.trim();
        if trimmed == "provides_hooks:" {
            in_hermes_hooks = true;
            continue;
        }
        if in_hermes_hooks {
            if let Some(item) = trimmed.strip_prefix("- ") {
                hermes_hooks.push(item.trim().to_string());
            } else if !trimmed.is_empty() {
                in_hermes_hooks = false;
            }
        }
    }
    if hermes_hooks.is_empty() {
        bail!("hermes/ast-codemap/plugin.yaml must declare non-empty provides_hooks");
    }
    let integrations_only = std::fs::read_to_string(root.join("docs/integrations.mdx"))?;
    for hook in &hermes_hooks {
        if !integrations_only.contains(&format!("`{hook}`")) {
            bail!("docs/integrations.mdx must list Hermes hook `{hook}` from plugin.yaml");
        }
    }
    if integrations_only.contains("on_session_start") {
        bail!(
            "docs/integrations.mdx must not reference non-existent Hermes hook `on_session_start`"
        );
    }
    let prompt_component = std::fs::read_to_string(root.join("components/AgentSetupPrompt.astro"))?;
    if prompt_component.contains("Agent Plugins v1")
        || !prompt_component.contains("hermes/ast-codemap/plugin.yaml")
    {
        bail!(
            "components/AgentSetupPrompt.astro must derive Hermes metadata from hermes/ast-codemap/plugin.yaml without stale `Agent Plugins v1`"
        );
    }
    let readme_raw = std::fs::read_to_string(root.join("README.md"))?;
    if readme_raw.contains("Agent Plugins v1") {
        bail!("README.md must describe Hermes as native unified Hermes v2, not `Agent Plugins v1`");
    }

    let diag_schema_raw =
        std::fs::read_to_string(root.join("docs/_generated/tools/diagnostics.output.schema.json"))?;
    #[derive(Deserialize)]
    struct SchemaPropType {
        #[serde(default, rename = "type")]
        prop_type: Option<String>,
    }
    #[derive(Deserialize)]
    struct ObjectSchemaProps {
        properties: std::collections::BTreeMap<String, SchemaPropType>,
    }
    let diag_schema: ObjectSchemaProps = serde_json::from_str(&diag_schema_raw)?;
    let diag_count = diag_schema
        .properties
        .values()
        .filter(|prop| prop.prop_type.as_deref() == Some("array"))
        .count();
    let index_doc = std::fs::read_to_string(root.join("docs/index.mdx"))?;
    if !index_doc.contains(&format!("all {diag_count} health checks"))
        || !index_doc.contains("`indirections`")
    {
        bail!(
            "docs/index.mdx must document `all {diag_count} health checks` and `indirections` matching diagnostics.output.schema.json"
        );
    }

    let mut mcp_tools: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(root.join("docs/_generated/tools"))? {
        let path = entry?.path();
        if let Some(name) = path.file_name().and_then(|s| s.to_str())
            && let Some(tool) = name.strip_suffix(".input.schema.json")
        {
            mcp_tools.push(tool.to_string());
        }
    }
    mcp_tools.sort();
    let read_only = codemap::mcp::CodeMap::list_tools()
        .iter()
        .filter(|tool| tool.annotations.as_ref().and_then(|a| a.read_only_hint) == Some(true))
        .count();
    for doc_rel in ["docs/index.mdx", "README.md"] {
        let raw = std::fs::read_to_string(root.join(doc_rel))?;
        if !raw.contains(&format!("{} MCP tools", mcp_tools.len()))
            || !raw.contains(&format!("{read_only} read-only"))
        {
            bail!(
                "{doc_rel} must reference `{} MCP tools` and `{read_only} read-only` matching tools/list",
                mcp_tools.len()
            );
        }
        for tool in &mcp_tools {
            if !raw.contains(&format!("`{tool}`")) {
                bail!("{doc_rel} is missing MCP tool `{tool}`");
            }
        }
    }

    let cli_doc = std::fs::read_to_string(root.join("docs/cli.mdx"))?;
    let cli_desc = cli_doc
        .lines()
        .find_map(|l| l.strip_prefix("description:"))
        .ok_or_else(|| anyhow!("docs/cli.mdx missing description:"))?;
    for sub in <codemap::cli::Cli as clap::CommandFactory>::command().get_subcommands() {
        let name = sub.get_name();
        if !contains_word(cli_desc, name) {
            bail!("docs/cli.mdx description is missing CLI subcommand `{name}`");
        }
    }

    let hooks_doc = std::fs::read_to_string(root.join("docs/hooks.mdx"))?;
    if hooks_doc.contains("verify turn completion") {
        bail!("docs/hooks.mdx must not claim `verify turn completion` (no Stop hook exists)");
    }
    for required in [
        "codemap/re-export",
        "codemap/glob-import",
        "codemap/indirect-import",
        "codemap/pass-through-wrapper",
        "[[single_owner]]",
        "workspacePaths",
    ] {
        if !hooks_doc.contains(required) {
            bail!("docs/hooks.mdx must document `{required}`");
        }
    }

    let blume_config_raw = std::fs::read_to_string(root.join("blume.config.ts"))?;
    if !blume_config_raw.contains("Claude Code, Codex, Antigravity, and Hermes lifecycle hooks") {
        bail!("blume.config.ts llmsTxt.details must include Hermes lifecycle hooks");
    }
    Ok(())
}

fn parse_strict_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let mut parts = raw.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn first_missing_repo_path_ref(
    root: &Path,
    markdown: &str,
    include_generic_repo_dirs: bool,
) -> Result<Option<(usize, String)>> {
    let owned_prefixes: &[&str] = &[
        "scripts/",
        "claude/",
        "codex/",
        "antigravity/",
        "hermes/",
        "schemas/",
        "xtask/",
        "benches/",
        ".githooks/",
        ".claude/",
    ];
    let generic_prefixes: &[&str] = &["src/", "tests/", "docs/", ".github/"];
    let mut in_fence = false;
    for (idx, line) in markdown.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut rest = line;
        while let Some(open) = rest.find('`') {
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find('`') else {
                break;
            };
            let span = &after_open[..close];
            rest = &after_open[close + 1..];
            let matches_prefix = owned_prefixes.iter().any(|prefix| span.starts_with(prefix))
                || (include_generic_repo_dirs
                    && generic_prefixes
                        .iter()
                        .any(|prefix| span.starts_with(prefix)));
            if !matches_prefix {
                continue;
            }
            if span.contains(' ')
                || span.contains('*')
                || span.contains('<')
                || span.contains('>')
                || span.contains('{')
                || span.contains('}')
                || span.contains('$')
                || span.contains('?')
                || span.contains("...")
                || span.contains("..")
            {
                continue;
            }
            let candidate = match span.split_once(':') {
                Some((head, tail))
                    if !tail.is_empty()
                        && tail
                            .chars()
                            .all(|ch| ch.is_ascii_digit() || ch == '-' || ch == ',') =>
                {
                    head
                }
                _ => span,
            };
            let candidate = candidate.trim_end_matches('/');
            if candidate.is_empty() {
                continue;
            }
            match std::fs::symlink_metadata(root.join(candidate)) {
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(Some((idx + 1, candidate.to_string())));
                }
                Err(err) => return Err(err.into()),
            }
        }
    }
    Ok(None)
}

fn contains_word(text: &str, word: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(word).any(|(at, _)| {
        let before = text.get(..at).and_then(|s| s.chars().next_back());
        let after = text.get(at + word.len()..).and_then(|s| s.chars().next());
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

fn is_allowed_type_query(ty: &oxc::ast::ast::TSType<'_>) -> bool {
    match ty {
        oxc::ast::ast::TSType::TSTypeQuery(_) => true,
        oxc::ast::ast::TSType::TSTypeReference(tr) => {
            if let oxc::ast::ast::TSTypeName::IdentifierReference(id) = &tr.type_name
                && matches!(id.name.as_str(), "ReturnType" | "Parameters" | "Awaited")
                && let Some(args) = &tr.type_arguments
                && let Some(first) = args.params.first()
            {
                is_allowed_type_query(first)
            } else {
                false
            }
        }
        _ => false,
    }
}

struct JsTsAudit {
    findings: Vec<(u32, String)>,
    runtime_exports: Vec<(u32, String)>,
    imported_symbols: Vec<(String, Option<String>)>,
}

fn check_js_ts_source(
    rel: &str,
    src: &str,
    source_type: oxc::span::SourceType,
) -> Result<JsTsAudit> {
    use oxc::{
        allocator::Allocator,
        ast::{
            AstKind,
            ast::{
                Argument, AssignmentTarget, BindingPattern, Expression, ObjectPropertyKind,
                PropertyKey, SimpleAssignmentTarget, TSType, TSTypeName, VariableDeclarationKind,
            },
        },
        parser::Parser,
        semantic::SemanticBuilder,
    };

    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type).parse();
    if ret.fatal_error {
        bail!("oxc failed to parse {rel}");
    }
    let lines = codemap::inventory::Lines::new(src);
    let mut findings: Vec<(u32, String)> = Vec::new();
    let mut runtime_exports: Vec<(u32, String)> = Vec::new();
    let mut imported_symbols: Vec<(String, Option<String>)> = Vec::new();
    for comment in &ret.program.comments {
        let line = lines.line_of(usize::try_from(comment.span.start)?);
        findings.push((
            line,
            format!("{rel}:{line}: comment disallowed (zero comment budget)"),
        ));
    }
    for entry in &ret.module_record.local_export_entries {
        if let (
            oxc::syntax::module_record::ExportExportName::Name(exported),
            oxc::syntax::module_record::ExportLocalName::Name(local),
        ) = (&entry.export_name, &entry.local_name)
            && exported.name != local.name
        {
            let line = lines.line_of(usize::try_from(entry.span.start)?);
            findings.push((
                line,
                format!(
                    "{rel}:{line}: export rename alias `{} as {}` disallowed",
                    local.name, exported.name
                ),
            ));
        }
        if !entry.is_type {
            let name = match &entry.export_name {
                oxc::syntax::module_record::ExportExportName::Name(ns) => Some(ns.name.as_str()),
                oxc::syntax::module_record::ExportExportName::Default(_) => Some("default"),
                oxc::syntax::module_record::ExportExportName::Null => None,
            };
            if let Some(name) = name {
                let line = lines.line_of(usize::try_from(entry.span.start)?);
                runtime_exports.push((line, name.to_string()));
            }
        }
    }
    for entry in &ret.module_record.import_entries {
        if let oxc::syntax::module_record::ImportImportName::Name(imported) = &entry.import_name
            && imported.name != entry.local_name.name
        {
            let line = lines.line_of(usize::try_from(entry.local_name.span.start)?);
            findings.push((
                line,
                format!(
                    "{rel}:{line}: import rename alias `{} as {}` disallowed",
                    imported.name, entry.local_name.name
                ),
            ));
        }
        let spec = entry.module_request.name.as_str();
        if spec.starts_with('.') {
            let sym = match &entry.import_name {
                oxc::syntax::module_record::ImportImportName::Name(ns) => Some(ns.name.to_string()),
                oxc::syntax::module_record::ImportImportName::Default(_) => {
                    Some("default".to_string())
                }
                oxc::syntax::module_record::ImportImportName::NamespaceObject
                | oxc::syntax::module_record::ImportImportName::Source(_) => None,
            };
            imported_symbols.push((spec.to_string(), sym));
        }
    }
    for entry in &ret.module_record.indirect_export_entries {
        if entry.module_request.is_some() {
            let line = lines.line_of(usize::try_from(entry.span.start)?);
            findings.push((
                line,
                format!("{rel}:{line}: re-export `export {{ ... }} from` disallowed"),
            ));
        }
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&ret.program)
        .semantic;
    let mut as_const_bindings: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    let is_const_as_expr = |expr: &Expression<'_>| -> bool {
        let candidate = match expr {
            Expression::TSSatisfiesExpression(sat) => &sat.expression,
            other => other,
        };
        matches!(
            candidate,
            Expression::TSAsExpression(as_expr)
                if matches!(
                    &as_expr.type_annotation,
                    TSType::TSTypeReference(tr)
                        if matches!(&tr.type_name, TSTypeName::IdentifierReference(id) if id.name == "const")
                )
        )
    };
    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::TSTypePredicate(pred) => {
                let line = lines.line_of(usize::try_from(pred.span.start)?);
                findings.push((line, format!("{rel}:{line}: restricted TSTypePredicate")));
            }
            AstKind::TSAsExpression(as_expr) => {
                let is_const = matches!(
                    &as_expr.type_annotation,
                    TSType::TSTypeReference(tr)
                        if matches!(&tr.type_name, TSTypeName::IdentifierReference(id) if id.name == "const")
                );
                if !is_const {
                    let line = lines.line_of(usize::try_from(as_expr.span.start)?);
                    findings.push((
                        line,
                        format!("{rel}:{line}: type assertion `as T` disallowed"),
                    ));
                } else {
                    let mut parent_id = semantic.nodes().parent_id(node.id());
                    if matches!(
                        semantic.nodes().kind(parent_id),
                        AstKind::TSSatisfiesExpression(_)
                    ) {
                        parent_id = semantic.nodes().parent_id(parent_id);
                    }
                    match semantic.nodes().kind(parent_id) {
                        AstKind::VariableDeclarator(decl) => {
                            let decl_parent = semantic.nodes().parent_id(parent_id);
                            if let AstKind::VariableDeclaration(var_decl) =
                                semantic.nodes().kind(decl_parent)
                            {
                                let line = lines.line_of(usize::try_from(as_expr.span.start)?);
                                if var_decl.kind != VariableDeclarationKind::Const {
                                    findings.push((
                                        line,
                                        format!(
                                            "{rel}:{line}: `as const` on mutable binding disallowed"
                                        ),
                                    ));
                                } else {
                                    let is_module_level =
                                        semantic.nodes().get_node(decl_parent).scope_id()
                                            == semantic.scoping().root_scope_id();
                                    if !is_module_level {
                                        findings.push((
                                            line,
                                            format!(
                                                "{rel}:{line}: non-module-level `as const` binding disallowed"
                                            ),
                                        ));
                                    } else if let BindingPattern::BindingIdentifier(id) = &decl.id {
                                        as_const_bindings.insert(id.name.to_string());
                                    }
                                }
                            }
                        }
                        AstKind::ReturnStatement(_) => {
                            if !matches!(&as_expr.expression, Expression::ArrayExpression(_)) {
                                let line = lines.line_of(usize::try_from(as_expr.span.start)?);
                                findings.push((
                                    line,
                                    format!(
                                        "{rel}:{line}: return `as const` is allowed only for tuple returns"
                                    ),
                                ));
                            }
                        }
                        AstKind::ArrowFunctionExpression(_) => {
                            if !matches!(&as_expr.expression, Expression::ArrayExpression(_)) {
                                let line = lines.line_of(usize::try_from(as_expr.span.start)?);
                                findings.push((
                                    line,
                                    format!(
                                        "{rel}:{line}: `as const` is allowed only on module-level lists/tables and tuple returns"
                                    ),
                                ));
                            }
                        }
                        AstKind::CallExpression(_) | AstKind::ObjectProperty(_) => {}
                        _ => {
                            let line = lines.line_of(usize::try_from(as_expr.span.start)?);
                            findings.push((
                                line,
                                format!(
                                    "{rel}:{line}: `as const` is allowed only on module-level lists/tables and tuple returns"
                                ),
                            ));
                        }
                    }
                }
            }
            AstKind::TSTypeAssertion(ta) => {
                let line = lines.line_of(usize::try_from(ta.span.start)?);
                findings.push((
                    line,
                    format!("{rel}:{line}: angle-bracket type assertion `<T>x` disallowed"),
                ));
            }
            AstKind::TSNonNullExpression(nn) => {
                let line = lines.line_of(usize::try_from(nn.span.start)?);
                findings.push((
                    line,
                    format!("{rel}:{line}: non-null assertion `!` disallowed"),
                ));
            }
            AstKind::VariableDeclarator(decl) => {
                if decl.type_annotation.is_some()
                    && let Some(init) = &decl.init
                    && is_const_as_expr(init)
                {
                    let line = lines.line_of(usize::try_from(decl.span.start)?);
                    findings.push((
                        line,
                        format!("{rel}:{line}: redundant `as const` on annotated variable"),
                    ));
                }
            }
            AstKind::ObjectProperty(prop) => {
                if is_const_as_expr(&prop.value) {
                    let line = lines.line_of(usize::try_from(prop.span.start)?);
                    findings.push((
                        line,
                        format!(
                            "{rel}:{line}: property `as const` disallowed; type the enclosing value"
                        ),
                    ));
                }
            }
            AstKind::CallExpression(call) => {
                if call.type_arguments.is_some()
                    && let Expression::StaticMemberExpression(member) = &call.callee
                    && member.property.name == "compile"
                    && let Some(Argument::ObjectExpression(obj)) = call.arguments.first()
                {
                    let is_ref_only = obj.properties.len() == 1
                        && matches!(
                            obj.properties.first(),
                            Some(ObjectPropertyKind::ObjectProperty(prop))
                                if matches!(&prop.key, PropertyKey::StaticIdentifier(id) if id.name == "$ref")
                        );
                    if !is_ref_only {
                        let line = lines.line_of(usize::try_from(call.span.start)?);
                        findings.push((
                            line,
                            format!("{rel}:{line}: inline object schema passed to compile<T>()"),
                        ));
                    }
                }
                for arg in &call.arguments {
                    let is_const_arg = match arg {
                        Argument::TSAsExpression(as_expr) => matches!(
                            &as_expr.type_annotation,
                            TSType::TSTypeReference(tr)
                                if matches!(&tr.type_name, TSTypeName::IdentifierReference(id) if id.name == "const")
                        ),
                        Argument::TSSatisfiesExpression(sat) => is_const_as_expr(&sat.expression),
                        _ => false,
                    };
                    if is_const_arg {
                        let line = lines.line_of(usize::try_from(call.span.start)?);
                        findings.push((
                            line,
                            format!("{rel}:{line}: inline `as const` in call argument"),
                        ));
                    }
                }
            }
            AstKind::TSTypeReference(tr) => {
                if let TSTypeName::IdentifierReference(id) = &tr.type_name
                    && matches!(id.name.as_str(), "ReturnType" | "Parameters" | "Awaited")
                    && let Some(args) = &tr.type_arguments
                    && let Some(first) = args.params.first()
                    && !is_allowed_type_query(first)
                {
                    let line = lines.line_of(usize::try_from(tr.span.start)?);
                    findings.push((
                        line,
                        format!(
                            "{rel}:{line}: {}<> must wrap typeof or another owner-reading type query",
                            id.name
                        ),
                    ));
                }
            }
            AstKind::RegExpLiteral(re) => {
                let line = lines.line_of(usize::try_from(re.span.start)?);
                findings.push((line, format!("{rel}:{line}: regex literal disallowed")));
            }
            _ => {}
        }
    }
    if !as_const_bindings.is_empty() {
        for node in semantic.nodes().iter() {
            match node.kind() {
                AstKind::AssignmentExpression(assign) => {
                    let mutated = match &assign.left {
                        AssignmentTarget::StaticMemberExpression(member) => match &member.object {
                            Expression::Identifier(id) => Some(id.name.as_str()),
                            _ => None,
                        },
                        AssignmentTarget::ComputedMemberExpression(member) => {
                            match &member.object {
                                Expression::Identifier(id) => Some(id.name.as_str()),
                                _ => None,
                            }
                        }
                        _ => None,
                    };
                    if let Some(name) = mutated
                        && as_const_bindings.contains(name)
                    {
                        let line = lines.line_of(usize::try_from(assign.span.start)?);
                        findings.push((
                            line,
                            format!(
                                "{rel}:{line}: mutating `as const` binding `{name}` disallowed"
                            ),
                        ));
                    }
                }
                AstKind::UpdateExpression(update) => {
                    let mutated = match &update.argument {
                        SimpleAssignmentTarget::StaticMemberExpression(member) => {
                            match &member.object {
                                Expression::Identifier(id) => Some(id.name.as_str()),
                                _ => None,
                            }
                        }
                        SimpleAssignmentTarget::ComputedMemberExpression(member) => {
                            match &member.object {
                                Expression::Identifier(id) => Some(id.name.as_str()),
                                _ => None,
                            }
                        }
                        _ => None,
                    };
                    if let Some(name) = mutated
                        && as_const_bindings.contains(name)
                    {
                        let line = lines.line_of(usize::try_from(update.span.start)?);
                        findings.push((
                            line,
                            format!(
                                "{rel}:{line}: mutating `as const` binding `{name}` disallowed"
                            ),
                        ));
                    }
                }
                AstKind::CallExpression(call) => {
                    if let Expression::StaticMemberExpression(member) = &call.callee
                        && let Expression::Identifier(id) = &member.object
                        && as_const_bindings.contains(id.name.as_str())
                        && matches!(
                            member.property.name.as_str(),
                            "push"
                                | "pop"
                                | "shift"
                                | "unshift"
                                | "splice"
                                | "sort"
                                | "reverse"
                                | "fill"
                                | "copyWithin"
                        )
                    {
                        let line = lines.line_of(usize::try_from(call.span.start)?);
                        findings.push((
                            line,
                            format!(
                                "{rel}:{line}: mutating `as const` binding `{}` via `.{}()` disallowed",
                                id.name, member.property.name
                            ),
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    findings.sort_by_key(|(line, _)| *line);
    Ok(JsTsAudit {
        findings,
        runtime_exports,
        imported_symbols,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OxlintRcPolicy {
    #[serde(default)]
    js_plugins: Option<serde_json::Value>,
    #[serde(default)]
    rules: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    overrides: Vec<OxlintOverridePolicy>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OxlintOverridePolicy {
    files: Vec<String>,
    #[serde(default)]
    exclude_files: Vec<String>,
    #[serde(default)]
    js_plugins: Option<serde_json::Value>,
    #[serde(default)]
    rules: std::collections::BTreeMap<String, serde_json::Value>,
}

fn rule_is_off(val: &serde_json::Value) -> bool {
    match val {
        serde_json::Value::String(s) => s == "off",
        serde_json::Value::Number(n) => n.as_u64() == Some(0),
        serde_json::Value::Array(arr) => arr.first().is_some_and(rule_is_off),
        _ => false,
    }
}

fn verify_oxlintrc_native_rules(path: &Path) -> Result<()> {
    let raw = std::fs::read_to_string(path)?;
    let cfg: OxlintRcPolicy = serde_json::from_str(&raw)?;
    if cfg.js_plugins.is_some() || cfg.overrides.iter().any(|o| o.js_plugins.is_some()) {
        bail!(".oxlintrc.json must contain zero custom jsPlugins");
    }
    if raw.contains("comments/budget") || raw.contains("eslint-js/") {
        bail!(".oxlintrc.json must not reference custom jsPlugin rules");
    }
    for (name, val) in &cfg.rules {
        if rule_is_off(val) {
            bail!(".oxlintrc.json top-level rule {name} must not be disabled");
        }
    }
    for ov in &cfg.overrides {
        for (name, val) in &ov.rules {
            if rule_is_off(val) {
                bail!(".oxlintrc.json override rule {name} must not be disabled");
            }
        }
    }
    for required in [
        "oxc/no-barrel-file",
        "eslint/no-restricted-globals",
        "eslint/no-restricted-properties",
        "typescript/consistent-type-assertions",
        "typescript/no-non-null-assertion",
        "typescript/no-explicit-any",
        "typescript/ban-ts-comment",
        "typescript/no-restricted-types",
    ] {
        if !cfg.rules.contains_key(required) {
            bail!(".oxlintrc.json must declare native top-level rule {required}");
        }
    }
    let globals = cfg.rules["eslint/no-restricted-globals"].to_string();
    if !globals.contains("\"RegExp\"") {
        bail!(".oxlintrc.json eslint/no-restricted-globals must ban RegExp");
    }
    let props = cfg.rules["eslint/no-restricted-properties"].to_string();
    if !props.contains("\"globalThis\"") || !props.contains("\"RegExp\"") {
        bail!(".oxlintrc.json eslint/no-restricted-properties must ban globalThis.RegExp");
    }
    let has_ts_no_unsafe = cfg.overrides.iter().any(|ov| {
        ov.files.iter().any(|f| f == "**/*.{ts,mts,tsx,astro}")
            && [
                "typescript/no-unsafe-argument",
                "typescript/no-unsafe-assignment",
                "typescript/no-unsafe-call",
                "typescript/no-unsafe-member-access",
                "typescript/no-unsafe-return",
            ]
            .iter()
            .all(|rule| {
                ov.rules.get(*rule) == Some(&serde_json::Value::String("error".to_string()))
            })
    });
    if !has_ts_no_unsafe {
        bail!(
            ".oxlintrc.json must enforce all five typescript/no-unsafe-* rules on **/*.{{ts,mts,tsx,astro}}"
        );
    }
    let has_astro_random = cfg.overrides.iter().any(|ov| {
        ov.files.iter().any(|f| f == "**/*.astro")
            && ov
                .rules
                .get("eslint/no-restricted-properties")
                .is_some_and(|v| {
                    let s = v.to_string();
                    s.contains("\"Math\"") && s.contains("\"random\"")
                })
    });
    if !has_astro_random {
        bail!(".oxlintrc.json must ban Math.random in **/*.astro via native override");
    }
    let has_zero_comments = cfg.overrides.iter().any(|ov| {
        ov.files
            .iter()
            .any(|f| f.contains("astro") && f.contains("mts"))
            && ov.rules.get("eslint/no-warning-comments").is_some_and(|v| {
                let s = v.to_string();
                s.contains("\"terms\":[\"\"]") && s.contains("\"anywhere\"")
            })
    });
    if !has_zero_comments {
        bail!(".oxlintrc.json must enforce native zero comments via eslint/no-warning-comments");
    }
    let has_ajv_ban = cfg.overrides.iter().any(|ov| {
        ov.exclude_files == ["schema-validation.mts"]
            && ov
                .rules
                .get("eslint/no-restricted-imports")
                .is_some_and(|v| {
                    let s = v.to_string();
                    s.contains("\"ajv\"") && s.contains("\"ajv/*\"")
                })
    });
    if !has_ajv_ban {
        bail!(".oxlintrc.json must ban ajv/ajv/* outside schema-validation.mts via excludeFiles");
    }
    Ok(())
}

fn astro_frontmatter(src: &str) -> Option<&str> {
    let rest = src
        .strip_prefix("---\n")
        .or_else(|| src.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---")?;
    Some(&rest[..end])
}

#[test]
fn js_ts_comments_and_restricted_syntax() -> Result<()> {
    let refused = [
        r#"export const isText = (value: unknown): value is string => typeof value === "string";"#,
        "export function check(value: unknown): asserts value is number {",
        r#"  if (typeof value !== "number") throw new Error("not a number");"#,
        "}",
        "export class Box { isEmpty(): this is { size: 0 } { return true; } }",
        "declare const ajv: { compile<T>(schema: object): T };",
        r#"export const unchecked = ajv.compile<{ count: number }>({ type: "object" });"#,
        "declare function take(values: readonly string[]): void;",
        r#"take(["a"] as const);"#,
        "type Fn = () => number;",
        "export type FromAlias = ReturnType<Fn>;",
        "export type Wrapped = Awaited<Promise<number>>;",
    ]
    .join("\n");
    let allowed = [
        "#!/usr/bin/env oxnode",
        "declare const ajv: { compile<T>(schema: object): T };",
        "declare const generated: object;",
        "declare const pending: Promise<number>;",
        "declare function load(): Promise<{ id: string }>;",
        r#"export const inferred = (value: unknown) => typeof value === "string";"#,
        r#"export const viaRef = ajv.compile<{ count: number }>({ $ref: "defs#/definitions/Count" });"#,
        "export const viaGenerated = ajv.compile<{ count: number }>(generated);",
        r#"export const LEVELS = ["low", "high"] as const;"#,
        r#"export const SHAPED = ["low", "high"] as const satisfies readonly string[];"#,
        r#"export function pair() { return ["a", 1] as const; }"#,
        r#"export const arrowPair = () => ["a", 1] as const;"#,
        "export type Loaded = Awaited<ReturnType<typeof load>>;",
        "export type First = Parameters<typeof load>;",
        "export type Value = Awaited<typeof pending>;",
    ]
    .join("\n");
    let ts_type = oxc::span::SourceType::ts();
    let refused_lines: Vec<u32> = check_js_ts_source("refused.mts", &refused, ts_type)?
        .findings
        .into_iter()
        .map(|(line, _)| line)
        .collect();
    if refused_lines != [1, 2, 5, 7, 9, 11, 12] {
        bail!("expected refused lines [1, 2, 5, 7, 9, 11, 12], got {refused_lines:?}");
    }
    let allowed_findings = check_js_ts_source("allowed.mts", &allowed, ts_type)?.findings;
    if !allowed_findings.is_empty() {
        bail!("allowed fixture must produce 0 findings, got {allowed_findings:?}");
    }
    let extra_bad = [
        "// a comment",
        "export const re = /abc/;",
        r#"export { x } from "./x.ts";"#,
    ]
    .join("\n");
    let extra_lines: Vec<u32> = check_js_ts_source("extra.mts", &extra_bad, ts_type)?
        .findings
        .into_iter()
        .map(|(line, _)| line)
        .collect();
    if extra_lines != [1, 2, 3] {
        bail!("expected extra refused lines [1, 2, 3], got {extra_lines:?}");
    }

    let root = repo_root()?;
    verify_oxlintrc_native_rules(&root.join(".oxlintrc.json"))?;

    let pkg_json_raw = std::fs::read_to_string(root.join("package.json"))?;
    let tracked: Vec<String> =
        git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?
            .into_iter()
            .collect();
    let mut violations = Vec::new();
    let mut exports_by_file: std::collections::BTreeMap<String, Vec<(u32, String)>> =
        std::collections::BTreeMap::new();
    let mut imported_by_target: std::collections::BTreeMap<
        String,
        std::collections::BTreeSet<String>,
    > = std::collections::BTreeMap::new();
    let mut wildcard_targets: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    let record_imports =
        |rel: &str,
         imports: Vec<(String, Option<String>)>,
         by_target: &mut std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
         wildcards: &mut std::collections::BTreeSet<String>| {
            let base_dir = Path::new(rel).parent().unwrap_or_else(|| Path::new(""));
            for (spec, sym) in imports {
                let mut normalized = PathBuf::new();
                for comp in base_dir.join(spec).components() {
                    match comp {
                        std::path::Component::CurDir => {}
                        std::path::Component::ParentDir => {
                            normalized.pop();
                        }
                        std::path::Component::Normal(seg) => normalized.push(seg),
                        std::path::Component::RootDir | std::path::Component::Prefix(_) => {}
                    }
                }
                if let Some(target) = codemap::repo::rel_string(&normalized) {
                    match sym {
                        Some(name) => {
                            by_target.entry(target).or_default().insert(name);
                        }
                        None => {
                            wildcards.insert(target);
                        }
                    }
                }
            }
        };
    for rel in &tracked {
        if rel.starts_with("docs/_generated/") {
            continue;
        }
        let abs = root.join(rel);
        if !abs.is_file() {
            continue;
        }
        if rel.ends_with(".astro") {
            let content = std::fs::read_to_string(&abs)?;
            if let Some(frontmatter) = astro_frontmatter(&content) {
                let audit = check_js_ts_source(rel, frontmatter, ts_type)?;
                for (_, msg) in audit.findings {
                    violations.push(msg);
                }
                record_imports(
                    rel,
                    audit.imported_symbols,
                    &mut imported_by_target,
                    &mut wildcard_targets,
                );
            }
            continue;
        }
        let Ok(st) = oxc::span::SourceType::from_path(&abs) else {
            continue;
        };
        let content = std::fs::read_to_string(&abs)?;
        let audit = check_js_ts_source(rel, &content, st)?;
        for (_, msg) in audit.findings {
            violations.push(msg);
        }
        record_imports(
            rel,
            audit.imported_symbols,
            &mut imported_by_target,
            &mut wildcard_targets,
        );
        let is_internal_lib = (rel == "schema-validation.mts"
            || rel.starts_with("scripts/")
            || rel.starts_with("components/scripts/")
            || rel.starts_with(".claude/hooks/"))
            && !rel.ends_with(".cases.mts")
            && !rel.ends_with(".client.ts")
            && !rel.ends_with("/index.mts")
            && !rel.ends_with(".generated.mts")
            && rel != ".claude/hooks/generate.mts"
            && rel != ".claude/hooks/render.mts"
            && !pkg_json_raw.contains(rel);
        if is_internal_lib && !audit.runtime_exports.is_empty() {
            exports_by_file.insert(rel.clone(), audit.runtime_exports);
        }
    }
    for (rel, exports) in exports_by_file {
        if wildcard_targets.contains(&rel) {
            continue;
        }
        let used = imported_by_target.get(&rel);
        for (line, name) in exports {
            if !used.is_some_and(|set| set.contains(&name)) {
                violations.push(format!(
                    "{rel}:{line}: unused runtime export `{name}` (not imported by any tracked TS/MTS/Astro file)"
                ));
            }
        }
    }
    if !violations.is_empty() {
        bail!(
            "JS/TS/Astro AST policy violations:\n{}",
            violations.join("\n")
        );
    }
    Ok(())
}

#[test]
fn js_ts_restricted_syntax_rejects_escape_hatches_aliases_and_casts() -> Result<()> {
    let cases = [
        (
            "import { a as b } from \"./x.ts\";\n",
            "import rename alias",
        ),
        (
            "import type { A as B } from \"./x.ts\";\n",
            "import rename alias",
        ),
        ("const a = 1; export { a as b };\n", "export rename alias"),
        ("export { a } from \"./x.ts\";\n", "re-export"),
        (
            "const a = 1; // oxlint-disable-line\n",
            "comment disallowed",
        ),
        (
            "function isStr(x: unknown): x is string { return typeof x === \"string\"; }\n",
            "TSTypePredicate",
        ),
        ("const re = /abc/;\n", "regex literal"),
        (
            "const x: unknown = 1; const y = x as string;\n",
            "type assertion `as T`",
        ),
        (
            "const x: string | undefined = \"a\"; const y = x!;\n",
            "non-null assertion",
        ),
        (
            "foo([\"a\"] as const);\n",
            "inline `as const` in call argument",
        ),
        (
            "const xs: readonly string[] = [\"a\"] as const;\n",
            "redundant `as const`",
        ),
        (
            "const o = { kind: \"command\" as const };\n",
            "property `as const`",
        ),
        (
            "let xs = [\"a\"] as const;\n",
            "`as const` on mutable binding disallowed",
        ),
        (
            "function f() { const local = [\"a\"] as const; return local; }\n",
            "non-module-level `as const` binding disallowed",
        ),
        (
            "const xs = [\"a\"] as const; xs.push(\"b\");\n",
            "mutating `as const` binding `xs` via `.push()` disallowed",
        ),
        (
            "const obj = { count: 1 } as const; obj.count = 2;\n",
            "mutating `as const` binding `obj` disallowed",
        ),
        (
            "const v = ajv.compile<Foo>({ type: \"object\" });\n",
            "inline object schema passed to compile<T>()",
        ),
        ("type R = ReturnType<Foo>;\n", "must wrap typeof"),
    ];
    for (source, expected) in cases {
        let audit = check_js_ts_source("case.mts", source, oxc::span::SourceType::ts())?;
        if !audit.findings.iter().any(|(_, msg)| msg.contains(expected)) {
            bail!(
                "expected `{expected}` finding for `{source}`, got {:?}",
                audit.findings
            );
        }
    }
    let exported = check_js_ts_source(
        "dead.ts",
        "export const unusedValue = 1;\n",
        oxc::span::SourceType::ts(),
    )?;
    if !exported
        .runtime_exports
        .iter()
        .any(|(_, name)| name == "unusedValue")
    {
        bail!("expected runtime_exports to capture `unusedValue`");
    }
    Ok(())
}

#[test]
fn no_untyped_json_get_in_src() -> Result<()> {
    let root = repo_root()?;
    let live_src = git_live_files(
        root,
        &["ls-files", "-co", "--exclude-standard", "-z", "src/"],
    )?;
    let mut violations = Vec::new();
    for rel in live_src.iter().filter(|p| p.ends_with(".rs")) {
        let text = std::fs::read_to_string(root.join(rel))?;
        for (idx, line) in text.lines().enumerate() {
            if line.contains(".get(\"") {
                violations.push(format!("{rel}:{}: untyped .get(\"...\") lookup", idx + 1));
            }
        }
    }
    if !violations.is_empty() {
        bail!(
            "untyped JSON string-key .get(\"...\") found in src/:\n{}",
            violations.join("\n")
        );
    }
    Ok(())
}

#[test]
fn no_private_host_paths_or_local_plans_in_tracked_files() -> Result<()> {
    let root = repo_root()?;
    let live_files = git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    let needles = [
        (concat!("/", "Users/"), true),
        (concat!("/", "home/"), true),
        (concat!("C:\\", "Users\\"), false),
    ];
    let has_host_path = |line: &str, needle: &str, posix_root: bool| -> bool {
        line.match_indices(needle).any(|(pos, _)| {
            if !posix_root || pos == 0 {
                return true;
            }
            let prev = line.as_bytes().get(pos.saturating_sub(1)).copied();
            !matches!(
                prev,
                Some(b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'-' | b'.')
            )
        })
    };
    if !has_host_path(
        concat!("path=\"/", "Users/alice/repo\""),
        needles[0].0,
        true,
    ) || !has_host_path(concat!("file:///", "home/bob/repo"), needles[1].0, true)
        || has_host_path(
            concat!(
                "\"public/app/features/",
                "home/AlertsIncidents/shiftTiming.ts\""
            ),
            needles[1].0,
            true,
        )
        || has_host_path(
            concat!(
                "\"public/app/features/admin/",
                "Users/UsersTable.test.tsx\""
            ),
            needles[0].0,
            true,
        )
    {
        bail!("host-path boundary matcher self-check failed");
    }
    let mut violations = Vec::new();
    for rel in &live_files {
        if rel.starts_with(".claude/plans/") {
            violations.push(format!("{rel}: local plan file must not be tracked"));
            continue;
        }
        let full = root.join(rel);
        if !full.is_file() {
            continue;
        }
        let bytes = std::fs::read(&full)?;
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        for (idx, line) in text.lines().enumerate() {
            for (needle, posix_root) in needles {
                if has_host_path(line, needle, posix_root) {
                    violations.push(format!(
                        "{rel}:{}: private host path marker {needle:?}",
                        idx + 1
                    ));
                }
            }
        }
    }
    if !violations.is_empty() {
        bail!(
            "private host paths or tracked local plans found:\n{}",
            violations.join("\n")
        );
    }
    Ok(())
}

#[test]
fn claude_rules_match_codemap_boundaries() -> Result<()> {
    let root = repo_root()?;
    let config: codemap::repo::Config =
        toml::from_str(&std::fs::read_to_string(root.join(".codemap.toml"))?)?;
    let rust_rule = std::fs::read_to_string(root.join(".claude/rules/rust.md"))?;
    let mut issues = Vec::new();
    for boundary in &config.boundaries {
        for path in boundary.from.iter().chain(boundary.deny.iter()) {
            if !rust_rule.contains(path.as_str()) {
                issues.push(format!(
                    ".claude/rules/rust.md omits boundary path {path:?} from .codemap.toml rule {:?}",
                    boundary.name
                ));
            }
        }
    }
    let agents_md = std::fs::read_to_string(root.join("AGENTS.md"))?;
    if agents_md.contains(concat!("/", "delete-comment")) {
        issues.push("AGENTS.md must not reference user-private slash command".to_string());
    }
    if !agents_md.contains("examples/") {
        issues.push("AGENTS.md must document examples/ doc comments".to_string());
    }
    if !issues.is_empty() {
        bail!("repo rule/config contradictions:\n{}", issues.join("\n"));
    }
    Ok(())
}

#[test]
fn git_hygiene_modes_attributes_and_ignores() -> Result<()> {
    let root = repo_root()?;
    let listed = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root)
        .output()?;
    if !listed.status.success() {
        bail!("git ls-files -z failed");
    }
    let tracked: Vec<String> = String::from_utf8(listed.stdout)?
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    let mut issues = Vec::new();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for rel in &tracked {
            let full = root.join(rel);
            if !full.is_file() {
                continue;
            }
            let mode = std::fs::metadata(&full)?.permissions().mode() & 0o777;
            if (mode & 0o044) != 0o044 {
                issues.push(format!("{rel}: overly restrictive disk mode {mode:04o}"));
            }
        }
    }

    let stage = Command::new("git")
        .args(["ls-files", "--stage"])
        .current_dir(root)
        .output()?;
    if !stage.status.success() {
        bail!("git ls-files --stage failed");
    }
    let mut launcher_count = 0usize;
    for line in String::from_utf8(stage.stdout)?.lines() {
        let Some((meta, path)) = line.split_once('\t') else {
            continue;
        };
        let is_launcher = path.ends_with("/ast-codemap/scripts/codemap");
        if is_launcher {
            launcher_count += 1;
            let mode = meta.split_whitespace().next().unwrap_or("");
            if mode != "100755" {
                issues.push(format!("{path}: expected git mode 100755, got {mode:?}"));
            }
        }
    }
    if launcher_count == 0 {
        issues.push("found no tracked scripts/codemap launcher files".to_string());
    }

    let schema_paths: Vec<&str> = tracked
        .iter()
        .map(String::as_str)
        .filter(|p| p.starts_with("schemas/") && p.ends_with(".schema.json"))
        .collect();
    if schema_paths.is_empty() {
        issues.push("found no tracked schemas/**/*.schema.json files".to_string());
    } else {
        let mut attr_cmd = Command::new("git");
        attr_cmd
            .args(["check-attr", "linguist-generated", "--"])
            .args(&schema_paths)
            .current_dir(root);
        let attr_out = attr_cmd.output()?;
        if !attr_out.status.success() {
            bail!("git check-attr failed");
        }
        for line in String::from_utf8(attr_out.stdout)?.lines() {
            if !line.ends_with(": true") && !line.ends_with(": set") {
                issues.push(format!("missing linguist-generated attr: {line}"));
            }
        }
    }

    let attrs_text = std::fs::read_to_string(root.join(".gitattributes"))?;
    for line in attrs_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(pattern) = trimmed.split_whitespace().next() else {
            continue;
        };
        let matched = if pattern == "*" {
            !tracked.is_empty()
        } else if pattern.contains('/') {
            let matcher = globset::GlobBuilder::new(pattern)
                .literal_separator(true)
                .build()?
                .compile_matcher();
            tracked.iter().any(|p| matcher.is_match(p))
        } else {
            let matcher = globset::GlobBuilder::new(pattern)
                .literal_separator(false)
                .build()?
                .compile_matcher();
            tracked.iter().any(|p| {
                matcher.is_match(p)
                    || Path::new(p)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| matcher.is_match(n))
            })
        };
        if !matched {
            issues.push(format!(
                ".gitattributes pattern {pattern:?} matches zero tracked files"
            ));
        }
    }

    let gitignore = std::fs::read_to_string(root.join(".gitignore"))?;
    for required in [".claude/plans/", "**/scripts/codemap-bin*"] {
        if !gitignore.lines().any(|line| line.trim() == required) {
            issues.push(format!(".gitignore missing required entry {required:?}"));
        }
    }

    if !issues.is_empty() {
        bail!("git hygiene issues:\n{}", issues.join("\n"));
    }
    Ok(())
}

#[test]
fn cargo_and_fuzz_metadata_and_pins_are_consistent() -> Result<()> {
    #[derive(Deserialize)]
    struct WorkspaceSection {
        lints: Option<toml::Value>,
    }
    #[derive(Deserialize)]
    struct WorkspaceInherit {
        workspace: Option<bool>,
    }
    #[derive(Deserialize)]
    struct CargoManifest {
        package: CargoPackage,
        #[serde(default)]
        dependencies: std::collections::BTreeMap<String, DepSpec>,
        workspace: Option<WorkspaceSection>,
        lints: Option<toml::Value>,
        profile: Option<ProfileSection>,
    }
    #[derive(Deserialize)]
    struct ProfileSection {
        dev: Option<DevProfile>,
    }
    #[derive(Deserialize)]
    struct DevProfile {
        debug: Option<toml::Value>,
    }
    #[derive(Deserialize)]
    struct XtaskManifest {
        package: CargoPackage,
        lints: Option<WorkspaceInherit>,
    }
    #[derive(Deserialize)]
    struct CargoPackage {
        version: String,
        #[serde(rename = "rust-version")]
        rust_version: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum DepSpec {
        Version(String),
        Table {
            version: Option<String>,
            #[serde(default)]
            features: Vec<String>,
        },
    }
    #[derive(Deserialize)]
    struct CargoLock {
        package: Vec<CargoLockPackage>,
    }
    #[derive(Deserialize)]
    struct CargoLockPackage {
        name: String,
        version: String,
    }

    let root = repo_root()?;
    let root_manifest: CargoManifest =
        toml::from_str(&std::fs::read_to_string(root.join("Cargo.toml"))?)?;
    let fuzz_manifest: CargoManifest =
        toml::from_str(&std::fs::read_to_string(root.join("fuzz/Cargo.toml"))?)?;
    let fuzz_lock: CargoLock =
        toml::from_str(&std::fs::read_to_string(root.join("fuzz/Cargo.lock"))?)?;
    let mut issues = Vec::new();

    match &root_manifest.package.rust_version {
        Some(rv) => {
            let parts: Vec<&str> = rv.split('.').collect();
            let exact = parts.len() == 3
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
            if !exact {
                issues.push(format!(
                    "Cargo.toml rust-version must be exact X.Y.Z, got {rv:?}"
                ));
            }
        }
        None => issues.push("Cargo.toml missing package.rust-version".to_string()),
    }

    if fuzz_manifest.package.rust_version != root_manifest.package.rust_version {
        issues.push(format!(
            "fuzz/Cargo.toml rust-version {:?} != root {:?}",
            fuzz_manifest.package.rust_version, root_manifest.package.rust_version
        ));
    }
    let dev_debug = root_manifest
        .profile
        .as_ref()
        .and_then(|profile| profile.dev.as_ref())
        .and_then(|dev| dev.debug.as_ref());
    if dev_debug != Some(&toml::Value::Boolean(false)) {
        issues.push(format!(
            "Cargo.toml [profile.dev] must set debug = false (the test profile inherits it), got {dev_debug:?}"
        ));
    }
    let workspace_lints = root_manifest
        .workspace
        .as_ref()
        .and_then(|w| w.lints.as_ref());
    if workspace_lints.is_none() || fuzz_manifest.lints.as_ref() != workspace_lints {
        issues.push(
            "fuzz/Cargo.toml [lints] must match root Cargo.toml [workspace.lints]".to_string(),
        );
    }
    let xtask_manifest: XtaskManifest =
        toml::from_str(&std::fs::read_to_string(root.join("xtask/Cargo.toml"))?)?;
    if xtask_manifest.package.rust_version != root_manifest.package.rust_version {
        issues.push(format!(
            "xtask/Cargo.toml rust-version {:?} != root {:?}",
            xtask_manifest.package.rust_version, root_manifest.package.rust_version
        ));
    }
    if xtask_manifest.lints.as_ref().and_then(|l| l.workspace) != Some(true) {
        issues.push("xtask/Cargo.toml must inherit [lints] workspace = true".to_string());
    }

    let fuzz_self_version = fuzz_lock
        .package
        .iter()
        .find(|p| p.name == "ast-codemap")
        .map(|p| p.version.as_str());
    if fuzz_self_version != Some(root_manifest.package.version.as_str()) {
        issues.push(format!(
            "fuzz/Cargo.lock ast-codemap version {fuzz_self_version:?} != root {:?}",
            root_manifest.package.version
        ));
    }

    let prerelease_waivers = [("tower-lsp-server", "0.24.0-rc.1")];
    for (name, spec) in &root_manifest.dependencies {
        if name == "tokio"
            && let DepSpec::Table { features, .. } = spec
            && features.iter().any(|f| f == "macros")
        {
            issues.push(
                "Cargo.toml tokio dependency must not enable unused \"macros\" feature".to_string(),
            );
        }
        let version = match spec {
            DepSpec::Version(v) => Some(v.as_str()),
            DepSpec::Table { version, .. } => version.as_deref(),
        };
        if let Some(ver) = version
            && (ver.contains("-rc") || ver.contains("-alpha") || ver.contains("-beta"))
            && !prerelease_waivers.contains(&(name.as_str(), ver))
        {
            issues.push(format!(
                "Cargo.toml dependency {name} = {ver:?} is an untracked prerelease"
            ));
        }
    }

    let fuzz_yml = std::fs::read_to_string(root.join(".github/workflows/fuzz.yml"))?;
    if fuzz_yml.contains("install nightly ") {
        issues.push(".github/workflows/fuzz.yml must not install unpinned nightly".to_string());
    }
    let nightly_pin = fuzz_yml
        .lines()
        .find_map(|line| line.trim().strip_prefix("NIGHTLY: nightly-"));
    let valid_pin = nightly_pin.is_some_and(|date| {
        let parts: Vec<&str> = date.trim().split('-').collect();
        parts.len() == 3
            && parts[0].len() == 4
            && parts[1].len() == 2
            && parts[2].len() == 2
            && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()))
    });
    if !valid_pin {
        issues.push(format!(
            ".github/workflows/fuzz.yml must pin NIGHTLY: nightly-YYYY-MM-DD, found {nightly_pin:?}"
        ));
    }

    let workflows_dir = root.join(".github/workflows");
    for entry in std::fs::read_dir(&workflows_dir)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("yml") {
            continue;
        }
        let text = std::fs::read_to_string(&path)?;
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let has_permissions = text.starts_with("permissions:") || text.contains("\npermissions:");
        let has_concurrency = text.starts_with("concurrency:") || text.contains("\nconcurrency:");
        if !has_permissions {
            issues.push(format!("{rel}: missing top-level permissions:"));
        }
        if !has_concurrency {
            issues.push(format!("{rel}: missing top-level concurrency:"));
        }
    }

    if !issues.is_empty() {
        bail!(
            "Cargo/fuzz/workflow metadata consistency failures:\n{}",
            issues.join("\n")
        );
    }
    Ok(())
}

fn rust_policy_call_callee<'a>(node: tree_sitter::Node<'a>, source: &'a str) -> Option<&'a str> {
    let fn_node = node.child_by_field_name("function")?;
    if fn_node.kind() == "generic_function" {
        return fn_node
            .child_by_field_name("function")?
            .utf8_text(source.as_bytes())
            .ok();
    }
    fn_node.utf8_text(source.as_bytes()).ok()
}

fn rust_policy_is_fallible_callee(callee: &str) -> bool {
    let compact: String = callee.chars().filter(|c| !c.is_whitespace()).collect();
    [
        "serde_json::from_str",
        "serde_json::from_slice",
        "serde_json::from_reader",
        "serde_json::from_value",
        "toml::from_str",
        "fs::read_to_string",
        "fs::read",
        "fs::metadata",
        "fs::write",
        "fs::remove_file",
        "fs::rename",
        "fs::create_dir_all",
    ]
    .iter()
    .any(|suffix| {
        compact == *suffix
            || compact == format!("std::{suffix}")
            || compact.ends_with(&format!("::{suffix}"))
    })
}

fn rust_policy_in_test_or_drop(node: tree_sitter::Node<'_>, source: &str) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        if parent.kind() == "impl_item"
            && parent
                .child_by_field_name("trait")
                .and_then(|t| t.utf8_text(source.as_bytes()).ok())
                == Some("Drop")
        {
            return true;
        }
        if matches!(parent.kind(), "mod_item" | "function_item") {
            let mut sibling = parent.prev_named_sibling();
            while let Some(attr) = sibling {
                if attr.kind() != "attribute_item" {
                    break;
                }
                if let Ok(text) = attr.utf8_text(source.as_bytes()) {
                    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                    if compact.contains("cfg(test)") || compact == "#[test]" {
                        return true;
                    }
                }
                sibling = attr.prev_named_sibling();
            }
        }
        current = parent.parent();
    }
    false
}

fn rust_policy_let_is_wildcard(node: tree_sitter::Node<'_>, source: &str) -> bool {
    if let Some(pat) = node.child_by_field_name("pattern") {
        return pat.utf8_text(source.as_bytes()).ok() == Some("_");
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|c| c.utf8_text(source.as_bytes()).ok() == Some("_"))
}

#[test]
fn rust_and_launcher_policy_invariants() -> Result<()> {
    let root = repo_root()?;
    let live_rs = git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    let mut parser = tree_sitter::Parser::new();
    let rust_lang: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
    parser.set_language(&rust_lang)?;
    let mut violations = Vec::new();
    for rel in live_rs.iter().filter(|p| p.ends_with(".rs")) {
        let content = std::fs::read_to_string(root.join(rel))?;
        let Some(tree) = parser.parse(&content, None) else {
            bail!("tree-sitter-rust failed to parse {rel}");
        };
        let is_src = rel.starts_with("src/");
        if is_src
            && let Some(name) = Path::new(rel).file_name().and_then(|n| n.to_str())
            && matches!(
                name,
                "shared.rs" | "common.rs" | "utils.rs" | "util.rs" | "helpers.rs" | "misc.rs"
            )
        {
            violations.push(format!(
                "{rel}: generic Rust module name {name:?} hides ownership; name the module after the domain it owns"
            ));
        }
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            let line = node.start_position().row + 1;
            match node.kind() {
                "attribute_item" | "inner_attribute_item" => {
                    let mut cursor = node.walk();
                    if let Some(attr) = node
                        .named_children(&mut cursor)
                        .find(|c| c.kind() == "attribute")
                        && attr
                            .named_child(0)
                            .and_then(|n| n.utf8_text(content.as_bytes()).ok())
                            == Some("allow")
                    {
                        violations.push(format!("{rel}:{line}: Rust allow attribute disallowed"));
                    }
                }
                "use_declaration" => {
                    let mut cursor = node.walk();
                    if node
                        .named_children(&mut cursor)
                        .any(|c| c.kind() == "visibility_modifier")
                    {
                        violations.push(format!("{rel}:{line}: Rust pub use re-export disallowed"));
                    }
                }
                "use_as_clause" => {
                    if let Some(alias) = node
                        .child_by_field_name("alias")
                        .and_then(|n| n.utf8_text(content.as_bytes()).ok())
                        && alias != "_"
                    {
                        violations.push(format!("{rel}:{line}: Rust use rename alias disallowed"));
                    }
                }
                "type_cast_expression" => {
                    violations.push(format!("{rel}:{line}: Rust `as` cast disallowed"));
                }
                "let_declaration"
                    if is_src
                        && rust_policy_let_is_wildcard(node, &content)
                        && !rust_policy_in_test_or_drop(node, &content)
                        && node.child_by_field_name("value").is_some_and(|v| {
                            matches!(v.kind(), "call_expression" | "await_expression")
                        }) =>
                {
                    violations.push(format!(
                        "{rel}:{line}: silent error/result discard via `let _ =` disallowed"
                    ));
                }
                "call_expression" if is_src && !rust_policy_in_test_or_drop(node, &content) => {
                    if let Some(fn_node) = node.child_by_field_name("function")
                        && fn_node.kind() == "field_expression"
                        && let Some(method) = fn_node
                            .child_by_field_name("field")
                            .and_then(|f| f.utf8_text(content.as_bytes()).ok())
                        && matches!(
                            method,
                            "unwrap_or_default" | "unwrap_or" | "unwrap_or_else" | "ok"
                        )
                        && let Some(receiver) = fn_node.child_by_field_name("value")
                        && receiver.kind() == "call_expression"
                        && let Some(callee) = rust_policy_call_callee(receiver, &content)
                        && rust_policy_is_fallible_callee(callee)
                    {
                        violations.push(format!(
                            "{rel}:{line}: swallowing `{callee}` errors via `.{method}(...)` disallowed"
                        ));
                    }
                }
                _ => {}
            }
            let mut cursor = node.walk();
            let children: Vec<tree_sitter::Node<'_>> = node.named_children(&mut cursor).collect();
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        }
    }
    for host in ["claude", "codex", "antigravity", "hermes"] {
        let launcher = format!("{host}/ast-codemap/scripts/codemap");
        let codemap_sh = std::fs::read_to_string(root.join(&launcher))?;
        if codemap_sh.contains("HOME:-/tmp") {
            violations.push(format!("{launcher}: unsafe /tmp HOME fallback"));
        }
        if codemap_sh.contains("wget") && codemap_sh.contains("--header=\"Authorization") {
            violations.push(format!(
                "{launcher}: wget must not send Authorization header across redirects"
            ));
        }
        if codemap_sh.contains("is_fresh") || !codemap_sh.contains("cargo build --release --locked")
        {
            violations.push(format!(
                "{launcher}: let locked Cargo builds determine source freshness"
            ));
        }
    }
    for rel in [
        ".github/workflows/ci.yml",
        ".github/workflows/release.yml",
        ".github/workflows/installers.yml",
    ] {
        let wf = std::fs::read_to_string(root.join(rel))?;
        if wf.contains("windows-") || wf.contains("pc-windows") || wf.contains("unknown-linux-") {
            violations.push(format!("{rel}: ast-codemap targets must be macOS only"));
        }
    }
    let blume_config = std::fs::read_to_string(root.join("blume.config.ts"))?;
    if blume_config.contains("code lenses") {
        violations.push("blume.config.ts: must not claim unimplemented code lenses".to_string());
    }
    let payload_table = std::fs::read_to_string(root.join("components/PayloadTable.astro"))?;
    if payload_table.contains("--limit 15") {
        violations.push(
            "components/PayloadTable.astro: must read widgets.hubs.limit instead of hardcoding --limit 15"
                .to_string(),
        );
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct TsConfigFile {
        #[serde(default)]
        extends: Option<String>,
        #[serde(default)]
        exclude: Vec<String>,
        compiler_options: std::collections::BTreeMap<String, serde_json::Value>,
    }
    let tsconfig: TsConfigFile =
        serde_json::from_str(&std::fs::read_to_string(root.join("tsconfig.json"))?)?;
    for (flag, expected) in [
        ("strict", true),
        ("noImplicitAny", true),
        ("skipLibCheck", false),
        ("allowJs", false),
        ("checkJs", false),
        ("verbatimModuleSyntax", true),
        ("erasableSyntaxOnly", true),
        ("noPropertyAccessFromIndexSignature", true),
        ("noUncheckedIndexedAccess", true),
        ("exactOptionalPropertyTypes", true),
        ("allowImportingTsExtensions", true),
        ("noUnusedLocals", true),
        ("noUnusedParameters", true),
    ] {
        if tsconfig.compiler_options.get(flag) != Some(&serde_json::Value::Bool(expected)) {
            violations.push(format!(
                "tsconfig.json: compilerOptions.{flag} must be {expected}"
            ));
        }
    }
    for forbidden in ["paths", "baseUrl", "esModuleInterop"] {
        if tsconfig.compiler_options.contains_key(forbidden) {
            violations.push(format!(
                "tsconfig.json: forbidden or deprecated compilerOptions.{forbidden}"
            ));
        }
    }
    if tsconfig.extends.is_some() {
        violations.push(
            "tsconfig.json: must not extend another config; the root tsconfig is the only one"
                .to_string(),
        );
    }
    let types_are_explicit = match tsconfig.compiler_options.get("types") {
        Some(serde_json::Value::Array(types)) => types
            .iter()
            .all(|entry| matches!(entry, serde_json::Value::String(name) if name != "*")),
        _ => false,
    };
    if !types_are_explicit {
        violations.push(
            "tsconfig.json: compilerOptions.types must list each global type package and never \"*\""
                .to_string(),
        );
    }
    for entry in &tsconfig.exclude {
        if !git_ignores_exclude_entry(root, entry)? {
            violations.push(format!(
                "tsconfig.json: exclude entry {entry} names a path git does not ignore; a project file outside the program gets no type check"
            ));
        }
    }
    for path in &git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])? {
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.starts_with("tsconfig") && name.ends_with(".json") && path != "tsconfig.json" {
            violations.push(format!(
                "{path}: a second tsconfig is disallowed; the root tsconfig.json type-checks every project file"
            ));
        }
    }
    let tsrs_schema_path = root.join("node_modules/tsrs/schemas/tsconfig.schema.json");
    if tsrs_schema_path.exists() {
        #[derive(Deserialize)]
        struct TsrsOptionMeta {
            #[serde(default)]
            deprecated: bool,
        }
        #[derive(Deserialize)]
        struct TsrsCompilerOptionsSchema {
            properties: std::collections::BTreeMap<String, TsrsOptionMeta>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct TsrsSchemaDefinitions {
            compiler_options: TsrsCompilerOptionsSchema,
        }
        #[derive(Deserialize)]
        struct TsrsTsconfigSchema {
            definitions: TsrsSchemaDefinitions,
        }
        let tsrs_schema: TsrsTsconfigSchema =
            serde_json::from_str(&std::fs::read_to_string(&tsrs_schema_path)?)?;
        for option in tsconfig.compiler_options.keys() {
            if tsrs_schema
                .definitions
                .compiler_options
                .properties
                .get(option)
                .is_some_and(|meta| meta.deprecated)
            {
                violations.push(format!(
                    "tsconfig.json: compilerOptions.{option} is marked deprecated in tsrs tsconfig.schema.json"
                ));
            }
        }
    }
    #[derive(Deserialize)]
    struct RootPackageScripts {
        scripts: std::collections::BTreeMap<String, String>,
    }
    let root_pkg_raw = std::fs::read_to_string(root.join("package.json"))?;
    let root_pkg: RootPackageScripts = serde_json::from_str(&root_pkg_raw)?;
    for (name, expected) in [
        ("typecheck", "tsrs -p . --noEmit"),
        ("check:ruff", "ruff check --ignore-noqa"),
        (
            "check:pyright",
            "cargo run --locked -p xtask --bin hermes-imports && pyright --warnings",
        ),
    ] {
        if root_pkg.scripts.get(name).map(String::as_str) != Some(expected) {
            violations.push(format!("package.json: scripts.{name} must be `{expected}`"));
        }
    }
    if !root_pkg
        .scripts
        .get("lint")
        .is_some_and(|lint| lint.starts_with("TSRS_FAST=0 oxlint "))
    {
        violations.push(
            "package.json: scripts.lint must start with `TSRS_FAST=0 oxlint `, so the lint run and `tsrs --noEmit` check in one mode"
                .to_string(),
        );
    }
    if root_pkg
        .scripts
        .values()
        .any(|script| script.split_whitespace().any(|token| token == "--fast"))
    {
        violations.push("package.json: `tsrs --fast` escape hatch disallowed".to_string());
    }
    if root_pkg_raw
        .split_whitespace()
        .any(|token| token == "--no-ignore")
    {
        violations.push(
            "package.json: bare `--no-ignore` walks dependency/build trees; use `--no-ignore=cli`"
                .to_string(),
        );
    }
    let gitignore_raw = std::fs::read_to_string(root.join(".gitignore"))?;
    if !gitignore_raw.lines().any(|line| line.trim() == ".scratch/") {
        violations.push(".gitignore must ignore `.scratch/`".to_string());
    }
    if !std::fs::read_to_string(root.join(".githooks/pre-commit"))?.contains(".scratch/*") {
        violations.push("pre-commit must reject staged scratch files".to_string());
    }
    let schemas_pkg_raw = std::fs::read_to_string(root.join("schemas/package.json"))?;
    if schemas_pkg_raw.contains("\"typescript\"") {
        violations.push("schemas/package.json must not declare typescript".to_string());
    }
    let schemas_lock_raw = std::fs::read_to_string(root.join("schemas/package-lock.json"))?;
    if schemas_lock_raw.contains("\"node_modules/typescript\"") {
        violations.push(
            "schemas/package-lock.json must not pull transitive typescript (use native ts-json-schema-generator)"
                .to_string(),
        );
    }
    if !violations.is_empty() {
        bail!("policy invariant violations:\n{}", violations.join("\n"));
    }
    Ok(())
}

fn collect_cli_integration_targets(tests_dir: &Path) -> Result<Vec<String>> {
    let mut targets = Vec::new();
    for entry in std::fs::read_dir(tests_dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            bail!("non-UTF-8 entry in tests/: {}", path.display());
        };
        if file_type.is_file() && name_str.ends_with(".rs") {
            targets.push(format!("tests/{name_str}"));
        } else if file_type.is_dir() {
            match std::fs::metadata(path.join("main.rs")) {
                Ok(meta) if meta.is_file() => targets.push(format!("tests/{name_str}/main.rs")),
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }
    }
    targets.sort();
    Ok(targets)
}

fn find_rust_glob_imports(
    rel: &str,
    content: &str,
    parser: &mut tree_sitter::Parser,
) -> Result<Vec<String>> {
    let Some(tree) = parser.parse(content, None) else {
        bail!("tree-sitter-rust failed to parse {rel}");
    };
    let mut violations = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.kind() == "use_wildcard" {
            let line = node.start_position().row + 1;
            violations.push(format!("{rel}:{line}: wildcard glob import disallowed"));
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    Ok(violations)
}

#[test]
fn tests_has_single_cli_integration_target() -> Result<()> {
    let root = repo_root()?;
    let targets = collect_cli_integration_targets(&root.join("tests"))?;
    if targets != vec!["tests/cli/main.rs".to_string()] {
        bail!("ADR-0017 allows only tests/cli/main.rs as an integration target, found {targets:?}");
    }
    Ok(())
}

#[test]
fn no_glob_imports_in_rust_tests() -> Result<()> {
    let root = repo_root()?;
    let live_rs = git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into())?;
    let mut violations = Vec::new();
    for rel in live_rs.iter().filter(|p| p.ends_with(".rs")) {
        let content = std::fs::read_to_string(root.join(rel))?;
        violations.extend(find_rust_glob_imports(rel, &content, &mut parser)?);
    }
    if !violations.is_empty() {
        bail!("Rust glob imports disallowed:\n{}", violations.join("\n"));
    }
    Ok(())
}

#[test]
fn adr_0017_guards_reject_extra_test_targets_and_glob_imports() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tests_dir = dir.path().join("tests");
    std::fs::create_dir_all(tests_dir.join("cli"))?;
    std::fs::write(tests_dir.join("cli/main.rs"), "fn main() {}\n")?;
    let valid = collect_cli_integration_targets(&tests_dir)?;
    if valid != vec!["tests/cli/main.rs".to_string()] {
        bail!("expected single cli target, got {valid:?}");
    }

    std::fs::write(tests_dir.join("extra.rs"), "#[test] fn extra() {}\n")?;
    std::fs::create_dir_all(tests_dir.join("other"))?;
    std::fs::write(tests_dir.join("other/main.rs"), "fn main() {}\n")?;
    let with_extras = collect_cli_integration_targets(&tests_dir)?;
    if with_extras
        != vec![
            "tests/cli/main.rs".to_string(),
            "tests/extra.rs".to_string(),
            "tests/other/main.rs".to_string(),
        ]
    {
        bail!("expected extra integration targets to be detected, got {with_extras:?}");
    }

    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into())?;
    for bad in [
        "use super::*;\n",
        "use std::collections::{self, *};\n",
        "#[cfg(test)]\nmod tests {\n    use crate::foo::*;\n}\n",
    ] {
        let hits = find_rust_glob_imports("probe.rs", bad, &mut parser)?;
        if hits.is_empty() {
            bail!("expected glob import guard to reject:\n{bad}");
        }
    }
    let clean = find_rust_glob_imports(
        "clean.rs",
        "use std::path::{Path, PathBuf};\nfn mul(a: usize, b: usize) -> usize { a * b }\n",
        &mut parser,
    )?;
    if !clean.is_empty() {
        bail!("unexpected glob import finding on clean code: {clean:?}");
    }
    Ok(())
}
