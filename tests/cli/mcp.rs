use crate::support::Fixture;
use crate::support::codemap_bin;
use crate::support::mcp::first_text_content;
use crate::support::mcp::mcp_call_result;
use crate::support::mcp::mcp_call_tool_request;
use crate::support::mcp::mcp_exchange;
use crate::support::mcp::mcp_init_request;
use crate::support::mcp::mcp_initialized_notification;
use crate::support::mcp::mcp_list_tools_request;
use crate::support::typescript;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::claude_code_tools::FileWriteInput;
use codemap::render::Diagnostics;
use rmcp::model::JsonObject;
use rmcp::model::JsonRpcResponse;
use rmcp::model::ServerJsonRpcMessage;
use rmcp::model::ServerResult;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;
use std::process::Command;
use std::process::Stdio;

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

#[cfg(unix)]
#[test]
fn mcp_survives_deleted_process_cwd() -> Result<()> {
    use crate::support::Fixture;
    use codemap::render::FileContext;
    use rmcp::model::{
        CallToolRequest, CallToolRequestParams, CallToolResult, ClientCapabilities,
        ClientJsonRpcMessage, ClientNotification, ClientRequest, Implementation, InitializeRequest,
        InitializeRequestParams, InitializedNotification, RequestId,
    };
    use tempfile::TempDir;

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
fn mcp_reads_a_configured_non_git_work_tree() -> Result<()> {
    let f = Fixture::new()?;
    std::fs::remove_dir_all(f.repo.path().join(".git"))?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.init()?;
    let args: JsonObject = serde_json::from_value(serde_json::json!({
        "repo": f.root()?,
        "path_prefix": "src"
    }))?;
    let responses = mcp_exchange(
        &f,
        &[
            mcp_init_request(1, "non-git-test"),
            mcp_initialized_notification(),
            mcp_call_tool_request(2, "diagnostics", args),
        ],
    )?;
    let result = mcp_call_result(&responses[1])?;
    let content = result
        .structured_content
        .clone()
        .ok_or_else(|| anyhow!("missing non-git diagnostics content"))?;
    if content["truncated"] != false || content["unresolved_imports"] != serde_json::json!([]) {
        bail!("unexpected non-git MCP diagnostics: {content}");
    }
    Ok(())
}

#[test]
fn cli_check_rejects_out_of_repository_paths() -> Result<()> {
    let f = typescript()?;
    f.json::<serde_json::Value>(&["index"])?;
    let outside = tempfile::tempdir()?;
    let outside_path = outside.path().join("outside.ts").display().to_string();
    let output = f.codemap(&["check", "--json", &outside_path], "")?;
    if output.status.success()
        || !String::from_utf8_lossy(&output.stderr).contains("outside repository")
    {
        bail!("out-of-repository path was silently accepted: {output:?}");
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
