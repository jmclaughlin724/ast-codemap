use crate::support::Fixture;
use crate::support::codemap_bin;
use anyhow::Context;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use rmcp::model::CallToolRequest;
use rmcp::model::CallToolRequestParams;
use rmcp::model::CallToolResult;
use rmcp::model::ClientCapabilities;
use rmcp::model::ClientJsonRpcMessage;
use rmcp::model::ClientNotification;
use rmcp::model::ClientRequest;
use rmcp::model::Implementation;
use rmcp::model::InitializeRequest;
use rmcp::model::InitializeRequestParams;
use rmcp::model::InitializedNotification;
use rmcp::model::JsonObject;
use rmcp::model::JsonRpcResponse;
use rmcp::model::ListToolsRequest;
use rmcp::model::ProtocolVersion;
use rmcp::model::RequestId;
use rmcp::model::ServerJsonRpcMessage;
use rmcp::model::ServerResult;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;
use std::process::Command;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

pub fn mcp_init_request(id: i64, client_name: &str) -> ClientJsonRpcMessage {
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

pub fn mcp_initialized_notification() -> ClientJsonRpcMessage {
    ClientJsonRpcMessage::notification(ClientNotification::InitializedNotification(
        InitializedNotification::default(),
    ))
}

pub fn mcp_list_tools_request(id: i64) -> ClientJsonRpcMessage {
    ClientJsonRpcMessage::request(
        ClientRequest::ListToolsRequest(ListToolsRequest::default()),
        RequestId::Number(id),
    )
}

pub fn mcp_call_tool_request(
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

pub fn mcp_call_result(msg: &ServerJsonRpcMessage) -> Result<&CallToolResult> {
    match msg {
        ServerJsonRpcMessage::Response(JsonRpcResponse {
            result: ServerResult::CallToolResult(call),
            ..
        }) => Ok(call),
        other => bail!("expected CallToolResult response, got {other:?}"),
    }
}

pub fn first_text_content(call: &CallToolResult) -> Result<&str> {
    let first = call
        .content
        .first()
        .ok_or_else(|| anyhow!("missing CallToolResult.content[0]"))?;
    first
        .as_text()
        .map(|t| t.text.as_str())
        .ok_or_else(|| anyhow!("CallToolResult.content[0] is not text: {first:?}"))
}

pub fn mcp_exchange(
    f: &Fixture,
    requests: &[ClientJsonRpcMessage],
) -> Result<Vec<ServerJsonRpcMessage>> {
    mcp_exchange_command(
        f.isolate(&mut Command::new(codemap_bin()))
            .arg("mcp")
            .env("CLAUDE_PROJECT_DIR", f.root()?),
        requests,
    )
}

pub fn mcp_exchange_command(
    command: &mut Command,
    requests: &[ClientJsonRpcMessage],
) -> Result<Vec<ServerJsonRpcMessage>> {
    let mut child = command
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
        tx.send(responses)
            .map_err(|_| anyhow!("MCP response receiver disconnected"))?;
        Ok(())
    });
    let result = rx.recv_timeout(Duration::from_secs(120));
    if result.is_err() {
        child.kill().context("stopping unresponsive MCP child")?;
    }
    let status = child.wait()?;
    io.join().map_err(|_| anyhow!("mcp io thread panicked"))??;
    let responses = result.context("MCP server did not answer within 120 s")?;
    if !status.success() {
        bail!("codemap mcp exited with {status}");
    }
    Ok(responses)
}
