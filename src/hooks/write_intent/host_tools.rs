use std::{io::ErrorKind, path::Path};

use anyhow::{Context, Result, bail};

use crate::{
    generated::{
        antigravity_hooks::{
            AntigravityCallMcpToolArgs, AntigravityEditFileArgs, AntigravityRunCommandArgs,
            AntigravityToolCall, AntigravityWriteFileArgs,
        },
        claude_code_hooks::McpServerProvenance,
        claude_code_tools::{
            BashInput, FileEditInput, FileWriteInput, MonitorInput, NotebookEditInput,
        },
        codex_tools::CodexCommandToolInput,
        hermes_hooks::{
            HermesExecuteCodeArgs, HermesPatchArgs, HermesTerminalArgs, HermesWriteFileArgs,
        },
    },
    hooks::{
        apply_simultaneous_edits,
        mcp_args::{claude_mcp_endpoint, mcp_write_analysis},
        read_existing_for_append,
        shell::{powershell_write_analysis, python_write_analysis, shell_write_analysis},
    },
    repo::Repo,
};

use super::{
    IntentProblem, WriteIntent, apply_single_file_replace,
    v4a_patch::{apply_patch_write_intent, resolve_codex_candidate, resolve_codex_candidates},
};

pub(super) fn claude_shell_intent(
    cwd: &str,
    tool_name: &str,
    command: &str,
    compute_contents: bool,
) -> Result<WriteIntent> {
    let shell = match tool_name {
        "Bash" | "Monitor" => shell_write_analysis(cwd, command)?,
        "PowerShell" => powershell_write_analysis(cwd, command)?,
        _ => bail!("unsupported Claude shell {tool_name:?}"),
    };
    Ok(WriteIntent {
        read_only: shell.read_only,
        direct_file: None,
        targets: shell.targets,
        removed_paths: shell.removed_paths,
        proposed_contents: if compute_contents {
            shell.proposed_contents
        } else {
            Vec::new()
        },
        problems: shell
            .problems
            .into_iter()
            .map(IntentProblem::Shell)
            .collect(),
    })
}

pub(super) fn claude_write_intent(
    cwd: &str,
    tool_name: &str,
    tool_input: &serde_json::Value,
    server: Option<&McpServerProvenance>,
    compute_contents: bool,
) -> Result<WriteIntent> {
    match tool_name {
        "Write" => {
            let decoded: FileWriteInput = serde_json::from_value(tool_input.clone())?;
            let path = Path::new(cwd).join(&decoded.file_path);
            Ok(WriteIntent {
                read_only: false,
                direct_file: Some(path.clone()),
                targets: vec![path.clone()],
                removed_paths: Vec::new(),
                proposed_contents: vec![(path, decoded.content)],
                problems: Vec::new(),
            })
        }
        "Edit" => {
            let decoded: FileEditInput = serde_json::from_value(tool_input.clone())?;
            let path = Path::new(cwd).join(&decoded.file_path);
            let mut intent = WriteIntent {
                read_only: false,
                direct_file: Some(path.clone()),
                targets: vec![path.clone()],
                removed_paths: Vec::new(),
                proposed_contents: Vec::new(),
                problems: Vec::new(),
            };
            if compute_contents {
                apply_single_file_replace(
                    &mut intent,
                    path,
                    "Edit",
                    &decoded.old_string,
                    &decoded.new_string,
                    decoded.replace_all == Some(true),
                )?;
            }
            Ok(intent)
        }
        "NotebookEdit" => {
            let decoded: NotebookEditInput = serde_json::from_value(tool_input.clone())?;
            let path = Path::new(cwd).join(&decoded.notebook_path);
            Ok(WriteIntent {
                read_only: false,
                direct_file: Some(path.clone()),
                targets: vec![path],
                removed_paths: Vec::new(),
                proposed_contents: Vec::new(),
                problems: Vec::new(),
            })
        }
        "Bash" | "PowerShell" => {
            let decoded: BashInput = serde_json::from_value(tool_input.clone())?;
            claude_shell_intent(cwd, tool_name, &decoded.command, compute_contents)
        }
        "Monitor" => {
            let decoded: MonitorInput = serde_json::from_value(tool_input.clone())?;
            match decoded.command.as_deref() {
                Some(cmd) => claude_shell_intent(cwd, tool_name, cmd, compute_contents),
                None => Ok(WriteIntent {
                    read_only: true,
                    ..WriteIntent::default()
                }),
            }
        }
        "REPL" => Ok(WriteIntent::default()),
        name if name.starts_with("mcp__") => {
            let (namespace, operation) = claude_mcp_endpoint(name, server, compute_contents);
            Ok(mcp_write_analysis(cwd, namespace, operation, tool_input, compute_contents)?.into())
        }
        other => bail!("unsupported Claude tool {other:?} in edit hook"),
    }
}

pub(super) fn codex_write_intent(
    repo: Option<&Repo>,
    cwd: &str,
    workspace_cwd: Option<&str>,
    tool_name: &str,
    tool_input: &serde_json::Value,
    compute_contents: bool,
) -> Result<WriteIntent> {
    match tool_name {
        "apply_patch" => {
            apply_patch_write_intent(repo, cwd, workspace_cwd, tool_input, compute_contents)
        }
        "Bash" => {
            let decoded: CodexCommandToolInput = serde::Deserialize::deserialize(tool_input)?;
            let shell = shell_write_analysis(cwd, &decoded.command)?;
            let targets = match repo {
                Some(r) => resolve_codex_candidates(r, cwd, workspace_cwd, shell.targets)?,
                None => shell.targets,
            };
            let removed_paths = match repo {
                Some(r) => resolve_codex_candidates(r, cwd, workspace_cwd, shell.removed_paths)?,
                None => shell.removed_paths,
            };
            let proposed_contents = if compute_contents {
                shell
                    .proposed_contents
                    .into_iter()
                    .map(|(p, c)| {
                        let resolved = match repo {
                            Some(r) => resolve_codex_candidate(r, cwd, workspace_cwd, p)?,
                            None => p,
                        };
                        Ok((resolved, c))
                    })
                    .collect::<Result<Vec<_>>>()?
            } else {
                Vec::new()
            };
            Ok(WriteIntent {
                read_only: shell.read_only,
                direct_file: None,
                targets,
                removed_paths,
                proposed_contents,
                problems: shell
                    .problems
                    .into_iter()
                    .map(IntentProblem::Shell)
                    .collect(),
            })
        }
        name if name.starts_with("mcp__") => {
            let mcp = WriteIntent::from(mcp_write_analysis(
                cwd,
                None,
                name,
                tool_input,
                compute_contents,
            )?);
            let targets = match repo {
                Some(r) => resolve_codex_candidates(r, cwd, workspace_cwd, mcp.targets)?,
                None => mcp.targets,
            };
            let proposed_contents = mcp
                .proposed_contents
                .into_iter()
                .map(|(p, c)| {
                    let resolved = match repo {
                        Some(r) => resolve_codex_candidate(r, cwd, workspace_cwd, p)?,
                        None => p,
                    };
                    Ok((resolved, c))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(WriteIntent {
                targets,
                removed_paths: match repo {
                    Some(r) => resolve_codex_candidates(r, cwd, workspace_cwd, mcp.removed_paths)?,
                    None => mcp.removed_paths,
                },
                proposed_contents,
                ..mcp
            })
        }
        other => bail!("unsupported Codex tool {other:?} in edit hook"),
    }
}

pub(super) fn antigravity_write_intent(
    cwd: &str,
    call: &AntigravityToolCall,
    compute_contents: bool,
) -> Result<WriteIntent> {
    let args = serde_json::Value::Object(call.args.clone());
    match call.name.as_str() {
        "write_file" => {
            let decoded: AntigravityWriteFileArgs = serde_json::from_value(args)?;
            let file = Path::new(cwd).join(&decoded.path);
            let mut proposed_contents = Vec::new();
            if decoded.append != Some(true)
                || (compute_contents && (file.is_absolute() || !cwd.is_empty()))
            {
                let proposed = if decoded.append == Some(true) {
                    let existing = read_existing_for_append(&file)?;
                    format!("{existing}{}", decoded.content)
                } else {
                    decoded.content
                };
                proposed_contents.push((file.clone(), proposed));
            }
            Ok(WriteIntent {
                read_only: false,
                direct_file: Some(file.clone()),
                targets: vec![file],
                removed_paths: Vec::new(),
                proposed_contents,
                problems: Vec::new(),
            })
        }
        "edit_file" => {
            let decoded: AntigravityEditFileArgs = serde_json::from_value(args)?;
            let file = Path::new(cwd).join(&decoded.path);
            let mut intent = WriteIntent {
                read_only: false,
                direct_file: Some(file.clone()),
                targets: vec![file.clone()],
                removed_paths: Vec::new(),
                proposed_contents: Vec::new(),
                problems: Vec::new(),
            };
            if compute_contents && (file.is_absolute() || !cwd.is_empty()) {
                let content = match std::fs::read_to_string(&file) {
                    Ok(text) => text,
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        intent.problems.push(IntentProblem::InvalidEdit {
                            path: file,
                            detail: "edit_file targets a nonexistent file".to_string(),
                        });
                        return Ok(intent);
                    }
                    Err(err) => {
                        return Err(err).with_context(|| format!("reading {}", file.display()));
                    }
                };
                if !decoded.edits.is_empty() {
                    match apply_simultaneous_edits(&content, &decoded.edits) {
                        Some(updated) => intent.proposed_contents.push((file, updated)),
                        None => intent.problems.push(IntentProblem::InvalidEdit {
                            path: file,
                            detail: "edit_file `Edits` contains empty, unmatched, or overlapping targets"
                                .to_string(),
                        }),
                    }
                    return Ok(intent);
                }
                let (Some(target), Some(replacement)) = (&decoded.target, &decoded.replacement)
                else {
                    intent.problems.push(IntentProblem::InvalidEdit {
                        path: file,
                        detail:
                            "edit_file requires either `Edits` or both `Target` and `Replacement`"
                                .to_string(),
                    });
                    return Ok(intent);
                };
                if target.is_empty() || !content.contains(target) {
                    intent.problems.push(IntentProblem::InvalidEdit {
                        path: file,
                        detail: "edit_file `Target` is empty or does not match file contents"
                            .to_string(),
                    });
                    return Ok(intent);
                }
                intent
                    .proposed_contents
                    .push((file, content.replace(target, replacement)));
            }
            Ok(intent)
        }
        "run_command" => {
            if call.args.is_empty() {
                if !compute_contents {
                    return Ok(WriteIntent::default());
                }
                bail!("Antigravity run_command hook payload has empty args");
            }
            let decoded: AntigravityRunCommandArgs = serde_json::from_value(args)?;
            let shell = shell_write_analysis(cwd, &decoded.command_line)?;
            Ok(WriteIntent {
                read_only: shell.read_only,
                direct_file: None,
                targets: shell.targets,
                removed_paths: shell.removed_paths,
                proposed_contents: if compute_contents {
                    shell.proposed_contents
                } else {
                    Vec::new()
                },
                problems: shell
                    .problems
                    .into_iter()
                    .map(IntentProblem::Shell)
                    .collect(),
            })
        }
        "call_mcp_tool" => {
            if call.args.is_empty() {
                if !compute_contents {
                    return Ok(WriteIntent::default());
                }
                bail!("Antigravity call_mcp_tool hook payload has empty args");
            }
            let decoded: AntigravityCallMcpToolArgs = serde_json::from_value(args)?;
            let inner = serde_json::Value::Object(decoded.arguments);
            let mcp = mcp_write_analysis(
                cwd,
                Some(&decoded.server_name),
                &decoded.tool_name,
                &inner,
                compute_contents,
            )?;
            Ok(mcp.into())
        }
        name if name.starts_with("mcp_") => {
            let mcp = mcp_write_analysis(cwd, None, name, &args, compute_contents)?;
            Ok(mcp.into())
        }
        other => bail!("unsupported Antigravity tool {other:?} in edit hook"),
    }
}

pub(super) fn hermes_write_intent(
    cwd: &str,
    tool_name: &str,
    args: &serde_json::Value,
    compute_contents: bool,
) -> Result<WriteIntent> {
    match tool_name {
        "write_file" => {
            let decoded: HermesWriteFileArgs = serde_json::from_value(args.clone())?;
            let path = Path::new(cwd).join(&decoded.path);
            Ok(WriteIntent {
                read_only: false,
                direct_file: Some(path.clone()),
                targets: vec![path.clone()],
                removed_paths: Vec::new(),
                proposed_contents: vec![(path, decoded.content)],
                problems: Vec::new(),
            })
        }
        "patch" => {
            let decoded: HermesPatchArgs = serde_json::from_value(args.clone())?;
            if let Some(patch_text) = decoded.patch.as_deref()
                && !patch_text.trim().is_empty()
            {
                return apply_patch_write_intent(
                    None,
                    cwd,
                    None,
                    &serde_json::json!({ "command": patch_text }),
                    compute_contents,
                );
            }
            let Some(raw_path) = decoded.path.as_deref().filter(|p| !p.is_empty()) else {
                bail!("Hermes patch call requires either `patch` (V4A) or `path`");
            };
            let path = Path::new(cwd).join(raw_path);
            let mut intent = WriteIntent {
                read_only: false,
                direct_file: Some(path.clone()),
                targets: vec![path.clone()],
                removed_paths: Vec::new(),
                proposed_contents: Vec::new(),
                problems: Vec::new(),
            };
            if compute_contents {
                let (Some(old_string), Some(new_string)) =
                    (decoded.old_string.as_deref(), decoded.new_string.as_deref())
                else {
                    intent.problems.push(IntentProblem::InvalidEdit {
                        path,
                        detail: "patch replace mode requires `old_string` and `new_string`"
                            .to_string(),
                    });
                    return Ok(intent);
                };
                apply_single_file_replace(
                    &mut intent,
                    path,
                    "patch",
                    old_string,
                    new_string,
                    decoded.replace_all == Some(true),
                )?;
            }
            Ok(intent)
        }
        "terminal" => {
            let decoded: HermesTerminalArgs = serde_json::from_value(args.clone())?;
            let effective_cwd = decoded
                .workdir
                .as_deref()
                .filter(|d| !d.is_empty())
                .unwrap_or(cwd);
            let shell = shell_write_analysis(effective_cwd, &decoded.command)?;
            Ok(WriteIntent {
                read_only: shell.read_only,
                direct_file: None,
                targets: shell.targets,
                removed_paths: shell.removed_paths,
                proposed_contents: if compute_contents {
                    shell.proposed_contents
                } else {
                    Vec::new()
                },
                problems: shell
                    .problems
                    .into_iter()
                    .map(IntentProblem::Shell)
                    .collect(),
            })
        }
        "execute_code" => {
            let decoded: HermesExecuteCodeArgs = serde_json::from_value(args.clone())?;
            let py = python_write_analysis(cwd, &decoded.code)?;
            Ok(WriteIntent {
                read_only: false,
                direct_file: None,
                targets: py.targets,
                removed_paths: py.removed_paths,
                proposed_contents: if compute_contents {
                    py.proposed_contents
                } else {
                    Vec::new()
                },
                problems: py.problems.into_iter().map(IntentProblem::Shell).collect(),
            })
        }
        name if name.starts_with("mcp__")
            && !name.starts_with("mcp__ast-codemap__")
            && !name.starts_with("mcp__ast_codemap__") =>
        {
            let mcp = mcp_write_analysis(cwd, None, name, args, compute_contents)?;
            Ok(mcp.into())
        }
        _ => Ok(WriteIntent::default()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use anyhow::{Result, bail};

    use crate::{
        generated::{
            antigravity_hooks::{
                AntigravityEditFileArgs, AntigravityPostInvocationInput,
                AntigravityPostToolUseInput, AntigravityPreInvocationInput,
                AntigravityPreToolUseInput, AntigravitySessionStartInput, AntigravityToolCall,
                AntigravityWriteFileArgs,
            },
            claude_code_hooks::{PostToolUseHookInput, PreToolUseHookInput},
            claude_code_tools::{FileEditInput, FileWriteInput, NotebookEditInput},
        },
        hooks::parse,
    };

    use super::antigravity_write_intent;

    fn claude_edited_file(
        tool_name: &str,
        tool_input: &serde_json::Value,
    ) -> Result<Option<PathBuf>> {
        Ok(match tool_name {
            "NotebookEdit" => Some(
                serde_json::from_value::<NotebookEditInput>(tool_input.clone())?
                    .notebook_path
                    .into(),
            ),
            "Edit" => Some(
                serde_json::from_value::<FileEditInput>(tool_input.clone())?
                    .file_path
                    .into(),
            ),
            "Write" => Some(
                serde_json::from_value::<FileWriteInput>(tool_input.clone())?
                    .file_path
                    .into(),
            ),
            _ => None,
        })
    }

    fn antigravity_edited_file(cwd: &str, call: &AntigravityToolCall) -> Result<Option<PathBuf>> {
        let args = serde_json::Value::Object(call.args.clone());
        let path = match call.name.as_str() {
            "edit_file" => serde_json::from_value::<AntigravityEditFileArgs>(args)?.path,
            "write_file" => serde_json::from_value::<AntigravityWriteFileArgs>(args)?.path,
            _ => return Ok(None),
        };
        Ok(Some(Path::new(cwd).join(path)))
    }

    #[test]
    fn generated_types_parse_documented_inputs() -> Result<()> {
        let i: PostToolUseHookInput = parse(
            r#"{"session_id":"s","transcript_path":"/t","cwd":"/r","permission_mode":"default","hook_event_name":"PostToolUse","tool_name":"Write","tool_input":{"file_path":"/r/a.ts","content":"x"},"tool_response":{"filePath":"/r/a.ts","type":"create"},"tool_use_id":"t","duration_ms":12}"#,
        )?;
        let edited = claude_edited_file(&i.tool_name, &i.tool_input)?;
        if edited != Some(PathBuf::from("/r/a.ts")) {
            bail!("unexpected edited_file: {edited:?}");
        }
        let notebook = claude_edited_file(
            "NotebookEdit",
            &serde_json::json!({"notebook_path": "/r/n.ipynb", "new_source": "x"}),
        )?;
        if notebook != Some(PathBuf::from("/r/n.ipynb")) {
            bail!("unexpected NotebookEdit path: {notebook:?}");
        }
        if claude_edited_file("Bash", &serde_json::json!({"command": "echo x > /r/a.ts"}))?
            .is_some()
        {
            bail!("a Bash input names no edited file");
        }
        let wrong = parse::<PreToolUseHookInput>(
            r#"{"session_id":"s","transcript_path":"/t","cwd":"/r","hook_event_name":"SessionEnd","reason":"other"}"#,
        );
        if wrong.is_ok() {
            bail!("mismatched hook event unexpectedly parsed");
        }
        Ok(())
    }

    const ANTIGRAVITY_SESSION_START: &str = r#"{"hookEventName":"SessionStart","cwd":"/workspace/project","conversationId":"ec33ebf9-0cba-4100-8142-c61503f6c587","workspacePaths":["/workspace/project"],"transcriptPath":"~/.gemini/antigravity/brain/ec33ebf9-0cba-4100-8142-c61503f6c587/.system_generated/logs/transcript.jsonl","artifactDirectoryPath":"~/.gemini/antigravity/brain/ec33ebf9-0cba-4100-8142-c61503f6c587","modelName":"gemini-3.6-flash-medium"}"#;

    #[test]
    fn antigravity_types_parse_documented_inputs() -> Result<()> {
        let start: AntigravitySessionStartInput = parse(ANTIGRAVITY_SESSION_START)?;
        if start.cwd != "/workspace/project" || start.workspace_paths != ["/workspace/project"] {
            bail!("unexpected SessionStart input: {start:?}");
        }
        let edit: AntigravityPostToolUseInput = parse(
            r#"{"toolCall":{"id":"toolu_01","name":"edit_file","args":{"Path":"src/a.ts","Target":"x","Replacement":"y"}},"stepIdx":5,"error":"","hookEventName":"PostToolUse","cwd":"/workspace/project","conversationId":"c","workspacePaths":["/workspace/project"]}"#,
        )?;
        let edited = antigravity_edited_file(&edit.cwd, &edit.tool_call)?;
        if edited != Some(PathBuf::from("/workspace/project/src/a.ts")) {
            bail!("unexpected edit_file path: {edited:?}");
        }
        let multi_edit: AntigravityPostToolUseInput = parse(
            r#"{"toolCall":{"id":"toolu_02","name":"edit_file","args":{"Path":"src/multi.ts","Edits":[{"Target":"a","Replacement":"b"},{"Target":"c","Replacement":"d"}]}},"stepIdx":6,"error":"","hookEventName":"PostToolUse","cwd":"/workspace/project","conversationId":"c"}"#,
        )?;
        let multi_edited = antigravity_edited_file(&multi_edit.cwd, &multi_edit.tool_call)?;
        if multi_edited != Some(PathBuf::from("/workspace/project/src/multi.ts")) {
            bail!("unexpected multi-edit edit_file path: {multi_edited:?}");
        }
        let pre_inv: AntigravityPreInvocationInput = parse(
            r#"{"hookEventName":"PreInvocation","invocationNum":0,"initialNumSteps":0,"cwd":"/workspace/project","conversationId":"c","lastUserInput":"Fix src/a.ts"}"#,
        )?;
        if pre_inv.cwd != "/workspace/project" || pre_inv.invocation_num != 0.0 {
            bail!("unexpected PreInvocation input: {pre_inv:?}");
        }
        let pre_tool: AntigravityPreToolUseInput = parse(
            r#"{"toolCall":{"id":"toolu_03","name":"run_command","args":{"CommandLine":"echo x > src/a.ts"}},"stepIdx":2,"hookEventName":"PreToolUse","cwd":"/workspace/project","conversationId":"c"}"#,
        )?;
        let pre_targets =
            antigravity_write_intent(&pre_tool.cwd, &pre_tool.tool_call, false)?.targets;
        if pre_targets != [PathBuf::from("/workspace/project/src/a.ts")] {
            bail!("unexpected run_command pre-edit targets: {pre_targets:?}");
        }
        let post_inv: AntigravityPostInvocationInput = parse(
            r#"{"hookEventName":"PostInvocation","invocationNum":1,"initialNumSteps":4,"cwd":"/workspace/project","conversationId":"c"}"#,
        )?;
        if post_inv.cwd != "/workspace/project" {
            bail!("unexpected PostInvocation input: {post_inv:?}");
        }
        let write: AntigravityPostToolUseInput = parse(
            r#"{"toolCall":{"id":"t","name":"write_file","args":{"Path":"/abs/b.ts","Content":"z"}},"stepIdx":0,"hookEventName":"PostToolUse","cwd":"/workspace/project"}"#,
        )?;
        let written = antigravity_edited_file(&write.cwd, &write.tool_call)?;
        if written != Some(PathBuf::from("/abs/b.ts")) {
            bail!("unexpected write_file path: {written:?}");
        }
        if parse::<AntigravityPostToolUseInput>(ANTIGRAVITY_SESSION_START).is_ok() {
            bail!("a SessionStart input parsed as PostToolUse");
        }
        if parse::<AntigravityPreToolUseInput>(ANTIGRAVITY_SESSION_START).is_ok() {
            bail!("a SessionStart input parsed as PreToolUse");
        }
        Ok(())
    }
}
