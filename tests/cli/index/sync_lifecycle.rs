use crate::support::Fixture;
use crate::support::IndexOutput;
use crate::support::codemap_bin;
use crate::support::hook_input::claude_pre_edit;
use crate::support::hook_input::claude_session_start;
use crate::support::imports_of;
use crate::support::mcp::first_text_content;
use crate::support::mcp::mcp_call_result;
use crate::support::mcp::mcp_call_tool_request;
use crate::support::mcp::mcp_exchange;
use crate::support::mcp::mcp_init_request;
use crate::support::mcp::mcp_initialized_notification;
use crate::support::release::copy_executable_with_mtime;
use crate::support::typescript;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::claude_code_hooks::HookPermissionDecision;
use codemap::generated::claude_code_hooks::PostToolUseHookInput;
use codemap::generated::claude_code_hooks::PostToolUseHookInputHookEventName;
use codemap::generated::claude_code_hooks::SyncHookJsonOutputHookSpecificOutput;
use codemap::generated::claude_code_tools::FileWriteInput;
use codemap::render::Diagnostics;
use codemap::render::FileContext;
use codemap::render::RepoMap;
use rmcp::model::JsonObject;
use std::path::Path;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;

#[test]
fn identical_codemap_binary_copies_reuse_extraction() -> Result<()> {
    let f = typescript()?;
    let index = |binary: &Path| -> Result<(u64, u64)> {
        let out = f
            .isolate(&mut Command::new(binary))
            .args(["--json", "index"])
            .output()?;
        if !out.status.success() {
            bail!("codemap index: {}", String::from_utf8_lossy(&out.stderr));
        }
        let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        let count = |field: &str| {
            report["index"][field]
                .as_u64()
                .ok_or_else(|| anyhow!("no index.{field} in {report}"))
        };
        Ok((count("extracted")?, count("files")?))
    };
    let built = codemap_bin();
    let built = built.as_path();
    let (_, files) = index(built)?;
    if index(built)? != (0, files) {
        bail!("an unchanged work tree must extract nothing");
    }
    let rebuilt = f.home.path().join("rebuilt").join(
        built
            .file_name()
            .ok_or_else(|| anyhow!("{} has no file name", built.display()))?,
    );
    std::fs::create_dir_all(rebuilt.parent().ok_or_else(|| anyhow!("no parent"))?)?;
    let mtime = std::fs::metadata(built)?.modified()? + Duration::from_secs(60);
    copy_executable_with_mtime(built, &rebuilt, mtime)?;
    let again = index(&rebuilt)?;
    if again != (0, files) {
        bail!(
            "an identical binary copy at another mtime must reuse all {files} extractions, got {again:?}"
        );
    }
    if index(&rebuilt)? != (0, files) {
        bail!("the rebuilt binary's second run must extract nothing");
    }
    let root = f.root()?;
    f.write("src/db/query.ts", "export const query = 2;\n")?;
    let edit = PostToolUseHookInput {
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
            content: String::new(),
            file_path: root.join("src/db/query.ts").display().to_string(),
        })?,
        tool_name: "Write".to_string(),
        tool_response: serde_json::Value::Object(serde_json::Map::new()),
        tool_use_id: "u1".to_string(),
        transcript_path: "/t".to_string(),
    };
    f.claude_hook("post-edit", &edit)?;
    let after_hook = index(&rebuilt)?;
    if after_hook != (0, files) {
        bail!(
            "the identical binary copy must reuse the original binary's post-edit extractor stamp, got {after_hook:?}"
        );
    }
    Ok(())
}

#[test]
fn init_writes_the_config_once_and_keeps_the_index_out_of_git() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    let config = std::fs::read_to_string(f.repo.path().join(".codemap.toml"))?;
    if !config.starts_with("#:schema ./.codemap/config.schema.json\n") {
        bail!("unexpected config header: {config}");
    }
    let schema: schemars::Schema = serde_json::from_str(&std::fs::read_to_string(
        f.repo.path().join(".codemap/config.schema.json"),
    )?)?;
    let expected = codemap::repo::portable_schema_settings()
        .into_generator()
        .into_root_schema_for::<codemap::repo::Config>();
    if schema != expected {
        bail!("config.schema.json does not match portable_schema_settings() Config schema");
    }
    let again = f.codemap(&["init"], "")?;
    if again.status.code() != Some(1) {
        bail!(
            "expected second init exit code 1, got {:?}",
            again.status.code()
        );
    }
    let _: IndexOutput = f.json(&["index"])?;
    let index = format!(".codemap/index-v{}.sqlite3", codemap::store::SCHEMA_VERSION);
    if !f.repo.path().join(&index).is_file() {
        bail!("missing {index}");
    }
    let status = f
        .isolate(&mut Command::new("git"))
        .args(["status", "--porcelain"])
        .output()?;
    if String::from_utf8_lossy(&status.stdout) != "?? .codemap.toml\n" {
        bail!(
            "unexpected git status: {:?}",
            String::from_utf8_lossy(&status.stdout)
        );
    }
    Ok(())
}

#[test]
fn a_work_tree_without_config_is_an_error_for_the_cli_and_mcp_and_silent_for_hooks() -> Result<()> {
    let f = Fixture::new()?;
    f.write("a.ts", "export const a = 1;\n")?;
    f.commit_all("Ada", "initial")?;
    let out = f.codemap(&["map"], "")?;
    if out.status.code() != Some(1) {
        bail!("expected exit code 1, got {:?}", out.status.code());
    }
    let detail = String::from_utf8_lossy(&out.stderr);
    if !detail.contains(".codemap.toml")
        || !detail.contains(".codemap/config.toml")
        || !detail.contains("`codemap init`")
        || !detail.contains("`codemap init --local`")
        || f.repo.path().join(".codemap").exists()
    {
        bail!("expected missing config error on stderr");
    }
    let hook = f.claude_hook("session-start", &claude_session_start(&f.root()?, "s1"))?;
    if hook.is_some() {
        bail!("unconfigured hook must stay silent, got {hook:?}");
    }
    let responses = mcp_exchange(
        &f,
        &[
            mcp_init_request(1, "cli-test"),
            mcp_initialized_notification(),
            mcp_call_tool_request(2, "diagnostics", JsonObject::new()),
        ],
    )?;
    let call = mcp_call_result(&responses[1])?;
    if call.is_error != Some(true) {
        bail!("expected isError=true, got {call:?}");
    }
    if !first_text_content(call)?.contains("codemap init --local")
        || !first_text_content(call)?.contains("`codemap init`")
    {
        bail!("expected codemap init hint, got {call:?}");
    }
    Ok(())
}

#[test]
fn init_local_mode_and_partial_config_and_graceful_malformed_config_hooks() -> Result<()> {
    let f = Fixture::new()?;
    f.write("a.ts", "export const a = 1;\n")?;
    f.commit_all("Ada", "initial")?;

    let init_local = f.codemap(&["init", "--local"], "")?;
    if !init_local.status.success() {
        bail!("init --local failed");
    }
    if !f.repo.path().join(".codemap/config.toml").is_file() {
        bail!("missing .codemap/config.toml");
    }
    let status = f
        .isolate(&mut Command::new("git"))
        .args(["status", "--porcelain"])
        .output()?;
    if !status.stdout.is_empty() {
        bail!(
            "local config must remain gitignored, got {:?}",
            String::from_utf8_lossy(&status.stdout)
        );
    }

    f.write(".codemap/config.toml", "exclude = []\n")?;
    let map: RepoMap = f.json(&["map"])?;
    if map.indexed_files != 1 {
        bail!("expected 1 indexed file, got {}", map.indexed_files);
    }

    f.write(".codemap.toml", "not valid toml ===\n")?;
    let root = f.root()?;
    let start = f
        .claude_hook("session-start", &claude_session_start(&root, "s1"))?
        .ok_or_else(|| anyhow!("expected SessionStart error output"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(ss)) =
        start.hook_specific_output
    else {
        bail!("expected SessionStartHookSpecificOutput, got {start:?}");
    };
    if !ss
        .additional_context
        .as_deref()
        .unwrap_or_default()
        .contains("configuration error")
    {
        bail!("expected configuration error in SessionStart: {ss:?}");
    }
    f.write("sub/b.ts", "export const b = 1;\n")?;
    let from_sub = f
        .claude_hook(
            "session-start",
            &claude_session_start(&root.join("sub"), "s2"),
        )?
        .ok_or_else(|| anyhow!("expected SessionStart error output from sub/"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(sub)) =
        from_sub.hook_specific_output
    else {
        bail!("expected SessionStartHookSpecificOutput, got {from_sub:?}");
    };
    let config = root.join(".codemap.toml").display().to_string();
    if sub.watch_paths != [config.clone()] {
        bail!("the watch must name {config}, got {:?}", sub.watch_paths);
    }
    let pre = f
        .claude_hook(
            "pre-edit",
            &claude_pre_edit(&root, "s1", &root.join("a.ts"))?,
        )?
        .ok_or_else(|| anyhow!("malformed config pre-edit must fail closed with deny"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(pre_out)) =
        pre.hook_specific_output
    else {
        bail!("expected PreToolUseHookSpecificOutput, got {pre:?}");
    };
    if pre_out.permission_decision != Some(HookPermissionDecision::Deny)
        || !pre_out
            .permission_decision_reason
            .as_deref()
            .unwrap_or_default()
            .contains(".codemap.toml is invalid")
    {
        bail!("malformed config pre-edit must deny non-config edits: {pre_out:?}");
    }
    Ok(())
}

#[test]
fn post_edit_manifest_or_config_re_resolves_graph() -> Result<()> {
    let f = Fixture::new()?;
    let root = f.root()?;
    f.write(
        "tsconfig.json",
        "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"@app/*\":[\"src/v1/*\"]}}}\n",
    )?;
    f.write("src/v1/lib.ts", "export const v = 1;\n")?;
    f.write("src/v2/lib.ts", "export const v = 2;\n")?;
    f.write(
        "src/entry.ts",
        "import { v } from '@app/lib';\nexport const out = v;\n",
    )?;
    f.init()?;
    let ctx_before: FileContext = f.json(&["context", "src/entry.ts"])?;
    if !ctx_before.imports.iter().any(|d| d.path == "src/v1/lib.ts") {
        bail!(
            "expected initial import to src/v1/lib.ts, got {:?}",
            ctx_before.imports
        );
    }

    f.write(
        "tsconfig.json",
        "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"@app/*\":[\"src/v2/*\"]}}}\n",
    )?;
    let post = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-re-resolve",
        "stepIdx": 1,
        "result": "ok",
        "toolCall": {
            "id": "call-tsconfig",
            "name": "edit_file",
            "args": {
                "Path": root.join("tsconfig.json"),
                "Target": "src/v1/*",
                "Replacement": "src/v2/*"
            }
        }
    });
    let out = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&post)?,
    )?;
    if !out.status.success() || !out.stderr.is_empty() {
        bail!(
            "post-edit on tsconfig.json failed or emitted stderr: status={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let db_path = root
        .join(".codemap")
        .join(format!("index-v{}.sqlite3", codemap::store::SCHEMA_VERSION));
    {
        let store = codemap::store::Store::open(&db_path)?;
        let direct_target: Option<String> = store.conn().query_row(
            "SELECT i.target FROM imports i JOIN files f ON f.id = i.src WHERE f.path = 'src/entry.ts' AND i.specifier = '@app/lib'",
            [],
            |r| r.get(0),
        )?;
        if direct_target.as_deref() != Some("src/v2/lib.ts") {
            bail!(
                "Antigravity post-edit did not update SQLite before subsequent query: {direct_target:?}"
            );
        }
    }
    let ctx_after: FileContext = f.json(&["context", "src/entry.ts"])?;
    if !ctx_after.imports.iter().any(|d| d.path == "src/v2/lib.ts") {
        bail!(
            "single-file sync on tsconfig.json did not re-resolve import to src/v2/lib.ts: {:?}",
            ctx_after.imports
        );
    }

    let cfg_body = "exclude = []\n\n[[boundaries]]\nname = \"no-v2\"\nfrom = [\"src/entry.ts\"]\ndeny = [\"src/v2/**\"]\n";
    f.write(".codemap.toml", cfg_body)?;
    let post_cfg = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-re-resolve",
        "stepIdx": 2,
        "result": "ok",
        "toolCall": {
            "id": "call-config",
            "name": "write_file",
            "args": {
                "Path": root.join(".codemap.toml"),
                "Content": cfg_body
            }
        }
    });
    let out_cfg = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&post_cfg)?,
    )?;
    if !out_cfg.status.success() || !out_cfg.stderr.is_empty() {
        bail!(
            "post-edit on .codemap.toml failed or emitted stderr: status={} stderr={}",
            out_cfg.status,
            String::from_utf8_lossy(&out_cfg.stderr)
        );
    }
    let diag: Diagnostics = f.json(&["diagnostics"])?;
    if !diag
        .boundary_violations
        .iter()
        .any(|b| b.rule == "no-v2" && b.from == "src/entry.ts" && b.to == "src/v2/lib.ts")
    {
        bail!(
            "expected boundary violation after .codemap.toml edit, got {:?}",
            diag.boundary_violations
        );
    }
    Ok(())
}

#[test]
fn interrupted_full_sync_rolls_back_files_and_edges() -> Result<()> {
    let f = Fixture::new()?;
    f.write("entry.ts", "import './old';\n")?;
    f.write("old.ts", "export const old = 1;\n")?;
    f.init()?;
    f.json::<IndexOutput>(&["index"])?;
    let repo = codemap::repo::Repo::require(&f.root()?)?;
    let mut store = codemap::store::Store::open(&repo.db_path)?;
    store.write(|tx| {
        tx.execute_batch("CREATE TRIGGER fail_link BEFORE INSERT ON imports BEGIN SELECT RAISE(ABORT, 'interrupted link'); END;")?;
        Ok(())
    })?;
    f.write("entry.ts", "import './new';\n")?;
    f.write("new.ts", "export const replacement = 1;\n")?;
    let output = f.codemap(&["index", "--full"], "")?;
    if output.status.success() || !String::from_utf8(output.stderr)?.contains("interrupted link") {
        bail!("expected a failed relink");
    }
    let targets = || -> Result<Vec<String>> {
        Ok(store
            .conn()
            .prepare("SELECT target FROM imports")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    };
    assert_eq!(targets()?, ["old.ts"]);
    store.conn().execute_batch("DROP TRIGGER fail_link")?;
    f.json::<IndexOutput>(&["index", "--full"])?;
    assert_eq!(targets()?, ["new.ts"]);
    Ok(())
}

#[test]
fn inventory_relink_skips_obsolete_sources_but_checks_surviving_imports() -> Result<()> {
    let f = Fixture::new()?;
    f.write("retired/deleted.ts", "import 'gone';")?;
    f.write("retired/replaced.ts", "import 'obsolete';")?;
    f.write("kept.ts", "import './value';")?;
    f.write("value.ts", "export const value = 1;")?;
    f.init()?;
    f.json::<IndexOutput>(&["index"])?;
    f.write("retired/tsconfig.json", "{bad")?;
    let live = f.codemap(&["diagnostics"], "")?;
    assert!(!live.status.success());
    assert!(String::from_utf8(live.stderr)?.contains("tsconfig.json"));
    std::fs::remove_file(f.root()?.join("retired/deleted.ts"))?;
    f.write("retired/replaced.ts", "export const current = 1;")?;
    std::fs::remove_file(f.root()?.join("value.ts"))?;
    let report: Diagnostics = f.json(&["diagnostics"])?;
    assert!(
        report
            .page
            .index_notes
            .iter()
            .any(|s| s.contains("tsconfig.json"))
    );
    assert_eq!(report.unresolved_imports.len(), 1);
    assert_eq!(report.unresolved_imports[0].path, "kept.ts");
    f.write("retired/tsconfig.json", "{}")?;
    f.write("value.ts", "export const value = 2;")?;
    assert_eq!(imports_of(&f.json(&["context", "kept.ts"])?), ["value.ts"]);
    Ok(())
}

#[test]
fn inventory_relink_proposed_shadowing_matches_cycles_on_disk() -> Result<()> {
    use codemap::hooks::policy::ProposedFileArg;
    for (spec, target, manifest) in [
        ("./util", "util.ts", None),
        ("tools", "pkg/index.ts", Some("pkg/package.json")),
    ] {
        let f = Fixture::new()?;
        f.init()?;
        f.write("entry.ts", &format!("import '{spec}';"))?;
        f.write("util.js", "export const fallback = 1;")?;
        let caller = || f.json::<FileContext>(&["context", "entry.ts"]);
        let previous = caller()?;
        let reverse = if manifest.is_some() {
            "import '../entry';"
        } else {
            "import './entry';"
        };
        let package = r#"{"name":"tools","main":"index.ts"}"#;
        let unrelated = if manifest.is_some() {
            "pkg/unrelated.ts"
        } else {
            "unrelated.ts"
        };
        for (path, cycle) in [(unrelated, false), (target, true)] {
            let mut writes = vec![ProposedFileArg::Write {
                path: path.into(),
                content: reverse.into(),
            }];
            if let Some(name) = manifest.filter(|_| cycle) {
                writes.push(ProposedFileArg::Write {
                    path: name.into(),
                    content: package.into(),
                });
            }
            let result = f.codemap(
                &["check", "--json", "--stdin-json"],
                &serde_json::to_string(&writes)?,
            )?;
            let report: serde_json::Value = serde_json::from_slice(&result.stdout)?;
            assert_eq!(result.status.success(), !cycle, "{spec} {path}: {report}");
            assert_eq!(report["ok"], !cycle);
            if cycle {
                assert!(
                    report["diagnostics"]
                        .as_array()
                        .is_some_and(|ds| ds.iter().any(|d| d["code"] == "codemap/cycle"))
                );
            }
            assert_eq!(previous.imports, caller()?.imports);
        }
        f.write(target, reverse)?;
        if let Some(name) = manifest {
            f.write(name, package)?;
        }
        for full in [false, true] {
            if full {
                f.json::<IndexOutput>(&["index", "--full"])?;
            }
            assert_eq!(imports_of(&caller()?), [target]);
            assert_eq!(
                f.json::<FileContext>(&["context", target])?
                    .direct_dependents,
                1
            );
            assert_eq!(
                f.json::<Diagnostics>(&["diagnostics"])?.import_cycles.len(),
                1
            );
        }
        std::fs::remove_file(f.root()?.join(target))?;
        if let Some(name) = manifest {
            std::fs::remove_file(f.root()?.join(name))?;
        }
        assert_eq!(previous.imports, caller()?.imports);
    }
    Ok(())
}

#[test]
fn inventory_relink_refreshes_external_jsx_composition_both_ways() -> Result<()> {
    let f = Fixture::new()?;
    f.write("button.tsx", "import { Button as Base } from 'controls'; export function Button(props) { return <Base {...props} />; }")?;
    f.write("owner.ts", "export const Button = 1;")?;
    f.init()?;
    let check_alias = |internal: bool| -> Result<()> {
        let diagnostics: Diagnostics = f.json(&["diagnostics"])?;
        let alias = diagnostics.indirections.iter().any(|entry| {
            entry.path == "button.tsx" && entry.kind == "alias" && entry.specifier == "controls"
        });
        assert_eq!(alias, internal, "{:?}", diagnostics.indirections);
        let entry: FileContext = f.json(&["context", "button.tsx"])?;
        assert_eq!(imports_of(&entry).contains(&"owner.ts"), internal);
        Ok(())
    };
    check_alias(false)?;
    for (config, internal) in [
        (
            r#"{"compilerOptions":{"paths":{"controls":["./owner.ts"]}}}"#,
            true,
        ),
        ("{}", false),
    ] {
        f.write("tsconfig.json", config)?;
        check_alias(internal)?;
        f.json::<IndexOutput>(&["index", "--full"])?;
        check_alias(internal)?;
    }
    Ok(())
}

#[test]
fn sync_recovers_from_interrupted_relink_and_serializes_concurrent_writers() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/b.ts", "export const b = 1;\n")?;
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nexport const a = b;\n",
    )?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("src/helper.rs", "pub fn h() {}\n")?;
    f.write(
        "src/lib.rs",
        "mod helper;\nuse crate::helper::h;\npub fn run() { h(); }\n",
    )?;
    f.commit_all("Ada", "init")?;
    f.init()?;
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!("sync failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    let db_path = f
        .root()?
        .join(".codemap")
        .join(format!("index-v{}.sqlite3", codemap::store::SCHEMA_VERSION));
    {
        let mut store = codemap::store::Store::open(&db_path)?;
        store.write(|tx| {
            tx.execute(
                "UPDATE imports SET target = NULL WHERE src IN (SELECT id FROM files WHERE lang = 'typescript')",
                [],
            )?;
            tx.execute(
                "DELETE FROM imports WHERE src IN (SELECT id FROM files WHERE lang = 'rust')",
                [],
            )?;
            codemap::store::set_meta(tx, "sync_dirty", "1")?;
            Ok(())
        })?;
    }
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!("sync failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    let fc: FileContext = f.json(&["context", "src/b.ts"])?;
    if fc.direct_dependents != 1 {
        bail!("sync did not recover JS relink after sync_dirty was set: {fc:?}");
    }
    let fc_rs: FileContext = f.json(&["context", "src/helper.rs"])?;
    if fc_rs.direct_dependents != 1 {
        bail!("sync did not recover Rust relink after sync_dirty was set: {fc_rs:?}");
    }
    {
        let store = codemap::store::Store::open(&db_path)?;
        if codemap::store::get_meta(store.conn(), "sync_dirty")?.is_some() {
            bail!("sync_dirty remained set after recovery sync");
        }
    }

    let mut children: Vec<Child> = Vec::new();
    for _ in 0..4 {
        let mut cmd = Command::new(codemap_bin());
        f.isolate(&mut cmd);
        cmd.args(["index"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        children.push(cmd.spawn()?);
    }
    for child in children {
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!(
                "concurrent sync failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    let fc_after: FileContext = f.json(&["context", "src/b.ts"])?;
    if fc_after.direct_dependents != 1 {
        bail!("concurrent sync corrupted edges: {fc_after:?}");
    }
    Ok(())
}
