use crate::support::Fixture;
use crate::support::typescript;
use anyhow::Result;
use anyhow::bail;
use codemap::generated::antigravity_hooks::AntigravityInjectStep;
use codemap::generated::antigravity_hooks::AntigravityPostInvocationOutput;
use codemap::generated::antigravity_hooks::AntigravityPreInvocationOutput;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseDecision;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseOutput;
use tempfile::TempDir;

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
            serde_json::json!([first, {"TypeName":"review", "Role":" ", "Prompt":"Inspect"}]),
            AntigravityPreToolUseDecision::Deny,
        ),
        (
            serde_json::json!([first, {"TypeName":"review", "Role":"reader", "Prompt":" "}]),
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
        if !output.status.success() || !output.stderr.is_empty() || reply.decision != Some(expected)
        {
            bail!(
                "unexpected subagent decision for {agents}: {reply:?}, stderr={}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
    for (args, expected) in [
        (
            serde_json::json!({
                "TypeName":"browser",
                "Role":"Disposable Recovery QA",
                "Prompt":"Inspect src/a.ts and useA",
                "Model":"flash",
                "Workspace":"inherit",
                "FutureFlag":true
            }),
            AntigravityPreToolUseDecision::Allow,
        ),
        (
            serde_json::json!({
                "TypeName":"research",
                "Role":"Codebase Researcher",
                "Prompt":"Inspect src/b.ts",
                "Model":"inherit"
            }),
            AntigravityPreToolUseDecision::Allow,
        ),
        (
            serde_json::json!({"TypeName":" ", "Role":"Codebase Researcher", "Prompt":"Inspect src/a.ts"}),
            AntigravityPreToolUseDecision::Deny,
        ),
        (
            serde_json::json!({"TypeName":"research", "Role":" ", "Prompt":"Inspect src/a.ts"}),
            AntigravityPreToolUseDecision::Deny,
        ),
        (
            serde_json::json!({"TypeName":"research", "Role":"Codebase Researcher", "Prompt":" \t "}),
            AntigravityPreToolUseDecision::Deny,
        ),
        (
            serde_json::json!({"TypeName":"research", "Role":"Codebase Researcher"}),
            AntigravityPreToolUseDecision::Deny,
        ),
        (
            serde_json::json!({"Subagents":[], "TypeName":"research", "Role":"Codebase Researcher", "Prompt":"Inspect src/a.ts"}),
            AntigravityPreToolUseDecision::Deny,
        ),
        (serde_json::json!({}), AntigravityPreToolUseDecision::Deny),
    ] {
        let output = f.codemap(
            &["hook", "--agent", "antigravity", "pre-edit"],
            &serde_json::to_string(&serde_json::json!({
                "hookEventName":"PreToolUse", "cwd":root, "conversationId":"single", "stepIdx":0,
                "artifactDirectoryPath":artifacts.path(),
                "toolCall":{"id":"delegate-single", "name":"invoke_subagent", "args":args}
            }))?,
        )?;
        let reply: AntigravityPreToolUseOutput = serde_json::from_slice(&output.stdout)?;
        if !output.status.success() || !output.stderr.is_empty() || reply.decision != Some(expected)
        {
            bail!(
                "unexpected single-subagent decision for {args}: {reply:?}, stderr={}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
    let drained = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName":"PostInvocation", "cwd":root, "conversationId":"single",
            "artifactDirectoryPath":artifacts.path(), "invocationNum":0, "initialNumSteps":1
        }))?,
    )?;
    let drained_out: AntigravityPostInvocationOutput = serde_json::from_slice(&drained.stdout)?;
    let drained_text = drained_out
        .inject_steps
        .iter()
        .filter_map(|step| match step {
            AntigravityInjectStep::SystemMessage(m) => Some(m.system_message.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    if !drained_text.contains("src/a.ts") || !drained_text.contains("useA") {
        bail!("flat invoke_subagent must queue canonical owner context, got: {drained_text}");
    }

    let drift_artifacts = TempDir::new()?;
    let drift_out = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName":"PreToolUse", "cwd":root, "conversationId":"drift", "stepIdx":0,
            "artifactDirectoryPath":drift_artifacts.path(),
            "toolCall":{"id":"delegate-drift", "name":"invoke_subagent", "args":{"delegation":{"agent":"browser","task":"Inspect src/a.ts"}}}
        }))?,
    )?;
    let drift_reply: AntigravityPreToolUseOutput = serde_json::from_slice(&drift_out.stdout)?;
    if !drift_out.status.success()
        || !drift_out.stderr.is_empty()
        || drift_reply.decision != Some(AntigravityPreToolUseDecision::Allow)
    {
        bail!("unrecognized invoke_subagent shape must fail open, got {drift_reply:?}");
    }
    let drift_post = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName":"PostInvocation", "cwd":root, "conversationId":"drift",
            "artifactDirectoryPath":drift_artifacts.path(), "invocationNum":0, "initialNumSteps":1
        }))?,
    )?;
    let drift_drained: AntigravityPostInvocationOutput =
        serde_json::from_slice(&drift_post.stdout)?;
    let drift_msg = match drift_drained.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("unrecognized invoke_subagent shape must queue warning, got {other:?}"),
    };
    if !drift_msg.contains("unrecognized wire shape") {
        bail!("expected unrecognized wire shape warning, got: {drift_msg}");
    }

    let broken = typescript()?;
    let broken_root = broken.root()?;
    let broken_artifacts = TempDir::new()?;
    broken.write(".codemap.toml", "exclude = [")?;
    let broken_out = broken.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName":"PreToolUse", "cwd":broken_root, "conversationId":"broken-cfg", "stepIdx":0,
            "artifactDirectoryPath":broken_artifacts.path(),
            "toolCall":{
                "id":"delegate-broken",
                "name":"invoke_subagent",
                "args":{"TypeName":"browser", "Role":"Disposable Recovery QA", "Prompt":"Inspect src/a.ts", "Model":"flash"}
            }
        }))?,
    )?;
    let broken_reply: AntigravityPreToolUseOutput = serde_json::from_slice(&broken_out.stdout)?;
    if !broken_out.status.success()
        || !broken_out.stderr.is_empty()
        || broken_reply.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !broken_reply
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains(".codemap.toml is invalid"))
    {
        bail!(
            "invalid config flat invoke_subagent must deny cleanly, got {broken_reply:?}, stderr={}",
            String::from_utf8_lossy(&broken_out.stderr)
        );
    }
    let broken_post = broken.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName":"PostInvocation", "cwd":broken_root, "conversationId":"broken-cfg",
            "artifactDirectoryPath":broken_artifacts.path(), "invocationNum":0, "initialNumSteps":1
        }))?,
    )?;
    let broken_drained: AntigravityPostInvocationOutput =
        serde_json::from_slice(&broken_post.stdout)?;
    if !broken_drained.inject_steps.is_empty() {
        bail!(
            "invalid config denial must not queue a crash error, got {:?}",
            broken_drained.inject_steps
        );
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
fn antigravity_pre_tool_use_normalizes_gemini_safe_oxcgen_publish_expected_forms() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let artifacts = TempDir::new()?;
    f.json::<serde_json::Value>(&["index"])?;
    let query_sha = crate::support::release::sha256_hex(&root.join("src/db/query.ts"))?;
    let wrong_sha = "0".repeat(64);
    let ok_query = "export const query = () => [];\n";
    let ok_fresh = "export const fresh = 1;\n";
    let bad_ui = "import { query } from \"../db/query\";\nexport const bad = query;\n";
    let run_publish = |id: &str, args: serde_json::Value| -> Result<AntigravityPreToolUseOutput> {
        let payload = serde_json::json!({
            "hookEventName": "PreToolUse", "cwd": root, "conversationId": id,
            "artifactDirectoryPath": artifacts.path(), "stepIdx": 1,
            "toolCall": {
                "id": id, "name": "call_mcp_tool",
                "args": {"ServerName": "oxcgen_oxcgen", "ToolName": "oxcgen_publish", "Arguments": args}
            }
        });
        let out = f.codemap(
            &["hook", "--agent", "antigravity", "pre-edit"],
            &serde_json::to_string(&payload)?,
        )?;
        if !out.status.success() || !out.stderr.is_empty() {
            bail!(
                "oxcgen_publish hook failed for {id}: status={:?} stderr={}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(serde_json::from_slice(&out.stdout)?)
    };

    for (id, args) in [
        (
            "expected-array-ok",
            serde_json::json!({
                "expected": [{"path": "src/db/query.ts", "sha256": query_sha}, {"path": "src/db/fresh.ts", "sha256": null}],
                "artifacts": [{"path": "src/db/query.ts", "content": ok_query}, {"path": "src/db/fresh.ts", "content": ok_fresh}]
            }),
        ),
        (
            "inline-hash-only-ok",
            serde_json::json!({
                "artifacts": [
                    {"path": "src/db/query.ts", "expectedHash": query_sha, "content": ok_query},
                    {"path": "src/db/fresh.ts", "expectedHash": null, "content": ok_fresh}
                ]
            }),
        ),
        (
            "inline-hash-null-expected-ok",
            serde_json::json!({
                "expected": null,
                "artifacts": [{"path": "src/db/query.ts", "expectedHash": query_sha, "content": ok_query}]
            }),
        ),
        (
            "matching-array-and-inline-ok",
            serde_json::json!({
                "expected": [{"path": "src/db/query.ts", "sha256": query_sha}],
                "artifacts": [{"path": "src/db/query.ts", "expectedHash": query_sha, "content": ok_query}]
            }),
        ),
    ] {
        let reply = run_publish(id, args)?;
        if reply.decision != Some(AntigravityPreToolUseDecision::Allow) {
            bail!("{id} must allow valid Gemini-safe oxcgen_publish payload: {reply:?}");
        }
    }

    for (id, args, expected_reason) in [
        (
            "expected-array-boundary",
            serde_json::json!({"expected": [{"path": "src/ui/bad.ts", "sha256": null}], "artifacts": [{"path": "src/ui/bad.ts", "content": bad_ui}]}),
            "ui-no-db",
        ),
        (
            "inline-hash-boundary",
            serde_json::json!({"artifacts": [{"path": "src/ui/bad.ts", "expectedHash": null, "content": bad_ui}]}),
            "ui-no-db",
        ),
        (
            "conflicting-array-and-inline",
            serde_json::json!({"expected": [{"path": "./src/db/query.ts", "sha256": query_sha}], "artifacts": [{"path": "src/db/query.ts", "expectedHash": wrong_sha, "content": ok_query}]}),
            "Conflicting expected source state",
        ),
        (
            "conflicting-map-and-inline",
            serde_json::json!({"expected": {"src/db/query.ts": query_sha}, "artifacts": [{"path": "src/db/query.ts", "expectedHash": null, "content": ok_query}]}),
            "Conflicting expected source state",
        ),
        (
            "duplicate-array-path",
            serde_json::json!({"expected": [{"path": "src/db/query.ts", "sha256": query_sha}, {"path": "./src/db/query.ts", "sha256": query_sha}], "artifacts": [{"path": "src/db/query.ts", "content": ok_query}]}),
            "Duplicate expected source state",
        ),
        (
            "unknown-array-field",
            serde_json::json!({"expected": [{"path": "src/db/fresh.ts", "sha256": null, "extra": 1}], "artifacts": [{"path": "src/db/fresh.ts", "content": ok_fresh}]}),
            "invalid oxcgen_publish request",
        ),
        (
            "missing-sha256-field",
            serde_json::json!({"expected": [{"path": "src/db/fresh.ts"}], "artifacts": [{"path": "src/db/fresh.ts", "content": ok_fresh}]}),
            "invalid oxcgen_publish request",
        ),
        (
            "stale-array-hash",
            serde_json::json!({"expected": [{"path": "src/db/query.ts", "sha256": wrong_sha}], "artifacts": [{"path": "src/db/query.ts", "content": ok_query}]}),
            "Stale source",
        ),
        (
            "stale-null-inline-hash",
            serde_json::json!({"artifacts": [{"path": "src/db/query.ts", "expectedHash": null, "content": ok_query}]}),
            "Stale source",
        ),
    ] {
        let reply = run_publish(id, args)?;
        if reply.decision != Some(AntigravityPreToolUseDecision::Deny)
            || !reply
                .reason
                .as_deref()
                .is_some_and(|r| r.contains(expected_reason))
        {
            bail!("{id} must deny with {expected_reason:?}, got {reply:?}");
        }
    }
    Ok(())
}
