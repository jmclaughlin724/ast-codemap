use anyhow::{Context, Result};
use codemap::generated::claude_code_hooks::{
    HookPermissionDecision, PreToolUseHookInput, PreToolUseHookInputHookEventName,
    SyncHookJsonOutput, SyncHookJsonOutputHookSpecificOutput,
};
use sha2::{Digest, Sha256};
use std::{fmt::Write, path::Path};

pub const EDITED_FILE: &str =
    "public/app/features/alerting/unified/gma-rule-list/rule-row/FolderPath.tsx";
const NEW_FILE: &str = "public/app/features/alerting/unified/gma-rule-list/rule-row/BenchTwo.ts";

pub fn denial(stdout: &[u8]) -> Result<Option<String>> {
    if stdout.is_empty() {
        return Ok(None);
    }
    let reply: SyncHookJsonOutput = serde_json::from_slice(stdout)?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(output)) =
        reply.hook_specific_output
    else {
        anyhow::bail!("expected pre-edit output");
    };
    match (
        output.permission_decision,
        output.permission_decision_reason,
    ) {
        (None, None) => Ok(None),
        (Some(HookPermissionDecision::Deny), Some(reason)) => Ok(Some(reason)),
        _ => anyhow::bail!("unexpected pre-edit decision"),
    }
}

pub fn checked_payload(
    corpus: &Path,
    mut run: impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<String> {
    let input = batch_pre_edit_payload(corpus, "bench-batch")?;
    let mut event: serde_json::Value = serde_json::from_str(&input)?;
    for (index, target) in [EDITED_FILE, NEW_FILE].iter().enumerate() {
        let mut broken = event.clone();
        broken["tool_input"]["artifacts"][index]["content"] = "export const = ;".into();
        let reason = denial(&run(&serde_json::to_string(&broken)?)?)?
            .context("broken proposal was accepted")?;
        anyhow::ensure!(
            reason.contains("codemap blocked proposed edit:") && reason.contains(target),
            "expected a finding for {target}: {reason}"
        );
    }
    event["tool_input"] = serde_json::json!({"files": event["tool_input"]["artifacts"]});
    let reason = denial(&run(&serde_json::to_string(&event)?)?)?
        .context("malformed publication was accepted")?;
    anyhow::ensure!(
        reason.contains("invalid oxcgen_publish"),
        "unexpected validation result: {reason}"
    );
    if let Some(reason) = denial(&run(&input)?)? {
        anyhow::bail!("benchmark batch denied: {reason}");
    }
    Ok(input)
}

fn batch_pre_edit_payload(corpus: &Path, session_id: &str) -> Result<String> {
    let current = std::fs::read_to_string(corpus.join(EDITED_FILE))?;
    anyhow::ensure!(
        !corpus.join(NEW_FILE).try_exists()?,
        "{NEW_FILE} already exists"
    );
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(current.as_bytes()) {
        write!(digest, "{byte:02x}")?;
    }
    let cwd = dunce::canonicalize(corpus)
        .context("resolving the corpus path")?
        .display()
        .to_string();
    Ok(serde_json::to_string(&PreToolUseHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd,
        effort: None,
        hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
        mcp_server: None,
        model: None,
        permission_mode: None,
        prompt_id: None,
        session_id: session_id.to_string(),
        tool_input: serde_json::json!({
            "artifacts": [
                { "path": EDITED_FILE, "content": format!("{current}\nexport const benchOne = 1;\n") },
                { "path": NEW_FILE, "content": "export const benchTwo = 2;\n" }
            ],
            "expected": { (EDITED_FILE): digest, (NEW_FILE): null }
        }),
        tool_name: "mcp__oxcgen__oxcgen_publish".to_string(),
        tool_use_id: "u-batch".to_string(),
        transcript_path: "/t".to_string(),
    })?)
}
