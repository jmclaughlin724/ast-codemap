use crate::support::Fixture;
use crate::support::codemap_bin;
use anyhow::Context;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;
use std::process::Child;
use std::process::ChildStdin;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;
use tower_lsp_server::gen_lsp_types::Uri;

pub struct LspClient {
    child: Child,
    stdin: Option<ChildStdin>,
    messages: mpsc::Receiver<Result<serde_json::Value>>,
}

impl LspClient {
    pub fn start(f: &Fixture) -> Result<LspClient> {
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
            loop {
                let message = match stdout.fill_buf() {
                    Ok([]) => break,
                    Ok(_) => read_lsp_message(&mut stdout),
                    Err(error) => Err(error.into()),
                };
                let failed = message.is_err();
                if tx.send(message).is_err() || failed {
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

    pub fn send(&mut self, message: &serde_json::Value) -> Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| anyhow!("codemap lsp stdin is closed"))?;
        let body = serde_json::to_string(message)?;
        write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len())?;
        stdin.flush()?;
        Ok(())
    }

    pub fn request(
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

    pub fn notify(&mut self, method: &str, params: serde_json::Value) -> Result<()> {
        self.send(&serde_json::json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    pub fn notification(&self, method: &str) -> Result<serde_json::Value> {
        self.wait(|m| m["method"] == method)
    }

    pub fn wait(&self, matches: impl Fn(&serde_json::Value) -> bool) -> Result<serde_json::Value> {
        loop {
            let message = self
                .messages
                .recv_timeout(Duration::from_secs(120))
                .context("codemap lsp sent no matching message within 120 s")??;
            if matches(&message) {
                return Ok(message);
            }
        }
    }

    pub fn initialize(&mut self, capabilities: serde_json::Value) -> Result<serde_json::Value> {
        let response = self.request(
            1,
            "initialize",
            serde_json::json!({"capabilities": capabilities}),
        )?;
        self.notify("initialized", serde_json::json!({}))?;
        Ok(response)
    }

    pub fn open(&mut self, uri: &str) -> Result<()> {
        self.notify(
            "textDocument/didOpen",
            serde_json::json!({
                "textDocument": {"uri": uri, "languageId": "typescript", "version": 1, "text": ""},
            }),
        )
    }

    pub fn published(&self, uri: &str) -> Result<Vec<(u64, String)>> {
        let message = self.wait(|m| {
            m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
        })?;
        lsp_diagnostics(&message["params"]["diagnostics"])
    }

    pub fn answer(&mut self, method: &str) -> Result<serde_json::Value> {
        let request = self.wait(|m| m["method"] == method && !m["id"].is_null())?;
        self.send(&serde_json::json!({"jsonrpc": "2.0", "id": request["id"], "result": null}))?;
        Ok(request)
    }

    pub fn finish(mut self, id: i64) -> Result<()> {
        self.request(id, "shutdown", serde_json::Value::Null)?;
        self.exit()
    }

    pub fn exit(self) -> Result<()> {
        let (status, _) = self.exit_status()?;
        if !status.success() {
            bail!("codemap lsp exited with {status}");
        }
        Ok(())
    }

    pub fn exit_status(mut self) -> Result<(ExitStatus, Vec<serde_json::Value>)> {
        self.notify("exit", serde_json::Value::Null)?;
        self.stdin = None;
        let status = self.child.wait()?;
        let mut rest = Vec::new();
        loop {
            match self.messages.recv_timeout(Duration::from_secs(120)) {
                Ok(message) => rest.push(message?),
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
        if let Err(error) = self.child.kill() {
            eprintln!("stopping LSP child failed: {error}");
        }
        if let Err(error) = self.child.wait() {
            eprintln!("waiting for LSP child failed: {error}");
        }
    }
}

pub fn read_lsp_message(stdout: &mut impl BufRead) -> Result<serde_json::Value> {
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

pub fn lsp_uri(f: &Fixture, rel: &str) -> Result<String> {
    let path = f.root()?.join(rel);
    let uri =
        Uri::from_file_path(&path).map_err(|()| anyhow!("{} has no file URI", path.display()))?;
    Ok(uri.to_string())
}

pub fn lsp_diagnostics(items: &serde_json::Value) -> Result<Vec<(u64, String)>> {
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
