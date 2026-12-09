//! Types that build.rs generates with typify from the JSON Schemas in `schemas/`.

/// Google Antigravity `SessionStart` and `PostToolUse` command hook inputs and outputs, from
/// `schemas/antigravity-hooks.ts` (the field tables of `antigravity.google/docs/hooks.md`).
pub mod antigravity_hooks {
    include!(concat!(env!("OUT_DIR"), "/antigravity_hooks.rs"));
}

/// Claude Code hook inputs and outputs, from `@anthropic-ai/claude-agent-sdk` `sdk.d.ts`.
pub mod claude_code_hooks {
    include!(concat!(env!("OUT_DIR"), "/claude_code_hooks.rs"));
}

/// Claude Code `Edit` and `Write` tool inputs, from `@anthropic-ai/claude-agent-sdk` `sdk-tools.d.ts`.
pub mod claude_code_tools {
    include!(concat!(env!("OUT_DIR"), "/claude_code_tools.rs"));
}

/// OpenAI Codex `SessionStart` command hook input, from `openai/codex` `codex-rs/hooks/schema/generated`.
pub mod codex_session_start_input {
    include!(concat!(env!("OUT_DIR"), "/codex_session_start_input.rs"));
}

/// OpenAI Codex `SessionStart` command hook output, from `openai/codex` `codex-rs/hooks/schema/generated`.
pub mod codex_session_start_output {
    include!(concat!(env!("OUT_DIR"), "/codex_session_start_output.rs"));
}

/// OpenAI Codex `PreToolUse` command hook input, from `openai/codex` `codex-rs/hooks/schema/generated`.
pub mod codex_pre_tool_use_input {
    include!(concat!(env!("OUT_DIR"), "/codex_pre_tool_use_input.rs"));
}

/// OpenAI Codex `PreToolUse` command hook output, from `openai/codex` `codex-rs/hooks/schema/generated`.
pub mod codex_pre_tool_use_output {
    include!(concat!(env!("OUT_DIR"), "/codex_pre_tool_use_output.rs"));
}

/// OpenAI Codex `PostToolUse` command hook input, from `openai/codex` `codex-rs/hooks/schema/generated`.
pub mod codex_post_tool_use_input {
    include!(concat!(env!("OUT_DIR"), "/codex_post_tool_use_input.rs"));
}

/// OpenAI Codex `PostToolUse` command hook output, from `openai/codex` `codex-rs/hooks/schema/generated`.
pub mod codex_post_tool_use_output {
    include!(concat!(env!("OUT_DIR"), "/codex_post_tool_use_output.rs"));
}

/// OpenAI Codex `SessionEnd` command hook input, from `openai/codex` `codex-rs/hooks/schema/generated`.
pub mod codex_session_end_input {
    include!(concat!(env!("OUT_DIR"), "/codex_session_end_input.rs"));
}
