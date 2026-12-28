use std::{collections::HashMap, path::PathBuf};

use anyhow::{Result, bail};

use crate::{
    hooks::is_dev_null_or_fd,
    repo::fs_identity::{entry_identity, entry_path},
};

use super::{
    ShellAnalysis, ShellProblem,
    bash_builtins::{
        TransparentCommand, analyze_mv_cp_install_ln, analyze_rm_mkdir_touch_truncate,
        literal_stdout_of_command, strip_transparent_command,
    },
    bash_git::analyze_git_command,
    bash_words::{
        BashHeredoc, BashRedirect, read_patch_file_paths, render_heredocs, unified_diff_paths,
    },
    fs_state::{ExitStatus, NestedShellAnalyzer, is_checked_source_or_config},
    node_eval::js_eval_write_analysis,
    python_eval::python_eval_write_analysis,
};

pub(super) struct BashCommandOuter<'a> {
    pub(super) heredocs: &'a [BashHeredoc],
    pub(super) redirects: &'a [BashRedirect],
    pub(super) piped_stdin: Option<&'a str>,
}

pub(super) fn analyze_bash_command(
    words: &[Option<String>],
    outer: &BashCommandOuter<'_>,
    dir: &mut PathBuf,
    vars: &HashMap<String, String>,
    depth: u8,
    analyze_nested: NestedShellAnalyzer,
    out: &mut ShellAnalysis,
) -> Result<Option<String>> {
    let heredocs = outer.heredocs;
    let redirects = outer.redirects;
    let piped_stdin = outer.piped_stdin;
    let mut cmd_dir = dir.clone();
    let (cmd, args) = match strip_transparent_command(words, &mut cmd_dir) {
        TransparentCommand::Resolved(c, a) => (c, a),
        TransparentCommand::DynamicCommand => {
            out.problems.push(ShellProblem::DynamicWriteTarget {
                detail: "dynamic command name expansion".to_string(),
            });
            return Ok(None);
        }
        TransparentCommand::Empty => return Ok(None),
    };
    out.status = match cmd.as_str() {
        "true" | ":" if redirects.is_empty() => ExitStatus::Success,
        "false" => ExitStatus::Failure,
        "mv" | "rm" | "unlink" | "mkdir" | "cd" | "cp" | "tee" => ExitStatus::Mutation,
        "printf" | "echo" if !redirects.is_empty() => ExitStatus::Mutation,
        _ => ExitStatus::Unknown,
    };
    let problems_before = out.problems.len();
    if !redirects.is_empty() && out.live_fs {
        for redir in redirects {
            let target_id = entry_identity(&cmd_dir.join(&redir.path))?;
            if !out.parent_is_directory(&target_id)? || out.is_directory(&target_id.resolved)? {
                out.status = ExitStatus::Failure;
                return Ok(None);
            }
        }
    }
    let literal_stdout =
        literal_stdout_of_command(&cmd, args, heredocs, vars, piped_stdin, &cmd_dir, out)?;
    if !redirects.is_empty() {
        if let Some(content) = &literal_stdout {
            for redir in redirects {
                out.stage_write(cmd_dir.join(&redir.path), content.clone(), redir.append)?;
            }
        } else if out.problems.len() == problems_before {
            for redir in redirects {
                let target = cmd_dir.join(&redir.path);
                if is_checked_source_or_config(&target) {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: format!(
                            "non-literal stdout redirected from `{cmd}` into {}",
                            redir.path
                        ),
                    });
                }
            }
        }
    }
    match cmd.as_str() {
        "cd" => {
            let target = match args {
                [Some(target)] if !target.starts_with('-') => Some(target),
                [Some(flag), Some(target)] if flag == "--" => Some(target),
                _ => None,
            };
            if let Some(target) = target {
                let next = entry_path(&dir.join(target))?;
                if next.is_symlink() {
                    out.unresolved_cd.get_or_insert(out.targets.len());
                    out.status = ExitStatus::Unknown;
                } else if target.is_empty()
                    || (out.is_directory(dir)? && !out.is_directory(&next)?)
                {
                    out.status = ExitStatus::Failure;
                } else {
                    *dir = next;
                }
            } else {
                out.unresolved_cd.get_or_insert(out.targets.len());
                out.status = ExitStatus::Unknown;
            }
        }
        "eval" => {
            if args.is_empty() {
                return Ok(None);
            }
            let mut parts = Vec::new();
            for item in args {
                match item.as_deref() {
                    Some(s) => parts.push(s),
                    None => {
                        out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: "dynamic `eval` payload".to_string(),
                        });
                        return Ok(None);
                    }
                }
            }
            if depth >= 8 {
                bail!("shell command nesting exceeded maximum depth");
            }
            let joined_cmd = parts.join(" ");
            analyze_nested(&joined_cmd, &cmd_dir, vars, depth + 1, out)?;
        }
        "tee" => {
            let mut append = false;
            let mut end_opts = false;
            let mut tee_targets = Vec::new();
            for item in args {
                let Some(arg) = item.as_deref() else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: "dynamic `tee` destination".to_string(),
                    });
                    continue;
                };
                if !end_opts && arg == "--" {
                    end_opts = true;
                    continue;
                }
                if !end_opts && arg.starts_with('-') {
                    if arg == "-a"
                        || arg == "--append"
                        || (!arg.starts_with("--") && arg.contains('a'))
                    {
                        append = true;
                    }
                    continue;
                }
                if !is_dev_null_or_fd(arg) {
                    let target = cmd_dir.join(arg);
                    out.targets.push(target.clone());
                    tee_targets.push(target);
                }
            }
            let tee_problems_before = out.problems.len();
            let body = if !heredocs.is_empty() {
                render_heredocs(heredocs, vars, out)
            } else {
                piped_stdin.map(str::to_string)
            };
            if let Some(content) = body {
                for target in tee_targets {
                    out.stage_write(target, content.clone(), append)?;
                }
                return Ok(Some(content));
            } else if out.problems.len() == tee_problems_before {
                for target in tee_targets {
                    if is_checked_source_or_config(&target) {
                        out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: format!(
                                "non-literal stdin written by `tee` to {}",
                                target.display()
                            ),
                        });
                    }
                }
            }
        }
        "mv" | "cp" | "install" | "ln" => {
            analyze_mv_cp_install_ln(&cmd, args, &cmd_dir, out)?;
        }
        "curl" => {
            let mut i = 0usize;
            while i < args.len() {
                let Some(arg) = args[i].as_deref() else {
                    i += 1;
                    continue;
                };
                if arg == "-o" || arg == "--output" {
                    match args.get(i + 1).and_then(|w| w.as_deref()) {
                        Some(dest) if !is_dev_null_or_fd(dest) => {
                            out.targets.push(cmd_dir.join(dest));
                        }
                        Some(_) => {}
                        None => out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: "dynamic `curl -o` destination".to_string(),
                        }),
                    }
                    i += 2;
                    continue;
                }
                if let Some(dest) = arg.strip_prefix("--output=")
                    && !is_dev_null_or_fd(dest)
                {
                    out.targets.push(cmd_dir.join(dest));
                }
                i += 1;
            }
        }
        "wget" => {
            let mut i = 0usize;
            while i < args.len() {
                let Some(arg) = args[i].as_deref() else {
                    i += 1;
                    continue;
                };
                if arg == "-O" || arg == "--output-document" {
                    match args.get(i + 1).and_then(|w| w.as_deref()) {
                        Some(dest) if !is_dev_null_or_fd(dest) => {
                            out.targets.push(cmd_dir.join(dest));
                        }
                        Some(_) => {}
                        None => out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: "dynamic `wget -O` destination".to_string(),
                        }),
                    }
                    i += 2;
                    continue;
                }
                if let Some(dest) = arg.strip_prefix("--output-document=")
                    && !is_dev_null_or_fd(dest)
                {
                    out.targets.push(cmd_dir.join(dest));
                }
                i += 1;
            }
        }
        "rm" | "unlink" | "mkdir" | "touch" | "truncate" => {
            analyze_rm_mkdir_touch_truncate(&cmd, args, &cmd_dir, out)?;
        }
        "dd" => {
            for item in args {
                let Some(arg) = item.as_deref() else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: "dynamic `dd` operand".to_string(),
                    });
                    continue;
                };
                if let Some(dest) = arg.strip_prefix("of=")
                    && !is_dev_null_or_fd(dest)
                {
                    out.targets.push(cmd_dir.join(dest));
                }
            }
        }
        "sed" => {
            let mut in_place = false;
            let mut bare_i_pending_suffix = false;
            let mut has_script_flag = false;
            let mut positional = Vec::new();
            let mut end_opts = false;
            let mut i = 0usize;
            while i < args.len() {
                let Some(arg) = args[i].as_deref() else {
                    if in_place {
                        out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: "dynamic `sed -i` operand".to_string(),
                        });
                    }
                    i += 1;
                    continue;
                };
                if !end_opts && arg == "--" {
                    end_opts = true;
                    i += 1;
                    continue;
                }
                if bare_i_pending_suffix {
                    bare_i_pending_suffix = false;
                    if arg.is_empty() || arg.starts_with('.') {
                        i += 1;
                        continue;
                    }
                }
                if !end_opts && arg.starts_with('-') && arg != "-" {
                    if arg == "-i" {
                        in_place = true;
                        bare_i_pending_suffix = true;
                    } else if arg.starts_with("-i") || arg.starts_with("--in-place") {
                        in_place = true;
                    } else if matches!(arg, "-e" | "-f" | "--expression" | "--file") {
                        has_script_flag = true;
                        i += 2;
                        continue;
                    } else if arg.starts_with("--expression=") || arg.starts_with("--file=") {
                        has_script_flag = true;
                    } else if !arg.starts_with("--") && arg[1..].contains('i') {
                        in_place = true;
                    }
                    i += 1;
                    continue;
                }
                positional.push(arg.to_string());
                i += 1;
            }
            if in_place {
                let files = if has_script_flag {
                    positional.as_slice()
                } else {
                    positional.get(1..).unwrap_or(&[])
                };
                for f in files {
                    if !is_dev_null_or_fd(f) {
                        out.targets.push(cmd_dir.join(f));
                    }
                }
            }
        }
        "perl" => {
            let mut in_place = false;
            let mut has_eval = false;
            let mut positional = Vec::new();
            let mut end_opts = false;
            let mut i = 0usize;
            while i < args.len() {
                let Some(arg) = args[i].as_deref() else {
                    if in_place {
                        out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: "dynamic `perl -i` operand".to_string(),
                        });
                    }
                    i += 1;
                    continue;
                };
                if !end_opts && arg == "--" {
                    end_opts = true;
                    i += 1;
                    continue;
                }
                if !end_opts && arg.starts_with('-') && arg != "-" {
                    if arg == "-e" || arg == "-E" {
                        has_eval = true;
                        i += 2;
                        continue;
                    }
                    if matches!(arg, "-I" | "-M" | "-m") {
                        i += 2;
                        continue;
                    }
                    if !arg.starts_with("--") {
                        let flags = &arg[1..];
                        if flags.contains('i') {
                            in_place = true;
                        }
                        if flags.contains('e') || flags.contains('E') {
                            has_eval = true;
                            if flags.ends_with('e') || flags.ends_with('E') {
                                i += 2;
                                continue;
                            }
                        }
                    }
                    i += 1;
                    continue;
                }
                positional.push(arg.to_string());
                i += 1;
            }
            if in_place {
                let files = if has_eval {
                    positional.as_slice()
                } else {
                    positional.get(1..).unwrap_or(&[])
                };
                for f in files {
                    if !is_dev_null_or_fd(f) {
                        out.targets.push(cmd_dir.join(f));
                    }
                }
            }
        }
        "git" => {
            analyze_git_command(args, &cmd_dir, heredocs, piped_stdin, out)?;
        }
        "patch" => {
            for heredoc in heredocs {
                for p in unified_diff_paths(&heredoc.body) {
                    out.targets.push(cmd_dir.join(p));
                }
            }
            if let Some(stdin_diff) = piped_stdin {
                for p in unified_diff_paths(stdin_diff) {
                    out.targets.push(cmd_dir.join(p));
                }
            }
            let mut i = 0usize;
            let mut positional = Vec::new();
            while i < args.len() {
                let Some(arg) = args[i].as_deref() else {
                    i += 1;
                    continue;
                };
                if arg == "-i" || arg == "--input" {
                    if let Some(patch_arg) = args.get(i + 1).and_then(|w| w.as_deref()) {
                        for p in read_patch_file_paths(&cmd_dir.join(patch_arg))? {
                            out.targets.push(cmd_dir.join(p));
                        }
                    }
                    i += 2;
                    continue;
                }
                if let Some(patch_arg) = arg.strip_prefix("--input=") {
                    for p in read_patch_file_paths(&cmd_dir.join(patch_arg))? {
                        out.targets.push(cmd_dir.join(p));
                    }
                    i += 1;
                    continue;
                }
                if matches!(arg, "-p" | "-d" | "-o" | "-r" | "-F" | "-b" | "-B" | "-z") {
                    i += 2;
                    continue;
                }
                if arg.starts_with('-') {
                    i += 1;
                    continue;
                }
                positional.push(arg.to_string());
                i += 1;
            }
            if let Some(target) = positional.first()
                && !is_dev_null_or_fd(target)
            {
                out.targets.push(cmd_dir.join(target));
            }
        }
        "sh" | "bash" | "zsh" | "dash" => {
            let mut i = 0usize;
            while i < args.len() {
                let Some(arg) = args[i].as_deref() else {
                    i += 1;
                    continue;
                };
                if arg == "-c"
                    || (arg.starts_with('-') && !arg.starts_with("--") && arg.ends_with('c'))
                {
                    match args.get(i + 1).and_then(|w| w.as_deref()) {
                        Some(inner) => {
                            if depth >= 8 {
                                bail!("shell command nesting exceeded maximum depth");
                            }
                            analyze_nested(inner, &cmd_dir, vars, depth + 1, out)?;
                        }
                        None => {
                            out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: format!("dynamic `{cmd} -c` script"),
                            });
                        }
                    }
                    break;
                }
                i += 1;
            }
        }
        "node" | "oxnode" | "bun" | "deno" => {
            let mut i = 0usize;
            while i < args.len() {
                let Some(arg) = args[i].as_deref() else {
                    i += 1;
                    continue;
                };
                if matches!(arg, "-e" | "--eval" | "-p" | "--print") {
                    match args.get(i + 1).and_then(|w| w.as_deref()) {
                        Some(code) => js_eval_write_analysis(code, &cmd_dir, out)?,
                        None => out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: format!("dynamic `{cmd} {arg}` script"),
                        }),
                    }
                    i += 2;
                    continue;
                }
                if let Some(code) = arg.strip_prefix("--eval=") {
                    js_eval_write_analysis(code, &cmd_dir, out)?;
                }
                i += 1;
            }
        }
        "python" | "python3" => {
            let mut i = 0usize;
            while i < args.len() {
                let Some(arg) = args[i].as_deref() else {
                    i += 1;
                    continue;
                };
                if arg == "-c" {
                    match args.get(i + 1).and_then(|w| w.as_deref()) {
                        Some(code) => python_eval_write_analysis(code, &cmd_dir, out)?,
                        None => out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: format!("dynamic `{cmd} -c` script"),
                        }),
                    }
                    break;
                }
                i += 1;
            }
        }
        _ => {}
    }
    Ok(literal_stdout)
}
