use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};

use crate::hooks::is_dev_null_or_fd;

use super::{
    ShellAnalysis, ShellProblem,
    bash_words::{BashRedirect, RedirectEval},
    fs_state::{OverwriteMode, RemovalScope, first_error_snippet, is_checked_source_or_config},
    git_and_fs_ops::{MoveCopyOpts, push_mv_or_cp_targets},
    powershell_commands::{PsArg, PsCommandCall, analyze_ps_command},
};

fn normalize_ps_var_name(raw: &str) -> Option<String> {
    let stripped = raw.trim().strip_prefix('$')?;
    let inner = stripped
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(stripped);
    if inner.is_empty() || inner.contains(':') {
        return None;
    }
    Some(inner.to_ascii_lowercase())
}

fn eval_ps_expandable_string(
    node: tree_sitter::Node<'_>,
    source: &str,
    vars: &HashMap<String, String>,
) -> Option<String> {
    let start = node.start_byte();
    let end = node.end_byte();
    let raw = source.get(start..end)?;
    let (inner_start, inner_end) = if raw.starts_with("@\"") && raw.ends_with("\"@") {
        let first_nl = raw.find('\n')?;
        let last_nl = raw.rfind('\n')?;
        if last_nl <= first_nl {
            return Some(String::new());
        }
        (start + first_nl + 1, start + last_nl)
    } else if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
        (start + 1, end - 1)
    } else {
        return None;
    };
    let mut out = String::new();
    let mut cursor_byte = inner_start;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let c_start = child.start_byte();
        let c_end = child.end_byte();
        if c_start > cursor_byte {
            out.push_str(&unescape_ps_double_quoted(
                source.get(cursor_byte..c_start)?,
            ));
        }
        match child.kind() {
            "variable" => {
                let name = normalize_ps_var_name(child.utf8_text(source.as_bytes()).ok()?)?;
                out.push_str(vars.get(&name)?);
            }
            _ => return None,
        }
        cursor_byte = c_end;
    }
    if cursor_byte < inner_end {
        out.push_str(&unescape_ps_double_quoted(
            source.get(cursor_byte..inner_end)?,
        ));
    }
    Some(out)
}

fn unescape_ps_double_quoted(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut chars = segment.chars();
    while let Some(ch) = chars.next() {
        if ch == '`' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(next) => out.push(next),
                None => out.push('`'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn eval_ps_value(
    node: tree_sitter::Node<'_>,
    source: &str,
    vars: &HashMap<String, String>,
) -> Option<String> {
    match node.kind() {
        "verbatim_string_characters" => {
            let raw = node.utf8_text(source.as_bytes()).ok()?;
            let inner = raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\''))?;
            Some(inner.replace("''", "'"))
        }
        "verbatim_here_string_characters" => {
            let raw = node.utf8_text(source.as_bytes()).ok()?;
            let first_nl = raw.find('\n')?;
            let last_nl = raw.rfind('\n')?;
            if last_nl <= first_nl {
                Some(String::new())
            } else {
                Some(raw[first_nl + 1..last_nl].to_string())
            }
        }
        "expandable_string_literal" | "expandable_here_string_literal" => {
            eval_ps_expandable_string(node, source, vars)
        }
        "string_literal" => {
            let child = node.named_child(0)?;
            eval_ps_value(child, source, vars)
        }
        "variable" => {
            let raw = node.utf8_text(source.as_bytes()).ok()?;
            let name = normalize_ps_var_name(raw)?;
            vars.get(&name).cloned()
        }
        "redirected_file_name" => {
            let mut cursor = node.walk();
            let mut non_sep = node
                .named_children(&mut cursor)
                .filter(|child| child.kind() != "command_argument_sep");
            let first = non_sep.next()?;
            if non_sep.next().is_some() {
                return None;
            }
            eval_ps_value(first, source, vars)
        }
        "generic_token" | "integer_literal" | "real_literal" | "command_name" => {
            let raw = node.utf8_text(source.as_bytes()).ok()?;
            if raw.contains('$') || raw.contains('*') || raw.contains('?') || raw.contains('[') {
                return None;
            }
            Some(raw.to_string())
        }
        _ => {
            if node.named_child_count() == 1 {
                let child = node.named_child(0)?;
                return eval_ps_value(child, source, vars);
            }
            None
        }
    }
}

fn eval_ps_redirection(
    node: tree_sitter::Node<'_>,
    source: &str,
    vars: &HashMap<String, String>,
) -> RedirectEval {
    let mut is_write = false;
    let mut append = false;
    let mut dest_node: Option<tree_sitter::Node<'_>> = None;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "file_redirection_operator" => {
                if let Ok(op) = child.utf8_text(source.as_bytes())
                    && op.contains('>')
                {
                    is_write = true;
                    append = op.contains(">>");
                }
            }
            "redirected_file_name" => {
                dest_node = Some(child);
            }
            _ => {}
        }
    }
    if !is_write {
        return RedirectEval::NotWrite;
    }
    let Some(dest) = dest_node else {
        return RedirectEval::Dynamic("missing PowerShell redirect destination".to_string());
    };
    let raw_dest = dest
        .utf8_text(source.as_bytes())
        .unwrap_or("<non-utf8>")
        .trim()
        .to_string();
    let Some(path) = eval_ps_value(dest, source, vars) else {
        return RedirectEval::Dynamic(format!("PowerShell redirect destination {raw_dest:?}"));
    };
    if is_dev_null_or_fd(&path) || path.starts_with('&') {
        RedirectEval::NotWrite
    } else {
        RedirectEval::Resolved(BashRedirect { path, append })
    }
}

struct PsWalkState<'a> {
    dir: &'a mut PathBuf,
    dir_stack: &'a mut Vec<PathBuf>,
    vars: &'a mut HashMap<String, String>,
    depth: u8,
    out: &'a mut ShellAnalysis,
}

fn walk_ps_node(
    node: tree_sitter::Node<'_>,
    source: &str,
    piped_stdin: Option<&str>,
    state: &mut PsWalkState<'_>,
) -> Result<Option<String>> {
    match node.kind() {
        "pipeline" => {
            let mut cursor = node.walk();
            let children: Vec<tree_sitter::Node<'_>> = node.named_children(&mut cursor).collect();
            let mut piped: Option<String> = piped_stdin.map(str::to_string);
            for child in children {
                piped = walk_ps_node(child, source, piped.as_deref(), state)?;
            }
            return Ok(piped);
        }
        "expression_with_redirections" | "pipeline_chain" => {
            let mut redirects = Vec::new();
            let mut expr_val: Option<String> = piped_stdin.map(str::to_string);
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "redirections" {
                    let mut rc = child.walk();
                    for red in child.named_children(&mut rc) {
                        match eval_ps_redirection(red, source, state.vars) {
                            RedirectEval::Resolved(r) => {
                                state.out.targets.push(state.dir.join(&r.path));
                                redirects.push(r);
                            }
                            RedirectEval::Dynamic(detail) => {
                                state
                                    .out
                                    .problems
                                    .push(ShellProblem::DynamicWriteTarget { detail });
                            }
                            RedirectEval::NotWrite => {}
                        }
                    }
                } else if child.kind() == "redirection" {
                    match eval_ps_redirection(child, source, state.vars) {
                        RedirectEval::Resolved(r) => {
                            state.out.targets.push(state.dir.join(&r.path));
                            redirects.push(r);
                        }
                        RedirectEval::Dynamic(detail) => {
                            state
                                .out
                                .problems
                                .push(ShellProblem::DynamicWriteTarget { detail });
                        }
                        RedirectEval::NotWrite => {}
                    }
                } else if child.kind() != "command"
                    && let Some(v) = eval_ps_value(child, source, state.vars)
                {
                    expr_val = Some(v);
                } else {
                    expr_val = walk_ps_node(child, source, expr_val.as_deref(), state)?;
                }
            }
            if !redirects.is_empty()
                && let Some(val) = &expr_val
            {
                let body = format!("{val}\n");
                for r in &redirects {
                    state
                        .out
                        .stage_write(state.dir.join(&r.path), body.clone(), r.append)?;
                }
            }
            return Ok(expr_val);
        }
        "assignment_expression" => {
            let mut left_var: Option<String> = None;
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "left_assignment_expression" {
                    let text = child.utf8_text(source.as_bytes()).unwrap_or_default();
                    left_var = normalize_ps_var_name(text);
                }
            }
            if let Some(var_name) = left_var {
                if let Some(val_node) = node.child_by_field_name("value") {
                    if let Some(val) = eval_ps_value(val_node, source, state.vars) {
                        state.vars.insert(var_name, val);
                    } else {
                        state.vars.remove(&var_name);
                    }
                    walk_ps_node(val_node, source, None, state)?;
                }
                return Ok(None);
            }
        }
        "redirection" => {
            match eval_ps_redirection(node, source, state.vars) {
                RedirectEval::Resolved(redir) => {
                    state.out.targets.push(state.dir.join(redir.path));
                }
                RedirectEval::Dynamic(detail) => {
                    state
                        .out
                        .problems
                        .push(ShellProblem::DynamicWriteTarget { detail });
                }
                RedirectEval::NotWrite => {}
            }
            return Ok(None);
        }
        "command" => {
            let Some(name_node) = node.child_by_field_name("command_name") else {
                return Ok(None);
            };
            let Some(cmd_raw) = eval_ps_value(name_node, source, state.vars) else {
                state.out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "dynamic PowerShell command name".to_string(),
                });
                return Ok(None);
            };
            let cmd = cmd_raw.to_ascii_lowercase();
            let mut args: Vec<PsArg> = Vec::new();
            let mut redirects: Vec<BashRedirect> = Vec::new();
            if let Some(elements) = node.child_by_field_name("command_elements") {
                let mut cursor = elements.walk();
                for child in elements.named_children(&mut cursor) {
                    match child.kind() {
                        "command_argument_sep" => {}
                        "redirection" => match eval_ps_redirection(child, source, state.vars) {
                            RedirectEval::Resolved(redir) => {
                                state.out.targets.push(state.dir.join(&redir.path));
                                redirects.push(redir);
                            }
                            RedirectEval::Dynamic(detail) => {
                                state
                                    .out
                                    .problems
                                    .push(ShellProblem::DynamicWriteTarget { detail });
                            }
                            RedirectEval::NotWrite => {}
                        },
                        "command_parameter" => {
                            if let Ok(raw) = child.utf8_text(source.as_bytes()) {
                                if let Some((param_name, inline_val)) = raw.split_once(':') {
                                    args.push(PsArg::Param(param_name.to_ascii_lowercase()));
                                    if !inline_val.is_empty() {
                                        args.push(PsArg::Value(Some(inline_val.to_string())));
                                    }
                                } else {
                                    args.push(PsArg::Param(raw.to_ascii_lowercase()));
                                }
                            }
                        }
                        "array_literal_expression" => {
                            let mut ac = child.walk();
                            for item in child.named_children(&mut ac) {
                                args.push(PsArg::Value(eval_ps_value(item, source, state.vars)));
                            }
                        }
                        _ => {
                            args.push(PsArg::Value(eval_ps_value(child, source, state.vars)));
                        }
                    }
                }
            }
            let call = PsCommandCall {
                cmd: &cmd,
                args: &args,
                redirects: &redirects,
                piped_stdin,
                analyze_nested: collect_ps_write_analysis,
            };
            return analyze_ps_command(
                &call,
                state.dir,
                state.dir_stack,
                state.vars,
                state.depth,
                state.out,
            );
        }
        "invokation_expression" => {
            let mut cursor = node.walk();
            let children: Vec<tree_sitter::Node<'_>> = node.named_children(&mut cursor).collect();
            let receiver = children
                .first()
                .and_then(|n| n.utf8_text(source.as_bytes()).ok())
                .map(|s| s.trim().to_ascii_lowercase());
            let member = children
                .iter()
                .find(|n| n.kind() == "member_name")
                .and_then(|n| n.utf8_text(source.as_bytes()).ok())
                .map(|s| s.trim().to_ascii_lowercase());
            let arg_list = children.iter().find(|n| n.kind() == "argument_list");
            if let (Some(recv), Some(method), Some(args_node)) = (receiver, member, arg_list)
                && (recv == "[io.file]"
                    || recv == "[system.io.file]"
                    || recv.ends_with(".io.file]"))
            {
                let mut call_args: Vec<Option<String>> = Vec::new();
                if let Some(expr_list) = args_node.child_by_field_name("argument_expression_list") {
                    let mut ac = expr_list.walk();
                    for arg_node in expr_list.named_children(&mut ac) {
                        call_args.push(eval_ps_value(arg_node, source, state.vars));
                    }
                }
                match method.as_str() {
                    "writealltext" | "appendalltext" => {
                        let Some(p) = call_args.first().and_then(|v| v.as_deref()) else {
                            state.out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: format!("dynamic path in `[IO.File]::{method}()`"),
                            });
                            return Ok(None);
                        };
                        if !is_dev_null_or_fd(p) {
                            let target = state.dir.join(p);
                            state.out.targets.push(target.clone());
                            if let Some(content) = call_args.get(1).and_then(|v| v.as_deref()) {
                                state.out.stage_write(
                                    target,
                                    content.to_string(),
                                    method == "appendalltext",
                                )?;
                            } else if is_checked_source_or_config(&target) {
                                state.out.problems.push(ShellProblem::DynamicWriteTarget {
                                    detail: format!(
                                        "dynamic content in `[IO.File]::{method}({p:?}, ...)`"
                                    ),
                                });
                            }
                        }
                    }
                    "writealllines" | "writeallbytes" => {
                        let Some(p) = call_args.first().and_then(|v| v.as_deref()) else {
                            state.out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: format!("dynamic path in `[IO.File]::{method}()`"),
                            });
                            return Ok(None);
                        };
                        if !is_dev_null_or_fd(p) {
                            let target = state.dir.join(p);
                            state.out.targets.push(target.clone());
                            if is_checked_source_or_config(&target) {
                                state.out.problems.push(ShellProblem::DynamicWriteTarget {
                                    detail: format!(
                                        "non-literal content in `[IO.File]::{method}({p:?}, ...)`"
                                    ),
                                });
                            }
                        }
                    }
                    "delete" => {
                        let Some(p) = call_args.first().and_then(|v| v.as_deref()) else {
                            state.out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: "dynamic path in `[IO.File]::Delete()`".to_string(),
                            });
                            return Ok(None);
                        };
                        if !is_dev_null_or_fd(p) {
                            let target = state.dir.join(p);
                            state.out.targets.push(target.clone());
                            state.out.stage_remove(target, RemovalScope::File)?;
                        }
                    }
                    "move" | "copy" => {
                        let src_opt = call_args.first().and_then(|v| v.as_deref());
                        let dst_opt = call_args.get(1).and_then(|v| v.as_deref());
                        if let (Some(src), Some(dst)) = (src_opt, dst_opt) {
                            push_mv_or_cp_targets(
                                state.dir,
                                &[src.to_string(), dst.to_string()],
                                MoveCopyOpts {
                                    target_dir: None,
                                    include_sources: method == "move",
                                    stage_contents: true,
                                    mode: OverwriteMode::Force,
                                    no_target_dir: false,
                                    allow_dir_copy: true,
                                },
                                state.out,
                            )?;
                        } else {
                            state.out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: format!("dynamic path in `[IO.File]::{method}()`"),
                            });
                        }
                    }
                    _ => {}
                }
                return Ok(None);
            }
        }
        "string_literal"
        | "verbatim_string_characters"
        | "expandable_string_literal"
        | "verbatim_here_string_characters"
        | "expandable_here_string_literal" => {
            return Ok(eval_ps_value(node, source, state.vars));
        }
        _ => {}
    }
    let mut last = None;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if let Some(v) = walk_ps_node(child, source, piped_stdin, state)? {
            last = Some(v);
        }
    }
    Ok(last)
}

pub(super) fn collect_ps_write_analysis(
    command: &str,
    cwd: &Path,
    inherited_vars: &HashMap<String, String>,
    depth: u8,
    out: &mut ShellAnalysis,
) -> Result<()> {
    let mut parser = tree_sitter::Parser::new();
    let lang: tree_sitter::Language = tree_sitter_powershell::LANGUAGE.into();
    parser
        .set_language(&lang)
        .context("loading tree-sitter-powershell grammar")?;
    let tree = parser
        .parse(command, None)
        .ok_or_else(|| anyhow!("tree-sitter-powershell failed to parse PowerShell command"))?;
    let root = tree.root_node();
    if root.has_error() {
        out.problems.push(ShellProblem::ParseError {
            shell: "PowerShell",
            detail: first_error_snippet(root, command),
        });
        return Ok(());
    }
    let mut dir = cwd.to_path_buf();
    let mut dir_stack = Vec::new();
    let mut vars = inherited_vars.clone();
    let mut state = PsWalkState {
        dir: &mut dir,
        dir_stack: &mut dir_stack,
        vars: &mut vars,
        depth,
        out,
    };
    walk_ps_node(root, command, None, &mut state)?;
    Ok(())
}
