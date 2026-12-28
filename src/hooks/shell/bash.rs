use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};

use super::{
    ShellAnalysis, ShellProblem,
    bash_commands::{BashCommandOuter, analyze_bash_command},
    bash_words::{
        BashHeredoc, BashRedirect, RedirectEval, bash_heredoc_info, bash_redirect_eval,
        eval_bash_herestring, eval_bash_word,
    },
    fs_state::{ExitStatus, first_error_snippet},
};

fn record_bash_assignment(
    node: tree_sitter::Node<'_>,
    source: &str,
    vars: &mut HashMap<String, String>,
) {
    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    let Ok(name) = name_node.utf8_text(source.as_bytes()) else {
        return;
    };
    match node.child_by_field_name("value") {
        Some(value_node) => {
            if let Some(val) = eval_bash_word(value_node, source, vars) {
                vars.insert(name.to_string(), val);
            } else {
                vars.remove(name);
            }
        }
        None => {
            vars.insert(name.to_string(), String::new());
        }
    }
}

fn walk_bash_node(
    node: tree_sitter::Node<'_>,
    source: &str,
    outer: &BashCommandOuter<'_>,
    dir: &mut PathBuf,
    vars: &mut HashMap<String, String>,
    depth: u8,
    out: &mut ShellAnalysis,
) -> Result<Option<String>> {
    out.status = ExitStatus::Unknown;
    match node.kind() {
        "subshell" => {
            let outer_cd = out.unresolved_cd;
            let mut sub_dir = dir.clone();
            let mut sub_vars = vars.clone();
            let mut last = None;
            let mut cursor = node.walk();
            let empty = BashCommandOuter {
                heredocs: &[],
                redirects: &[],
                piped_stdin: None,
            };
            for child in node.named_children(&mut cursor) {
                last = walk_bash_node(
                    child,
                    source,
                    &empty,
                    &mut sub_dir,
                    &mut sub_vars,
                    depth,
                    out,
                )?;
            }
            if out.unresolved_cd != outer_cd {
                out.check_directory_effects();
                out.unresolved_cd = outer_cd;
            }
            if !outer.redirects.is_empty()
                && let Some(content) = &last
            {
                for redir in outer.redirects {
                    out.stage_write(dir.join(&redir.path), content.clone(), redir.append)?;
                }
            }
            Ok(last)
        }
        "variable_assignment" => {
            record_bash_assignment(node, source, vars);
            Ok(None)
        }
        "if_statement"
        | "case_statement"
        | "while_statement"
        | "for_statement"
        | "c_style_for_statement"
        | "negated_command" => {
            let before = (out.targets.len(), out.untracked.len(), out.uncertain_index);
            let mut conditional_dir = dir.clone();
            let mut conditional_vars = vars.clone();
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                walk_bash_node(
                    child,
                    source,
                    outer,
                    &mut conditional_dir,
                    &mut conditional_vars,
                    depth,
                    out,
                )?;
            }
            out.status = match (node.kind(), out.status) {
                ("negated_command", ExitStatus::Success) => ExitStatus::Failure,
                ("negated_command", ExitStatus::Failure) => ExitStatus::Success,
                _ => ExitStatus::Unknown,
            };
            if (out.targets.len(), out.untracked.len(), out.uncertain_index) != before
                || conditional_dir != *dir
                || conditional_vars != *vars
            {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: format!(
                        "{} changes files or target resolution conditionally",
                        node.kind()
                    ),
                });
            }
            Ok(None)
        }
        "list" => {
            let mut cursor = node.walk();
            let mut last = None;
            let empty = BashCommandOuter {
                heredocs: &[],
                redirects: &[],
                piped_stdin: None,
            };
            let mut operator = None;
            for child in node.children(&mut cursor) {
                match child.kind() {
                    "&&" | "||" => operator = Some(child.kind()),
                    "comment" => {}
                    _ if matches!(
                        (operator, out.status),
                        (Some("&&"), ExitStatus::Failure) | (Some("||"), ExitStatus::Success)
                    ) => {}
                    _ if operator.is_some()
                        && out.status == ExitStatus::Unknown
                        && depth == 0
                        && out.targets.is_empty()
                        && out.staged.is_empty()
                        && out.untracked.is_empty()
                        && !out.uncertain_index
                        && node.parent().is_some_and(|p| {
                            p.kind() == "program" && p.named_child_count() == 1
                        }) =>
                    {
                        last = walk_bash_node(child, source, outer, dir, vars, depth, out)?;
                    }
                    _ if matches!(
                        (operator, out.status),
                        (Some("||"), ExitStatus::Unknown | ExitStatus::Mutation)
                            | (Some("&&"), ExitStatus::Unknown)
                    ) =>
                    {
                        let mut alternate_dir = dir.clone();
                        let mut alternate_vars = vars.clone();
                        let mut alternate = ShellAnalysis::for_cwd(dir);
                        walk_bash_node(
                            child,
                            source,
                            outer,
                            &mut alternate_dir,
                            &mut alternate_vars,
                            depth,
                            &mut alternate,
                        )?;
                        if !alternate.targets.is_empty()
                            || !alternate.staged.is_empty()
                            || !alternate.removed_paths.is_empty()
                            || !alternate.untracked.is_empty()
                            || !alternate.git_added.is_empty()
                            || alternate.uncertain_index
                            || alternate_dir != *dir
                            || alternate_vars != *vars
                        {
                            out.problems.push(ShellProblem::UnresolvedEffects {
                                detail: "a conditional branch changes files, the Git index or target resolution; submit it separately".into(),
                            });
                        }
                        out.status = ExitStatus::Unknown;
                        if alternate.unresolved_cd.is_some() {
                            out.unresolved_cd.get_or_insert(out.targets.len());
                        }
                        out.targets.extend(alternate.targets);
                        out.problems.extend(alternate.problems);
                        last = None;
                    }
                    _ => {
                        let context = if operator.is_some() { outer } else { &empty };
                        last = walk_bash_node(child, source, context, dir, vars, depth, out)?;
                    }
                }
            }
            Ok(last)
        }
        "pipeline" => {
            let mut cursor = node.walk();
            let children: Vec<tree_sitter::Node<'_>> = node.named_children(&mut cursor).collect();
            let mut piped: Option<String> = outer.piped_stdin.map(str::to_string);
            for (idx, child) in children.iter().enumerate() {
                let is_first = idx == 0;
                let is_last = idx + 1 == children.len();
                let child_outer = BashCommandOuter {
                    heredocs: if is_first { outer.heredocs } else { &[] },
                    redirects: if is_last { outer.redirects } else { &[] },
                    piped_stdin: piped.as_deref(),
                };
                piped = walk_bash_node(*child, source, &child_outer, dir, vars, depth, out)?;
            }
            Ok(piped)
        }
        "redirected_statement" => {
            let mut heredocs: Vec<BashHeredoc> = outer.heredocs.to_vec();
            let mut redirects: Vec<BashRedirect> = outer.redirects.to_vec();
            let mut body_node: Option<tree_sitter::Node<'_>> = None;
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "file_redirect" => match bash_redirect_eval(child, source, vars) {
                        RedirectEval::Resolved(redir) => redirects.push(redir),
                        RedirectEval::Dynamic(detail) => {
                            out.problems
                                .push(ShellProblem::DynamicWriteTarget { detail });
                        }
                        RedirectEval::NotWrite => {}
                    },
                    "herestring_redirect" => match eval_bash_herestring(child, source, vars) {
                        Ok(h) => heredocs.push(h),
                        Err(detail) => {
                            out.problems
                                .push(ShellProblem::DynamicWriteTarget { detail });
                        }
                    },
                    "heredoc_redirect" => {
                        if let Some(h) = bash_heredoc_info(child, source) {
                            heredocs.push(h);
                        }
                        let mut hc = child.walk();
                        for sub in child.named_children(&mut hc) {
                            if sub.kind() == "file_redirect" {
                                match bash_redirect_eval(sub, source, vars) {
                                    RedirectEval::Resolved(redir) => redirects.push(redir),
                                    RedirectEval::Dynamic(detail) => {
                                        out.problems
                                            .push(ShellProblem::DynamicWriteTarget { detail });
                                    }
                                    RedirectEval::NotWrite => {}
                                }
                            }
                        }
                    }
                    _ => {
                        if body_node.is_none() {
                            body_node = Some(child);
                        }
                    }
                }
            }
            let child_outer = BashCommandOuter {
                heredocs: &heredocs,
                redirects: &redirects,
                piped_stdin: outer.piped_stdin,
            };
            let result = if let Some(body) = body_node {
                walk_bash_node(body, source, &child_outer, dir, vars, depth, out)?
            } else {
                None
            };
            for redir in redirects {
                out.targets.push(dir.join(redir.path));
            }
            Ok(result)
        }
        "command" => walk_bash_command(node, source, outer, dir, vars, depth, out),
        "file_redirect" => {
            match bash_redirect_eval(node, source, vars) {
                RedirectEval::Resolved(redir) => {
                    out.targets.push(dir.join(redir.path));
                }
                RedirectEval::Dynamic(detail) => {
                    out.problems
                        .push(ShellProblem::DynamicWriteTarget { detail });
                }
                RedirectEval::NotWrite => {}
            }
            Ok(None)
        }
        _ => {
            let mut last = None;
            let mut cursor = node.walk();
            let empty = BashCommandOuter {
                heredocs: &[],
                redirects: &[],
                piped_stdin: None,
            };
            for child in node.named_children(&mut cursor) {
                last = walk_bash_node(child, source, &empty, dir, vars, depth, out)?;
            }
            Ok(last)
        }
    }
}

fn walk_bash_command(
    node: tree_sitter::Node<'_>,
    source: &str,
    outer: &BashCommandOuter<'_>,
    dir: &mut PathBuf,
    vars: &mut HashMap<String, String>,
    depth: u8,
    out: &mut ShellAnalysis,
) -> Result<Option<String>> {
    let mut words = Vec::new();
    let mut heredocs: Vec<BashHeredoc> = outer.heredocs.to_vec();
    let mut redirects: Vec<BashRedirect> = outer.redirects.to_vec();
    let mut local_vars = vars.clone();
    let mut has_command_word = false;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if !matches!(
            child.kind(),
            "variable_assignment"
                | "comment"
                | "file_redirect"
                | "heredoc_redirect"
                | "herestring_redirect"
        ) {
            has_command_word = true;
            break;
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "comment" => {}
            "variable_assignment" => {
                if has_command_word {
                    record_bash_assignment(child, source, &mut local_vars);
                } else {
                    record_bash_assignment(child, source, vars);
                    record_bash_assignment(child, source, &mut local_vars);
                }
            }
            "file_redirect" => match bash_redirect_eval(child, source, &local_vars) {
                RedirectEval::Resolved(redir) => {
                    out.targets.push(dir.join(&redir.path));
                    redirects.push(redir);
                }
                RedirectEval::Dynamic(detail) => {
                    out.problems
                        .push(ShellProblem::DynamicWriteTarget { detail });
                }
                RedirectEval::NotWrite => {}
            },
            "herestring_redirect" => match eval_bash_herestring(child, source, &local_vars) {
                Ok(h) => heredocs.push(h),
                Err(detail) => {
                    out.problems
                        .push(ShellProblem::DynamicWriteTarget { detail });
                }
            },
            "heredoc_redirect" => {
                if let Some(h) = bash_heredoc_info(child, source) {
                    heredocs.push(h);
                }
                let mut hc = child.walk();
                for sub in child.named_children(&mut hc) {
                    if sub.kind() == "file_redirect" {
                        match bash_redirect_eval(sub, source, &local_vars) {
                            RedirectEval::Resolved(redir) => {
                                out.targets.push(dir.join(&redir.path));
                                redirects.push(redir);
                            }
                            RedirectEval::Dynamic(detail) => {
                                out.problems
                                    .push(ShellProblem::DynamicWriteTarget { detail });
                            }
                            RedirectEval::NotWrite => {}
                        }
                    }
                }
            }
            _ => {
                words.push(eval_bash_word(child, source, &local_vars));
            }
        }
    }
    if !words.is_empty() {
        let call_outer = BashCommandOuter {
            heredocs: &heredocs,
            redirects: &redirects,
            piped_stdin: outer.piped_stdin,
        };
        let before = (out.targets.len(), out.untracked.len());
        let stdout = analyze_bash_command(
            &words,
            &call_outer,
            dir,
            &local_vars,
            depth,
            collect_shell_write_analysis,
            out,
        )?;
        if out.status == ExitStatus::Unknown && before != (out.targets.len(), out.untracked.len()) {
            out.status = ExitStatus::Mutation;
        }
        if depth == 0
            && node
                .parent()
                .is_some_and(|parent| parent.kind() == "program" && parent.named_child_count() == 1)
            && node
                .named_children(&mut node.walk())
                .all(|child| match child.kind() {
                    "command_name" => child
                        .named_child(0)
                        .is_some_and(|name| name.kind() == "word"),
                    "word" | "raw_string" | "number" => true,
                    _ => false,
                })
            && let Some(argv) = words
                .iter()
                .map(Option::as_deref)
                .collect::<Option<Vec<_>>>()
        {
            out.read_only = match argv.as_slice() {
                ["true" | ":"] | ["pwd"] | ["pwd", "-P" | "-L"] => true,
                ["git", "status", args @ ..] | ["git", "-C", _, "status", args @ ..] => args
                    .iter()
                    .all(|arg| matches!(*arg, "-s" | "--short" | "--porcelain")),
                ["git", "diff", args @ ..] | ["git", "-C", _, "diff", args @ ..] => {
                    args.iter().take_while(|arg| **arg != "--").all(|arg| {
                        !arg.starts_with('-')
                            || arg
                                .strip_prefix("-U")
                                .or_else(|| arg.strip_prefix("--unified="))
                                .is_some_and(|n| {
                                    !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                                })
                            || matches!(
                                *arg,
                                "--stat"
                                    | "--name-only"
                                    | "--name-status"
                                    | "--numstat"
                                    | "--cached"
                                    | "--staged"
                                    | "--check"
                                    | "--no-renames"
                            )
                    })
                }
                ["cat" | "echo" | "printf", ..] => stdout.is_some(),
                _ => false,
            };
        }
        return Ok(stdout);
    }
    Ok(None)
}

pub(super) fn collect_shell_write_analysis(
    command: &str,
    cwd: &Path,
    inherited_vars: &HashMap<String, String>,
    depth: u8,
    out: &mut ShellAnalysis,
) -> Result<()> {
    let mut parser = tree_sitter::Parser::new();
    let lang: tree_sitter::Language = tree_sitter_bash::LANGUAGE.into();
    parser
        .set_language(&lang)
        .context("loading tree-sitter-bash grammar")?;
    let tree = parser
        .parse(command, None)
        .ok_or_else(|| anyhow!("tree-sitter-bash failed to parse shell command"))?;
    let root = tree.root_node();
    if root.has_error() {
        out.problems.push(ShellProblem::ParseError {
            shell: "bash",
            detail: first_error_snippet(root, command),
        });
        return Ok(());
    }
    let mut dir = cwd.to_path_buf();
    let mut vars = inherited_vars.clone();
    let empty = BashCommandOuter {
        heredocs: &[],
        redirects: &[],
        piped_stdin: None,
    };
    walk_bash_node(root, command, &empty, &mut dir, &mut vars, depth, out)?;
    if depth == 0 {
        out.read_only &= out.problems.is_empty()
            && out.targets.is_empty()
            && out.staged.is_empty()
            && out.removed_paths.is_empty();
    }
    Ok(())
}
