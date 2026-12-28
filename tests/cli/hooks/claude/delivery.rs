use super::post_diagnostic;
use crate::support::Fixture;
use crate::support::IndexOutput;
use crate::support::typescript;
use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use codemap::generated::claude_code_hooks::PostToolUseHookInput;
use codemap::generated::claude_code_hooks::SyncHookJsonOutput;
use codemap::generated::claude_code_tools::FileWriteInput;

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
