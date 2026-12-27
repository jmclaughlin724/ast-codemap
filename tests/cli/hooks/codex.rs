use crate::support::Fixture;
use crate::support::typescript;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::codex_post_tool_use_input;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInput;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInputHookEventName;
use codemap::generated::codex_post_tool_use_input::PostToolUseCommandInputPermissionMode;
use codemap::generated::codex_post_tool_use_output::PostToolUseCommandOutput;
use codemap::generated::codex_session_end_input;
use codemap::generated::codex_session_end_input::SessionEndCommandInput;
use codemap::generated::codex_session_end_input::SessionEndCommandInputHookEventName;
use codemap::generated::codex_session_end_input::SessionEndCommandInputReason;
use codemap::generated::codex_session_start_input;
use codemap::generated::codex_session_start_input::SessionStartCommandInput;
use codemap::generated::codex_session_start_input::SessionStartCommandInputHookEventName;
use codemap::generated::codex_session_start_input::SessionStartCommandInputPermissionMode;
use codemap::generated::codex_session_start_input::SessionStartCommandInputSource;
use codemap::generated::codex_session_start_output::SessionStartCommandOutput;
use codemap::generated::codex_session_start_output::SessionStartHookSpecificOutputWireHookEventName;
use codemap::render::Diagnostics;
use tempfile::TempDir;

#[test]
fn codex_hooks_refuse_file_changed_and_skip_remote_targets() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let changed = f.codemap(
        &["hook", "--agent", "codex", "file-changed"],
        &serde_json::to_string(&serde_json::json!({"cwd": root}))?,
    )?;
    if changed.status.success()
        || !String::from_utf8_lossy(&changed.stderr).contains("Codex has no FileChanged event")
    {
        bail!(
            "codex file-changed must fail visibly: {}",
            String::from_utf8_lossy(&changed.stderr)
        );
    }
    f.json::<serde_json::Value>(&["index"])?;
    f.write("src/a.ts", "import { missing } from './does-not-exist';\n")?;
    let remote = PostToolUseCommandInput {
        agent_id: None,
        agent_type: None,
        cwd: root.display().to_string(),
        hook_event_name: PostToolUseCommandInputHookEventName::PostToolUse,
        model: "gpt-5.4".to_string(),
        parent_tool_use_id: None,
        permission_mode: PostToolUseCommandInputPermissionMode::Default,
        session_id: "thr_1".to_string(),
        tool_input: serde_json::json!({"command": "*** Begin Patch\n*** Update File: src/a.ts\n*** End Patch"}),
        tool_name: "apply_patch".to_string(),
        tool_response: serde_json::Value::Object(serde_json::Map::new()),
        tool_target_is_remote: Some(true),
        tool_use_id: "call_1".to_string(),
        transcript_path: codex_post_tool_use_input::NullableString(None),
        turn_id: "turn_1".to_string(),
        workspace_cwd: None,
        workspace_roots: Vec::new(),
    };
    let out = f.codemap(
        &["hook", "--agent", "codex", "post-edit"],
        &serde_json::to_string(&remote)?,
    )?;
    if !out.status.success() || !out.stdout.is_empty() {
        bail!(
            "a remote target must be skipped silently: {} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let index: serde_json::Value = f.json(&["index"])?;
    if index["index"]["extracted"] != 1 {
        bail!("the hook must not read the remote target's local copy: {index}");
    }
    Ok(())
}

#[test]
fn codex_remote_preflight_never_syncs_local_targets() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;
    f.write("src/a.ts", "import './remote-missing';\n")?;
    let mut event = serde_json::json!({
        "session_id":"remote", "turn_id":"t", "transcript_path":null, "cwd":root,
        "hook_event_name":"PreToolUse", "model":"fixture", "permission_mode":"default",
        "tool_name":"apply_patch", "tool_use_id":"call", "tool_target_is_remote":true,
        "tool_input":{"command":"*** Begin Patch\n*** Update File: src/a.ts\n@@\n-no-local-match\n+value\n*** End Patch\n"}
    });
    let mut mcp = event.clone();
    mcp["tool_name"] = serde_json::json!("mcp__files__write_file");
    mcp["tool_input"] = serde_json::json!({"path":"src/a.ts","content":"import './bad';"});
    for remote in [&event, &mcp] {
        let out = f.codemap(
            &["hook", "--agent", "codex", "pre-edit"],
            &remote.to_string(),
        )?;
        assert!(out.status.success() && out.stdout.is_empty(), "{out:?}");
    }
    let index: serde_json::Value = f.json(&["index"])?;
    assert_eq!(index["index"]["extracted"], 1);
    event["tool_target_is_remote"] = serde_json::json!(false);
    let local = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &event.to_string(),
    )?;
    assert!(local.status.success());
    let decision: serde_json::Value = serde_json::from_slice(&local.stdout)?;
    assert_eq!(decision["decision"], "block");
    Ok(())
}

#[test]
fn codex_packaged_prompt_and_compaction_keep_sibling_history() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../../codex/ast-codemap/hooks/hooks.json"))?;
    let invoke = |event: &str, agent: Option<&str>| -> Result<bool> {
        let handler = &manifest["hooks"][event][0]["hooks"][0];
        let mut input = serde_json::json!({
            "session_id":"shared", "turn_id":"t", "transcript_path":null, "cwd":root,
            "hook_event_name":event, "model":"fixture"
        });
        if let Some(id) = agent {
            input["agent_id"] = serde_json::json!(id);
        }
        if event == "UserPromptSubmit" {
            input["prompt"] = serde_json::json!("Inspect src/a.ts");
            input["permission_mode"] = serde_json::json!("default");
        } else {
            input["trigger"] = serde_json::json!("manual");
        }
        let command = handler["command"]
            .as_str()
            .ok_or_else(|| anyhow!("{event} must carry the native optional agent_id: {handler}"))?;
        let action = match event {
            "UserPromptSubmit" => "user-prompt-submit",
            "PreCompact" => "pre-compact",
            "PostCompact" => "post-compact",
            _ => bail!("unexpected registration {event}"),
        };
        assert_eq!(
            command,
            format!("\"$PLUGIN_ROOT/scripts/codemap\" hook --agent codex {action}")
        );
        use std::process::{Command, Stdio};
        let mut child = f
            .isolate(Command::new("/bin/sh").env_clear())
            .env(
                "PLUGIN_ROOT",
                std::env::current_dir()?.join("codex/ast-codemap"),
            )
            .env("CODEMAP_BIN", crate::support::codemap_bin())
            .env("CODEMAP_NO_DOWNLOAD", "1")
            .env("PATH", "/usr/bin:/bin")
            .args(["-c", command])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        serde_json::to_writer(
            child
                .stdin
                .take()
                .ok_or_else(|| anyhow!("missing hook stdin"))?,
            &input,
        )?;
        let out = child.wait_with_output()?;
        assert!(out.status.success(), "{out:?}");
        Ok(String::from_utf8(out.stdout)?.contains("src/a.ts"))
    };
    let contexts = [None, Some("child"), Some("sibling")];
    for agent in contexts {
        assert!(invoke("UserPromptSubmit", agent)?);
        assert!(!invoke("UserPromptSubmit", agent)?);
    }
    for event in ["PreCompact", "PostCompact"] {
        for compacted in [Some("child"), None] {
            invoke(event, compacted)?;
            for agent in contexts {
                assert_eq!(
                    invoke("UserPromptSubmit", agent)?,
                    agent == compacted,
                    "{event} {compacted:?} {agent:?}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn codex_apply_patch_cli_covers_add_delete_update_move_and_quoted_hunk_markers() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/keep.ts",
        "export const keep = 1;\nexport const marker = \"*** Update File: src/fake.ts\";\n",
    )?;
    f.write("src/drop.ts", "export const dropVal = 2;\n")?;
    f.write("src/fake.ts", "export const fake = 3;\n")?;
    f.write(
        "src/consumer.ts",
        "import { keep } from './keep';\nimport { dropVal } from './drop';\nimport { fake } from './fake';\nexport const all = keep + dropVal + fake;\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;

    let patch = concat!(
        "*** Begin Patch\n",
        "*** Add File: src/added.ts\n",
        "+export const added = 4;\n",
        "+export const quoted = \"*** Delete File: src/fake.ts\";\n",
        "*** Update File: src/keep.ts\n",
        "*** Move to: src/moved.ts\n",
        "@@\n",
        "-export const keep = 1;\n",
        "+export const keep = 10;\n",
        " export const marker = \"*** Update File: src/fake.ts\";\n",
        "*** Update File: src/consumer.ts\n",
        "@@\n",
        "-import { keep } from './keep';\n",
        "-import { dropVal } from './drop';\n",
        "+import { keep } from './moved';\n",
        " import { fake } from './fake';\n",
        "-export const all = keep + dropVal + fake;\n",
        "+export const all = keep + fake;\n",
        "*** Delete File: src/drop.ts\n",
        "*** End Patch\n",
    );
    let payload = serde_json::to_string(&serde_json::json!({
        "session_id": "s-lark",
        "turn_id": "t-lark",
        "transcript_path": null,
        "cwd": root.display().to_string(),
        "hook_event_name": "PreToolUse",
        "model": "gpt-5.4",
        "permission_mode": "default",
        "tool_name": "apply_patch",
        "tool_use_id": "u-lark",
        "tool_input": { "command": patch }
    }))?;
    let out = f.codemap(&["hook", "--agent", "codex", "pre-edit"], &payload)?;
    if !out.status.success() {
        bail!(
            "codex pre-edit failed on apply_patch: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let reply: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let text = serde_json::to_string(&reply)?;
    if !text.contains("src/keep.ts") || !text.contains("src/drop.ts") {
        bail!("expected pre-edit notes for updated/deleted files: {text}");
    }
    if text.contains("src/fake.ts") {
        bail!("quoted marker inside hunk content must not be treated as a patched file: {text}");
    }
    Ok(())
}

#[test]
fn codex_spawn_agent_reads_prompt_text_only_from_tagged_items_or_message() -> Result<()> {
    use codemap::generated::codex_pre_tool_use_output::PreToolUseCommandOutput;

    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;
    for (args, expected) in [
        (
            serde_json::json!({"items":[
                {"type":"image", "url":"local", "text":"src/ui/view.ts"},
                {"type":"text", "text":"Inspect src/a.ts"}
            ]}),
            "src/a.ts",
        ),
        (
            serde_json::json!({"task_name":"review", "message":"Inspect src/b.ts"}),
            "src/b.ts",
        ),
    ] {
        let payload = serde_json::to_string(&serde_json::json!({
            "session_id":"spawn", "turn_id":"turn", "transcript_path":null, "cwd":root,
            "hook_event_name":"PreToolUse", "model":"fixture", "permission_mode":"default",
            "tool_name":"spawn_agent", "tool_use_id":"call", "tool_input":args
        }))?;
        let out = f.codemap(&["hook", "--agent", "codex", "pre-edit"], &payload)?;
        if !out.status.success() {
            bail!(
                "spawn_agent preflight: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let reply: PreToolUseCommandOutput = serde_json::from_slice(&out.stdout)?;
        let event = reply
            .hook_specific_output
            .ok_or_else(|| anyhow!("missing spawn_agent output"))?;
        let context = event.additional_context.unwrap_or_default();
        if reply.decision.is_some()
            || event.permission_decision.is_some()
            || !context.contains(expected)
            || context.contains("src/ui/view.ts")
        {
            bail!("unexpected spawn_agent context for {args}: {context}");
        }
    }
    Ok(())
}

#[test]
fn codex_hook_adapter_matches_strict_codex_wire_format() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;

    let ss_in = SessionStartCommandInput {
        cwd: root.display().to_string(),
        hook_event_name: SessionStartCommandInputHookEventName::SessionStart,
        model: "gpt-5.4".to_string(),
        permission_mode: SessionStartCommandInputPermissionMode::Default,
        session_id: "thr_1".to_string(),
        source: SessionStartCommandInputSource::Startup,
        transcript_path: codex_session_start_input::NullableString(None),
    };
    let ss_raw = f.codemap(
        &["hook", "--agent", "codex", "session-start"],
        &serde_json::to_string(&ss_in)?,
    )?;
    if !ss_raw.status.success() {
        bail!(
            "codex session-start failed: {}",
            String::from_utf8_lossy(&ss_raw.stderr)
        );
    }
    let ss_text = String::from_utf8(ss_raw.stdout)?;
    if ss_text.contains("watchPaths") {
        bail!("Codex rejects watchPaths: {ss_text}");
    }
    let ss: SessionStartCommandOutput = serde_json::from_str(&ss_text)?;
    if !ss.continue_ {
        bail!("expected continue=true, got {:?}", ss.continue_);
    }
    let hso = ss
        .hook_specific_output
        .ok_or_else(|| anyhow!("missing hookSpecificOutput"))?;
    if hso.hook_event_name != SessionStartHookSpecificOutputWireHookEventName::SessionStart {
        bail!("unexpected codex hookEventName: {:?}", hso.hook_event_name);
    }
    if !hso
        .additional_context
        .as_deref()
        .unwrap_or_default()
        .contains("codemap indexed 8 source files")
    {
        bail!("missing indexed count in {hso:?}");
    }

    f.write("src/a.ts", "import { missing } from './does-not-exist';\n")?;
    let mut patch_input = serde_json::Map::new();
    patch_input.insert(
        "command".to_string(),
        serde_json::Value::String(
            "*** Begin Patch\n*** Update File: src/a.ts\n*** End Patch".to_string(),
        ),
    );
    let post_in = PostToolUseCommandInput {
        agent_id: None,
        agent_type: None,
        cwd: root.display().to_string(),
        hook_event_name: PostToolUseCommandInputHookEventName::PostToolUse,
        model: "gpt-5.4".to_string(),
        parent_tool_use_id: None,
        permission_mode: PostToolUseCommandInputPermissionMode::Default,
        session_id: "thr_1".to_string(),
        tool_input: serde_json::Value::Object(patch_input),
        tool_name: "apply_patch".to_string(),
        tool_response: serde_json::Value::String(
            "Success. Updated the following files:\nM src/a.ts\n".to_string(),
        ),
        tool_target_is_remote: Some(false),
        tool_use_id: "call_1".to_string(),
        transcript_path: codex_post_tool_use_input::NullableString(None),
        turn_id: "turn_1".to_string(),
        workspace_cwd: None,
        workspace_roots: Vec::new(),
    };
    let post_raw = f.codemap(
        &["hook", "--agent", "codex", "post-edit"],
        &serde_json::to_string(&post_in)?,
    )?;
    if !post_raw.status.success() {
        bail!(
            "codex post-edit failed: {}",
            String::from_utf8_lossy(&post_raw.stderr)
        );
    }
    let post: PostToolUseCommandOutput = serde_json::from_slice(&post_raw.stdout)?;
    let context = post.reason.unwrap_or_default();
    if !context.contains("src/a.ts:1") || !context.contains("./does-not-exist") {
        bail!("apply_patch post-edit must report the import it broke, got {context:?}");
    }
    let diag: Diagnostics = f.json(&["diagnostics"])?;
    if !diag
        .unresolved_imports
        .iter()
        .any(|u| u.specifier == "./does-not-exist")
    {
        bail!(
            "apply_patch post-edit did not refresh index: {:?}",
            diag.unresolved_imports
        );
    }

    let end_in = SessionEndCommandInput {
        cwd: root.display().to_string(),
        hook_event_name: SessionEndCommandInputHookEventName::SessionEnd,
        reason: SessionEndCommandInputReason::Other,
        session_id: "thr_1".to_string(),
        transcript_path: codex_session_end_input::NullableString(None),
    };
    let end_raw = f.codemap(
        &["hook", "--agent", "codex", "session-end"],
        &serde_json::to_string(&end_in)?,
    )?;
    if !end_raw.status.success() || !end_raw.stdout.is_empty() {
        bail!("unexpected codex session-end output: {end_raw:?}");
    }
    Ok(())
}

#[test]
fn codex_pre_tool_use_review_only_does_not_mutate_db_or_hook_seen() -> Result<()> {
    let f = Fixture::new()?;
    let root = f.root()?;
    f.write("src/lib.ts", "export const v = 1;\n")?;
    f.write(
        "src/app.ts",
        "import { v } from './lib';\nexport const x = v;\n",
    )?;
    f.init()?;
    let idx = f.codemap(&["index"], "")?;
    if !idx.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&idx.stderr));
    }

    let db_path = root.join(format!(
        ".codemap/index-v{}.sqlite3",
        codemap::store::SCHEMA_VERSION
    ));
    let before_bytes = std::fs::read(&db_path)?;
    let payload = serde_json::json!({
        "session_id": "sess-review",
        "turn_id": "t1",
        "transcript_path": null,
        "cwd": root,
        "hook_event_name": "PreToolUse",
        "model": "gpt-5",
        "permission_mode": "default",
        "review_only": true,
        "tool_name": "apply_patch",
        "tool_use_id": "tu-1",
        "tool_input": {
            "command": "*** Begin Patch\n*** Update File: src/lib.ts\n@@\n-export const v = 1;\n+export const v = 2;\n*** End Patch\n"
        }
    });
    let out = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&payload)?,
    )?;
    if !out.status.success() {
        bail!(
            "codex review_only pre-edit failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !stdout.contains("src/app.ts") {
        bail!(
            "review_only pre-edit should still report dependents from existing index, got {stdout}"
        );
    }
    let after_bytes = std::fs::read(&db_path)?;
    if before_bytes != after_bytes {
        bail!("codex review_only pre-edit mutated SQLite index bytes");
    }
    let conn = rusqlite::Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let seen_rows: i64 = conn.query_row("SELECT count(*) FROM hook_seen", [], |r| r.get(0))?;
    if seen_rows != 0 {
        bail!("codex review_only pre-edit wrote {seen_rows} rows to hook_seen");
    }
    Ok(())
}

#[test]
fn codex_pre_tool_use_uses_workspace_cwd_over_cwd() -> Result<()> {
    let f = Fixture::new()?;
    let root = f.root()?;
    f.write("src/lib.ts", "export const v = 1;\n")?;
    f.write(
        "src/app.ts",
        "import { v } from './lib';\nexport const x = v;\n",
    )?;
    f.init()?;
    let idx = f.codemap(&["index"], "")?;
    if !idx.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&idx.stderr));
    }

    let outside = TempDir::new()?;
    let payload = serde_json::json!({
        "session_id": "sess-ws",
        "turn_id": "t1",
        "transcript_path": null,
        "cwd": outside.path(),
        "workspace_cwd": root,
        "hook_event_name": "PreToolUse",
        "model": "gpt-5",
        "permission_mode": "default",
        "tool_name": "apply_patch",
        "tool_use_id": "tu-1",
        "tool_input": {
            "command": "*** Begin Patch\n*** Update File: src/lib.ts\n@@\n-export const v = 1;\n+export const v = 2;\n*** End Patch\n"
        }
    });
    let out = f.codemap_in(
        outside.path(),
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&payload)?,
    )?;
    if !out.status.success() {
        bail!(
            "codex workspace_cwd pre-edit failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !stdout.contains("src/app.ts") {
        bail!("codex pre-edit with workspace_cwd must report src/app.ts, got {stdout}");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn codex_review_only_and_readonly_store_succeed_in_readonly_repo() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let f = Fixture::new()?;
    f.write("src/b.ts", "export const b = 1;\n")?;
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nexport const a = b;\n",
    )?;
    f.commit_all("Ada", "init")?;
    f.init()?;
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!("sync failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    let root = f.root()?;
    let state_dir = root.join(".codemap");
    let db_path = state_dir.join(format!("index-v{}.sqlite3", codemap::store::SCHEMA_VERSION));
    {
        let store = codemap::store::Store::open(&db_path)?;
        store
            .conn()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    }
    for ext in ["sqlite3-shm", "sqlite3-wal"] {
        let side = db_path.with_extension(ext);
        if side.exists() {
            std::fs::remove_file(&side)?;
        }
    }

    std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o555))?;
    let payload = serde_json::to_string(&serde_json::json!({
        "session_id": "s-ro",
        "turn_id": "t-ro",
        "transcript_path": null,
        "cwd": root,
        "hook_event_name": "PreToolUse",
        "model": "gpt-5",
        "permission_mode": "default",
        "review_only": true,
        "tool_name": "apply_patch",
        "tool_use_id": "u-ro",
        "tool_input": {
            "command": "*** Begin Patch\n*** Update File: src/b.ts\n@@\n-export const b = 1;\n+export const b = 2;\n*** End Patch\n"
        }
    }))?;
    let out = f.codemap(&["hook", "--agent", "codex", "pre-edit"], &payload);
    std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o755))?;
    let out = out?;
    if !out.status.success() {
        bail!(
            "codex review_only failed in readonly .codemap dir: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let parsed: codemap::generated::codex_pre_tool_use_output::PreToolUseCommandOutput =
        serde_json::from_slice(&out.stdout)?;
    let ctx = parsed
        .hook_specific_output
        .and_then(|h| h.additional_context)
        .unwrap_or_default();
    if !ctx.contains("src/a.ts") {
        bail!("codex review_only missed dependent context in readonly dir: {ctx:?}");
    }
    Ok(())
}

#[test]
fn codex_post_edit_oversized_notes_are_bounded_not_dropped() -> Result<()> {
    let f = Fixture::new()?;
    let mut bad_imports = String::new();
    for i in 0..260 {
        bad_imports.push_str(&format!(
            "import {{ x{i} }} from \"./missing-module-with-a-very-long-descriptive-name-{i:04}\";\n"
        ));
    }
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.commit_all("Ada", "init")?;
    f.init()?;
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!("sync failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    f.write("src/a.ts", &bad_imports)?;

    let payload = serde_json::to_string(&PostToolUseCommandInput {
        agent_id: None,
        agent_type: None,
        cwd: f.root()?.display().to_string(),
        hook_event_name: PostToolUseCommandInputHookEventName::PostToolUse,
        model: "gpt-5".to_string(),
        parent_tool_use_id: None,
        permission_mode: PostToolUseCommandInputPermissionMode::Default,
        session_id: "s-big".to_string(),
        tool_input: serde_json::json!({
            "command": "*** Begin Patch\n*** Update File: src/a.ts\n@@\n*** End Patch\n"
        }),
        tool_name: "apply_patch".to_string(),
        tool_response: serde_json::Value::Null,
        tool_target_is_remote: Some(false),
        tool_use_id: "u-big".to_string(),
        transcript_path: codex_post_tool_use_input::NullableString(None),
        turn_id: "t-big".to_string(),
        workspace_cwd: None,
        workspace_roots: Vec::new(),
    })?;
    let out = f.codemap(&["hook", "--agent", "codex", "post-edit"], &payload)?;
    if !out.status.success() {
        bail!(
            "codex post-edit failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let parsed: PostToolUseCommandOutput = serde_json::from_slice(&out.stdout)?;
    if parsed.hook_specific_output.is_some() {
        bail!("the block reason already reaches the model");
    }
    let ctx = parsed.reason.unwrap_or_default();
    if ctx.is_empty() || !ctx.contains("missing-module-with-a-very-long-descriptive-name-0000") {
        bail!(
            "codex post-edit dropped oversized diagnostics: len={}",
            ctx.len()
        );
    }
    if ctx.chars().count() > codemap::hooks::CONTEXT_LIMIT {
        bail!(
            "codex post-edit exceeded CONTEXT_LIMIT: {}",
            ctx.chars().count()
        );
    }
    Ok(())
}
