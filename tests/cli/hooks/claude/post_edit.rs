use super::post_diagnostic;
use crate::support::Fixture;
use crate::support::IndexOutput;
use crate::support::typescript;
use anyhow::Context;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::claude_code_hooks::PostToolUseHookInput;
use codemap::generated::claude_code_hooks::PostToolUseHookInputHookEventName;
use codemap::generated::claude_code_hooks::SyncHookJsonOutputHookSpecificOutput;
use codemap::generated::claude_code_tools::FileWriteInput;
use codemap::generated::codex_post_tool_use_input;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInput;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInputHookEventName;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInputPermissionMode;

#[test]
fn post_edit_hook_reports_only_problems_the_edit_introduced() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let _: IndexOutput = f.json(&["index"])?;
    let content = "import { query } from \"../db/query\";\nimport { gone } from \"./missing\";\nimport { n } from \"./nope\";\nexport const view = [query, gone, n];\n";
    let input = PostToolUseHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: root.display().to_string(),
        duration_ms: None,
        effort: None,
        hook_event_name: PostToolUseHookInputHookEventName::PostToolUse,
        mcp_server: None,
        model: None,
        permission_mode: None,
        prompt_id: None,
        session_id: "s1".to_string(),
        tool_input: serde_json::to_value(FileWriteInput {
            content: content.into(),
            file_path: root.join("src/ui/view.ts").display().to_string(),
        })?,
        tool_name: "Write".to_string(),
        tool_response: serde_json::Value::Object(serde_json::Map::new()),
        tool_use_id: "u1".to_string(),
        transcript_path: "/t".to_string(),
    };
    f.write("src/ui/view.ts", content)?;
    let out = f
        .claude_hook("post-edit", &input)?
        .ok_or_else(|| anyhow!("missing post-edit output"))?;
    let context = post_diagnostic(out).context("missing post-edit diagnostics")?;
    if !context.contains("src/ui/view.ts:3: import \"./nope\" does not resolve") {
        bail!("missing new problem in context: {context}");
    }
    if context.contains("./missing") || context.contains("boundary") {
        bail!("pre-existing problems should not be re-reported: {context}");
    }
    if f.claude_hook("post-edit", &input)?.is_none() {
        bail!("an unrepaired write passed on the next turn");
    }
    Ok(())
}

#[test]
fn post_edit_hook_ignores_preexisting_cycles_and_reports_kept_reexports_and_globs() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nimport * as namespace from \"./b\";\nexport { b } from \"./b\";\nexport const a = (): number => b;\nexport const namespaceView = namespace;\nexport function twice(): number {\n  return a() * 2;\n}\n",
    )?;
    let _: IndexOutput = f.json(&["index"])?;
    let path = root.join("src/a.ts");
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nimport * as namespace from \"./b\";\nexport { b } from \"./b\";\nexport const a = (): number => b;\nexport const namespaceView = namespace;\nexport function twice(): number {\n  return a() * 2;\n}\nexport const extra = 2;\n",
    )?;
    let input = serde_json::json!({
        "session_id": "preexisting-findings",
        "transcript_path": "/t",
        "cwd": root,
        "hook_event_name": "PostToolUse",
        "tool_name": "Write",
        "tool_input": {"file_path": path, "content": ""},
        "tool_response": {},
        "tool_use_id": "preexisting-findings-1"
    });
    let Some(out) = f.claude_hook("post-edit", &input)? else {
        bail!("a write that keeps a re-export and a glob import in src/a.ts must be reported");
    };
    let text = serde_json::to_string(&out)?;
    if !text.contains("[codemap/re-export] src/a.ts:3")
        || !text.contains("[codemap/glob-import] src/a.ts:2")
        || text.contains("codemap/cycle")
    {
        bail!(
            "the report must cite the kept re-export and glob import and no pre-existing cycle: {text}"
        );
    }
    Ok(())
}

#[test]
fn post_edit_hook_indexes_what_a_shell_command_wrote() -> Result<()> {
    let f = typescript()?;
    f.json::<serde_json::Value>(&["index"])?;
    f.write("src/from_shell.ts", "export const fromShell = 1;\n")?;
    let reply = f.claude_hook(
        "post-edit",
        &serde_json::json!({
            "session_id": "s1",
            "transcript_path": "/t",
            "cwd": f.root()?,
            "hook_event_name": "PostToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": "echo 'export const fromShell = 1;' > src/from_shell.ts"},
            "tool_response": {},
            "tool_use_id": "u1",
        }),
    )?;
    if reply.is_some() {
        bail!("a shell write names no file, so the hook has nothing to report: {reply:?}");
    }
    let index: serde_json::Value = f.json(&["index"])?;
    if index["index"]["extracted"] != 0 {
        bail!("the hook left src/from_shell.ts for the next command to index: {index}");
    }
    Ok(())
}

#[test]
fn post_edit_shell_deltas_preexisting_indirections() -> Result<()> {
    let f = typescript()?;
    f.json::<serde_json::Value>(&["index"])?;
    let input = |id: &str| {
        serde_json::json!({
            "session_id": "shell-indirection-delta",
            "transcript_path": "/t",
            "cwd": f.repo.path(),
            "hook_event_name": "PostToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": "write src/from_shell.ts"},
            "tool_response": {},
            "tool_use_id": id
        })
    };
    f.write(
        "src/from_shell.ts",
        "export { query } from \"./db/query\";\n",
    )?;
    let first = f.claude_hook("post-edit", &input("shell-indirection-1"))?;
    if first.is_none() {
        bail!("new shell-written re-export was not reported");
    }
    f.write(
        "src/from_shell.ts",
        "export { query } from \"./db/query\";\nexport const extra = 1;\n",
    )?;
    if f.claude_hook("post-edit", &input("shell-indirection-2"))?
        .is_none()
    {
        bail!("a shell edit kept an unrepaired re-export");
    }
    Ok(())
}

#[test]
fn post_edit_reports_a_named_file_that_keeps_a_re_export() -> Result<()> {
    let f = typescript()?;
    f.write("src/legacy.ts", "export { query } from \"./db/query\";\n")?;
    f.json::<serde_json::Value>(&["index"])?;
    f.write(
        "src/legacy.ts",
        "export { query } from \"./db/query\";\nexport const extra = 1;\n",
    )?;
    let named = serde_json::json!({
        "session_id": "named-kept-re-export",
        "transcript_path": "/t",
        "cwd": f.repo.path(),
        "hook_event_name": "PostToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "printf 'export const extra = 1;\\n' >> src/legacy.ts"},
        "tool_response": {},
        "tool_use_id": "named-kept-re-export"
    });
    let Some(out) = f.claude_hook("post-edit", &named)? else {
        bail!("a shell write that keeps a re-export in the file it names must be reported");
    };
    let text = serde_json::to_string(&out)?;
    if !text.contains("codemap/re-export") || !text.contains("src/legacy.ts") {
        bail!("the report must cite the kept re-export: {text}");
    }
    Ok(())
}

#[test]
fn post_edit_deltas_findings_of_files_only_the_sync_discovers() -> Result<()> {
    let input = |cwd: &std::path::Path, tool: &str, id: &str| {
        serde_json::json!({
            "session_id": "sync-discovered-delta",
            "transcript_path": "/t",
            "cwd": cwd,
            "hook_event_name": "PostToolUse",
            "tool_name": tool,
            "tool_input": {"command": "run-the-codemod"},
            "tool_response": {},
            "tool_use_id": id
        })
    };
    let legacy = "import { gone } from \"./missing\";\nexport const legacy = gone;\n";
    let touched = format!("{legacy}export const extra = 1;\n");
    let broken = format!("{touched}import {{ n }} from \"./nope\";\nexport const more = n;\n");
    let introduced_only = |f: &Fixture, tool: &str| -> Result<()> {
        let Some(out) = f.claude_hook("post-edit", &input(f.repo.path(), tool, "new"))? else {
            bail!("{tool}: a newly introduced unresolved import was not reported");
        };
        let text = serde_json::to_string(&out)?;
        if !text.contains("./nope") || text.contains("./missing") {
            bail!("{tool}: expected only the introduced finding: {text}");
        }
        Ok(())
    };

    let committed = typescript()?;
    committed.write("src/legacy.ts", legacy)?;
    committed.commit_all("Ada", "legacy")?;
    committed.json::<serde_json::Value>(&["index"])?;
    committed.write("src/legacy.ts", &touched)?;
    committed.commit_all("Ada", "touched by the command")?;
    if let Some(out) = committed.claude_hook(
        "post-edit",
        &input(committed.repo.path(), "Bash", "committed"),
    )? {
        bail!("a file the command committed re-reported its old findings: {out:?}");
    }
    committed.write("src/legacy.ts", &broken)?;
    committed.commit_all("Ada", "broken by the command")?;
    introduced_only(&committed, "Bash")?;

    let plain = Fixture::new()?;
    std::fs::remove_dir_all(plain.repo.path().join(".git"))?;
    plain.write("src/legacy.ts", legacy)?;
    plain.init()?;
    plain.json::<serde_json::Value>(&["index"])?;
    plain.write("src/legacy.ts", &touched)?;
    if let Some(out) = plain.claude_hook(
        "post-edit",
        &input(plain.repo.path(), "mcp__codemod__run", "plain"),
    )? {
        bail!("a non-git file re-reported its old findings: {out:?}");
    }
    plain.write("src/legacy.ts", &broken)?;
    introduced_only(&plain, "mcp__codemod__run")
}

#[test]
fn post_edit_hooks_index_what_an_mcp_tool_wrote() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let cwd = root.display().to_string();
    let claude = serde_json::json!({
        "session_id": "s1",
        "transcript_path": "/t",
        "cwd": cwd,
        "hook_event_name": "PostToolUse",
        "tool_name": "mcp__filesystem__write_file",
        "tool_input": {"path": "src/from_mcp.ts", "content": "export const x = 1;\n"},
        "tool_response": {},
        "tool_use_id": "u1",
    });
    let codex = PostToolUseCommandInput {
        agent_id: None,
        agent_type: None,
        cwd: cwd.clone(),
        hook_event_name: PostToolUseCommandInputHookEventName::PostToolUse,
        model: "gpt-5.4".to_string(),
        parent_tool_use_id: None,
        permission_mode: PostToolUseCommandInputPermissionMode::Default,
        session_id: "thr_1".to_string(),
        tool_input: serde_json::json!({"path": "src/from_mcp.ts"}),
        tool_name: "mcp__filesystem__write_file".to_string(),
        tool_response: serde_json::Value::Object(serde_json::Map::new()),
        tool_target_is_remote: Some(false),
        tool_use_id: "call_1".to_string(),
        transcript_path: codex_post_tool_use_input::NullableString(None),
        turn_id: "turn_1".to_string(),
        workspace_cwd: None,
        workspace_roots: Vec::new(),
    };
    let antigravity = |name: &str| {
        serde_json::json!({
            "toolCall": {"id": "t", "name": name, "args": {}},
            "stepIdx": 0,
            "hookEventName": "PostToolUse",
            "cwd": cwd,
        })
    };
    let calls: [(&[&str], String); 4] = [
        (&["hook", "post-edit"], serde_json::to_string(&claude)?),
        (
            &["hook", "--agent", "codex", "post-edit"],
            serde_json::to_string(&codex)?,
        ),
        (
            &["hook", "--agent", "antigravity", "post-edit"],
            serde_json::to_string(&antigravity("call_mcp_tool"))?,
        ),
        (
            &["hook", "--agent", "antigravity", "post-edit"],
            serde_json::to_string(&antigravity("mcp_filesystem_write_file"))?,
        ),
    ];
    for (n, (args, input)) in calls.iter().enumerate() {
        f.json::<serde_json::Value>(&["index"])?;
        let written = format!("src/from_mcp_{n}.ts");
        f.write(&written, "export const fromMcp = 1;\n")?;
        let out = f.codemap(args, input)?;
        if !out.status.success() {
            bail!("{args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
        }
        let index: serde_json::Value = f.json(&["index"])?;
        if index["index"]["extracted"] != 0 {
            bail!("{args:?} left {written} for the next command to index: {index}");
        }
    }
    Ok(())
}

#[test]
fn failed_writes_report_partial_changes_without_read_only_batches_claiming_them() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let _: IndexOutput = f.json(&["index"])?;
    let broken = "import { gone } from './absent'; export const partial = [gone];";
    f.write("src/partial.ts", broken)?;
    let batch = serde_json::json!({
        "session_id":"recovery", "transcript_path":"/t", "cwd":root, "hook_event_name":"PostToolBatch",
        "tool_calls":[{"tool_name":"Bash", "tool_input":{"command":"pwd"}, "tool_use_id":"read"},
                      {"tool_name":"AskUserQuestion", "tool_input":{}, "tool_use_id":"question"}]
    });
    assert!(f.claude_hook("post-tool-batch", &batch)?.is_none());
    let mut failure = serde_json::json!({
        "session_id":"recovery", "transcript_path":"/t", "cwd":root, "hook_event_name":"PostToolUseFailure",
        "tool_name":"Bash", "tool_input":{"command":"git status"}, "tool_use_id":"failed", "error":"exit 1"
    });
    assert!(f.claude_hook("post-tool-use-failure", &failure)?.is_none());
    failure["tool_input"]["command"] = "sh ./generate".into();
    let reply = f
        .claude_hook("post-tool-use-failure", &failure)?
        .context("missing partial-write report")?;
    assert!(reply.decision.is_none() && reply.reason.is_none());
    let Some(SyncHookJsonOutputHookSpecificOutput::PostToolUseFailureHookSpecificOutput(out)) =
        reply.hook_specific_output
    else {
        bail!("expected failure context");
    };
    assert!(
        out.additional_context
            .is_some_and(|text| text.contains("./absent"))
    );
    assert_eq!(
        std::fs::read_to_string(root.join("src/partial.ts"))?,
        broken
    );
    assert_eq!(
        f.json::<serde_json::Value>(&["index"])?["index"]["extracted"],
        0
    );
    Ok(())
}
