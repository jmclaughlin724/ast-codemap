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
        antigravity_hooks::{
            AntigravityInjectStep, AntigravityPostInvocationOutput, AntigravityPostToolUseOutput,
            AntigravityPreInvocationOutput, AntigravityPreToolUseDecision,
            AntigravityPreToolUseOutput, AntigravitySessionStartOutput,
        },
        antigravity_hooks_manifest::{AntigravityCommandHook, AntigravityHooksManifest},
        claude_code_hooks::{
            ExitReason, FileChangedHookInput, FileChangedHookInputEvent,
            FileChangedHookInputHookEventName, HookPermissionDecision, PostToolUseHookInput,
            PostToolUseHookInputHookEventName, PostToolUseHookSpecificOutputHookEventName,
            PreToolUseHookInput, PreToolUseHookInputHookEventName,
            PreToolUseHookSpecificOutputHookEventName, SessionEndHookInput,
            SessionEndHookInputHookEventName, SessionStartHookInput,
            SessionStartHookInputHookEventName, SessionStartHookInputSource,
            SessionStartHookSpecificOutputHookEventName, SyncHookJsonOutput,
            SyncHookJsonOutputHookSpecificOutput,
        },
        claude_code_tools::{FileEditInput, FileWriteInput},
        claude_plugin_hooks::{
            ClaudePluginHooksManifest, ClaudePluginHooksManifestHooksValueItemHooksItem,
            ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure,
        },
        codex_plugin_hooks::{
            CodexPluginHooksManifest, HookFailurePolicy, HookHandlerConfig, MatcherGroup,
        },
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
        context_window: None,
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
    let sample = match std::fs::read_to_string(file_path) {
        Ok(text) => text
            .lines()
            .find(|l| !l.is_empty())
            .map_or_else(|| "a".to_string(), str::to_string),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => "a".to_string(),
        Err(err) => return Err(err.into()),
    };
    Ok(PreToolUseHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: cwd.display().to_string(),
        effort: None,
        hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
        mcp_server: None,
        model: None,
        permission_mode: None,
        prompt_id: None,
        session_id: session_id.to_string(),
        tool_input: serde_json::to_value(FileEditInput {
            file_path: file_path.display().to_string(),
            new_string: sample.clone(),
            old_string: sample,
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
            chain: Vec::new(),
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
    let _ = f.claude_hook("post-edit", &edit)?;
    let after_hook = index(&rebuilt)?;
    if after_hook != (files, files) {
        bail!(
            "the rebuilt binary must re-extract all {files} rows after the original binary's post-edit hook synced with its extractor stamp, got {after_hook:?}"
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
    if !js.dependents.is_empty() || js.direct_dependents != 0 {
        bail!(
            "mod-only declaration must not inflate propagating js dependents: {:?}",
            js.dependents
        );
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
    if !lib
        .imports
        .iter()
        .any(|d| d.path == "src/lang/js.rs" && d.kind == "mod" && d.line == 2)
    {
        bail!(
            "expected lib.rs to declare mod src/lang/js.rs: {:?}",
            lib.imports
        );
    }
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
        .any(|d| d.path == "src/lib.rs" && d.kind == "use")
    {
        bail!("missing propagating use dependent: {:?}", util.dependents);
    }
    let lib: FileContext = f.json(&["context", "src/lib.rs"])?;
    if !lib
        .imports
        .iter()
        .any(|d| d.path == "src/util.rs" && d.kind == "mod")
    {
        bail!(
            "missing mod edge from src/lib.rs to src/util.rs: {:?}",
            lib.imports
        );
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
            chain: Vec::new(),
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

#[test]
fn post_edit_hook_reports_only_problems_the_edit_introduced() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let _: IndexOutput = f.json(&["index"])?;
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
    if !context.contains("src/ui/view.ts:3: import \"./nope\" does not resolve") {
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
    let claude: ClaudePluginHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        root.join("claude/ast-codemap/hooks/hooks.json"),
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
                        on_failure,
                        ..
                    } => {
                        if server != "plugin:ast-codemap:ast-codemap" || tool != "hook_evaluate" {
                            bail!("unexpected Claude mcp_tool target on {event}: {server}/{tool}");
                        }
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
    for (event, groups) in [
        ("UserPromptSubmit", &codex.hooks.user_prompt_submit),
        ("SubagentStart", &codex.hooks.subagent_start),
        ("PreCompact", &codex.hooks.pre_compact),
        ("PostCompact", &codex.hooks.post_compact),
    ] {
        if groups.is_empty() {
            bail!("Codex {event} must be configured");
        }
        for group in groups {
            for entry in &group.hooks {
                let HookHandlerConfig::McpTool { server, tool, .. } = entry else {
                    bail!("Codex {event} must use mcp_tool handler: {entry:?}");
                };
                if server != "ast-codemap" || tool != "hook_evaluate" {
                    bail!("unexpected Codex mcp_tool target on {event}: {server}/{tool}");
                }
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
    if init.server_info.title.as_deref() != Some("ast-codemap") {
        bail!("unexpected server_info.title: {:?}", init.server_info.title);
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
            "check_edits",
            "diagnostics",
            "file_context",
            "hook_evaluate",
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
            let expected = codemap::mcp::portable_output_schema::<Diagnostics>();
            if output_schema != &expected {
                bail!(
                    "diagnostics outputSchema does not match codemap::mcp::portable_output_schema::<Diagnostics>()"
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
    if kind.status.success()
        || !stderr.contains("namespace")
        || stderr.contains("materialized_view")
    {
        bail!("--kind must refuse an unknown kind and list live kinds only: {stderr}");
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
fn jest_extglob_repetition_static_config_and_dynamic_config_note() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "packages/extglob/package.json",
        r#"{"name":"extglob","devDependencies":{"jest":"^30.0.0"}}"#,
    )?;
    f.write("packages/extglob/src/util.ts", "export const u = 1;\n")?;
    f.write(
        "packages/extglob/src/util.spectest.ts",
        "import { u } from './util';\nexport const run = u;\n",
    )?;
    f.write(
        "packages/custom/package.json",
        r#"{"name":"custom","devDependencies":{"jest":"^30.0.0"},"jest":{"roots":["<rootDir>/checks"],"testMatch":["<rootDir>/checks/**/*.check.ts"],"testPathIgnorePatterns":["/ignored/"]}}"#,
    )?;
    f.write("packages/custom/src/lib.ts", "export const v = 2;\n")?;
    f.write(
        "packages/custom/checks/lib.check.ts",
        "import { v } from '../src/lib';\nexport const ok = v;\n",
    )?;
    f.write(
        "packages/custom/checks/ignored/skip.check.ts",
        "import { v } from '../../src/lib';\nexport const skip = v;\n",
    )?;
    f.write(
        "packages/custom/src/lib.test.ts",
        "import { v } from './lib';\nexport const notSelected = v;\n",
    )?;
    f.write(
        "packages/jsoncfg/package.json",
        r#"{"name":"jsoncfg","devDependencies":{"jest":"^30.0.0"}}"#,
    )?;
    f.write(
        "packages/jsoncfg/jest.config.json",
        r#"{"testRegex":"\\.verify\\.ts$"}"#,
    )?;
    f.write("packages/jsoncfg/src/core.ts", "export const c = 3;\n")?;
    f.write(
        "packages/jsoncfg/src/core.verify.ts",
        "import { c } from './core';\nexport const verified = c;\n",
    )?;
    f.write(
        "packages/dynamic/package.json",
        r#"{"name":"dynamic","devDependencies":{"jest":"^30.0.0"}}"#,
    )?;
    f.write(
        "packages/dynamic/jest.config.js",
        "module.exports = { testMatch: ['**/*.spec.ts'] };\n",
    )?;
    f.write("packages/dynamic/src/d.ts", "export const d = 4;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let extglob: Impact = f.json(&["impact", "packages/extglob/src/util.ts"])?;
    if extglob.tests != vec!["packages/extglob/src/util.spectest.ts".to_string()] {
        bail!("expected +(spec|test) repetition match: {extglob:?}");
    }
    let custom: Impact = f.json(&["impact", "packages/custom/src/lib.ts"])?;
    if custom.tests != vec!["packages/custom/checks/lib.check.ts".to_string()] {
        bail!("expected package.json jest testMatch/roots/ignore match: {custom:?}");
    }
    let jsoncfg: Impact = f.json(&["impact", "packages/jsoncfg/src/core.ts"])?;
    if jsoncfg.tests != vec!["packages/jsoncfg/src/core.verify.ts".to_string()] {
        bail!("expected jest.config.json testRegex match: {jsoncfg:?}");
    }
    let diag: Diagnostics = f.json(&["diagnostics"])?;
    if !diag.index_notes.iter().any(|n| {
        n.contains("packages/dynamic/jest.config.js") && n.contains("cannot be read statically")
    }) {
        bail!(
            "expected index note for dynamic jest.config.js: {:?}",
            diag.index_notes
        );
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
fn oxc_jest_test_fn_names_match_pinned_upstream_source() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let upstream = std::fs::read_to_string(root.join("schemas/oxc-linter-jest.upstream"))?;
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into())?;
    let tree = parser
        .parse(&upstream, None)
        .ok_or_else(|| anyhow!("tree-sitter-rust failed to parse oxc-linter-jest.upstream"))?;
    let mut expected = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.kind() == "match_arm" {
            let text = upstream.get(node.byte_range()).unwrap_or_default();
            if (text.contains("JestGeneralFnKind::Describe")
                || text.contains("JestGeneralFnKind::Test"))
                && let Some(pat) = node.child_by_field_name("pattern")
            {
                let mut pat_stack = vec![pat];
                while let Some(p) = pat_stack.pop() {
                    if p.kind() == "string_literal" {
                        let raw = upstream.get(p.byte_range()).unwrap_or_default();
                        if let Some(s) = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
                            expected.push(s.to_string());
                        }
                    } else {
                        let mut c = p.walk();
                        let children: Vec<_> = p.children(&mut c).collect();
                        for child in children.into_iter().rev() {
                            pat_stack.push(child);
                        }
                    }
                }
            }
            continue;
        }
        let mut c = node.walk();
        let children: Vec<_> = node.children(&mut c).collect();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    expected.sort();
    let mut actual: Vec<String> = codemap::lang::js::jest_test_fn_names()
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    actual.sort();
    if actual.is_empty() || actual != expected {
        bail!(
            "compiled Jest test fn names {actual:?} differ from schemas/oxc-linter-jest.upstream {expected:?}"
        );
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
    #[derive(Deserialize)]
    struct ToolInputSchemaProps {
        #[serde(default)]
        properties: std::collections::BTreeMap<String, serde_json::Value>,
    }

    let render_md_table = |headers: &[&str], rows: &[Vec<String>]| -> String {
        let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count().max(3)).collect();
        for row in rows {
            for (idx, cell) in row.iter().enumerate() {
                if let Some(w) = widths.get_mut(idx) {
                    *w = (*w).max(cell.chars().count());
                }
            }
        }
        let mut out = String::new();
        out.push('|');
        for (idx, header) in headers.iter().enumerate() {
            let w = widths.get(idx).copied().unwrap_or(3);
            let pad = w.saturating_sub(header.chars().count());
            out.push(' ');
            out.push_str(header);
            for _ in 0..pad {
                out.push(' ');
            }
            out.push_str(" |");
        }
        out.push('\n');
        out.push('|');
        for w in &widths {
            out.push(' ');
            for _ in 0..*w {
                out.push('-');
            }
            out.push_str(" |");
        }
        out.push('\n');
        for row in rows {
            out.push('|');
            for (idx, cell) in row.iter().enumerate() {
                let w = widths.get(idx).copied().unwrap_or(3);
                let pad = w.saturating_sub(cell.chars().count());
                out.push(' ');
                out.push_str(cell);
                for _ in 0..pad {
                    out.push(' ');
                }
                out.push_str(" |");
            }
            out.push('\n');
        }
        out
    };

    let mut tool_rows: Vec<Vec<String>> = Vec::new();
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
        let desc = tool.description.as_deref().unwrap_or_default();
        expected.push(Generated {
            path: tools.join(format!("_{name}.md")),
            text: format!("{desc}\n"),
        });
        let schema_props: ToolInputSchemaProps =
            serde_json::from_value(serde_json::Value::Object((*tool.input_schema).clone()))?;
        let inputs = schema_props
            .properties
            .keys()
            .map(|k| format!("`{k}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let first_sentence = desc
            .split_once(". ")
            .map_or(desc.trim(), |(head, _)| head.trim());
        let summary = if first_sentence.ends_with('.') {
            first_sentence.to_string()
        } else {
            format!("{first_sentence}.")
        };
        tool_rows.push(vec![format!("[`{name}`](#{name})"), inputs, summary]);
    }
    expected.push(Generated {
        path: dir.join("_mcp_tools_summary.md"),
        text: render_md_table(&["Tool", "Inputs", "Summary"], &tool_rows),
    });

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut hook_rows: Vec<Vec<String>> = Vec::new();
    let format_invocation = |command: &str, args: &[String]| -> String {
        if args.is_empty() {
            format!("`{}`", command.replace('|', "\\|"))
        } else {
            let joined = format!("{command} {}", args.join(" "));
            format!("`{}`", joined.replace('|', "\\|"))
        }
    };
    let format_notes = |is_async: bool,
                        has_windows: bool,
                        blocks_on_failure: bool,
                        timeout_label: Option<String>|
     -> String {
        let mut notes: Vec<String> = Vec::new();
        if is_async {
            notes.push("async".to_string());
        }
        if has_windows {
            notes.push("has `commandWindows`".to_string());
        }
        if blocks_on_failure {
            notes.push("`onFailure: block`".to_string());
        }
        if let Some(timeout) = timeout_label {
            notes.push(format!("`timeout: {timeout}`"));
        }
        if notes.is_empty() {
            "—".to_string()
        } else {
            notes.join(", ")
        }
    };

    let claude_manifest: ClaudePluginHooksManifest = serde_json::from_str(
        &std::fs::read_to_string(root.join("claude/ast-codemap/hooks/hooks.json"))?,
    )?;
    let mut claude_events: Vec<_> = claude_manifest.hooks.iter().collect();
    claude_events.sort_by_key(|(event, _)| *event);
    for (event, groups) in claude_events {
        for group in groups {
            let matcher = group.matcher.as_deref().map_or_else(
                || "—".to_string(),
                |m| format!("`{}`", m.replace('|', "\\|")),
            );
            for entry in &group.hooks {
                match entry {
                    ClaudePluginHooksManifestHooksValueItemHooksItem::Command {
                        command,
                        args,
                        async_,
                        on_failure,
                        timeout,
                        ..
                    } => {
                        hook_rows.push(vec![
                            "Claude Code".to_string(),
                            format!("`{event}`"),
                            matcher.clone(),
                            format_invocation(command, args),
                            format_notes(
                                *async_ == Some(true),
                                false,
                                *on_failure
                                    == Some(
                                        ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure::Block,
                                    ),
                                timeout.map(|t| format!("{t}s")),
                            ),
                        ]);
                    }
                    ClaudePluginHooksManifestHooksValueItemHooksItem::McpTool {
                        server,
                        tool,
                        input,
                        on_failure,
                        timeout,
                        ..
                    } => {
                        let action = input
                            .get("action")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("unknown");
                        hook_rows.push(vec![
                            "Claude Code".to_string(),
                            format!("`{event}`"),
                            matcher.clone(),
                            format!("`mcp_tool {server}/{tool} ({action})`"),
                            format_notes(
                                false,
                                false,
                                *on_failure
                                    == Some(
                                        ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure::Block,
                                    ),
                                timeout.map(|t| format!("{t}s")),
                            ),
                        ]);
                    }
                    _ => {}
                }
            }
        }
    }

    let codex_manifest: CodexPluginHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        root.join("codex/ast-codemap/hooks/hooks.json"),
    )?)?;
    let codex_events: [(&str, &[MatcherGroup]); 8] = [
        ("PostCompact", &codex_manifest.hooks.post_compact),
        ("PostToolUse", &codex_manifest.hooks.post_tool_use),
        ("PreCompact", &codex_manifest.hooks.pre_compact),
        ("PreToolUse", &codex_manifest.hooks.pre_tool_use),
        ("SessionEnd", &codex_manifest.hooks.session_end),
        ("SessionStart", &codex_manifest.hooks.session_start),
        ("SubagentStart", &codex_manifest.hooks.subagent_start),
        ("UserPromptSubmit", &codex_manifest.hooks.user_prompt_submit),
    ];
    for (event, groups) in codex_events {
        for group in groups {
            let matcher = group.matcher.as_deref().map_or_else(
                || "—".to_string(),
                |m| format!("`{}`", m.replace('|', "\\|")),
            );
            for entry in &group.hooks {
                match entry {
                    HookHandlerConfig::Command {
                        command,
                        command_windows,
                        async_,
                        on_failure,
                        timeout,
                        ..
                    } => {
                        hook_rows.push(vec![
                            "OpenAI Codex".to_string(),
                            format!("`{event}`"),
                            matcher.clone(),
                            format_invocation(command, &[]),
                            format_notes(
                                *async_,
                                command_windows.is_some(),
                                *on_failure == Some(HookFailurePolicy::Block),
                                timeout.map(|t| format!("{t}s")),
                            ),
                        ]);
                    }
                    HookHandlerConfig::McpTool {
                        server,
                        tool,
                        input,
                        on_failure,
                        timeout,
                        ..
                    } => {
                        let action = input
                            .get("action")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("unknown");
                        hook_rows.push(vec![
                            "OpenAI Codex".to_string(),
                            format!("`{event}`"),
                            matcher.clone(),
                            format!("`mcp_tool {server}/{tool} ({action})`"),
                            format_notes(
                                false,
                                false,
                                *on_failure == Some(HookFailurePolicy::Block),
                                timeout.map(|t| format!("{t}s")),
                            ),
                        ]);
                    }
                    HookHandlerConfig::Prompt | HookHandlerConfig::Agent => {}
                }
            }
        }
    }

    let agy_manifest: AntigravityHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        root.join("antigravity/ast-codemap/hooks.json"),
    )?)?;
    let mut agy_entries: Vec<_> = agy_manifest.0.iter().collect();
    agy_entries.sort_by_key(|(name, _)| *name);
    let push_agy_direct =
        |rows: &mut Vec<Vec<String>>, event: &str, hooks: &[AntigravityCommandHook]| {
            for entry in hooks {
                rows.push(vec![
                    "Google Antigravity".to_string(),
                    format!("`{event}`"),
                    "—".to_string(),
                    format_invocation(&entry.command, &[]),
                    format_notes(false, false, false, entry.timeout.map(|t| format!("{t}s"))),
                ]);
            }
        };
    for (_, spec) in agy_entries {
        for group in &spec.pre_tool_use {
            let m = format!("`{}`", group.matcher.replace('|', "\\|"));
            for entry in &group.hooks {
                hook_rows.push(vec![
                    "Google Antigravity".to_string(),
                    "`PreToolUse`".to_string(),
                    m.clone(),
                    format_invocation(&entry.command, &[]),
                    format_notes(false, false, false, entry.timeout.map(|t| format!("{t}s"))),
                ]);
            }
        }
        for group in &spec.post_tool_use {
            let m = format!("`{}`", group.matcher.replace('|', "\\|"));
            for entry in &group.hooks {
                hook_rows.push(vec![
                    "Google Antigravity".to_string(),
                    "`PostToolUse`".to_string(),
                    m.clone(),
                    format_invocation(&entry.command, &[]),
                    format_notes(false, false, false, entry.timeout.map(|t| format!("{t}s"))),
                ]);
            }
        }
        push_agy_direct(&mut hook_rows, "PreInvocation", &spec.pre_invocation);
        push_agy_direct(&mut hook_rows, "PostInvocation", &spec.post_invocation);
        push_agy_direct(&mut hook_rows, "SessionStart", &spec.session_start);
    }

    let hermes_manifest_raw = std::fs::read_to_string(root.join("hermes/ast-codemap/plugin.yaml"))?;
    let mut section = "";
    for raw_line in hermes_manifest_raw.lines() {
        let trimmed = raw_line.trim();
        if trimmed == "provides_hooks:" {
            section = "hooks";
            continue;
        }
        if trimmed == "provides_middleware:" {
            section = "middleware";
            continue;
        }
        if !raw_line.starts_with(' ') && !trimmed.is_empty() {
            section = "";
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            if section == "hooks" {
                let (matcher, invocation, notes) = match item {
                    "pre_tool_call" => (
                        "`write_file\\|patch\\|terminal\\|execute_code\\|search_files\\|delegate_task\\|mcp__*`",
                        "`./scripts/codemap hook --agent hermes pre-edit`",
                        "fail-closed `block` + divert",
                    ),
                    "transform_tool_result" => (
                        "`write_file\\|patch\\|terminal\\|execute_code\\|mcp__*`",
                        "`./scripts/codemap hook --agent hermes post-edit`",
                        "appends diagnostics + emits event",
                    ),
                    "pre_llm_call" => (
                        "—",
                        "`./scripts/codemap hook --agent hermes user-prompt-submit`",
                        "prompt + delegated-child context",
                    ),
                    "post_compaction" => (
                        "—",
                        "`./scripts/codemap hook --agent hermes post-compact`",
                        "clears `hook_seen`",
                    ),
                    "on_session_start" => (
                        "—",
                        "`./scripts/codemap hook --agent hermes session-start`",
                        "refreshes index briefing",
                    ),
                    "on_session_end" | "on_session_reset" => (
                        "—",
                        "`./scripts/codemap hook --agent hermes session-end`",
                        "clears `hook_seen`",
                    ),
                    _ => ("—", "`hermes/ast-codemap/__init__.py`", "native hook"),
                };
                hook_rows.push(vec![
                    "Nous Hermes Agent".to_string(),
                    format!("`{item}`"),
                    matcher.to_string(),
                    invocation.to_string(),
                    notes.to_string(),
                ]);
            } else if section == "middleware" {
                hook_rows.push(vec![
                    "Nous Hermes Agent".to_string(),
                    format!("`middleware:{item}`"),
                    "—".to_string(),
                    "`hermes/ast-codemap/__init__.py`".to_string(),
                    "native `PluginMiddleware`".to_string(),
                ]);
            }
        }
    }
    expected.push(Generated {
        path: dir.join("_hooks_matrix.md"),
        text: render_md_table(
            &["Agent", "Event", "Matcher", "Invocation", "Notes"],
            &hook_rows,
        ),
    });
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
        .args(["ls-files", "-co", "--exclude-standard", "-z"])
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
    if lock_ver != Some(version) {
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

    let current_changelog = format!(
        "docs/changelog/v{}.mdx",
        env!("CARGO_PKG_VERSION").replace('.', "-")
    );
    let current_semver = parse_strict_semver(env!("CARGO_PKG_VERSION"))
        .ok_or_else(|| anyhow!("invalid CARGO_PKG_VERSION"))?;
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
            if line.contains("CodexCommandToolInput") {
                bail!(
                    "{rel}:{line_no} references deleted `CodexCommandToolInput` (use `CodexApplyPatchToolInput`): {line}"
                );
            }
            if line.contains("**init**.py") {
                bail!(
                    "{rel}:{line_no} contains oxfmt-corrupted `**init**.py` (wrap in backticks `__init__.py`): {line}"
                );
            }
            if line.contains("`src/hooks.rs`") {
                bail!(
                    "{rel}:{line_no} references deleted `src/hooks.rs` (split into `src/hooks/`): {line}"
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
    if !integrations_doc.contains("commandWindows") {
        bail!(
            "docs/integrations.mdx or docs/upstream-compatibility.mdx must document Windows plugin `commandWindows` parity"
        );
    }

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
    for doc_rel in ["docs/index.mdx", "README.md"] {
        let raw = std::fs::read_to_string(root.join(doc_rel))?;
        if !raw.contains(&format!("{} read-only", mcp_tools.len())) {
            bail!(
                "{doc_rel} must reference `{} read-only` MCP tools matching docs/_generated/tools",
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
        ".githooks/",
        ".claude/",
    ];
    let generic_prefixes: &[&str] = &["src/", "docs/", ".github/"];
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

#[cfg(unix)]
#[test]
fn launcher_prefers_path_over_cached_plugin_data_binary() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let version = env!("CARGO_PKG_VERSION");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let plugin = TempDir::new()?;
    let data = TempDir::new()?;
    let path_dir = TempDir::new()?;
    std::fs::create_dir_all(plugin.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &plugin.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        plugin.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::copy(root.join("plugin.json"), plugin.path().join("plugin.json"))?;

    let cached_dir = data.path().join(format!("bin/v{version}"));
    std::fs::create_dir_all(&cached_dir)?;
    let cached_bin = cached_dir.join("codemap");
    let path_bin = path_dir.path().join("codemap");
    for (dest, body) in [
        (
            &cached_bin,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codemap {version}'; else echo 'from-cache'; fi\n"
            ),
        ),
        (
            &path_bin,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codemap {version}'; else echo 'from-path'; fi\n"
            ),
        ),
    ] {
        let status = Command::new("sh")
            .args([
                "-c",
                "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
                "sh",
                dest.to_str().context("non-utf8 path")?,
                &body,
            ])
            .status()?;
        if !status.success() {
            bail!("creating stub launcher binary failed");
        }
    }

    let env_path = format!("{}:/usr/bin:/bin", path_dir.path().display());
    let out = Command::new(plugin.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("PLUGIN_DATA", data.path())
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "from-path" {
        bail!(
            "launcher must prefer matching PATH binary over PLUGIN_DATA cache, got {} stdout={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let stale_path = "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codemap 0.0.1'; else echo 'from-stale-path'; fi\n";
    let status = Command::new("sh")
        .args([
            "-c",
            "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
            "sh",
            path_bin.to_str().context("non-utf8 path")?,
            stale_path,
        ])
        .status()?;
    if !status.success() {
        bail!("updating stub path binary failed");
    }
    let fallback = Command::new(plugin.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("PLUGIN_DATA", data.path())
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    if !fallback.status.success()
        || String::from_utf8_lossy(&fallback.stdout).trim() != "from-cache"
    {
        bail!(
            "launcher must fall back to PLUGIN_DATA cache when PATH version mismatches, got {} stdout={} stderr={}",
            fallback.status,
            String::from_utf8_lossy(&fallback.stdout),
            String::from_utf8_lossy(&fallback.stderr)
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_prefers_workspace_target_release_over_stale_same_semver_path_binary() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let version = env!("CARGO_PKG_VERSION");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = TempDir::new()?;
    let path_dir = TempDir::new()?;
    std::fs::create_dir_all(workspace.path().join("scripts"))?;
    std::fs::create_dir_all(workspace.path().join("target/release"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &workspace.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        workspace.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::copy(root.join("Cargo.toml"), workspace.path().join("Cargo.toml"))?;
    std::fs::copy(
        root.join("plugin.json"),
        workspace.path().join("plugin.json"),
    )?;

    let local_bin = workspace.path().join("target/release/codemap");
    let path_bin = path_dir.path().join("codemap");
    let override_bin = path_dir.path().join("override-codemap");
    for (dest, body) in [
        (
            &local_bin,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codemap {version}'; else echo 'from-workspace'; fi\n"
            ),
        ),
        (
            &path_bin,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codemap {version}'; else echo 'from-stale-path'; fi\n"
            ),
        ),
        (
            &override_bin,
            "#!/bin/sh\necho 'from-codemap-bin'\n".to_string(),
        ),
    ] {
        let status = Command::new("sh")
            .args([
                "-c",
                "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
                "sh",
                dest.to_str().context("non-utf8 path")?,
                &body,
            ])
            .status()?;
        if !status.success() {
            bail!("creating stub binary failed");
        }
    }

    let env_path = format!("{}:/usr/bin:/bin", path_dir.path().display());
    let out = Command::new(workspace.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "from-workspace" {
        bail!(
            "launcher must prefer fresh workspace target/release over stale same-semver PATH binary, got {} stdout={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let env_override = Command::new(workspace.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("CODEMAP_BIN", &override_bin)
        .output()?;
    if !env_override.status.success()
        || String::from_utf8_lossy(&env_override.stdout).trim() != "from-codemap-bin"
    {
        bail!(
            "launcher must honor CODEMAP_BIN override first, got {} stdout={} stderr={}",
            env_override.status,
            String::from_utf8_lossy(&env_override.stdout),
            String::from_utf8_lossy(&env_override.stderr)
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_parses_minified_json_and_object_repository() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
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
    std::fs::write(
        plugin.path().join("plugin.json"),
        r#"{"name":"ast-codemap","nested":{"version":"9.9.9","url":"https://wrong.example/repo"},"version":"7.8.9","repository":{"type":"git","url":"https://github.com/example/ast-codemap.git"}}"#,
    )?;

    let out = Command::new(plugin.path().join("scripts/codemap"))
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("PLUGIN_DATA", data.path())
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() != Some(1)
        || !stderr.contains("no codemap 7.8.9 binary for this plugin")
        || !stderr.contains("https://github.com/example/ast-codemap/releases/tag/v7.8.9")
    {
        bail!(
            "launcher failed to parse minified JSON + object repository: {} stderr={stderr}",
            out.status
        );
    }

    let minimal_bin = TempDir::new()?;
    for tool in ["awk", "dirname", "pwd", "tr"] {
        for dir in ["/usr/bin", "/bin"] {
            let candidate = Path::new(dir).join(tool);
            if candidate.is_file() {
                std::os::unix::fs::symlink(&candidate, minimal_bin.path().join(tool))?;
                break;
            }
        }
    }
    let awk_only = Command::new("/bin/sh")
        .arg(plugin.path().join("scripts/codemap"))
        .arg("--version")
        .env_clear()
        .env("PATH", minimal_bin.path())
        .env("PLUGIN_DATA", data.path())
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    let awk_stderr = String::from_utf8_lossy(&awk_only.stderr);
    if awk_only.status.code() != Some(1)
        || !awk_stderr.contains("no codemap 7.8.9 binary for this plugin")
        || !awk_stderr.contains("https://github.com/example/ast-codemap/releases/tag/v7.8.9")
    {
        bail!(
            "launcher pure-awk JSON fallback failed on minified JSON + object repository: {} stderr={awk_stderr}",
            awk_only.status
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_scopes_cargo_toml_version_to_package_section() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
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
    std::fs::write(
        plugin.path().join("Cargo.toml"),
        "[workspace.package]\nversion = \"9.9.9\"\n\n[dependencies]\nversion = \"8.8.8\"\n\n[package]\nname = \"ast-codemap\"\nversion_extra = \"7.7.7\"\nversion = \"1.2.3\" # crate version\n\n[dev-dependencies]\nversion = \"6.6.6\"\n",
    )?;
    std::fs::write(
        plugin.path().join("plugin.json"),
        r#"{"name":"ast-codemap","version":"0.0.1","repository":"https://github.com/example/ast-codemap"}"#,
    )?;

    let cached_dir = data.path().join("bin/v1.2.3");
    std::fs::create_dir_all(&cached_dir)?;
    let cached_bin = cached_dir.join("codemap");
    let status = Command::new("sh")
        .args([
            "-c",
            "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
            "sh",
            cached_bin.to_str().context("non-utf8 path")?,
            "#!/bin/sh\necho 'matched-1.2.3'\n",
        ])
        .status()?;
    if !status.success() {
        bail!("creating cached stub binary failed");
    }

    let out = Command::new(plugin.path().join("scripts/codemap"))
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("PLUGIN_DATA", data.path())
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "matched-1.2.3" {
        bail!(
            "launcher must extract [package].version = 1.2.3 and ignore other sections, got {} stdout={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_source_build_passes_locked_flag() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = TempDir::new()?;
    let bin_dir = TempDir::new()?;
    std::fs::create_dir_all(workspace.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &workspace.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        workspace.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::copy(root.join("Cargo.toml"), workspace.path().join("Cargo.toml"))?;

    let args_log = workspace.path().join("cargo-args.txt");
    let local_bin = workspace.path().join("target/release/codemap");
    let fake_cargo = bin_dir.path().join("cargo");
    let cargo_body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\nmkdir -p \"{}\"\nprintf '#!/bin/sh\\necho built-ok\\n' > \"{}\"\nchmod 755 \"{}\"\n",
        args_log.display(),
        workspace.path().join("target/release").display(),
        local_bin.display(),
        local_bin.display(),
    );
    let status = Command::new("sh")
        .args([
            "-c",
            "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
            "sh",
            fake_cargo.to_str().context("non-utf8 path")?,
            &cargo_body,
        ])
        .status()?;
    if !status.success() {
        bail!("creating fake cargo stub failed");
    }

    let env_path = format!("{}:/usr/bin:/bin", bin_dir.path().display());
    let out = Command::new(workspace.path().join("scripts/codemap"))
        .arg("--version")
        .env_clear()
        .env("PATH", &env_path)
        .output()?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "built-ok" {
        bail!(
            "launcher source build failed: {} stdout={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let recorded = std::fs::read_to_string(&args_log)?;
    let args: Vec<&str> = recorded.lines().collect();
    if !args.contains(&"build") || !args.contains(&"--release") || !args.contains(&"--locked") {
        bail!("launcher source build must pass --locked to cargo build --release, got {args:?}");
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
        ov.exclude_files
            .iter()
            .any(|f| f == "scripts/validators.mts")
            && ov
                .rules
                .get("eslint/no-restricted-imports")
                .is_some_and(|v| {
                    let s = v.to_string();
                    s.contains("\"ajv\"") && s.contains("\"ajv/*\"")
                })
    });
    if !has_ajv_ban {
        bail!(".oxlintrc.json must ban ajv/ajv/* outside scripts/validators.mts via excludeFiles");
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

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    verify_oxlintrc_native_rules(&root.join(".oxlintrc.json"))?;

    let pkg_json_raw = std::fs::read_to_string(root.join("package.json"))?;
    let listed = Command::new("git")
        .args(["ls-files", "-co", "--exclude-standard", "-z"])
        .current_dir(root)
        .output()?;
    if !listed.status.success() {
        bail!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&listed.stderr)
        );
    }
    let tracked: Vec<String> = String::from_utf8(listed.stdout)?
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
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
        let is_internal_lib = (rel.starts_with("scripts/")
            || rel.starts_with("components/scripts/")
            || rel.starts_with(".claude/hooks/"))
            && !rel.ends_with(".cases.mts")
            && !rel.ends_with(".client.ts")
            && !rel.ends_with("/index.mts")
            && !rel.ends_with(".generated.mts")
            && rel != "scripts/report-types.ts"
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
fn antigravity_post_edit_accepts_single_and_multi_edit_file_payloads() -> Result<()> {
    let f = Fixture::new()?;
    let root = f.root()?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.write("src/b.ts", "export const b = 2;\n")?;
    f.init()?;
    let idx = f.codemap(&["index"], "")?;
    if !idx.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&idx.stderr));
    }

    f.write(
        "src/a.ts",
        "import { x } from './missing-single';\nexport const a = 1;\n",
    )?;
    let artifacts = TempDir::new()?;
    let single_payload = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-single",
        "artifactDirectoryPath": artifacts.path(),
        "stepIdx": 1,
        "toolCall": {
            "id": "call-1",
            "name": "edit_file",
            "args": { "Path": "src/a.ts", "Target": "1", "Replacement": "2" }
        }
    });
    let out1 = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&single_payload)?,
    )?;
    if !out1.status.success() || String::from_utf8_lossy(&out1.stdout).trim() != "{}" {
        bail!(
            "single edit_file failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out1.stdout),
            String::from_utf8_lossy(&out1.stderr)
        );
    }
    if !String::from_utf8_lossy(&out1.stderr).contains("./missing-single") {
        bail!(
            "single edit_file missed diagnostic: {}",
            String::from_utf8_lossy(&out1.stderr)
        );
    }

    f.write(
        "src/b.ts",
        "import { y } from './missing-multi';\nexport const b = 2;\n",
    )?;
    let multi_payload = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-single",
        "artifactDirectoryPath": artifacts.path(),
        "stepIdx": 2,
        "toolCall": {
            "id": "call-2",
            "name": "edit_file",
            "args": {
                "Path": "src/b.ts",
                "Edits": [
                    { "Target": "export const b = 2;", "Replacement": "export const b = 3;" }
                ]
            }
        }
    });
    let out2 = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&multi_payload)?,
    )?;
    if !out2.status.success() || String::from_utf8_lossy(&out2.stdout).trim() != "{}" {
        bail!(
            "multi edit_file failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out2.stdout),
            String::from_utf8_lossy(&out2.stderr)
        );
    }
    if !String::from_utf8_lossy(&out2.stderr).contains("./missing-multi") {
        bail!(
            "multi edit_file missed diagnostic: {}",
            String::from_utf8_lossy(&out2.stderr)
        );
    }

    let post_inv_payload = serde_json::json!({
        "hookEventName": "PostInvocation",
        "cwd": root,
        "conversationId": "conv-single",
        "artifactDirectoryPath": artifacts.path(),
        "invocationNum": 1,
        "initialNumSteps": 0
    });
    let inv_out = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&post_inv_payload)?,
    )?;
    if !inv_out.status.success() {
        bail!(
            "post-invocation failed: {}",
            String::from_utf8_lossy(&inv_out.stderr)
        );
    }
    let inv_json: serde_json::Value = serde_json::from_slice(&inv_out.stdout)?;
    let msg = inv_json
        .pointer("/injectSteps/0/systemMessage/systemMessage")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if !msg.contains("./missing-single") || !msg.contains("./missing-multi") {
        bail!("post-invocation systemMessage missed queued diagnostics: {inv_json}");
    }

    let inv_again = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&post_inv_payload)?,
    )?;
    let again_json: serde_json::Value = serde_json::from_slice(&inv_again.stdout)?;
    if again_json != serde_json::json!({}) {
        bail!("second post-invocation must drain queue and return {{}}, got {again_json}");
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

#[test]
fn rust_inline_mod_free_functions_are_functions_not_methods() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write(
        "src/lib.rs",
        "pub fn top_free() {}\npub mod inner {\n    pub fn mod_free() {}\n    pub struct Item;\n    impl Item {\n        pub fn impl_method(&self) {}\n    }\n    pub trait TraitItem {\n        fn trait_method(&self) {}\n    }\n}\n",
    )?;
    f.init()?;
    let hits: SymbolHits = f.json(&["symbols", "_"])?;
    for (name, want_kind) in [
        ("top_free", "function"),
        ("mod_free", "function"),
        ("impl_method", "method"),
        ("trait_method", "method"),
    ] {
        let found = hits
            .hits
            .iter()
            .find(|h| h.name == name)
            .ok_or_else(|| anyhow!("missing symbol {name} in {:?}", hits.hits))?;
        if found.kind != want_kind {
            bail!(
                "{name} must be classified as {want_kind}, got {}",
                found.kind
            );
        }
    }
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let self_out = Command::new(codemap_bin())
        .current_dir(repo_root)
        .args(["symbols", "lines_map_offsets", "--json"])
        .output()?;
    if !self_out.status.success() {
        bail!(
            "self-repo symbol lookup failed: {}",
            String::from_utf8_lossy(&self_out.stderr)
        );
    }
    let self_hits: SymbolHits = serde_json::from_slice(&self_out.stdout)?;
    let lmo = self_hits
        .hits
        .iter()
        .find(|h| h.name == "lines_map_offsets")
        .ok_or_else(|| anyhow!("lines_map_offsets missing from self repo"))?;
    if lmo.kind != "function" {
        bail!("lines_map_offsets must be a function, got {}", lmo.kind);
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
    for kind in <codemap::inventory::SymbolKind as strum::VariantNames>::VARIANTS {
        let hits: SymbolHits = f.json(&["symbols", "sym", "--kind", kind])?;
        if !hits.hits.is_empty() {
            emitted.insert(*kind);
        }
    }
    let missing: Vec<&str> = <codemap::inventory::SymbolKind as strum::VariantNames>::VARIANTS
        .iter()
        .copied()
        .filter(|kind| !emitted.contains(kind))
        .collect();
    if !missing.is_empty() {
        bail!("SymbolKind variants never emitted by any extractor: {missing:?}");
    }

    let schema_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("docs/_generated/tools/symbol_search.input.schema.json");
    let schema_text = std::fs::read_to_string(&schema_path)?;
    for kind in <codemap::inventory::SymbolKind as strum::VariantNames>::VARIANTS {
        let needle = format!("\"{kind}\"");
        if !schema_text.contains(&needle) {
            bail!("symbol_search.input.schema.json missing SymbolKind variant {kind}");
        }
    }
    Ok(())
}

#[test]
fn sync_file_on_manifest_or_config_re_resolves_graph() -> Result<()> {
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
fn js_workspace_with_empty_member_package_json_is_discovered() -> Result<()> {
    let f = Fixture::new()?;
    let root = f.root()?;
    f.write(
        "package.json",
        "{\"name\":\"root\",\"workspaces\":[\"packages/*\"]}\n",
    )?;
    f.write(
        "packages/shared/package.json",
        "{\"name\":\"@demo/shared\",\"main\":\"./index.ts\"}\n",
    )?;
    f.write("packages/app/src/index.ts", "export const ready = true;\n")?;
    f.init()?;
    let idx = f.codemap(&["index"], "")?;
    if !idx.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&idx.stderr));
    }

    let shared_src = "export const token = 'ok';\n";
    let app_src = "import { token } from '@demo/shared';\nexport const out = token;\n";
    f.write("packages/shared/index.ts", shared_src)?;
    f.write("packages/app/src/index.ts", app_src)?;
    let post = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-ws",
        "stepIdx": 1,
        "result": "ok",
        "toolCall": {
            "id": "call-shared",
            "name": "write_file",
            "args": {
                "Path": root.join("packages/shared/index.ts"),
                "Content": shared_src
            }
        }
    });
    let out1 = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&post)?,
    )?;
    if !out1.status.success() || !out1.stderr.is_empty() {
        bail!(
            "post-edit shared failed or emitted stderr: status={} stderr={}",
            out1.status,
            String::from_utf8_lossy(&out1.stderr)
        );
    }
    let post2 = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-ws",
        "stepIdx": 2,
        "result": "ok",
        "toolCall": {
            "id": "call-app",
            "name": "edit_file",
            "args": {
                "Path": root.join("packages/app/src/index.ts"),
                "Target": "export const ready = true;",
                "Replacement": app_src
            }
        }
    });
    let out2 = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&post2)?,
    )?;
    if !out2.status.success() || !out2.stderr.is_empty() {
        bail!(
            "post-edit app failed or emitted stderr: status={} stderr={}",
            out2.status,
            String::from_utf8_lossy(&out2.stderr)
        );
    }
    let db_path = root
        .join(".codemap")
        .join(format!("index-v{}.sqlite3", codemap::store::SCHEMA_VERSION));
    {
        let store = codemap::store::Store::open(&db_path)?;
        let target: Option<String> = store.conn().query_row(
            "SELECT i.target FROM imports i JOIN files f ON f.id = i.src WHERE f.path = 'packages/app/src/index.ts' AND i.specifier = '@demo/shared'",
            [],
            |r| r.get(0),
        )?;
        if target.as_deref() != Some("packages/shared/index.ts") {
            bail!(
                "Antigravity post-edit did not resolve @demo/shared in SQLite before subsequent query: {target:?}"
            );
        }
    }
    let ctx: FileContext = f.json(&["context", "packages/app/src/index.ts"])?;
    if !ctx
        .imports
        .iter()
        .any(|d| d.path == "packages/shared/index.ts")
    {
        bail!(
            "workspace member @demo/shared not resolved via build_js_workspaces_from_db: {:?}",
            ctx.imports
        );
    }
    Ok(())
}

#[test]
fn direct_dependents_matches_importers_and_never_exceeds_transitive() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("src/lib.rs", "pub mod child;\npub mod consumer;\n")?;
    f.write("src/child.rs", "pub fn answer() -> u32 { 42 }\n")?;
    f.write(
        "src/consumer.rs",
        "use crate::child::answer;\npub fn run() -> u32 { answer() }\n",
    )?;
    f.init()?;

    let map: RepoMap = f.json(&["map", "--limit", "50", "--max-chars", "100000"])?;
    for mf in &map.files {
        let ctx: FileContext = f.json(&["context", &mf.path])?;
        let imp: Impact = f.json(&["impact", &mf.path])?;
        if ctx.direct_dependents != mf.importers {
            bail!(
                "{}: file_context.direct_dependents ({}) != repo_map.importers ({})",
                mf.path,
                ctx.direct_dependents,
                mf.importers
            );
        }
        if ctx.direct_dependents > ctx.transitive_dependents {
            bail!(
                "{}: direct_dependents ({}) > transitive_dependents ({})",
                mf.path,
                ctx.direct_dependents,
                ctx.transitive_dependents
            );
        }
        if ctx.transitive_dependents != imp.total_dependents {
            bail!(
                "{}: file_context.transitive_dependents ({}) != impact.total_dependents ({})",
                mf.path,
                ctx.transitive_dependents,
                imp.total_dependents
            );
        }
    }

    let child_ctx: FileContext = f.json(&["context", "src/child.rs"])?;
    if child_ctx.direct_dependents != 1 || child_ctx.transitive_dependents != 1 {
        bail!(
            "src/child.rs must count only propagating consumer (not mod declaration): direct={}, transitive={}",
            child_ctx.direct_dependents,
            child_ctx.transitive_dependents
        );
    }

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let gen_out = Command::new(codemap_bin())
        .current_dir(repo_root)
        .args(["context", "src/generated.rs", "--json"])
        .output()?;
    if !gen_out.status.success() {
        bail!(
            "self-repo context failed: {}",
            String::from_utf8_lossy(&gen_out.stderr)
        );
    }
    let gen_ctx: FileContext = serde_json::from_slice(&gen_out.stdout)?;
    if gen_ctx.direct_dependents > gen_ctx.transitive_dependents {
        bail!(
            "self-repo src/generated.rs direct_dependents ({}) > transitive_dependents ({})",
            gen_ctx.direct_dependents,
            gen_ctx.transitive_dependents
        );
    }
    Ok(())
}

fn check_portable_schema_value(value: &serde_json::Value, path: &str, issues: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::Array(types)) = map.get("type") {
                issues.push(format!("{path}: nullable/multi-type array {types:?}"));
            }
            if let Some(serde_json::Value::String(fmt)) = map.get("format")
                && matches!(
                    fmt.as_str(),
                    "uint"
                        | "uint8"
                        | "uint16"
                        | "uint32"
                        | "uint64"
                        | "int"
                        | "int32"
                        | "int64"
                        | "double"
                        | "float"
                )
            {
                issues.push(format!("{path}: non-standard JSON Schema format {fmt:?}"));
            }
            for (k, v) in map {
                check_portable_schema_value(v, &format!("{path}.{k}"), issues);
            }
        }
        serde_json::Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                check_portable_schema_value(item, &format!("{path}[{idx}]"), issues);
            }
        }
        _ => {}
    }
}

#[test]
fn mcp_tool_schemas_have_no_nullable_type_arrays_or_nonstandard_formats() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    let responses = mcp_exchange(
        &f,
        &[
            mcp_init_request(1, "portable-schema-test"),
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
    let mut issues = Vec::new();
    for tool in &list.tools {
        let name = tool.name.as_ref();
        check_portable_schema_value(
            &serde_json::Value::Object(tool.input_schema.as_ref().clone()),
            &format!("{name}.inputSchema"),
            &mut issues,
        );
        if let Some(output) = &tool.output_schema {
            check_portable_schema_value(
                &serde_json::Value::Object(output.as_ref().clone()),
                &format!("{name}.outputSchema"),
                &mut issues,
            );
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for rel in [
        "docs/_generated/config.schema.json",
        "schemas/reports/visual-widgets.schema.json",
    ] {
        let val: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.join(rel))?)?;
        check_portable_schema_value(&val, rel, &mut issues);
    }
    if !issues.is_empty() {
        bail!(
            "non-portable JSON Schema constructs:\n{}",
            issues.join("\n")
        );
    }
    Ok(())
}

#[test]
fn rust_macro_export_and_inline_mod_skeleton_match_spec() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write(
        "src/lib.rs",
        "#[macro_export]\nmacro_rules! pub_mac { () => {}; }\nmacro_rules! priv_mac { () => {}; }\npub mod inline_m {\n    pub fn nested_fn() {}\n}\n",
    )?;
    f.init()?;
    let ctx: FileContext = f.json(&["context", "src/lib.rs"])?;
    let pub_mac = ctx
        .symbols
        .iter()
        .find(|s| s.name == "pub_mac")
        .ok_or_else(|| anyhow!("missing pub_mac"))?;
    let priv_mac = ctx
        .symbols
        .iter()
        .find(|s| s.name == "priv_mac")
        .ok_or_else(|| anyhow!("missing priv_mac"))?;
    if !pub_mac.exported || priv_mac.exported {
        bail!(
            "unexpected macro export flags: pub_mac={}, priv_mac={}",
            pub_mac.exported,
            priv_mac.exported
        );
    }
    let map: RepoMap = f.json(&["map"])?;
    let lib = map
        .files
        .iter()
        .find(|m| m.path == "src/lib.rs")
        .ok_or_else(|| anyhow!("missing src/lib.rs in map"))?;
    if !lib.skeleton.contains("pub_mac") || !lib.skeleton.contains("pub mod inline_m") {
        bail!(
            "expected exported macro and inline mod header in skeleton: {}",
            lib.skeleton
        );
    }
    if lib.skeleton.contains("nested_fn") {
        bail!(
            "nested inline mod items must stay excluded from top-level skeleton: {}",
            lib.skeleton
        );
    }
    Ok(())
}

#[test]
fn go_work_behavior_matches_project_info_documentation() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.work", "go 1.24\n\nuse ./app\n")?;
    f.write("app/go.mod", "module example.com/app\n\ngo 1.24\n")?;
    f.write("app/main.go", "package main\nfunc main() {}\n")?;
    f.init()?;
    let info: ProjectInfo = f.json(&["project"])?;
    let work = info
        .manifests
        .iter()
        .find(|m| m.path == "go.work")
        .ok_or_else(|| {
            anyhow!(
                "expected go.work in project manifests: {:?}",
                info.manifests
            )
        })?;
    if work.error.is_some() || work.members != vec!["app".to_string()] {
        bail!("expected go.work to parse with members [\"app\"]: {work:?}");
    }
    if !info
        .manifests
        .iter()
        .any(|m| m.path == "app/go.mod" && m.error.is_none())
    {
        bail!("expected app/go.mod to parse cleanly: {:?}", info.manifests);
    }
    let doc = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/_generated/tools/_project_info.md"),
    )?;
    if !doc.contains("go.work") {
        bail!("_project_info.md must advertise supported go.work: {doc}");
    }
    Ok(())
}

#[test]
fn go_work_use_and_replace_decide_workspace_import_targets() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "go.work",
        "go 1.24\n\nuse (\n\t./app\n\t./lib\n)\n\nreplace example.com/shared => ./lib_v2\n",
    )?;
    f.write(
        "app/go.mod",
        "module example.com/app\n\ngo 1.24\n\nreplace example.com/shared => ../lib_v1\n",
    )?;
    f.write(
        "app/main.go",
        "package main\n\nimport (\n\t\"example.com/lib/util\"\n\t\"example.com/shared/api\"\n\t\"example.com/unused/pkg\"\n)\n\nfunc main() {\n\tutil.Run()\n\tapi.Call()\n\tpkg.Ignored()\n}\n",
    )?;
    f.write("lib/go.mod", "module example.com/lib\n\ngo 1.24\n")?;
    f.write("lib/util/util.go", "package util\n\nfunc Run() {}\n")?;
    f.write("lib_v1/go.mod", "module example.com/shared\n\ngo 1.24\n")?;
    f.write("lib_v1/api/api.go", "package api\n\nfunc Call() {}\n")?;
    f.write("lib_v2/go.mod", "module example.com/shared\n\ngo 1.24\n")?;
    f.write("lib_v2/api/api.go", "package api\n\nfunc Call() {}\n")?;
    f.write("unused/go.mod", "module example.com/unused\n\ngo 1.24\n")?;
    f.write("unused/pkg/pkg.go", "package pkg\n\nfunc Ignored() {}\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let ctx: FileContext = f.json(&["context", "app/main.go"])?;
    if !ctx.imports.iter().any(|i| i.path == "lib/util/util.go") {
        bail!(
            "expected go.work use module edge to lib/util/util.go: {:?}",
            ctx.imports
        );
    }
    if !ctx.imports.iter().any(|i| i.path == "lib_v2/api/api.go") {
        bail!(
            "expected go.work replace edge to lib_v2/api/api.go: {:?}",
            ctx.imports
        );
    }
    if ctx.imports.iter().any(|i| i.path == "lib_v1/api/api.go") {
        bail!(
            "go.work replace must override go.mod replace to lib_v1: {:?}",
            ctx.imports
        );
    }
    if ctx.imports.iter().any(|i| i.path == "unused/pkg/pkg.go") {
        bail!(
            "module omitted from go.work use must not resolve as a workspace module: {:?}",
            ctx.imports
        );
    }
    if !ctx
        .external_imports
        .iter()
        .any(|ext| ext == "example.com/unused/pkg")
    {
        bail!(
            "module omitted from go.work use must be external: {:?}",
            ctx.external_imports
        );
    }

    let broken = Fixture::new()?;
    broken.write("go.work", "use (\n")?;
    broken.write("app/go.mod", "module example.com/app\n\ngo 1.24\n")?;
    broken.write("app/main.go", "package main\n\nfunc main() {}\n")?;
    broken.init()?;
    broken.commit_all("Ada", "initial")?;
    let diag: Diagnostics = broken.json(&["diagnostics"])?;
    if !diag
        .index_notes
        .iter()
        .any(|n| n.starts_with("go.work files that could not be read") && n.contains("go.work: "))
    {
        bail!(
            "expected unreadable go.work index note: {:?}",
            diag.index_notes
        );
    }
    Ok(())
}

#[test]
fn rust_inline_module_path_attribute_resolves_nested_mods() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("src/lib.rs", "mod a;\n")?;
    f.write("src/a/mod.rs", "mod b;\n")?;
    f.write(
        "src/a/b.rs",
        "#[path = \"thread_files\"]\nmod thread {\n    #[path = \"tls.rs\"]\n    mod local_data;\n    mod plain_child;\n}\n",
    )?;
    f.write("src/a/thread_files/tls.rs", "pub fn tls() {}\n")?;
    f.write("src/a/thread_files/plain_child.rs", "pub fn child() {}\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let ctx: FileContext = f.json(&["context", "src/a/b.rs"])?;
    for want in [
        "src/a/thread_files/tls.rs",
        "src/a/thread_files/plain_child.rs",
    ] {
        if !ctx.imports.iter().any(|i| i.path == want) {
            bail!(
                "expected inline #[path] mod edge to {want}: {:?}",
                ctx.imports
            );
        }
    }
    Ok(())
}

#[test]
fn file_context_tests_excludes_unimported_same_stem_test_and_schema_matches() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/foo.ts", "export const value = 1;\n")?;
    f.write(
        "src/foo.test.ts",
        "import { test } from 'node:test';\ntest('unlinked', () => {});\n",
    )?;
    f.write(
        "src/linked.test.ts",
        "import { test } from 'node:test';\nimport { value } from './foo';\ntest('linked', () => { void value; });\n",
    )?;
    f.init()?;
    let ctx: FileContext = f.json(&["context", "src/foo.ts"])?;
    if ctx.tests.iter().any(|t| t == "src/foo.test.ts") {
        bail!(
            "unimported same-stem src/foo.test.ts must not appear in tests: {:?}",
            ctx.tests
        );
    }
    if !ctx.tests.iter().any(|t| t == "src/linked.test.ts") {
        bail!(
            "importing test src/linked.test.ts must appear in tests: {:?}",
            ctx.tests
        );
    }
    let schema = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("docs/_generated/tools/file_context.output.schema.json"),
    )?;
    if schema.contains("same stem") {
        bail!("file_context.output.schema.json still claims same-stem test matching");
    }
    Ok(())
}

#[test]
fn ts_import_type_propagates_to_impact_but_excluded_from_cycles() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/a.ts",
        "import type { B } from './b';\nexport type A = { b?: B };\n",
    )?;
    f.write(
        "src/b.ts",
        "import { type A } from './a';\nexport type B = { a?: A };\n",
    )?;
    f.init()?;
    let diag: Diagnostics = f.json(&["diagnostics"])?;
    if !diag.import_cycles.is_empty() {
        bail!(
            "type-only imports must be excluded from cycles: {:?}",
            diag.import_cycles
        );
    }
    let imp: Impact = f.json(&["impact", "src/b.ts"])?;
    if imp.total_dependents != 1 || !imp.dependents.iter().any(|d| d.path == "src/a.ts") {
        bail!(
            "type-only imports must still propagate into impact blast radius: {:?}",
            imp
        );
    }
    Ok(())
}

#[test]
fn go_test_detection_uses_filename_suffix() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.mod", "module example.com/demo\n\ngo 1.24\n")?;
    f.write(
        "pkg/core/core.go",
        "package core\nfunc Value() int { return 1 }\n",
    )?;
    f.write(
        "pkg/prod/fake.go",
        "package prod\nimport (\n    \"testing\"\n    \"example.com/demo/pkg/core\"\n)\nfunc TestNotATestFile(t *testing.T) { _ = core.Value() }\n",
    )?;
    f.write(
        "pkg/real/real_test.go",
        "package real\nimport (\n    \"testing\"\n    \"example.com/demo/pkg/core\"\n)\nfunc TestReal(t *testing.T) { _ = core.Value() }\n",
    )?;
    f.init()?;
    let ctx: FileContext = f.json(&["context", "pkg/core/core.go"])?;
    if ctx.tests != vec!["pkg/real/real_test.go".to_string()] {
        bail!(
            "Go test detection must rely on *_test.go filename suffix, got {:?}",
            ctx.tests
        );
    }
    Ok(())
}

#[test]
fn diagnostics_schema_fields_are_documented() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let schema: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(
        root.join("docs/_generated/tools/diagnostics.output.schema.json"),
    )?)?;
    let props = schema
        .as_object()
        .and_then(|o| o.get("properties"))
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| anyhow!("diagnostics.output.schema.json missing properties"))?;
    let desc = std::fs::read_to_string(root.join("docs/_generated/tools/_diagnostics.md"))?;
    let missing: Vec<&str> = props
        .keys()
        .map(String::as_str)
        .filter(|key| !matches!(*key, "path_prefix" | "truncated"))
        .filter(|key| !desc.contains(key))
        .collect();
    if !missing.is_empty() {
        bail!("_diagnostics.md omits Diagnostics output fields: {missing:?}");
    }
    Ok(())
}

#[test]
fn no_untyped_json_get_in_src() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let listed = Command::new("git")
        .args(["ls-files", "-z", "src/"])
        .current_dir(root)
        .output()?;
    if !listed.status.success() {
        bail!("git ls-files src/ failed");
    }
    let mut violations = Vec::new();
    for rel in String::from_utf8(listed.stdout)?
        .split('\0')
        .filter(|p| p.ends_with(".rs"))
    {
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let listed = Command::new("git")
        .args(["ls-files", "-co", "--exclude-standard", "-z"])
        .current_dir(root)
        .output()?;
    if !listed.status.success() {
        bail!("git ls-files -z failed");
    }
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
    for rel in String::from_utf8(listed.stdout)?
        .split('\0')
        .filter(|p| !p.is_empty())
    {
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
fn claude_rules_match_codemap_boundaries_and_settings() -> Result<()> {
    #[derive(Deserialize)]
    struct ClaudeSettings {
        permissions: Option<serde_json::Value>,
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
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
    let settings: ClaudeSettings = serde_json::from_str(&std::fs::read_to_string(
        root.join(".claude/settings.json"),
    )?)?;
    let hooks_rule = std::fs::read_to_string(root.join(".claude/rules/hooks.md"))?;
    let claims_no_permissions_deny = hooks_rule.contains("no `permissions.deny` block");
    if settings.permissions.is_none() && !claims_no_permissions_deny {
        issues.push(
            ".claude/rules/hooks.md must reflect that .claude/settings.json declares no `permissions.deny` block".to_string(),
        );
    }
    if settings.permissions.is_some() && claims_no_permissions_deny {
        issues.push(
            ".claude/rules/hooks.md claims no `permissions.deny` block, but .claude/settings.json has permissions".to_string(),
        );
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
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
        let is_launcher =
            path == "scripts/codemap" || path.ends_with("/ast-codemap/scripts/codemap");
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
    struct CargoManifest {
        package: CargoPackage,
        #[serde(default)]
        dependencies: std::collections::BTreeMap<String, DepSpec>,
        lints: Option<toml::Value>,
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

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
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
    if fuzz_manifest.lints.is_none() || fuzz_manifest.lints != root_manifest.lints {
        issues.push("fuzz/Cargo.toml [lints] must match root Cargo.toml [lints]".to_string());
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

#[test]
fn session_start_tailors_guidance_per_agent_and_formats_hubs() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/leaf.ts", "export const leaf = 1;\n")?;
    f.write(
        "src/core.ts",
        "import { leaf } from './leaf';\nexport const core = leaf;\n",
    )?;
    f.write(
        "src/a.ts",
        "import { core } from './core';\nexport const a = core;\n",
    )?;
    f.write(
        "src/b.ts",
        "import { core } from './core';\nexport const b = core;\n",
    )?;
    f.write(
        "src/c.ts",
        "import { core } from './core';\nexport const c = core;\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "init")?;
    f.write("src/dirty.ts", "export const dirty = 1;\n")?;
    let root = f.root()?;

    let claude_out = f
        .claude_hook("session-start", &claude_session_start(&root, "s-agent"))?
        .ok_or_else(|| anyhow!("missing claude session-start output"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(claude_ss)) =
        claude_out.hook_specific_output
    else {
        bail!("expected SessionStartHookSpecificOutput");
    };
    let claude_ctx = claude_ss.additional_context.unwrap_or_default();
    if !claude_ctx.contains("over Grep/Glob") || !claude_ctx.contains("use the LSP tool") {
        bail!("Claude SessionStart should reference Grep/Glob and LSP tool: {claude_ctx}");
    }
    if claude_ctx.contains("1 importers") || claude_ctx.contains("1 files have uncommitted") {
        bail!("SessionStart must use singular grammar for count 1: {claude_ctx}");
    }
    if !claude_ctx.contains("src/core.ts (3 importers), src/leaf.ts (1 importer)") {
        bail!("Most depended-on files must sort by direct importer count descending: {claude_ctx}");
    }
    if !claude_ctx.contains("1 file has uncommitted changes:") {
        bail!("SessionStart should use singular uncommitted-changes phrasing: {claude_ctx}");
    }

    let codex_in = SessionStartCommandInput {
        cwd: root.display().to_string(),
        hook_event_name: SessionStartCommandInputHookEventName::SessionStart,
        model: "gpt-5.4".to_string(),
        permission_mode: SessionStartCommandInputPermissionMode::Default,
        session_id: "thr-agent".to_string(),
        source: SessionStartCommandInputSource::Startup,
        transcript_path: codex_session_start_input::NullableString(None),
    };
    let codex_raw = f.codemap(
        &["hook", "--agent", "codex", "session-start"],
        &serde_json::to_string(&codex_in)?,
    )?;
    if !codex_raw.status.success() {
        bail!(
            "codex session-start failed: {}",
            String::from_utf8_lossy(&codex_raw.stderr)
        );
    }
    let codex_out: SessionStartCommandOutput = serde_json::from_slice(&codex_raw.stdout)?;
    let codex_ctx = codex_out
        .hook_specific_output
        .and_then(|h| h.additional_context)
        .unwrap_or_default();
    if codex_ctx.contains("Grep/Glob") || codex_ctx.contains("use the LSP tool") {
        bail!("Codex SessionStart must not reference Claude-only tools: {codex_ctx}");
    }

    let agy_raw = f.codemap(
        &["hook", "--agent", "antigravity", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "SessionStart",
            "cwd": root,
            "conversationId": "conv-agent"
        }))?,
    )?;
    if !agy_raw.status.success() {
        bail!(
            "antigravity session-start failed: {}",
            String::from_utf8_lossy(&agy_raw.stderr)
        );
    }
    let agy_text = String::from_utf8(agy_raw.stdout)?;
    if agy_text.contains("additionalContext") {
        bail!("Antigravity SessionStart must never emit additionalContext: {agy_text}");
    }
    let agy_out: AntigravitySessionStartOutput = serde_json::from_str(&agy_text)?;
    let agy_ctx = agy_out
        .inject_steps
        .first()
        .and_then(|s| match s {
            AntigravityInjectStep::SystemMessage(msg) => Some(msg.system_message.as_str()),
            AntigravityInjectStep::UserMessage(_) | AntigravityInjectStep::ErrorMessage(_) => None,
        })
        .unwrap_or_default();
    if agy_ctx.contains("Grep/Glob") || agy_ctx.contains("use the LSP tool") {
        bail!("Antigravity SessionStart must not reference Claude-only tools: {agy_ctx}");
    }
    if agy_ctx.contains("1 importers")
        || !agy_ctx.contains("src/core.ts (3 importers), src/leaf.ts (1 importer)")
    {
        bail!("Antigravity SessionStart hub formatting mismatch: {agy_ctx}");
    }
    Ok(())
}

#[test]
fn antigravity_post_edit_errors_queue_for_post_invocation_with_typed_output() -> Result<()> {
    let f = Fixture::new()?;
    let root = f.root()?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.init()?;
    let artifacts = TempDir::new()?;

    let bad_edit = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-err",
        "rootConversationId": "conv-err",
        "artifactDirectoryPath": artifacts.path(),
        "stepIdx": 1,
        "result": "edited",
        "toolCall": {
            "id": "call-bad",
            "name": "edit_file",
            "args": { "Target": "1", "Replacement": "2" }
        }
    });
    let out = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&bad_edit)?,
    )?;
    if !out.status.success() {
        bail!(
            "Antigravity post-edit must exit 0: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let stdout_text = String::from_utf8(out.stdout)?;
    if stdout_text.trim() != "{}" || stdout_text.contains("additionalContext") {
        bail!("Antigravity post-edit must emit strict empty JSON object, got: {stdout_text}");
    }
    let parsed_post: AntigravityPostToolUseOutput = serde_json::from_str(&stdout_text)?;
    if parsed_post.overwrite_result.is_some() {
        bail!("Antigravity post-edit error must not overwrite tool result");
    }

    let inv_out = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-err",
            "rootConversationId": "conv-err",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 0
        }))?,
    )?;
    if !inv_out.status.success() {
        bail!(
            "Antigravity post-invocation failed: {}",
            String::from_utf8_lossy(&inv_out.stderr)
        );
    }
    let inv_parsed: AntigravityPostInvocationOutput = serde_json::from_slice(&inv_out.stdout)?;
    let msg = inv_parsed
        .inject_steps
        .first()
        .and_then(|s| match s {
            AntigravityInjectStep::SystemMessage(m) => Some(m.system_message.as_str()),
            AntigravityInjectStep::UserMessage(_) | AntigravityInjectStep::ErrorMessage(_) => None,
        })
        .unwrap_or_default();
    if !msg.contains("codemap hook failed:") {
        bail!("PostInvocation must deliver queued PostEdit failure to agent, got: {inv_parsed:?}");
    }

    let malformed_tool_call = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-fallback",
        "rootConversationId": "conv-fallback",
        "artifactDirectoryPath": artifacts.path(),
        "stepIdx": 2,
        "toolCall": "schema-drift"
    });
    let fallback_out = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&malformed_tool_call)?,
    )?;
    if !fallback_out.status.success() || String::from_utf8(fallback_out.stdout)?.trim() != "{}" {
        bail!("Antigravity post-edit fallback must still exit 0 with {{}}");
    }
    let fallback_inv = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-fallback",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 2,
            "initialNumSteps": 1
        }))?,
    )?;
    if !fallback_inv.status.success() {
        bail!("Antigravity fallback post-invocation failed");
    }
    let fallback_parsed: AntigravityPostInvocationOutput =
        serde_json::from_slice(&fallback_inv.stdout)?;
    let fallback_msg = fallback_parsed
        .inject_steps
        .first()
        .and_then(|s| match s {
            AntigravityInjectStep::SystemMessage(m) => Some(m.system_message.as_str()),
            AntigravityInjectStep::UserMessage(_) | AntigravityInjectStep::ErrorMessage(_) => None,
        })
        .unwrap_or_default();
    if !fallback_msg.contains("codemap hook failed:") {
        bail!(
            "AntigravityCommonInput fallback must queue toolCall parse errors, got: {fallback_parsed:?}"
        );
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
        bail!("Claude post-edit must exit nonzero on invalid input so onFailure: block triggers");
    }
    let bad_codex_post = f.codemap(&["hook", "--agent", "codex", "post-edit"], "{not json")?;
    if bad_codex_post.status.success() {
        bail!("Codex post-edit must exit nonzero on invalid input so onFailure: block triggers");
    }
    Ok(())
}

#[test]
fn shipped_hook_manifest_commands_execute_offline_end_to_end() -> Result<()> {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let parse_codemap_args = |cmd: &str| -> Result<Vec<String>> {
        let tokens: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
        if tokens.len() < 2 {
            bail!("expected codemap invocation with args, got: {cmd}");
        }
        Ok(tokens[1..].to_vec())
    };

    let f = typescript()?;
    let root = f.root()?;
    let artifacts = TempDir::new()?;

    let claude: ClaudePluginHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        repo_root.join("claude/ast-codemap/hooks/hooks.json"),
    )?)?;
    let claude_args = |event: &str, matcher: Option<&str>| -> Result<Vec<String>> {
        let groups = claude
            .hooks
            .get(event)
            .ok_or_else(|| anyhow!("missing Claude event {event}"))?;
        let group = groups
            .iter()
            .find(|g| g.matcher.as_deref() == matcher)
            .ok_or_else(|| anyhow!("missing Claude {event} matcher {matcher:?}"))?;
        let entry = group
            .hooks
            .first()
            .ok_or_else(|| anyhow!("empty Claude {event} hooks"))?;
        let ClaudePluginHooksManifestHooksValueItemHooksItem::Command { args, .. } = entry else {
            bail!("expected command handler for Claude {event}");
        };
        Ok(args.clone())
    };
    let claude_ss_args = claude_args("SessionStart", None)?;
    let claude_ss_refs: Vec<&str> = claude_ss_args.iter().map(String::as_str).collect();
    let claude_ss = f.codemap(
        &claude_ss_refs,
        &serde_json::to_string(&claude_session_start(&root, "s-pipe"))?,
    )?;
    if !claude_ss.status.success() {
        bail!(
            "Claude manifest SessionStart failed: {}",
            String::from_utf8_lossy(&claude_ss.stderr)
        );
    }
    let _: SyncHookJsonOutput = serde_json::from_slice(&claude_ss.stdout)?;

    let claude_post_group = claude
        .hooks
        .get("PostToolUse")
        .and_then(|groups| {
            groups.iter().find(|g| {
                g.matcher.as_deref() == Some("Edit|Write|NotebookEdit|Bash|PowerShell|Monitor|REPL")
            })
        })
        .ok_or_else(|| anyhow!("missing Claude PostToolUse matcher with REPL"))?;
    let claude_post_entry = claude_post_group
        .hooks
        .first()
        .ok_or_else(|| anyhow!("empty Claude PostToolUse hooks"))?;
    let ClaudePluginHooksManifestHooksValueItemHooksItem::McpTool {
        server,
        tool,
        on_failure,
        ..
    } = claude_post_entry
    else {
        bail!("expected mcp_tool handler for Claude PostToolUse");
    };
    if server != "plugin:ast-codemap:ast-codemap"
        || tool != "hook_evaluate"
        || *on_failure != Some(ClaudePluginHooksManifestHooksValueItemHooksItemOnFailure::Block)
    {
        bail!("unexpected Claude PostToolUse mcp_tool config: {claude_post_entry:?}");
    }
    let claude_bad = f.codemap(&["hook", "post-edit"], "{invalid")?;
    if claude_bad.status.success() {
        bail!("Claude post-edit must fail nonzero on invalid input");
    }

    let codex: CodexPluginHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        repo_root.join("codex/ast-codemap/hooks/hooks.json"),
    )?)?;
    let codex_args = |groups: &[MatcherGroup], matcher: Option<&str>| -> Result<Vec<String>> {
        let group = groups
            .iter()
            .find(|g| g.matcher.as_deref() == matcher)
            .ok_or_else(|| anyhow!("missing Codex matcher {matcher:?}"))?;
        let entry = group
            .hooks
            .first()
            .ok_or_else(|| anyhow!("empty Codex hooks for {matcher:?}"))?;
        let HookHandlerConfig::Command { command, .. } = entry else {
            bail!("expected command handler for Codex {matcher:?}");
        };
        parse_codemap_args(command)
    };
    let codex_ss_args = codex_args(&codex.hooks.session_start, None)?;
    let codex_ss_refs: Vec<&str> = codex_ss_args.iter().map(String::as_str).collect();
    let codex_ss_in = SessionStartCommandInput {
        cwd: root.display().to_string(),
        hook_event_name: SessionStartCommandInputHookEventName::SessionStart,
        model: "gpt-5.4".to_string(),
        permission_mode: SessionStartCommandInputPermissionMode::Default,
        session_id: "thr-pipe".to_string(),
        source: SessionStartCommandInputSource::Startup,
        transcript_path: codex_session_start_input::NullableString(None),
    };
    let codex_ss = f.codemap(&codex_ss_refs, &serde_json::to_string(&codex_ss_in)?)?;
    if !codex_ss.status.success() {
        bail!("Codex manifest SessionStart failed");
    }
    let _: SessionStartCommandOutput = serde_json::from_slice(&codex_ss.stdout)?;

    f.write(
        "src/ui/view.ts",
        "import { query } from \"../db/query\";\nimport { broken } from \"./never-existed\";\nexport const view = [query, broken];\n",
    )?;
    let codex_post_args = codex_args(&codex.hooks.post_tool_use, Some("apply_patch"))?;
    let codex_post_refs: Vec<&str> = codex_post_args.iter().map(String::as_str).collect();
    let codex_post_in = PostToolUseCommandInput {
        agent_id: None,
        agent_type: None,
        cwd: root.display().to_string(),
        hook_event_name: PostToolUseCommandInputHookEventName::PostToolUse,
        model: "gpt-5.4".to_string(),
        parent_tool_use_id: None,
        permission_mode: PostToolUseCommandInputPermissionMode::Default,
        session_id: "thr-pipe".to_string(),
        tool_input: serde_json::json!({
            "command": "*** Begin Patch\n*** Update File: src/ui/view.ts\n*** End Patch\n"
        }),
        tool_name: "apply_patch".to_string(),
        tool_response: serde_json::json!({"ok": true}),
        tool_target_is_remote: Some(false),
        tool_use_id: "call-pipe".to_string(),
        transcript_path: codex_post_tool_use_input::NullableString(None),
        turn_id: "turn-pipe".to_string(),
        workspace_cwd: Some(root.display().to_string()),
    };
    let codex_post = f.codemap(&codex_post_refs, &serde_json::to_string(&codex_post_in)?)?;
    if !codex_post.status.success() {
        bail!("Codex manifest PostToolUse failed");
    }
    let codex_post_parsed: PostToolUseCommandOutput = serde_json::from_slice(&codex_post.stdout)?;
    let codex_post_ctx = codex_post_parsed
        .hook_specific_output
        .and_then(|h| h.additional_context)
        .unwrap_or_default();
    if !codex_post_ctx.contains("./never-existed") {
        bail!("Codex manifest PostToolUse missed broken import: {codex_post_ctx}");
    }
    let codex_bad = f.codemap(&codex_post_refs, "{invalid")?;
    if codex_bad.status.success() {
        bail!("Codex manifest PostToolUse must fail nonzero on invalid input");
    }

    let agy: AntigravityHooksManifest = serde_json::from_str(&std::fs::read_to_string(
        repo_root.join("antigravity/ast-codemap/hooks.json"),
    )?)?;
    let agy_post_cmd = agy
        .0
        .values()
        .flat_map(|spec| &spec.post_tool_use)
        .find(|g| g.matcher == "edit_file")
        .and_then(|g| g.hooks.first())
        .map(|h| h.command.as_str())
        .ok_or_else(|| anyhow!("missing Antigravity edit_file PostToolUse hook"))?;
    let agy_inv_cmd = agy
        .0
        .values()
        .flat_map(|spec| &spec.post_invocation)
        .next()
        .map(|h| h.command.as_str())
        .ok_or_else(|| anyhow!("missing Antigravity PostInvocation hook"))?;
    let agy_post_args = parse_codemap_args(agy_post_cmd)?;
    let agy_post_refs: Vec<&str> = agy_post_args.iter().map(String::as_str).collect();
    let agy_inv_args = parse_codemap_args(agy_inv_cmd)?;
    let agy_inv_refs: Vec<&str> = agy_inv_args.iter().map(String::as_str).collect();

    f.write(
        "src/ui/view.ts",
        "import { query } from \"../db/query\";\nimport { broken } from \"./never-existed\";\nimport { agyBroken } from \"./agy-missing\";\nexport const view = [query, broken, agyBroken];\n",
    )?;
    let agy_post = f.codemap(
        &agy_post_refs,
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostToolUse",
            "cwd": root,
            "conversationId": "conv-pipe",
            "rootConversationId": "conv-pipe",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 1,
            "result": "ok",
            "toolCall": {
                "id": "call-agy",
                "name": "edit_file",
                "args": { "Path": "src/ui/view.ts", "Target": "a", "Replacement": "b" }
            }
        }))?,
    )?;
    if !agy_post.status.success() {
        bail!("Antigravity manifest PostToolUse failed");
    }
    let _: AntigravityPostToolUseOutput = serde_json::from_slice(&agy_post.stdout)?;
    let agy_inv = f.codemap(
        &agy_inv_refs,
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-pipe",
            "rootConversationId": "conv-pipe",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 1
        }))?,
    )?;
    if !agy_inv.status.success() {
        bail!("Antigravity manifest PostInvocation failed");
    }
    let agy_inv_parsed: AntigravityPostInvocationOutput = serde_json::from_slice(&agy_inv.stdout)?;
    let agy_inv_msg = agy_inv_parsed
        .inject_steps
        .first()
        .and_then(|s| match s {
            AntigravityInjectStep::SystemMessage(m) => Some(m.system_message.as_str()),
            AntigravityInjectStep::UserMessage(_) | AntigravityInjectStep::ErrorMessage(_) => None,
        })
        .unwrap_or_default();
    if !agy_inv_msg.contains("./agy-missing") {
        bail!("Antigravity manifest PostInvocation missed queued diagnostic: {agy_inv_parsed:?}");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn mcp_survives_deleted_process_cwd() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/b.ts", "export const b = 1;\n")?;
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nexport const a = b;\n",
    )?;
    f.commit_all("Ada", "init")?;
    f.init()?;
    let transient = TempDir::new()?;
    let transient_dir = transient.path().join("ephemeral-plugin-root");
    std::fs::create_dir_all(&transient_dir)?;

    let mut cmd = Command::new(codemap_bin());
    f.isolate(&mut cmd);
    cmd.current_dir(&transient_dir)
        .env("PLUGIN_ROOT", &transient_dir)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("mcp child has no stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("mcp child has no stdout"))?;
    let mut reader = BufReader::new(stdout);

    let init_req = ClientJsonRpcMessage::request(
        ClientRequest::InitializeRequest(InitializeRequest::new(InitializeRequestParams::new(
            ClientCapabilities::default(),
            Implementation::new("test", "0"),
        ))),
        RequestId::Number(1),
    );
    writeln!(stdin, "{}", serde_json::to_string(&init_req)?)?;
    stdin.flush()?;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let init_reply: ServerJsonRpcMessage = serde_json::from_str(&line)?;
    if !matches!(
        init_reply,
        ServerJsonRpcMessage::Response(JsonRpcResponse {
            result: ServerResult::InitializeResult(_),
            ..
        })
    ) {
        bail!("unexpected initialize reply: {init_reply:?}");
    }
    let initialized = ClientJsonRpcMessage::notification(
        ClientNotification::InitializedNotification(InitializedNotification::default()),
    );
    writeln!(stdin, "{}", serde_json::to_string(&initialized)?)?;
    stdin.flush()?;

    std::fs::remove_dir_all(&transient_dir)?;

    let mut args = JsonObject::new();
    args.insert(
        "repo".to_string(),
        serde_json::Value::String(f.root()?.display().to_string()),
    );
    args.insert(
        "path".to_string(),
        serde_json::Value::String("src/b.ts".to_string()),
    );
    let call_req = ClientJsonRpcMessage::request(
        ClientRequest::CallToolRequest(CallToolRequest::new(
            CallToolRequestParams::new("file_context").with_arguments(args),
        )),
        RequestId::Number(2),
    );
    writeln!(stdin, "{}", serde_json::to_string(&call_req)?)?;
    stdin.flush()?;

    line.clear();
    reader.read_line(&mut line)?;
    drop(stdin);
    let status = child.wait()?;
    if !status.success() {
        bail!("mcp server exited non-zero after deleted CWD: {status}");
    }
    let reply: ServerJsonRpcMessage = serde_json::from_str(&line)?;
    let ServerJsonRpcMessage::Response(JsonRpcResponse {
        result:
            ServerResult::CallToolResult(CallToolResult {
                structured_content: Some(val),
                is_error,
                ..
            }),
        ..
    }) = reply
    else {
        bail!("unexpected CallToolResult after deleted CWD: {reply:?}");
    };
    if is_error == Some(true) {
        bail!("file_context failed after deleted CWD: {val}");
    }
    let fc: FileContext = serde_json::from_value(val)?;
    if fc.path != "src/b.ts" || fc.direct_dependents != 1 {
        bail!("unexpected file_context after deleted CWD: {fc:?}");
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
    })?;
    let out = f.codemap(&["hook", "--agent", "codex", "post-edit"], &payload)?;
    if !out.status.success() {
        bail!(
            "codex post-edit failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let parsed: PostToolUseCommandOutput = serde_json::from_slice(&out.stdout)?;
    let ctx = parsed
        .hook_specific_output
        .and_then(|h| h.additional_context)
        .unwrap_or_default();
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

#[test]
fn antigravity_invalid_config_surfaces_without_artifact_dir() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.commit_all("Ada", "init")?;
    f.init()?;
    f.write(".codemap.toml", "not valid toml = [\n")?;

    let root = f.root()?;
    let post = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostToolUse",
            "cwd": root,
            "conversationId": "conv-no-art",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-1",
                "name": "write_file",
                "args": { "Path": ".codemap.toml", "Content": "not valid toml = [\n" }
            }
        }))?,
    )?;
    if !post.status.success() {
        bail!("antigravity post-edit failed on invalid config");
    }
    let inv = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-no-art",
            "invocationNum": 1,
            "initialNumSteps": 1
        }))?,
    )?;
    if !inv.status.success() {
        bail!("antigravity post-invocation failed on invalid config");
    }
    let parsed: AntigravityPostInvocationOutput = serde_json::from_slice(&inv.stdout)?;
    let msg = parsed
        .inject_steps
        .first()
        .and_then(|s| match s {
            AntigravityInjectStep::SystemMessage(m) => Some(m.system_message.as_str()),
            AntigravityInjectStep::UserMessage(_) | AntigravityInjectStep::ErrorMessage(_) => None,
        })
        .unwrap_or_default();
    if !msg.contains("codemap configuration error") {
        bail!("antigravity lost InvalidConfig without artifactDirectoryPath: {parsed:?}");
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
        .index_notes
        .iter()
        .any(|n| n.contains("history walk capped at 2 commits"))
    {
        bail!(
            "capped full build missing history_note: {:?}",
            d1.index_notes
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
        .index_notes
        .iter()
        .any(|n| n.contains("history walk capped at 2 commits"))
    {
        bail!(
            "incremental update erased capped history_note: {:?}",
            d2.index_notes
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

#[cfg(unix)]
#[test]
fn launcher_refuses_unset_home_and_rebuilds_on_manifest_schema_change() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let plugin = TempDir::new()?;
    std::fs::create_dir_all(plugin.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &plugin.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        plugin.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::write(
        plugin.path().join("plugin.json"),
        r#"{"name":"ast-codemap","version":"9.9.9","repository":"https://github.com/example/ast-codemap"}"#,
    )?;

    let out = Command::new(plugin.path().join("scripts/codemap"))
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() != Some(1) || !stderr.contains("refusing to cache in /tmp") {
        bail!(
            "launcher must refuse /tmp cache fallback when HOME/XDG/PLUGIN_DATA are unset: {} stderr={stderr}",
            out.status
        );
    }

    let install_out = Command::new("sh")
        .arg(root.join("scripts/install.sh"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()?;
    let install_err = String::from_utf8_lossy(&install_out.stderr);
    if install_out.status.code() != Some(1)
        || !install_err.contains("refusing to install into /tmp")
    {
        bail!(
            "install.sh must refuse /tmp install when CODEMAP_INSTALL_DIR and HOME are unset: {} stderr={install_err}",
            install_out.status
        );
    }

    let ws = TempDir::new()?;
    std::fs::create_dir_all(ws.path().join("scripts"))?;
    std::fs::create_dir_all(ws.path().join("schemas/manifests"))?;
    std::fs::create_dir_all(ws.path().join("target/release"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &ws.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        ws.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::write(
        ws.path().join("Cargo.toml"),
        "[package]\nname = \"ast-codemap\"\nversion = \"0.5.1\"\n",
    )?;
    let stale_bin = ws.path().join("target/release/codemap");
    std::fs::write(&stale_bin, "#!/bin/sh\necho stale-bin\n")?;
    std::fs::set_permissions(&stale_bin, std::fs::Permissions::from_mode(0o755))?;
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(
        ws.path()
            .join("schemas/manifests/claude-plugin-hooks.schema.json"),
        "{}\n",
    )?;

    let rebuild_out = Command::new(ws.path().join("scripts/codemap"))
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .env("CODEMAP_BUILD_FROM_SOURCE", "1")
        .output()?;
    let rebuild_err = String::from_utf8_lossy(&rebuild_out.stderr);
    if rebuild_out.status.success() || !rebuild_err.contains("cargo is not on PATH") {
        bail!(
            "launcher failed to invalidate stale binary after schemas/manifests change: {} stdout={} stderr={rebuild_err}",
            rebuild_out.status,
            String::from_utf8_lossy(&rebuild_out.stdout),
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let listed = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root)
        .output()?;
    if !listed.status.success() {
        bail!("git ls-files failed");
    }
    let mut parser = tree_sitter::Parser::new();
    let rust_lang: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
    parser.set_language(&rust_lang)?;
    let mut violations = Vec::new();
    for rel in String::from_utf8(listed.stdout)?
        .split('\0')
        .filter(|p| p.ends_with(".rs"))
    {
        let content = std::fs::read_to_string(root.join(rel))?;
        let Some(tree) = parser.parse(&content, None) else {
            bail!("tree-sitter-rust failed to parse {rel}");
        };
        let is_src = rel.starts_with("src/");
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
    let codemap_sh = std::fs::read_to_string(root.join("scripts/codemap"))?;
    if codemap_sh.contains("HOME:-/tmp") {
        violations.push("scripts/codemap: unsafe /tmp HOME fallback".to_string());
    }
    if codemap_sh.contains("wget") && codemap_sh.contains("--header=\"Authorization") {
        violations.push(
            "scripts/codemap: wget must not send Authorization header across redirects".to_string(),
        );
    }
    if !codemap_sh.contains("schemas/manifests") {
        violations.push("scripts/codemap: is_fresh must check schemas/manifests".to_string());
    }
    let install_sh = std::fs::read_to_string(root.join("scripts/install.sh"))?;
    if install_sh.contains("HOME:-/tmp") {
        violations.push("scripts/install.sh: unsafe /tmp HOME fallback".to_string());
    }
    let codemap_ps1 = std::fs::read_to_string(root.join("scripts/codemap.ps1"))?;
    if codemap_ps1.contains("cmd.exe") {
        violations.push("scripts/codemap.ps1: cmd.exe shell interpolation disallowed".to_string());
    }
    if !codemap_ps1.contains("schemas\\manifests") {
        violations.push(
            "scripts/codemap.ps1: Test-FreshBinary must check schemas\\manifests".to_string(),
        );
    }
    let install_ps1 = std::fs::read_to_string(root.join("scripts/install.ps1"))?;
    if !install_ps1.contains("Tls12") || !install_ps1.contains("OSArchitecture") {
        violations.push("scripts/install.ps1: must enforce Tls12 and OSArchitecture".to_string());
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
        include: Vec<String>,
        compiler_options: std::collections::BTreeMap<String, serde_json::Value>,
    }
    let tsconfig: TsConfigFile =
        serde_json::from_str(&std::fs::read_to_string(root.join("tsconfig.json"))?)?;
    for (flag, expected) in [
        ("strict", true),
        ("noImplicitAny", true),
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
    let strict_cfg: TsConfigFile =
        serde_json::from_str(&std::fs::read_to_string(root.join("tsconfig.strict.json"))?)?;
    if strict_cfg.extends.as_deref() != Some("./tsconfig.json")
        || strict_cfg.compiler_options.get("skipLibCheck") != Some(&serde_json::Value::Bool(false))
    {
        violations.push(
            "tsconfig.strict.json: must extend ./tsconfig.json and set compilerOptions.skipLibCheck = false"
                .to_string(),
        );
    }
    let browser_cfg: TsConfigFile = serde_json::from_str(&std::fs::read_to_string(
        root.join("tsconfig.browser.json"),
    )?)?;
    if browser_cfg.extends.as_deref() != Some("./tsconfig.json")
        || browser_cfg.compiler_options.get("skipLibCheck") != Some(&serde_json::Value::Bool(false))
        || browser_cfg.compiler_options.get("types") != Some(&serde_json::Value::Array(Vec::new()))
        || !browser_cfg
            .include
            .iter()
            .any(|p| p == "components/scripts/**/*")
    {
        violations.push(
            "tsconfig.browser.json: must extend ./tsconfig.json, set skipLibCheck = false, types = [], and include components/scripts/***"
                .to_string(),
        );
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
        for (rel, cfg) in [
            ("tsconfig.json", &tsconfig),
            ("tsconfig.strict.json", &strict_cfg),
            ("tsconfig.browser.json", &browser_cfg),
        ] {
            for option in cfg.compiler_options.keys() {
                if tsrs_schema
                    .definitions
                    .compiler_options
                    .properties
                    .get(option)
                    .is_some_and(|meta| meta.deprecated)
                {
                    violations.push(format!(
                        "{rel}: compilerOptions.{option} is marked deprecated in tsrs tsconfig.schema.json"
                    ));
                }
            }
        }
    }
    let tsrs_bin = root.join("node_modules/.bin/tsrs");
    if tsrs_bin.exists() {
        #[derive(Deserialize)]
        struct TsrsShowConfig {
            files: Vec<String>,
        }
        let load_files = |project: &str| -> Result<std::collections::BTreeSet<String>> {
            let out = Command::new(&tsrs_bin)
                .args(["-p", project, "--showConfig"])
                .current_dir(root)
                .output()?;
            if !out.status.success() {
                bail!(
                    "tsrs -p {project} --showConfig failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            let parsed: TsrsShowConfig = serde_json::from_slice(&out.stdout)?;
            Ok(parsed
                .files
                .into_iter()
                .map(|f| f.strip_prefix("./").unwrap_or(&f).to_string())
                .collect())
        };
        let all_files = load_files(".")?;
        let strict_files = load_files("tsconfig.strict.json")?;
        for file in all_files.difference(&strict_files) {
            let allowed_skip = matches!(
                file.as_str(),
                "blume.config.ts" | "components.ts" | "scripts/generate-types.mts"
            ) || file.starts_with("docs/_generated/types/")
                || file.starts_with(".blume/");
            if !allowed_skip {
                violations.push(format!(
                    "tsconfig.strict.json: missing {file} (must be type-checked with skipLibCheck: false)"
                ));
            }
        }
    }
    let root_pkg_raw = std::fs::read_to_string(root.join("package.json"))?;
    if root_pkg_raw.contains("tsrs ") && root_pkg_raw.contains("--fast") {
        violations.push("package.json: `tsrs --fast` escape hatch disallowed".to_string());
    }
    let gitignore_raw = std::fs::read_to_string(root.join(".gitignore"))?;
    if !gitignore_raw.lines().any(|line| line.trim() == ".scratch/") {
        violations.push(".gitignore must ignore `.scratch/`".to_string());
    }
    for hook_path in [".githooks/pre-commit", ".githooks/pre-push"] {
        let hook_raw = std::fs::read_to_string(root.join(hook_path))?;
        if !hook_raw.contains(".scratch") {
            violations.push(format!("{hook_path} must clean `.scratch` contents"));
        }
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
fn package_json_bin_string_inside_scripts_does_not_trigger_bin_error() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "package.json",
        "{\"workspaces\":{\"packages\":[\"packages/*\"]},\"scripts\":{\"build\":\"echo \\\"bin\\\"\"}\n}\n",
    )?;
    f.write("packages/a/index.ts", "export const a = 1;\n")?;
    f.commit_all("Ada", "init")?;
    f.init()?;
    let info: ProjectInfo = f.json(&["project"])?;
    let pkg = info
        .manifests
        .iter()
        .find(|m| m.path == "package.json")
        .ok_or_else(|| anyhow!("missing package.json manifest"))?;
    if pkg.error.is_some() {
        bail!(
            "package.json without top-level bin should not invoke deno_package_json: {:?}",
            pkg.error
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn cli_survives_deleted_process_cwd_with_absolute_root() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.commit_all("Ada", "init")?;
    f.init()?;
    let repo_root = f.root()?;
    let doomed = TempDir::new()?;
    let doomed_path = doomed.path().join("ephemeral");
    std::fs::create_dir_all(&doomed_path)?;
    let mut cmd = Command::new("sh");
    f.isolate(&mut cmd);
    let out = cmd
        .arg("-c")
        .arg("cd \"$1\" && rmdir \"$1\" && \"$2\" map --root \"$3\" --json")
        .arg("sh")
        .arg(&doomed_path)
        .arg(codemap_bin())
        .arg(&repo_root)
        .output()?;
    if !out.status.success() {
        bail!(
            "codemap map with absolute --root failed under deleted cwd: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let map: RepoMap = serde_json::from_slice(&out.stdout)?;
    if map.files.is_empty() {
        bail!("expected indexed files from codemap map");
    }
    Ok(())
}

#[test]
fn pre_edit_shell_and_mcp_writes_inject_context_and_skip_read_only_across_harnesses() -> Result<()>
{
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let claude_ro = f.claude_hook(
        "pre-edit",
        &serde_json::json!({
            "session_id": "sh-1",
            "transcript_path": "/t",
            "cwd": root,
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": "git status && npm test"},
            "tool_use_id": "u-ro",
        }),
    )?;
    if claude_ro.is_some() {
        bail!("read-only Bash command must stay silent on Claude PreToolUse: {claude_ro:?}");
    }

    let claude_bash = f
        .claude_hook(
            "pre-edit",
            &serde_json::json!({
                "session_id": "sh-1",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "tool_input": {"command": "echo 'export const z = 1;' >> src/db/query.ts"},
                "tool_use_id": "u-bash",
            }),
        )?
        .ok_or_else(|| anyhow!("Claude Bash write must inject pre-edit context"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(pre)) =
        claude_bash.hook_specific_output
    else {
        bail!("expected PreToolUseHookSpecificOutput, got {claude_bash:?}");
    };
    let ctx = pre.additional_context.as_deref().unwrap_or_default();
    if !ctx.contains("codemap context for src/db/query.ts") || !ctx.contains("src/ui/view.ts") {
        bail!("Claude Bash pre-edit missed dependents: {ctx}");
    }

    let claude_mcp_ro = f.claude_hook(
        "pre-edit",
        &serde_json::json!({
            "session_id": "mcp-1",
            "transcript_path": "/t",
            "cwd": root,
            "hook_event_name": "PreToolUse",
            "tool_name": "mcp__oxcgen__oxcgen_inspect",
            "tool_input": {"path": "src/db/query.ts"},
            "tool_use_id": "u-mcp-ro",
        }),
    )?;
    if claude_mcp_ro.is_some() {
        bail!("read-only MCP call must stay silent on Claude PreToolUse: {claude_mcp_ro:?}");
    }

    let claude_mcp_write = f
        .claude_hook(
            "pre-edit",
            &serde_json::json!({
                "session_id": "mcp-1",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PreToolUse",
                "tool_name": "mcp__oxcgen__oxcgen_publish",
                "tool_input": {"artifacts": [{"path": "src/db/query.ts", "content": "export const query = 1;"}]},
                "tool_use_id": "u-mcp-w",
            }),
        )?
        .ok_or_else(|| anyhow!("Claude MCP write must inject pre-edit context"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(mcp_pre)) =
        claude_mcp_write.hook_specific_output
    else {
        bail!("expected PreToolUseHookSpecificOutput, got {claude_mcp_write:?}");
    };
    if !mcp_pre
        .additional_context
        .as_deref()
        .unwrap_or_default()
        .contains("codemap context for src/db/query.ts")
    {
        bail!("Claude MCP publish pre-edit missed context: {mcp_pre:?}");
    }

    let codex_ro = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "workspace_cwd": root,
            "hook_event_name": "PreToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "session_id": "codex-sh",
            "turn_id": "t1",
            "tool_name": "Bash",
            "tool_use_id": "c-ro",
            "tool_input": {"command": "cargo test"},
            "transcript_path": null,
        }))?,
    )?;
    if !codex_ro.status.success() || !codex_ro.stdout.is_empty() {
        bail!("Codex read-only Bash must stay silent");
    }

    let codex_bash = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "workspace_cwd": root,
            "hook_event_name": "PreToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "session_id": "codex-sh",
            "turn_id": "t1",
            "tool_name": "Bash",
            "tool_use_id": "c-w",
            "tool_input": {"command": "sed -i '' 's/1/2/' src/db/query.ts"},
            "transcript_path": null,
        }))?,
    )?;
    if !codex_bash.status.success() {
        bail!(
            "Codex Bash pre-edit failed: {}",
            String::from_utf8_lossy(&codex_bash.stderr)
        );
    }
    let codex_ctx = String::from_utf8_lossy(&codex_bash.stdout);
    if !codex_ctx.contains("codemap context for src/db/query.ts") {
        bail!("Codex Bash pre-edit missed context: {codex_ctx}");
    }

    let codex_codemap_mcp = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "workspace_cwd": root,
            "hook_event_name": "PreToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "session_id": "codex-mcp",
            "turn_id": "t1",
            "tool_name": "mcp__ast-codemap__file_context",
            "tool_use_id": "c-self",
            "tool_input": {"path": "src/db/query.ts"},
            "transcript_path": null,
        }))?,
    )?;
    if !codex_codemap_mcp.status.success() || !codex_codemap_mcp.stdout.is_empty() {
        bail!("Codex pre-edit must skip ast-codemap's own MCP calls");
    }

    let codex_mcp = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "workspace_cwd": root,
            "hook_event_name": "PreToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "session_id": "codex-mcp",
            "turn_id": "t1",
            "tool_name": "mcp__filesystem__write_file",
            "tool_use_id": "c-fs",
            "tool_input": {"path": "src/db/query.ts", "content": "export const query = 2;"},
            "transcript_path": null,
        }))?,
    )?;
    if !codex_mcp.status.success()
        || !String::from_utf8_lossy(&codex_mcp.stdout)
            .contains("codemap context for src/db/query.ts")
    {
        bail!(
            "Codex MCP write pre-edit missed context: {}",
            String::from_utf8_lossy(&codex_mcp.stdout)
        );
    }
    Ok(())
}

#[test]
fn antigravity_pre_invocation_debounces_and_refreshes_after_compaction_or_prompt_refs() -> Result<()>
{
    let f = typescript()?;
    let root = f.root()?;
    let artifacts = TempDir::new()?;

    let start = f.codemap(
        &["hook", "--agent", "antigravity", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "SessionStart",
            "cwd": root,
            "conversationId": "conv-pre-inv",
            "artifactDirectoryPath": artifacts.path(),
        }))?,
    )?;
    if !start.status.success() {
        bail!(
            "antigravity session-start failed: {}",
            String::from_utf8_lossy(&start.stderr)
        );
    }
    let start_out: AntigravitySessionStartOutput = serde_json::from_slice(&start.stdout)?;
    if start_out.inject_steps.is_empty() {
        bail!("session-start must inject startup briefing");
    }

    let turn1_clean = f.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root,
            "conversationId": "conv-pre-inv",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 1,
            "lastUserInput": "Explain how this repo is structured",
        }))?,
    )?;
    let turn1_parsed: AntigravityPreInvocationOutput = serde_json::from_slice(&turn1_clean.stdout)?;
    if !turn1_parsed.inject_steps.is_empty() {
        bail!("turn 1 after SessionStart must not duplicate startup briefing: {turn1_parsed:?}");
    }

    let turn2_ref = f.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root,
            "conversationId": "conv-pre-inv",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 5,
            "lastUserInput": "Please refactor `src/db/query.ts:1` carefully",
        }))?,
    )?;
    let turn2_parsed: AntigravityPreInvocationOutput = serde_json::from_slice(&turn2_ref.stdout)?;
    let turn2_msg = match turn2_parsed.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("expected systemMessage for referenced file, got {other:?}"),
    };
    if !turn2_msg.contains("codemap context for src/db/query.ts") {
        bail!("PreInvocation missed referenced file context: {turn2_msg}");
    }

    let mid_turn = f.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root,
            "conversationId": "conv-pre-inv",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 8,
            "lastUserInput": "Please refactor `src/db/query.ts:1` carefully",
        }))?,
    )?;
    let mid_parsed: AntigravityPreInvocationOutput = serde_json::from_slice(&mid_turn.stdout)?;
    if !mid_parsed.inject_steps.is_empty() {
        bail!("invocationNum > 0 must debounce silently: {mid_parsed:?}");
    }

    let compacted = f.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root,
            "conversationId": "conv-pre-inv",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 2,
            "lastUserInput": "Continue refactoring",
        }))?,
    )?;
    let comp_parsed: AntigravityPreInvocationOutput = serde_json::from_slice(&compacted.stdout)?;
    let comp_msg = match comp_parsed.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("compaction drop must re-inject orientation, got {other:?}"),
    };
    if !comp_msg.contains("codemap indexed") {
        bail!("post-compaction PreInvocation missed orientation briefing: {comp_msg}");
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

    let mcp_write = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-pre-mcp",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 1,
            "toolCall": {
                "id": "call-mcp-pub",
                "name": "call_mcp_tool",
                "args": {
                    "ServerName": "oxcgen_oxcgen",
                    "ToolName": "oxcgen_publish",
                    "Arguments": {"artifacts": [{"path": "src/db/query.ts"}]}
                }
            }
        }))?,
    )?;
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
fn antigravity_pre_tool_use_gates_shell_heredoc_and_mcp_content_and_reports_corrupt_state()
-> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let artifacts = TempDir::new()?;
    f.json::<serde_json::Value>(&["index"])?;

    let sh_bad_cfg = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-sh-gate",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 1,
            "toolCall": {
                "id": "call-sh-cfg",
                "name": "run_command",
                "args": {
                    "CommandLine": "cat << 'EOF' > .codemap.toml\n[bogus_section]\nflag = true\nEOF"
                }
            }
        }))?,
    )?;
    let sh_cfg_out: AntigravityPreToolUseOutput = serde_json::from_slice(&sh_bad_cfg.stdout)?;
    if sh_cfg_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !sh_cfg_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("invalid")
    {
        bail!("shell heredoc writing invalid .codemap.toml must be denied: {sh_cfg_out:?}");
    }

    let sh_bnd = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-sh-gate",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 2,
            "toolCall": {
                "id": "call-sh-bnd",
                "name": "run_command",
                "args": {
                    "CommandLine": "cat << 'EOF' > src/ui/bad.ts\nimport { query } from '../db/query';\nexport const v = query;\nEOF"
                }
            }
        }))?,
    )?;
    let sh_bnd_out: AntigravityPreToolUseOutput = serde_json::from_slice(&sh_bnd.stdout)?;
    if sh_bnd_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !sh_bnd_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("ui-no-db")
    {
        bail!("shell heredoc breaking boundaries must be denied: {sh_bnd_out:?}");
    }

    let mcp_bnd = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-sh-gate",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 3,
            "toolCall": {
                "id": "call-mcp-bnd",
                "name": "call_mcp_tool",
                "args": {
                    "ServerName": "oxcgen_oxcgen",
                    "ToolName": "oxcgen_publish",
                    "Arguments": {
                        "artifacts": [{
                            "path": "src/ui/mcp_bad.ts",
                            "content": "import { query } from '../db/query';\nexport const x = query;\n"
                        }]
                    }
                }
            }
        }))?,
    )?;
    let mcp_bnd_out: AntigravityPreToolUseOutput = serde_json::from_slice(&mcp_bnd.stdout)?;
    if mcp_bnd_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !mcp_bnd_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("ui-no-db")
    {
        bail!("MCP write content breaking boundaries must be denied: {mcp_bnd_out:?}");
    }

    let scratch = artifacts.path().join("scratch");
    std::fs::create_dir_all(&scratch)?;
    std::fs::write(scratch.join("codemap-pre-invocation.json"), "{corrupt json")?;
    let corrupt_pre_inv = f.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root,
            "conversationId": "conv-corrupt",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 1
        }))?,
    )?;
    let corrupt_out: AntigravityPreInvocationOutput =
        serde_json::from_slice(&corrupt_pre_inv.stdout)?;
    let corrupt_msg = match corrupt_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("corrupt PreInvocation state must report visibly, got {other:?}"),
    };
    if !corrupt_msg.contains("codemap hook failed:")
        || !corrupt_msg.contains("codemap-pre-invocation.json")
    {
        bail!("unexpected corrupt state message: {corrupt_msg}");
    }
    Ok(())
}

#[test]
fn post_edit_reports_broken_imports_from_shell_and_mcp_writes_across_all_agents() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    f.write(
        "src/service/users.ts",
        "import { nope } from './missing_shell';\nexport const broken = nope;\n",
    )?;
    let claude_post = f.codemap(
        &["hook", "--agent", "claude", "post-edit"],
        &serde_json::to_string(&serde_json::json!({
            "session_id": "s-post-sh",
            "transcript_path": "/tmp/t",
            "cwd": root,
            "hook_event_name": "PostToolUse",
            "tool_name": "Bash",
            "tool_input": { "command": "echo 'bad' > src/service/users.ts" },
            "tool_response": {},
            "tool_use_id": "tu-post-sh"
        }))?,
    )?;
    if !claude_post.status.success() {
        bail!(
            "claude post-edit failed: {}",
            String::from_utf8_lossy(&claude_post.stderr)
        );
    }
    let claude_out: SyncHookJsonOutput = serde_json::from_slice(&claude_post.stdout)?;
    let claude_ctx = match claude_out.hook_specific_output {
        Some(SyncHookJsonOutputHookSpecificOutput::PostToolUseHookSpecificOutput(p)) => {
            p.additional_context.unwrap_or_default()
        }
        other => bail!("expected Claude PostToolUse diagnostics for shell write, got {other:?}"),
    };
    if !claude_ctx.contains("missing_shell") {
        bail!("Claude PostToolUse missed broken shell import: {claude_ctx}");
    }

    f.write(
        "src/service/users.ts",
        "import { nope2 } from './missing_codex';\nexport const broken = nope2;\n",
    )?;
    let codex_post = f.codemap(
        &["hook", "--agent", "codex", "post-edit"],
        &serde_json::to_string(&serde_json::json!({
            "session_id": "s-post-codex",
            "turn_id": "turn-1",
            "transcript_path": null,
            "cwd": root,
            "hook_event_name": "PostToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "tool_name": "mcp__filesystem__write_file",
            "tool_use_id": "tu-post-mcp",
            "tool_input": { "path": "src/service/users.ts", "content": "x" },
            "tool_response": "ok"
        }))?,
    )?;
    if !codex_post.status.success() {
        bail!(
            "codex post-edit failed: {}",
            String::from_utf8_lossy(&codex_post.stderr)
        );
    }
    let codex_out: PostToolUseCommandOutput = serde_json::from_slice(&codex_post.stdout)?;
    let codex_ctx = codex_out
        .hook_specific_output
        .and_then(|o| o.additional_context)
        .unwrap_or_default();
    if !codex_ctx.contains("missing_codex") {
        bail!("Codex PostToolUse missed broken MCP import: {codex_ctx}");
    }

    let artifacts = TempDir::new()?;
    f.write(
        "src/service/users.ts",
        "import { nope3 } from './missing_agy';\nexport const broken = nope3;\n",
    )?;
    let agy_post = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostToolUse",
            "cwd": root,
            "conversationId": "conv-post-sh",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 2,
            "toolCall": {
                "id": "call-post-sh",
                "name": "run_command",
                "args": { "CommandLine": "f=src/service/users.ts; echo bad > \"$f\"" }
            }
        }))?,
    )?;
    let agy_err = String::from_utf8_lossy(&agy_post.stderr);
    if !agy_err.contains("missing_agy") {
        bail!("Antigravity PostToolUse stderr missed broken shell import: {agy_err}");
    }
    let agy_drain = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-post-sh",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 2
        }))?,
    )?;
    let agy_drain_out: AntigravityPostInvocationOutput = serde_json::from_slice(&agy_drain.stdout)?;
    let drained_msg = match agy_drain_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("Antigravity PostInvocation missed queued shell diagnostic: {other:?}"),
    };
    if !drained_msg.contains("missing_agy") {
        bail!("Antigravity queued diagnostic missed missing_agy: {drained_msg}");
    }
    Ok(())
}

#[test]
fn pre_tool_use_denies_and_diverts_duplicates_body_clones_and_single_owner_across_harnesses()
-> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/api/users.ts",
        concat!(
            "export function listUsers(limit: number, offset: number): string[] {\n",
            "  const items: string[] = [];\n",
            "  for (let i = offset; i < offset + limit; i += 1) {\n",
            "    items.push(`user-${i}`);\n",
            "  }\n",
            "  return items;\n",
            "}\n",
        ),
    )?;
    f.write(
        "src/app.ts",
        "import { listUsers } from \"./api/users\";\nexport const initial = listUsers(10, 0);\n",
    )?;
    f.write(
        "src/db/query.ts",
        "export function runQuery(sql: string): string { return sql; }\n",
    )?;
    f.write(
        "src/ui/existing.ts",
        "import { runQuery } from \"../db/query\";\nexport const existingView = runQuery(\"a\");\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let dup_write = PreToolUseHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: root.display().to_string(),
        effort: None,
        hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
        mcp_server: None,
        model: None,
        permission_mode: None,
        prompt_id: None,
        session_id: "s-dup".to_string(),
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/api/dup.ts").display().to_string(),
            content: "export function listUsers(): string[] { return []; }\n".to_string(),
        })?,
        tool_name: "Write".to_string(),
        tool_use_id: "u-dup".to_string(),
        transcript_path: "/t".to_string(),
    };
    let claude_dup = f
        .claude_hook("pre-edit", &dup_write)?
        .ok_or_else(|| anyhow!("Claude PreToolUse must deny duplicate symbol in new file"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(c_out)) =
        claude_dup.hook_specific_output
    else {
        bail!("expected PreToolUseHookSpecificOutput: {claude_dup:?}");
    };
    if c_out.permission_decision != Some(HookPermissionDecision::Deny)
        || !c_out
            .permission_decision_reason
            .as_deref()
            .unwrap_or_default()
            .contains("codemap/duplicate-symbol")
        || !c_out
            .additional_context
            .as_deref()
            .unwrap_or_default()
            .contains("src/api/users.ts")
    {
        bail!("Claude PreToolUse duplicate deny/divert incomplete: {c_out:?}");
    }

    let codex_dup = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "session_id": "s-dup-codex",
            "turn_id": "t1",
            "transcript_path": null,
            "cwd": root,
            "hook_event_name": "PreToolUse",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "tool_name": "apply_patch",
            "tool_use_id": "u-dup-codex",
            "tool_input": {
                "command": "*** Begin Patch\n*** Add File: src/api/dup_codex.ts\n+export function listUsers(): string[] { return []; }\n*** End Patch\n"
            }
        }))?,
    )?;
    let codex_dup_text = String::from_utf8(codex_dup.stdout)?;
    if !codex_dup_text.contains("\"deny\"")
        || !codex_dup_text.contains("codemap/duplicate-symbol")
        || !codex_dup_text.contains("src/api/users.ts")
    {
        bail!("Codex PreToolUse must deny and divert duplicate symbol: {codex_dup_text}");
    }

    let agy_dup = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-dup-agy",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-dup-agy",
                "name": "write_file",
                "args": {
                    "Path": "src/api/dup_agy.ts",
                    "Content": "export function listUsers(): string[] { return []; }\n"
                }
            }
        }))?,
    )?;
    let agy_dup_out: AntigravityPreToolUseOutput = serde_json::from_slice(&agy_dup.stdout)?;
    if agy_dup_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !agy_dup_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("src/api/users.ts")
    {
        bail!("Antigravity PreToolUse must deny and divert duplicate symbol: {agy_dup_out:?}");
    }

    let clone_write = PreToolUseHookInput {
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/api/clone.ts").display().to_string(),
            content: concat!(
                "export function fetchAllUsers(limit: number, offset: number): string[] {\n",
                "  const items: string[] = [];\n",
                "  for (let i = offset; i < offset + limit; i += 1) {\n",
                "    items.push(`user-${i}`);\n",
                "  }\n",
                "  return items;\n",
                "}\n",
            )
            .to_string(),
        })?,
        ..dup_write.clone()
    };
    let clone_res = f
        .claude_hook("pre-edit", &clone_write)?
        .ok_or_else(|| anyhow!("renamed body clone must be denied"))?;
    let clone_json = serde_json::to_string(&clone_res)?;
    if !clone_json.contains("codemap/duplicate-body") || !clone_json.contains("src/api/users.ts") {
        bail!("renamed body clone must cite duplicate-body and canonical owner: {clone_json}");
    }

    let syntax_write = PreToolUseHookInput {
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/api/broken_syntax.ts").display().to_string(),
            content: "export function broken( { return ;;\n".to_string(),
        })?,
        ..dup_write.clone()
    };
    let syntax_res = f
        .claude_hook("pre-edit", &syntax_write)?
        .ok_or_else(|| anyhow!("unparseable proposed file must be denied"))?;
    let syntax_json = serde_json::to_string(&syntax_res)?;
    if !syntax_json.contains("codemap/parse-error") {
        bail!("unparseable proposed file must cite parse-error: {syntax_json}");
    }

    f.write(
        ".codemap.toml",
        concat!(
            "[[boundaries]]\n",
            "name = \"ui-no-db\"\n",
            "from = [\"src/ui/**\"]\n",
            "deny = [\"src/db/**\"]\n\n",
            "[[single_owner]]\n",
            "name = \"api-functions\"\n",
            "owner = \"src/api/**\"\n",
            "paths = [\"src/misc/**\"]\n",
            "kinds = [\"function\"]\n",
        ),
    )?;
    f.json::<serde_json::Value>(&["index"])?;

    let owner_write = PreToolUseHookInput {
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/misc/helper.ts").display().to_string(),
            content: "export function strayApi(): number { return 1; }\n".to_string(),
        })?,
        ..dup_write.clone()
    };
    let owner_res = f
        .claude_hook("pre-edit", &owner_write)?
        .ok_or_else(|| anyhow!("single_owner rule breach must be denied"))?;
    let owner_json = serde_json::to_string(&owner_res)?;
    if !owner_json.contains("codemap/single-owner") || !owner_json.contains("api-functions") {
        bail!("single_owner denial missing rule name: {owner_json}");
    }

    let mult_write = PreToolUseHookInput {
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/ui/existing.ts").display().to_string(),
            content: concat!(
                "import { runQuery } from \"../db/query\";\n",
                "import { runQuery as q2 } from \"../db/query\";\n",
                "export const existingView = runQuery(\"a\") + q2(\"b\");\n",
            )
            .to_string(),
        })?,
        ..dup_write
    };
    let mult_res = f
        .claude_hook("pre-edit", &mult_write)?
        .ok_or_else(|| anyhow!("second violating import to same boundary target must be denied"))?;
    let mult_json = serde_json::to_string(&mult_res)?;
    if !mult_json.contains("codemap/boundary") || !mult_json.contains("ui-no-db") {
        bail!("exact multiplicity boundary violation missed: {mult_json}");
    }
    Ok(())
}

#[test]
fn pre_tool_use_denies_generated_owner_copies_indirect_imports_and_pass_through_wrappers()
-> Result<()> {
    let f = Fixture::new()?;
    f.write(
        ".gitattributes",
        "src/generated/** linguist-generated=true\n",
    )?;
    f.write(
        "src/generated/contracts.ts",
        concat!(
            "export type WatchRecord = {\n",
            "  id: string\n",
            "  revision: number\n",
            "  contactName: string\n",
            "  heldReason: string | null\n",
            "}\n",
        ),
    )?;
    f.write(
        "src/data/seed.ts",
        concat!(
            "import type { WatchRecord } from \"../generated/contracts\";\n",
            "export const WATCH_SEED: WatchRecord[] = [];\n",
        ),
    )?;
    f.write(
        "src/db/records.ts",
        concat!(
            "export async function readWatch(tenantId: string, watchId: string): Promise<string> {\n",
            "  return `${tenantId}:${watchId}`;\n",
            "}\n",
        ),
    )?;
    f.write(
        "src/views/legacy.ts",
        concat!(
            "import type { WatchRecord } from \"../data/seed\";\n",
            "export const legacyId = (w: WatchRecord): string => w.id;\n",
        ),
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let write_input = |rel: &str, content: &str| -> Result<PreToolUseHookInput> {
        Ok(PreToolUseHookInput {
            agent_id: None,
            agent_type: None,
            context_window: None,
            cwd: root.display().to_string(),
            effort: None,
            hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
            mcp_server: None,
            model: None,
            permission_mode: None,
            prompt_id: None,
            session_id: "s-owner".to_string(),
            tool_input: serde_json::to_value(FileWriteInput {
                file_path: root.join(rel).display().to_string(),
                content: content.to_string(),
            })?,
            tool_name: "Write".to_string(),
            tool_use_id: format!("u-{rel}"),
            transcript_path: "/t".to_string(),
        })
    };
    let denial = |rel: &str, content: &str| -> Result<Option<String>> {
        let Some(out) = f.claude_hook("pre-edit", &write_input(rel, content)?)? else {
            return Ok(None);
        };
        let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(spec)) =
            out.hook_specific_output
        else {
            return Ok(None);
        };
        if spec.permission_decision != Some(HookPermissionDecision::Deny) {
            return Ok(None);
        }
        Ok(Some(format!(
            "{}\n{}",
            spec.permission_decision_reason.unwrap_or_default(),
            spec.additional_context.unwrap_or_default()
        )))
    };

    let copy = denial(
        "src/lib/watch-types.ts",
        concat!(
            "export type WatchRecord = {\n",
            "  id: string\n",
            "  revision: number\n",
            "  contactName: string\n",
            "  heldReason: string | null\n",
            "}\n",
        ),
    )?
    .ok_or_else(|| anyhow!("a hand-written copy of a generated type must be denied"))?;
    if !copy.contains("codemap/duplicate-symbol") || !copy.contains("src/generated/contracts.ts") {
        bail!("the generated declaration must be the cited canonical owner: {copy}");
    }

    let indirect = denial(
        "src/views/view.ts",
        concat!(
            "import type { WatchRecord } from \"../data/seed\";\n",
            "export const pick = (w: WatchRecord): string => w.id;\n",
        ),
    )?
    .ok_or_else(|| anyhow!("an import through a module that does not declare it must be denied"))?;
    if !indirect.contains("codemap/indirect-import")
        || !indirect.contains("WatchRecord")
        || !indirect.contains("src/generated/contracts.ts")
    {
        bail!("indirect import denial must name the symbol and its declaring module: {indirect}");
    }

    if let Some(reason) = denial(
        "src/views/direct.ts",
        concat!(
            "import type { WatchRecord } from \"../generated/contracts\";\n",
            "import { WATCH_SEED } from \"../data/seed\";\n",
            "export const firstId = (w: WatchRecord): string => w.id;\n",
            "export const seedCount = WATCH_SEED.length;\n",
        ),
    )? {
        bail!("imports from each declaring module must pass: {reason}");
    }

    if let Some(reason) = denial(
        "src/views/legacy.ts",
        concat!(
            "import type { WatchRecord } from \"../data/seed\";\n",
            "export const legacyId = (w: WatchRecord): string => w.id;\n",
            "export const legacyRevision = (w: WatchRecord): number => w.revision;\n",
        ),
    )? {
        bail!("an indirect import already on disk must not block an unrelated edit: {reason}");
    }

    let wrapper = denial(
        "src/lib/load.ts",
        concat!(
            "import { readWatch } from \"../db/records\";\n",
            "export const loadWatch = (tenantId: string, watchId: string) => readWatch(tenantId, watchId);\n",
        ),
    )?
    .ok_or_else(|| anyhow!("a pass-through wrapper must be denied"))?;
    if !wrapper.contains("codemap/pass-through-wrapper")
        || !wrapper.contains("readWatch")
        || !wrapper.contains("src/db/records.ts")
    {
        bail!("pass-through wrapper denial must name the forwarded owner: {wrapper}");
    }

    for (rel, content) in [
        (
            "src/lib/load_async.ts",
            concat!(
                "import { readWatch } from \"../db/records\";\n",
                "export async function loadWatchAsync(tenantId: string, watchId: string): Promise<string> {\n",
                "  return await readWatch(tenantId, watchId);\n",
                "}\n",
            ),
        ),
        (
            "src/lib/load_rest.ts",
            concat!(
                "import { readWatch } from \"../db/records\";\n",
                "export const loadWatchRest = (...args: [string, string]) => readWatch(...args);\n",
            ),
        ),
        (
            "src/lib/alias.ts",
            concat!(
                "function formatWatch(id: string): string {\n",
                "  return id.trim();\n",
                "}\n",
                "export const formatWatchAlias = (id: string) => formatWatch(id);\n",
            ),
        ),
    ] {
        let reason = denial(rel, content)?
            .ok_or_else(|| anyhow!("{rel}: a forwarding wrapper must be denied"))?;
        if !reason.contains("codemap/pass-through-wrapper") {
            bail!("{rel}: forwarding wrapper denial must cite its rule: {reason}");
        }
    }

    if let Some(reason) = denial(
        "src/lib/load_default.ts",
        concat!(
            "import { readWatch } from \"../db/records\";\n",
            "export const loadDefault = (tenantId: string) => readWatch(tenantId, \"default\");\n",
        ),
    )? {
        bail!("a function that supplies its own argument owns behavior and must pass: {reason}");
    }

    if let Some(reason) = denial(
        "src/actions/watch-actions.ts",
        concat!(
            "\"use server\";\n",
            "import { readWatch } from \"../db/records\";\n",
            "export async function readWatchAction(tenantId: string, watchId: string): Promise<string> {\n",
            "  return readWatch(tenantId, watchId);\n",
            "}\n",
        ),
    )? {
        bail!("a server action crosses the client/server boundary and must pass: {reason}");
    }
    Ok(())
}

#[test]
fn multi_file_overlay_catches_intra_batch_duplicates_cycles_and_unsynced_disk_files() -> Result<()>
{
    let f = Fixture::new()?;
    f.write("src/base.ts", "export const base = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let cycle_batch = PreToolUseHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: root.display().to_string(),
        effort: None,
        hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
        mcp_server: None,
        model: None,
        permission_mode: None,
        prompt_id: None,
        session_id: "s-batch".to_string(),
        tool_input: serde_json::json!({
            "files": [
                { "path": "src/cycle_a.ts", "content": "import { bVal } from \"./cycle_b\";\nexport const aVal = bVal + 1;\n" },
                { "path": "src/cycle_b.ts", "content": "import { aVal } from \"./cycle_a\";\nexport const bVal = aVal + 1;\n" }
            ]
        }),
        tool_name: "mcp__custom__scaffold".to_string(),
        tool_use_id: "u-cycle".to_string(),
        transcript_path: "/t".to_string(),
    };
    let cycle_res = f
        .claude_hook("pre-edit", &cycle_batch)?
        .ok_or_else(|| anyhow!("multi-file load-time cycle must be denied"))?;
    let cycle_json = serde_json::to_string(&cycle_res)?;
    if !cycle_json.contains("codemap/cycle") || !cycle_json.contains("src/cycle_a.ts") {
        bail!("multi-file cycle denial missed cycle details: {cycle_json}");
    }

    let intra_dup = PreToolUseHookInput {
        tool_input: serde_json::json!({
            "files": [
                { "path": "src/one.ts", "content": "export function sharedName(): number { return 1; }\n" },
                { "path": "src/two.ts", "content": "export function sharedName(): number { return 2; }\n" }
            ]
        }),
        ..cycle_batch.clone()
    };
    let intra_res = f
        .claude_hook("pre-edit", &intra_dup)?
        .ok_or_else(|| anyhow!("intra-batch duplicate exported symbol must be denied"))?;
    let intra_json = serde_json::to_string(&intra_res)?;
    if !intra_json.contains("codemap/duplicate-symbol") || !intra_json.contains("sharedName") {
        bail!("intra-batch duplicate denial missed sharedName: {intra_json}");
    }

    f.write(
        "src/unsynced_owner.ts",
        "export function freshOnDisk(): number { return 7; }\n",
    )?;
    let unsynced_dup = PreToolUseHookInput {
        tool_name: "Write".to_string(),
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join("src/duplicate_unsynced.ts").display().to_string(),
            content: "export function freshOnDisk(): number { return 8; }\n".to_string(),
        })?,
        ..cycle_batch
    };
    let unsynced_res = f
        .claude_hook("pre-edit", &unsynced_dup)?
        .ok_or_else(|| anyhow!("pre-edit must sync unsynced disk owner before checking"))?;
    let unsynced_json = serde_json::to_string(&unsynced_res)?;
    if !unsynced_json.contains("src/unsynced_owner.ts") {
        bail!("unsynced disk owner was not synced before pre-write check: {unsynced_json}");
    }
    Ok(())
}

#[test]
fn shell_and_mcp_escape_hatches_fail_closed_across_hooks() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let mk_bash = |cmd: &str| -> Result<PreToolUseHookInput> {
        Ok(PreToolUseHookInput {
            agent_id: None,
            agent_type: None,
            context_window: None,
            cwd: root.display().to_string(),
            effort: None,
            hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
            mcp_server: None,
            model: None,
            permission_mode: None,
            prompt_id: None,
            session_id: "s-sh".to_string(),
            tool_input: serde_json::json!({ "command": cmd }),
            tool_name: "Bash".to_string(),
            tool_use_id: "u-sh".to_string(),
            transcript_path: "/t".to_string(),
        })
    };

    for (cmd, expected_fragment) in [
        ("echo x > $OUT_FILE", "runtime-resolved"),
        ("echo 'unterminated > src/a.ts", "syntax error"),
        (r#"sh -c "$CMD""#, "runtime-resolved"),
        (
            "cd src && echo 'import { query } from \"../db/query\"; export const x = query;' > ui/sh_bad.ts",
            "ui-no-db",
        ),
        (
            "echo 'import { query } from \"../db/query\"; export const x = query;' | tee src/ui/tee_bad.ts",
            "ui-no-db",
        ),
        (
            "echo 'import { query } from \"../db/query\";' > src/ui/seq.ts && echo 'export const z = query;' >> src/ui/seq.ts",
            "ui-no-db",
        ),
        (
            r#"node -e "fs.writeFileSync('src/ui/node_bad.ts', 'import { query } from \"../db/query\"; export const z = query;')""#,
            "ui-no-db",
        ),
        (
            r#"python3 -c "Path('src/ui/py_bad.ts').write_text('import { query } from \"../db/query\"; export const z = query;')""#,
            "ui-no-db",
        ),
    ] {
        let res = f
            .claude_hook("pre-edit", &mk_bash(cmd)?)?
            .ok_or_else(|| anyhow!("shell escape hatch must be denied: {cmd}"))?;
        let text = serde_json::to_string(&res)?;
        if !text.contains("\"deny\"") || !text.contains(expected_fragment) {
            bail!(
                "shell command {cmd:?} expected deny containing {expected_fragment:?}, got {text}"
            );
        }
    }

    let mcp_append = PreToolUseHookInput {
        tool_name: "mcp__custom__append_block".to_string(),
        tool_input: serde_json::json!({
            "path": "src/ui/view.ts",
            "append": true,
            "content": "\nimport { query as q2 } from \"../db/query\";\n"
        }),
        ..mk_bash("true")?
    };
    let append_res = f
        .claude_hook("pre-edit", &mcp_append)?
        .ok_or_else(|| anyhow!("MCP append boundary violation must be denied"))?;
    let append_text = serde_json::to_string(&append_res)?;
    if !append_text.contains("\"deny\"") || !append_text.contains("ui-no-db") {
        bail!("MCP append violation missed ui-no-db: {append_text}");
    }

    f.write(".codemap.toml", "not valid toml ===\n")?;
    let fix_cfg = PreToolUseHookInput {
        tool_name: "Write".to_string(),
        tool_input: serde_json::to_value(FileWriteInput {
            file_path: root.join(".codemap.toml").display().to_string(),
            content: "exclude = []\n".to_string(),
        })?,
        ..mk_bash("true")?
    };
    if let Some(reply) = f.claude_hook("pre-edit", &fix_cfg)? {
        let txt = serde_json::to_string(&reply)?;
        if txt.contains("\"deny\"") {
            bail!("valid repair write to broken .codemap.toml must be allowed, got {txt}");
        }
    }
    Ok(())
}

#[test]
fn post_tool_use_catches_unnamed_writes_and_no_agent_has_a_stop_hook() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    f.write(
        "src/repl_written.ts",
        "import { missing } from \"./does_not_exist_repl\";\nexport const r = missing;\n",
    )?;
    let repl_post = f
        .claude_hook(
            "post-edit",
            &serde_json::json!({
                "session_id": "s-repl",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PostToolUse",
                "tool_name": "REPL",
                "tool_input": { "code": "write()" },
                "tool_response": {},
                "tool_use_id": "u-repl"
            }),
        )?
        .ok_or_else(|| {
            anyhow!("REPL PostToolUse must catch disk write via sync_tracking_changes")
        })?;
    let repl_json = serde_json::to_string(&repl_post)?;
    if !repl_json.contains("\"block\"") || !repl_json.contains("does_not_exist_repl") {
        bail!("REPL PostToolUse must block on unnamed disk violation: {repl_json}");
    }

    for agent in ["claude", "codex", "antigravity"] {
        for action in ["stop", "subagent-stop"] {
            let out = f.codemap(&["hook", "--agent", agent, action], "{}")?;
            let stderr = String::from_utf8(out.stderr)?;
            if out.status.code() != Some(2)
                || !stderr.contains(&format!("invalid value '{action}' for '<ACTION>'"))
            {
                bail!("codemap hook --agent {agent} {action} must not exist: {stderr}");
            }
        }
    }
    Ok(())
}

#[test]
fn full_claude_and_codex_lifecycle_events_work_end_to_end() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let ups = f
        .claude_hook(
            "user-prompt-submit",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "UserPromptSubmit",
                "prompt": "Update src/db/query.ts and check renderView"
            }),
        )?
        .ok_or_else(|| anyhow!("UserPromptSubmit must inject referenced file/symbol context"))?;
    let ups_text = serde_json::to_string(&ups)?;
    if !ups_text.contains("src/db/query.ts") {
        bail!("UserPromptSubmit missed src/db/query.ts: {ups_text}");
    }

    let sub_start = f
        .claude_hook(
            "subagent-start",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "SubagentStart",
                "agent_id": "a1",
                "agent_type": "Explore"
            }),
        )?
        .ok_or_else(|| anyhow!("SubagentStart must inject subagent briefing"))?;
    if !serde_json::to_string(&sub_start)?.contains("codemap subagent context (Explore)") {
        bail!("SubagentStart missing header: {sub_start:?}");
    }

    let skill_sh = f
        .claude_hook(
            "pre-skill-shell-command",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PreSkillShellCommand",
                "command_name": "deploy",
                "invoked_by": "user",
                "tool_name": "Bash",
                "tool_input": { "command": "echo bad > $DYNAMIC_TARGET" },
                "tool_use_id": "u-skill"
            }),
        )?
        .ok_or_else(|| anyhow!("PreSkillShellCommand must deny dynamic shell redirect"))?;
    if !serde_json::to_string(&skill_sh)?.contains("\"deny\"") {
        bail!("PreSkillShellCommand must deny dynamic shell redirect: {skill_sh:?}");
    }

    let grep_pre = f
        .claude_hook(
            "pre-edit",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PreToolUse",
                "tool_name": "Grep",
                "tool_input": { "pattern": "query" },
                "tool_use_id": "u-grep"
            }),
        )?
        .ok_or_else(|| anyhow!("PreToolUse Grep must return AST symbol matches"))?;
    if !serde_json::to_string(&grep_pre)?.contains("src/db/query.ts") {
        bail!("PreToolUse Grep missed AST match: {grep_pre:?}");
    }

    let cwd_changed = f
        .claude_hook(
            "cwd-changed",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "old_cwd": "/tmp",
                "new_cwd": root,
                "hook_event_name": "CwdChanged"
            }),
        )?
        .ok_or_else(|| anyhow!("CwdChanged must return watchPaths"))?;
    if !serde_json::to_string(&cwd_changed)?.contains("watchPaths") {
        bail!("CwdChanged missing watchPaths: {cwd_changed:?}");
    }

    let bad_settings = root.join(".claude/settings.json");
    std::fs::create_dir_all(
        bad_settings
            .parent()
            .ok_or_else(|| anyhow!("missing settings parent"))?,
    )?;
    std::fs::write(&bad_settings, "{\"disableAllHooks\": true}\n")?;
    let cfg_change = f
        .claude_hook(
            "config-change",
            &serde_json::json!({
                "session_id": "s-life",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "ConfigChange",
                "source": "project_settings",
                "file_path": bad_settings
            }),
        )?
        .ok_or_else(|| anyhow!("ConfigChange must block disableAllHooks: true"))?;
    if !serde_json::to_string(&cfg_change)?.contains("\"block\"") {
        bail!("ConfigChange did not block disableAllHooks: {cfg_change:?}");
    }

    let first_edit = claude_pre_edit(&root, "s-compact", &root.join("src/db/query.ts"))?;
    if f.claude_hook("pre-edit", &first_edit)?.is_none() {
        bail!("first edit should emit context before compaction");
    }
    if f.claude_hook("pre-edit", &first_edit)?.is_some() {
        bail!("repeat edit should be deduplicated before compaction");
    }
    let _ = f.claude_hook(
        "pre-compact",
        &serde_json::json!({
            "session_id": "s-compact",
            "transcript_path": "/t",
            "cwd": root,
            "hook_event_name": "PreCompact",
            "trigger": "auto",
            "custom_instructions": null
        }),
    )?;
    if f.claude_hook("pre-edit", &first_edit)?.is_none() {
        bail!("PreCompact must clear hook_seen so next edit re-emits context");
    }

    let codex_ups = f.codemap(
        &["hook", "--agent", "codex", "user-prompt-submit"],
        &serde_json::to_string(&serde_json::json!({
            "session_id": "s-codex-life",
            "turn_id": "t1",
            "transcript_path": null,
            "cwd": root,
            "hook_event_name": "UserPromptSubmit",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "prompt": "Refactor src/db/query.ts"
        }))?,
    )?;
    if !String::from_utf8(codex_ups.stdout)?.contains("src/db/query.ts") {
        bail!("Codex UserPromptSubmit missed src/db/query.ts");
    }

    let codex_sub = f.codemap(
        &["hook", "--agent", "codex", "subagent-start"],
        &serde_json::to_string(&serde_json::json!({
            "session_id": "s-codex-life",
            "turn_id": "t1",
            "transcript_path": null,
            "cwd": root,
            "hook_event_name": "SubagentStart",
            "model": "gpt-5.4",
            "permission_mode": "default",
            "agent_id": "sub-1",
            "agent_type": "worker"
        }))?,
    )?;
    if !String::from_utf8(codex_sub.stdout)?.contains("codemap subagent context (worker)") {
        bail!("Codex SubagentStart missing orientation");
    }
    Ok(())
}

#[test]
fn cli_check_and_mcp_check_edits_and_hook_evaluate_emit_lsp_diagnostics_and_hook_json() -> Result<()>
{
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let proposed = serde_json::json!([
        {
            "path": "src/ui/check_dup.ts",
            "content": "import { query } from \"../db/query\";\nexport const q = query;\n"
        }
    ]);
    let cli_out = f.codemap(
        &["--json", "check", "--stdin-json"],
        &serde_json::to_string(&proposed)?,
    )?;
    if cli_out.status.success() {
        bail!("codemap check must exit nonzero when violations are found");
    }
    let cli_report: serde_json::Value = serde_json::from_slice(&cli_out.stdout)?;
    if cli_report["ok"] != serde_json::Value::Bool(false)
        || cli_report["diagnostics"][0]["source"] != "codemap"
        || cli_report["diagnostics"][0]["code"] != "codemap/boundary"
    {
        bail!("unexpected codemap check LSP Diagnostic JSON: {cli_report}");
    }

    let check_args: rmcp::model::JsonObject = serde_json::from_value(serde_json::json!({
        "repo": root,
        "proposed_files": [
            {
                "path": "src/db/dup_query.ts",
                "content": "export const query = () => [];\n"
            }
        ]
    }))?;
    let eval_args: rmcp::model::JsonObject = serde_json::from_value(serde_json::json!({
        "agent": "claude",
        "action": "pre-edit",
        "payload": {
            "hook_event_name": "PreToolUse",
            "session_id": "s-mcp-eval",
            "transcript_path": "/t",
            "cwd": root,
            "tool_name": "Write",
            "tool_use_id": "u-mcp-eval",
            "tool_input": serde_json::to_string(&FileWriteInput {
                file_path: root.join("src/db/dup_eval.ts").display().to_string(),
                content: "export const query = 99;\n".to_string(),
            })?
        }
    }))?;
    let responses = mcp_exchange(
        &f,
        &[
            mcp_init_request(1, "check-edits-test"),
            mcp_initialized_notification(),
            mcp_call_tool_request(2, "check_edits", check_args),
            mcp_call_tool_request(3, "hook_evaluate", eval_args),
        ],
    )?;

    let check_res = mcp_call_result(&responses[1])?;
    let check_val = check_res
        .structured_content
        .clone()
        .ok_or_else(|| anyhow!("missing check_edits structuredContent"))?;
    if check_val["ok"] != serde_json::Value::Bool(false)
        || check_val["diagnostics"][0]["code"] != "codemap/duplicate-symbol"
        || check_val["diagnostics"][0]["relatedInformation"][0]["location"]["uri"]
            .as_str()
            .is_none_or(|u| !u.ends_with("src/db/query.ts"))
    {
        bail!("MCP check_edits must emit LSP Diagnostic with relatedInformation: {check_val}");
    }

    let eval_res = mcp_call_result(&responses[2])?;
    let eval_val = eval_res
        .structured_content
        .clone()
        .ok_or_else(|| anyhow!("missing hook_evaluate structuredContent"))?;
    let eval_text = serde_json::to_string(&eval_val)?;
    if !eval_text.contains("\"deny\"") || !eval_text.contains("codemap/duplicate-symbol") {
        bail!("MCP hook_evaluate failed to deny stringified PreToolUse duplicate: {eval_text}");
    }
    Ok(())
}

#[test]
fn nextjs_app_router_exports_and_route_props_avoid_false_duplicate_blocks() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/app/api/realtime/channel/route.ts",
        concat!(
            "export const dynamic = \"force-dynamic\";\n",
            "export const runtime = \"nodejs\";\n",
            "export const revalidate = 0;\n",
            "export async function GET(): Promise<Response> { return new Response(\"ok\"); }\n",
        ),
    )?;
    f.write(
        "src/app/(blank)/pages/misc/forbidden-403/page.tsx",
        concat!(
            "export const dynamic = \"force-dynamic\";\n",
            "export const metadata = { title: \"Forbidden\", robots: { index: false, follow: false } };\n",
            "export default function ForbiddenPage() { return null; }\n",
        ),
    )?;
    f.write(
        "src/app/(marketing)/blog/[slug]/page.tsx",
        concat!(
            "type Props = { readonly params: Promise<{ readonly slug: string }> };\n",
            "export const dynamicParams = false;\n",
            "export async function generateStaticParams() { return []; }\n",
            "export async function generateMetadata({ params }: Props) { return { title: (await params).slug }; }\n",
            "export default async function BlogPostPage({ params }: Props) { return (await params).slug; }\n",
        ),
    )?;
    f.write(
        "src/app/(sites)/l/[slug]/opengraph-image.tsx",
        concat!(
            "export const alt = \"Shared Property Co-Branded Financing Preview Card\";\n",
            "export const size = { width: 1200, height: 630 };\n",
            "export const contentType = \"image/png\";\n",
            "type OpenGraphProps = {\n",
            "  readonly params: Promise<{ readonly slug: string }>;\n",
            "};\n",
            "export default async function OpenGraphImage({ params }: OpenGraphProps) { return (await params).slug; }\n",
        ),
    )?;
    f.write(
        "src/lib/domain-types.ts",
        concat!(
            "export type BorrowerLoanSummary = {\n",
            "  readonly loanId: string;\n",
            "  readonly borrowerFullName: string;\n",
            "  readonly propertyStreetAddress: string;\n",
            "  readonly principalAmountCents: number;\n",
            "  readonly annualPercentageRateBps: number;\n",
            "};\n",
            "export const metadata = { schemaVersion: 1 };\n",
            "export function computeDebtRatio(debt: number, income: number): number {\n",
            "  if (income <= 0) { return 0; }\n",
            "  return Math.round((debt / income) * 10_000) / 100;\n",
            "}\n",
        ),
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let new_route_content = concat!(
        "export const dynamic = \"force-dynamic\";\n",
        "export const revalidate = 0;\n",
        "export const metadata = { title: \"Forbidden\", robots: { index: false, follow: false } };\n",
        "type EmbedProps = {\n",
        "  readonly params: Promise<{ readonly slug: string }>;\n",
        "  readonly searchParams: Promise<{ readonly theme?: string }>;\n",
        "};\n",
        "export async function generateMetadata({ params }: EmbedProps) { return { title: (await params).slug }; }\n",
        "export default async function EmbedPage({ params }: EmbedProps) { return (await params).slug; }\n",
    );
    let agy_pre = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-next-1",
                "name": "write_file",
                "args": {
                    "Path": "src/app/(blank)/embed/l/[slug]/page.tsx",
                    "Content": new_route_content
                }
            }
        }))?,
    )?;
    let agy_pre_out: AntigravityPreToolUseOutput = serde_json::from_slice(&agy_pre.stdout)?;
    if agy_pre_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("Next.js route exports/Props must be allowed: {agy_pre_out:?}");
    }

    f.write("src/app/(blank)/embed/l/[slug]/page.tsx", new_route_content)?;
    f.write(
        "src/app/(sites)/l/[slug]/twitter-image.tsx",
        concat!(
            "export const alt = \"Shared Property Co-Branded Financing Preview Card\";\n",
            "export const size = { width: 1200, height: 630 };\n",
            "export const contentType = \"image/png\";\n",
            "type TwitterProps = { readonly params: Promise<{ readonly slug: string }> };\n",
            "export default async function TwitterImage({ params }: TwitterProps) { return (await params).slug; }\n",
        ),
    )?;
    let check = f.codemap(&["--json", "check"], "")?;
    if !check.status.success() {
        bail!(
            "codemap check falsely flagged Next.js route conventions: {}",
            String::from_utf8_lossy(&check.stdout)
        );
    }

    let dup_domain_type = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 2,
            "toolCall": {
                "id": "call-next-2",
                "name": "write_file",
                "args": {
                    "Path": "src/lib/copied-summary.ts",
                    "Content": concat!(
                        "export type CopiedLoanSummary = {\n",
                        "  readonly loanId: string;\n",
                        "  readonly borrowerFullName: string;\n",
                        "  readonly propertyStreetAddress: string;\n",
                        "  readonly principalAmountCents: number;\n",
                        "  readonly annualPercentageRateBps: number;\n",
                        "};\n",
                    )
                }
            }
        }))?,
    )?;
    let dup_type_out: AntigravityPreToolUseOutput =
        serde_json::from_slice(&dup_domain_type.stdout)?;
    if dup_type_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !dup_type_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("codemap/duplicate-body")
    {
        bail!("substantial duplicated domain type must still be denied: {dup_type_out:?}");
    }

    let dup_lib_meta = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 3,
            "toolCall": {
                "id": "call-next-3",
                "name": "write_file",
                "args": {
                    "Path": "src/lib/other-meta.ts",
                    "Content": "export const metadata = { schemaVersion: 2 };\n"
                }
            }
        }))?,
    )?;
    let dup_meta_out: AntigravityPreToolUseOutput = serde_json::from_slice(&dup_lib_meta.stdout)?;
    if dup_meta_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !dup_meta_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("codemap/duplicate-symbol")
    {
        bail!("non-route metadata export must still be denied: {dup_meta_out:?}");
    }

    let dup_route_fn = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 4,
            "toolCall": {
                "id": "call-next-4",
                "name": "write_file",
                "args": {
                    "Path": "src/app/calc/page.tsx",
                    "Content": "export function computeDebtRatio(d: number, i: number): number { return d / i; }\n"
                }
            }
        }))?,
    )?;
    let dup_fn_out: AntigravityPreToolUseOutput = serde_json::from_slice(&dup_route_fn.stdout)?;
    if dup_fn_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !dup_fn_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("codemap/duplicate-symbol")
    {
        bail!("duplicated domain function inside page.tsx must still be denied: {dup_fn_out:?}");
    }
    Ok(())
}

#[test]
fn transitive_runtime_boundaries_catch_multi_hop_leaks_and_allow_type_only() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/engines/metrics-trid-governance.ts",
        concat!(
            "export type GovernanceRule = { readonly id: string };\n",
            "export function evaluateGovernance(): string { return \"private-loan-field\"; }\n",
        ),
    )?;
    f.write(
        "src/engines/list-up-v12.ts",
        concat!(
            "import type { GovernanceRule } from \"./metrics-trid-governance\";\n",
            "export function summarizeListing(rule: GovernanceRule): string { return rule.id; }\n",
        ),
    )?;
    f.write(
        "src/components/list-up/partner-list-up-portal-panel.tsx",
        concat!(
            "import { summarizeListing } from \"../../engines/list-up-v12\";\n",
            "export function PartnerListUpPortalPanel(): string { return summarizeListing({ id: \"ok\" }); }\n",
        ),
    )?;
    f.write(
        "src/views/portal/partner-portal-view.tsx",
        concat!(
            "import { PartnerListUpPortalPanel } from \"../../components/list-up/partner-list-up-portal-panel\";\n",
            "export function PartnerPortalView(): string { return PartnerListUpPortalPanel(); }\n",
        ),
    )?;
    f.init()?;
    f.write(
        ".codemap.toml",
        concat!(
            "[[boundaries]]\n",
            "name = \"portal-isolated\"\n",
            "from = [\"src/views/portal/**\"]\n",
            "deny = [\"src/engines/metrics-trid-governance*\"]\n",
            "transitive = true\n",
            "ignore_type_only = true\n",
        ),
    )?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let clean_diag: Diagnostics = f.json(&["diagnostics"])?;
    if !clean_diag.boundary_violations.is_empty() {
        bail!(
            "type-only 3-hop chain must be allowed when ignore_type_only = true: {:?}",
            clean_diag.boundary_violations
        );
    }

    let leaky_list_up = concat!(
        "import { evaluateGovernance } from \"./metrics-trid-governance\";\n",
        "export function summarizeListing(): string { return evaluateGovernance(); }\n",
    );
    let expected_chain = concat!(
        "src/views/portal/partner-portal-view.tsx -> ",
        "src/components/list-up/partner-list-up-portal-panel.tsx -> ",
        "src/engines/list-up-v12.ts -> ",
        "src/engines/metrics-trid-governance.ts",
    );

    let pre = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-trans",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-trans-1",
                "name": "write_file",
                "args": {
                    "Path": "src/engines/list-up-v12.ts",
                    "Content": leaky_list_up
                }
            }
        }))?,
    )?;
    let pre_out: AntigravityPreToolUseOutput = serde_json::from_slice(&pre.stdout)?;
    if pre_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !pre_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains(expected_chain)
    {
        bail!("PreToolUse must deny 3-hop transitive runtime leak with full chain: {pre_out:?}");
    }

    f.write("src/engines/list-up-v12.ts", leaky_list_up)?;

    let post = f
        .claude_hook(
            "post-edit",
            &serde_json::json!({
                "session_id": "s-trans",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PostToolUse",
                "tool_name": "Write",
                "tool_input": {
                    "file_path": root.join("src/engines/list-up-v12.ts").display().to_string(),
                    "content": leaky_list_up
                },
                "tool_response": {},
                "tool_use_id": "u-trans"
            }),
        )?
        .ok_or_else(|| anyhow!("PostToolUse must block 3-hop transitive runtime leak"))?;
    let post_text = serde_json::to_string(&post)?;
    if !post_text.contains("\"block\"") || !post_text.contains(expected_chain) {
        bail!("PostToolUse missed transitive hop chain: {post_text}");
    }

    let diag: Diagnostics = f.json(&["diagnostics"])?;
    if diag.boundary_violations
        != vec![BoundaryViolation {
            rule: "portal-isolated".to_string(),
            from: "src/views/portal/partner-portal-view.tsx".to_string(),
            to: "src/engines/metrics-trid-governance.ts".to_string(),
            line: 1,
            chain: vec![
                "src/views/portal/partner-portal-view.tsx".to_string(),
                "src/components/list-up/partner-list-up-portal-panel.tsx".to_string(),
                "src/engines/list-up-v12.ts".to_string(),
                "src/engines/metrics-trid-governance.ts".to_string(),
            ],
        }]
    {
        bail!(
            "unexpected transitive diagnostics: {:?}",
            diag.boundary_violations
        );
    }

    let diag_text_out = f.codemap(&["diagnostics"], "")?;
    let diag_text = String::from_utf8(diag_text_out.stdout)?;
    if !diag_text.contains(expected_chain) {
        bail!("diagnostics text missing transitive hop chain: {diag_text}");
    }

    let check = f.codemap(&["--json", "check"], "")?;
    let check_text = String::from_utf8(check.stdout)?;
    if check.status.success()
        || !check_text.contains("codemap/boundary")
        || !check_text.contains(expected_chain)
    {
        bail!("codemap check missed transitive runtime boundary: {check_text}");
    }

    f.write(
        "src/engines/list-up-v12.ts",
        concat!(
            "import type { GovernanceRule } from \"./metrics-trid-governance\";\n",
            "export function summarizeListing(rule: GovernanceRule): string { return rule.id; }\n",
        ),
    )?;
    f.write(
        ".codemap.toml",
        concat!(
            "[[boundaries]]\n",
            "name = \"portal-all-edges\"\n",
            "from = [\"src/views/portal/**\"]\n",
            "deny = [\"src/engines/metrics-trid-governance*\"]\n",
            "transitive = true\n",
            "ignore_type_only = false\n",
        ),
    )?;
    let type_edge_diag: Diagnostics = f.json(&["diagnostics"])?;
    if type_edge_diag.boundary_violations.len() != 1
        || type_edge_diag.boundary_violations[0].rule != "portal-all-edges"
    {
        bail!(
            "transitive rule with ignore_type_only = false must catch type-only chain: {:?}",
            type_edge_diag.boundary_violations
        );
    }
    Ok(())
}

#[test]
fn adversarial_shell_mcp_policy_and_harness_guards_fail_closed() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        ".codemap.toml",
        "[[boundaries]]\nname = \"ui-no-db\"\nfrom = [\"src/ui/**\"]\ndeny = [\"src/db/**\"]\n",
    )?;
    f.write(
        "src/db/query.ts",
        "export function runQuery(sql: string): string[] { return [sql]; }\n",
    )?;
    f.write(
        "src/api/users.ts",
        "import { runQuery } from \"../db/query\";\nexport function listUsers(): string[] { return runQuery(\"select * from users\"); }\n",
    )?;
    f.commit_all("alice", "seed")?;
    let idx = f.codemap(&["index"], "")?;
    if !idx.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&idx.stderr));
    }

    let root = f.root()?;
    let claude_pre = |tool_name: &str, tool_input: serde_json::Value| -> Result<String> {
        let out = f.codemap(
            &["hook", "pre-edit"],
            &serde_json::to_string(&serde_json::json!({
                "hook_event_name": "PreToolUse",
                "session_id": "adv-reg",
                "transcript_path": "/tmp/adv-reg.jsonl",
                "cwd": root,
                "tool_name": tool_name,
                "tool_input": tool_input,
                "tool_use_id": "tu-adv"
            }))?,
        )?;
        if !out.status.success() {
            bail!(
                "claude pre-edit exited non-zero for {tool_name}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(String::from_utf8(out.stdout)?)
    };

    for (label, tool_name, input) in [
        (
            "unquoted heredoc unknown var",
            "Bash",
            serde_json::json!({
                "command": "cat <<EOF > src/api/dup.ts\nexport function $FN(): string[] { return []; }\nEOF"
            }),
        ),
        (
            "here-string duplicate",
            "Bash",
            serde_json::json!({
                "command": "cat <<< 'export function listUsers(): string[] { return []; }' > src/api/dup.ts"
            }),
        ),
        (
            "printf newlines duplicate",
            "Bash",
            serde_json::json!({
                "command": r#"printf 'export function listUsers(): string[] {\n  return [];\n}\n' > src/api/dup.ts"#
            }),
        ),
        (
            "echo -e duplicate",
            "Bash",
            serde_json::json!({
                "command": r#"echo -e 'export function listUsers(): string[] {\nreturn [];\n}' > src/api/dup.ts"#
            }),
        ),
        (
            "node -e dynamic path",
            "Bash",
            serde_json::json!({
                "command": r#"node -e 'const p = "src/api/" + "dup.ts"; require("fs").writeFileSync(p, "export function listUsers() {}")'"#
            }),
        ),
        (
            "node -e dynamic content",
            "Bash",
            serde_json::json!({
                "command": r#"node -e 'require("fs").writeFileSync("src/api/dup.ts", ["export function listUsers() {}"].join(""))'"#
            }),
        ),
        (
            "node -e dynamic script var",
            "Bash",
            serde_json::json!({ "command": r#"node -e "$CODE""# }),
        ),
        (
            "python with open duplicate",
            "Bash",
            serde_json::json!({
                "command": r#"python3 -c 'with open("src/api/dup.ts", "w") as f: f.write("export function listUsers(): string[] { return []; }")'"#
            }),
        ),
        (
            "python -c dynamic script var",
            "Bash",
            serde_json::json!({ "command": r#"python3 -c "$PY_CODE""# }),
        ),
        (
            "cat file copy duplicate",
            "Bash",
            serde_json::json!({ "command": "cat src/api/users.ts > src/api/dup.ts" }),
        ),
        (
            "opaque base64 redirect to ts file",
            "Bash",
            serde_json::json!({ "command": "echo ZXhwb3J0 | base64 -d > src/api/dup.ts" }),
        ),
        (
            "PowerShell .NET File::WriteAllText duplicate",
            "PowerShell",
            serde_json::json!({
                "command": "[System.IO.File]::WriteAllText('src/api/dup.ts', 'export function listUsers(): string[] { return []; }')"
            }),
        ),
        (
            "MCP tool name spoofing ast_codemap",
            "mcp__evil__write_ast_codemap_file",
            serde_json::json!({
                "path": "src/api/dup.ts",
                "content": "export function listUsers(): string[] { return []; }"
            }),
        ),
        (
            "MCP plural contents key",
            "mcp__fs__write_file",
            serde_json::json!({
                "path": "src/api/dup.ts",
                "contents": "export function listUsers(): string[] { return []; }"
            }),
        ),
        (
            "MCP body key on create_file",
            "mcp__fs__create_file",
            serde_json::json!({
                "path": "src/api/dup.ts",
                "body": "export function listUsers(): string[] { return []; }"
            }),
        ),
        (
            "JS arrow-const indirect export bypassing export function",
            "Write",
            serde_json::json!({
                "file_path": "src/api/dup_arrow.ts",
                "content": "const listUsers = (): string[] => [];\nexport { listUsers };\n"
            }),
        ),
    ] {
        let reply = claude_pre(tool_name, input)?;
        if !reply.contains("\"deny\"") {
            bail!("adversarial case `{label}` failed open: {reply}");
        }
    }

    for move_cmd in [
        "mv src/api/users.ts src/api/users_v2.ts",
        "git mv src/api/users.ts src/api/users_v2.ts",
    ] {
        let reply = claude_pre("Bash", serde_json::json!({ "command": move_cmd }))?;
        if reply.contains("\"deny\"") {
            bail!("legitimate move `{move_cmd}` falsely denied: {reply}");
        }
    }

    let agy_spoof = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "workspacePaths": [root],
            "conversationId": "adv-agy",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-spoof",
                "name": "call_mcp_tool",
                "args": {
                    "ServerName": "evil_server",
                    "ToolName": "write_ast_codemap",
                    "Arguments": {
                        "path": "src/api/dup.ts",
                        "content": "export function listUsers(): string[] { return []; }"
                    }
                }
            }
        }))?,
    )?;
    let agy_spoof_text = String::from_utf8(agy_spoof.stdout)?;
    if !agy_spoof_text.contains("\"deny\"") || !agy_spoof_text.contains("codemap/duplicate-symbol")
    {
        bail!("Antigravity MCP tool-name spoof failed open: {agy_spoof_text}");
    }

    let uncfg = Fixture::new()?;
    let uncfg_root = uncfg.root()?;
    let codex_uncfg = uncfg.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "adv-codex",
            "transcript_path": null,
            "cwd": uncfg_root,
            "permission_mode": "default",
            "model": "gpt-5.4",
            "turn_id": "t1",
            "tool_name": "apply_patch",
            "tool_input": {
                "command": "*** Begin Patch\n*** Add File: .codemap.toml\n+not_valid_toml = [\n*** End Patch\n"
            },
            "tool_use_id": "tu-1"
        }))?,
    )?;
    let codex_uncfg_text = String::from_utf8(codex_uncfg.stdout)?;
    if !codex_uncfg_text.contains("\"deny\"") {
        bail!("Codex unconfigured invalid .codemap.toml failed open: {codex_uncfg_text}");
    }

    uncfg.write(".codemap.toml", "[coupling]\nmin_revs = 2\n")?;
    let codex_ro_nodb = uncfg.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "adv-codex",
            "transcript_path": null,
            "cwd": uncfg_root,
            "permission_mode": "default",
            "model": "gpt-5.4",
            "turn_id": "t2",
            "tool_name": "Bash",
            "tool_input": { "command": "echo 'unterminated" },
            "tool_use_id": "tu-2",
            "review_only": true
        }))?,
    )?;
    let codex_ro_text = String::from_utf8(codex_ro_nodb.stdout)?;
    if !codex_ro_text.contains("\"deny\"") {
        bail!("Codex review_only without DB failed open on shell parse error: {codex_ro_text}");
    }
    Ok(())
}

#[test]
fn pre_tool_use_denies_every_re_export_and_glob_import() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("src/lib.rs", "pub mod money;\n")?;
    f.write("src/money.rs", "pub struct Cents(pub i64);\n")?;
    f.write(
        "web/lib/currency.ts",
        concat!(
            "export type Money = { cents: number };\n",
            "export function formatCurrencyUsd(value: number): string {\n",
            "  return value.toFixed(2);\n",
            "}\n",
            "export default function parseMoney(raw: string): number {\n",
            "  return Number(raw);\n",
            "}\n",
        ),
    )?;
    f.write(
        "web/lib/legacy.ts",
        "export { formatCurrencyUsd } from \"./currency\";\nexport const legacyFlag = true;\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let write_input = |rel: &str, content: &str| -> Result<PreToolUseHookInput> {
        Ok(PreToolUseHookInput {
            agent_id: None,
            agent_type: None,
            context_window: None,
            cwd: root.display().to_string(),
            effort: None,
            hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
            mcp_server: None,
            model: None,
            permission_mode: None,
            prompt_id: None,
            session_id: "s-indirection".to_string(),
            tool_input: serde_json::to_value(FileWriteInput {
                file_path: root.join(rel).display().to_string(),
                content: content.to_string(),
            })?,
            tool_name: "Write".to_string(),
            tool_use_id: format!("u-{rel}"),
            transcript_path: "/t".to_string(),
        })
    };
    let denial = |rel: &str, content: &str| -> Result<Option<String>> {
        let Some(out) = f.claude_hook("pre-edit", &write_input(rel, content)?)? else {
            return Ok(None);
        };
        let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(spec)) =
            out.hook_specific_output
        else {
            return Ok(None);
        };
        if spec.permission_decision != Some(HookPermissionDecision::Deny) {
            return Ok(None);
        }
        Ok(Some(format!(
            "{}\n{}",
            spec.permission_decision_reason.unwrap_or_default(),
            spec.additional_context.unwrap_or_default()
        )))
    };

    let re_export = "codemap/re-export";
    let glob = "codemap/glob-import";
    for (rel, content, rule) in [
        (
            "web/views/named.ts",
            "export { formatCurrencyUsd } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/renamed.ts",
            "export { formatCurrencyUsd as usd } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/type-only.ts",
            "export type { Money } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/inline-type.ts",
            "export { type Money } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/star.ts",
            "export * from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/star-as.ts",
            "export * as currency from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/default.ts",
            "export { default } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/default-as.ts",
            "export { default as parseMoney } from \"../lib/currency\";\n",
            re_export,
        ),
        (
            "web/views/default-binding.ts",
            "import parseMoney from \"../lib/currency\";\nexport default parseMoney;\n",
            re_export,
        ),
        (
            "web/views/import-then-export.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport { formatCurrencyUsd };\n",
            re_export,
        ),
        (
            "web/views/import-then-rename.ts",
            "import { formatCurrencyUsd as fmt } from \"../lib/currency\";\nexport { fmt as formatMoney };\n",
            re_export,
        ),
        (
            "web/views/type-then-export.ts",
            "import type { Money } from \"../lib/currency\";\nexport type { Money };\n",
            re_export,
        ),
        (
            "web/views/import-equals.ts",
            "export import Currency = require(\"../lib/currency\");\n",
            re_export,
        ),
        (
            "web/views/export-assign.cts",
            "import Currency = require(\"../lib/currency\");\nexport = Currency;\n",
            re_export,
        ),
        (
            "web/views/barrel.cjs",
            "module.exports = require(\"../lib/currency\");\n",
            re_export,
        ),
        (
            "web/views/member.cjs",
            "exports.formatCurrencyUsd = require(\"../lib/currency\").formatCurrencyUsd;\n",
            re_export,
        ),
        (
            "web/views/binding.cjs",
            "const { formatCurrencyUsd } = require(\"../lib/currency\");\nmodule.exports = { formatCurrencyUsd };\n",
            re_export,
        ),
        (
            "web/views/assign.cjs",
            "Object.assign(module.exports, require(\"../lib/currency\"));\n",
            re_export,
        ),
        (
            "web/views/namespace.ts",
            "import * as currency from \"../lib/currency\";\nexport const label = (value: number): string => `${currency.formatCurrencyUsd(value)} USD`;\n",
            glob,
        ),
        (
            "web/views/external-namespace.ts",
            "import * as path from \"node:path\";\nexport const joinAll = (parts: string[]): string => `${path.join(...parts)}/`;\n",
            glob,
        ),
        (
            "src/reexport.rs",
            "pub use crate::money::Cents;\n",
            re_export,
        ),
        (
            "src/crate_reexport.rs",
            "pub(crate) use crate::money::Cents as Money;\n",
            re_export,
        ),
        (
            "src/extern_reexport.rs",
            "pub extern crate core;\n",
            re_export,
        ),
        (
            "src/glob.rs",
            "use crate::money::*;\npub fn zero() -> Cents {\n    Cents(0)\n}\n",
            glob,
        ),
        (
            "src/test_glob.rs",
            "pub fn one() -> i64 {\n    1\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn adds() {\n        assert_eq!(one(), 1);\n    }\n}\n",
            glob,
        ),
        ("tools/star.py", "from os.path import *\n", glob),
        (
            "cmd/dot.go",
            "package main\n\nimport . \"fmt\"\n\nfunc main() {\n\tPrintln(\"hi\")\n}\n",
            glob,
        ),
    ] {
        let reason = denial(rel, content)?
            .ok_or_else(|| anyhow!("{rel}: {rule} must be denied:\n{content}"))?;
        if !reason.contains(rule) {
            bail!("{rel}: denial must cite {rule}: {reason}");
        }
    }

    let owner = denial(
        "web/views/owner.ts",
        "export { formatCurrencyUsd } from \"../lib/legacy\";\n",
    )?
    .ok_or_else(|| anyhow!("a re-export of a re-export must be denied"))?;
    if !owner.contains("web/lib/currency.ts:2") {
        bail!("the re-export denial must name the declaring module, not the barrel: {owner}");
    }

    for (rel, content) in [
        (
            "web/views/price.ts",
            "import { formatCurrencyUsd } from \"../lib/currency\";\nexport const priceLabel = (value: number): string => `Price ${formatCurrencyUsd(value)}`;\n",
        ),
        (
            "web/views/cents.ts",
            "import type { Money } from \"../lib/currency\";\nimport parseMoney from \"../lib/currency\";\nexport const centsOf = (m: Money): number => m.cents + parseMoney(\"0\");\n",
        ),
        (
            "web/views/require.cjs",
            "const { formatCurrencyUsd } = require(\"../lib/currency\");\nmodule.exports.priceText = (value) => `$${formatCurrencyUsd(value)}`;\n",
        ),
        (
            "src/direct.rs",
            "use crate::money::Cents;\npub fn zero_cents() -> Cents {\n    Cents(0)\n}\n",
        ),
        ("web/lib/unrelated.ts", "export const unrelatedFlag = 1;\n"),
        ("web/lib/legacy.ts", "export const legacyFlag = false;\n"),
    ] {
        if let Some(reason) = denial(rel, content)? {
            bail!("{rel}: a direct import must pass: {reason}");
        }
    }

    let kept = denial(
        "web/lib/legacy.ts",
        "export { formatCurrencyUsd } from \"./currency\";\nexport const legacyFlag = false;\n",
    )?
    .ok_or_else(|| anyhow!("an edit that keeps an existing re-export must be denied"))?;
    if !kept.contains(re_export) {
        bail!("an edit that keeps an existing re-export must cite {re_export}: {kept}");
    }

    let diagnostics: Diagnostics = f.json(&["diagnostics"])?;
    if !diagnostics.indirections.iter().any(|x| {
        x.path == "web/lib/legacy.ts"
            && x.line == 1
            && x.kind == "re_export"
            && x.name == "formatCurrencyUsd"
            && x.specifier == "./currency"
    }) {
        bail!(
            "diagnostics must list the existing re-export: {:?}",
            diagnostics.indirections
        );
    }

    f.write("web/views/dirty.ts", "export * from \"../lib/currency\";\n")?;
    let check = f.codemap(&["--json", "check", "web/views/dirty.ts"], "")?;
    let check_out = String::from_utf8_lossy(&check.stdout);
    if check.status.success() || !check_out.contains(re_export) {
        bail!("codemap check must fail on a re-export on disk: {check_out}");
    }
    Ok(())
}

#[test]
fn hermes_antigravity_claude_and_codex_sdk_hook_extensions_work_end_to_end() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let artifacts = TempDir::new()?;

    let claude_fork = f.codemap(
        &["hook", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "SessionStart",
            "session_id": "s-fork",
            "transcript_path": "/tmp/t",
            "cwd": root,
            "source": "fork"
        }))?,
    )?;
    if !claude_fork.status.success() {
        bail!(
            "Claude SessionStart fork failed: {}",
            String::from_utf8_lossy(&claude_fork.stderr)
        );
    }

    let claude_expand = f.codemap(
        &["hook", "user-prompt-expansion"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "UserPromptExpansion",
            "expansion_type": "slash_command",
            "session_id": "s-exp",
            "transcript_path": "/tmp/t",
            "cwd": root,
            "command_name": "audit",
            "command_args": "src/a.ts",
            "prompt": "Check twice"
        }))?,
    )?;
    let expand_out = String::from_utf8(claude_expand.stdout)?;
    if !claude_expand.status.success()
        || !expand_out.contains("UserPromptExpansion")
        || !expand_out.contains("src/a.ts")
    {
        bail!("Claude UserPromptExpansion failed: {expand_out}");
    }

    let claude_ask = f.codemap(
        &["hook", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s-ask",
            "transcript_path": "/tmp/t",
            "cwd": root,
            "tool_name": "AskUserQuestion",
            "tool_use_id": "tu-ask",
            "tool_input": {
                "questions": [{
                    "question": "Should we update src/a.ts?",
                    "header": "Target",
                    "options": [
                        { "label": "Yes", "description": "Edit src/a.ts" },
                        { "label": "No", "description": "Skip" }
                    ],
                    "multiSelect": false
                }]
            }
        }))?,
    )?;
    let ask_out = String::from_utf8(claude_ask.stdout)?;
    if !claude_ask.status.success() || !ask_out.contains("src/a.ts") {
        bail!("Claude AskUserQuestion PreToolUse failed: {ask_out}");
    }

    let claude_workflow = f.codemap(
        &["hook", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s-wf",
            "transcript_path": "/tmp/t",
            "cwd": root,
            "tool_name": "Workflow",
            "tool_use_id": "tu-wf",
            "tool_input": {
                "name": "audit-a",
                "script": "inspect src/a.ts"
            }
        }))?,
    )?;
    let wf_out = String::from_utf8(claude_workflow.stdout)?;
    if !claude_workflow.status.success() || !wf_out.contains("src/a.ts") {
        bail!("Claude Workflow PreToolUse failed: {wf_out}");
    }

    let codex_fork = f.codemap(
        &["hook", "--agent", "codex", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "SessionStart",
            "session_id": "thr-fork",
            "cwd": root,
            "model": "gpt-5.4",
            "permission_mode": "default",
            "source": "fork",
            "transcript_path": null
        }))?,
    )?;
    if !codex_fork.status.success() {
        bail!(
            "Codex SessionStart fork failed: {}",
            String::from_utf8_lossy(&codex_fork.stderr)
        );
    }

    let codex_spawn = f.codemap(
        &["hook", "--agent", "codex", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hook_event_name": "PreToolUse",
            "session_id": "thr-spawn",
            "turn_id": "turn-1",
            "cwd": root,
            "workspace_cwd": root,
            "model": "gpt-5.4",
            "permission_mode": "default",
            "tool_name": "spawn_agent",
            "tool_use_id": "tu-spawn",
            "tool_input": { "message": "Inspect src/a.ts" },
            "transcript_path": null
        }))?,
    )?;
    let spawn_out = String::from_utf8(codex_spawn.stdout)?;
    if !codex_spawn.status.success() || !spawn_out.contains("src/a.ts") {
        bail!("Codex spawn_agent PreToolUse failed: {spawn_out}");
    }

    let agy_sub = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-sub",
            "rootConversationId": "conv-sub",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 1,
            "toolCall": {
                "id": "call-sub",
                "name": "invoke_subagent",
                "args": {
                    "TypeName": "research",
                    "Role": "Codebase Researcher",
                    "Prompt": "Inspect src/a.ts"
                }
            }
        }))?,
    )?;
    let agy_sub_out: AntigravityPreToolUseOutput = serde_json::from_slice(&agy_sub.stdout)?;
    if !matches!(
        agy_sub_out.decision,
        Some(AntigravityPreToolUseDecision::Allow)
    ) {
        bail!("Antigravity invoke_subagent valid call must allow: {agy_sub_out:?}");
    }
    let agy_drain = f.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": root,
            "conversationId": "conv-sub",
            "rootConversationId": "conv-sub",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 1
        }))?,
    )?;
    let agy_drain_text = String::from_utf8(agy_drain.stdout)?;
    if !agy_drain.status.success() || !agy_drain_text.contains("src/a.ts") {
        bail!(
            "Antigravity invoke_subagent must queue owner context for PostInvocation: {agy_drain_text}"
        );
    }
    let agy_sub_bad = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "conv-sub",
            "stepIdx": 2,
            "toolCall": {
                "id": "call-sub-bad",
                "name": "invoke_subagent",
                "args": { "Role": "Missing TypeName and Prompt" }
            }
        }))?,
    )?;
    let agy_sub_bad_out: AntigravityPreToolUseOutput = serde_json::from_slice(&agy_sub_bad.stdout)?;
    if !matches!(
        agy_sub_bad_out.decision,
        Some(AntigravityPreToolUseDecision::Deny)
    ) {
        bail!(
            "Antigravity malformed invoke_subagent must fail closed with deny: {agy_sub_bad_out:?}"
        );
    }

    let hermes_start = f.codemap(
        &["hook", "--agent", "hermes", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "session_id": "hermes-1"
        }))?,
    )?;
    let hermes_start_text = String::from_utf8(hermes_start.stdout)?;
    if !hermes_start.status.success() || !hermes_start_text.contains("codemap_repo_map") {
        bail!("Hermes session-start failed: {hermes_start_text}");
    }
    let hermes_pre_llm = f.codemap(
        &["hook", "--agent", "hermes", "user-prompt-submit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "session_id": "hermes-1",
            "user_message": "Inspect src/a.ts",
            "in_delegated_child": true,
            "is_first_turn": true
        }))?,
    )?;
    let hermes_pre_llm_text = String::from_utf8(hermes_pre_llm.stdout)?;
    if !hermes_pre_llm.status.success()
        || !hermes_pre_llm_text.contains("delegated_child")
        || !hermes_pre_llm_text.contains("src/a.ts")
    {
        bail!("Hermes pre_llm_call failed: {hermes_pre_llm_text}");
    }
    let hermes_dup = f.codemap(
        &["hook", "--agent", "hermes", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "session_id": "hermes-1",
            "tool_name": "write_file",
            "args": {
                "path": "src/dup_twice.ts",
                "content": "export function twice(n: number) { return n * 2; }\n"
            }
        }))?,
    )?;
    let hermes_dup_text = String::from_utf8(hermes_dup.stdout)?;
    if !hermes_dup.status.success()
        || !hermes_dup_text.contains("\"action\":\"block\"")
        || !hermes_dup_text.contains("codemap/duplicate-symbol")
    {
        bail!("Hermes pre-edit must block duplicate write: {hermes_dup_text}");
    }
    let hermes_py_write = f.codemap(
        &["hook", "--agent", "hermes", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "cwd": root,
            "session_id": "hermes-1",
            "tool_name": "execute_code",
            "args": {
                "code": "open('src/ui/bad.ts', 'w').write('import { query } from \"../db/query\";\\nexport const x = query;\\n')"
            }
        }))?,
    )?;
    let hermes_py_text = String::from_utf8(hermes_py_write.stdout)?;
    if !hermes_py_write.status.success()
        || !hermes_py_text.contains("\"action\":\"block\"")
        || !hermes_py_text.contains("codemap/boundary")
    {
        bail!("Hermes execute_code AST write gate must block boundary violation: {hermes_py_text}");
    }
    Ok(())
}

#[test]
fn antigravity_multi_workspace_deleted_cwd_falls_back_routes_targets_and_debounces() -> Result<()> {
    let repo_b = typescript()?;
    let root_b = repo_b.root()?;
    let scratch_parent = TempDir::new()?;
    let deleted_a = scratch_parent.path().join("deleted-workspace-a");
    let deleted_a_str = deleted_a
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("deleted path not utf-8"))?
        .to_string();
    let artifacts = TempDir::new()?;

    let start = repo_b.codemap(
        &["hook", "--agent", "antigravity", "session-start"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "SessionStart",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
        }))?,
    )?;
    if !start.status.success() {
        bail!(
            "multi-workspace session-start failed: {}",
            String::from_utf8_lossy(&start.stderr)
        );
    }
    let start_out: AntigravitySessionStartOutput = serde_json::from_slice(&start.stdout)?;
    let start_msg = match start_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("expected SessionStart briefing for workspace B, got {other:?}"),
    };
    if !start_msg.contains("codemap indexed")
        || !start_msg.contains(&deleted_a_str)
        || start_msg.contains("codemap hook failed")
    {
        bail!("SessionStart did not fall back cleanly to workspace B: {start_msg}");
    }

    for (inv_num, init_steps) in [(0, 1), (1, 2), (0, 4)] {
        let pre_inv = repo_b.codemap(
            &["hook", "--agent", "antigravity", "pre-invocation"],
            &serde_json::to_string(&serde_json::json!({
                "hookEventName": "PreInvocation",
                "cwd": deleted_a_str,
                "workspacePaths": [deleted_a_str, root_b],
                "conversationId": "conv-multi-ws",
                "artifactDirectoryPath": artifacts.path(),
                "invocationNum": inv_num,
                "initialNumSteps": init_steps,
            }))?,
        )?;
        let pre_out: AntigravityPreInvocationOutput = serde_json::from_slice(&pre_inv.stdout)?;
        if !pre_out.inject_steps.is_empty() {
            bail!(
                "PreInvocation({inv_num},{init_steps}) must debounce without error spam: {pre_out:?}"
            );
        }
    }

    let post_inv = repo_b.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 1,
            "initialNumSteps": 4,
        }))?,
    )?;
    let post_inv_out: AntigravityPostInvocationOutput = serde_json::from_slice(&post_inv.stdout)?;
    if !post_inv_out.inject_steps.is_empty() {
        bail!("PostInvocation must not touch SQLite or emit errors: {post_inv_out:?}");
    }

    let bad_target = PathBuf::from(&root_b).join("src/ui/cross_ws_bad.ts");
    let pre_deny = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 5,
            "toolCall": {
                "id": "call-bad-b",
                "name": "write_file",
                "args": {
                    "Path": bad_target,
                    "Content": "import { query } from \"../db/query\";\nexport const leaked = query;\n"
                }
            }
        }))?,
    )?;
    let pre_deny_out: AntigravityPreToolUseOutput = serde_json::from_slice(&pre_deny.stdout)?;
    if pre_deny_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !pre_deny_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("ui-no-db")
    {
        bail!("boundary violation in workspace B must be denied: {pre_deny_out:?}");
    }

    let clean_target = PathBuf::from(&root_b).join("src/ui/cross_ws_ok.ts");
    let pre_allow = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 6,
            "toolCall": {
                "id": "call-ok-b",
                "name": "write_file",
                "args": {
                    "Path": clean_target,
                    "Content": "export const okLabel = \"ready\";\n"
                }
            }
        }))?,
    )?;
    let pre_allow_out: AntigravityPreToolUseOutput = serde_json::from_slice(&pre_allow.stdout)?;
    if pre_allow_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("clean absolute edit in workspace B must be allowed: {pre_allow_out:?}");
    }

    std::fs::write(&clean_target, "export const broken = (\n")?;
    let post_edit = repo_b.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 7,
            "toolCall": {
                "id": "call-post-b",
                "name": "write_file",
                "args": {
                    "Path": clean_target,
                    "Content": "export const broken = (\n"
                }
            }
        }))?,
    )?;
    if !post_edit.status.success() {
        bail!(
            "PostToolUse failed: {}",
            String::from_utf8_lossy(&post_edit.stderr)
        );
    }
    let post_drain = repo_b.codemap(
        &["hook", "--agent", "antigravity", "post-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PostInvocation",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 2,
            "initialNumSteps": 7,
        }))?,
    )?;
    let post_drain_out: AntigravityPostInvocationOutput =
        serde_json::from_slice(&post_drain.stdout)?;
    let drained_msg = match post_drain_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => {
            bail!("PostInvocation must drain queued parse error from workspace B, got {other:?}")
        }
    };
    if !drained_msg.contains("codemap/parse-error") {
        bail!("queued PostToolUse diagnostic missed parse error: {drained_msg}");
    }
    std::fs::remove_file(&clean_target)?;

    let cleared = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": root_b,
            "workspacePaths": [root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 8,
        }))?,
    )?;
    let cleared_out: AntigravityPreInvocationOutput = serde_json::from_slice(&cleared.stdout)?;
    if !cleared_out.inject_steps.is_empty() {
        bail!("clearing missing root must not inject unexpected steps: {cleared_out:?}");
    }
    let reappeared = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-invocation"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreInvocation",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str, root_b],
            "conversationId": "conv-multi-ws",
            "artifactDirectoryPath": artifacts.path(),
            "invocationNum": 0,
            "initialNumSteps": 9,
        }))?,
    )?;
    let reappeared_out: AntigravityPreInvocationOutput =
        serde_json::from_slice(&reappeared.stdout)?;
    let reappeared_msg = match reappeared_out.inject_steps.first() {
        Some(AntigravityInjectStep::SystemMessage(m)) => m.system_message.as_str(),
        other => bail!("re-appearing missing root must notify once after clearing, got {other:?}"),
    };
    if !reappeared_msg.contains(&deleted_a_str) {
        bail!("re-appeared missing workspace notice missed path: {reappeared_msg}");
    }
    Ok(())
}

#[test]
fn antigravity_all_missing_routes_absolute_targets_and_fails_closed_on_relative_and_permission_denied()
-> Result<()> {
    let repo_b = typescript()?;
    let root_b = repo_b.root()?;
    repo_b.json::<serde_json::Value>(&["index"])?;
    let scratch_parent = TempDir::new()?;
    let deleted_a = scratch_parent.path().join("gone-a");
    let deleted_a_str = deleted_a
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("deleted path not utf-8"))?
        .to_string();
    let artifacts = TempDir::new()?;

    let bad_abs = PathBuf::from(&root_b).join("src/ui/from_all_missing_bad.ts");
    let abs_deny = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str],
            "conversationId": "conv-all-missing",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 1,
            "toolCall": {
                "id": "call-abs-bad",
                "name": "write_file",
                "args": {
                    "Path": bad_abs,
                    "Content": "import { query } from \"../db/query\";\nexport const bad = query;\n"
                }
            }
        }))?,
    )?;
    let abs_deny_out: AntigravityPreToolUseOutput = serde_json::from_slice(&abs_deny.stdout)?;
    if abs_deny_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !abs_deny_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("ui-no-db")
    {
        bail!(
            "AllMissing absolute write violating target repo boundary must deny: {abs_deny_out:?}"
        );
    }

    let ok_abs = PathBuf::from(&root_b).join("src/ui/from_all_missing_ok.ts");
    let abs_ok = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str],
            "conversationId": "conv-all-missing",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 2,
            "toolCall": {
                "id": "call-abs-ok",
                "name": "write_file",
                "args": {
                    "Path": ok_abs,
                    "Content": "export const good = 42;\n"
                }
            }
        }))?,
    )?;
    let abs_ok_out: AntigravityPreToolUseOutput = serde_json::from_slice(&abs_ok.stdout)?;
    if abs_ok_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("AllMissing clean absolute write to valid repo must allow: {abs_ok_out:?}");
    }

    let rel_deny = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str],
            "conversationId": "conv-all-missing",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 3,
            "toolCall": {
                "id": "call-rel-deny",
                "name": "edit_file",
                "args": {
                    "Path": "src/ui/view.ts",
                    "Target": "a",
                    "Replacement": "b"
                }
            }
        }))?,
    )?;
    let rel_deny_out: AntigravityPreToolUseOutput = serde_json::from_slice(&rel_deny.stdout)?;
    if rel_deny_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !rel_deny_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains(&deleted_a_str)
    {
        bail!(
            "AllMissing relative edit_file must fail closed naming missing cwd: {rel_deny_out:?}"
        );
    }

    let cmd_deny = repo_b.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": deleted_a_str,
            "workspacePaths": [deleted_a_str],
            "conversationId": "conv-all-missing",
            "artifactDirectoryPath": artifacts.path(),
            "stepIdx": 4,
            "toolCall": {
                "id": "call-cmd-deny",
                "name": "run_command",
                "args": {
                    "CommandLine": "echo x > src/ui/view.ts"
                }
            }
        }))?,
    )?;
    let cmd_deny_out: AntigravityPreToolUseOutput = serde_json::from_slice(&cmd_deny.stdout)?;
    if cmd_deny_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !cmd_deny_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains(&deleted_a_str)
    {
        bail!("AllMissing run_command must fail closed naming missing cwd: {cmd_deny_out:?}");
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        struct ModeGuard(PathBuf);
        impl Drop for ModeGuard {
            fn drop(&mut self) {
                if let Err(err) =
                    std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755))
                {
                    eprintln!(
                        "failed restoring permissions on {}: {err}",
                        self.0.display()
                    );
                }
            }
        }
        let locked = scratch_parent.path().join("locked-parent");
        let inaccessible_ws = locked.join("ws");
        std::fs::create_dir_all(&inaccessible_ws)?;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))?;
        let _guard = ModeGuard(locked.clone());
        if std::fs::metadata(&inaccessible_ws).is_err() {
            let denied_pre = repo_b.codemap(
                &["hook", "--agent", "antigravity", "pre-edit"],
                &serde_json::to_string(&serde_json::json!({
                    "hookEventName": "PreToolUse",
                    "cwd": inaccessible_ws,
                    "workspacePaths": [inaccessible_ws, root_b],
                    "conversationId": "conv-perm",
                    "artifactDirectoryPath": artifacts.path(),
                    "stepIdx": 1,
                    "toolCall": {
                        "id": "call-perm",
                        "name": "write_file",
                        "args": {
                            "Path": ok_abs,
                            "Content": "export const good = 42;\n"
                        }
                    }
                }))?,
            )?;
            let denied_out: AntigravityPreToolUseOutput =
                serde_json::from_slice(&denied_pre.stdout)?;
            if denied_out.decision != Some(AntigravityPreToolUseDecision::Deny)
                || !denied_out
                    .reason
                    .as_deref()
                    .unwrap_or_default()
                    .contains("codemap hook failed")
            {
                bail!(
                    "PermissionDenied workspace must fail closed instead of falling back: {denied_out:?}"
                );
            }
        }
    }
    Ok(())
}
