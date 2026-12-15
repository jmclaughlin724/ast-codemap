pub mod antigravity_hooks {
    include!(concat!(env!("OUT_DIR"), "/antigravity_hooks.rs"));
}

pub mod antigravity_hooks_manifest {
    include!(concat!(env!("OUT_DIR"), "/antigravity_hooks_manifest.rs"));
}

pub mod claude_code_hooks {
    include!(concat!(env!("OUT_DIR"), "/claude_code_hooks.rs"));
}

pub mod claude_code_settings {
    include!(concat!(env!("OUT_DIR"), "/claude_code_settings.rs"));
}

pub mod claude_plugin_hooks {
    include!(concat!(env!("OUT_DIR"), "/claude_plugin_hooks.rs"));
}

pub mod claude_code_tools {
    include!(concat!(env!("OUT_DIR"), "/claude_code_tools.rs"));
}

pub mod codex_plugin_hooks {
    include!(concat!(env!("OUT_DIR"), "/codex_plugin_hooks.rs"));
}

pub mod codex_session_start_input {
    include!(concat!(env!("OUT_DIR"), "/codex_session_start_input.rs"));
}

pub mod codex_session_start_output {
    include!(concat!(env!("OUT_DIR"), "/codex_session_start_output.rs"));
}

pub mod codex_user_prompt_submit_input {
    include!(concat!(
        env!("OUT_DIR"),
        "/codex_user_prompt_submit_input.rs"
    ));
}

pub mod codex_user_prompt_submit_output {
    include!(concat!(
        env!("OUT_DIR"),
        "/codex_user_prompt_submit_output.rs"
    ));
}

pub mod codex_subagent_start_input {
    include!(concat!(env!("OUT_DIR"), "/codex_subagent_start_input.rs"));
}

pub mod codex_subagent_start_output {
    include!(concat!(env!("OUT_DIR"), "/codex_subagent_start_output.rs"));
}

pub mod codex_pre_tool_use_input {
    include!(concat!(env!("OUT_DIR"), "/codex_pre_tool_use_input.rs"));
}

pub mod codex_pre_tool_use_output {
    include!(concat!(env!("OUT_DIR"), "/codex_pre_tool_use_output.rs"));
}

pub mod codex_post_tool_use_input {
    include!(concat!(env!("OUT_DIR"), "/codex_post_tool_use_input.rs"));
}

pub mod codex_post_tool_use_output {
    include!(concat!(env!("OUT_DIR"), "/codex_post_tool_use_output.rs"));
}

pub mod codex_pre_compact_input {
    include!(concat!(env!("OUT_DIR"), "/codex_pre_compact_input.rs"));
}

pub mod codex_pre_compact_output {
    include!(concat!(env!("OUT_DIR"), "/codex_pre_compact_output.rs"));
}

pub mod codex_post_compact_input {
    include!(concat!(env!("OUT_DIR"), "/codex_post_compact_input.rs"));
}

pub mod codex_post_compact_output {
    include!(concat!(env!("OUT_DIR"), "/codex_post_compact_output.rs"));
}

pub mod codex_session_end_input {
    include!(concat!(env!("OUT_DIR"), "/codex_session_end_input.rs"));
}

pub mod codex_tools {
    include!(concat!(env!("OUT_DIR"), "/codex_tools.rs"));
}

pub mod hermes_hooks {
    include!(concat!(env!("OUT_DIR"), "/hermes_hooks.rs"));
}
