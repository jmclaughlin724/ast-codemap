use anyhow::Result;
use codemap::generated::claude_code_hooks::PreToolUseHookInput;
use codemap::generated::claude_code_hooks::PreToolUseHookInputHookEventName;
use codemap::generated::claude_code_hooks::SessionStartHookInput;
use codemap::generated::claude_code_hooks::SessionStartHookInputHookEventName;
use codemap::generated::claude_code_hooks::SessionStartHookInputSource;
use codemap::generated::claude_code_tools::FileEditInput;
use std::path::Path;

pub fn claude_session_start(cwd: &Path, session_id: &str) -> SessionStartHookInput {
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

pub fn claude_pre_edit(
    cwd: &Path,
    session_id: &str,
    file_path: &Path,
) -> Result<PreToolUseHookInput> {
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
