use crate::support::Fixture;
use crate::support::IndexOutput;
use crate::support::codemap_bin;
use crate::support::hook_input::claude_pre_edit;
use crate::support::hook_input::claude_session_start;
use crate::support::typescript;
use anyhow::Context;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::claude_code_hooks::CwdChangedHookInput;
use codemap::generated::claude_code_hooks::CwdChangedHookInputHookEventName;
use codemap::generated::claude_code_hooks::ExitReason;
use codemap::generated::claude_code_hooks::FileChangedHookInput;
use codemap::generated::claude_code_hooks::FileChangedHookInputEvent;
use codemap::generated::claude_code_hooks::FileChangedHookInputHookEventName;
use codemap::generated::claude_code_hooks::PostToolUseHookInput;
use codemap::generated::claude_code_hooks::PostToolUseHookInputHookEventName;
use codemap::generated::claude_code_hooks::PreToolUseHookSpecificOutputHookEventName;
use codemap::generated::claude_code_hooks::SessionEndHookInput;
use codemap::generated::claude_code_hooks::SessionEndHookInputHookEventName;
use codemap::generated::claude_code_hooks::SessionStartHookSpecificOutputHookEventName;
use codemap::generated::claude_code_hooks::SyncHookJsonOutput;
use codemap::generated::claude_code_hooks::SyncHookJsonOutputHookSpecificOutput;
use codemap::generated::claude_code_tools::FileWriteInput;
use codemap::generated::codex_post_tool_use_input;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInput;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInputHookEventName;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInputPermissionMode;
use std::io::Write;
use std::process::Command;
use std::process::Stdio;
use tempfile::TempDir;

#[path = "../../../benches/batch.rs"]
mod batch;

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
fn concurrent_session_start_hooks_share_a_new_index() -> Result<()> {
    for _ in 0..20 {
        let f = typescript()?;
        let input = serde_json::to_string(&claude_session_start(&f.root()?, "s1"))?;
        let mut children = Vec::new();
        for action in ["session-start", "history"] {
            let mut child = f
                .isolate(&mut Command::new(codemap_bin()))
                .args(["hook", action])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            child
                .stdin
                .take()
                .ok_or_else(|| anyhow!("missing stdin"))?
                .write_all(input.as_bytes())?;
            children.push(child);
        }
        let mut outputs = Vec::new();
        for child in children {
            let out = child.wait_with_output()?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr));
            }
            outputs.push(out.stdout);
        }
        let briefing: SyncHookJsonOutput = serde_json::from_slice(
            outputs
                .first()
                .ok_or_else(|| anyhow!("no session-start output"))?,
        )?;
        let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(s)) =
            briefing.hook_specific_output
        else {
            bail!("expected SessionStartHookSpecificOutput, got {briefing:?}");
        };
        let context = s.additional_context.unwrap_or_default();
        if !context.contains("codemap indexed 8 source files") {
            bail!("the concurrent session start briefed on a partial index: {context}");
        }
        let after: IndexOutput = f.json(&["index"])?;
        if (after.index.files, after.index.extracted) != (8, 0) {
            bail!(
                "after concurrent hooks the index holds {} files and re-extracted {}",
                after.index.files,
                after.index.extracted
            );
        }
    }
    Ok(())
}

#[test]
fn session_start_hook_describes_the_repo_and_watches_its_configuration() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let out = f
        .claude_hook("session-start", &claude_session_start(&root, "s1"))?
        .ok_or_else(|| anyhow!("missing session-start output"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(s)) =
        out.hook_specific_output
    else {
        bail!("expected SessionStartHookSpecificOutput, got {out:?}");
    };
    if s.hook_event_name != SessionStartHookSpecificOutputHookEventName::SessionStart {
        bail!("unexpected hookEventName: {:?}", s.hook_event_name);
    }
    let context = s.additional_context.as_deref().unwrap_or_default();
    if context.chars().count() > 10_000 {
        bail!("context too long: {}", context.chars().count());
    }
    if !context.contains("codemap indexed 8 source files") {
        bail!("missing count: {context}");
    }
    if !context
        .contains("Import cycles: 1. Boundary violations: 1. Unresolved internal imports: 1.")
    {
        bail!("missing diag counts: {context}");
    }
    let watch: Vec<String> = s.watch_paths.iter().map(|w| w.replace('\\', "/")).collect();
    for rel in [
        ".git/HEAD",
        ".codemap.toml",
        ".github/CODEOWNERS",
        ".gitattributes",
        "package.json",
    ] {
        let expected = root.join(rel).display().to_string().replace('\\', "/");
        if !watch.contains(&expected) {
            bail!("{rel} not in {watch:?}");
        }
    }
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

fn post_diagnostic(reply: SyncHookJsonOutput) -> Option<String> {
    assert!(reply.decision.is_none() && reply.reason.is_none());
    match reply.hook_specific_output? {
        SyncHookJsonOutputHookSpecificOutput::PostToolUseHookSpecificOutput(post) => {
            post.additional_context
        }
        _ => None,
    }
}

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
fn inventory_full_sync_preserves_pending_findings_and_delivery() -> Result<()> {
    for intervening in [false, true] {
        let f = Fixture::new()?;
        let root = f.root()?;
        f.write("entry.ts", "export const x = 1;\n")?;
        f.init()?;
        f.json::<IndexOutput>(&["index"])?;
        let db = codemap::repo::Repo::require(&root)?.db_path;
        let text = "import './missing';\nexport const x = 2;\n";
        f.write("entry.ts", text)?;
        if intervening {
            f.json::<IndexOutput>(&["index"])?;
        }
        f.json::<IndexOutput>(&["index", "--full"])?;
        let meta = |key| -> Result<Option<String>> {
            let snapshot = codemap::store::Store::open_snapshot(&db)?;
            codemap::store::get_meta(snapshot.conn(), key)
        };
        assert!(meta("pending_findings")?.is_some_and(|s| s.contains("./missing")));
        let input: PostToolUseHookInput = serde_json::from_value(serde_json::json!({
            "session_id":"full-sync", "transcript_path":"/t", "cwd":root, "hook_event_name":"PostToolUse", "tool_name":"Write", "tool_input":{"file_path":root.join("entry.ts"),"content":text},"tool_response":{}, "tool_use_id":"writer-1"
        }))?;
        let response = f.claude_hook("post-edit", &input)?;
        assert!(serde_json::to_string(&response)?.contains("./missing"));
        let receipt = meta("finding_receipts")?.context("no receipt")?;
        f.json::<IndexOutput>(&["index", "--full"])?;
        assert_eq!(meta("finding_receipts")?, Some(receipt));
        f.write("entry.ts", "export const x = 3;\n")?;
        f.json::<IndexOutput>(&["index", "--full"])?;
        assert!(meta("pending_findings")?.is_none());
        assert!(meta("finding_receipts")?.is_none());
    }
    Ok(())
}

#[test]
fn post_edit_reports_findings_an_earlier_sync_indexed() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let _: IndexOutput = f.json(&["index"])?;
    let input = serde_json::json!({
        "session_id": "earlier-sync",
        "transcript_path": "/t",
        "cwd": root,
        "hook_event_name": "PostToolUse",
        "tool_name": "Write",
        "tool_input": {"file_path": root.join("src/ui/view.ts"), "content": ""},
        "tool_response": {},
        "tool_use_id": "earlier-sync-1"
    });
    let with = |specifier: &str| {
        format!(
            "import {{ query }} from \"../db/query\";\nimport {{ gone }} from \"./missing\";\nimport {{ n }} from \"{specifier}\";\nexport const view = [query, gone, n];\n"
        )
    };
    let fixed = "import { query } from \"../db/query\";\nimport { gone } from \"./missing\";\nexport const view = [query, gone];\n";

    let db = root.join(format!(
        ".codemap/index-v{}.sqlite3",
        codemap::store::SCHEMA_VERSION
    ));
    let connection = rusqlite::Connection::open(db)?;
    connection.execute_batch(
        "CREATE TRIGGER interrupt_publication BEFORE INSERT ON meta
         WHEN NEW.key = 'pending_findings' BEGIN SELECT RAISE(ABORT, 'interrupted publication'); END;"
    )?;
    f.write("src/ui/view.ts", &with("./nope"))?;
    let failed = f.codemap(&["index"], "")?;
    if failed.status.success()
        || !String::from_utf8_lossy(&failed.stderr).contains("interrupted publication")
    {
        bail!("failed publication did not stop the index");
    }
    connection.execute_batch("DROP TRIGGER interrupt_publication")?;
    let _: IndexOutput = f.json(&["index"])?;
    let mut input: PostToolUseHookInput = serde_json::from_value(input)?;
    let mut write: FileWriteInput = serde_json::from_value(input.tool_input)?;
    write.content = with("./nope");
    input.tool_input = serde_json::to_value(&write)?;
    let mut foreign = input.clone();
    foreign.session_id = "foreign".into();
    foreign.tool_use_id = "foreign-write".into();
    let mut control: FileWriteInput = serde_json::from_value(foreign.tool_input)?;
    control.file_path = "src/control.ts".into();
    control.content.clear();
    f.write(&control.file_path, &control.content)?;
    foreign.tool_input = serde_json::to_value(control)?;
    if f.claude_hook("post-edit", &foreign)?.is_some() {
        bail!("a different writer inherited a pending diagnostic");
    }
    let mut read = foreign.clone();
    read.tool_name = "Bash".into();
    let mut bash = codemap::generated::claude_code_tools::BashInput {
        command: String::new(),
        allowed_domains: Vec::new(),
        dangerously_disable_sandbox: None,
        description: None,
        run_in_background: None,
        timeout: None,
    };
    let extractors = codemap::lang::Extractors::new()?;
    let post_edit = |event: &PostToolUseHookInput| -> Result<Option<SyncHookJsonOutput>> {
        let raw = codemap::hooks::run_raw_with_extractors(
            codemap::hooks::HookAgent::Claude,
            codemap::hooks::Action::PostEdit,
            &serde_json::to_string(event)?,
            &extractors,
        )?;
        if raw.is_empty() {
            return Ok(None);
        }
        Ok(Some(serde_json::from_str(&raw)?))
    };
    for command in [
        "pwd",
        "git status",
        "git status -s",
        "git status --short",
        "git status --porcelain",
        "git diff",
        "git diff --stat",
        "git diff -U1 HEAD -- src",
        "git -C . diff --unified=0 -- src",
        "git -C . status --short",
        "git diff --cached --name-only -- src/control.ts",
        "cat src/control.ts",
    ] {
        read.tool_use_id = format!("foreign-{command}");
        bash.command = command.into();
        read.tool_input = serde_json::to_value(&bash)?;
        if post_edit(&read)?.is_some() {
            bail!("foreign {command} received an unclaimed finding");
        }
    }
    for command in [
        "git diff --output=src/report",
        "git diff -U1 --output src/report",
    ] {
        read.tool_use_id = format!("write-{command}");
        read.session_id = read.tool_use_id.clone();
        bash.command = command.into();
        read.tool_input = serde_json::to_value(&bash)?;
        if !post_edit(&read)?
            .and_then(post_diagnostic)
            .is_some_and(|reason| reason.contains("cannot attribute"))
        {
            bail!("{command} was treated as a read");
        }
    }
    bash.command = "git diff --stat && sh ./change-files".into();
    read.tool_input = serde_json::to_value(&bash)?;
    read.tool_use_id = "status-and-mutation".into();
    read.session_id = read.tool_use_id.clone();
    if !post_edit(&read)?
        .and_then(post_diagnostic)
        .is_some_and(|reason| reason.contains("cannot attribute"))
    {
        bail!("a read-only prefix masked an opaque shell command");
    }
    bash.command = "git status --short && sh ./change-files".into();
    read.tool_input = serde_json::to_value(&bash)?;
    read.session_id = "short-status-and-mutation".into();
    if !post_edit(&read)?
        .and_then(post_diagnostic)
        .is_some_and(|reason| reason.contains("cannot attribute"))
    {
        bail!("status masked an opaque shell command");
    }
    read.tool_input = serde_json::to_value(std::collections::BTreeMap::from([("title", "Test")]))?;
    for name in [
        "mcp__github__create_issue",
        "mcp__codex_apps__github_create_issue",
    ] {
        read.tool_name = name.into();
        read.tool_use_id = format!("foreign-{name}");
        if post_edit(&read)?.is_some() {
            bail!("a remote issue received an unclaimed finding");
        }
    }
    read.tool_name = "mcp__other__create_issue".into();
    read.tool_use_id = "ambiguous-issue".into();
    read.session_id = read.tool_use_id.clone();
    if !post_edit(&read)?
        .and_then(post_diagnostic)
        .is_some_and(|reason| reason.contains("cannot attribute"))
    {
        bail!("an unknown server inherited GitHub's classification");
    }
    read.tool_name = "mcp__oxcgen__oxcgen_inspect".into();
    read.tool_use_id = "foreign-inspect".into();
    read.tool_input = serde_json::to_value(std::collections::BTreeMap::from([("kind", "doctor")]))?;
    if post_edit(&read)?.is_some() {
        bail!("foreign inspection received an unclaimed finding");
    }
    let mut opaque = input.clone();
    opaque.tool_name = "mcp__codemod__run".into();
    opaque.tool_input = serde_json::Value::Object(serde_json::Map::new());
    let response = f.claude_hook("post-edit", &opaque)?;
    if !serde_json::to_string(&response)?.contains("cannot attribute") {
        bail!("an opaque operation consumed or ignored unclaimed changes");
    }
    connection.execute_batch(
        "CREATE TRIGGER interrupt_receipt BEFORE INSERT ON meta
         WHEN NEW.key = 'finding_receipts' BEGIN SELECT RAISE(ABORT, 'interrupted receipt'); END;",
    )?;
    let failed = f.codemap(
        &["hook", "--agent", "claude", "post-edit"],
        &serde_json::to_string(&input)?,
    )?;
    if failed.status.success()
        || !String::from_utf8_lossy(&failed.stderr).contains("interrupted receipt")
    {
        bail!("failed receipt write must not acknowledge the edit");
    }
    connection.execute_batch("DROP TRIGGER interrupt_receipt")?;
    let Some(out) = f.claude_hook("post-edit", &input)? else {
        bail!("an index run before the hook hid the newly introduced unresolved import");
    };
    let text = serde_json::to_string(&out)?;
    if !text.contains("src/ui/view.ts:3: import \\\"./nope\\\" does not resolve")
        || text.contains("./missing")
    {
        bail!("expected only the introduced finding: {text}");
    }
    if f.claude_hook("post-edit", &input)?.is_none() {
        bail!("a delivered but unrepaired finding disappeared");
    }
    if f.claude_hook("post-edit", &foreign)?.is_some() {
        bail!("a foreign event after delivery received the writer's finding");
    }
    let compact = |session: &str| {
        f.claude_hook(
            "pre-compact",
            &serde_json::json!({
                "session_id": session, "transcript_path": "/t", "cwd": root,
                "hook_event_name": "PreCompact", "trigger": "auto", "custom_instructions": null
            }),
        )
    };
    opaque.tool_use_id = "next-turn".into();
    if f.claude_hook("post-edit", &opaque)?.is_some() {
        bail!("an unrelated operation repeated a delivered finding");
    }
    compact(&opaque.session_id)?;
    if f.claude_hook("post-edit", &opaque)?.is_none() {
        bail!("a later context lost the owner's unresolved finding");
    }

    let mut replacement = input.clone();
    replacement.session_id = "replacement".into();
    replacement.tool_use_id = "same-path".into();
    write.content = with("./next");
    replacement.tool_input = serde_json::to_value(&write)?;
    f.write("src/ui/view.ts", &write.content)?;
    let _: IndexOutput = f.json(&["index"])?;
    let stale = f.claude_hook("post-edit", &input)?;
    if !stale
        .and_then(post_diagnostic)
        .is_some_and(|reason| reason.contains("cannot attribute") && !reason.contains("./next"))
    {
        bail!("an earlier writer claimed bytes from a later operation");
    }
    let mut path_only = input.clone();
    path_only.tool_name = "mcp__editor__modify_file".into();
    path_only.tool_input = serde_json::to_value(std::collections::BTreeMap::from([(
        "path",
        "src/ui/view.ts",
    )]))?;
    for writer in ["path-only-a", "path-only-b"] {
        path_only.session_id = writer.into();
        path_only.tool_use_id = writer.into();
        if !f
            .claude_hook("post-edit", &path_only)?
            .and_then(post_diagnostic)
            .is_some_and(|reason| reason.contains("cannot attribute") && reason.contains("./next"))
        {
            bail!("a path-only callback hid or claimed a concurrent edit");
        }
    }
    let response = serde_json::to_string(&f.claude_hook("post-edit", &replacement)?)?;
    if !response.contains("./next") || response.contains("./nope") {
        bail!("the replacement writer inherited a stale finding: {response}");
    }
    if f.claude_hook("post-edit", &opaque)?.is_some() {
        bail!("the previous owner retained a receipt for different bytes");
    }
    if f.claude_hook("post-edit", &foreign)?.is_some() {
        bail!("writer-first delivery leaked to the control");
    }
    opaque.session_id = replacement.session_id;
    compact(&opaque.session_id)?;
    if f.claude_hook("post-edit", &opaque)?.is_none() {
        bail!("the replacement writer lost the finding");
    }
    f.write("src/ui/view.ts", fixed)?;
    if f.claude_hook("post-edit", &opaque)?.is_some() {
        bail!("the repaired bytes still blocked their writer");
    }
    let _: IndexOutput = f.json(&["index"])?;
    f.write("src/ui/view.ts", &with("./other"))?;
    let _: IndexOutput = f.json(&["index"])?;
    f.write("src/ui/view.ts", fixed)?;
    if let Some(out) = f.claude_hook("post-edit", &input)? {
        bail!("a finding fixed before the hook ran was reported: {out:?}");
    }
    Ok(())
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

#[test]
fn hooks_do_nothing_outside_a_git_work_tree() -> Result<()> {
    let f = Fixture::new()?;
    let elsewhere = TempDir::new()?;
    let out = f.claude_hook(
        "session-start",
        &claude_session_start(elsewhere.path(), "s1"),
    )?;
    if out.is_some() {
        bail!("hook outside git repo must be silent, got {out:?}");
    }
    Ok(())
}

#[test]
fn session_start_preserves_hubs_and_mcp_guidance_with_many_manifests() -> Result<()> {
    let f = typescript()?;
    for i in 0..30 {
        f.write(
            &format!("fixtures/demo-{i:02}/package.json"),
            &format!(
                r#"{{"name":"demo-{i:02}","scripts":{{"build":"echo {i}","test":"echo {i}"}}}}"#
            ),
        )?;
    }
    f.commit_all("Ada", "add 30 manifests")?;
    let root = f.root()?;
    let out = f
        .claude_hook("session-start", &claude_session_start(&root, "s-fix"))?
        .ok_or_else(|| anyhow!("missing session-start output"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(s)) =
        out.hook_specific_output
    else {
        bail!("expected SessionStartHookSpecificOutput: {out:?}");
    };
    let ctx = s.additional_context.as_deref().unwrap_or_default();
    if ctx.chars().count() > 2_400 {
        bail!(
            "SessionStart must stay <= 2400 chars, got {}: {ctx}",
            ctx.chars().count()
        );
    }
    if !ctx.contains("Most depended-on files:")
        || !ctx.contains("Import cycles: 1.")
        || !ctx.contains("repo_map(")
        || !ctx.contains("coverage_complete")
        || !ctx.contains("selection_complete")
        || !ctx.contains("changed_not_indexed")
        || !ctx.contains("more manifests")
    {
        bail!("SessionStart missing expected sections: {ctx}");
    }
    Ok(())
}

#[test]
fn claude_non_context_hooks_emit_empty_stdout_and_post_edit_fails_nonzero() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;

    let fc_in = FileChangedHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: root.display().to_string(),
        effort: None,
        event: FileChangedHookInputEvent::Change,
        file_path: root.join(".codemap.toml").display().to_string(),
        hook_event_name: FileChangedHookInputHookEventName::FileChanged,
        model: None,
        permission_mode: None,
        prompt_id: None,
        session_id: "s-empty".to_string(),
        transcript_path: "/tmp/t".to_string(),
    };
    let fc_out = f.codemap(&["hook", "file-changed"], &serde_json::to_string(&fc_in)?)?;
    if !fc_out.status.success() || !fc_out.stdout.is_empty() {
        bail!(
            "Claude FileChanged must exit 0 with empty stdout, got status={:?} stdout={}",
            fc_out.status.code(),
            String::from_utf8_lossy(&fc_out.stdout)
        );
    }

    let hist_out = f.codemap(
        &["hook", "history"],
        &serde_json::to_string(&claude_session_start(&root, "s-empty"))?,
    )?;
    if !hist_out.status.success() || !hist_out.stdout.is_empty() {
        bail!(
            "Claude History must exit 0 with empty stdout, got status={:?} stdout={}",
            hist_out.status.code(),
            String::from_utf8_lossy(&hist_out.stdout)
        );
    }

    let end_in = SessionEndHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: root.display().to_string(),
        effort: None,
        hook_event_name: SessionEndHookInputHookEventName::SessionEnd,
        model: None,
        permission_mode: None,
        prompt_id: None,
        reason: ExitReason::Other,
        session_id: "s-empty".to_string(),
        transcript_path: "/tmp/t".to_string(),
    };
    let end_out = f.codemap(&["hook", "session-end"], &serde_json::to_string(&end_in)?)?;
    if !end_out.status.success() || !end_out.stdout.is_empty() {
        bail!(
            "Claude SessionEnd must exit 0 with empty stdout, got status={:?} stdout={}",
            end_out.status.code(),
            String::from_utf8_lossy(&end_out.stdout)
        );
    }

    let bad_claude_post = f.codemap(&["hook", "post-edit"], "{not json")?;
    if bad_claude_post.status.success() {
        bail!("Claude post-edit must report malformed input to the host");
    }
    let bad_codex_post = f.codemap(&["hook", "--agent", "codex", "post-edit"], "{not json")?;
    if bad_codex_post.status.success() {
        bail!("Codex post-edit must exit nonzero on invalid input so onFailure: block triggers");
    }
    Ok(())
}

#[test]
fn claude_file_changed_filters_paths_and_cwd_changed_skips_same_repo() -> Result<()> {
    let f = typescript()?;
    f.write(".gitignore", "node_modules/\ntarget/\n")?;
    f.write("src/sub/inner.ts", "export const inner = 1;\n")?;
    f.commit_all("Ada", "ignore build output")?;
    let root = f.root()?;
    let file_changed = |path: &std::path::Path| -> Result<std::process::Output> {
        let input = FileChangedHookInput {
            agent_id: None,
            agent_type: None,
            context_window: None,
            cwd: root.display().to_string(),
            effort: None,
            event: FileChangedHookInputEvent::Change,
            file_path: path.display().to_string(),
            hook_event_name: FileChangedHookInputHookEventName::FileChanged,
            model: None,
            permission_mode: None,
            prompt_id: None,
            session_id: "s-filter".to_string(),
            transcript_path: "/tmp/t".to_string(),
        };
        f.codemap(&["hook", "file-changed"], &serde_json::to_string(&input)?)
    };
    let cwd_changed =
        |old: &std::path::Path, new: &std::path::Path| -> Result<std::process::Output> {
            let input = CwdChangedHookInput {
                agent_id: None,
                agent_type: None,
                context_window: None,
                cwd: new.display().to_string(),
                effort: None,
                hook_event_name: CwdChangedHookInputHookEventName::CwdChanged,
                model: None,
                new_cwd: new.display().to_string(),
                old_cwd: old.display().to_string(),
                permission_mode: None,
                prompt_id: None,
                session_id: "s-filter".to_string(),
                transcript_path: "/tmp/t".to_string(),
            };
            f.codemap(&["hook", "cwd-changed"], &serde_json::to_string(&input)?)
        };
    let expect_silent = |label: &str, out: &std::process::Output| -> Result<()> {
        if !out.status.success() || !out.stdout.is_empty() {
            bail!(
                "{label} must exit 0 with empty stdout, got status={:?} stdout={} stderr={}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(())
    };

    let session = f
        .claude_hook("session-start", &claude_session_start(&root, "s-filter"))?
        .ok_or_else(|| anyhow!("missing session-start output"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(s)) =
        session.hook_specific_output
    else {
        bail!("expected SessionStartHookSpecificOutput, got {session:?}");
    };
    if s.watch_paths.is_empty() {
        bail!("SessionStart must watch the repository configuration");
    }
    for path in &s.watch_paths {
        if std::path::Path::new(path).is_dir() {
            bail!("SessionStart watchPaths must list files only, got directory {path}");
        }
    }
    let baseline: IndexOutput = f.json(&["index"])?;
    if baseline.index.files == 0 {
        bail!("the fixture index must hold source files before FileChanged runs");
    }

    f.write("node_modules/pkg/package.json", "{\"name\":\"pkg\"}\n")?;
    f.write("target/debug/out.ts", "export const out = 1;\n")?;
    f.write(".ignore", "vendor/\n")?;
    f.write("vendor/package.json", "{}")?;
    f.write("src/.ignore", "hidden/\n")?;
    f.write("src/hidden/tsconfig.json", "{}")?;
    for (n, unrelated) in [
        "src/a.ts",
        "target/debug/out.ts",
        "node_modules/pkg/package.json",
        "vendor/package.json",
        "src/hidden/tsconfig.json",
    ]
    .iter()
    .enumerate()
    {
        let fresh = format!("src/fresh_{n}.ts");
        f.write(&fresh, "export const fresh = 1;\n")?;
        expect_silent(
            &format!("FileChanged on {unrelated}"),
            &file_changed(&root.join(unrelated))?,
        )?;
        let after: IndexOutput = f.json(&["index"])?;
        if after.index.extracted == 0 {
            bail!("FileChanged on {unrelated} synced the index, so {fresh} was already extracted");
        }
    }

    f.write(
        "package.json",
        r#"{"name":"fixture","packageManager":"pnpm@9.0.0","scripts":{"test":"vitest","lint":"oxlint"}}"#,
    )?;
    f.commit_all("Ada", "add lint script")?;
    f.write("src/fresh_pkg.ts", "export const freshPkg = 1;\n")?;
    expect_silent(
        "FileChanged on package.json",
        &file_changed(&root.join("package.json"))?,
    )?;
    let after_pkg: IndexOutput = f.json(&["index"])?;
    if after_pkg.index.extracted != 0 {
        bail!("FileChanged on package.json must sync the inventory before the next index");
    }
    if after_pkg.history.commits != 1 {
        bail!(
            "FileChanged on package.json must leave history for HEAD, but the next index added {} commits",
            after_pkg.history.commits
        );
    }

    f.write("src/fresh_cfg.ts", "export const freshCfg = 1;\n")?;
    expect_silent(
        "FileChanged on .codemap.toml",
        &file_changed(&root.join(".codemap.toml"))?,
    )?;
    let after_cfg: IndexOutput = f.json(&["index"])?;
    if after_cfg.index.extracted != 0 {
        bail!("FileChanged on .codemap.toml must sync the inventory before the next index");
    }

    f.write("src/fresh_head.ts", "export const freshHead = 1;\n")?;
    f.commit_all("Ada", "head moves")?;
    expect_silent(
        "FileChanged on .git/HEAD",
        &file_changed(&root.join(".git/HEAD"))?,
    )?;
    let after_head: IndexOutput = f.json(&["index"])?;
    if after_head.index.extracted != 0 || after_head.history.commits != 0 {
        bail!(
            "FileChanged on .git/HEAD must sync the inventory and history, but the next index extracted {} files and added {} commits",
            after_head.index.extracted,
            after_head.history.commits
        );
    }

    expect_silent(
        "CwdChanged within one repository",
        &cwd_changed(&root, &root.join("src/sub"))?,
    )?;
    let outside = TempDir::new()?;
    let outside_too = TempDir::new()?;
    expect_silent(
        "CwdChanged between unconfigured directories",
        &cwd_changed(outside.path(), outside_too.path())?,
    )?;
    let entered = cwd_changed(outside.path(), &root)?;
    if !entered.status.success() {
        bail!(
            "CwdChanged into the repository failed: {}",
            String::from_utf8_lossy(&entered.stderr)
        );
    }
    let entered_out: SyncHookJsonOutput = serde_json::from_slice(&entered.stdout)?;
    let Some(SyncHookJsonOutputHookSpecificOutput::CwdChangedHookSpecificOutput(c)) =
        entered_out.hook_specific_output
    else {
        bail!("CwdChanged into the repository must return watchPaths, got {entered_out:?}");
    };
    if c.watch_paths.is_empty() {
        bail!("CwdChanged into the repository must watch its configuration");
    }
    for path in &c.watch_paths {
        if std::path::Path::new(path).is_dir() {
            bail!("CwdChanged watchPaths must list files only, got directory {path}");
        }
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
fn prompt_context_reaches_a_session_once_and_ignores_prose_words() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let _: IndexOutput = f.json(&["index"])?;
    let context = |payload: serde_json::Value| -> Result<String> {
        let reply = f.claude_hook("user-prompt-submit", &payload)?;
        let Some(reply) = reply else {
            return Ok(String::new());
        };
        let Some(SyncHookJsonOutputHookSpecificOutput::UserPromptSubmitHookSpecificOutput(out)) =
            reply.hook_specific_output
        else {
            bail!("expected UserPromptSubmit context");
        };
        Ok(out.additional_context.unwrap_or_default())
    };
    let prompt = "Query src/a.ts and Twice check useA";
    let submit = |session: &str| {
        serde_json::json!({
            "session_id": session, "transcript_path": "/t", "cwd": root,
            "hook_event_name": "UserPromptSubmit", "prompt": prompt
        })
    };
    let mut child = submit("s1");
    child["agent_id"] = "child".into();
    let first = context(submit("s1"))?;
    if !first.contains("codemap context for src/a.ts:") || !first.contains("`useA` -> src/b.ts") {
        bail!("missing path or symbol context: {first}");
    }
    if first.contains("`twice`") || first.contains("`query`") {
        bail!("capitalized prose matched an exported symbol: {first}");
    }
    if context(child.clone())? != first {
        bail!("a delegated prompt must have an independent context");
    }
    for payload in [submit("s1"), child] {
        if !context(payload)?.is_empty() {
            bail!("prompt context repeated within the same window");
        }
    }
    let other = context(submit("s2"))?;
    if !other.contains("codemap context for src/a.ts:") || !other.contains("`useA` -> src/b.ts") {
        bail!("another session must receive its own context: {other}");
    }
    f.claude_hook(
        "pre-compact",
        &serde_json::json!({
            "session_id": "s1", "transcript_path": "/t", "cwd": root,
            "hook_event_name": "PreCompact", "trigger": "auto", "custom_instructions": null
        }),
    )?;
    let after = context(submit("s1"))?;
    if !after.contains("codemap context for src/a.ts:") || !after.contains("`useA` -> src/b.ts") {
        bail!("compaction must allow the context to be delivered again: {after}");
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
fn a_pending_finding_reaches_each_context_once_until_it_is_resolved() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let _: IndexOutput = f.json(&["index"])?;
    let broken = "import { n } from \"./nope\";\nexport const fresh = [n];\n";
    let bash = serde_json::json!({"command": "sh ./generate"});
    let deliver = |action: &str, agent: Option<&str>| -> Result<String> {
        let mut event = serde_json::json!({
            "session_id": "s1", "transcript_path": "/t", "cwd": root
        });
        if let Some(agent) = agent {
            event["agent_id"] = agent.into();
        }
        match action {
            "post-edit" => {
                event["hook_event_name"] = "PostToolUse".into();
                event["tool_name"] = "Bash".into();
                event["tool_input"] = bash.clone();
                event["tool_response"] = serde_json::json!({});
                event["tool_use_id"] = "u1".into();
            }
            "post-tool-use-failure" => {
                event["hook_event_name"] = "PostToolUseFailure".into();
                event["tool_name"] = "mcp__other__lookup".into();
                event["tool_input"] = serde_json::json!({});
                event["error"] = "not found".into();
                event["tool_use_id"] = "u2".into();
            }
            "post-tool-batch" => {
                event["hook_event_name"] = "PostToolBatch".into();
                event["tool_calls"] = serde_json::json!([
                    {"tool_name": "Bash", "tool_input": bash, "tool_use_id": "u1"}
                ]);
            }
            other => bail!("unexpected action {other}"),
        }
        Ok(match f.claude_hook(action, &event)? {
            Some(reply) => serde_json::to_string(&reply)?,
            None => String::new(),
        })
    };
    f.write("src/fresh.ts", broken)?;
    let first = deliver("post-edit", None)?;
    if first.matches("./nope").count() != 1 {
        bail!("expected one copy of the finding: {first}");
    }
    for action in ["post-tool-batch", "post-edit", "post-tool-use-failure"] {
        let repeat = deliver(action, None)?;
        if !repeat.is_empty() {
            bail!("{action} repeated a delivered finding: {repeat}");
        }
    }
    if !deliver("post-tool-batch", Some("a1"))?.contains("./nope") {
        bail!("a subagent did not receive the finding in its own context");
    }
    if !deliver("post-edit", Some("a1"))?.is_empty() {
        bail!("the subagent received the finding twice");
    }
    f.claude_hook(
        "pre-compact",
        &serde_json::json!({
            "session_id": "s1", "agent_id": "a1", "transcript_path": "/t", "cwd": root,
            "hook_event_name": "PreCompact", "trigger": "auto", "custom_instructions": null
        }),
    )?;
    if !deliver("post-edit", None)?.is_empty() {
        bail!("compacting a subagent cleared its parent's delivery state");
    }
    if !deliver("post-edit", Some("a1"))?.contains("./nope") {
        bail!("compaction must allow the finding to be delivered again");
    }
    f.write("src/fresh.ts", &format!("{broken}export const more = 1;\n"))?;
    if !deliver("post-edit", None)?.contains("./nope") {
        bail!("rewriting the file kept its finding without a report");
    }
    f.write("src/fresh.ts", "export const fresh = 1;\n")?;
    if !deliver("post-edit", None)?.is_empty() {
        bail!("a resolved finding was reported");
    }
    f.write("src/fresh.ts", broken)?;
    if !deliver("post-edit", None)?.contains("./nope") {
        bail!("a reintroduced finding was hidden by its earlier delivery");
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
