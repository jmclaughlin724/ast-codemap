use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Output, Stdio},
    sync::mpsc,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use codemap::{
    generated::{
        claude_code_hooks::{
            ExitReason, PostToolUseHookInput, PostToolUseHookInputHookEventName,
            PostToolUseHookSpecificOutputHookEventName, PreToolUseHookInput,
            PreToolUseHookInputHookEventName, PreToolUseHookSpecificOutputHookEventName,
            SessionEndHookInput, SessionEndHookInputHookEventName, SessionStartHookInput,
            SessionStartHookInputHookEventName, SessionStartHookInputSource,
            SessionStartHookSpecificOutputHookEventName, SyncHookJsonOutput,
            SyncHookJsonOutputHookSpecificOutput,
        },
        claude_code_tools::{FileEditInput, FileWriteInput},
        codex_post_tool_use_input::{
            self, PostToolUseCommandInput, PostToolUseCommandInputHookEventName,
            PostToolUseCommandInputPermissionMode,
        },
        codex_post_tool_use_output::PostToolUseCommandOutput,
        codex_session_end_input::{
            self, SessionEndCommandInput, SessionEndCommandInputHookEventName,
            SessionEndCommandInputReason,
        },
        codex_session_start_input::{
            self, SessionStartCommandInput, SessionStartCommandInputHookEventName,
            SessionStartCommandInputPermissionMode, SessionStartCommandInputSource,
        },
        codex_session_start_output::{
            SessionStartCommandOutput, SessionStartHookSpecificOutputWireHookEventName,
        },
    },
    history::{HistoryReport, Strength},
    inventory::SyncReport,
    owners::Owned,
    render::{
        BoundaryViolation, CoupledPair, Dep, Diagnostics, FileContext, Impact, Ownership,
        ProjectInfo, RepoMap, SymbolHits, UnparsedFile, UnresolvedImport,
    },
};
use rmcp::model::{
    CallToolRequest, CallToolRequestParams, CallToolResult, ClientCapabilities,
    ClientJsonRpcMessage, ClientNotification, ClientRequest, Implementation, InitializeRequest,
    InitializeRequestParams, InitializedNotification, JsonObject, JsonRpcResponse,
    ListToolsRequest, ProtocolVersion, RequestId, ServerJsonRpcMessage, ServerResult,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tempfile::TempDir;
use tower_lsp_server::gen_lsp_types::Uri;

fn codemap_bin() -> PathBuf {
    std::env::var_os("CODEMAP_TEST_BINARY").map_or_else(
        || PathBuf::from(env!("CARGO_BIN_EXE_codemap")),
        PathBuf::from,
    )
}

struct Fixture {
    repo: TempDir,
    home: TempDir,
}

impl Fixture {
    fn new() -> Result<Fixture> {
        let f = Fixture {
            repo: TempDir::new()?,
            home: TempDir::new()?,
        };
        std::fs::write(f.home.path().join("empty.gitconfig"), "")?;
        f.git_as("Ada", &["init", "-q", "-b", "main"])?;
        Ok(f)
    }

    fn root(&self) -> Result<PathBuf> {
        Ok(dunce::canonicalize(self.repo.path())?)
    }

    fn write(&self, rel: &str, text: &str) -> Result<()> {
        let path = self.repo.path().join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, text)?;
        Ok(())
    }

    fn isolate<'c>(&self, cmd: &'c mut Command) -> &'c mut Command {
        cmd.current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .env("USERPROFILE", self.home.path())
            .env_remove("XDG_CACHE_HOME")
            .env_remove("CLAUDE_PROJECT_DIR")
            .env_remove("CODEMAP_PROJECT_DIR")
            .env_remove("PLUGIN_ROOT")
            .env(
                "GIT_CONFIG_GLOBAL",
                self.home.path().join("empty.gitconfig"),
            )
            .env("GIT_CONFIG_NOSYSTEM", "1")
    }

    fn git_as(&self, author: &str, args: &[&str]) -> Result<()> {
        self.git_in(self.repo.path(), author, args)
    }

    fn git_in(&self, dir: &Path, author: &str, args: &[&str]) -> Result<()> {
        let email = format!("{}@example.com", author.to_lowercase());
        let out = self
            .isolate(&mut Command::new("git"))
            .current_dir(dir)
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .env("GIT_AUTHOR_NAME", author)
            .env("GIT_AUTHOR_EMAIL", &email)
            .env("GIT_COMMITTER_NAME", author)
            .env("GIT_COMMITTER_EMAIL", &email)
            .output()?;
        if !out.status.success() {
            bail!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }
        Ok(())
    }

    fn init(&self) -> Result<()> {
        self.init_in(self.repo.path())
    }

    fn init_in(&self, dir: &Path) -> Result<()> {
        let out = self.codemap_in(dir, &["init"], "")?;
        if !out.status.success() {
            bail!("codemap init: {}", String::from_utf8_lossy(&out.stderr));
        }
        Ok(())
    }

    fn commit_all(&self, author: &str, message: &str) -> Result<()> {
        self.git_as(author, &["add", "-A"])?;
        self.git_as(author, &["commit", "-q", "-m", message])
    }

    fn codemap(&self, args: &[&str], stdin: &str) -> Result<Output> {
        self.codemap_in(self.repo.path(), args, stdin)
    }

    fn codemap_in(&self, dir: &Path, args: &[&str], stdin: &str) -> Result<Output> {
        let mut child = self
            .isolate(&mut Command::new(codemap_bin()))
            .current_dir(dir)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("missing child stdin"))?
            .write_all(stdin.as_bytes())?;
        Ok(child.wait_with_output()?)
    }

    fn json<T: DeserializeOwned>(&self, args: &[&str]) -> Result<T> {
        self.json_in(self.repo.path(), args)
    }

    fn json_in<T: DeserializeOwned>(&self, dir: &Path, args: &[&str]) -> Result<T> {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = self.codemap_in(dir, &all, "")?;
        if !out.status.success() {
            bail!("codemap {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }
        Ok(serde_json::from_slice(&out.stdout)?)
    }

    fn claude_hook<I: Serialize>(
        &self,
        action: &str,
        input: &I,
    ) -> Result<Option<SyncHookJsonOutput>> {
        let out = self.codemap(&["hook", action], &serde_json::to_string(input)?)?;
        if !out.status.success() {
            bail!("hook {action}: {}", String::from_utf8_lossy(&out.stderr));
        }
        if out.stdout.is_empty() {
            Ok(None)
        } else {
            Ok(Some(serde_json::from_slice(&out.stdout)?))
        }
    }
}

fn claude_session_start(cwd: &Path, session_id: &str) -> SessionStartHookInput {
    SessionStartHookInput {
        agent_id: None,
        agent_type: None,
        context_tokens: None,
        cwd: cwd.display().to_string(),
        effort: None,
        estimated_cache_write_usd: None,
        hook_event_name: SessionStartHookInputHookEventName::SessionStart,
        model: None,
        permission_mode: None,
        prompt_cache_likely_expired: None,
        prompt_id: None,
        seconds_since_last_response: None,
        session_id: session_id.to_string(),
        session_title: None,
        source: SessionStartHookInputSource::Startup,
        transcript_path: "/t".to_string(),
    }
}

fn claude_pre_edit(cwd: &Path, session_id: &str, file_path: &Path) -> Result<PreToolUseHookInput> {
    Ok(PreToolUseHookInput {
        agent_id: None,
        agent_type: None,
        cwd: cwd.display().to_string(),
        effort: None,
        hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
        mcp_server: None,
        permission_mode: None,
        prompt_id: None,
        session_id: session_id.to_string(),
        tool_input: serde_json::to_value(FileEditInput {
            file_path: file_path.display().to_string(),
            new_string: "b".to_string(),
            old_string: "a".to_string(),
            replace_all: None,
        })?,
        tool_name: "Edit".to_string(),
        tool_use_id: "u1".to_string(),
        transcript_path: "/t".to_string(),
    })
}

fn mcp_init_request(id: i64, client_name: &str) -> ClientJsonRpcMessage {
    ClientJsonRpcMessage::request(
        ClientRequest::InitializeRequest(InitializeRequest::new(
            InitializeRequestParams::new(
                ClientCapabilities::default(),
                Implementation::new(client_name.to_string(), "0".to_string()),
            )
            .with_protocol_version(ProtocolVersion::V_2025_11_25),
        )),
        RequestId::Number(id),
    )
}

fn mcp_initialized_notification() -> ClientJsonRpcMessage {
    ClientJsonRpcMessage::notification(ClientNotification::InitializedNotification(
        InitializedNotification::default(),
    ))
}

fn mcp_list_tools_request(id: i64) -> ClientJsonRpcMessage {
    ClientJsonRpcMessage::request(
        ClientRequest::ListToolsRequest(ListToolsRequest::default()),
        RequestId::Number(id),
    )
}

fn mcp_call_tool_request(
    id: i64,
    tool_name: &'static str,
    arguments: JsonObject,
) -> ClientJsonRpcMessage {
    ClientJsonRpcMessage::request(
        ClientRequest::CallToolRequest(CallToolRequest::new(
            CallToolRequestParams::new(tool_name).with_arguments(arguments),
        )),
        RequestId::Number(id),
    )
}

fn mcp_call_result(msg: &ServerJsonRpcMessage) -> Result<&CallToolResult> {
    match msg {
        ServerJsonRpcMessage::Response(JsonRpcResponse {
            result: ServerResult::CallToolResult(call),
            ..
        }) => Ok(call),
        other => bail!("expected CallToolResult response, got {other:?}"),
    }
}

fn first_text_content(call: &CallToolResult) -> Result<&str> {
    let first = call
        .content
        .first()
        .ok_or_else(|| anyhow!("missing CallToolResult.content[0]"))?;
    first
        .as_text()
        .map(|t| t.text.as_str())
        .ok_or_else(|| anyhow!("CallToolResult.content[0] is not text: {first:?}"))
}

fn typescript() -> Result<Fixture> {
    let f = Fixture::new()?;
    f.write(
        "package.json",
        r#"{"name":"fixture","packageManager":"pnpm@9.0.0","scripts":{"test":"vitest"},"exports":{".":"./src/a.ts","./db":"./src/db/query.ts"}}"#,
    )?;
    f.init()?;
    let config = std::fs::read_to_string(f.repo.path().join(".codemap.toml"))?;
    f.write(
        ".codemap.toml",
        &format!(
            "{}\n[[boundaries]]\nname = \"ui-no-db\"\nfrom = [\"src/ui/**\"]\ndeny = [\"src/db/**\"]\n",
            config.replace("boundaries = []\n", "")
        ),
    )?;
    f.write(".gitattributes", "src/gen/** linguist-generated\n")?;
    f.write(".github/CODEOWNERS", "* @org/all\n/src/db/ @org/db\n")?;
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nexport const a = (): number => b;\nexport function twice(): number {\n  return a() * 2;\n}\n",
    )?;
    f.write(
        "src/b.ts",
        "import { a } from \"./a\";\nexport const b = 1;\nexport function useA(): number {\n  return a();\n}\n",
    )?;
    f.write(
        "src/t1.ts",
        "import type { T2 } from \"./t2\";\nexport type T1 = { x: T2 };\n",
    )?;
    f.write(
        "src/t2.ts",
        "import type { T1 } from \"./t1\";\nexport type T2 = { y?: T1 };\n",
    )?;
    f.write(
        "src/ui/view.ts",
        "import { query } from \"../db/query\";\nimport { gone } from \"./missing\";\nexport const view = [query, gone];\n",
    )?;
    f.write("src/db/query.ts", "export const query = 1;\n")?;
    f.write(
        "src/a.test.ts",
        "import { a } from \"./a\";\ntest(\"a\", () => { a(); });\n",
    )?;
    f.write("src/gen/schema.ts", "export const schema = {};\n")?;
    f.commit_all("Ada", "initial")?;
    Ok(f)
}

#[test]
fn typescript_diagnostics_distinguish_load_time_cycles_boundaries_and_unresolved_imports()
-> Result<()> {
    let f = typescript()?;
    let d: Diagnostics = f.json(&["diagnostics"])?;
    if d.import_cycles != vec![vec!["src/a.ts".to_string(), "src/b.ts".to_string()]] {
        bail!(
            "type-only t1 <-> t2 is not a load-time cycle: {:?}",
            d.import_cycles
        );
    }
    if d.boundary_violations
        != vec![BoundaryViolation {
            rule: "ui-no-db".to_string(),
            from: "src/ui/view.ts".to_string(),
            to: "src/db/query.ts".to_string(),
            line: 1,
        }]
    {
        bail!(
            "unexpected boundary_violations: {:?}",
            d.boundary_violations
        );
    }
    if d.unresolved_imports
        != vec![UnresolvedImport {
            path: "src/ui/view.ts".to_string(),
            specifier: "./missing".to_string(),
            line: 2,
        }]
    {
        bail!("unexpected unresolved_imports: {:?}", d.unresolved_imports);
    }
    if !d.codeowners_errors.is_empty() {
        bail!("unexpected codeowners_errors: {:?}", d.codeowners_errors);
    }
    Ok(())
}

#[test]
fn file_context_reports_dependents_tests_owners_and_generated_files() -> Result<()> {
    let f = typescript()?;
    let c: FileContext = f.json(&["context", "src/a.ts"])?;
    let dependents: Vec<&str> = c.dependents.iter().map(|d| d.path.as_str()).collect();
    if dependents != vec!["src/a.test.ts", "src/b.ts"] {
        bail!("unexpected dependents: {dependents:?}");
    }
    if c.tests != vec!["src/a.test.ts".to_string()] {
        bail!("unexpected tests: {:?}", c.tests);
    }
    if c.package.as_deref() != Some("package.json") {
        bail!("unexpected package: {:?}", c.package);
    }
    if c.generated {
        bail!("src/a.ts must not be marked generated");
    }
    if c.codeowners
        != Some(Owned {
            owners: vec!["@org/all".to_string()],
            pattern: "*".to_string(),
        })
    {
        bail!("unexpected codeowners: {:?}", c.codeowners);
    }
    if c.main_developer.as_ref().map(|m| m.name.as_str()) != Some("Ada") {
        bail!("unexpected main_developer: {:?}", c.main_developer);
    }

    let db: FileContext = f.json(&["context", "src/db/query.ts"])?;
    if db.codeowners
        != Some(Owned {
            owners: vec!["@org/db".to_string()],
            pattern: "/src/db/".to_string(),
        })
    {
        bail!("unexpected db codeowners: {:?}", db.codeowners);
    }

    let generated: FileContext = f.json(&["context", "src/gen/schema.ts"])?;
    if !generated.generated {
        bail!("src/gen/schema.ts must be marked generated");
    }
    let map: RepoMap = f.json(&["map"])?;
    if map.files.iter().any(|m| m.path == "src/gen/schema.ts") {
        bail!("generated files must stay out of the map: {:?}", map.files);
    }
    Ok(())
}

#[test]
fn repo_map_cuts_the_first_skeleton_to_fit_a_small_budget() -> Result<()> {
    let f = typescript()?;
    let mut full: RepoMap = f.json(&["map", "--max-chars", "1000000"])?;
    let first = full
        .files
        .first()
        .ok_or_else(|| anyhow!("empty full repo map"))?;
    let first_path = first.path.clone();
    let first_skel = first.skeleton.clone();
    if first_skel.lines().count() < 2 {
        bail!("fixture: top file needs a multi-line skeleton, got: {first_skel:?}");
    }
    let first_json_len = serde_json::to_string(first)?.len();
    full.files.clear();
    let header = serde_json::to_string(&full)?.len();
    let budget = header + first_json_len - 1;
    let map: RepoMap = f.json(&["map", "--max-chars", &budget.to_string()])?;
    if map.files.len() != 1 {
        bail!("expected 1 file, got {}", map.files.len());
    }
    if map.files[0].path != first_path {
        bail!("expected top path {first_path}, got {}", map.files[0].path);
    }
    if !map.files[0].truncated {
        bail!("expected truncated=true");
    }
    if !first_skel.starts_with(&map.files[0].skeleton) {
        bail!("truncated skeleton must be a prefix of the full skeleton");
    }
    if serde_json::to_string(&map)?.len() > budget {
        bail!("serialized map exceeds budget {budget}");
    }
    if map.omitted_files + 1 != map.indexed_files {
        bail!(
            "omitted ({}) + 1 != indexed ({})",
            map.omitted_files,
            map.indexed_files
        );
    }
    Ok(())
}

#[test]
fn ownership_reports_code_maat_coupling() -> Result<()> {
    let f = typescript()?;
    for i in 0..5 {
        f.write(
            "src/a.ts",
            &format!(
                "import {{ b }} from \"./b\";\nexport const a = (): number => b + {i};\nexport function twice(): number {{\n  return a() * 2;\n}}\n"
            ),
        )?;
        f.write(
            "src/b.ts",
            &format!(
                "import {{ a }} from \"./a\";\nexport const b = {i};\nexport function useA(): number {{\n  return a();\n}}\n"
            ),
        )?;
        f.commit_all("Ada", &format!("change {i}"))?;
    }
    f.write("src/db/query.ts", "export const query = 2;\n")?;
    f.commit_all("Bob", "db")?;
    let o: Ownership = f.json(&["owners"])?;
    if o.couplings
        != vec![CoupledPair {
            a: "src/a.ts".to_string(),
            b: "src/b.ts".to_string(),
            strength: Strength {
                degree: 100,
                shared_revisions: 6,
                average_revisions: 6,
            },
        }]
    {
        bail!("unexpected couplings: {:?}", o.couplings);
    }
    let db: FileContext = f.json(&["context", "src/db/query.ts"])?;
    if db.revisions != 2 {
        bail!("expected 2 revisions, got {}", db.revisions);
    }
    let dev = db
        .main_developer
        .ok_or_else(|| anyhow!("missing main_developer"))?;
    if dev.revisions != 1 || dev.total_revisions != 2 {
        bail!("unexpected main_developer: {dev:?}");
    }
    Ok(())
}

#[test]
fn project_info_reads_manifest_runner_and_scripts() -> Result<()> {
    let f = typescript()?;
    let p: ProjectInfo = f.json(&["project"])?;
    let m = p
        .manifests
        .first()
        .ok_or_else(|| anyhow!("missing manifests[0]"))?;
    if m.path != "package.json"
        || m.name.as_deref() != Some("fixture")
        || m.runner.as_deref() != Some("pnpm")
        || m.scripts.first().map(|s| s.name.as_str()) != Some("test")
        || m.entry_points != vec!["exports .".to_string(), "exports ./db".to_string()]
        || m.error.is_some()
    {
        bail!("unexpected manifest: {m:?}");
    }
    if p.git.branch.as_deref() != Some("main") {
        bail!("unexpected git branch: {:?}", p.git.branch);
    }
    Ok(())
}

#[test]
fn an_unreadable_manifest_is_reported_on_its_own_entry() -> Result<()> {
    let f = typescript()?;
    f.write("pkg/package.json", "{ not json")?;
    f.commit_all("Ada", "broken manifest")?;
    let p: ProjectInfo = f.json(&["project"])?;
    let broken = p
        .manifests
        .iter()
        .find(|m| m.path == "pkg/package.json")
        .ok_or_else(|| anyhow!("missing pkg/package.json entry"))?;
    if !broken
        .error
        .as_deref()
        .unwrap_or_default()
        .contains("parsing pkg/package.json")
    {
        bail!("unexpected broken manifest entry: {broken:?}");
    }
    if p.manifests.first().and_then(|m| m.name.as_deref()) != Some("fixture") {
        bail!("unexpected root manifest: {:?}", p.manifests.first());
    }
    Ok(())
}

#[derive(Deserialize)]
struct IndexOutput {
    index: SyncReport,
    #[serde(rename = "history")]
    _history: HistoryReport,
    #[serde(rename = "database")]
    _database: String,
}

#[test]
fn another_codemap_binary_extracts_every_file_again() -> Result<()> {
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
    if again != (files, files) {
        bail!("a rebuilt binary must extract all {files} files again, got {again:?}");
    }
    if index(&rebuilt)? != (0, files) {
        bail!("the rebuilt binary's second run must extract nothing");
    }
    let root = f.root()?;
    f.write("src/db/query.ts", "export const query = 2;\n")?;
    let edit = PostToolUseHookInput {
        agent_id: None,
        agent_type: None,
        cwd: root.display().to_string(),
        duration_ms: None,
        effort: None,
        hook_event_name: PostToolUseHookInputHookEventName::PostToolUse,
        mcp_server: None,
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
    let _ = f.claude_hook("post-edit", &edit)?;
    let after_hook = index(&rebuilt)?;
    if after_hook != (1, files) {
        bail!(
            "the rebuilt binary must extract the one row the original binary's hook wrote, got {after_hook:?}"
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
    let expected = schemars::schema_for!(codemap::repo::Config);
    if schema != expected {
        bail!("config.schema.json does not match schemars::schema_for!(Config)");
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
    if !String::from_utf8_lossy(&out.stderr).contains(".codemap.toml not found; run `codemap init`")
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
    if !first_text_content(call)?.contains("codemap init") {
        bail!("expected codemap init hint, got {call:?}");
    }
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
fn rust_inline_modules_place_their_file_modules_and_scope_super() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write(
        "src/lib.rs",
        "pub mod lang {\n    pub mod js;\n}\npub mod store;\n",
    )?;
    f.write(
        "src/lang/js.rs",
        "use crate::store::Store;\npub fn parse(_: Store) {}\n",
    )?;
    f.write(
        "src/store.rs",
        "pub struct Store;\n#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let js: FileContext = f.json(&["context", "src/lang/js.rs"])?;
    if js.dependents
        != vec![Dep {
            path: "src/lib.rs".to_string(),
            kind: "mod".to_string(),
            line: 2,
        }]
    {
        bail!("unexpected js dependents: {:?}", js.dependents);
    }
    if js.imports
        != vec![Dep {
            path: "src/store.rs".to_string(),
            kind: "use".to_string(),
            line: 1,
        }]
    {
        bail!("unexpected js imports: {:?}", js.imports);
    }
    let lib: FileContext = f.json(&["context", "src/lib.rs"])?;
    if !lib.dependents.is_empty() {
        bail!(
            "`use super::*` in store.rs inline tests must not target lib.rs: {:?}",
            lib.dependents
        );
    }
    Ok(())
}

#[test]
fn rust_module_tree_and_use_edges() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("src/lib.rs", "mod util;\npub use util::helper;\n")?;
    f.write("src/util.rs", "pub fn helper() {}\nfn private() {}\n")?;
    f.write(
        "src/main.rs",
        "use fixture::helper;\nfn main() {\n    helper();\n}\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let util: FileContext = f.json(&["context", "src/util.rs"])?;
    if !util
        .dependents
        .iter()
        .any(|d| d.path == "src/lib.rs" && d.kind == "mod")
    {
        bail!("missing mod dependent: {:?}", util.dependents);
    }
    let main: FileContext = f.json(&["context", "src/main.rs"])?;
    let imports: Vec<&str> = main.imports.iter().map(|d| d.path.as_str()).collect();
    if imports != vec!["src/lib.rs"] {
        bail!("unexpected main imports: {imports:?}");
    }
    let hits: SymbolHits = f.json(&["symbols", "helper"])?;
    if hits.hits.first().map(|h| (h.path.as_str(), h.exported)) != Some(("src/util.rs", true)) {
        bail!("unexpected helper hits: {:?}", hits.hits);
    }
    let private: SymbolHits = f.json(&["symbols", "private"])?;
    if private.hits.first().map(|h| h.exported) != Some(false) {
        bail!("unexpected private hits: {:?}", private.hits);
    }
    Ok(())
}

#[test]
fn go_exports_follow_identifier_case() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.mod", "module example.com/fixture\n\ngo 1.22\n")?;
    f.write(
        "main.go",
        "package main\n\nfunc Exported() {}\n\nfunc local() {}\n\nfunc main() { local() }\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let hits: SymbolHits = f.json(&["symbols", "Exported"])?;
    if hits.hits.first().map(|h| h.exported) != Some(true) {
        bail!("expected Exported to be exported: {:?}", hits.hits);
    }
    let hits: SymbolHits = f.json(&["symbols", "local"])?;
    if hits.hits.first().map(|h| h.exported) != Some(false) {
        bail!("expected local to be non-exported: {:?}", hits.hits);
    }
    Ok(())
}

#[test]
fn python_edges_native_without_ruff() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "pyproject.toml",
        "[project]\nname = \"fixture\"\nversion = \"0.1.0\"\n\n[project.scripts]\nrun-app = \"pkg.a:run\"\n",
    )?;
    f.write("pkg/__init__.py", "")?;
    f.write(
        "pkg/a.py",
        "import json\nfrom pkg import b\nfrom .missing import x\n\n\ndef run():\n    return b.value\n",
    )?;
    f.write("pkg/b.py", "value = 1\n")?;
    f.write(
        "pkg/test_a.py",
        "from pkg.a import run\n\n\ndef test_run():\n    assert run() == 1\n",
    )?;
    f.write(
        "pkg/models.py",
        "from typing import TYPE_CHECKING\n\nfrom pkg import b\n\nif TYPE_CHECKING:\n    from pkg import views\n",
    )?;
    f.write("pkg/views.py", "from pkg import models\n")?;
    f.write("pkg/left.py", "from pkg import right\n")?;
    f.write("pkg/right.py", "from pkg import left\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let out = f
        .isolate(&mut Command::new(codemap_bin()))
        .env("PATH", "")
        .args(["--json", "diagnostics"])
        .output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr));
    }
    let d: Diagnostics = serde_json::from_slice(&out.stdout)?;
    if !d.index_notes.is_empty() {
        bail!("unexpected index_notes: {:?}", d.index_notes);
    }
    if d.import_cycles != vec![vec!["pkg/left.py".to_string(), "pkg/right.py".to_string()]] {
        bail!("unexpected import_cycles: {:?}", d.import_cycles);
    }
    if d.unresolved_imports
        != vec![UnresolvedImport {
            path: "pkg/a.py".to_string(),
            specifier: ".missing".to_string(),
            line: 3,
        }]
    {
        bail!("unexpected unresolved_imports: {:?}", d.unresolved_imports);
    }

    let a: FileContext = f.json(&["context", "pkg/a.py"])?;
    if a.external_imports != vec!["json".to_string()] {
        bail!("unexpected external_imports: {:?}", a.external_imports);
    }
    if a.imports
        != vec![Dep {
            path: "pkg/b.py".to_string(),
            kind: "python".to_string(),
            line: 2,
        }]
    {
        bail!("unexpected pkg/a.py imports: {:?}", a.imports);
    }

    let b: FileContext = f.json(&["context", "pkg/b.py"])?;
    if !b.dependents.iter().any(|dep| dep.path == "pkg/a.py") {
        bail!("missing pkg/a.py in {:?}", b.dependents);
    }
    if b.tests != vec!["pkg/test_a.py".to_string()] {
        bail!("unexpected tests: {:?}", b.tests);
    }

    let views: FileContext = f.json(&["context", "pkg/views.py"])?;
    if views.dependents
        != vec![Dep {
            path: "pkg/models.py".to_string(),
            kind: "python_type".to_string(),
            line: 6,
        }]
    {
        bail!("unexpected views dependents: {:?}", views.dependents);
    }

    let proj: ProjectInfo = f.json(&["project"])?;
    if proj.manifests.first().map(|m| m.entry_points.as_slice())
        != Some(&["run-app = pkg.a:run".to_string()])
    {
        bail!("unexpected PEP 621 project.scripts: {:?}", proj.manifests);
    }
    Ok(())
}

#[test]
fn go_imports_cycles_boundaries_tests_and_manifest_metadata() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.mod", "module example.com/app\n\ngo 1.23\n")?;
    f.write(
        "cmd/app/main.go",
        "package main\n\nimport (\n\t\"fmt\"\n\t\"example.com/app/internal/auth\"\n\t\"example.com/app/internal/missing\"\n)\n\nfunc main() { fmt.Println(auth.Check()) }\n",
    )?;
    f.write(
        "internal/auth/token.go",
        "package auth\n\nimport \"example.com/app/internal/db\"\n\nfunc Check() bool { return db.Ok() }\n",
    )?;
    f.write(
        "internal/auth/token_test.go",
        "package auth\n\nimport \"testing\"\n\nfunc TestCheck(t *testing.T) { Check() }\n",
    )?;
    f.write(
        "internal/db/db.go",
        "package db\n\nfunc Ok() bool { return true }\n",
    )?;
    f.init()?;
    let cfg = std::fs::read_to_string(f.repo.path().join(".codemap.toml"))?;
    f.write(
        ".codemap.toml",
        &format!(
            "{}\n[[boundaries]]\nname = \"auth-no-db\"\nfrom = [\"internal/auth/**\"]\ndeny = [\"internal/db/**\"]\n",
            cfg.replace("boundaries = []\n", "")
        ),
    )?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if d.boundary_violations
        != vec![BoundaryViolation {
            rule: "auth-no-db".to_string(),
            from: "internal/auth/token.go".to_string(),
            to: "internal/db/db.go".to_string(),
            line: 3,
        }]
    {
        bail!(
            "unexpected go boundary violations: {:?}",
            d.boundary_violations
        );
    }
    if d.unresolved_imports
        != vec![UnresolvedImport {
            path: "cmd/app/main.go".to_string(),
            specifier: "example.com/app/internal/missing".to_string(),
            line: 6,
        }]
    {
        bail!(
            "unexpected go unresolved imports: {:?}",
            d.unresolved_imports
        );
    }

    let imp: Impact = f.json(&["impact", "internal/db/db.go"])?;
    if !imp
        .tests
        .contains(&"internal/auth/token_test.go".to_string())
    {
        bail!("missing token_test.go in {:?}", imp.tests);
    }
    let proj: ProjectInfo = f.json(&["project"])?;
    let manifest = proj
        .manifests
        .first()
        .ok_or_else(|| anyhow!("missing go.mod manifest"))?;
    if manifest.name.as_deref() != Some("example.com/app") {
        bail!("unexpected go mod name: {:?}", manifest.name);
    }
    if manifest.entry_points != vec!["main: cmd/app".to_string()] {
        bail!("unexpected go main package: {:?}", manifest.entry_points);
    }
    Ok(())
}

#[test]
fn a_go_test_function_outside_a_test_file_is_package_code() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.mod", "module example.com/app\n\ngo 1.23\n")?;
    f.write(
        "main.go",
        "package main\n\nimport \"example.com/app/db\"\n\nfunc main() { db.Open() }\n",
    )?;
    f.write(
        "db/db.go",
        "package db\n\nfunc Open() {}\n\n// TestConnection checks a live connection; it is not a Go test.\nfunc TestConnection() bool { return true }\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if !d.unresolved_imports.is_empty() {
        bail!("unexpected unresolved imports: {:?}", d.unresolved_imports);
    }
    let ctx: FileContext = f.json(&["context", "main.go"])?;
    if !ctx.imports.iter().any(|i| i.path == "db/db.go") {
        bail!("main.go must import db/db.go: {:?}", ctx.imports);
    }
    Ok(())
}

#[test]
fn a_go_mod_that_does_not_parse_is_an_index_note() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.mod", "module\n")?;
    f.write("main.go", "package main\n\nfunc main() {}\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if !d
        .index_notes
        .iter()
        .any(|n| n.starts_with("go.mod files that could not be read") && n.contains("go.mod: "))
    {
        bail!("expected a note for go.mod: {:?}", d.index_notes);
    }
    Ok(())
}

#[test]
fn a_bin_field_the_reader_refuses_is_the_manifest_error() -> Result<()> {
    let f = Fixture::new()?;
    f.write("package.json", r#"{"bin":"cli.js"}"#)?;
    f.write("cli.js", "export const run = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let proj: ProjectInfo = f.json(&["project"])?;
    let npm = proj
        .manifests
        .iter()
        .find(|m| m.path == "package.json")
        .ok_or_else(|| anyhow!("missing package.json manifest: {:?}", proj.manifests))?;
    if !npm
        .error
        .as_deref()
        .is_some_and(|e| e.starts_with("reading the bin field of package.json"))
    {
        bail!("expected the bin error: {npm:?}");
    }
    Ok(())
}

#[test]
fn incremental_js_sync_and_mcp_stay_accurate_on_file_create_and_delete() -> Result<()> {
    let f = Fixture::new()?;
    f.write("a.ts", "import { b } from './b';\nexport const a = b;\n")?;
    f.write("x.ts", "import { c } from './c';\nexport const x = c;\n")?;
    f.write("c.ts", "export const c = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "t0")?;

    let d0: Diagnostics = f.json(&["diagnostics"])?;
    if d0.unresolved_imports
        != vec![UnresolvedImport {
            path: "a.ts".to_string(),
            specifier: "./b".to_string(),
            line: 1,
        }]
    {
        bail!("unexpected initial unresolved: {:?}", d0.unresolved_imports);
    }

    f.write("b.ts", "export const b = 2;\n")?;
    std::fs::remove_file(f.repo.path().join("c.ts"))?;

    let d1: Diagnostics = f.json(&["diagnostics"])?;
    if d1.unresolved_imports
        != vec![UnresolvedImport {
            path: "x.ts".to_string(),
            specifier: "./c".to_string(),
            line: 1,
        }]
    {
        bail!("unexpected updated unresolved: {:?}", d1.unresolved_imports);
    }
    let b: FileContext = f.json(&["context", "b.ts"])?;
    if b.dependents.first().map(|d| d.path.as_str()) != Some("a.ts") {
        bail!("unexpected b dependents: {:?}", b.dependents);
    }
    let x: FileContext = f.json(&["context", "x.ts"])?;
    if !x.imports.is_empty() {
        bail!("unexpected x imports: {:?}", x.imports);
    }
    if x.unresolved_imports
        != vec![UnresolvedImport {
            path: "x.ts".to_string(),
            specifier: "./c".to_string(),
            line: 1,
        }]
    {
        bail!("unexpected x unresolved: {:?}", x.unresolved_imports);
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
    let pre = f.claude_hook(
        "pre-edit",
        &claude_pre_edit(&root, "s1", &root.join("a.ts"))?,
    )?;
    if pre.is_some() {
        bail!("malformed config pre-edit must stay silent, got {pre:?}");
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
fn rust_mod_edges_do_not_inflate_impact_and_inline_tests_are_reported() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write(
        "src/lib.rs",
        "pub struct RootErr;\npub mod leaf;\npub mod caller;\n",
    )?;
    f.write(
        "src/leaf.rs",
        "pub fn leaf() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn ok() { super::leaf(); }\n}\n",
    )?;
    f.write(
        "src/caller.rs",
        "use crate::RootErr;\npub fn make() -> RootErr { RootErr }\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let imp: Impact = f.json(&["impact", "src/leaf.rs"])?;
    if !imp.dependents.is_empty() {
        bail!(
            "mod leaf must not pull caller.rs into leaf.rs impact: {:?}",
            imp.dependents
        );
    }
    if imp.tests != vec!["src/leaf.rs".to_string()] {
        bail!("unexpected inline tests: {:?}", imp.tests);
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
    f.write(".gitattributes", "package-lock.json linguist-generated\n")?;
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
fn javascript_files_oxc_cannot_fully_read_are_reported_without_failing_the_sync() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/ok.ts", "export const ok = 1;\n")?;
    f.write("src/Legacy.JS", "export const legacy = 1;\n")?;
    f.write(
        "src/fatal.js",
        "// @flow\nexport type T = {| a: number |};\n",
    )?;
    f.write("src/recovered.js", "// @flow\nexport const n = 1_000_;\n")?;
    f.write(
        "src/separator.js",
        "export const n = 1_000_;\nexport const ok = 1;\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    let unparsed: Vec<(&str, &str)> = d
        .unparsed_files
        .iter()
        .map(|u| (u.path.as_str(), u.reason.as_str()))
        .collect();
    if unparsed.len() != 3
        || !unparsed.contains(&("src/fatal.js", "flow"))
        || !unparsed.contains(&("src/recovered.js", "flow"))
        || !unparsed.iter().any(|(path, reason)| {
            *path == "src/Legacy.JS" && reason.starts_with("Unknown file extension")
        })
    {
        bail!("unexpected unparsed_files: {unparsed:?}");
    }
    let recovered: Vec<(&str, u32)> = d
        .parse_errors
        .iter()
        .map(|r| (r.path.as_str(), r.line))
        .collect();
    if recovered != [("src/separator.js", 1)] {
        bail!("expected the recovered error in src/separator.js: {recovered:?}");
    }
    let ctx: FileContext = f.json(&["context", "src/separator.js"])?;
    if !ctx.parsed {
        bail!("src/separator.js must stay indexed: {ctx:?}");
    }
    Ok(())
}

#[test]
fn workspace_exports_limit_the_subpaths_an_import_reaches() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "packages/ui/package.json",
        r#"{"name":"@acme/ui","exports":{".":"./src/index.ts"}}"#,
    )?;
    f.write("packages/ui/src/index.ts", "export const token = 1;\n")?;
    f.write(
        "packages/ui/internal/secret.ts",
        "export const secret = 2;\n",
    )?;
    f.write("packages/open/package.json", r#"{"name":"@acme/open"}"#)?;
    f.write("packages/open/lib/util.ts", "export const util = 3;\n")?;
    f.write("packages/app/package.json", r#"{"name":"@acme/app"}"#)?;
    f.write(
        "packages/app/src/main.ts",
        "import { token } from '@acme/ui';\nimport { secret } from '@acme/ui/internal/secret';\nimport { util } from '@acme/open/lib/util';\nexport const all = [token, secret, util];\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let ctx: FileContext = f.json(&["context", "packages/app/src/main.ts"])?;
    let imports: Vec<&str> = ctx.imports.iter().map(|d| d.path.as_str()).collect();
    if !imports.contains(&"packages/ui/src/index.ts")
        || !imports.contains(&"packages/open/lib/util.ts")
        || imports.contains(&"packages/ui/internal/secret.ts")
    {
        bail!("unexpected workspace imports: {imports:?}");
    }
    Ok(())
}

#[test]
fn a_tsconfig_the_resolver_cannot_load_is_an_index_note() -> Result<()> {
    let f = Fixture::new()?;
    f.write("tsconfig.json", r#"{"extends":"./missing.json"}"#)?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if !d
        .index_notes
        .iter()
        .any(|n| n.starts_with("tsconfig files the resolver could not load: tsconfig.json"))
    {
        bail!("expected a note for tsconfig.json: {:?}", d.index_notes);
    }
    Ok(())
}

#[test]
fn a_package_json_that_does_not_parse_is_an_index_note() -> Result<()> {
    let f = Fixture::new()?;
    f.write("packages/broken/package.json", "{ not json")?;
    f.write("packages/broken/src/a.ts", "export const a = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if !d.index_notes.iter().any(|n| {
        n.starts_with("package.json files that could not be read: packages/broken/package.json")
    }) {
        bail!(
            "expected a note for packages/broken/package.json: {:?}",
            d.index_notes
        );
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
        .contains("Import cycles: 1. Boundary violations: 1. Unresolved relative imports: 1.")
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
        cwd: root.display().to_string(),
        effort: None,
        hook_event_name: SessionEndHookInputHookEventName::SessionEnd,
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

#[test]
fn post_edit_hook_reports_only_problems_the_edit_introduced() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let _: IndexOutput = f.json(&["index"])?;
    let input = PostToolUseHookInput {
        agent_id: None,
        agent_type: None,
        cwd: root.display().to_string(),
        duration_ms: None,
        effort: None,
        hook_event_name: PostToolUseHookInputHookEventName::PostToolUse,
        mcp_server: None,
        permission_mode: None,
        prompt_id: None,
        session_id: "s1".to_string(),
        tool_input: serde_json::to_value(FileWriteInput {
            content: String::new(),
            file_path: root.join("src/ui/view.ts").display().to_string(),
        })?,
        tool_name: "Write".to_string(),
        tool_response: serde_json::Value::Object(serde_json::Map::new()),
        tool_use_id: "u1".to_string(),
        transcript_path: "/t".to_string(),
    };
    f.write(
        "src/ui/view.ts",
        "import { query } from \"../db/query\";\nimport { gone } from \"./missing\";\nimport { n } from \"./nope\";\nexport const view = [query, gone, n];\n",
    )?;
    let out = f
        .claude_hook("post-edit", &input)?
        .ok_or_else(|| anyhow!("missing post-edit output"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PostToolUseHookSpecificOutput(post)) =
        out.hook_specific_output
    else {
        bail!("expected PostToolUseHookSpecificOutput, got {out:?}");
    };
    if post.hook_event_name != PostToolUseHookSpecificOutputHookEventName::PostToolUse {
        bail!("unexpected hookEventName: {:?}", post.hook_event_name);
    }
    let context = post.additional_context.as_deref().unwrap_or_default();
    if !context.contains("line 3: import \"./nope\" does not resolve") {
        bail!("missing new problem in context: {context}");
    }
    if context.contains("./missing") || context.contains("boundary") {
        bail!("pre-existing problems should not be re-reported: {context}");
    }
    if f.claude_hook("post-edit", &input)?.is_some() {
        bail!("nothing new on second post-edit run");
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
fn hook_manifests_cover_mcp_tools_and_codex_limits() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |rel: &str| -> Result<serde_json::Value> {
        Ok(serde_json::from_str(&std::fs::read_to_string(
            root.join(rel),
        )?)?)
    };
    let post_edit_matchers = |groups: &serde_json::Value| -> Vec<String> {
        groups
            .as_array()
            .into_iter()
            .flatten()
            .filter(|group| {
                group["hooks"].as_array().is_some_and(|hooks| {
                    hooks.iter().any(|h| {
                        h["command"]
                            .as_str()
                            .is_some_and(|c| c.ends_with(" post-edit"))
                    })
                })
            })
            .filter_map(|group| group["matcher"].as_str().map(str::to_string))
            .collect()
    };
    let codex = read("codex/ast-codemap/hooks/hooks.json")?;
    let codex_post = post_edit_matchers(&codex["hooks"]["PostToolUse"]);
    if !codex_post.iter().any(|m| m == "^mcp__.*$") {
        bail!("Codex post-edit must match MCP tools: {codex_post:?}");
    }
    let timeouts: Vec<u64> = codex["hooks"]["SessionEnd"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter_map(|h| h["timeout"].as_u64())
        .collect();
    if timeouts.is_empty() || timeouts.iter().any(|t| *t > 3) {
        bail!("Codex caps SessionEnd at 3 s: {timeouts:?}");
    }
    let antigravity = read("antigravity/ast-codemap/hooks.json")?;
    let antigravity_post = post_edit_matchers(&antigravity["ast-codemap-post-edit"]["PostToolUse"]);
    for want in ["call_mcp_tool", "^mcp_.*$"] {
        if !antigravity_post.iter().any(|m| m == want) {
            bail!("Antigravity post-edit must match {want}: {antigravity_post:?}");
        }
    }
    Ok(())
}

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

fn mcp_exchange(
    f: &Fixture,
    requests: &[ClientJsonRpcMessage],
) -> Result<Vec<ServerJsonRpcMessage>> {
    let mut child = f
        .isolate(&mut Command::new(codemap_bin()))
        .arg("mcp")
        .env("CLAUDE_PROJECT_DIR", f.root()?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("missing stdin"))?;
    let mut stdout = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("missing stdout"))?,
    );
    let requests = requests.to_vec();
    let (tx, rx) = mpsc::channel();
    let io = std::thread::spawn(move || -> Result<()> {
        let mut responses = Vec::new();
        for request in requests {
            let expects_response = matches!(request, ClientJsonRpcMessage::Request(_));
            writeln!(stdin, "{}", serde_json::to_string(&request)?)?;
            stdin.flush()?;
            if !expects_response {
                continue;
            }
            let mut line = String::new();
            stdout.read_line(&mut line)?;
            responses.push(serde_json::from_str::<ServerJsonRpcMessage>(&line)?);
        }
        drop(stdin);
        let _ = tx.send(responses);
        Ok(())
    });
    let result = rx.recv_timeout(Duration::from_secs(120));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    io.join().map_err(|_| anyhow!("mcp io thread panicked"))??;
    let responses = result.context("MCP server did not answer within 120 s")?;
    if !status.success() {
        bail!("codemap mcp exited with {status}");
    }
    Ok(responses)
}

struct LspClient {
    child: Child,
    stdin: Option<ChildStdin>,
    messages: mpsc::Receiver<serde_json::Value>,
}

impl LspClient {
    fn start(f: &Fixture) -> Result<LspClient> {
        let mut child = f
            .isolate(&mut Command::new(codemap_bin()))
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("missing stdin"))?;
        let mut stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| anyhow!("missing stdout"))?,
        );
        let (tx, messages) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(message) = read_lsp_message(&mut stdout) {
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        Ok(LspClient {
            child,
            stdin: Some(stdin),
            messages,
        })
    }

    fn send(&mut self, message: &serde_json::Value) -> Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| anyhow!("codemap lsp stdin is closed"))?;
        let body = serde_json::to_string(message)?;
        write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len())?;
        stdin.flush()?;
        Ok(())
    }

    fn request(
        &mut self,
        id: i64,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.send(
            &serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )?;
        self.wait(|m| m.get("method").is_none() && m["id"] == id)
    }

    fn notify(&mut self, method: &str, params: serde_json::Value) -> Result<()> {
        self.send(&serde_json::json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    fn notification(&self, method: &str) -> Result<serde_json::Value> {
        self.wait(|m| m["method"] == method)
    }

    fn wait(&self, matches: impl Fn(&serde_json::Value) -> bool) -> Result<serde_json::Value> {
        loop {
            let message = self
                .messages
                .recv_timeout(Duration::from_secs(120))
                .context("codemap lsp sent no matching message within 120 s")?;
            if matches(&message) {
                return Ok(message);
            }
        }
    }

    fn initialize(&mut self, capabilities: serde_json::Value) -> Result<serde_json::Value> {
        let response = self.request(
            1,
            "initialize",
            serde_json::json!({"capabilities": capabilities}),
        )?;
        self.notify("initialized", serde_json::json!({}))?;
        Ok(response)
    }

    fn open(&mut self, uri: &str) -> Result<()> {
        self.notify(
            "textDocument/didOpen",
            serde_json::json!({
                "textDocument": {"uri": uri, "languageId": "typescript", "version": 1, "text": ""},
            }),
        )
    }

    fn published(&self, uri: &str) -> Result<Vec<(u64, String)>> {
        let message = self.wait(|m| {
            m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
        })?;
        lsp_diagnostics(&message["params"]["diagnostics"])
    }

    fn answer(&mut self, method: &str) -> Result<serde_json::Value> {
        let request = self.wait(|m| m["method"] == method && !m["id"].is_null())?;
        self.send(&serde_json::json!({"jsonrpc": "2.0", "id": request["id"], "result": null}))?;
        Ok(request)
    }

    fn finish(mut self, id: i64) -> Result<()> {
        self.request(id, "shutdown", serde_json::Value::Null)?;
        self.exit()
    }

    fn exit(self) -> Result<()> {
        let (status, _) = self.exit_status()?;
        if !status.success() {
            bail!("codemap lsp exited with {status}");
        }
        Ok(())
    }

    fn exit_status(mut self) -> Result<(ExitStatus, Vec<serde_json::Value>)> {
        self.notify("exit", serde_json::Value::Null)?;
        self.stdin = None;
        let status = self.child.wait()?;
        let mut rest = Vec::new();
        loop {
            match self.messages.recv_timeout(Duration::from_secs(120)) {
                Ok(message) => rest.push(message),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok((status, rest)),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    bail!("the output of codemap lsp did not end within 120 s of its exit")
                }
            }
        }
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_lsp_message(stdout: &mut impl BufRead) -> Result<serde_json::Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if stdout.read_line(&mut line)? == 0 {
            bail!("codemap lsp closed its output");
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length: ") {
            length = Some(value.parse::<usize>()?);
        }
    }
    let mut body = vec![0; length.ok_or_else(|| anyhow!("missing Content-Length header"))?];
    stdout.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

fn lsp_uri(f: &Fixture, rel: &str) -> Result<String> {
    let path = f.root()?.join(rel);
    let uri =
        Uri::from_file_path(&path).map_err(|()| anyhow!("{} has no file URI", path.display()))?;
    Ok(uri.to_string())
}

fn lsp_diagnostics(items: &serde_json::Value) -> Result<Vec<(u64, String)>> {
    items
        .as_array()
        .ok_or_else(|| anyhow!("expected a diagnostic array, got {items}"))?
        .iter()
        .map(|d| {
            let line = d["range"]["start"]["line"]
                .as_u64()
                .ok_or_else(|| anyhow!("diagnostic without a start line: {d}"))?;
            let message = d["message"]
                .as_str()
                .ok_or_else(|| anyhow!("diagnostic without a message: {d}"))?;
            Ok((line, message.to_string()))
        })
        .collect()
}

const VIEW_UNRESOLVED: &str = "import \"./missing\" does not resolve to a file";
const VIEW_BOUNDARY: &str =
    "importing src/db/query.ts breaks the .codemap.toml boundary rule \"ui-no-db\"";

#[test]
fn lsp_server_answers_pulled_diagnostics_with_lsp_positions() -> Result<()> {
    let f = typescript()?;
    let uri = lsp_uri(&f, "src/ui/view.ts")?;
    let mut client = LspClient::start(&f)?;
    let init = client.request(
        1,
        "initialize",
        serde_json::json!({
            "capabilities": {
                "textDocument": {"diagnostic": {}},
                "workspace": {"diagnostics": {"refreshSupport": true}},
            },
        }),
    )?;
    let result = &init["result"];
    if result["serverInfo"]["name"] != "codemap"
        || result["capabilities"]["diagnosticProvider"]["interFileDependencies"] != true
        || result["capabilities"]["textDocumentSync"]["openClose"] != true
    {
        bail!("unexpected initialize result: {init}");
    }
    client.notify("initialized", serde_json::json!({}))?;
    client.notify(
        "textDocument/didOpen",
        serde_json::json!({
            "textDocument": {"uri": uri, "languageId": "typescript", "version": 1, "text": ""},
        }),
    )?;
    let report = client.request(
        2,
        "textDocument/diagnostic",
        serde_json::json!({"textDocument": {"uri": uri}}),
    )?;
    let items = &report["result"]["items"];
    let mut found = lsp_diagnostics(items)?;
    found.sort();
    let expected = vec![
        (0, VIEW_BOUNDARY.to_string()),
        (1, VIEW_UNRESOLVED.to_string()),
    ];
    if report["result"]["kind"] != "full" || found != expected {
        bail!("unexpected diagnostic report: {report}");
    }
    let unresolved_line = "import { gone } from \"./missing\";";
    let unresolved = items
        .as_array()
        .and_then(|a| a.iter().find(|d| d["message"] == VIEW_UNRESOLVED))
        .ok_or_else(|| anyhow!("missing the unresolved import: {items}"))?;
    if unresolved["range"]
        != serde_json::json!({
            "start": {"line": 1, "character": 0},
            "end": {"line": 1, "character": unresolved_line.len()},
        })
        || unresolved["severity"] != 1
        || unresolved["source"] != "codemap"
    {
        bail!("unexpected unresolved-import diagnostic: {unresolved}");
    }
    let definition = client.request(
        3,
        "textDocument/definition",
        serde_json::json!({
            "textDocument": {"uri": uri},
            "position": {"line": 0, "character": 0},
        }),
    )?;
    if definition["error"]["code"] != -32601 {
        bail!("definition requests belong to another server: {definition}");
    }
    client.finish(4)
}

#[test]
fn lsp_server_stays_usable_after_two_pipelined_initialize_requests() -> Result<()> {
    let f = typescript()?;
    let uri = lsp_uri(&f, "src/ui/view.ts")?;
    let mut client = LspClient::start(&f)?;
    let capabilities = serde_json::json!({
        "textDocument": {"diagnostic": {}},
        "workspace": {"diagnostics": {"refreshSupport": true}},
    });
    for id in [1, 2] {
        client.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {"capabilities": capabilities},
        }))?;
    }
    for id in [1, 2] {
        client.wait(|m| m.get("method").is_none() && m["id"] == id)?;
    }
    client.notify("initialized", serde_json::json!({}))?;
    client.open(&uri)?;
    let report = client.request(
        3,
        "textDocument/diagnostic",
        serde_json::json!({"textDocument": {"uri": uri}}),
    )?;
    if report["result"]["kind"] != "full" {
        bail!("the server must answer after two initialize requests: {report}");
    }
    client.finish(4)
}

#[test]
fn lsp_server_publishes_diagnostics_on_open_save_and_config_change() -> Result<()> {
    let f = typescript()?;
    let uri = lsp_uri(&f, "src/ui/view.ts")?;
    let mut client = LspClient::start(&f)?;
    let init = client.request(1, "initialize", serde_json::json!({"capabilities": {}}))?;
    if !init["result"]["capabilities"]["diagnosticProvider"].is_null() {
        bail!("a client without pull support must get published diagnostics: {init}");
    }
    client.notify("initialized", serde_json::json!({}))?;
    client.notify(
        "textDocument/didOpen",
        serde_json::json!({
            "textDocument": {"uri": uri, "languageId": "typescript", "version": 1, "text": ""},
        }),
    )?;
    let opened = client.notification("textDocument/publishDiagnostics")?;
    let mut found = lsp_diagnostics(&opened["params"]["diagnostics"])?;
    found.sort();
    if opened["params"]["uri"] != uri.as_str()
        || found
            != vec![
                (0, VIEW_BOUNDARY.to_string()),
                (1, VIEW_UNRESOLVED.to_string()),
            ]
    {
        bail!("unexpected diagnostics on open: {opened}");
    }

    f.write(
        "src/ui/view.ts",
        "import { query } from \"../db/query\";\nexport const view = [query];\n",
    )?;
    client.notify(
        "textDocument/didSave",
        serde_json::json!({"textDocument": {"uri": uri}}),
    )?;
    let saved = client.notification("textDocument/publishDiagnostics")?;
    if lsp_diagnostics(&saved["params"]["diagnostics"])? != vec![(0, VIEW_BOUNDARY.to_string())] {
        bail!("unexpected diagnostics after the save: {saved}");
    }

    let config = std::fs::read_to_string(f.repo.path().join(".codemap.toml"))?;
    let (without_boundaries, _) = config
        .split_once("\n[[boundaries]]")
        .ok_or_else(|| anyhow!("the fixture config has no boundary rule: {config}"))?;
    f.write(".codemap.toml", without_boundaries)?;
    client.notify(
        "workspace/didChangeWatchedFiles",
        serde_json::json!({"changes": [{"uri": lsp_uri(&f, ".codemap.toml")?, "type": 2}]}),
    )?;
    let reconfigured = client.notification("textDocument/publishDiagnostics")?;
    if !lsp_diagnostics(&reconfigured["params"]["diagnostics"])?.is_empty() {
        bail!("unexpected diagnostics after the config change: {reconfigured}");
    }
    client.finish(2)
}

#[test]
fn lsp_server_watches_the_config_files_and_asks_a_pulling_client_to_refresh() -> Result<()> {
    let f = typescript()?;
    let mut client = LspClient::start(&f)?;
    client.initialize(serde_json::json!({
        "textDocument": {"diagnostic": {}},
        "workspace": {
            "diagnostics": {"refreshSupport": true},
            "didChangeWatchedFiles": {"dynamicRegistration": true},
        },
    }))?;
    let registration = client.answer("client/registerCapability")?;
    let registered = &registration["params"]["registrations"][0];
    let globs: Vec<&str> = registered["registerOptions"]["watchers"]
        .as_array()
        .ok_or_else(|| anyhow!("no watchers in {registration}"))?
        .iter()
        .filter_map(|w| w["globPattern"].as_str())
        .collect();
    if registered["method"] != "workspace/didChangeWatchedFiles"
        || globs != ["**/.codemap.toml", "**/.codemap/config.toml"]
    {
        bail!("unexpected watcher registration: {registration}");
    }

    client.notify(
        "workspace/didChangeWatchedFiles",
        serde_json::json!({"changes": [{"uri": lsp_uri(&f, ".codemap.toml")?, "type": 2}]}),
    )?;
    client.answer("workspace/diagnostic/refresh")?;

    let untitled = client.request(
        2,
        "textDocument/diagnostic",
        serde_json::json!({"textDocument": {"uri": "untitled:Untitled-1"}}),
    )?;
    if untitled["result"]["items"] != serde_json::json!([]) {
        bail!("unexpected diagnostics for an untitled document: {untitled}");
    }
    client.finish(3)
}

#[test]
fn lsp_server_republishes_open_files_on_a_save_and_clears_on_close_and_shutdown() -> Result<()> {
    let f = typescript()?;
    let view = lsp_uri(&f, "src/ui/view.ts")?;
    let other = lsp_uri(&f, "src/a.ts")?;
    let mut client = LspClient::start(&f)?;
    client.initialize(serde_json::json!({}))?;
    client.open(&view)?;
    if client.published(&view)?.len() != 2 {
        bail!("src/ui/view.ts starts with two import problems");
    }
    client.open(&other)?;
    if !client.published(&other)?.is_empty() {
        bail!("src/a.ts has no import problem");
    }

    f.write("src/ui/missing.ts", "export const gone = 1;\n")?;
    client.notify(
        "textDocument/didSave",
        serde_json::json!({"textDocument": {"uri": other}}),
    )?;
    let (mut view_after_save, mut other_republished) = (None, false);
    while view_after_save.is_none() || !other_republished {
        let message = client.notification("textDocument/publishDiagnostics")?;
        if message["params"]["uri"] == view {
            view_after_save = Some(lsp_diagnostics(&message["params"]["diagnostics"])?);
        } else if message["params"]["uri"] == other {
            other_republished = true;
        }
    }
    if view_after_save != Some(vec![(0, VIEW_BOUNDARY.to_string())]) {
        bail!("the save of src/a.ts did not republish src/ui/view.ts");
    }

    client.notify(
        "textDocument/didClose",
        serde_json::json!({"textDocument": {"uri": view}}),
    )?;
    if !client.published(&view)?.is_empty() {
        bail!("closing src/ui/view.ts did not clear its diagnostics");
    }

    client.send(&serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown"}))?;
    let (mut responded, mut cleared) = (false, false);
    while !(responded && cleared) {
        let message = client.wait(|_| true)?;
        if message.get("method").is_none() && message["id"] == 2 {
            responded = true;
        } else if message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == other
        {
            if !lsp_diagnostics(&message["params"]["diagnostics"])?.is_empty() {
                bail!("shutdown did not clear the diagnostics of the open src/a.ts");
            }
            cleared = true;
        }
    }
    client.exit()
}

#[test]
fn lsp_server_publishes_nothing_for_a_document_after_its_close() -> Result<()> {
    let f = typescript()?;
    let view = lsp_uri(&f, "src/ui/view.ts")?;
    let mut client = LspClient::start(&f)?;
    client.initialize(serde_json::json!({}))?;
    client.open(&view)?;
    client.notify(
        "textDocument/didClose",
        serde_json::json!({"textDocument": {"uri": view}}),
    )?;
    let mut messages = Vec::new();
    for (id, method, params) in [
        (
            2,
            "textDocument/diagnostic",
            serde_json::json!({"textDocument": {"uri": view}}),
        ),
        (3, "shutdown", serde_json::Value::Null),
    ] {
        client.send(
            &serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )?;
        loop {
            let message = client.wait(|_| true)?;
            let answered = message.get("method").is_none() && message["id"] == id;
            messages.push(message);
            if answered {
                break;
            }
        }
    }
    let (status, rest) = client.exit_status()?;
    if !status.success() {
        bail!("codemap lsp exited with {status}");
    }
    messages.extend(rest);
    let mut published = Vec::new();
    for message in &messages {
        if message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == view
        {
            published.push(lsp_diagnostics(&message["params"]["diagnostics"])?);
        }
    }
    if published.last().is_some_and(|last| !last.is_empty()) {
        bail!("src/ui/view.ts kept diagnostics after its close: {published:?}");
    }
    Ok(())
}

#[test]
fn lsp_server_exits_with_an_error_without_a_shutdown_request() -> Result<()> {
    let f = typescript()?;
    let mut client = LspClient::start(&f)?;
    client.initialize(serde_json::json!({}))?;
    let (status, _) = client.exit_status()?;
    if status.success() {
        bail!("LSP requires exit code 1 when `exit` arrives without `shutdown`, got {status}");
    }
    Ok(())
}

#[test]
fn lsp_server_is_silent_outside_a_configured_work_tree_and_reports_a_bad_config() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/x.ts", "import { y } from \"./missing\";\n")?;
    let in_unconfigured_repo = lsp_uri(&f, "src/x.ts")?;
    let outside = f.home.path().join("loose.ts");
    std::fs::write(&outside, "import { y } from \"./missing\";\n")?;
    let outside_any_repo = Uri::from_file_path(dunce::canonicalize(&outside)?)
        .map_err(|()| anyhow!("{} has no file URI", outside.display()))?
        .to_string();

    let mut client = LspClient::start(&f)?;
    client.initialize(serde_json::json!({}))?;
    for uri in [&in_unconfigured_repo, &outside_any_repo] {
        client.open(uri)?;
        if !client.published(uri)?.is_empty() {
            bail!("{uri} is not in a configured work tree and must get no diagnostics");
        }
    }

    f.write(".codemap.toml", "exclude = [\n")?;
    client.notify(
        "textDocument/didSave",
        serde_json::json!({"textDocument": {"uri": in_unconfigured_repo}}),
    )?;
    let shown = client.notification("window/showMessage")?;
    let text = shown["params"]["message"].as_str().unwrap_or_default();
    if shown["params"]["type"] != 1 || !text.starts_with("codemap: ") {
        bail!("expected an error message for the bad config, got {shown}");
    }
    client.finish(2)?;

    let mut pulling = LspClient::start(&f)?;
    pulling.initialize(serde_json::json!({
        "textDocument": {"diagnostic": {}},
        "workspace": {"diagnostics": {"refreshSupport": true}},
    }))?;
    let failed = pulling.request(
        2,
        "textDocument/diagnostic",
        serde_json::json!({"textDocument": {"uri": in_unconfigured_repo}}),
    )?;
    if failed["error"]["code"] != -32803
        || failed["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
    {
        bail!("expected a RequestFailed error for the bad config, got {failed}");
    }
    pulling.finish(3)
}

#[test]
fn mcp_server_lists_read_only_tools_and_returns_structured_content() -> Result<()> {
    let f = typescript()?;
    let nowhere_args: JsonObject =
        serde_json::from_value(serde_json::to_value(codemap::mcp::PathArgs {
            path: "src/nowhere.ts".to_string(),
            repo: None,
            max_chars: None,
        })?)?;
    let responses = mcp_exchange(
        &f,
        &[
            mcp_init_request(1, "cli-test"),
            mcp_initialized_notification(),
            mcp_list_tools_request(2),
            mcp_call_tool_request(3, "diagnostics", JsonObject::new()),
            mcp_call_tool_request(4, "file_context", nowhere_args),
        ],
    )?;
    let ServerJsonRpcMessage::Response(JsonRpcResponse {
        result: ServerResult::InitializeResult(init),
        ..
    }) = &responses[0]
    else {
        bail!("expected InitializeResult, got {:?}", responses[0]);
    };
    if init.server_info.name != "ast-codemap" {
        bail!("unexpected server_info.name: {}", init.server_info.name);
    }
    if init.instructions.as_deref().unwrap_or_default().len() > 4096 {
        bail!("instructions exceeded 4096 bytes");
    }

    let ServerJsonRpcMessage::Response(JsonRpcResponse {
        result: ServerResult::ListToolsResult(list),
        ..
    }) = &responses[1]
    else {
        bail!("expected ListToolsResult, got {:?}", responses[1]);
    };
    let mut names: Vec<&str> = list.tools.iter().map(|t| t.name.as_ref()).collect();
    names.sort_unstable();
    if names
        != vec![
            "diagnostics",
            "file_context",
            "impact",
            "ownership",
            "project_info",
            "repo_map",
            "symbol_search",
        ]
    {
        bail!("unexpected tool names: {names:?}");
    }
    for t in &list.tools {
        if t.annotations.as_ref().and_then(|a| a.read_only_hint) != Some(true) {
            bail!("{} missing readOnlyHint=true", t.name);
        }
        let Some(output_schema) = t.output_schema.as_ref() else {
            bail!("{} missing outputSchema", t.name);
        };
        if t.name == "diagnostics" {
            let expected = rmcp::handler::server::common::schema_for_output::<Diagnostics>();
            if output_schema != &expected {
                bail!(
                    "diagnostics outputSchema does not match rmcp::handler::server::common::schema_for_output::<Diagnostics>()"
                );
            }
        }
    }

    let diagnostics = mcp_call_result(&responses[2])?;
    if diagnostics.is_error == Some(true) {
        bail!("unexpected diagnostics error: {diagnostics:?}");
    }
    let structured = diagnostics
        .structured_content
        .clone()
        .ok_or_else(|| anyhow!("missing structuredContent"))?;
    let parsed_structured: Diagnostics = serde_json::from_value(structured)?;
    if parsed_structured.import_cycles != vec![vec!["src/a.ts".to_string(), "src/b.ts".to_string()]]
    {
        bail!(
            "unexpected structuredContent cycles: {:?}",
            parsed_structured.import_cycles
        );
    }
    let parsed_text: Diagnostics = serde_json::from_str(first_text_content(diagnostics)?)?;
    if parsed_text.import_cycles != vec![vec!["src/a.ts".to_string(), "src/b.ts".to_string()]] {
        bail!(
            "unexpected rmcp::Json text cycles: {:?}",
            parsed_text.import_cycles
        );
    }
    let missing_call = mcp_call_result(&responses[3])?;
    if missing_call.is_error != Some(true) {
        bail!("expected isError=true for missing file, got {missing_call:?}");
    }
    Ok(())
}

#[test]
fn repo_map_focus_filters_files_and_bounds_giant_skeletons() -> Result<()> {
    let f = Fixture::new()?;
    let big_types: String = (0..120)
        .map(|i| {
            format!(
                "export type BigRecord{i} = {{ fieldA: string; fieldB: number; index: {i} }};\n"
            )
        })
        .collect();
    f.write("packages/other/shared.ts", "export const shared = 1;\n")?;
    f.write("packages/core/src/big.ts", &big_types)?;
    f.write(
        "packages/core/src/mid.ts",
        "import { shared } from '../../other/shared';\nimport type { BigRecord0 } from './big';\nexport const mid = (x: BigRecord0) => [x, shared];\n",
    )?;
    f.write(
        "packages/core/src/leaf.ts",
        "import { mid } from './mid';\nimport type { BigRecord1 } from './big';\nexport const leaf = (x: BigRecord1) => [x, mid];\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let map: RepoMap = f.json(&[
        "map",
        "--focus",
        "packages/core/src",
        "--limit",
        "3",
        "--max-chars",
        "8000",
    ])?;
    if map.files.len() != 3 {
        bail!("all 3 in-focus files must fit: {:?}", map.files);
    }
    if !map
        .files
        .iter()
        .all(|m| m.path.starts_with("packages/core/src/"))
    {
        bail!(
            "focus must filter out packages/other/shared.ts: {:?}",
            map.files
        );
    }
    let big = map
        .files
        .iter()
        .find(|m| m.path == "packages/core/src/big.ts")
        .ok_or_else(|| anyhow!("missing big.ts"))?;
    if !big.truncated || big.importers != 2 || big.transitive_dependents != 2 {
        bail!("unexpected big.ts entry: {big:?}");
    }
    Ok(())
}

#[test]
fn symbol_search_filters_exported_and_path_prefix_and_excludes_require_bindings() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "pkg/a/env.js",
        "const depEnv = require('./other');\nfunction privateEnv() { return depEnv; }\nfunction PublicEnv() {}\nmodule.exports = { PublicEnv };\n",
    )?;
    f.write("pkg/a/other.js", "module.exports = 1;\n")?;
    f.write(
        "pkg/b/env.ts",
        "export class BetaEnv {}\nconst localBetaEnv = 1;\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let all: SymbolHits = f.json(&["symbols", "Env"])?;
    if all.hits.iter().any(|h| h.name == "depEnv") {
        bail!("require binding must be excluded: {:?}", all.hits);
    }
    if all.total_hits != 4 {
        bail!("expected 4 hits, got {}", all.total_hits);
    }

    let exp: SymbolHits = f.json(&["symbols", "Env", "--exported-only"])?;
    if exp.total_hits != 2 || !exp.hits.iter().all(|h| h.exported) {
        bail!("unexpected exported hits: {exp:?}");
    }

    let scoped: SymbolHits = f.json(&[
        "symbols",
        "Env",
        "--path-prefix",
        "pkg/b",
        "--exported-only",
    ])?;
    if scoped.total_hits != 1 || scoped.hits.first().map(|h| h.name.as_str()) != Some("BetaEnv") {
        bail!("unexpected scoped hits: {scoped:?}");
    }
    Ok(())
}

#[test]
fn queries_refuse_filters_they_cannot_apply() -> Result<()> {
    let f = typescript()?;
    for args in [
        vec!["symbols", "a", "--path-prefix", "../x"],
        vec!["owners", "../x"],
        vec!["diagnostics", "../x"],
        vec!["map", "--focus", "../x"],
    ] {
        let out = f.codemap(&args, "")?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.success() || !stderr.contains("../x is not a path inside") {
            bail!(
                "codemap {args:?} must refuse ../x, got {}: {stderr}",
                out.status
            );
        }
    }
    let root = f.root()?;
    let root = root
        .to_str()
        .ok_or_else(|| anyhow!("the fixture root is not UTF-8"))?;
    let whole: SymbolHits = f.json(&["symbols", "a"])?;
    for prefix in [".", root] {
        let same: SymbolHits = f.json(&["symbols", "a", "--path-prefix", prefix])?;
        if same.total_hits != whole.total_hits {
            bail!(
                "--path-prefix {prefix} must mean the whole work tree: {} hits, not {}",
                same.total_hits,
                whole.total_hits
            );
        }
    }
    let impact = f.codemap(&["impact", "--base", "HEAD", "src/a.ts"], "")?;
    let stderr = String::from_utf8_lossy(&impact.stderr);
    if impact.status.success() || !stderr.contains("applies only without paths") {
        bail!("impact must refuse --base with paths: {stderr}");
    }
    let kind = f.codemap(&["symbols", "a", "--kind", "widget"], "")?;
    let stderr = String::from_utf8_lossy(&kind.stderr);
    if kind.status.success() || !stderr.contains("materialized_view") {
        bail!("--kind must refuse an unknown kind and list the kinds: {stderr}");
    }
    let functions: SymbolHits = f.json(&["symbols", "twice", "--kind", "function"])?;
    if functions.total_hits != 1 {
        bail!("--kind function must find twice: {functions:?}");
    }
    Ok(())
}

#[test]
fn js_workspace_packages_resolve_without_node_modules_in_impact() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "packages/shared/package.json",
        r#"{"name":"@acme/shared","exports":{".":"./src/index.ts"}}"#,
    )?;
    f.write("packages/shared/src/index.ts", "export const token = 42;\n")?;
    f.write("packages/app/package.json", r#"{"name":"@acme/app"}"#)?;
    f.write(
        "packages/app/src/main.ts",
        "import { token } from '@acme/shared';\nexport const run = () => token;\n",
    )?;
    f.write(
        "packages/app/src/main.test.ts",
        "import { run } from './main';\ntest('run', () => { run(); });\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let imp: Impact = f.json(&["impact", "packages/shared/src/index.ts"])?;
    if imp.total_dependents != 2
        || imp.direct_dependents != 1
        || imp.total_tests != 1
        || imp.tests != vec!["packages/app/src/main.test.ts".to_string()]
    {
        bail!("unexpected workspace impact: {imp:?}");
    }
    Ok(())
}

#[test]
fn jest_default_test_match_marks_tests_in_packages_that_depend_on_jest() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "packages/rules/package.json",
        r#"{"name":"rules","devDependencies":{"jest":"^30.0.0"}}"#,
    )?;
    f.write("packages/rules/src/rule.ts", "export const rule = 1;\n")?;
    f.write(
        "packages/rules/__tests__/shared-utils.ts",
        "export function testRule(name: string, rule: number): void {\n  void name;\n  void rule;\n}\n",
    )?;
    f.write(
        "packages/rules/__tests__/Rule-test.ts",
        "import { rule } from '../src/rule';\nimport { testRule } from './shared-utils';\ntestRule('rule', rule);\n",
    )?;
    f.write("packages/plain/package.json", r#"{"name":"plain"}"#)?;
    f.write("packages/plain/src/value.ts", "export const value = 1;\n")?;
    f.write(
        "packages/plain/__tests__/uses-value.ts",
        "import { value } from '../src/value';\nexport const twice = value * 2;\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let with_jest: Impact = f.json(&["impact", "packages/rules/src/rule.ts"])?;
    if with_jest.tests != vec!["packages/rules/__tests__/Rule-test.ts".to_string()] {
        bail!("unexpected tests in a jest package: {with_jest:?}");
    }
    let without_jest: Impact = f.json(&["impact", "packages/plain/src/value.ts"])?;
    if without_jest.total_dependents != 1 || !without_jest.tests.is_empty() {
        bail!("a package without jest gained tests: {without_jest:?}");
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
        || !ctx.contains("more manifests")
    {
        bail!("SessionStart missing expected sections: {ctx}");
    }
    Ok(())
}

#[test]
fn cli_fails_outside_a_git_work_tree() -> Result<()> {
    let f = Fixture::new()?;
    let elsewhere = TempDir::new()?;
    let path_str = elsewhere
        .path()
        .to_str()
        .ok_or_else(|| anyhow!("non-utf8 tempdir"))?;
    let out = f.codemap(&["--root", path_str, "map"], "")?;
    if out.status.code() != Some(1) {
        bail!("expected exit code 1, got {:?}", out.status.code());
    }
    if !String::from_utf8_lossy(&out.stderr).contains("is not inside a git work tree") {
        bail!("expected git work tree error");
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
    if ss.continue_ != Some(true) {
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
    let context = post
        .hook_specific_output
        .and_then(|o| o.additional_context)
        .unwrap_or_default();
    if !context.contains("the edit to src/a.ts added import problems")
        || !context.contains("./does-not-exist")
    {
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
fn mcp_requires_explicit_repo_when_spawned_inside_plugin_root() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let mut cmd = Command::new(codemap_bin());
    f.isolate(&mut cmd)
        .env("PLUGIN_ROOT", &root)
        .env_remove("CODEMAP_PROJECT_DIR")
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("missing stdin"))?;
    let repo_args: JsonObject =
        serde_json::from_value(serde_json::to_value(codemap::mcp::RepoArgs {
            repo: Some(root.display().to_string()),
            max_chars: None,
        })?)?;
    let requests = [
        mcp_init_request(1, "plugin-test"),
        mcp_initialized_notification(),
        mcp_call_tool_request(2, "project_info", JsonObject::new()),
        mcp_call_tool_request(3, "project_info", repo_args),
    ];
    for req in &requests {
        writeln!(stdin, "{}", serde_json::to_string(req)?)?;
    }
    drop(stdin);
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("missing stdout"))?;
    let mut responses = Vec::new();
    for line in BufReader::new(stdout).lines() {
        responses.push(serde_json::from_str::<ServerJsonRpcMessage>(&line?)?);
    }
    if !child.wait()?.success() {
        bail!("mcp child failed");
    }
    let missing_repo = mcp_call_result(&responses[1])?;
    if missing_repo.is_error != Some(true)
        || !first_text_content(missing_repo)?
            .contains("pass the workspace path in the `repo` argument")
    {
        bail!("expected repo guidance error, got {missing_repo:?}");
    }
    let with_repo = mcp_call_result(&responses[2])?;
    if with_repo.is_error == Some(true) {
        bail!("expected explicit repo call to succeed, got {with_repo:?}");
    }
    Ok(())
}

struct Generated {
    path: PathBuf,
    text: String,
}

#[test]
fn docs_reference_is_current() -> Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/_generated");
    let mut expected: Vec<Generated> = Vec::new();
    let f = Fixture::new()?;
    f.init()?;
    let schema = std::fs::read_to_string(f.repo.path().join(".codemap/config.schema.json"))?;
    expected.push(Generated {
        path: dir.join("config.schema.json"),
        text: schema + "\n",
    });
    let responses = mcp_exchange(
        &f,
        &[
            mcp_init_request(1, "docs"),
            mcp_initialized_notification(),
            mcp_list_tools_request(2),
        ],
    )?;
    let ServerJsonRpcMessage::Response(JsonRpcResponse {
        result: ServerResult::ListToolsResult(list),
        ..
    }) = &responses[1]
    else {
        bail!("expected ListToolsResult, got {:?}", responses[1]);
    };
    for tool in &list.tools {
        let name = tool.name.as_ref();
        let tools = dir.join("tools");
        expected.push(Generated {
            path: tools.join(format!("{name}.input.schema.json")),
            text: serde_json::to_string_pretty(&tool.input_schema)? + "\n",
        });
        let output_schema = tool
            .output_schema
            .as_ref()
            .ok_or_else(|| anyhow!("{name} missing outputSchema"))?;
        expected.push(Generated {
            path: tools.join(format!("{name}.output.schema.json")),
            text: serde_json::to_string_pretty(output_schema)? + "\n",
        });
        expected.push(Generated {
            path: tools.join(format!("_{name}.md")),
            text: tool.description.as_deref().unwrap_or_default().to_string() + "\n",
        });
    }
    let mut cli = clap_markdown::help_markdown_custom::<codemap::cli::Cli>(
        &clap_markdown::MarkdownOptions::new()
            .title("codemap CLI reference".to_string())
            .show_footer(false),
    )
    .replacen("# codemap CLI reference\n\n", "", 1)
    .replace("\n###### ", "\n### ")
    .replace("\n* ", "\n- ");
    while cli.contains("\n\n\n") {
        cli = cli.replace("\n\n\n", "\n\n");
    }
    let cli = format!("{}\n", cli.trim_end());
    expected.push(Generated {
        path: dir.join("_cli.md"),
        text: cli,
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
    expected.push(Generated {
        path: dir.join("_max-chars.md"),
        text: format!(
            "`max_chars` defaults to {} characters for `repo_map` and {} for the other MCP tools, and the MCP server caps a caller's value at {}. CLI `--json` output defaults to {}.\n",
            thousands(codemap::mcp::MCP_REPO_MAP_DEFAULT_MAX_CHARS),
            thousands(codemap::mcp::MCP_DEFAULT_MAX_CHARS),
            thousands(codemap::mcp::MCP_MAX_CHARS_CAP),
            thousands(codemap::render::DEFAULT_MAX_CHARS)
        ),
    });
    let update = std::env::var_os("CODEMAP_UPDATE_DOCS").is_some();
    let mut stale = Vec::new();
    for g in &expected {
        let on_disk = std::fs::read_to_string(&g.path).ok();
        let matches = match (
            on_disk.as_deref(),
            g.path.extension().and_then(|e| e.to_str()),
        ) {
            (Some(disk), Some("json")) => {
                match (
                    serde_json::from_str::<serde_json::Value>(disk),
                    serde_json::from_str::<serde_json::Value>(&g.text),
                ) {
                    (Ok(a), Ok(b)) => a == b,
                    _ => false,
                }
            }
            (Some(disk), _) => disk == g.text.as_str(),
            (None, _) => false,
        };
        if !matches {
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
    for entry in std::fs::read_dir(dir.join("tools"))? {
        let path = entry?.path();
        if expected.iter().any(|g| g.path == path) {
            continue;
        }
        if update {
            std::fs::remove_file(&path)?;
        } else {
            stale.push(path.display().to_string());
        }
    }
    if !stale.is_empty() {
        bail!("stale docs reference files (rerun with CODEMAP_UPDATE_DOCS=1): {stale:?}");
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let budget_path = root.join("lint/comment-budget.json");
    let mut budget: std::collections::BTreeMap<String, usize> =
        serde_json::from_str(&std::fs::read_to_string(&budget_path)?)?;
    let listed = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root)
        .output()?;
    if !listed.status.success() {
        bail!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&listed.stderr)
        );
    }
    let tracked: std::collections::BTreeSet<String> = String::from_utf8(listed.stdout)?
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect();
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
    version: String,
    cards: Vec<OgCard>,
}

#[cfg(unix)]
#[test]
fn plugin_folder_launchers_run_a_release_binary_or_name_the_release() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let version = env!("CARGO_PKG_VERSION");
    let tmp = TempDir::new()?;
    let bin = tmp.path().join("bin");
    std::fs::create_dir(&bin)?;
    let cargo = std::env::var_os("CARGO").context("cargo test sets CARGO")?;
    std::os::unix::fs::symlink(&cargo, bin.join("cargo"))?;
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let launch = |folder: &str, extra: &[(&str, &str)]| -> Result<Output> {
        let mut cmd = Command::new(root.join(folder).join("ast-codemap/scripts/codemap"));
        cmd.arg("--version")
            .env_clear()
            .env("PATH", &path)
            .env("HOME", tmp.path())
            .env("PLUGIN_DATA", tmp.path().join("data").join(folder));
        for (key, value) in extra {
            cmd.env(key, value);
        }
        Ok(cmd.output()?)
    };

    for folder in ["claude", "codex", "antigravity", "hermes"] {
        let out = launch(folder, &[("CODEMAP_NO_DOWNLOAD", "1")])?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        let release =
            format!("https://github.com/jmclaughlin724/ast-codemap/releases/tag/v{version}");
        if out.status.code() != Some(1)
            || !stderr.contains(&format!("no codemap {version} binary for this plugin"))
            || !stderr.contains(&release)
            || !out.stdout.is_empty()
        {
            bail!(
                "{folder}: the launcher must stop with exit 1 and name {release}, got {}: {stderr}",
                out.status
            );
        }
    }

    let release = fake_release()?;
    let base = format!("file://{}", release.dir.path().display());
    let out = launch("claude", &[("CODEMAP_RELEASE_BASE_URL", &base)])?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || stdout.trim() != format!("codemap {version}") {
        bail!(
            "the launcher must download, check and run the release: {}: {stdout} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

#[test]
fn plugin_manifests_and_versions_are_consistent() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let version = env!("CARGO_PKG_VERSION");

    for required in [
        "LICENSE",
        "README.md",
        "assets/logo.svg",
        "assets/icon.png",
        "scripts/codemap",
        "scripts/codemap.ps1",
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

    for versioned in [
        "plugin.json",
        "server.json",
        "claude/ast-codemap/.claude-plugin/plugin.json",
        "codex/ast-codemap/plugin.json",
        "antigravity/ast-codemap/plugin.json",
    ] {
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

    for json_file in [
        "mcp.json",
        "glama.json",
        ".claude-plugin/marketplace.json",
        ".agents/plugins/marketplace.json",
        "claude/ast-codemap/hooks/hooks.json",
        "codex/ast-codemap/hooks/hooks.json",
    ] {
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
    if lock_ver != Some(version) {
        bail!("Cargo.lock ast-codemap version ({lock_ver:?}) must match Cargo.toml ({version})");
    }

    let changelog_rel = format!("docs/changelog/v{}.mdx", version.replace('.', "-"));
    let changelog_raw = std::fs::read_to_string(root.join(&changelog_rel))
        .with_context(|| format!("missing changelog {changelog_rel} for v{version}"))?;
    if !changelog_raw.contains(&format!("version: {version}")) {
        bail!("{changelog_rel} frontmatter must declare `version: {version}`");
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
        .context("missing public/og/manifest.json (run `npm run og`)")?;
    let og_manifest: OgManifest = serde_json::from_str(&og_manifest_raw)?;
    if og_manifest.version != version {
        bail!(
            "public/og/manifest.json version ({}) must match Cargo.toml ({version})",
            og_manifest.version
        );
    }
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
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

    let mut active_files: Vec<PathBuf> = [
        "README.md",
        "blume.config.ts",
        "evals.yaml",
        "skills/ast-codemap/SKILL.md",
    ]
    .into_iter()
    .map(|p| root.join(p))
    .collect();
    for (dir, ext) in [
        ("components", "astro"),
        ("docs", "mdx"),
        ("docs/images", "svg"),
    ] {
        for entry in std::fs::read_dir(root.join(dir))? {
            let path = entry?.path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some(ext) {
                active_files.push(path);
            }
        }
    }

    for path in &active_files {
        let rel = path.strip_prefix(root)?.display().to_string();
        let raw = std::fs::read_to_string(path)?;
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
    Ok(())
}

fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn contains_word(text: &str, word: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(word).any(|(at, _)| {
        let before = text.get(..at).and_then(|s| s.chars().next_back());
        let after = text.get(at + word.len()..).and_then(|s| s.chars().next());
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

#[cfg(unix)]
#[test]
fn launcher_downloads_and_verifies_prebuilt_release_archive() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let version = env!("CARGO_PKG_VERSION");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let release = fake_release()?;
    let archive = &release.archive;
    let sums_path = release.dir.path().join("SHA256SUMS");

    let plugin = TempDir::new()?;
    let data = TempDir::new()?;
    std::fs::create_dir_all(plugin.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &plugin.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        plugin.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::copy(root.join("Cargo.toml"), plugin.path().join("Cargo.toml"))?;
    std::fs::copy(root.join("plugin.json"), plugin.path().join("plugin.json"))?;

    let base_url = format!("file://{}", release.dir.path().display());
    let run_launcher = || -> Result<Output> {
        Ok(Command::new(plugin.path().join("scripts/codemap"))
            .arg("--version")
            .env("PATH", "/usr/bin:/bin")
            .env("PLUGIN_DATA", data.path())
            .env("CODEMAP_RELEASE_BASE_URL", &base_url)
            .env_remove("CODEMAP_NO_DOWNLOAD")
            .env_remove("CODEMAP_BUILD_FROM_SOURCE")
            .output()?)
    };

    let ok = run_launcher()?;
    if !ok.status.success() {
        bail!(
            "launcher download failed: {}",
            String::from_utf8_lossy(&ok.stderr)
        );
    }
    if String::from_utf8_lossy(&ok.stdout).trim() != format!("codemap {version}") {
        bail!(
            "unexpected launcher version: {}",
            String::from_utf8_lossy(&ok.stdout)
        );
    }
    if !data
        .path()
        .join(format!("bin/v{version}/codemap"))
        .is_file()
    {
        bail!("launcher should cache downloaded binary under PLUGIN_DATA/bin/v{version}/codemap");
    }

    std::fs::remove_dir_all(data.path().join("bin"))?;
    std::fs::write(&sums_path, format!("{}  {archive}\n", "0".repeat(64)))?;
    let bad = run_launcher()?;
    if bad.status.success() {
        bail!("launcher must reject archive with mismatched SHA-256");
    }
    if !String::from_utf8_lossy(&bad.stderr).contains("SHA-256 verification failed") {
        bail!(
            "expected SHA-256 error on stderr, got: {}",
            String::from_utf8_lossy(&bad.stderr)
        );
    }
    Ok(())
}

fn imports_of(context: &FileContext) -> Vec<&str> {
    context.imports.iter().map(|d| d.path.as_str()).collect()
}

fn two_commits_of_src_and_docs(f: &Fixture) -> Result<()> {
    f.write("src/b.ts", "export const b = 1;\n")?;
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nexport const a = b;\n",
    )?;
    f.write("docs/d.ts", "export const d = 1;\n")?;
    f.commit_all("Ada", "one")?;
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nexport const a = b + 1;\n",
    )?;
    f.commit_all("Ada", "two")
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

#[cfg(target_os = "linux")]
#[test]
fn a_path_that_is_not_utf8_is_an_index_note_and_the_rest_is_indexed() -> Result<()> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let f = Fixture::new()?;
    f.write("src/good.ts", "export const good = 1;\n")?;
    std::fs::write(
        f.repo
            .path()
            .join("src")
            .join(OsStr::from_bytes(b"bad\xff.ts")),
        "export const bad = 1;\n",
    )?;
    f.init()?;
    let out: IndexOutput = f.json(&["index"])?;
    if !out
        .index
        .notes
        .iter()
        .any(|note| note.contains("skipped a path that is not UTF-8"))
    {
        bail!(
            "the index must note the path that is not UTF-8, got {:?}",
            out.index.notes
        );
    }
    let good: FileContext = f.json(&["context", "src/good.ts"])?;
    if !good.parsed {
        bail!("src/good.ts must be indexed beside the path that is not UTF-8");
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

fn release_target() -> Result<&'static str> {
    Ok(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        other => bail!("release.yml builds no archive for {other:?}"),
    })
}

struct FakeRelease {
    dir: TempDir,
    archive: String,
}

fn sha256_hex(path: &Path) -> Result<String> {
    let out = if cfg!(windows) {
        Command::new("pwsh")
            .args(["-NoProfile", "-Command"])
            .arg(format!(
                "(Get-FileHash -Algorithm SHA256 -LiteralPath '{}').Hash.ToLowerInvariant()",
                path.display()
            ))
            .output()?
    } else {
        Command::new("sh")
            .args([
                "-c",
                "if command -v sha256sum >/dev/null 2>&1; then sha256sum \"$1\"; else shasum -a 256 \"$1\"; fi",
                "sh",
            ])
            .arg(path)
            .output()?
    };
    if !out.status.success() {
        bail!(
            "hashing {} failed: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let text = String::from_utf8(out.stdout)?;
    text.split_whitespace()
        .next()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("no SHA-256 in {text:?}"))
}

#[cfg(unix)]
fn copy_in_child_process(from: &Path, to: &Path) -> Result<()> {
    let out = Command::new("cp").arg(from).arg(to).output()?;
    if !out.status.success() {
        bail!(
            "cp {} {}: {}",
            from.display(),
            to.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

#[cfg(unix)]
fn copy_executable_with_mtime(
    from: &Path,
    to: &Path,
    modified: std::time::SystemTime,
) -> Result<()> {
    copy_in_child_process(from, to)?;
    std::fs::File::open(to)?.set_modified(modified)?;
    Ok(())
}

#[cfg(not(unix))]
fn copy_executable_with_mtime(
    from: &Path,
    to: &Path,
    modified: std::time::SystemTime,
) -> Result<()> {
    std::fs::copy(from, to)?;
    std::fs::File::options()
        .write(true)
        .open(to)?
        .set_modified(modified)?;
    Ok(())
}

fn fake_release() -> Result<FakeRelease> {
    let target = release_target()?;
    let dir = TempDir::new()?;
    let stage_name = format!("codemap-{target}");
    let stage = dir.path().join(&stage_name);
    std::fs::create_dir_all(&stage)?;
    let (exe, archive) = if cfg!(windows) {
        ("codemap.exe", format!("{stage_name}.zip"))
    } else {
        ("codemap", format!("{stage_name}.tar.gz"))
    };
    std::fs::copy(codemap_bin(), stage.join(exe))?;
    let packed = if cfg!(windows) {
        Command::new("pwsh")
            .current_dir(dir.path())
            .args(["-NoProfile", "-Command"])
            .arg(format!(
                "Compress-Archive -Path '{stage_name}' -DestinationPath '{archive}' -Force"
            ))
            .output()?
    } else {
        Command::new("tar")
            .current_dir(dir.path())
            .args(["-czf", &archive, &stage_name])
            .output()?
    };
    if !packed.status.success() {
        bail!(
            "packing {archive} failed: {}",
            String::from_utf8_lossy(&packed.stderr)
        );
    }
    let sum = sha256_hex(&dir.path().join(&archive))?;
    std::fs::write(dir.path().join("SHA256SUMS"), format!("{sum}  {archive}\n"))?;
    Ok(FakeRelease { dir, archive })
}

fn serve_one(dir: &Path, mut stream: std::net::TcpStream) -> Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
    }
    let name = request
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .trim_start_matches('/');
    let found = if name.is_empty() || name.contains("..") {
        None
    } else {
        std::fs::read(dir.join(name)).ok()
    };
    let (status, body) = match found {
        Some(bytes) => ("200 OK", bytes),
        None => ("404 Not Found", Vec::new()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    std::io::copy(&mut reader, &mut std::io::sink())?;
    Ok(())
}

fn serve_directory(dir: PathBuf) -> Result<String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if let Err(error) = serve_one(&dir, stream) {
                eprintln!("test release server: {error:#}");
            }
        }
    });
    Ok(format!("http://{address}"))
}

fn installer_installs_a_verified_release_and_refuses_a_bad_checksum(
    shell: &str,
    shell_args: &[&str],
    script: &str,
    exe: &str,
) -> Result<()> {
    let release = fake_release()?;
    let base = serve_directory(release.dir.path().to_path_buf())?;
    let install_dir = TempDir::new()?;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join(script);
    let install = || -> Result<Output> {
        Ok(Command::new(shell)
            .args(shell_args)
            .arg(&script)
            .env("CODEMAP_RELEASE_BASE_URL", &base)
            .env("CODEMAP_INSTALL_DIR", install_dir.path())
            .env_remove("CODEMAP_VERSION")
            .output()?)
    };
    let installed = install_dir.path().join(exe);
    let ok = install()?;
    if !ok.status.success() {
        bail!(
            "{} must install the release: {}",
            script.display(),
            String::from_utf8_lossy(&ok.stderr)
        );
    }
    let version = Command::new(&installed).arg("--version").output()?;
    let expected = format!("codemap {}", env!("CARGO_PKG_VERSION"));
    if String::from_utf8_lossy(&version.stdout).trim() != expected {
        bail!(
            "the installed binary must print {expected}, got {}",
            String::from_utf8_lossy(&version.stdout)
        );
    }
    std::fs::remove_file(&installed)?;
    std::fs::write(
        release.dir.path().join("SHA256SUMS"),
        format!("{}  {}\n", "0".repeat(64), release.archive),
    )?;
    let bad = install()?;
    let stderr = String::from_utf8_lossy(&bad.stderr);
    if bad.status.success() || !stderr.contains("SHA-256 verification failed") || installed.exists()
    {
        bail!(
            "{} must refuse an archive whose SHA-256 differs and install nothing, got {}: {stderr}",
            script.display(),
            bad.status
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn install_sh_installs_a_verified_release_and_refuses_a_bad_checksum() -> Result<()> {
    installer_installs_a_verified_release_and_refuses_a_bad_checksum(
        "sh",
        &[],
        "scripts/install.sh",
        "codemap",
    )
}

#[cfg(windows)]
#[test]
fn install_ps1_installs_a_verified_release_and_refuses_a_bad_checksum() -> Result<()> {
    installer_installs_a_verified_release_and_refuses_a_bad_checksum(
        "pwsh",
        &["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"],
        "scripts/install.ps1",
        "codemap.exe",
    )
}
