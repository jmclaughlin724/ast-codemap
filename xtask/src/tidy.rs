use std::{path::Path, process::Command};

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
            "pyrightconfig.json: use target/python/venv and the pinned target/python/hermes-imports packages"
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

#[test]
fn registry_schema_and_cargo_ownership_match_the_release() -> Result<()> {
    let root = repo_root()?;
    let version = crate_version(root)?;
    let schema: serde_json::Value = serde_json::from_slice(&std::fs::read(
        root.join("schemas/manifests/mcp-registry-server.schema.json"),
    )?)?;
    let validator = jsonschema::draft7::options()
        .should_validate_formats(true)
        .build(&schema)?;
    let server: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("server.json"))?)?;
    validator
        .validate(&server)
        .map_err(|error| anyhow!("server.json: {error}"))?;
    let name = server["name"].as_str().context("missing registry name")?;
    let token = format!("mcp-name: {name}");
    if !std::fs::read_to_string(root.join("README.md"))?
        .lines()
        .any(|line| line.trim() == token)
    {
        bail!("missing standalone registry ownership token in README.md");
    }
    let packages = server["packages"]
        .as_array()
        .context("missing registry packages")?;
    if !packages.iter().any(|p| {
        p["registryType"] == "cargo"
            && p["identifier"] == "ast-codemap"
            && p.get("registryBaseUrl")
                .is_none_or(|url| url == "https://crates.io")
    }) || packages.iter().any(|p| p["version"] != version)
    {
        bail!("server.json must identify the crates.io package and pin each package to {version}");
    }
    let icons = server["icons"]
        .as_array()
        .context("missing registry icons")?;
    let release = format!("/v{version}/");
    if icons.is_empty()
        || icons.iter().any(|icon| {
            !icon["src"].as_str().is_some_and(|src| {
                src.contains(&release) && !src.contains("/main/") && !src.contains("/master/")
            })
        })
    {
        bail!("server.json icons must pin release v{version}");
    }
    Ok(())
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

    for doc in [
        "README.md",
        "marketing/tier-1-registries/agent-ecosystems.md",
        "marketing/tier-2-launch/reddit-posts.md",
    ] {
        let text = std::fs::read_to_string(root.join(doc))?;
        let pins: Vec<&str> = ["--branch v", "refs/tags/v"]
            .iter()
            .flat_map(|marker| text.split(marker).skip(1))
            .filter_map(|rest| rest.split_whitespace().next())
            .collect();
        if pins.is_empty() || pins.iter().any(|pin| *pin != version) {
            bail!("{doc} must install plugins from v{version}, found {pins:?}");
        }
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
    Ok(())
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
    let ret = Parser::new(&alloc, src, source_type)
        .with_options(oxc::parser::ParseOptions {
            build_module_record: true,
            ..Default::default()
        })
        .parse();
    if ret.fatal_error {
        bail!("oxc failed to parse {rel}");
    }
    let lines = codemap::facts::Lines::new(src);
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
    let module = ret
        .module_record
        .as_ref()
        .with_context(|| format!("oxc omitted the requested module record for {rel}"))?;
    for entry in &module.local_export_entries {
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
    for entry in &module.import_entries {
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
        if !entry.is_type {
            let spec = entry.module_request.name.as_str();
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
    for entry in &module.indirect_export_entries {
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

fn astro_frontmatter(src: &str) -> Option<&str> {
    let rest = src
        .strip_prefix("---\n")
        .or_else(|| src.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---")?;
    Some(&rest[..end])
}

#[test]
fn js_ts_runtime_imports_keep_only_value_bindings() -> Result<()> {
    let audit = check_js_ts_source(
        "components/view.ts",
        "import type { Props } from './button.ts';
         import type * as Types from './model.ts';
         import { type Theme, Button } from './button.ts';
         import Label from '@ui/label';
         export const view = [Button, Label];",
        oxc::span::SourceType::ts(),
    )?;
    assert_eq!(
        audit.imported_symbols,
        [
            ("./button.ts".into(), Some("Button".into())),
            ("@ui/label".into(), Some("default".into())),
        ]
    );
    Ok(())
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

    let pkg_json_raw = std::fs::read_to_string(root.join("package.json"))?;
    let tracked: Vec<String> =
        git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?
            .into_iter()
            .collect();
    let violations = js_ts_violations(root, &tracked, &pkg_json_raw)?;
    if !violations.is_empty() {
        bail!(
            "JS/TS/Astro AST policy violations:\n{}",
            violations.join("\n")
        );
    }
    Ok(())
}

fn js_ts_violations(root: &Path, tracked: &[String], pkg_json_raw: &str) -> Result<Vec<String>> {
    use codemap::facts::ImportKind;
    use codemap::lang::js::{Resolvers, resolve_specifier};
    use std::collections::{BTreeMap, BTreeSet, HashMap};

    let resolvers = Resolvers::default();
    let resolver = resolvers.of(ImportKind::Static);
    let workspaces = HashMap::new();
    let mut violations = Vec::new();
    let mut exports_by_file = BTreeMap::new();
    let mut imported_by_target: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut wildcard_targets = BTreeSet::new();
    for rel in tracked {
        if rel.starts_with("docs/_generated/") {
            continue;
        }
        let abs = root.join(rel);
        if !abs.is_file() {
            continue;
        }
        let astro = rel.ends_with(".astro");
        let audit = if astro {
            let content = std::fs::read_to_string(&abs)?;
            let Some(frontmatter) = astro_frontmatter(&content) else {
                continue;
            };
            check_js_ts_source(rel, frontmatter, oxc::span::SourceType::ts())?
        } else {
            let Ok(st) = oxc::span::SourceType::from_path(&abs) else {
                continue;
            };
            check_js_ts_source(rel, &std::fs::read_to_string(&abs)?, st)?
        };
        violations.extend(audit.findings.into_iter().map(|(_, msg)| msg));
        for (specifier, symbol) in audit.imported_symbols {
            let (Some(target), false) =
                resolve_specifier(&specifier, &abs, root, resolver, &workspaces)
                    .with_context(|| format!("resolving {specifier} from {rel}"))?
            else {
                continue;
            };
            if let Some(name) = symbol {
                imported_by_target.entry(target).or_default().insert(name);
            } else {
                wildcard_targets.insert(target);
            }
        }
        if astro {
            continue;
        }
        let is_internal_lib = (rel == "schema-validation.mts"
            || rel.starts_with("components/")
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
    Ok(violations)
}

#[test]
fn js_ts_runtime_imports_follow_resolved_targets_including_astro() -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;

    fn check_fixture(root: &Path) -> Result<Vec<String>> {
        let root = root.canonicalize()?;
        std::fs::create_dir(root.join("components"))?;
        let mut files = Vec::new();
        for (rel, content) in [
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"paths":{"@ui/*":["./components/*"]}}}"#,
            ),
            (
                "components/format.ts",
                "export const count = 1;\nexport const price = 2;\nexport const date = 3;\nexport const size = 4;\nexport const unused = 5;",
            ),
            ("components/other.ts", "export const count = 6;"),
            (
                "main.ts",
                "import {count} from './components/format';\nimport {price} from './components/format.js';\nimport {date} from './components/format.ts';\nimport type {unused} from './components/format.ts';",
            ),
            (
                "view.astro",
                "---\nimport {size} from '@ui/format';\n---\n<span>{size}</span>",
            ),
        ] {
            std::fs::write(root.join(rel), content)?;
            files.push(rel.to_owned());
        }
        js_ts_violations(&root, &files, "{}")
    }

    let root = std::env::temp_dir().join(format!("codemap-tidy-imports-{}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&root)?;
    let result = check_fixture(&root);
    std::fs::remove_dir_all(&root)?;
    let violations = result?;
    assert_eq!(violations.len(), 2, "{violations:?}");
    assert!(violations[0].starts_with("components/format.ts:5: unused runtime export `unused`"));
    assert!(violations[1].starts_with("components/other.ts:1: unused runtime export `count`"));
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
fn plugin_launchers_are_tracked_as_executable() -> Result<()> {
    let root = repo_root()?;
    let stage = Command::new("git")
        .args(["ls-files", "--stage", "-z"])
        .current_dir(root)
        .output()?;
    if !stage.status.success() {
        bail!("git ls-files --stage failed");
    }
    let mut launchers = 0usize;
    for record in String::from_utf8(stage.stdout)?.split('\0') {
        let Some((meta, path)) = record.split_once('\t') else {
            continue;
        };
        if !path.ends_with("/ast-codemap/scripts/codemap") {
            continue;
        }
        launchers += 1;
        if !meta.starts_with("100755 ") {
            bail!("{path}: expected git mode 100755, got {meta:?}");
        }
    }
    if launchers != 4 {
        bail!("expected four tracked plugin launchers, found {launchers}");
    }
    Ok(())
}

#[test]
fn fuzz_and_xtask_manifests_follow_the_root_crate() -> Result<()> {
    #[derive(Deserialize)]
    struct Workspace {
        lints: Option<toml::Value>,
    }
    #[derive(Deserialize)]
    struct Package {
        version: String,
        #[serde(rename = "rust-version")]
        rust_version: String,
    }
    #[derive(Deserialize)]
    struct Manifest {
        package: Package,
        workspace: Option<Workspace>,
        lints: Option<toml::Value>,
    }
    let root = repo_root()?;
    let read = |rel: &str| -> Result<Manifest> {
        Ok(toml::from_str(&std::fs::read_to_string(root.join(rel))?)?)
    };
    let main = read("Cargo.toml")?;
    let fuzz = read("fuzz/Cargo.toml")?;
    let xtask = read("xtask/Cargo.toml")?;
    for (rel, manifest) in [("fuzz/Cargo.toml", &fuzz), ("xtask/Cargo.toml", &xtask)] {
        if manifest.package.rust_version != main.package.rust_version {
            bail!("{rel} rust-version differs from the root crate");
        }
    }
    let workspace_lints = main.workspace.and_then(|workspace| workspace.lints);
    if workspace_lints.is_none() || fuzz.lints != workspace_lints {
        bail!("fuzz/Cargo.toml [lints] must match root [workspace.lints]");
    }
    let lock: CargoLock = toml::from_str(&std::fs::read_to_string(root.join("fuzz/Cargo.lock"))?)?;
    if !lock
        .package
        .iter()
        .any(|p| p.name == "ast-codemap" && p.version == main.package.version)
    {
        bail!("fuzz/Cargo.lock does not record the root crate version");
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
                "inner_attribute_item" => {
                    let mut cursor = node.walk();
                    if let Some(attr) = node
                        .named_children(&mut cursor)
                        .find(|c| c.kind() == "attribute")
                        && attr
                            .named_child(0)
                            .and_then(|n| n.utf8_text(content.as_bytes()).ok())
                            == Some("allow")
                    {
                        violations.push(format!(
                            "{rel}:{line}: Rust inner allow attribute disallowed"
                        ));
                    }
                }
                "use_declaration" => {
                    let mut cursor = node.walk();
                    if node.named_children(&mut cursor).any(|c| {
                        c.kind() == "visibility_modifier"
                            && c.utf8_text(content.as_bytes()).ok() != Some("pub")
                    }) {
                        violations.push(format!(
                            "{rel}:{line}: Rust restricted-visibility re-export disallowed"
                        ));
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
    }
    if !violations.is_empty() {
        bail!("policy invariant violations:\n{}", violations.join("\n"));
    }
    Ok(())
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
fn glob_import_guard_rejects_wildcards() -> Result<()> {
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
