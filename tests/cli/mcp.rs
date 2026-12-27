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
use anyhow::Context;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::claude_code_hooks::{
    HookPermissionDecision, PreToolUseHookSpecificOutput, SyncHookJsonOutput,
    SyncHookJsonOutputHookSpecificOutput,
};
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
fn mcp_server_lists_method_specific_annotations_and_returns_structured_content() -> Result<()> {
    let f = typescript()?;
    let nowhere_args: JsonObject =
        serde_json::from_value(serde_json::to_value(codemap::mcp::PathArgs {
            path: "src/nowhere.ts".to_string(),
            repo: None,
            max_chars: None,
            cursor: None,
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
    let instructions = init
        .instructions
        .as_deref()
        .context("missing MCP instructions")?;
    if instructions.len() > 4096 {
        bail!("instructions exceeded 4096 bytes");
    }
    for field in [
        "coverage_complete",
        "selection_complete",
        "changed_not_indexed",
    ] {
        if !instructions.contains(field) {
            bail!("MCP instructions omitted {field}");
        }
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
        let annotations = t
            .annotations
            .as_ref()
            .ok_or_else(|| anyhow!("missing hints for {}", t.name))?;
        let expected = match t.name.as_ref() {
            "hook_evaluate" => (Some(false), Some(true), Some(false), Some(false)),
            "check_edits" | "diagnostics" | "file_context" | "impact" | "ownership"
            | "project_info" | "repo_map" | "symbol_search" => {
                (Some(true), None, None, Some(false))
            }
            other => bail!("unclassified tool {other}"),
        };
        if (
            annotations.read_only_hint,
            annotations.destructive_hint,
            annotations.idempotent_hint,
            annotations.open_world_hint,
        ) != expected
        {
            bail!("unexpected hints for {}: {annotations:?}", t.name);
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
            cursor: None,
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
    if check_res.is_error == Some(true)
        || check_val["ok"] != serde_json::Value::Bool(false)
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
    if eval_res.is_error == Some(true)
        || !eval_text.contains("\"deny\"")
        || !eval_text.contains("codemap/duplicate-symbol")
    {
        bail!("MCP hook_evaluate failed to deny stringified PreToolUse duplicate: {eval_text}");
    }
    Ok(())
}

fn publication_preflight(response: &ServerJsonRpcMessage) -> Result<PreToolUseHookSpecificOutput> {
    let result = mcp_call_result(response)?;
    if result.is_error == Some(true) {
        bail!("publication preflight failed: {result:?}");
    }
    let output: SyncHookJsonOutput = serde_json::from_value(
        result
            .structured_content
            .clone()
            .ok_or_else(|| anyhow!("missing publication preflight output"))?,
    )?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(pre)) =
        output.hook_specific_output
    else {
        bail!("expected PreToolUse decision: {output:?}");
    };
    Ok(pre)
}

#[test]
fn resident_hook_checks_the_final_ordered_publish_without_writing() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let file = "src/db/query.ts";
    let original = "\u{feff}export const query = 1;\r\n";
    f.write(file, original)?;
    let expected = crate::support::release::sha256_hex(&root.join(file))?;
    f.json::<serde_json::Value>(&["index"])?;
    for (case, (last, outcome)) in [
        (
            serde_json::json!({"target":"temp + temp","replacement":"2"}),
            "context",
        ),
        (
            serde_json::json!({"target":"temp","replacement":"2","replaceAll":true}),
            "context",
        ),
        (
            serde_json::json!({"target":"temp + temp","replacement":"2; export const view = 4"}),
            "deny",
        ),
        (
            serde_json::json!({"target":"temp","replacement":"2"}),
            "error",
        ),
        (
            serde_json::json!({"target":"missing","replacement":"2"}),
            "error",
        ),
        (
            serde_json::json!({"target":"temp","replacement":"2","replaceAll":"true"}),
            "error",
        ),
        (serde_json::json!({"target":"temp"}), "error"),
        (serde_json::json!({"target":"", "replacement":"x"}), "error"),
        (serde_json::json!(["temp + temp", "2", false]), "error"),
    ]
    .into_iter()
    .enumerate()
    {
        let input = serde_json::json!({"expected":{(file):expected},"artifacts":[{"path":file,"edits":[
            {"target":"  export const query = 1;", "replacement":"  export const query = temp + temp;"},last
        ]}]});
        let args = serde_json::from_value(serde_json::json!({
            "agent":"claude", "action":"pre-edit", "payload":{
                "hook_event_name":"PreToolUse", "session_id":format!("ordered-{case}"), "transcript_path":"/t",
                "cwd":root, "tool_name":"mcp__plugin_oxcgen_oxcgen__oxcgen_publish",
                "tool_use_id":"publish", "tool_input":serde_json::to_string(&input)?
            }
        }))?;
        let responses = mcp_exchange(
            &f,
            &[
                mcp_init_request(1, "ordered-edits"),
                mcp_initialized_notification(),
                mcp_call_tool_request(2, "hook_evaluate", args),
            ],
        )?;
        let [_, response] = responses.as_slice() else {
            bail!("expected initialization and publication replies");
        };
        let pre = publication_preflight(response)?;
        let reason = pre
            .permission_decision_reason
            .as_deref()
            .unwrap_or_default();
        let denied = pre.permission_decision == Some(HookPermissionDecision::Deny);
        let matches = match outcome {
            "context" => {
                pre.permission_decision.is_none()
                    && pre.additional_context.as_deref().is_some_and(|context| {
                        context.contains("codemap context for src/db/query.ts")
                    })
            }
            "deny" => denied && reason.contains("codemap/duplicate-symbol"),
            "error" => denied && reason.contains("invalid edit payload"),
            _ => bail!("unexpected test outcome"),
        };
        if !matches {
            bail!("expected {outcome} for {last}, got {pre:?}");
        }
        if std::fs::read_to_string(root.join(file))? != original {
            bail!("preflight modified the file");
        }
    }
    Ok(())
}

#[test]
fn ordered_publish_rejects_invalid_scope_before_applying_edits() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let file = "src/db/query.ts";
    let original = crate::support::release::sha256_hex(&root.join(file))?;
    f.json::<serde_json::Value>(&["index"])?;
    let outside = tempfile::tempdir()?;
    std::os::unix::fs::symlink(outside.path(), root.join("outside"))?;
    let valid = serde_json::json!({"path":file,"edits":[{"target":"1;","replacement":"2;"}]});
    let mut frames = vec![
        mcp_init_request(1, "publication-input"),
        mcp_initialized_notification(),
    ];
    let mut reasons = Vec::new();
    for (input, reason) in [
        (
            serde_json::json!({"artifacts":[valid]}),
            "invalid oxcgen_publish request",
        ),
        (
            serde_json::json!({"artifacts":[valid],"expected":1}),
            "invalid oxcgen_publish request",
        ),
        (
            serde_json::json!({"artifacts":[valid],"expected":{},"cwd":42}),
            "invalid oxcgen_publish request",
        ),
        (
            serde_json::json!({"artifacts":[valid],"expected":{}}),
            "Missing expected source state",
        ),
        (
            serde_json::json!({"artifacts":[valid],"expected":{(file):"bad"}}),
            "Invalid publication hash",
        ),
        (
            serde_json::json!({"artifacts":[valid],"expected":{(file):"0".repeat(64)}}),
            "Stale source",
        ),
        (
            serde_json::json!({"artifacts":[{"path":file,"content":"export const query = 2;\n"}],"expected":{(file):null}}),
            "Stale source",
        ),
        (
            serde_json::json!({"artifacts":[{"path":file,"content":null}],"expected":{(file):"0".repeat(64)}}),
            "Stale source",
        ),
        (
            serde_json::json!({"artifacts":[valid],"expected":{(file):original},"expectedHashes":{(file):null}}),
            "expectedHashes",
        ),
        (
            serde_json::json!({"artifacts":[valid],"expected":{(file):original,"src/other.ts":null}}),
            "Unexpected preimage",
        ),
        (
            serde_json::json!({"artifacts":[valid],"expected":{(file):original,"./src/db/query.ts":null}}),
            "Conflicting expected source state",
        ),
        (
            serde_json::json!({"artifacts":[valid,valid],"expected":{(file):original}}),
            "Duplicate publication path",
        ),
        (
            serde_json::json!({"artifacts":[valid,{"path":"SRC/db/query.ts","content":null}],"expected":{(file):original}}),
            "Duplicate publication path",
        ),
        (
            serde_json::json!({"artifacts":[{"path":"../other.ts","content":null}],"expected":{}}),
            "escapes project",
        ),
        (
            serde_json::json!({"artifacts":[{"path":"outside/t.ts","content":null}],"expected":{"outside/t.ts":null}}),
            "escapes project",
        ),
        (
            serde_json::json!({"artifacts":[{"path":".git/config","content":null}],"expected":{".git/config":null}}),
            "protected path",
        ),
        (
            serde_json::json!({"artifacts":[{"path":"src/../.claude/a.ts","content":null}],"expected":{".claude/a.ts":null}}),
            "Reserved publication path",
        ),
    ] {
        let id = i64::try_from(frames.len())?;
        let args = serde_json::from_value(serde_json::json!({
            "agent":"claude","action":"pre-edit","payload":{
                "hook_event_name":"PreToolUse","session_id":format!("invalid-{id}"),"transcript_path":"/t",
                "cwd":root,"tool_name":"mcp__plugin_oxcgen_oxcgen__oxcgen_publish",
                "tool_use_id":"publish","tool_input":input
            }
        }))?;
        frames.push(mcp_call_tool_request(id, "hook_evaluate", args));
        reasons.push(reason);
    }
    let responses = mcp_exchange(&f, &frames)?;
    if responses.len() != reasons.len() + 1 {
        bail!("missing preflight replies");
    }
    for (reply, reason) in responses.iter().skip(1).zip(reasons) {
        let pre = publication_preflight(reply)?;
        if pre.permission_decision != Some(HookPermissionDecision::Deny)
            || !pre
                .permission_decision_reason
                .as_deref()
                .is_some_and(|message| message.contains(reason))
        {
            bail!("expected native refusal {reason}: {pre:?}");
        }
    }
    if original != crate::support::release::sha256_hex(&root.join(file))?
        || outside.path().join("t.ts").try_exists()?
    {
        bail!("invalid publication touched disk");
    }
    Ok(())
}

#[test]
fn rule_only_proposals_recheck_surviving_callers_and_newly_visible_sources() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write("provider.ts", "export const x = 1;")?;
    f.write("caller.ts", "import './provider';")?;
    f.write(".ignore", "hidden.ts\n")?;
    f.write("hidden.ts", "import './missing';")?;
    for (rule, extra, error_path) in [
        ("hidden.ts\nprovider.ts\n", None, Some("caller.ts")),
        (
            "hidden.ts\nprovider.ts\n",
            Some("other.ts"),
            Some("caller.ts"),
        ),
        ("hidden.ts\nprovider.ts\ncaller.ts\n", None, None),
        ("hidden.ts\nother.ts\n", None, None),
        ("", None, Some("hidden.ts")),
    ] {
        let mut proposal = vec![serde_json::json!({"path":".ignore","content":rule})];
        if let Some(path) = extra {
            proposal.push(serde_json::json!({"path":path,"content":"export const fresh = 1;"}));
        }
        let result = f.codemap(
            &["check", "--stdin-json", "--json"],
            &serde_json::to_string(&proposal)?,
        )?;
        let report: serde_json::Value = serde_json::from_slice(&result.stdout)?;
        assert_eq!(
            result.status.success(),
            error_path.is_none(),
            "{proposal:?}: {report}"
        );
        assert_eq!(report["ok"], error_path.is_none(), "{report}");
        if let Some(file) = error_path {
            assert!(
                report["summary"]
                    .as_str()
                    .is_some_and(|text| text.contains(file)),
                "{report}"
            );
        }
    }
    let bad = f.codemap(
        &["check", "--stdin-json", "--json"],
        r#"[{"path":".ignore","content":"{broken"}]"#,
    )?;
    assert!(!bad.status.success());
    Ok(())
}

#[test]
fn inventory_proposals_track_non_code_targets_and_rule_changes() -> Result<()> {
    use codemap::hooks::policy::ProposedFileArg;
    let f = Fixture::new()?;
    f.init()?;
    f.write("entry.ts", "export const a = 0;")?;
    let write = |path: &str, content: &str| ProposedFileArg::Write {
        path: path.into(),
        content: content.into(),
    };
    for (rules, allowed) in [("", true), ("data.json\n", false)] {
        let proposal = [
            write("entry.ts", "import './data.json';"),
            write("data.json", "{}"),
            write(".ignore", rules),
        ];
        let result = f.codemap(
            &["check", "--stdin-json", "--json"],
            &serde_json::to_string(&proposal)?,
        )?;
        let report: serde_json::Value = serde_json::from_slice(&result.stdout)?;
        assert_eq!(report["ok"], allowed, "{report}");
        assert_eq!(result.status.success(), allowed);
    }
    f.write(".ignore", "data.json\n")?;
    f.write("data.json", "{}")?;
    let proposal = [
        write("entry.ts", "import './data.json';"),
        ProposedFileArg::Delete {
            path: ".ignore".into(),
            content: (),
        },
    ];
    let result = f.codemap(
        &["check", "--stdin-json", "--json"],
        &serde_json::to_string(&proposal)?,
    )?;
    assert!(result.status.success(), "{result:?}");
    Ok(())
}

#[test]
fn inventory_import_eligibility_matches_disk_and_proposals() -> Result<()> {
    use codemap::hooks::policy::ProposedFileArg;
    use codemap::mcp::CheckEditsArgs;
    for (target, ignored, propose_target) in [
        ("provider.ts", true, false),
        ("new.ts", true, true),
        ("new.ts", false, true),
        ("provider.ts", false, false),
    ] {
        let f = Fixture::new()?;
        f.write("entry.ts", "export const x = 1;\n")?;
        let provider = "export const y = 2;\n";
        if !propose_target {
            f.write(target, provider)?;
        }
        if ignored {
            f.write(".ignore", &format!("{target}\n"))?;
        }
        f.init()?;
        let content = format!("import './{target}';\nexport const x = 1;\n");
        let mut proposed_files = vec![ProposedFileArg::Write {
            path: "entry.ts".into(),
            content: content.clone(),
        }];
        if propose_target {
            proposed_files.push(ProposedFileArg::Write {
                path: target.into(),
                content: provider.into(),
            });
        }
        let cli = f.codemap(
            &["check", "--stdin-json", "--json"],
            &serde_json::to_string(&proposed_files)?,
        )?;
        let report: serde_json::Value = serde_json::from_slice(&cli.stdout)?;
        if !propose_target {
            let root = f.root()?;
            let event = serde_json::json!({
                "cwd": root, "session_id":"intent", "transcript_path":"/t", "permission_mode":"default",
                "hook_event_name":"PreToolUse", "tool_name":"Write", "tool_use_id":"write-1",
                "tool_input":{"file_path":root.join("entry.ts"),"content":content}
            });
            let result = f.codemap(&["hook", "pre-edit"], &event.to_string())?;
            if !result.status.success() {
                bail!(
                    "pre-edit failed: {}",
                    String::from_utf8_lossy(&result.stderr)
                );
            }
            let verdict: serde_json::Value = if result.stdout.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::from_slice(&result.stdout)?
            };
            assert_eq!(
                verdict["hookSpecificOutput"]["permissionDecision"] == "deny",
                ignored
            );
        }
        let args = CheckEditsArgs {
            proposed_files,
            paths: Vec::new(),
            base: None,
            repo: None,
        };
        let responses = mcp_exchange(
            &f,
            &[
                mcp_init_request(1, "eligibility"),
                mcp_initialized_notification(),
                mcp_call_tool_request(
                    2,
                    "check_edits",
                    serde_json::from_value(serde_json::to_value(args)?)?,
                ),
            ],
        )?;
        assert_eq!(
            mcp_call_result(&responses[1])?.structured_content.as_ref(),
            Some(&report)
        );
        if propose_target {
            f.write(target, provider)?;
        }
        f.write("entry.ts", &content)?;
        let disk = f.codemap(&["check", "--json", "entry.ts"], "")?;
        let actual: serde_json::Value = serde_json::from_slice(&disk.stdout)?;
        assert_eq!(disk.status.success(), !ignored);
        assert_eq!(
            cli.status.success(),
            disk.status.success(),
            "{target} ignored={ignored}"
        );
        assert_eq!(report["diagnostics"], actual["diagnostics"]);
    }
    Ok(())
}

#[test]
fn deletion_proposals_share_cli_and_mcp_verdicts_without_disk_changes() -> Result<()> {
    use codemap::hooks::policy::ProposedFileArg;
    use codemap::mcp::CheckEditsArgs;

    let f = Fixture::new()?;
    let source = "export const old = 123;\n";
    let caller = "import { old } from './old';\nconsole.log(old);\n";
    f.write("old.ts", source)?;
    f.write("caller.ts", caller)?;
    f.init()?;
    let root = f.root()?;
    if root.join("OLD.ts").try_exists()? {
        let alias = f.codemap(
            &["check", "--json", "--stdin-json"],
            r#"[{"path":"OLD.ts","content":null}]"#,
        )?;
        assert!(
            !alias.status.success(),
            "an alternate spelling cannot hide a surviving caller"
        );
        let duplicate = f.codemap(
            &["check", "--json", "--stdin-json"],
            r#"[{"path":"old.ts","content":""},{"path":"OLD.ts","content":""}]"#,
        )?;
        assert!(!duplicate.status.success(), "two names refer to one entry");
    }
    for (destination, update, expected) in [
        (None, false, false),
        (Some("new.ts"), false, false),
        (Some("new.ts"), true, true),
        (Some("old/index.ts"), false, true),
    ] {
        let mut proposed_files = vec![ProposedFileArg::Delete {
            path: "old.ts".into(),
            content: (),
        }];
        if let Some(path) = destination {
            proposed_files.push(ProposedFileArg::Write {
                path: path.into(),
                content: source.into(),
            });
        }
        if update {
            proposed_files.push(ProposedFileArg::Write {
                path: "caller.ts".into(),
                content: caller.replace("./old", "./new"),
            });
            proposed_files.push(ProposedFileArg::Write {
                path: "empty.ts".into(),
                content: String::new(),
            });
        }
        let count = proposed_files.len();
        let cli = f.codemap(
            &["check", "--json", "--stdin-json"],
            &serde_json::to_string(&proposed_files)?,
        )?;
        let report: serde_json::Value = serde_json::from_slice(&cli.stdout)?;
        let args = CheckEditsArgs {
            proposed_files,
            paths: Vec::new(),
            base: None,
            repo: None,
        };
        let responses = mcp_exchange(
            &f,
            &[
                mcp_init_request(1, "proposal-test"),
                mcp_initialized_notification(),
                mcp_call_tool_request(
                    2,
                    "check_edits",
                    serde_json::from_value(serde_json::to_value(args)?)?,
                ),
            ],
        )?;
        let result = mcp_call_result(&responses[1])?;
        if result.is_error == Some(true)
            || result.structured_content.as_ref() != Some(&report)
            || cli.status.success() != expected
            || report["ok"] != expected
            || report["checked_paths"].as_array().map(Vec::len) != Some(count)
            || report["diagnostics"].as_array().map(Vec::is_empty) != Some(expected)
            || (!expected && report["diagnostics"][0]["code"] != "codemap/unresolved-import")
        {
            bail!("inconsistent proposal verdict: {cli:?} {result:?}");
        }
        if std::fs::read_to_string(root.join("old.ts"))? != source
            || std::fs::read_to_string(root.join("caller.ts"))? != caller
            || root.join("new.ts").try_exists()?
            || root.join("old/index.ts").try_exists()?
            || root.join("empty.ts").try_exists()?
        {
            bail!("proposal changed disk");
        }
    }
    Ok(())
}

#[test]
fn proposals_reject_missing_content_aliases_and_collisions() -> Result<()> {
    let f = Fixture::new()?;
    f.write("a.ts", "export const a = 1;")?;
    f.init()?;
    std::os::unix::fs::symlink(f.root()?, f.root()?.join("redirect"))?;
    std::os::unix::fs::symlink("absent", f.root()?.join("dangling"))?;
    for bad in [
        "[]",
        r#"[{"path":"redirect/a.ts","content":""}]"#,
        r#"[{"path":"dangling/new.ts","content":""}]"#,
        r#"[{"path":"a.ts"}]"#,
        r#"[{"path":"missing.ts","content":null}]"#,
        r#"[{"path":"a.ts","content":null},{"path":"./a.ts","content":""}]"#,
        r#"[{"path":"a.ts","content":""},{"path":"a.ts","content":""}]"#,
        r#"[{"path":"new.ts","content":""},{"path":"new.ts/file.ts","content":""}]"#,
        r#"[{"path":"new.ts","content":""},{"path":"NEW.ts","content":""}]"#,
        r#"[{"path":"dir/thing.ts","content":""},{"path":"dir/THING.ts","content":""}]"#,
        r#"[{"path":"temp","content":""},{"path":"TEMP/in.ts","content":""}]"#,
        r#"[{"path":"TEMP/in.ts","content":""},{"path":"temp","content":""}]"#,
        r#"[{"path":"dir/a.ts","content":""},{"path":"DIR/b.ts","content":""}]"#,
        r#"[{"path":"caf\u00e9.ts","content":""},{"path":"cafe\u0301.ts","content":""}]"#,
        r#"[{"path":"a.ts/child.ts","content":""}]"#,
        r#"[{"path":"a.ts","content":"","delete":true}]"#,
        r#"[{"path":"a.ts","content":null}"#,
    ] {
        let out = f.codemap(&["check", "--stdin-json", "--json"], bad)?;
        if out.status.code() != Some(1) || !out.stdout.is_empty() || out.stderr.is_empty() {
            bail!("invalid overlay produced a verdict: {bad} {out:?}");
        }
    }
    let valid_pair = r#"[{"path":"new.ts","content":"export const newVal = 1;"},{"path":"newer.ts","content":"export const newerVal = 2;"}]"#;
    let valid_cli = f.codemap(&["check", "--stdin-json", "--json"], valid_pair)?;
    if !valid_cli.status.success() {
        bail!("distinct new files should be accepted: {valid_cli:?}");
    }
    for (overlay, expected_err) in [
        (
            r#"[{"path":"a.ts","content":null},{"path":"./a.ts","content":""}]"#,
            "duplicate proposed path",
        ),
        (
            r#"[{"path":"new.ts","content":""},{"path":"NEW.ts","content":""}]"#,
            "duplicate proposed path",
        ),
        (
            r#"[{"path":"dir/thing.ts","content":""},{"path":"dir/THING.ts","content":""}]"#,
            "duplicate proposed path",
        ),
        (
            r#"[{"path":"temp","content":""},{"path":"TEMP/in.ts","content":""}]"#,
            "collides with parent",
        ),
    ] {
        let mut args = JsonObject::new();
        args.insert("proposed_files".into(), serde_json::from_str(overlay)?);
        let responses = mcp_exchange(
            &f,
            &[
                mcp_init_request(1, "collision"),
                mcp_initialized_notification(),
                mcp_call_tool_request(2, "check_edits", args),
            ],
        )?;
        let error = mcp_call_result(&responses[1])?;
        if error.is_error != Some(true)
            || !first_text_content(error)?.contains(expected_err)
            || std::fs::read_to_string(f.root()?.join("a.ts"))? != "export const a = 1;"
        {
            bail!("collision not rejected for {overlay}: {error:?}");
        }
    }
    let mixed = f.codemap(
        &["check", "--stdin-json", "a.ts"],
        r#"[{"path":"a.ts","content":null}]"#,
    )?;
    if mixed.status.success()
        || !String::from_utf8_lossy(&mixed.stderr).contains("working-tree paths")
    {
        bail!("mixed checks ignored input: {mixed:?}");
    }
    Ok(())
}

#[test]
fn mcp_symbol_cursor_continues_on_cli_and_rejects_refreshed_index() -> Result<()> {
    use codemap::mcp::SymbolArgs;
    use codemap::render::SymbolHits;
    let f = Fixture::new()?;
    f.write(
        "base.ts",
        "export const unitOne = 1;\nexport const unitTwo = 2;\n",
    )?;
    f.init()?;
    let mut args = SymbolArgs {
        repo: None,
        query: "unit".into(),
        kind: None,
        path_prefix: None,
        exported_only: false,
        limit: Some(1),
        max_chars: None,
        cursor: None,
    };
    let responses = mcp_exchange(
        &f,
        &[
            mcp_init_request(1, "cursor"),
            mcp_initialized_notification(),
            mcp_call_tool_request(
                2,
                "symbol_search",
                serde_json::from_value(serde_json::to_value(&args)?)?,
            ),
        ],
    )?;
    let result = mcp_call_result(&responses[1])?;
    let first: SymbolHits = serde_json::from_str(first_text_content(result)?)?;
    let cursor = first
        .page
        .next_cursor
        .ok_or_else(|| anyhow!("missing next cursor"))?;
    let second: SymbolHits = f.json(&["symbols", "unit", "--limit", "1", "--cursor", &cursor])?;
    if result.is_error == Some(true)
        || !first.truncated
        || !first.page.coverage_complete
        || first.total_hits != 2
        || first.hits.len() != 1
        || second.hits.len() != 1
        || first.hits == second.hits
        || second.page.next_cursor.is_some()
    {
        bail!("inconsistent symbol pages: {result:?} {second:?}");
    }
    f.write("other.ts", "export const unrelated = 3;\n")?;
    args.cursor = Some(cursor);
    let responses = mcp_exchange(
        &f,
        &[
            mcp_init_request(1, "refresh"),
            mcp_initialized_notification(),
            mcp_call_tool_request(
                2,
                "symbol_search",
                serde_json::from_value(serde_json::to_value(args)?)?,
            ),
        ],
    )?;
    let rejected = mcp_call_result(&responses[1])?;
    if rejected.is_error != Some(true)
        || !first_text_content(rejected)?.contains("stale or invalid cursor")
    {
        bail!("stale cursor accepted: {rejected:?}");
    }
    Ok(())
}
