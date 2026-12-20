use std::{
    collections::BTreeMap,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::generated::antigravity_hooks::AntigravityEditFileEdit;

use super::{apply_simultaneous_edits, dedup_paths, read_existing_for_append};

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
    write: Option<bool>,
    publish: Option<bool>,
    has_move_key: bool,
    has_artifacts_key: bool,
    raw_paths: Vec<String>,
    removed_paths: Vec<String>,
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
    pub read_only: bool,
    pub targets: Vec<PathBuf>,
    pub removed_paths: Vec<PathBuf>,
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
    root: bool,
    oxcgen: Option<&str>,
) -> Result<()> {
    if root {
        info.cwd = value_nonempty_str(map, &["cwd"]).map(str::to_string);
        info.write = value_bool(map, &["write"]);
        info.publish = value_bool(map, &["publish"]);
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
        if key == "source" && primary_path.is_some() && oxcgen == Some("oxcgen_verify") {
            continue;
        }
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
            serde_json::Value::Null
                if !root
                    && matches!(
                        (oxcgen, key.as_str()),
                        (Some("oxcgen_verify"), "source") | (Some("oxcgen_publish"), "content")
                    ) =>
            {
                let path = primary_path.context("Oxcgen deletion requires a path")?;
                info.removed_paths.push(path.to_owned());
            }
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
                            let owner = match (oxcgen, key.as_str()) {
                                (Some("oxcgen_verify"), "overlays")
                                | (Some("oxcgen_publish"), "artifacts")
                                    if root =>
                                {
                                    oxcgen
                                }
                                _ => None,
                            };
                            collect_mcp_object(nested, info, false, owner)?;
                        }
                        _ => {}
                    }
                }
            }
            serde_json::Value::Object(_)
                if oxcgen == Some("oxcgen_verify") && key == "overlays" =>
            {
                for (path, source) in BTreeMap::<String, Option<String>>::deserialize(value)? {
                    info.raw_paths.push(path.clone());
                    match source {
                        Some(content) => info.proposed_contents.push((path, content)),
                        None => info.removed_paths.push(path),
                    }
                }
            }
            serde_json::Value::Object(nested) => {
                collect_mcp_object(nested, info, false, None)?;
            }
            _ => {}
        }
    }
    Ok(())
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
            read_only: true,
            targets: Vec::new(),
            removed_paths: Vec::new(),
            proposed_contents: Vec::new(),
        });
    }
    let map = raw_args
        .as_object()
        .context("MCP tool arguments must be an object")?;
    let mut info = McpPayloadInfo::default();
    let oxcgen = match server_name {
        Some("oxcgen" | "oxcgen_oxcgen" | "plugin:oxcgen:oxcgen") => Some(tool_name),
        Some(_) => None,
        None => tool_name
            .strip_prefix("mcp__oxcgen__")
            .or_else(|| tool_name.strip_prefix("mcp__plugin_oxcgen_oxcgen__"))
            .or_else(|| tool_name.strip_prefix("mcp_oxcgen_oxcgen_")),
    };
    collect_mcp_object(map, &mut info, true, oxcgen)?;
    let read_only = match oxcgen {
        Some("oxcgen_inspect" | "oxcgen_lsp") => true,
        Some("oxcgen_verify") => !map.contains_key("write") || info.write == Some(false),
        Some("oxcgen_refactor") => !map.contains_key("publish") || info.publish == Some(false),
        None if matches!(
            (server_name, tool_name),
            (Some("github"), "create_issue")
                | (
                    None,
                    "mcp__github__create_issue" | "mcp__codex_apps__github_create_issue"
                )
        ) =>
        {
            info.raw_paths.is_empty() && !info.has_mutation_payload(tool_name)
        }
        _ => false,
    };
    let operation = match server_name {
        Some(_) => tool_name,
        None => tool_name
            .strip_prefix("mcp_filesystem_")
            .unwrap_or_else(|| {
                tool_name
                    .rsplit_once("__")
                    .map_or(tool_name, |(_, name)| name)
            }),
    };
    let operation = operation.to_ascii_lowercase();
    let file_operation = PATH_ONLY_MUTATION_VERBS.contains(&operation.as_str())
        || operation
            .split('_')
            .any(|part| matches!(part, "file" | "files" | "directory" | "path"))
            && has_path_only_mutation_verb(&operation);
    if compute_contents
        && !read_only
        && (file_operation
            || info.has_mutation_payload(tool_name)
            || oxcgen == Some("oxcgen_publish"))
        && info.raw_paths.is_empty()
    {
        bail!("cannot attribute MCP write {tool_name} without a target path");
    }
    if read_only || !info.has_mutation_payload(tool_name) {
        return Ok(McpWriteAnalysis {
            read_only,
            targets: Vec::new(),
            removed_paths: Vec::new(),
            proposed_contents: Vec::new(),
        });
    }
    if matches!(
        operation.as_str(),
        "delete"
            | "remove"
            | "rm"
            | "delete_file"
            | "remove_file"
            | "unlink"
            | "delete_files"
            | "remove_files"
    ) {
        info.removed_paths.extend(info.raw_paths.iter().cloned());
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
        proposed_contents.push((abs, content));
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
        read_only: false,
        targets: dedup_paths(targets),
        removed_paths: info
            .removed_paths
            .into_iter()
            .map(|path| base.join(path))
            .collect(),
        proposed_contents,
    })
}
