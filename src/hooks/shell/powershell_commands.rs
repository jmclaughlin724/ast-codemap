use std::{collections::HashMap, path::PathBuf};

use anyhow::{Result, bail};

use crate::hooks::is_dev_null_or_fd;

use super::{
    ShellAnalysis, ShellProblem,
    bash_words::BashRedirect,
    fs_state::{NestedShellAnalyzer, OverwriteMode, RemovalScope},
    git_and_fs_ops::{MoveCopyOpts, push_mv_or_cp_targets, stage_move},
};

pub(super) enum PsArg {
    Param(String),
    Value(Option<String>),
}

pub(super) struct PsCommandCall<'a> {
    pub(super) cmd: &'a str,
    pub(super) args: &'a [PsArg],
    pub(super) redirects: &'a [BashRedirect],
    pub(super) piped_stdin: Option<&'a str>,
    pub(super) analyze_nested: NestedShellAnalyzer,
}

pub(super) fn analyze_ps_command(
    call: &PsCommandCall<'_>,
    dir: &mut PathBuf,
    dir_stack: &mut Vec<PathBuf>,
    vars: &HashMap<String, String>,
    depth: u8,
    out: &mut ShellAnalysis,
) -> Result<Option<String>> {
    let PsCommandCall {
        cmd,
        args,
        redirects,
        piped_stdin,
        analyze_nested,
    } = *call;
    match cmd {
        "set-location" | "cd" | "sl" | "chdir" => {
            let mut i = 0usize;
            while i < args.len() {
                match &args[i] {
                    PsArg::Param(p) if matches!(p.as_str(), "-path" | "-literalpath") => {
                        if let Some(PsArg::Value(Some(dest))) = args.get(i + 1) {
                            *dir = dir.join(dest);
                            return Ok(None);
                        }
                        i += 2;
                    }
                    PsArg::Param(_) => i += 1,
                    PsArg::Value(Some(dest)) => {
                        *dir = dir.join(dest);
                        return Ok(None);
                    }
                    PsArg::Value(None) => i += 1,
                }
            }
            return Ok(None);
        }
        "push-location" | "pushd" => {
            let mut i = 0usize;
            while i < args.len() {
                match &args[i] {
                    PsArg::Param(p) if matches!(p.as_str(), "-path" | "-literalpath") => {
                        if let Some(PsArg::Value(Some(dest))) = args.get(i + 1) {
                            dir_stack.push(dir.clone());
                            *dir = dir.join(dest);
                            return Ok(None);
                        }
                        i += 2;
                    }
                    PsArg::Param(_) => i += 1,
                    PsArg::Value(Some(dest)) => {
                        dir_stack.push(dir.clone());
                        *dir = dir.join(dest);
                        return Ok(None);
                    }
                    PsArg::Value(None) => i += 1,
                }
            }
            return Ok(None);
        }
        "pop-location" | "popd" => {
            if let Some(prev) = dir_stack.pop() {
                *dir = prev;
            }
            return Ok(None);
        }
        "write-output" | "echo" | "write" => {
            let mut parts = Vec::new();
            for arg in args {
                match arg {
                    PsArg::Value(Some(v)) => parts.push(v.as_str()),
                    PsArg::Value(None) => return Ok(None),
                    PsArg::Param(_) => {}
                }
            }
            if !parts.is_empty() {
                let body = format!("{}\n", parts.join("\n"));
                for redir in redirects {
                    out.stage_write(dir.join(&redir.path), body.clone(), redir.append)?;
                }
                return Ok(Some(body));
            }
            return Ok(None);
        }
        "invoke-expression" | "iex" => {
            let mut expr_parts = Vec::new();
            for arg in args {
                match arg {
                    PsArg::Value(Some(v)) => expr_parts.push(v.as_str()),
                    PsArg::Value(None) => {
                        out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: "dynamic `Invoke-Expression` payload".to_string(),
                        });
                        return Ok(None);
                    }
                    PsArg::Param(_) => {}
                }
            }
            if !expr_parts.is_empty() {
                if depth >= 8 {
                    bail!("PowerShell command nesting exceeded maximum depth");
                }
                analyze_nested(&expr_parts.join(" "), dir, vars, depth + 1, out)?;
            }
            return Ok(None);
        }
        "pwsh" | "powershell" | "powershell.exe" => {
            let mut i = 0usize;
            while i < args.len() {
                if let PsArg::Param(p) = &args[i]
                    && matches!(p.as_str(), "-command" | "-c")
                {
                    match args.get(i + 1) {
                        Some(PsArg::Value(Some(inner))) => {
                            if depth >= 8 {
                                bail!("PowerShell command nesting exceeded maximum depth");
                            }
                            analyze_nested(inner, dir, vars, depth + 1, out)?;
                        }
                        _ => {
                            out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: format!("dynamic `{cmd} -Command` payload"),
                            });
                        }
                    }
                    break;
                }
                i += 1;
            }
            return Ok(None);
        }
        _ => {}
    }
    let is_write = matches!(
        cmd,
        "set-content"
            | "sc"
            | "add-content"
            | "ac"
            | "out-file"
            | "tee-object"
            | "tee"
            | "new-item"
            | "ni"
            | "remove-item"
            | "ri"
            | "del"
            | "rm"
            | "erase"
            | "move-item"
            | "mi"
            | "mv"
            | "move"
            | "copy-item"
            | "ci"
            | "cpi"
            | "cp"
            | "copy"
            | "rename-item"
            | "rni"
            | "ren"
            | "clear-content"
            | "clc"
            | "invoke-webrequest"
            | "iwr"
            | "curl"
            | "wget"
    );
    if !is_write
        || args
            .iter()
            .any(|arg| matches!(arg, PsArg::Param(p) if p == "-whatif"))
    {
        return Ok(None);
    }
    let mut scope = RemovalScope::File;
    for arg in args {
        if let PsArg::Param(param) = arg {
            match param.as_str() {
                "-recurse" => scope = RemovalScope::Recursive,
                "-include" | "-exclude" | "-filter" | "-confirm" | "-stream" => {
                    out.problems.push(ShellProblem::UnresolvedEffects {
                        detail: format!("cannot establish PowerShell {cmd} selection with {param}"),
                    });
                    return Ok(None);
                }
                _ => {}
            }
        }
    }
    let mut named_targets = Vec::new();
    let mut destination = None;
    let mut named_new_name: Option<String> = None;
    let mut named_value: Option<String> = None;
    let mut append_flag = matches!(cmd, "add-content" | "ac");
    let mut positional = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        match &args[i] {
            PsArg::Param(p) => {
                if p == "-append" {
                    append_flag = true;
                    i += 1;
                    continue;
                }
                if matches!(
                    p.as_str(),
                    "-path" | "-literalpath" | "-filepath" | "-destination" | "-outfile"
                ) {
                    match args.get(i + 1) {
                        Some(PsArg::Value(Some(val))) if !is_dev_null_or_fd(val) => {
                            if p == "-destination" {
                                destination = Some(val.clone());
                            } else {
                                named_targets.push(val.clone());
                            }
                        }
                        Some(PsArg::Value(None)) => {
                            out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: format!("dynamic `{cmd} {p}` destination"),
                            });
                        }
                        _ => {}
                    }
                    i += 2;
                    continue;
                }
                if p == "-newname" {
                    if let Some(PsArg::Value(Some(val))) = args.get(i + 1) {
                        named_new_name = Some(val.clone());
                    }
                    i += 2;
                    continue;
                }
                if p == "-value" || p == "-inputobject" {
                    if let Some(PsArg::Value(Some(val))) = args.get(i + 1) {
                        named_value = Some(val.clone());
                    }
                    i += 2;
                    continue;
                }
                if matches!(
                    p.as_str(),
                    "-encoding"
                        | "-itemtype"
                        | "-type"
                        | "-uri"
                        | "-method"
                        | "-headers"
                        | "-body"
                        | "-contenttype"
                ) {
                    i += 2;
                    continue;
                }
                i += 1;
            }
            PsArg::Value(Some(val)) => {
                positional.push(val.clone());
                i += 1;
            }
            PsArg::Value(None) => {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: format!("dynamic `{cmd}` operand"),
                });
                i += 1;
            }
        }
    }
    if matches!(cmd, "remove-item" | "ri" | "del" | "rm" | "erase") {
        for raw in named_targets.into_iter().chain(positional) {
            if raw.contains(['*', '?', '[']) {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "nonliteral PowerShell removal".into(),
                });
                continue;
            }
            let path = dir.join(raw);
            out.targets.push(path.clone());
            out.stage_remove(path, scope)?;
        }
        return Ok(None);
    }
    if matches!(cmd, "invoke-webrequest" | "iwr" | "curl" | "wget") {
        for raw in named_targets {
            out.targets.push(dir.join(raw));
        }
        return Ok(None);
    }
    if matches!(cmd, "rename-item" | "rni" | "ren") {
        let src = named_targets
            .first()
            .or_else(|| positional.first())
            .cloned();
        let new_name = named_new_name.or_else(|| {
            if named_targets.is_empty() {
                positional.get(1).cloned()
            } else {
                positional.first().cloned()
            }
        });
        if let Some(src_raw) = src {
            let src_path = dir.join(src_raw);
            out.targets.push(src_path.clone());
            if let (Some(parent), Some(new_n)) = (src_path.parent(), new_name) {
                let dst = parent.join(new_n);
                out.targets.push(dst.clone());
                stage_move(src_path, dst, OverwriteMode::Force, out)?;
            } else {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: "missing PowerShell rename destination".into(),
                });
            }
        }
        return Ok(None);
    }
    let moving = matches!(cmd, "move-item" | "mi" | "mv" | "move");
    if moving || matches!(cmd, "copy-item" | "ci" | "cpi" | "cp" | "copy") {
        let has_force = args
            .iter()
            .any(|arg| matches!(arg, PsArg::Param(p) if p == "-force"));
        let mode = if has_force || !out.live_fs {
            OverwriteMode::Force
        } else {
            OverwriteMode::FailUnresolvedIfExists
        };
        named_targets.extend(positional);
        named_targets.extend(destination);
        if named_targets.len() != 2 || named_targets.iter().any(|p| p.contains(['*', '?', '['])) {
            out.problems.push(ShellProblem::UnresolvedEffects {
                detail: format!("cannot establish PowerShell {cmd} operands"),
            });
        } else {
            push_mv_or_cp_targets(
                dir,
                &named_targets,
                MoveCopyOpts {
                    target_dir: None,
                    include_sources: moving,
                    stage_contents: true,
                    mode,
                    no_target_dir: false,
                    allow_dir_copy: true,
                },
                out,
            )?;
        }
        return Ok(None);
    }
    let body_value = named_value.or_else(|| piped_stdin.map(str::to_string));
    if !named_targets.is_empty() {
        for raw in &named_targets {
            out.targets.push(dir.join(raw));
        }
        if matches!(
            cmd,
            "set-content" | "sc" | "add-content" | "ac" | "out-file" | "tee-object" | "tee"
        ) && let Some(val) = body_value.or_else(|| positional.first().cloned())
        {
            for raw in &named_targets {
                out.stage_write(dir.join(raw), val.clone(), append_flag)?;
            }
            if matches!(cmd, "tee-object" | "tee") {
                return Ok(Some(val));
            }
        }
        return Ok(None);
    }
    if let Some(first_pos) = positional.first()
        && !is_dev_null_or_fd(first_pos)
    {
        out.targets.push(dir.join(first_pos));
        if matches!(
            cmd,
            "set-content" | "sc" | "add-content" | "ac" | "out-file" | "tee-object" | "tee"
        ) && let Some(val) = body_value.or_else(|| positional.get(1).cloned())
        {
            out.stage_write(dir.join(first_pos), val.clone(), append_flag)?;
            if matches!(cmd, "tee-object" | "tee") {
                return Ok(Some(val));
            }
        }
    }
    Ok(None)
}
