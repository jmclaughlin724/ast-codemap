use std::path::Path;

use anyhow::Result;

use crate::repo::fs_identity::entry_identity;

use super::{
    ShellAnalysis, ShellProblem,
    bash_words::{BashHeredoc, read_patch_file_paths, unified_diff_paths},
    fs_state::{ExitStatus, OverwriteMode, RemovalScope},
    git_and_fs_ops::{GitRmSelection, MoveCopyOpts, push_mv_or_cp_targets, select_git_removals},
};

pub(super) fn analyze_git_command(
    args: &[Option<String>],
    cmd_dir: &Path,
    heredocs: &[BashHeredoc],
    piped_stdin: Option<&str>,
    out: &mut ShellAnalysis,
) -> Result<()> {
    let mut git_dir = cmd_dir.to_path_buf();
    let mut redirected = false;
    let mut i = 0usize;
    while i < args.len() {
        let Some(arg) = args[i].as_deref() else {
            out.problems.push(ShellProblem::DynamicWriteTarget {
                detail: "dynamic Git subcommand".into(),
            });
            return Ok(());
        };
        if arg == "-C" {
            if let Some(d) = args.get(i + 1).and_then(|w| w.as_deref()) {
                git_dir = git_dir.join(d);
            } else {
                redirected = true;
            }
            i += 2;
            continue;
        }
        if let Some(d) = arg.strip_prefix("-C") {
            git_dir = git_dir.join(d);
            i += 1;
            continue;
        }
        if arg.starts_with("--git-dir") || arg.starts_with("--work-tree") {
            redirected = true;
        }
        if matches!(arg, "-c" | "--git-dir" | "--work-tree") {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        break;
    }
    let Some(subcmd) = args.get(i).and_then(|w| w.as_deref()) else {
        return Ok(());
    };
    let rest = args.get(i + 1..).unwrap_or(&[]);
    if !matches!(
        subcmd,
        "rm" | "mv" | "status" | "diff" | "show" | "log" | "ls-files" | "rev-parse"
    ) {
        out.uncertain_index = true;
    }
    match subcmd {
        "rm" | "mv" => {
            if redirected {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: format!("unresolved work tree for `git {subcmd}`"),
                });
                return Ok(());
            }
            let mut end_opts = false;
            let mut recursive = false;
            let mut cached = false;
            let mut force = false;
            let mut ignore_unmatch = false;
            let mut operands = Vec::new();
            for arg in rest {
                let Some(arg) = arg.as_deref() else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: format!("dynamic `git {subcmd}` pathspec"),
                    });
                    continue;
                };
                if !end_opts && arg == "--" {
                    end_opts = true;
                    continue;
                }
                if !end_opts && arg.starts_with('-') && arg != "-" {
                    if subcmd == "rm" {
                        match arg {
                            "--cached" => cached = true,
                            "--dry-run" => return Ok(()),
                            "--force" => force = true,
                            "--quiet" => {}
                            "--ignore-unmatch" => ignore_unmatch = true,
                            opt if opt.starts_with("--pathspec-") || opt == "--sparse" => {
                                out.problems.push(ShellProblem::DynamicWriteTarget {
                                    detail: "external `git rm` pathspec".into(),
                                });
                            }
                            short if !short.starts_with("--") => {
                                for flag in short[1..].chars() {
                                    match flag {
                                        'n' => return Ok(()),
                                        'r' => recursive = true,
                                        'f' => force = true,
                                        'q' => {}
                                        _ => {
                                            out.problems.push(ShellProblem::UnresolvedEffects {
                                                detail: format!(
                                                    "unsupported `git rm` option {arg}"
                                                ),
                                            });
                                        }
                                    }
                                }
                            }
                            _ => {
                                out.problems.push(ShellProblem::UnresolvedEffects {
                                    detail: format!("unsupported `git rm` option {arg}"),
                                });
                            }
                        }
                    } else {
                        match arg {
                            "--dry-run" => return Ok(()),
                            "--force" => force = true,
                            "--verbose" => {}
                            short if !short.starts_with("--") => {
                                for flag in short[1..].chars() {
                                    match flag {
                                        'n' => return Ok(()),
                                        'f' => force = true,
                                        'v' => {}
                                        _ => {
                                            out.problems.push(ShellProblem::UnresolvedEffects {
                                                detail: format!(
                                                    "unsupported `git mv` option {arg}"
                                                ),
                                            });
                                        }
                                    }
                                }
                            }
                            _ => {
                                out.problems.push(ShellProblem::UnresolvedEffects {
                                    detail: format!("unsupported `git mv` option {arg}"),
                                });
                            }
                        }
                    }
                    continue;
                }
                if arg.starts_with(':') || arg.contains(['*', '?', '[']) {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: format!("nonliteral `git {subcmd}` pathspec"),
                    });
                    continue;
                }
                operands.push(arg.to_owned());
            }
            if out.uncertain_index {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: "Git selection depends on an earlier index change".into(),
                });
            } else if subcmd == "mv" {
                if !out.untracked.is_empty() {
                    out.problems.push(ShellProblem::UnresolvedEffects {
                        detail: "git mv after an index removal".into(),
                    });
                } else if !out.problems.is_empty() {
                    return Ok(());
                } else if !out.live_fs {
                    push_mv_or_cp_targets(
                        &git_dir,
                        &operands,
                        MoveCopyOpts {
                            target_dir: None,
                            include_sources: true,
                            stage_contents: true,
                            mode: OverwriteMode::Force,
                            no_target_dir: false,
                            allow_dir_copy: true,
                        },
                        out,
                    )?;
                } else if let [sources @ .., _dest] = operands.as_slice()
                    && !sources.is_empty()
                {
                    match select_git_removals(&git_dir, sources, true, true, true, out) {
                        Ok(GitRmSelection::Matched(_)) => {
                            let mode = if force {
                                OverwriteMode::Force
                            } else {
                                OverwriteMode::RequireAbsent
                            };
                            push_mv_or_cp_targets(
                                &git_dir,
                                &operands,
                                MoveCopyOpts {
                                    target_dir: None,
                                    include_sources: true,
                                    stage_contents: true,
                                    mode,
                                    no_target_dir: false,
                                    allow_dir_copy: true,
                                },
                                out,
                            )?;
                        }
                        Ok(
                            GitRmSelection::UnmatchedOperand | GitRmSelection::ModifiedWithoutForce,
                        ) => {
                            out.status = ExitStatus::Failure;
                        }
                        Err(error) => {
                            out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: format!(
                                    "cannot establish the tracked `git mv` selection: {error:#}"
                                ),
                            });
                        }
                    }
                } else {
                    out.status = ExitStatus::Failure;
                    out.problems.push(ShellProblem::UnresolvedEffects {
                        detail: "git mv requires a source and destination".into(),
                    });
                }
                out.uncertain_index = true;
            } else if out.problems.is_empty() {
                if ignore_unmatch {
                    if operands.is_empty() {
                        out.status = ExitStatus::Failure;
                    } else {
                        let mut matched_all = Vec::new();
                        let mut modified_blocked = false;
                        for operand in &operands {
                            match select_git_removals(
                                &git_dir,
                                std::slice::from_ref(operand),
                                recursive,
                                force,
                                cached,
                                out,
                            ) {
                                Ok(GitRmSelection::Matched(files)) => {
                                    matched_all.extend(files);
                                }
                                Ok(GitRmSelection::UnmatchedOperand) => {}
                                Ok(GitRmSelection::ModifiedWithoutForce) => {
                                    modified_blocked = true;
                                    break;
                                }
                                Err(error) => {
                                    out.problems.push(ShellProblem::DynamicWriteTarget {
                                        detail: format!(
                                            "cannot establish the tracked `git rm` selection: {error:#}"
                                        ),
                                    });
                                    modified_blocked = true;
                                    break;
                                }
                            }
                        }
                        if modified_blocked {
                            out.status = ExitStatus::Failure;
                        } else {
                            out.status = ExitStatus::Mutation;
                            for path in matched_all {
                                let id = entry_identity(&path)?;
                                out.untracked.insert(id.key.clone());
                                out.git_added.remove(&id.key);
                                if !cached {
                                    out.targets.push(id.resolved.clone());
                                    out.stage_remove(id.resolved, RemovalScope::File)?;
                                }
                            }
                        }
                    }
                } else {
                    match select_git_removals(&git_dir, &operands, recursive, force, cached, out) {
                        Ok(GitRmSelection::Matched(files)) => {
                            out.status = ExitStatus::Mutation;
                            for path in files {
                                let id = entry_identity(&path)?;
                                out.untracked.insert(id.key.clone());
                                out.git_added.remove(&id.key);
                                if !cached {
                                    out.targets.push(id.resolved.clone());
                                    out.stage_remove(id.resolved, RemovalScope::File)?;
                                }
                            }
                        }
                        Ok(
                            GitRmSelection::UnmatchedOperand | GitRmSelection::ModifiedWithoutForce,
                        ) => {
                            out.status = ExitStatus::Failure;
                        }
                        Err(error) => {
                            out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: format!(
                                    "cannot establish the tracked `git rm` selection: {error:#}"
                                ),
                            });
                        }
                    }
                }
            }
        }
        "restore" => {
            let mut end_opts = false;
            let mut j = 0usize;
            while j < rest.len() {
                let Some(arg) = rest[j].as_deref() else {
                    j += 1;
                    continue;
                };
                if !end_opts && arg == "--" {
                    end_opts = true;
                    j += 1;
                    continue;
                }
                if !end_opts && arg.starts_with('-') {
                    if matches!(arg, "-s" | "--source") {
                        j += 2;
                        continue;
                    }
                    j += 1;
                    continue;
                }
                out.targets.push(git_dir.join(arg));
                j += 1;
            }
        }
        "checkout" => {
            let mut after_sep = false;
            for arg in rest.iter().flatten() {
                if !after_sep {
                    if arg == "--" {
                        after_sep = true;
                    }
                    continue;
                }
                out.targets.push(git_dir.join(arg));
            }
        }
        "apply" => {
            for heredoc in heredocs {
                for p in unified_diff_paths(&heredoc.body) {
                    out.targets.push(git_dir.join(p));
                }
            }
            if let Some(stdin_diff) = piped_stdin {
                for p in unified_diff_paths(stdin_diff) {
                    out.targets.push(git_dir.join(p));
                }
            }
            for arg in rest.iter().flatten() {
                if !arg.starts_with('-') {
                    let patch_path = git_dir.join(arg);
                    for p in read_patch_file_paths(&patch_path)? {
                        out.targets.push(git_dir.join(p));
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}
