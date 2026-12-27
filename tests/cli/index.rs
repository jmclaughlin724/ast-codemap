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
use crate::support::two_commits_of_src_and_docs;
use crate::support::typescript;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::claude_code_hooks::HookPermissionDecision;
use codemap::generated::claude_code_hooks::PostToolUseHookInput;
use codemap::generated::claude_code_hooks::PostToolUseHookInputHookEventName;
use codemap::generated::claude_code_hooks::SyncHookJsonOutputHookSpecificOutput;
use codemap::generated::claude_code_tools::FileWriteInput;
use codemap::owners::Owned;
use codemap::render::Diagnostics;
use codemap::render::FileContext;
use codemap::render::Impact;
use codemap::render::Ownership;
use codemap::render::ProjectInfo;
use codemap::render::RepoMap;
use codemap::render::SymbolHits;
use codemap::render::UnparsedFile;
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
fn non_git_work_tree_indexes_checks_and_reports_empty_git_state() -> Result<()> {
    let f = Fixture::new()?;
    std::fs::remove_dir_all(f.repo.path().join(".git"))?;
    f.write(".gitignore", "src/ignored.ts\n")?;
    f.write("src/ignored.ts", "export const ignored = 1;\n")?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.init()?;
    let index: serde_json::Value = f.json(&["index"])?;
    if index["index"]["files"] != 1 || index["history"]["commits"] != 0 {
        bail!("unexpected non-git index: {index:?}");
    }
    let project: serde_json::Value = f.json(&["project"])?;
    if project["git"]["branch"] != serde_json::Value::Null
        || project["git"]["head"] != serde_json::Value::Null
        || project["git"]["changed_files"] != serde_json::json!([])
    {
        bail!("unexpected non-git project state: {project}");
    }
    f.write(
        "src/a.ts",
        "import { missing } from './missing';\nexport const a = missing;\n",
    )?;
    let check = f.codemap(&["check", "--json", "src/a.ts"], "")?;
    if check.status.success()
        || !String::from_utf8_lossy(&check.stdout).contains("codemap/unresolved-import")
    {
        bail!("non-git check missed unresolved import: {check:?}");
    }
    let diagnostics: serde_json::Value = f.json(&["diagnostics"])?;
    if diagnostics["unresolved_imports"][0]["specifier"] != "./missing" {
        bail!("non-git diagnostics missed unresolved import: {diagnostics}");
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
fn concurrent_history_updates_count_each_commit_once() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write("a.ts", "export const a = 0;\n")?;
    f.commit_all("Ada", "c0")?;
    f.json::<serde_json::Value>(&["index"])?;
    for i in 1..=120 {
        f.write("a.ts", &format!("export const a = {i};\n"))?;
        f.commit_all("Ada", &format!("c{i}"))?;
    }
    let mut children = Vec::new();
    for _ in 0..6 {
        children.push(
            f.isolate(&mut Command::new(codemap_bin()))
                .args(["--json", "owners"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?,
        );
    }
    for child in children {
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr));
        }
    }
    let owners: Ownership = f.json(&["owners"])?;
    let revisions = owners
        .files
        .iter()
        .find(|file| file.path == "a.ts")
        .map(|file| file.revisions);
    if revisions != Some(121) {
        bail!("a.ts has 121 commits, history counted {revisions:?}");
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
fn history_inputs_follow_effective_mailmap() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src.ts", "export const value = 1;")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let owner = || -> Result<String> {
        let ctx: FileContext = f.json(&["context", "src.ts"])?;
        Ok(ctx
            .main_developer
            .ok_or_else(|| anyhow!("missing owner"))?
            .name)
    };
    assert_eq!(owner()?, "Ada");
    f.write(".mailmap", "Mapped <ada@example.com>\n")?;
    assert_eq!(owner()?, "Mapped");
    f.write(".mailmap", "Updated <ada@example.com>\n")?;
    f.commit_all("Ada", "change mapping")?;
    assert_eq!(owner()?, "Updated");
    f.json::<IndexOutput>(&["index", "--full"])?;
    assert_eq!(owner()?, "Updated");
    Ok(())
}

#[test]
fn history_inputs_follow_shallow_boundaries_under_stationary_head() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    for i in 0..7 {
        f.write("src.ts", &format!("export const value = {i};"))?;
        f.write("data.sql", &format!("-- {i}"))?;
        f.commit_all("Ada", &format!("rev {i}"))?;
    }
    let clone = f.home.path().join("shallow");
    let url = format!("file://{}", f.root()?.display());
    f.git_as(
        "Ada",
        &[
            "clone",
            "--depth=2",
            &url,
            clone.to_str().ok_or_else(|| anyhow!("path"))?,
        ],
    )?;
    let context = || f.json_in::<FileContext>(&clone, &["context", "src.ts"]);
    for (depth, args) in [(2, None), (5, Some("--deepen=3")), (7, Some("--unshallow"))] {
        if let Some(arg) = args {
            f.git_in(&clone, "Ada", &["fetch", arg])?;
        }
        let current = context()?;
        assert_eq!(current.revisions, depth);
        assert_eq!(
            current
                .page
                .index_notes
                .iter()
                .any(|s| s.contains("shallow")),
            depth != 7
        );
        f.json_in::<IndexOutput>(&clone, &["index", "--full"])?;
        let rebuilt = context()?;
        assert_eq!(current.revisions, rebuilt.revisions);
        assert_eq!(current.co_changes, rebuilt.co_changes);
        assert_eq!(current.main_developer, rebuilt.main_developer);
        assert_eq!(current.page.index_notes, rebuilt.page.index_notes);
    }
    Ok(())
}

#[test]
fn logical_coupling_includes_non_code_files_and_rename_preserves_history() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/store.ts", "export const v = 0;\n")?;
    f.write("src/schema.sql", "-- v0\n")?;
    f.init()?;
    f.commit_all("Ada", "init")?;
    for i in 1..6 {
        f.write("src/store.ts", &format!("export const v = {i};\n"))?;
        f.write("src/schema.sql", &format!("-- v{i}\n"))?;
        f.commit_all("Ada", &format!("rev {i}"))?;
    }
    f.git_as("Bob", &["mv", "src/store.ts", "src/db_store.ts"])?;
    f.git_as("Bob", &["commit", "-q", "-m", "rename store"])?;

    let ctx: FileContext = f.json(&["context", "src/db_store.ts"])?;
    if ctx.revisions != 6 {
        bail!("expected 6 revisions, got {}", ctx.revisions);
    }
    let dev = ctx
        .main_developer
        .ok_or_else(|| anyhow!("missing main_developer"))?;
    if dev.name != "Ada" || dev.ownership != 100 {
        bail!("unexpected main_developer: {dev:?}");
    }
    let top_co = ctx
        .co_changes
        .first()
        .ok_or_else(|| anyhow!("missing co_changes[0]"))?;
    if top_co.path != "src/schema.sql" || top_co.strength.degree != 100 {
        bail!("unexpected co_changes[0]: {top_co:?}");
    }
    Ok(())
}

#[test]
fn code_links_to_non_code_files_with_owners_context_and_hooks() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("go.mod", "module example.com/app\n\ngo 1.23\n")?;
    f.write(
        "package.json",
        r#"{"name":"web","scripts":{"test":"vitest"}}"#,
    )?;
    f.write("package-lock.json", r#"{"lockfileVersion":3}"#)?;
    f.write(
        ".gitattributes",
        "package-lock.json linguist-generated=true linguist-vendored=false\n",
    )?;
    f.write(
        ".github/CODEOWNERS",
        "* @org/all\nglossary.md @org/docs\n/docs/ @org/domain-owners\n/db/ @org/data\n",
    )?;
    f.write(
        "db/001_users.sql",
        "CREATE TABLE users (\n  id INTEGER PRIMARY KEY,\n  email TEXT NOT NULL\n);\n",
    )?;
    f.write(
        "db/002_active.sql",
        "CREATE VIEW active_users AS SELECT id, email FROM users;\n",
    )?;
    f.write("db/all.sql", "SELECT id FROM users;\n")?;
    f.write(
        "src/lib.rs",
        "pub const SCHEMA: &str = include_str!(\"../db/001_users.sql\");\npub fn q() { let _ = sqlx::query_file!(\"db/002_active.sql\"); }\n",
    )?;
    f.write(
        "tests/db_test.rs",
        "use app::SCHEMA;\n#[test]\nfn has_schema() { let _ = SCHEMA.len(); }\n",
    )?;
    f.write("store/queries/q.sql", "SELECT * FROM users;\n")?;
    f.write(
        "store/embed.go",
        "package store\n\nimport _ \"embed\"\n\n//go:embed queries/*.sql\nvar Queries string\n",
    )?;
    f.write("web/config.json", r#"{"api":"v1"}"#)?;
    f.write(
        "web/app.ts",
        "import cfg from \"./config.json\";\nexport const api = cfg.api;\n",
    )?;
    f.write(
        "web/app.test.ts",
        "import { api } from \"./app\";\ntest(\"api\", () => { void api; });\n",
    )?;
    f.write("docs/glossary.md", "# Glossary\n\nTerms.\n")?;
    f.write("tmp.log", "v0\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    for i in 1..6 {
        f.write("docs/glossary.md", &format!("# Glossary v{i}\n"))?;
        f.write("tmp.log", &format!("v{i}\n"))?;
        f.commit_all("Ada", &format!("gloss {i}"))?;
    }
    f.write(".gitignore", "tmp.log\n")?;
    f.commit_all("Ada", "ignore tmp.log")?;

    let users_sym: SymbolHits = f.json(&["symbols", "users"])?;
    if users_sym.hits.iter().any(|h| h.path.starts_with("db/")) {
        bail!(
            "codemap reads no symbols from .sql files: {:?}",
            users_sym.hits
        );
    }
    let schema: FileContext = f.json(&["context", "db/001_users.sql"])?;
    if schema.lang.is_some() {
        bail!("expected db/001_users.sql lang=None, got {:?}", schema.lang);
    }

    let diag: Diagnostics = f.json(&["diagnostics"])?;
    if !diag.unresolved_imports.is_empty() {
        bail!(
            "unexpected unresolved imports: {:?}",
            diag.unresolved_imports
        );
    }

    let gloss: FileContext = f.json(&["context", "docs/glossary.md"])?;
    if gloss.lang.is_some() {
        bail!("expected glossary lang=None, got {:?}", gloss.lang);
    }
    if gloss.codeowners
        != Some(Owned {
            owners: vec!["@org/domain-owners".to_string()],
            pattern: "/docs/".to_string(),
        })
    {
        bail!("unexpected glossary codeowners: {:?}", gloss.codeowners);
    }
    if gloss.main_developer.as_ref().map(|d| d.name.as_str()) != Some("Ada") {
        bail!(
            "unexpected glossary main_developer: {:?}",
            gloss.main_developer
        );
    }
    if gloss.co_changes.iter().any(|c| c.path == "tmp.log") {
        bail!(
            "gitignored tmp.log leaked into co_changes: {:?}",
            gloss.co_changes
        );
    }

    let owners_docs: Ownership = f.json(&["owners", "docs"])?;
    if !owners_docs.files.iter().any(|entry| {
        entry.path == "docs/glossary.md"
            && entry
                .codeowners
                .as_ref()
                .is_some_and(|co| co.owners == vec!["@org/domain-owners".to_string()])
    }) {
        bail!("missing glossary owner: {:?}", owners_docs.files);
    }
    let lock: FileContext = f.json(&["context", "package-lock.json"])?;
    if !lock.generated {
        bail!("package-lock.json must be marked generated via .gitattributes");
    }

    for (target, expected) in [
        (
            "db/001_users.sql",
            ["src/lib.rs", "tests/db_test.rs"].as_slice(),
        ),
        (
            "db/002_active.sql",
            ["src/lib.rs", "tests/db_test.rs"].as_slice(),
        ),
        ("store/queries/q.sql", ["store/embed.go"].as_slice()),
        ("db/all.sql", [].as_slice()),
    ] {
        let imp: Impact = f.json(&["impact", target])?;
        let deps: Vec<&str> = imp.dependents.iter().map(|d| d.path.as_str()).collect();
        if deps != expected {
            bail!("{target}: expected dependents {expected:?}, got {deps:?}");
        }
    }
    let sql_imp: Impact = f.json(&["impact", "db/001_users.sql"])?;
    if !sql_imp.tests.contains(&"tests/db_test.rs".to_string()) {
        bail!("missing tests/db_test.rs in {:?}", sql_imp.tests);
    }

    let json_imp: Impact = f.json(&["impact", "web/config.json"])?;
    if !json_imp.dependents.iter().any(|d| d.path == "web/app.ts") {
        bail!("missing web/app.ts in {:?}", json_imp.dependents);
    }
    if !json_imp.tests.contains(&"web/app.test.ts".to_string()) {
        bail!("missing web/app.test.ts in {:?}", json_imp.tests);
    }

    let proj: ProjectInfo = f.json(&["project"])?;
    if proj.languages.keys().any(|l| l == "sql") {
        bail!("sql is not a parsed language: {:?}", proj.languages);
    }
    if proj.other_files < 6 {
        bail!("expected >= 6 other_files, got {}", proj.other_files);
    }

    let root = f.root()?;
    let pre_gloss = f
        .claude_hook(
            "pre-edit",
            &claude_pre_edit(&root, "s-noncode", &root.join("docs/glossary.md"))?,
        )?
        .ok_or_else(|| anyhow!("missing pre_gloss"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(gloss_out)) =
        pre_gloss.hook_specific_output
    else {
        bail!("expected PreToolUse output for glossary: {pre_gloss:?}");
    };
    if !gloss_out
        .additional_context
        .as_deref()
        .unwrap_or_default()
        .contains("@org/domain-owners")
    {
        bail!("missing @org/domain-owners in {gloss_out:?}");
    }
    let pre_sql = f
        .claude_hook(
            "pre-edit",
            &claude_pre_edit(&root, "s-noncode", &root.join("db/001_users.sql"))?,
        )?
        .ok_or_else(|| anyhow!("missing pre_sql"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(sql_out)) =
        pre_sql.hook_specific_output
    else {
        bail!("expected PreToolUse output for sql: {pre_sql:?}");
    };
    let sql_ctx = sql_out.additional_context.as_deref().unwrap_or_default();
    if !sql_ctx.contains("@org/data") || !sql_ctx.contains("src/lib.rs") {
        bail!("unexpected sql_ctx: {sql_ctx}");
    }
    Ok(())
}

#[test]
fn unparsed_tree_sitter_files_are_reported_while_empty_files_stay_parsed() -> Result<()> {
    let f = Fixture::new()?;
    f.write("pkg/__init__.py", "")?;
    f.write("bad.rs", "pub fn (((\n")?;
    f.write("bad.py", "def (((\n")?;
    f.write("bad.go", "package p\nfunc (((\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if d.unparsed_files
        != vec![
            UnparsedFile {
                path: "bad.go".to_string(),
                reason: "syntax error".to_string(),
            },
            UnparsedFile {
                path: "bad.py".to_string(),
                reason: "syntax error".to_string(),
            },
            UnparsedFile {
                path: "bad.rs".to_string(),
                reason: "syntax error".to_string(),
            },
        ]
    {
        bail!("unexpected unparsed_files: {:?}", d.unparsed_files);
    }
    Ok(())
}

#[test]
fn unparsed_files_are_reported_in_diagnostics() -> Result<()> {
    let f = Fixture::new()?;
    f.write("good.ts", "export const ok = 1;\n")?;
    f.write("bad.ts", "export function (((\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if d.unparsed_files
        != vec![UnparsedFile {
            path: "bad.ts".to_string(),
            reason: "syntax error".to_string(),
        }]
    {
        bail!("unexpected unparsed_files: {:?}", d.unparsed_files);
    }
    let m: RepoMap = f.json(&["map"])?;
    if m.unparsed_files != 1 {
        bail!("expected 1 unparsed file in map, got {}", m.unparsed_files);
    }
    Ok(())
}

#[test]
fn hidden_files_are_indexed_and_git_internals_are_not() -> Result<()> {
    let f = Fixture::new()?;
    f.write(".github/workflows/ci.yml", "on: push\n")?;
    f.write(".oxlintrc.json", "{}\n")?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    for path in [".github/workflows/ci.yml", ".oxlintrc.json"] {
        let ctx: FileContext = f.json(&["context", path])?;
        if ctx.path != path || ctx.lang.is_some() {
            bail!("{path} must be indexed as a non-AST file: {ctx:?}");
        }
    }
    let listed = f
        .isolate(&mut Command::new("git"))
        .args(["ls-files", "--cached", "--others", "--exclude-standard"])
        .output()?;
    if !listed.status.success() {
        bail!("git ls-files: {}", String::from_utf8_lossy(&listed.stderr));
    }
    let git_files = String::from_utf8(listed.stdout)?.lines().count();
    let out = f.codemap(&["--json", "index"], "")?;
    if !out.status.success() {
        bail!("codemap index: {}", String::from_utf8_lossy(&out.stderr));
    }
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let tracked = report["index"]["tracked_files"]
        .as_u64()
        .ok_or_else(|| anyhow!("no index.tracked_files in {report}"))?;
    if usize::try_from(tracked)? != git_files {
        bail!("the index tracks {tracked} files, git lists {git_files}");
    }
    Ok(())
}

#[test]
fn a_sparse_checkout_indexes_its_checked_out_files_with_their_full_history() -> Result<()> {
    let f = Fixture::new()?;
    two_commits_of_src_and_docs(&f)?;
    let sparse = f.home.path().join("sparse");
    let origin = f.root()?.display().to_string();
    let target = sparse.display().to_string();
    f.git_in(
        f.home.path(),
        "Ada",
        &["clone", "-q", "--sparse", &origin, &target],
    )?;
    f.git_in(&sparse, "Ada", &["sparse-checkout", "set", "src"])?;
    if sparse.join("docs").exists() {
        bail!("the sparse checkout must leave docs/ out of the work tree");
    }
    f.init_in(&sparse)?;
    let _: IndexOutput = f.json_in(&sparse, &["index"])?;
    let context: FileContext = f.json_in(&sparse, &["context", "src/a.ts"])?;
    if context.revisions != 2 || imports_of(&context) != ["src/b.ts"] {
        bail!(
            "src/a.ts must keep 2 revisions and its import of src/b.ts, got {} and {:?}",
            context.revisions,
            imports_of(&context)
        );
    }
    let outside = f.codemap_in(&sparse, &["context", "docs/d.ts"], "")?;
    if outside.status.success() {
        bail!("a path outside the sparse checkout must not be in the index");
    }
    Ok(())
}

#[test]
fn a_linked_worktree_keeps_its_own_index_and_reads_the_shared_history() -> Result<()> {
    let f = Fixture::new()?;
    two_commits_of_src_and_docs(&f)?;
    let linked = f.home.path().join("linked");
    let target = linked.display().to_string();
    f.git_as("Ada", &["worktree", "add", "-q", "-b", "linked", &target])?;
    f.init_in(&linked)?;
    let _: IndexOutput = f.json_in(&linked, &["index"])?;
    let context: FileContext = f.json_in(&linked, &["context", "src/a.ts"])?;
    if context.revisions != 2 || imports_of(&context) != ["src/b.ts"] {
        bail!(
            "src/a.ts in the linked worktree must keep 2 revisions and its import of src/b.ts, got {} and {:?}",
            context.revisions,
            imports_of(&context)
        );
    }
    if !linked.join(".codemap").is_dir() || f.repo.path().join(".codemap").exists() {
        bail!("the linked worktree must hold its own index and the main work tree none");
    }
    Ok(())
}

#[test]
fn a_submodules_files_are_indexed_with_the_parent_work_tree() -> Result<()> {
    let f = Fixture::new()?;
    let lib = f.home.path().join("lib");
    std::fs::create_dir_all(&lib)?;
    f.git_in(&lib, "Ada", &["init", "-q", "-b", "main"])?;
    std::fs::write(lib.join("lib.ts"), "export const lib = 1;\n")?;
    f.git_in(&lib, "Ada", &["add", "-A"])?;
    f.git_in(&lib, "Ada", &["commit", "-q", "-m", "lib"])?;
    f.write(
        "src/a.ts",
        "import { lib } from \"../vendor/lib/lib\";\nexport const a = lib;\n",
    )?;
    f.commit_all("Ada", "app")?;
    let source = lib.display().to_string();
    f.git_as(
        "Ada",
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &source,
            "vendor/lib",
        ],
    )?;
    f.commit_all("Ada", "vendor lib")?;
    f.init()?;
    let _: IndexOutput = f.json(&["index"])?;
    let vendored: FileContext = f.json(&["context", "vendor/lib/lib.ts"])?;
    if !vendored.parsed || vendored.direct_dependents != 1 {
        bail!(
            "the submodule's lib.ts must be parsed with one dependent, got parsed {} and {} dependents",
            vendored.parsed,
            vendored.direct_dependents
        );
    }
    let app: FileContext = f.json(&["context", "src/a.ts"])?;
    if imports_of(&app) != ["vendor/lib/lib.ts"] {
        bail!(
            "src/a.ts must import the submodule's lib.ts, got {:?}",
            imports_of(&app)
        );
    }
    Ok(())
}

#[test]
fn paths_that_are_not_utf8_are_rejected_before_indexing() -> Result<()> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let invalid = std::path::Path::new(OsStr::from_bytes(b"src/bad\xff.ts"));
    if codemap::repo::rel_string(invalid).is_some()
        || codemap::repo::rel_string(std::path::Path::new("src/good.ts")).as_deref()
            != Some("src/good.ts")
    {
        bail!("unexpected UTF-8 path handling");
    }
    Ok(())
}

#[test]
fn a_large_source_file_is_parsed_to_its_last_line() -> Result<()> {
    const LINES: usize = 60_000;
    let f = Fixture::new()?;
    let mut text = String::new();
    for i in 0..LINES {
        text.push_str(&format!("export const value{i} = {i};\n"));
    }
    text.push_str("export function lastSymbolInTheLargeFile() {\n  return 1;\n}\n");
    f.write("src/large.ts", &text)?;
    f.write(
        "src/use.ts",
        "import { value1 } from \"./large\";\nexport const used = value1;\n",
    )?;
    f.commit_all("Ada", "large")?;
    f.init()?;
    let _: IndexOutput = f.json(&["index"])?;
    let hits: SymbolHits = f.json(&["symbols", "lastSymbolInTheLargeFile"])?;
    let last_line = u32::try_from(LINES + 1)?;
    let found: Vec<(&str, u32)> = hits
        .hits
        .iter()
        .map(|hit| (hit.path.as_str(), hit.line))
        .collect();
    if found != [("src/large.ts", last_line)] {
        bail!("the last function must be found at src/large.ts:{last_line}, got {found:?}");
    }
    let large: FileContext = f.json(&["context", "src/large.ts"])?;
    if !large.parsed || large.direct_dependents != 1 {
        bail!(
            "src/large.ts must be parsed with one dependent, got parsed {} and {} dependents",
            large.parsed,
            large.direct_dependents
        );
    }
    Ok(())
}

#[test]
fn every_symbol_kind_variant_is_emitted_by_an_extractor() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write(
        "src/lib.rs",
        "pub struct SymStruct;\npub union SymUnion { a: u32, b: f32 }\npub enum SymEnum { A }\npub type SymType = u32;\npub trait SymTrait { fn sym_trait_m(&self) {} }\npub mod sym_mod { pub fn sym_free_fn() {} }\n#[macro_export]\nmacro_rules! sym_macro { () => {}; }\nimpl SymStruct { pub fn sym_impl_m(&self) {} }\n",
    )?;
    f.write(
        "src/app.ts",
        "export namespace SymNs { export const symV = 1; }\nexport interface SymIface { x: number }\nexport class SymClass { symRun() {} }\nexport enum SymTsEnum { X }\nexport type SymTsType = string;\nexport function symTsFn() {}\nexport const symVar = 42;\n",
    )?;
    f.write(
        "src/mod.py",
        "SYM_CONST = 1\nclass SymPyClass:\n    def sym_py_method(self):\n        pass\ndef sym_py_fn():\n    pass\n",
    )?;
    f.write("go.mod", "module example.com/demo\n\ngo 1.24\n")?;
    f.write(
        "main.go",
        "package main\ntype SymGoStruct struct{}\ntype SymGoIface interface{}\ntype SymGoAlias int\nfunc (SymGoStruct) SymGoMethod() {}\nfunc SymGoFunc() {}\n",
    )?;
    f.init()?;
    let idx = f.codemap(&["index"], "")?;
    if !idx.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&idx.stderr));
    }

    let mut emitted = std::collections::BTreeSet::new();
    for kind in <codemap::facts::SymbolKind as strum::VariantNames>::VARIANTS {
        let hits: SymbolHits = f.json(&["symbols", "sym", "--kind", kind])?;
        if !hits.hits.is_empty() {
            emitted.insert(*kind);
        }
    }
    let missing: Vec<&str> = <codemap::facts::SymbolKind as strum::VariantNames>::VARIANTS
        .iter()
        .copied()
        .filter(|kind| !emitted.contains(kind))
        .collect();
    if !missing.is_empty() {
        bail!("SymbolKind variants never emitted by any extractor: {missing:?}");
    }

    let schema_path =
        std::env::current_dir()?.join("docs/_generated/tools/symbol_search.input.schema.json");
    let schema_text = std::fs::read_to_string(&schema_path)?;
    for kind in <codemap::facts::SymbolKind as strum::VariantNames>::VARIANTS {
        let needle = format!("\"{kind}\"");
        if !schema_text.contains(&needle) {
            bail!("symbol_search.input.schema.json missing SymbolKind variant {kind}");
        }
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
fn incomplete_discovery_never_publishes_a_removal() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/entry.ts", "import './provider';\n")?;
    f.write("src/provider.ts", "export const provider = 1;\n")?;
    f.init()?;
    let original: FileContext = f.json(&["context", "src/provider.ts"])?;
    assert_eq!(original.direct_dependents, 1);
    let repo = codemap::repo::Repo::require(&f.root()?)?;
    for invalid in [b"\xff\nprovider.ts\n".as_slice(), b"{broken\nprovider.ts\n"] {
        std::fs::write(repo.root.join("src/.ignore"), invalid)?;
        for args in [&["diagnostics", "--json"][..], &["index", "--full"]] {
            let output = f.codemap(args, "")?;
            let error = String::from_utf8(output.stderr)?;
            if output.status.success() || !error.contains(".ignore") {
                bail!("{args:?} accepted an incomplete ignore file: {error}");
            }
            let snapshot = codemap::store::Store::open_snapshot(&repo.db_path)?;
            let edges: i64 = snapshot.conn().query_row(
                "SELECT count(*) FROM imports i JOIN files f ON i.target = f.path WHERE f.path = 'src/provider.ts'",
                [], |r| r.get(0),
            )?;
            assert_eq!(edges, 1);
        }
    }
    f.write("src/.ignore", "provider.ts\n")?;
    let report: IndexOutput = f.json(&["index"])?;
    assert_eq!(report.index.removed, 1);
    f.write("src/.ignore", "")?;
    let restored: FileContext = f.json(&["context", "src/provider.ts"])?;
    assert_eq!(restored.direct_dependents, 1);
    std::fs::remove_file(repo.root.join("src/provider.ts"))?;
    let report: IndexOutput = f.json(&["index"])?;
    assert_eq!(report.index.removed, 1);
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

fn verify_ignore_source(f: &Fixture, root: &Path, rules: &Path, source: &str) -> Result<()> {
    let path = root.join(source);
    std::fs::write(&path, "export const kept = 1;\n")?;
    f.init_in(root)?;
    let _: IndexOutput = f.json_in(root, &["index"])?;
    let db = codemap::repo::Repo::require(root)?.db_path;
    let indexed = || -> Result<bool> {
        let snapshot = codemap::store::Store::open_snapshot(&db)?;
        Ok(snapshot.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE path=?1)",
            [source],
            |row| row.get(0),
        )?)
    };
    assert!(indexed()?);
    for bytes in [b"\xff\nkept.ts\n".as_slice(), b"{invalid\nkept.ts\n"] {
        std::fs::write(rules, bytes)?;
        for args in [&["diagnostics", "--json"][..], &["index", "--full"]] {
            let output = f.codemap_in(root, args, "")?;
            if output.status.success()
                || !String::from_utf8(output.stderr)?.contains(&rules.display().to_string())
            {
                bail!(
                    "incomplete ignore source accepted or not identified: {}",
                    rules.display()
                );
            }
            assert!(indexed()?);
        }
    }
    std::fs::write(rules, "kept.ts\n")?;
    f.json_in::<IndexOutput>(root, &["index"])?;
    assert!(!indexed()?);
    std::fs::write(rules, "")?;
    f.json_in::<IndexOutput>(root, &["index"])?;
    assert!(indexed()?);
    Ok(())
}

#[test]
fn inventory_parent_rules_must_be_complete() -> Result<()> {
    let f = Fixture::new()?;
    let parent = dunce::canonicalize(f.home.path())?;
    let root = parent.join("nested");
    std::fs::create_dir(&root)?;
    f.git_in(&root, "Ada", &["init", "-q"])?;
    verify_ignore_source(&f, &root, &parent.join(".ignore"), "kept.ts")
}

#[test]
fn inventory_global_rules_must_be_complete() -> Result<()> {
    let f = Fixture::new()?;
    let home = dunce::canonicalize(f.home.path())?;
    let rules = home.join("excludes");
    std::fs::write(
        home.join("empty.gitconfig"),
        format!("[core]\n  excludesFile = {}\n", rules.display()),
    )?;
    verify_ignore_source(&f, &f.root()?, &rules, "kept.ts")
}

#[test]
fn inventory_nested_excludes_must_be_complete() -> Result<()> {
    let f = Fixture::new()?;
    let nested = f.root()?.join("nested");
    std::fs::create_dir(&nested)?;
    f.git_in(&nested, "Ada", &["init", "-q"])?;
    verify_ignore_source(
        &f,
        &f.root()?,
        &nested.join(".git/info/exclude"),
        "nested/kept.ts",
    )
}

#[test]
fn inventory_linked_excludes_must_be_complete() -> Result<()> {
    let f = Fixture::new()?;
    two_commits_of_src_and_docs(&f)?;
    let linked = dunce::canonicalize(f.home.path())?.join("linked");
    f.git_as(
        "Ada",
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked",
            &linked.display().to_string(),
        ],
    )?;
    verify_ignore_source(&f, &linked, &f.root()?.join(".git/info/exclude"), "kept.ts")
}

#[test]
fn inventory_full_rebuild_rolls_back_on_history_error() -> Result<()> {
    let f = Fixture::new()?;
    f.write("entry.ts", "export const before = 1;")?;
    f.commit_all("Ada", "initial")?;
    f.init()?;
    f.json::<IndexOutput>(&["index"])?;
    let db = codemap::repo::Repo::require(&f.root()?)?.db_path;
    let state = || -> Result<(String, i64, String)> {
        let snapshot = codemap::store::Store::open_snapshot(&db)?;
        Ok(snapshot.conn().query_row("SELECT name,(SELECT count(*) FROM file_revs), (SELECT integrity_check FROM pragma_integrity_check) FROM symbols", [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?)
    };
    let original = state()?;
    assert_eq!(original, ("before".into(), 1, "ok".into()));
    let store = codemap::store::Store::open(&db)?;
    store.conn().execute_batch("CREATE TRIGGER stop_history BEFORE INSERT ON file_revs BEGIN SELECT RAISE(ABORT,'interrupted history'); END;")?;
    f.write("entry.ts", "export const replacement = 2;")?;
    let output = f.codemap(&["index", "--full"], "")?;
    if output.status.success() || !String::from_utf8(output.stderr)?.contains("interrupted history")
    {
        bail!("history publication did not fail");
    }
    assert_eq!(state()?, original);
    store.conn().execute_batch("DROP TRIGGER stop_history")?;
    let report: IndexOutput = f.json(&["index", "--full"])?;
    assert!(report.history.rebuilt);
    assert_eq!(state()?, ("replacement".into(), 1, "ok".into()));
    Ok(())
}

#[test]
fn inventory_rebuild_recovers_invalid_history_head_without_erasing_session_state() -> Result<()> {
    let f = Fixture::new()?;
    f.write("entry.ts", "export const original = 1;")?;
    f.commit_all("Ada", "initial")?;
    f.init()?;
    f.json::<IndexOutput>(&["index"])?;
    let db = codemap::repo::Repo::require(&f.root()?)?.db_path;
    let mut store = codemap::store::Store::open(&db)?;
    let head = codemap::store::get_meta(store.conn(), "history_head")?;
    assert!(head.is_some());
    store.write(|tx| {
        codemap::store::set_meta(tx, "history_head", "invalid")?;
        codemap::store::set_meta(tx, "independent", "kept")
    })?;
    let incremental = f.codemap(&["index"], "")?;
    assert!(!incremental.status.success());
    assert!(String::from_utf8(incremental.stderr)?.contains("decoding stored history head"));
    let report: IndexOutput = f.json(&["index", "--full"])?;
    assert!(report.history.rebuilt);
    assert_eq!(report.history.commits, 1);
    let snapshot = codemap::store::Store::open_snapshot(&db)?;
    assert_eq!(
        codemap::store::get_meta(snapshot.conn(), "history_head")?,
        head
    );
    assert_eq!(
        codemap::store::get_meta(snapshot.conn(), "independent")?.as_deref(),
        Some("kept")
    );
    assert_eq!(codemap::history::revisions(snapshot.conn(), "entry.ts")?, 1);
    assert_eq!(f.json::<IndexOutput>(&["index"])?.history.commits, 0);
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
fn inventory_relink_follows_shadowing_and_fallbacks() -> Result<()> {
    for previous in ["value.js", "value/index.ts"] {
        let f = Fixture::new()?;
        f.write("entry.ts", "import './value';")?;
        f.write(previous, "export const fallback = 1;")?;
        f.write(
            ".codemap.toml",
            "[[boundaries]]\nname = 'restricted'\nfrom = ['entry.ts']\ndeny = ['value.ts']\n",
        )?;
        let db = codemap::repo::Repo::require(&f.root()?)?.db_path;
        let pending = || -> Result<bool> {
            let snapshot = codemap::store::Store::open_snapshot(&db)?;
            Ok(
                codemap::store::get_meta(snapshot.conn(), "pending_findings")?
                    .is_some_and(|s| s.contains("entry.ts") && s.contains("restricted")),
            )
        };
        assert_eq!(imports_of(&f.json(&["context", "entry.ts"])?), [previous]);
        assert!(!pending()?);
        f.write("value.ts", "export const nearer = 2;")?;
        assert_eq!(imports_of(&f.json(&["context", "entry.ts"])?), ["value.ts"]);
        assert!(pending()?);
        assert_eq!(
            f.json::<FileContext>(&["context", previous])?
                .direct_dependents,
            0
        );
        f.json::<IndexOutput>(&["index", "--full"])?;
        assert_eq!(imports_of(&f.json(&["context", "entry.ts"])?), ["value.ts"]);
        assert!(pending()?);
        std::fs::remove_file(f.root()?.join("value.ts"))?;
        assert_eq!(imports_of(&f.json(&["context", "entry.ts"])?), [previous]);
        assert!(!pending()?);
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
fn inventory_relink_unchanged_pending_sources_do_not_require_writes() -> Result<()> {
    let f = Fixture::new()?;
    f.write("entry.ts", "export const ready = 1;")?;
    f.init()?;
    f.json::<IndexOutput>(&["index"])?;
    f.write("entry.ts", "import './missing';")?;
    f.json::<IndexOutput>(&["index"])?;
    let db = codemap::repo::Repo::require(&f.root()?)?.db_path;
    let store = codemap::store::Store::open(&db)?;
    assert!(codemap::store::get_meta(store.conn(), "pending_findings")?.is_some());
    store.conn().execute_batch("CREATE TRIGGER reject_touch BEFORE UPDATE ON files BEGIN SELECT RAISE(ABORT, 'unchanged file written'); END;")?;
    assert_eq!(
        f.json::<Diagnostics>(&["diagnostics"])?
            .unresolved_imports
            .len(),
        1
    );
    Ok(())
}

fn replace_with_same_stamp(path: &Path, bytes: &str) -> Result<()> {
    let before = std::fs::metadata(path)?;
    std::fs::write(path, bytes)?;
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_modified(before.modified()?)?;
    let after = std::fs::metadata(path)?;
    assert_eq!(
        (before.len(), before.modified()?),
        (after.len(), after.modified()?)
    );
    Ok(())
}

#[test]
fn inventory_relink_reconciles_same_stamp_repairs_and_recurrence() -> Result<()> {
    let f = Fixture::new()?;
    let root = f.root()?;
    let config = |name: &str| {
        serde_json::json!({"compilerOptions":{"paths":{"@lib":[format!("./{name}.ts")]}}})
            .to_string()
    };
    let path = root.join("tsconfig.json");
    f.write("tsconfig.json", &config("old"))?;
    f.write("new.ts", "export const fresh = 1;")?;
    f.write("entry.ts", "export const original = 1;")?;
    f.init()?;
    f.json::<IndexOutput>(&["index"])?;
    let db = codemap::repo::Repo::require(&root)?.db_path;
    let evidence = |file: &str| -> Result<(bool, bool)> {
        let view = codemap::store::Store::open_snapshot(&db)?;
        let contains = |key| -> Result<bool> {
            Ok(codemap::store::get_meta(view.conn(), key)?.is_some_and(|json| json.contains(file)))
        };
        Ok((contains("pending_findings")?, contains("finding_receipts")?))
    };
    let deliver = |file: &str, contents: &str, id: &str| -> Result<()> {
        f.write(file, contents)?;
        let session = if file == "other.ts" {
            "independent"
        } else {
            "relink"
        };
        let input: PostToolUseHookInput = serde_json::from_value(serde_json::json!({
            "session_id":session, "transcript_path":"/t", "cwd":root, "hook_event_name":"PostToolUse",
            "tool_name":"Write", "tool_input":{"file_path":root.join(file),"content":contents},
            "tool_response":{}, "tool_use_id":id
        }))?;
        let response = f.claude_hook("post-edit", &input)?;
        assert!(serde_json::to_string(&response)?.contains(file));
        assert_eq!(evidence(file)?, (true, true));
        Ok(())
    };
    let opaque = |session: &str| -> Result<String> {
        let input: PostToolUseHookInput = serde_json::from_value(serde_json::json!({
            "session_id":session, "transcript_path":"/t", "cwd":root, "hook_event_name":"PostToolUse",
            "tool_name":"Bash", "tool_input":{"command":"sh ./generate"},
            "tool_response":{}, "tool_use_id":"opaque"
        }))?;
        Ok(serde_json::to_string(&f.claude_hook("post-edit", &input)?)?)
    };
    deliver("other.ts", "import './absent';", "independent")?;
    deliver("entry.ts", "import '@lib';", "introduced")?;
    assert_eq!(opaque("relink")?, "null");
    let store = codemap::store::Store::open(&db)?;
    let delivered = || -> Result<Vec<(String, String)>> {
        Ok(store.conn().prepare("SELECT session_id, path FROM hook_seen WHERE path GLOB '/finding/*' ORDER BY session_id, path")?.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    };
    let prior = delivered()?;
    assert!(prior.iter().any(|(_, key)| key.contains("entry.ts")));
    store.conn().execute_batch("CREATE TRIGGER reject_retirement BEFORE DELETE ON hook_seen WHEN OLD.path GLOB '/finding/*' BEGIN SELECT RAISE(ABORT, 'interrupted retirement'); END;")?;
    replace_with_same_stamp(&path, &config("new"))?;
    let failed = f.codemap(&["index"], "")?;
    assert!(!failed.status.success());
    assert!(String::from_utf8(failed.stderr)?.contains("interrupted retirement"));
    assert_eq!(delivered()?, prior);
    assert_eq!(evidence("entry.ts")?, (true, true));
    store
        .conn()
        .execute_batch("DROP TRIGGER reject_retirement")?;
    for args in [&["index"][..], &["index", "--full"]] {
        replace_with_same_stamp(&path, &config("new"))?;
        f.json::<IndexOutput>(args)?;
        assert_eq!(evidence("entry.ts")?, (false, false));
        assert_eq!(evidence("other.ts")?, (true, true));
        let report: Diagnostics = f.json(&["diagnostics"])?;
        assert_eq!(report.unresolved_imports.len(), 1);
        assert_eq!(report.unresolved_imports[0].path, "other.ts");
        replace_with_same_stamp(&path, &config("old"))?;
        f.json::<IndexOutput>(args)?;
        assert_eq!(evidence("entry.ts")?, (true, false));
        assert_eq!(evidence("other.ts")?, (true, true));
        assert_eq!(
            f.json::<Diagnostics>(&["diagnostics"])?
                .unresolved_imports
                .len(),
            2
        );
        let recurrence = opaque("relink")?;
        assert!(
            recurrence.contains("@lib"),
            "reintroduced finding was hidden: {recurrence}"
        );
        assert!(!recurrence.contains("./absent"));
        assert_eq!(opaque("relink")?, "null");
        deliver("entry.ts", "import '@lib';", "recurrence")?;
    }
    Ok(())
}

#[test]
fn inventory_verifies_identical_stamps_for_source_and_configuration() -> Result<()> {
    let f = Fixture::new()?;
    f.write("entry.ts", "import './one';\n")?;
    f.write("one.ts", "export const one = 1;")?;
    f.write("two.ts", "export const two = 2;")?;
    f.write("alias.ts", "import '@lib';\n")?;
    let config = |name: &str| {
        serde_json::json!({"compilerOptions":{"baseUrl":".","paths":{"@lib":[name]}}}).to_string()
    };
    f.write("tsconfig.json", &config("one.ts"))?;
    f.init()?;
    let root = f.root()?;
    for file in ["entry.ts", "alias.ts"] {
        let ctx: FileContext = f.json(&["context", file])?;
        assert_eq!(imports_of(&ctx), ["one.ts"]);
    }
    for (file, bytes) in [
        ("entry.ts", "import './two';\n".to_string()),
        ("tsconfig.json", config("two.ts")),
    ] {
        replace_with_same_stamp(&root.join(file), &bytes)?;
    }
    for file in ["entry.ts", "alias.ts"] {
        let ctx: FileContext = f.json(&["context", file])?;
        assert_eq!(imports_of(&ctx), ["two.ts"]);
    }
    assert_eq!(f.json::<IndexOutput>(&["index"])?.index.extracted, 0);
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

#[test]
fn incremental_history_preserves_history_note_after_capped_build() -> Result<()> {
    let f = Fixture::new()?;
    f.write(".codemap.toml", "[history]\nmax_commits = 2\n")?;
    for i in 1..=4 {
        f.write("src/a.ts", &format!("export const a = {i};\n"))?;
        f.commit_all("Ada", &format!("c{i}"))?;
    }
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!(
            "sync --history failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let d1: Diagnostics = f.json(&["diagnostics"])?;
    if !d1
        .page
        .index_notes
        .iter()
        .any(|n| n.contains("history walk capped at 2 commits"))
    {
        bail!(
            "capped full build missing history_note: {:?}",
            d1.page.index_notes
        );
    }
    f.write("src/a.ts", "export const a = 5;\n")?;
    f.commit_all("Ada", "c5")?;
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!(
            "sync --history failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let d2: Diagnostics = f.json(&["diagnostics"])?;
    if !d2
        .page
        .index_notes
        .iter()
        .any(|n| n.contains("history walk capped at 2 commits"))
    {
        bail!(
            "incremental update erased capped history_note: {:?}",
            d2.page.index_notes
        );
    }
    Ok(())
}

#[test]
fn same_commit_rename_swap_and_chain_in_incremental_history() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/a.ts",
        "export const alpha = 'distinct-alpha-content-1111111111111111';\n",
    )?;
    f.write(
        "src/b.ts",
        "export const beta = 'distinct-beta-content-2222222222222222';\n",
    )?;
    f.commit_all("Ada", "c1")?;
    f.write(
        "src/b.ts",
        "export const beta = 'distinct-beta-content-2222222222222222';\nexport const b2 = 2;\n",
    )?;
    f.commit_all("Grace", "c2")?;
    f.write(
        "src/b.ts",
        "export const beta = 'distinct-beta-content-2222222222222222';\nexport const b2 = 2;\nexport const b3 = 3;\n",
    )?;
    f.commit_all("Grace", "c3")?;
    f.init()?;
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!(
            "sync --history failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    f.git_as("Linus", &["mv", "src/a.ts", "src/a_moved.ts"])?;
    f.git_as("Linus", &["mv", "src/b.ts", "src/b_moved.ts"])?;
    f.commit_all("Linus", "rename a and b together")?;
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    let fc_a: FileContext = f.json(&["context", "src/a_moved.ts"])?;
    let fc_b: FileContext = f.json(&["context", "src/b_moved.ts"])?;
    if fc_a.main_developer.as_ref().map(|d| d.name.as_str()) != Some("Ada")
        || fc_b.main_developer.as_ref().map(|d| d.name.as_str()) != Some("Grace")
    {
        bail!(
            "incremental multi-rename corrupted ownership: a={:?} b={:?}",
            fc_a.main_developer,
            fc_b.main_developer
        );
    }
    Ok(())
}

#[test]
fn project_reports_effective_policy_from_nested_paths_and_refuses_invalid_shared_policy()
-> Result<()> {
    let f = Fixture::new()?;
    f.write("src/a.ts", "export const a = 1;")?;
    let root = f.root()?;
    let nested = root.join("src");
    let init = f.codemap_in(&nested, &["init", "--local"], "")?;
    let private: ProjectInfo = f.json_in(&nested, &["project"])?;
    if !init.status.success()
        || private.config_path != root.join(".codemap/config.toml").display().to_string()
        || !private.readiness_reason.contains("Private")
        || root.join(".codemap.toml").try_exists()?
    {
        bail!("wrong private policy: {private:?}");
    }
    f.git_as("Ada", &["check-ignore", "-q", ".codemap/config.toml"])?;
    f.write(".codemap.toml", "exclude = [\"src/**\"]\n")?;
    let shared: ProjectInfo = f.json_in(&nested, &["project"])?;
    if shared.config_path != root.join(".codemap.toml").display().to_string()
        || !shared.readiness_reason.contains("precedence")
        || !shared.languages.is_empty()
    {
        bail!("wrong shared policy: {shared:?}");
    }
    f.write(".codemap.toml", "invalid = [")?;
    let invalid = f.codemap_in(&nested, &["project", "--json"], "")?;
    if invalid.status.success()
        || !invalid.stdout.is_empty()
        || !String::from_utf8_lossy(&invalid.stderr).contains("invalid configuration at")
    {
        bail!("invalid shared policy fell back to private: {invalid:?}");
    }
    std::fs::remove_file(root.join(".codemap.toml"))?;
    std::os::unix::fs::symlink("absent.toml", root.join(".codemap.toml"))?;
    let dangling = f.codemap_in(&nested, &["project", "--json"], "")?;
    if dangling.status.success()
        || !dangling.stdout.is_empty()
        || !String::from_utf8_lossy(&dangling.stderr).contains(".codemap.toml")
    {
        bail!("unreadable shared policy fell back to private: {dangling:?}");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn index_and_proposals_report_unresolvable_filesystem_inputs() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write("readable.ts", "export const value = 1;")?;
    fixture.init()?;
    let root = fixture.root()?;
    let cycle = root.join("loop");
    std::os::unix::fs::symlink(&cycle, &cycle)?;
    let check = fixture.codemap(&["check", "--json", "loop/file.ts"], "")?;
    if check.status.success() || !String::from_utf8(check.stderr)?.contains("resolving") {
        bail!("a path resolution error looked like an omitted target");
    }
    std::fs::remove_file(&cycle)?;
    let attributes = root.join(".gitattributes");
    std::os::unix::fs::symlink(&attributes, &attributes)?;
    let index = fixture.codemap(&["index", "--json"], "")?;
    if index.status.success() || !String::from_utf8(index.stderr)?.contains(".gitattributes") {
        bail!("unreadable attributes were treated as absent");
    }
    std::fs::remove_file(attributes)?;
    fixture.json::<IndexOutput>(&["index"])?;
    Ok(())
}
