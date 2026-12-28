use std::{
    collections::HashMap,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

use crate::repo::fs_identity::entry_identity;

use super::{
    ShellAnalysis, ShellProblem,
    bash_words::{BashHeredoc, render_heredocs, render_posix_printf, unescape_c_escapes},
    fs_state::{ExitStatus, OverwriteMode, RemovalScope},
    git_and_fs_ops::{MoveCopyOpts, push_mv_or_cp_targets},
};

pub(super) enum TransparentCommand<'a> {
    Resolved(String, &'a [Option<String>]),
    DynamicCommand,
    Empty,
}

pub(super) fn strip_transparent_command<'a>(
    words: &'a [Option<String>],
    dir: &mut PathBuf,
) -> TransparentCommand<'a> {
    let mut idx = 0usize;
    while idx < words.len() {
        let Some(word) = words[idx].as_deref() else {
            return TransparentCommand::DynamicCommand;
        };
        if word.contains('=')
            && !word.starts_with('=')
            && word.split_once('=').is_some_and(|(k, _)| {
                !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
        {
            idx += 1;
            continue;
        }
        let base = Path::new(word)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(word);
        match base {
            "env" => {
                idx += 1;
                while idx < words.len() {
                    let Some(arg) = words[idx].as_deref() else {
                        return TransparentCommand::DynamicCommand;
                    };
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if arg == "-C" || arg == "--chdir" {
                        if let Some(next_dir) = words.get(idx + 1).and_then(|w| w.as_deref()) {
                            *dir = dir.join(next_dir);
                        }
                        idx += 2;
                        continue;
                    }
                    if let Some(rest) = arg.strip_prefix("--chdir=") {
                        *dir = dir.join(rest);
                        idx += 1;
                        continue;
                    }
                    if matches!(arg, "-u" | "--unset" | "-S" | "--split-string") {
                        idx += 2;
                        continue;
                    }
                    if arg.starts_with('-') || arg.contains('=') {
                        idx += 1;
                        continue;
                    }
                    break;
                }
            }
            "command" => {
                idx += 1;
                while idx < words.len() {
                    let Some(arg) = words[idx].as_deref() else {
                        return TransparentCommand::DynamicCommand;
                    };
                    if arg == "-v" || arg == "-V" {
                        return TransparentCommand::Empty;
                    }
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if arg.starts_with('-') {
                        idx += 1;
                        continue;
                    }
                    break;
                }
            }
            "nohup" | "time" => {
                idx += 1;
                while idx < words.len() && words[idx].as_deref().is_some_and(|a| a.starts_with('-'))
                {
                    idx += 1;
                }
            }
            "nice" => {
                idx += 1;
                while idx < words.len() {
                    let Some(arg) = words[idx].as_deref() else {
                        return TransparentCommand::DynamicCommand;
                    };
                    if arg == "-n" || arg == "--adjustment" {
                        idx += 2;
                        continue;
                    }
                    if arg.starts_with('-') {
                        idx += 1;
                        continue;
                    }
                    break;
                }
            }
            "sudo" => {
                idx += 1;
                while idx < words.len() {
                    let Some(arg) = words[idx].as_deref() else {
                        return TransparentCommand::DynamicCommand;
                    };
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if matches!(arg, "-u" | "-g" | "-C" | "-h" | "-p" | "-r" | "-t" | "-T") {
                        idx += 2;
                        continue;
                    }
                    if arg.starts_with('-') {
                        idx += 1;
                        continue;
                    }
                    break;
                }
            }
            _ => return TransparentCommand::Resolved(base.to_string(), &words[idx + 1..]),
        }
    }
    TransparentCommand::Empty
}

pub(super) fn literal_stdout_of_command(
    cmd: &str,
    args: &[Option<String>],
    heredocs: &[BashHeredoc],
    vars: &HashMap<String, String>,
    piped_stdin: Option<&str>,
    dir: &Path,
    out: &mut ShellAnalysis,
) -> Result<Option<String>> {
    match cmd {
        "cat" => {
            let mut file_args = Vec::new();
            let mut end_opts = false;
            for item in args {
                match item.as_deref() {
                    Some("--") if !end_opts => end_opts = true,
                    Some("-") => {}
                    Some(flag) if !end_opts && flag.starts_with('-') => {}
                    Some(path) => file_args.push(path),
                    None => return Ok(None),
                }
            }
            if !file_args.is_empty() {
                let mut combined = String::new();
                for rel in file_args {
                    let abs = dir.join(rel);
                    if let Some(staged) = out.staged_content(&abs)? {
                        combined.push_str(staged);
                    } else {
                        match std::fs::read_to_string(&abs) {
                            Ok(text) => combined.push_str(&text),
                            Err(err)
                                if matches!(
                                    err.kind(),
                                    ErrorKind::NotFound | ErrorKind::InvalidData
                                ) =>
                            {
                                return Ok(None);
                            }
                            Err(err) => {
                                return Err(err).with_context(|| {
                                    format!("reading cat input {}", abs.display())
                                });
                            }
                        }
                    }
                }
                return Ok(Some(combined));
            }
            if !heredocs.is_empty() {
                return Ok(render_heredocs(heredocs, vars, out));
            }
            Ok(piped_stdin.map(str::to_string))
        }
        "echo" => {
            let mut no_newline = false;
            let mut interpret_escapes = false;
            let mut idx = 0usize;
            while idx < args.len() {
                let Some(flag) = args[idx].as_deref() else {
                    break;
                };
                if flag.len() > 1
                    && flag.starts_with('-')
                    && flag[1..].chars().all(|c| matches!(c, 'n' | 'e' | 'E'))
                {
                    for c in flag[1..].chars() {
                        match c {
                            'n' => no_newline = true,
                            'e' => interpret_escapes = true,
                            'E' => interpret_escapes = false,
                            _ => {}
                        }
                    }
                    idx += 1;
                } else {
                    break;
                }
            }
            let mut parts = Vec::new();
            for item in &args[idx..] {
                let Some(val) = item.as_deref() else {
                    return Ok(None);
                };
                parts.push(val);
            }
            let raw = parts.join(" ");
            let mut body = if interpret_escapes {
                let Some(unescaped) = unescape_c_escapes(&raw) else {
                    return Ok(None);
                };
                unescaped
            } else {
                raw
            };
            if !no_newline {
                body.push('\n');
            }
            Ok(Some(body))
        }
        "printf" => {
            let Some(fmt) = args.first().and_then(|w| w.as_deref()) else {
                return Ok(None);
            };
            Ok(render_posix_printf(fmt, &args[1..]))
        }
        _ => Ok(None),
    }
}

pub(super) fn analyze_mv_cp_install_ln(
    cmd: &str,
    args: &[Option<String>],
    cmd_dir: &Path,
    out: &mut ShellAnalysis,
) -> Result<()> {
    let mut operands = Vec::new();
    let mut target_dir: Option<String> = None;
    let mut end_opts = false;
    let mut mode = OverwriteMode::Force;
    let mut no_target_dir = false;
    let mut cp_recursive = false;
    let mut i = 0usize;
    while i < args.len() {
        let Some(arg) = args[i].as_deref() else {
            out.problems.push(ShellProblem::DynamicWriteTarget {
                detail: format!("dynamic `{cmd}` operand"),
            });
            i += 1;
            continue;
        };
        if !end_opts && arg == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if !end_opts && arg.starts_with('-') && arg != "-" {
            if cmd == "install" && (arg == "-d" || arg == "--directory") {
                return Ok(());
            }
            if arg == "-t" || arg == "--target-directory" {
                if let Some(d) = args.get(i + 1).and_then(|w| w.as_deref()) {
                    target_dir = Some(d.to_string());
                } else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: format!("dynamic `{cmd} -t` directory"),
                    });
                }
                i += 2;
                continue;
            }
            if let Some(d) = arg.strip_prefix("--target-directory=") {
                target_dir = Some(d.to_string());
                i += 1;
                continue;
            }
            if matches!(cmd, "mv" | "cp") {
                match arg {
                    "--force" => mode = OverwriteMode::Force,
                    "--no-clobber" => mode = OverwriteMode::NoClobber,
                    "--interactive" => mode = OverwriteMode::Interactive,
                    "--verbose" => {}
                    "--no-target-directory" => no_target_dir = true,
                    "--recursive" | "--archive" if cmd == "cp" => cp_recursive = true,
                    short if !short.starts_with("--") => {
                        let chars: Vec<char> = short[1..].chars().collect();
                        for (idx, flag) in chars.iter().copied().enumerate() {
                            match (cmd, flag) {
                                (_, 'f') => mode = OverwriteMode::Force,
                                (_, 'n') => mode = OverwriteMode::NoClobber,
                                (_, 'i') => mode = OverwriteMode::Interactive,
                                (_, 'v') => {}
                                (_, 'T') => no_target_dir = true,
                                (_, 't') if idx + 1 == chars.len() => {
                                    if let Some(d) = args.get(i + 1).and_then(|w| w.as_deref()) {
                                        target_dir = Some(d.to_string());
                                    } else {
                                        out.problems.push(ShellProblem::DynamicWriteTarget {
                                            detail: format!("dynamic `{cmd} -t` directory"),
                                        });
                                    }
                                    i += 1;
                                }
                                ("cp", 'r' | 'R' | 'a') => cp_recursive = true,
                                ("cp", 'p' | 'P' | 'L' | 'H') => {}
                                _ => {
                                    out.problems.push(ShellProblem::UnresolvedEffects {
                                        detail: format!("unsupported `{cmd}` option {arg}"),
                                    });
                                    return Ok(());
                                }
                            }
                        }
                    }
                    _ => {
                        out.problems.push(ShellProblem::UnresolvedEffects {
                            detail: format!("unsupported `{cmd}` option {arg}"),
                        });
                        return Ok(());
                    }
                }
                i += 1;
                continue;
            }
            if matches!(arg, "-S" | "--suffix" | "-m" | "-o" | "-g") {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        operands.push(arg.to_string());
        i += 1;
    }
    if !out.live_fs && mode == OverwriteMode::NoClobber {
        out.problems.push(ShellProblem::UnresolvedEffects {
            detail: format!("cannot verify `{cmd} -n` destination existence"),
        });
        return Ok(());
    }
    push_mv_or_cp_targets(
        cmd_dir,
        &operands,
        MoveCopyOpts {
            target_dir: target_dir.as_deref(),
            include_sources: cmd == "mv",
            stage_contents: matches!(cmd, "cp" | "mv" | "install"),
            mode,
            no_target_dir,
            allow_dir_copy: cmd != "cp" || cp_recursive,
        },
        out,
    )
}

pub(super) fn analyze_rm_mkdir_touch_truncate(
    cmd: &str,
    args: &[Option<String>],
    cmd_dir: &Path,
    out: &mut ShellAnalysis,
) -> Result<()> {
    let mut end_opts = false;
    let mut scope = RemovalScope::File;
    let mut force = false;
    let mut parents = false;
    let mut operands = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(arg) = arg.as_deref() else {
            out.problems.push(ShellProblem::DynamicWriteTarget {
                detail: format!("dynamic `{cmd}` operand"),
            });
            continue;
        };
        if !end_opts && arg == "--" {
            end_opts = true;
            continue;
        }
        if !end_opts && arg.starts_with('-') && arg != "-" {
            match cmd {
                "rm" if arg == "--recursive" => scope = RemovalScope::Recursive,
                "rm" if arg == "--force" => force = true,
                "rm" if arg == "--verbose" => {}
                "rm" if arg[1..].chars().all(|flag| "frRv".contains(flag)) => {
                    force |= arg.contains('f');
                    if arg.contains(['r', 'R']) {
                        scope = RemovalScope::Recursive;
                    }
                }
                "rm" | "unlink" => out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: format!("unsupported `{cmd}` selection option {arg}"),
                }),
                "mkdir" if arg == "-p" || arg == "--parents" => parents = true,
                "mkdir" if arg == "-m" || arg == "--mode" => {
                    args.next();
                }
                "touch" | "truncate"
                    if matches!(
                        arg,
                        "-t" | "-r" | "-d" | "-s" | "--size" | "--reference" | "--date"
                    ) =>
                {
                    args.next();
                }
                _ => {}
            }
            continue;
        }
        operands.push(cmd_dir.join(arg));
    }
    if operands.is_empty() && !force {
        out.status = ExitStatus::Failure;
    }
    if cmd == "unlink" && operands.len() != 1 {
        out.problems.push(ShellProblem::UnresolvedEffects {
            detail: "unlink requires one file".into(),
        });
    }
    for target in operands {
        out.targets.push(target.clone());
        match cmd {
            "rm" | "unlink" => {
                let id = entry_identity(&target)?;
                if out.live_fs && id.non_dir_ancestor {
                    out.status = ExitStatus::Failure;
                    continue;
                }
                if !force && out.live_fs && !out.entry_exists(&id.resolved)? {
                    out.status = ExitStatus::Failure;
                    continue;
                }
                out.stage_remove(id.resolved, scope)?;
            }
            "mkdir" => {
                let id = entry_identity(&target)?;
                if out.live_fs && id.non_dir_ancestor {
                    out.status = ExitStatus::Failure;
                    continue;
                }
                let mut created = Vec::new();
                for ancestor in id.resolved.ancestors() {
                    if out.is_directory(ancestor)? {
                        if !parents && ancestor == id.resolved {
                            out.status = ExitStatus::Failure;
                        }
                        break;
                    }
                    if (!parents && ancestor != id.resolved) || out.entry_exists(ancestor)? {
                        out.status = ExitStatus::Failure;
                        created.clear();
                        break;
                    }
                    created.push(ancestor.to_owned());
                }
                for dir_path in created {
                    let dir_id = entry_identity(&dir_path)?;
                    out.directories.insert(dir_id.key, dir_id.resolved);
                }
            }
            _ => {}
        }
    }
    Ok(())
}
