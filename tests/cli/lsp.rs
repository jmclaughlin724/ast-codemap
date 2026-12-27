use crate::support::Fixture;
use crate::support::lsp::LspClient;
use crate::support::lsp::lsp_diagnostics;
use crate::support::lsp::lsp_uri;
use crate::support::typescript;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use tower_lsp_server::gen_lsp_types::Uri;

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
        || unresolved["code"] != "codemap/unresolved-import"
    {
        bail!("unexpected unresolved-import diagnostic: {unresolved}");
    }
    let boundary = items
        .as_array()
        .and_then(|array| array.iter().find(|item| item["message"] == VIEW_BOUNDARY))
        .ok_or_else(|| anyhow!("missing the boundary diagnostic: {items}"))?;
    if boundary["code"] != "codemap/boundary" {
        bail!("unexpected boundary diagnostic: {boundary}");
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
fn lsp_server_discards_a_delayed_publish_after_reopen_and_save() -> Result<()> {
    let f = typescript()?;
    let path = "src/a.ts";
    let uri = lsp_uri(&f, path)?;
    let mut client = LspClient::start(&f)?;
    client.initialize(serde_json::json!({}))?;
    client.open(&uri)?;
    assert!(client.published(&uri)?.is_empty());
    let db = codemap::repo::discover_existing_db(&f.root()?)?.ok_or_else(|| anyhow!("no index"))?;
    let mut store = codemap::store::Store::open(&db)?;
    let doc = serde_json::json!({"textDocument":{"uri":uri}});
    store.write(|_| {
        f.write(path, "export const delayed = 2;\n")?;
        client.notify("textDocument/didSave", doc.clone())?;
        client.notify("textDocument/didClose", doc.clone())?;
        assert!(client.published(&uri)?.is_empty());
        f.write(path, "import './missing-on-reopen';\n")?;
        client.open(&uri)?;
        client.notify("textDocument/didSave", doc.clone())?;
        Ok(())
    })?;
    let published = client.published(&uri)?;
    assert!(
        published
            .iter()
            .any(|(_, text)| text.contains("missing-on-reopen")),
        "{published:?}"
    );
    client.notify(
        "workspace/didChangeWatchedFiles",
        serde_json::json!({"changes":[{"uri":lsp_uri(&f, ".codemap.toml")?,"type":2}]}),
    )?;
    assert_eq!(client.published(&uri)?, published);
    client.finish(2)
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
