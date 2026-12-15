use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

use crate::generated::antigravity_hooks::AntigravityEditFileEdit;

use super::{apply_simultaneous_edits, dedup_paths, read_existing_for_append};

const MAX_MCP_DEPTH: u8 = 16;

pub fn is_codemap_mcp_server(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "ast-codemap"
            | "ast_codemap"
            | "ast-codemap_ast-codemap"
            | "plugin:ast-codemap:ast-codemap"
            | "plugin_ast-codemap_ast-codemap"
    )
}

pub fn is_codemap_mcp_tool(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("mcp__plugin_ast-codemap_ast-codemap__")
        || lower.starts_with("mcp__ast-codemap__")
        || lower.starts_with("mcp__ast_codemap__")
        || lower.starts_with("mcp_ast-codemap_ast-codemap_")
        || lower.starts_with("mcp_ast-codemap_")
}

#[derive(Default)]
struct McpPayloadInfo {
    cwd: Option<String>,
    dry_run: Option<bool>,
    write: Option<bool>,
    publish: Option<bool>,
    has_move_key: bool,
    has_artifacts_key: bool,
    raw_paths: Vec<String>,
    proposed_contents: Vec<(String, String)>,
    edits_by_path: Vec<(String, Vec<AntigravityEditFileEdit>)>,
    appends: Vec<(String, String)>,
}

const PATH_ONLY_MUTATION_VERBS: &[&str] = &[
    "publish",
    "delete",
    "remove",
    "unlink",
    "rm",
    "write",
    "create",
    "overwrite",
    "save",
    "patch",
    "modify",
    "replace",
    "append",
    "move",
];

fn has_path_only_mutation_verb(tool_name: &str) -> bool {
    let lower = tool_name.to_ascii_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| PATH_ONLY_MUTATION_VERBS.contains(&tok))
}

impl McpPayloadInfo {
    fn has_mutation_payload(&self, tool_name: &str) -> bool {
        self.write == Some(true)
            || self.publish == Some(true)
            || self.has_move_key
            || self.has_artifacts_key
            || !self.proposed_contents.is_empty()
            || !self.edits_by_path.is_empty()
            || !self.appends.is_empty()
            || (!self.raw_paths.is_empty() && has_path_only_mutation_verb(tool_name))
    }
}

pub struct McpWriteAnalysis {
    pub targets: Vec<PathBuf>,
    pub proposed_contents: Vec<(PathBuf, String)>,
}

fn value_bool(map: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<bool> {
    keys.iter()
        .find_map(|k| map.get(*k).and_then(serde_json::Value::as_bool))
}

fn value_nonempty_str<'a>(
    map: &'a serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<&'a str> {
    keys.iter().find_map(|k| {
        map.get(*k)
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
    })
}

fn value_str<'a>(
    map: &'a serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| map.get(*k).and_then(serde_json::Value::as_str))
}

fn extract_edit_item(
    map: &serde_json::Map<String, serde_json::Value>,
) -> Option<AntigravityEditFileEdit> {
    let target = value_str(
        map,
        &[
            "Target",
            "target",
            "old_string",
            "oldString",
            "old_text",
            "oldText",
        ],
    )?;
    let replacement = value_str(
        map,
        &[
            "Replacement",
            "replacement",
            "new_string",
            "newString",
            "new_text",
            "newText",
        ],
    )?;
    Some(AntigravityEditFileEdit {
        target: target.to_string(),
        replacement: replacement.to_string(),
    })
}

fn collect_mcp_object(
    map: &serde_json::Map<String, serde_json::Value>,
    info: &mut McpPayloadInfo,
    depth: u8,
) -> Result<()> {
    if depth >= MAX_MCP_DEPTH {
        bail!("MCP tool arguments exceeded maximum structural nesting depth ({MAX_MCP_DEPTH})");
    }
    if depth == 0 {
        info.cwd = value_nonempty_str(map, &["cwd"]).map(str::to_string);
        info.write = value_bool(map, &["write"]);
        info.publish = value_bool(map, &["publish"]);
        info.dry_run = value_bool(map, &["dry_run", "dryRun"]);
    }
    let primary_path = value_nonempty_str(
        map,
        &[
            "path",
            "Path",
            "file",
            "File",
            "file_path",
            "filePath",
            "target_path",
            "targetPath",
        ],
    );
    let append = value_bool(map, &["append", "Append"]) == Some(true);
    if let Some(p) = primary_path {
        if let Some(content) = value_str(
            map,
            &[
                "content",
                "Content",
                "contents",
                "Contents",
                "body",
                "Body",
                "data",
                "Data",
                "text",
                "file_content",
                "fileContent",
                "new_content",
                "newContent",
                "new_source",
                "newSource",
                "code",
                "source",
            ],
        ) {
            if append {
                info.appends.push((p.to_string(), content.to_string()));
            } else {
                info.proposed_contents
                    .push((p.to_string(), content.to_string()));
            }
        }
        if let Some(single_edit) = extract_edit_item(map) {
            info.edits_by_path.push((p.to_string(), vec![single_edit]));
        }
        for edit_key in ["edits", "Edits", "replacements", "changes"] {
            if let Some(items) = map.get(edit_key).and_then(serde_json::Value::as_array) {
                let parsed: Vec<AntigravityEditFileEdit> = items
                    .iter()
                    .filter_map(|v| v.as_object().and_then(extract_edit_item))
                    .collect();
                if !parsed.is_empty() {
                    info.edits_by_path.push((p.to_string(), parsed));
                }
            }
        }
    }
    for key in ["destination", "to", "new_path", "newPath"] {
        if map
            .get(key)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| !s.is_empty() && !s.contains('\n'))
        {
            info.has_move_key = true;
        }
    }
    for key in [
        "path",
        "Path",
        "file",
        "File",
        "file_path",
        "filePath",
        "target_path",
        "targetPath",
        "source",
        "destination",
        "from",
        "to",
        "old_path",
        "oldPath",
        "new_path",
        "newPath",
    ] {
        if let Some(s) = map
            .get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            && !s.contains('\n')
        {
            info.raw_paths.push(s.to_string());
        }
    }
    for (key, value) in map {
        match value {
            serde_json::Value::Array(items) => {
                if key == "artifacts" && !items.is_empty() {
                    info.has_artifacts_key = true;
                }
                let path_array_key = matches!(
                    key.as_str(),
                    "paths" | "Paths" | "files" | "Files" | "targets" | "Targets"
                );
                for item in items {
                    match item {
                        serde_json::Value::String(s) if path_array_key && !s.is_empty() => {
                            info.raw_paths.push(s.clone());
                        }
                        serde_json::Value::Object(nested) => {
                            collect_mcp_object(nested, info, depth + 1)?;
                        }
                        _ => {}
                    }
                }
            }
            serde_json::Value::Object(nested) => {
                collect_mcp_object(nested, info, depth + 1)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn is_explicit_readonly_call(info: &McpPayloadInfo) -> bool {
    info.dry_run == Some(true) || info.write == Some(false) || info.publish == Some(false)
}

pub fn mcp_write_analysis(
    cwd: &str,
    server_name: Option<&str>,
    tool_name: &str,
    raw_args: &serde_json::Value,
    compute_contents: bool,
) -> Result<McpWriteAnalysis> {
    let is_codemap = match server_name {
        Some(server) => is_codemap_mcp_server(server),
        None => is_codemap_mcp_tool(tool_name),
    };
    if is_codemap {
        return Ok(McpWriteAnalysis {
            targets: Vec::new(),
            proposed_contents: Vec::new(),
        });
    }
    let Some(map) = raw_args.as_object() else {
        return Ok(McpWriteAnalysis {
            targets: Vec::new(),
            proposed_contents: Vec::new(),
        });
    };
    let mut info = McpPayloadInfo::default();
    collect_mcp_object(map, &mut info, 0)?;
    if is_explicit_readonly_call(&info) || !info.has_mutation_payload(tool_name) {
        return Ok(McpWriteAnalysis {
            targets: Vec::new(),
            proposed_contents: Vec::new(),
        });
    }
    let base = info
        .cwd
        .as_deref()
        .filter(|s| !s.is_empty())
        .map_or_else(|| PathBuf::from(cwd), |c| Path::new(cwd).join(c));
    let mut targets: Vec<PathBuf> = info.raw_paths.into_iter().map(|p| base.join(p)).collect();
    let mut proposed_contents: Vec<(PathBuf, String)> = Vec::new();
    for (p, content) in info.proposed_contents {
        let abs = base.join(p);
        targets.push(abs.clone());
        if compute_contents {
            proposed_contents.push((abs, content));
        }
    }
    for (p, chunk) in info.appends {
        let abs = base.join(p);
        targets.push(abs.clone());
        if compute_contents && (abs.is_absolute() || !cwd.is_empty()) {
            let existing = read_existing_for_append(&abs)?;
            proposed_contents.push((abs, format!("{existing}{chunk}")));
        }
    }
    for (p, edits) in info.edits_by_path {
        let abs = base.join(p);
        targets.push(abs.clone());
        if compute_contents && (abs.is_absolute() || !cwd.is_empty()) {
            let current = match std::fs::read_to_string(&abs) {
                Ok(text) => text,
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    bail!("MCP edit targets nonexistent file {}", abs.display());
                }
                Err(err) => return Err(err).with_context(|| format!("reading {}", abs.display())),
            };
            let Some(updated) = apply_simultaneous_edits(&current, &edits) else {
                bail!(
                    "MCP edit payload for {} has unmatched or overlapping replacements",
                    abs.display()
                );
            };
            proposed_contents.push((abs, updated));
        }
    }
    Ok(McpWriteAnalysis {
        targets: dedup_paths(targets),
        proposed_contents,
    })
}
