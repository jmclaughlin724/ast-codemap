use std::path::Path;

use anyhow::{Context, Result, bail};
use codemap::{
    generated::{
        claude_code_hooks::{
            ExitReason, PostToolUseHookInput, PostToolUseHookInputHookEventName,
            PreToolUseHookInput, PreToolUseHookInputHookEventName, SessionEndHookInput,
            SessionEndHookInputHookEventName, SessionStartHookInput,
            SessionStartHookInputHookEventName, SessionStartHookInputSource,
        },
        claude_code_tools::FileEditInput,
    },
    hooks::Action,
};

pub const EDITED_FILE: &str =
    "public/app/features/alerting/unified/gma-rule-list/rule-row/FolderPath.tsx";

pub struct HookInputs {
    session_start: String,
    post_edit: String,
    session_end: String,
    cwd: String,
    edit: serde_json::Value,
}

impl HookInputs {
    pub fn new(corpus: &Path, session_id: &str) -> Result<HookInputs> {
        let dir = dunce::canonicalize(corpus).context("resolving the corpus path")?;
        let cwd = dir.display().to_string();
        let edit = serde_json::to_value(&FileEditInput {
            file_path: dir.join(EDITED_FILE).display().to_string(),
            new_string: "b".to_string(),
            old_string: "a".to_string(),
            replace_all: None,
        })?;
        let session_start = serde_json::to_string(&SessionStartHookInput {
            agent_id: None,
            agent_type: None,
            context_tokens: None,
            context_window: None,
            cwd: cwd.clone(),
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
        })?;
        let post_edit = serde_json::to_string(&PostToolUseHookInput {
            agent_id: None,
            agent_type: None,
            context_window: None,
            cwd: cwd.clone(),
            duration_ms: None,
            effort: None,
            hook_event_name: PostToolUseHookInputHookEventName::PostToolUse,
            mcp_server: None,
            model: None,
            permission_mode: None,
            prompt_id: None,
            session_id: session_id.to_string(),
            tool_input: edit.clone(),
            tool_name: "Edit".to_string(),
            tool_response: serde_json::Value::Object(serde_json::Map::new()),
            tool_use_id: "u".to_string(),
            transcript_path: "/t".to_string(),
        })?;
        let session_end = serde_json::to_string(&SessionEndHookInput {
            agent_id: None,
            agent_type: None,
            context_window: None,
            cwd: cwd.clone(),
            effort: None,
            hook_event_name: SessionEndHookInputHookEventName::SessionEnd,
            model: None,
            permission_mode: None,
            prompt_id: None,
            reason: ExitReason::Other,
            session_id: session_id.to_string(),
            transcript_path: "/t".to_string(),
        })?;
        Ok(HookInputs {
            session_start,
            post_edit,
            session_end,
            cwd,
            edit,
        })
    }

    pub fn payload(&self, action: Action, session_id: &str) -> Result<String> {
        match action {
            Action::SessionStart => Ok(self.session_start.clone()),
            Action::PreEdit => Ok(serde_json::to_string(&PreToolUseHookInput {
                agent_id: None,
                agent_type: None,
                context_window: None,
                cwd: self.cwd.clone(),
                effort: None,
                hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
                mcp_server: None,
                model: None,
                permission_mode: None,
                prompt_id: None,
                session_id: session_id.to_string(),
                tool_input: self.edit.clone(),
                tool_name: "Edit".to_string(),
                tool_use_id: "u".to_string(),
                transcript_path: "/t".to_string(),
            })?),
            Action::PostEdit => Ok(self.post_edit.clone()),
            Action::SessionEnd => Ok(self.session_end.clone()),
            Action::History
            | Action::UserPromptSubmit
            | Action::UserPromptExpansion
            | Action::SubagentStart
            | Action::PreInvocation
            | Action::PreSkillShellCommand
            | Action::PostToolUseFailure
            | Action::PostToolBatch
            | Action::PostInvocation
            | Action::PreCompact
            | Action::PostCompact
            | Action::CwdChanged
            | Action::DirectoryAdded
            | Action::ConfigChange
            | Action::FileChanged => {
                bail!("no benchmark measures the {action:?} hook")
            }
        }
    }

    pub fn batch_pre_edit_payload(&self, session_id: &str) -> Result<String> {
        Ok(serde_json::to_string(&PreToolUseHookInput {
            agent_id: None,
            agent_type: None,
            context_window: None,
            cwd: self.cwd.clone(),
            effort: None,
            hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
            mcp_server: None,
            model: None,
            permission_mode: None,
            prompt_id: None,
            session_id: session_id.to_string(),
            tool_input: serde_json::json!({
                "files": [
                    { "path": EDITED_FILE, "content": "export const benchOne = 1;\n" },
                    { "path": "public/app/features/alerting/unified/gma-rule-list/rule-row/BenchTwo.ts", "content": "export const benchTwo = 2;\n" }
                ]
            }),
            tool_name: "mcp__oxcgen__oxcgen_publish".to_string(),
            tool_use_id: "u-batch".to_string(),
            transcript_path: "/t".to_string(),
        })?)
    }
}
