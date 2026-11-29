//! Types that build.rs generates with typify from the JSON Schemas in `schemas/`.

/// Claude Code hook inputs and outputs, from the Agent SDK's `sdk.d.ts`.
pub mod claude_code_hooks {
    include!(concat!(env!("OUT_DIR"), "/claude_code_hooks.rs"));
}

/// Claude Code `Edit` and `Write` tool inputs, from the Agent SDK's `sdk-tools.d.ts`.
pub mod claude_code_tools {
    include!(concat!(env!("OUT_DIR"), "/claude_code_tools.rs"));
}

/// The package.json fields codemap reads, from SchemaStore's package.json schema.
pub mod package_json {
    include!(concat!(env!("OUT_DIR"), "/package_json.rs"));
}
