use std::sync::Arc;

use rmcp::model::JsonObject;
use schemars::JsonSchema;

use crate::repo::portable_schema_settings;

fn portable_mcp_schema<T: JsonSchema>(
    settings: schemars::generate::SchemaSettings,
) -> Arc<JsonObject> {
    let mut schema = settings.into_generator().into_root_schema_for::<T>();
    {
        let obj = schema.ensure_object();
        obj.remove("title");
        obj.remove("description");
    }
    match serde_json::to_value(&schema) {
        Ok(serde_json::Value::Object(map)) => Arc::new(map),
        _ => Arc::new(std::mem::take(schema.ensure_object())),
    }
}

pub(super) fn portable_input_schema<T: JsonSchema>() -> Arc<JsonObject> {
    portable_mcp_schema::<T>(portable_schema_settings())
}

pub(super) fn portable_output_schema<T: JsonSchema>() -> Arc<JsonObject> {
    portable_mcp_schema::<T>(portable_schema_settings().for_serialize())
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        io::ErrorKind,
        path::{Path, PathBuf},
    };

    use anyhow::{Context, Result, anyhow, bail};
    use serde::Deserialize;

    use super::super::{
        CodeMap, INSTRUCTIONS, MCP_DEFAULT_MAX_CHARS, MCP_MAX_CHARS_CAP,
        MCP_REPO_MAP_DEFAULT_MAX_CHARS,
    };

    #[derive(Deserialize)]
    struct ToolInputSchemaProps {
        #[serde(default)]
        properties: BTreeMap<String, serde_json::Value>,
    }

    fn thousands(n: usize) -> String {
        let s = n.to_string();
        let mut out = String::with_capacity(s.len() + s.len() / 3);
        for (i, ch) in s.chars().enumerate() {
            let remaining = s.len() - i;
            if i > 0 && remaining.is_multiple_of(3) {
                out.push(',');
            }
            out.push(ch);
        }
        out
    }

    fn render_md_table(headers: &[&str], rows: &[Vec<String>]) -> String {
        let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count().max(3)).collect();
        for row in rows {
            for (idx, cell) in row.iter().enumerate() {
                if let Some(w) = widths.get_mut(idx) {
                    *w = (*w).max(cell.chars().count());
                }
            }
        }
        let mut out = String::new();
        out.push('|');
        for (idx, header) in headers.iter().enumerate() {
            let w = widths.get(idx).copied().unwrap_or(3);
            let pad = w.saturating_sub(header.chars().count());
            out.push(' ');
            out.push_str(header);
            for _ in 0..pad {
                out.push(' ');
            }
            out.push_str(" |");
        }
        out.push('\n');
        out.push('|');
        for w in &widths {
            out.push(' ');
            for _ in 0..*w {
                out.push('-');
            }
            out.push_str(" |");
        }
        out.push('\n');
        for row in rows {
            out.push('|');
            for (idx, cell) in row.iter().enumerate() {
                let w = widths.get(idx).copied().unwrap_or(3);
                let pad = w.saturating_sub(cell.chars().count());
                out.push(' ');
                out.push_str(cell);
                for _ in 0..pad {
                    out.push(' ');
                }
                out.push_str(" |");
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn instructions_fit_claude_code_limit() -> Result<()> {
        if INSTRUCTIONS.len() >= 4096 {
            bail!("INSTRUCTIONS length {} >= 4096", INSTRUCTIONS.len());
        }
        Ok(())
    }

    #[test]
    fn docs_mcp_tools_reference_is_current() -> Result<()> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/_generated");
        let tools_dir = dir.join("tools");
        let mut expected: Vec<(PathBuf, String)> = Vec::new();
        let mut tool_rows: Vec<Vec<String>> = Vec::new();
        for tool in CodeMap::list_tools() {
            let name = tool.name.as_ref();
            expected.push((
                tools_dir.join(format!("{name}.input.schema.json")),
                serde_json::to_string_pretty(&tool.input_schema)? + "\n",
            ));
            let output_schema = tool
                .output_schema
                .as_ref()
                .ok_or_else(|| anyhow!("{name} missing outputSchema"))?;
            expected.push((
                tools_dir.join(format!("{name}.output.schema.json")),
                serde_json::to_string_pretty(output_schema)? + "\n",
            ));
            let desc = tool.description.as_deref().unwrap_or_default();
            expected.push((tools_dir.join(format!("_{name}.md")), format!("{desc}\n")));
            let schema_props: ToolInputSchemaProps =
                serde_json::from_value(serde_json::Value::Object((*tool.input_schema).clone()))?;
            let inputs = schema_props
                .properties
                .keys()
                .map(|k| format!("`{k}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let first_sentence = desc
                .split_once(". ")
                .map_or(desc.trim(), |(head, _)| head.trim());
            let summary = if first_sentence.ends_with('.') {
                first_sentence.to_string()
            } else {
                format!("{first_sentence}.")
            };
            tool_rows.push(vec![format!("[`{name}`](#{name})"), inputs, summary]);
        }
        expected.push((
            dir.join("_mcp_tools_summary.md"),
            render_md_table(&["Tool", "Inputs", "Summary"], &tool_rows),
        ));
        expected.push((
            dir.join("_max-chars.md"),
            format!(
                "`max_chars` defaults to {} characters for `repo_map` and {} for the other MCP tools, and the MCP server caps a caller's value at {}. CLI `--json` output defaults to {}.\n",
                thousands(MCP_REPO_MAP_DEFAULT_MAX_CHARS),
                thousands(MCP_DEFAULT_MAX_CHARS),
                thousands(MCP_MAX_CHARS_CAP),
                thousands(crate::render::DEFAULT_MAX_CHARS),
            ),
        ));

        let update = std::env::var_os("CODEMAP_UPDATE_DOCS").is_some();
        let mut stale = Vec::new();
        for (path, text) in &expected {
            let on_disk = match std::fs::read_to_string(path) {
                Ok(content) => Some(content),
                Err(err) if err.kind() == ErrorKind::NotFound => None,
                Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
            };
            let matches = match (
                on_disk.as_deref(),
                path.extension().and_then(|e| e.to_str()),
            ) {
                (Some(disk), Some("json")) => {
                    let a: serde_json::Value = serde_json::from_str(disk)?;
                    let b: serde_json::Value = serde_json::from_str(text)?;
                    a == b
                }
                (Some(disk), _) => disk == text.as_str(),
                (None, _) => false,
            };
            if !matches {
                if update {
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(path, text)?;
                } else {
                    stale.push(path.display().to_string());
                }
            }
        }
        for entry in std::fs::read_dir(&tools_dir)? {
            let path = entry?.path();
            if expected.iter().any(|(exp, _)| exp == &path) {
                continue;
            }
            if update {
                std::fs::remove_file(&path)?;
            } else {
                stale.push(path.display().to_string());
            }
        }
        if !stale.is_empty() {
            bail!("stale MCP tool docs (rerun with CODEMAP_UPDATE_DOCS=1): {stale:?}");
        }
        Ok(())
    }
}
