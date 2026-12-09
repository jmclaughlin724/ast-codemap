//! Generates Rust types from the JSON Schemas in `schemas/` with typify
//! (https://github.com/oxidecomputer/typify, `TypeSpace::add_root_schema` + `to_stream`).
//! `npm run generate` in `schemas/` refreshes those schemas from their upstream sources.

use std::{env, fs, path::Path};

use schemars::schema::RootSchema;
use typify::{TypeSpace, TypeSpaceSettings};

fn main() {
    let out = env::var_os("OUT_DIR").expect("cargo sets OUT_DIR");
    for (schema, file) in [
        (
            "schemas/claude-code-hooks.schema.json",
            "claude_code_hooks.rs",
        ),
        (
            "schemas/claude-code-tools.schema.json",
            "claude_code_tools.rs",
        ),
        (
            "schemas/codex-session-start-input.schema.json",
            "codex_session_start_input.rs",
        ),
        (
            "schemas/codex-session-start-output.schema.json",
            "codex_session_start_output.rs",
        ),
        (
            "schemas/codex-pre-tool-use-input.schema.json",
            "codex_pre_tool_use_input.rs",
        ),
        (
            "schemas/codex-pre-tool-use-output.schema.json",
            "codex_pre_tool_use_output.rs",
        ),
        (
            "schemas/codex-post-tool-use-input.schema.json",
            "codex_post_tool_use_input.rs",
        ),
        (
            "schemas/codex-post-tool-use-output.schema.json",
            "codex_post_tool_use_output.rs",
        ),
        (
            "schemas/codex-session-end-input.schema.json",
            "codex_session_end_input.rs",
        ),
    ] {
        println!("cargo::rerun-if-changed={schema}");
        let root: RootSchema =
            serde_json::from_str(&fs::read_to_string(schema).expect(schema)).expect(schema);
        let mut space = TypeSpace::new(&TypeSpaceSettings::default());
        space
            .add_root_schema(root)
            .unwrap_or_else(|e| panic!("typify rejected {schema}: {e}"));
        let generated = syn::parse2::<syn::File>(
            space
                .to_stream()
                .unwrap_or_else(|e| panic!("typify failed streaming {schema}: {e}")),
        )
        .unwrap_or_else(|e| panic!("typify emitted invalid Rust for {schema}: {e}"));
        fs::write(
            Path::new(&out).join(file),
            prettyplease::unparse(&generated),
        )
        .expect("writing generated types");
    }
}
