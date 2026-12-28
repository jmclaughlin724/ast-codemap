use std::path::Path;

use anyhow::Result;
use oxc::{
    allocator::Allocator,
    ast::{
        AstKind,
        ast::{Argument, Expression},
    },
    parser::Parser,
    semantic::SemanticBuilder,
    span::SourceType,
};

use crate::hooks::is_dev_null_or_fd;

use super::{
    ShellAnalysis, ShellProblem,
    fs_state::{OverwriteMode, RemovalScope, is_checked_source_or_config},
    git_and_fs_ops::{stage_copy_source, stage_move},
};

fn oxc_string_arg(arg: &Argument<'_>) -> Option<String> {
    match arg {
        Argument::StringLiteral(lit) => lit.value.as_str().map(str::to_string),
        Argument::TemplateLiteral(tpl) if tpl.expressions.is_empty() => tpl
            .quasis
            .first()
            .and_then(|q| q.value.cooked.as_ref())
            .and_then(|s| s.as_str())
            .map(str::to_string),
        _ => None,
    }
}

fn oxc_callee_name<'a>(callee: &'a Expression<'a>) -> Option<&'a str> {
    match callee {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        _ => None,
    }
}

pub(super) fn js_eval_write_analysis(
    code: &str,
    dir: &Path,
    out: &mut ShellAnalysis,
) -> Result<()> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, code, SourceType::mjs()).parse();
    if !parsed.diagnostics.is_empty() {
        let detail = parsed
            .diagnostics
            .first()
            .map_or_else(|| "syntax error".to_string(), ToString::to_string);
        out.problems.push(ShellProblem::ParseError {
            shell: "js",
            detail,
        });
        return Ok(());
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    for node in semantic.nodes().iter() {
        let AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        let Some(name) = oxc_callee_name(&call.callee) else {
            continue;
        };
        match name {
            "writeFileSync" | "writeFile" | "appendFileSync" | "appendFile" => {
                let Some(p) = call.arguments.first().and_then(oxc_string_arg) else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: format!("dynamic path in JS `{name}()`"),
                    });
                    continue;
                };
                if !is_dev_null_or_fd(&p) {
                    let target = dir.join(&p);
                    out.targets.push(target.clone());
                    if let Some(content) = call.arguments.get(1).and_then(oxc_string_arg) {
                        let append = matches!(name, "appendFileSync" | "appendFile");
                        out.stage_write(target, content, append)?;
                    } else if is_checked_source_or_config(&target) {
                        out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: format!("dynamic content in JS `{name}({p:?}, ...)`"),
                        });
                    }
                }
            }
            "rmSync" | "rm" | "unlinkSync" | "unlink" | "truncateSync" | "truncate"
            | "createWriteStream" => {
                let Some(p) = call.arguments.first().and_then(oxc_string_arg) else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: format!("dynamic path in JS `{name}()`"),
                    });
                    continue;
                };
                if !is_dev_null_or_fd(&p) {
                    let target = dir.join(&p);
                    out.targets.push(target.clone());
                    if matches!(name, "rmSync" | "rm" | "unlinkSync" | "unlink") {
                        out.stage_remove(target, RemovalScope::File)?;
                    } else if name == "createWriteStream" && is_checked_source_or_config(&target) {
                        out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: format!("opaque stream write in JS `createWriteStream({p:?})`"),
                        });
                    }
                }
            }
            "renameSync" | "rename" => {
                let first = call.arguments.first().and_then(oxc_string_arg);
                let second = call.arguments.get(1).and_then(oxc_string_arg);
                if first.is_none() || second.is_none() {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: format!("dynamic path in JS `{name}()`"),
                    });
                }
                if let Some(p) = first.as_deref()
                    && !is_dev_null_or_fd(p)
                {
                    let src = dir.join(p);
                    out.targets.push(src.clone());
                    if let Some(dst_raw) = second.as_deref()
                        && !is_dev_null_or_fd(dst_raw)
                    {
                        let dst = dir.join(dst_raw);
                        out.targets.push(dst.clone());
                        stage_move(src, dst, OverwriteMode::Force, out)?;
                    } else {
                        out.stage_remove(src, RemovalScope::File)?;
                    }
                }
            }
            "copyFileSync" | "copyFile" => {
                let src = call.arguments.first().and_then(oxc_string_arg);
                let dst_opt = call.arguments.get(1).and_then(oxc_string_arg);
                if src.is_none() || dst_opt.is_none() {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: format!("dynamic path in JS `{name}()`"),
                    });
                }
                if let Some(dst_raw) = dst_opt
                    && !is_dev_null_or_fd(&dst_raw)
                {
                    let dst = dir.join(dst_raw);
                    out.targets.push(dst.clone());
                    if let Some(src_raw) = src.as_deref() {
                        stage_copy_source(&dir.join(src_raw), dst, OverwriteMode::Force, out)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}
