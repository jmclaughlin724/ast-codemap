use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use anyhow::Result;

use crate::{hooks::is_dev_null_or_fd, repo::fs_identity::entry_identity};

use super::{
    ShellAnalysis, ShellProblem,
    fs_state::{OverwriteMode, RemovalScope, is_checked_source_or_config},
    git_and_fs_ops::{MoveCopyOpts, push_mv_or_cp_targets, stage_copy_source, stage_move},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PyModule {
    Os,
    Pathlib,
    Shutil,
    Io,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PathMethod {
    Unlink,
    Rmdir,
    Rename,
    Replace,
    WriteText,
    WriteBytes,
    Touch,
    Mkdir,
    Open,
    Joinpath,
    WithName,
    WithSuffix,
    Link,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum PyCallable {
    PathCtor,
    Open,
    OsRemove,
    OsRename,
    OsReplace,
    OsRmdir,
    OsMkdir,
    ShutilMove,
    ShutilRmtree,
    ShutilCopy,
    BoundPathMethod {
        receiver: Option<PathBuf>,
        method: PathMethod,
    },
    BoundHandleWrite {
        target: Option<PathBuf>,
        append: bool,
        lines: bool,
    },
    BoundStrMethod,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum PyVal {
    Str(String),
    Bytes(String),
    Path(Option<PathBuf>),
    Handle {
        target: Option<PathBuf>,
        append: bool,
    },
    Callable(PyCallable),
    Module(PyModule),
    Tuple(Vec<PyVal>),
    Unknown,
}

impl PyVal {
    fn join(&self, other: &Self) -> Self {
        if self == other {
            self.clone()
        } else {
            PyVal::Unknown
        }
    }
}

fn py_as_path(val: &PyVal, dir: &Path) -> Option<PathBuf> {
    match val {
        PyVal::Str(s) if !is_dev_null_or_fd(s) => Some(dir.join(s)),
        PyVal::Path(Some(p)) => Some(p.clone()),
        _ => None,
    }
}

fn py_is_dev_null(val: &PyVal) -> bool {
    matches!(val, PyVal::Str(s) if is_dev_null_or_fd(s))
}

pub(super) fn py_module_attr(module: PyModule, attr: &str) -> PyVal {
    match (module, attr) {
        (PyModule::Os, "remove" | "unlink") => PyVal::Callable(PyCallable::OsRemove),
        (PyModule::Os, "rename") => PyVal::Callable(PyCallable::OsRename),
        (PyModule::Os, "replace") => PyVal::Callable(PyCallable::OsReplace),
        (PyModule::Os, "rmdir" | "removedirs") => PyVal::Callable(PyCallable::OsRmdir),
        (PyModule::Os, "mkdir" | "makedirs") => PyVal::Callable(PyCallable::OsMkdir),
        (PyModule::Pathlib, "Path" | "PurePath" | "PosixPath" | "WindowsPath") => {
            PyVal::Callable(PyCallable::PathCtor)
        }
        (PyModule::Shutil, "move") => PyVal::Callable(PyCallable::ShutilMove),
        (PyModule::Shutil, "rmtree") => PyVal::Callable(PyCallable::ShutilRmtree),
        (PyModule::Shutil, "copy" | "copy2" | "copyfile" | "copytree") => {
            PyVal::Callable(PyCallable::ShutilCopy)
        }
        (PyModule::Io, "open") => PyVal::Callable(PyCallable::Open),
        _ => PyVal::Unknown,
    }
}

pub(super) fn py_path_method(attr: &str) -> Option<PathMethod> {
    Some(match attr {
        "unlink" => PathMethod::Unlink,
        "rmdir" => PathMethod::Rmdir,
        "rename" => PathMethod::Rename,
        "replace" => PathMethod::Replace,
        "write_text" => PathMethod::WriteText,
        "write_bytes" => PathMethod::WriteBytes,
        "touch" => PathMethod::Touch,
        "mkdir" => PathMethod::Mkdir,
        "open" => PathMethod::Open,
        "joinpath" => PathMethod::Joinpath,
        "with_name" => PathMethod::WithName,
        "with_suffix" => PathMethod::WithSuffix,
        "symlink_to" | "hardlink_to" => PathMethod::Link,
        _ => return None,
    })
}

pub(super) fn py_module_from_name(name: &str) -> Option<PyModule> {
    match name {
        "os" => Some(PyModule::Os),
        "pathlib" => Some(PyModule::Pathlib),
        "shutil" => Some(PyModule::Shutil),
        "io" => Some(PyModule::Io),
        _ => None,
    }
}

pub(super) fn bind_py_target(
    lhs: tree_sitter::Node<'_>,
    val: &PyVal,
    code: &str,
    env: &mut HashMap<String, PyVal>,
) {
    match lhs.kind() {
        "identifier" => {
            if let Ok(name) = lhs.utf8_text(code.as_bytes()) {
                env.insert(name.to_owned(), val.clone());
            }
        }
        "as_pattern_target" => {
            if let Some(child) = lhs.named_child(0) {
                bind_py_target(child, val, code, env);
            } else if let Ok(name) = lhs.utf8_text(code.as_bytes()) {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    env.insert(trimmed.to_owned(), val.clone());
                }
            }
        }
        "pattern_list" | "tuple_pattern" | "list_pattern" => {
            let mut cursor = lhs.walk();
            let targets: Vec<_> = lhs.named_children(&mut cursor).collect();
            if let PyVal::Tuple(items) = val
                && items.len() == targets.len()
            {
                for (target, item) in targets.into_iter().zip(items.iter()) {
                    bind_py_target(target, item, code, env);
                }
            } else {
                for target in targets {
                    bind_py_target(target, &PyVal::Unknown, code, env);
                }
            }
        }
        _ => {
            let mut cursor = lhs.walk();
            for child in lhs.named_children(&mut cursor) {
                bind_py_target(child, &PyVal::Unknown, code, env);
            }
        }
    }
}

pub(super) fn invalidate_py_assigned_names(
    node: tree_sitter::Node<'_>,
    code: &str,
    env: &mut HashMap<String, PyVal>,
) {
    let mut stack = vec![node];
    while let Some(cur) = stack.pop() {
        match cur.kind() {
            "assignment" | "augmented_assignment" => {
                if let Some(lhs) = cur.child_by_field_name("left") {
                    bind_py_target(lhs, &PyVal::Unknown, code, env);
                }
            }
            "named_expression" => {
                if let Some(lhs) = cur.child_by_field_name("name") {
                    bind_py_target(lhs, &PyVal::Unknown, code, env);
                }
            }
            "for_statement" => {
                if let Some(lhs) = cur.child_by_field_name("left") {
                    bind_py_target(lhs, &PyVal::Unknown, code, env);
                }
            }
            "as_pattern" => {
                if let Some(alias) = cur.child_by_field_name("alias") {
                    bind_py_target(alias, &PyVal::Unknown, code, env);
                }
            }
            _ => {}
        }
        let mut cursor = cur.walk();
        for child in cur.named_children(&mut cursor) {
            stack.push(child);
        }
    }
}

pub(super) fn join_py_envs(
    target: &mut HashMap<String, PyVal>,
    branches: &[HashMap<String, PyVal>],
) {
    let mut keys: HashSet<String> = target.keys().cloned().collect();
    for branch in branches {
        keys.extend(branch.keys().cloned());
    }
    for key in keys {
        let mut iter = branches
            .iter()
            .map(|b| b.get(&key).cloned().unwrap_or(PyVal::Unknown));
        if let Some(first) = iter.next() {
            let merged = iter.fold(first, |acc, item| acc.join(&item));
            target.insert(key, merged);
        }
    }
}

#[derive(Default)]
pub(super) struct PyKwArgs {
    pub(super) mode: Option<PyVal>,
    pub(super) file: Option<PyVal>,
    pub(super) data: Option<PyVal>,
    pub(super) target: Option<PyVal>,
    pub(super) path: Option<PyVal>,
    pub(super) name: Option<PyVal>,
    pub(super) src: Option<PyVal>,
    pub(super) dst: Option<PyVal>,
}

pub(super) fn eval_py_call(
    callee: PyVal,
    pos_args: &[PyVal],
    kw_args: &PyKwArgs,
    has_splat: bool,
    dir: &Path,
    out: &mut ShellAnalysis,
) -> Result<PyVal> {
    let mode_arg = |pos_index: usize| -> Option<String> {
        let val = pos_args.get(pos_index).or(kw_args.mode.as_ref());
        match val {
            Some(PyVal::Str(s)) => Some(s.clone()),
            _ => None,
        }
    };
    let mode_is_write = |mode: &str| mode.chars().any(|c| matches!(c, 'w' | 'a' | 'x' | '+'));
    match callee {
        PyVal::Callable(PyCallable::PathCtor) => {
            if has_splat {
                return Ok(PyVal::Path(None));
            }
            if pos_args.is_empty() {
                return Ok(PyVal::Path(Some(dir.to_path_buf())));
            }
            let mut acc = dir.to_path_buf();
            for (idx, arg) in pos_args.iter().enumerate() {
                match arg {
                    PyVal::Str(seg) => {
                        if idx == 0 {
                            acc = dir.join(seg);
                        } else {
                            acc = acc.join(seg);
                        }
                    }
                    PyVal::Path(Some(p)) => {
                        if idx == 0 {
                            acc = p.clone();
                        } else {
                            acc = acc.join(p);
                        }
                    }
                    _ => return Ok(PyVal::Path(None)),
                }
            }
            Ok(PyVal::Path(Some(acc)))
        }
        PyVal::Callable(PyCallable::Open) => {
            let mode = mode_arg(1);
            let unknown_mode = has_splat
                || pos_args.get(1).is_some_and(|v| !matches!(v, PyVal::Str(_)))
                || kw_args
                    .mode
                    .as_ref()
                    .is_some_and(|v| !matches!(v, PyVal::Str(_)));
            if unknown_mode {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "dynamic mode in Python `open()`".to_string(),
                });
                return Ok(PyVal::Handle {
                    target: None,
                    append: false,
                });
            }
            let Some(mode_str) = mode else {
                return Ok(PyVal::Unknown);
            };
            if !mode_is_write(&mode_str) {
                return Ok(PyVal::Unknown);
            }
            let file_val = pos_args.first().or(kw_args.file.as_ref());
            if file_val.is_some_and(py_is_dev_null) {
                return Ok(PyVal::Unknown);
            }
            let Some(target) = file_val.and_then(|v| py_as_path(v, dir)) else {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "dynamic path in Python `open()`".to_string(),
                });
                return Ok(PyVal::Handle {
                    target: None,
                    append: mode_str.contains('a'),
                });
            };
            out.targets.push(target.clone());
            Ok(PyVal::Handle {
                target: Some(target),
                append: mode_str.contains('a'),
            })
        }
        PyVal::Callable(PyCallable::BoundPathMethod { receiver, method }) => match method {
            PathMethod::Joinpath => {
                if has_splat {
                    return Ok(PyVal::Path(None));
                }
                let Some(mut acc) = receiver else {
                    return Ok(PyVal::Path(None));
                };
                for arg in pos_args {
                    match arg {
                        PyVal::Str(seg) => acc = acc.join(seg),
                        PyVal::Path(Some(p)) => acc = acc.join(p),
                        _ => return Ok(PyVal::Path(None)),
                    }
                }
                Ok(PyVal::Path(Some(acc)))
            }
            PathMethod::WithName => {
                let (Some(p), Some(PyVal::Str(name))) = (receiver, pos_args.first()) else {
                    return Ok(PyVal::Path(None));
                };
                Ok(PyVal::Path(Some(p.with_file_name(name))))
            }
            PathMethod::WithSuffix => {
                let (Some(p), Some(PyVal::Str(ext))) = (receiver, pos_args.first()) else {
                    return Ok(PyVal::Path(None));
                };
                let trimmed = ext.strip_prefix('.').unwrap_or(ext);
                Ok(PyVal::Path(Some(p.with_extension(trimmed))))
            }
            PathMethod::Open => {
                let mode = mode_arg(0);
                let unknown_mode = has_splat
                    || pos_args
                        .first()
                        .is_some_and(|v| !matches!(v, PyVal::Str(_)))
                    || kw_args
                        .mode
                        .as_ref()
                        .is_some_and(|v| !matches!(v, PyVal::Str(_)));
                if unknown_mode {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: "dynamic mode in Python `Path.open()`".to_string(),
                    });
                    return Ok(PyVal::Handle {
                        target: receiver,
                        append: false,
                    });
                }
                let Some(mode_str) = mode else {
                    return Ok(PyVal::Unknown);
                };
                if !mode_is_write(&mode_str) {
                    return Ok(PyVal::Unknown);
                }
                let Some(target) = receiver else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: "dynamic path in Python `Path().open()`".to_string(),
                    });
                    return Ok(PyVal::Handle {
                        target: None,
                        append: mode_str.contains('a'),
                    });
                };
                out.targets.push(target.clone());
                Ok(PyVal::Handle {
                    target: Some(target),
                    append: mode_str.contains('a'),
                })
            }
            PathMethod::Unlink | PathMethod::Rmdir => {
                let Some(target) = receiver else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: "dynamic path in Python `Path().unlink()`".to_string(),
                    });
                    return Ok(PyVal::Unknown);
                };
                out.targets.push(target.clone());
                out.stage_remove(target, RemovalScope::File)?;
                Ok(PyVal::Unknown)
            }
            PathMethod::Touch => {
                let Some(target) = receiver else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: "dynamic path in Python `Path().touch()`".to_string(),
                    });
                    return Ok(PyVal::Unknown);
                };
                out.targets.push(target);
                Ok(PyVal::Unknown)
            }
            PathMethod::Mkdir => {
                let Some(target) = receiver else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: "dynamic path in Python `Path().mkdir()`".to_string(),
                    });
                    return Ok(PyVal::Unknown);
                };
                let id = entry_identity(&target)?;
                out.directories.insert(id.key, id.resolved);
                Ok(PyVal::Unknown)
            }
            PathMethod::Link => {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "unsupported Python link mutation".to_string(),
                });
                Ok(PyVal::Unknown)
            }
            PathMethod::WriteText | PathMethod::WriteBytes => {
                let Some(target) = receiver else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: "dynamic path in Python `Path().write_text()`".to_string(),
                    });
                    return Ok(PyVal::Unknown);
                };
                out.targets.push(target.clone());
                let body = pos_args.first().or(kw_args.data.as_ref());
                match body {
                    Some(PyVal::Str(text) | PyVal::Bytes(text)) => {
                        out.stage_write(target, text.clone(), false)?;
                    }
                    _ if is_checked_source_or_config(&target) => {
                        out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: format!(
                                "dynamic content in Python `Path({}).write(...)`",
                                target.display()
                            ),
                        });
                    }
                    _ => {}
                }
                Ok(PyVal::Unknown)
            }
            PathMethod::Rename | PathMethod::Replace => {
                let dst_val = pos_args.first().or(kw_args.target.as_ref());
                let (Some(src), Some(dst)) = (receiver, dst_val.and_then(|v| py_as_path(v, dir)))
                else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: "unresolved Python rename/replace operand".to_string(),
                    });
                    return Ok(PyVal::Path(None));
                };
                out.targets.extend([src.clone(), dst.clone()]);
                stage_move(src, dst.clone(), OverwriteMode::Force, out)?;
                Ok(PyVal::Path(Some(dst)))
            }
        },
        PyVal::Callable(PyCallable::BoundHandleWrite {
            target,
            append,
            lines,
        }) => {
            let Some(target) = target else {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "unresolved Python file handle write".to_string(),
                });
                return Ok(PyVal::Unknown);
            };
            out.targets.push(target.clone());
            if !lines && let Some(PyVal::Str(body) | PyVal::Bytes(body)) = pos_args.first() {
                out.stage_write(target, body.clone(), append)?;
            } else if is_checked_source_or_config(&target) {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: format!("dynamic content written to {}", target.display()),
                });
            }
            Ok(PyVal::Unknown)
        }
        PyVal::Callable(PyCallable::OsRemove | PyCallable::OsRmdir) => {
            let path_val = pos_args.first().or(kw_args.path.as_ref());
            if path_val.is_some_and(py_is_dev_null) {
                return Ok(PyVal::Unknown);
            }
            let Some(target) = path_val.and_then(|v| py_as_path(v, dir)) else {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "dynamic path in Python `os.remove()`".to_string(),
                });
                return Ok(PyVal::Unknown);
            };
            out.targets.push(target.clone());
            out.stage_remove(target, RemovalScope::File)?;
            Ok(PyVal::Unknown)
        }
        PyVal::Callable(PyCallable::OsMkdir) => {
            let path_val = pos_args.first().or(kw_args.name.as_ref());
            if let Some(target) = path_val.and_then(|v| py_as_path(v, dir)) {
                let id = entry_identity(&target)?;
                out.directories.insert(id.key, id.resolved);
            }
            Ok(PyVal::Unknown)
        }
        PyVal::Callable(PyCallable::OsRename | PyCallable::OsReplace) => {
            let src_val = pos_args.first().or(kw_args.src.as_ref());
            let dst_val = pos_args.get(1).or(kw_args.dst.as_ref());
            let (Some(src), Some(dst)) = (
                src_val.and_then(|v| py_as_path(v, dir)),
                dst_val.and_then(|v| py_as_path(v, dir)),
            ) else {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "unresolved Python os.rename/replace operand".to_string(),
                });
                return Ok(PyVal::Unknown);
            };
            out.targets.extend([src.clone(), dst.clone()]);
            stage_move(src, dst, OverwriteMode::Force, out)?;
            Ok(PyVal::Unknown)
        }
        PyVal::Callable(PyCallable::ShutilMove) => {
            let src_val = pos_args.first().or(kw_args.src.as_ref());
            let dst_val = pos_args.get(1).or(kw_args.dst.as_ref());
            let (Some(src), Some(dst)) = (
                src_val.and_then(|v| py_as_path(v, dir)),
                dst_val.and_then(|v| py_as_path(v, dir)),
            ) else {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "unresolved Python shutil.move operand".to_string(),
                });
                return Ok(PyVal::Unknown);
            };
            let (Some(src_str), Some(dst_str)) = (src.to_str(), dst.to_str()) else {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "non-UTF-8 Python shutil.move operand".to_string(),
                });
                return Ok(PyVal::Unknown);
            };
            push_mv_or_cp_targets(
                dir,
                &[src_str.to_owned(), dst_str.to_owned()],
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
            Ok(PyVal::Unknown)
        }
        PyVal::Callable(PyCallable::ShutilRmtree) => {
            let path_val = pos_args.first().or(kw_args.path.as_ref());
            let Some(target) = path_val.and_then(|v| py_as_path(v, dir)) else {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "dynamic path in Python `shutil.rmtree()`".to_string(),
                });
                return Ok(PyVal::Unknown);
            };
            out.targets.push(target.clone());
            out.stage_remove(target, RemovalScope::Recursive)?;
            Ok(PyVal::Unknown)
        }
        PyVal::Callable(PyCallable::ShutilCopy) => {
            let src_val = pos_args.first().or(kw_args.src.as_ref());
            let dst_val = pos_args.get(1).or(kw_args.dst.as_ref());
            if dst_val.is_some_and(py_is_dev_null) {
                return Ok(PyVal::Unknown);
            }
            let Some(dst) = dst_val.and_then(|v| py_as_path(v, dir)) else {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "dynamic destination in Python `shutil.copy()`".to_string(),
                });
                return Ok(PyVal::Unknown);
            };
            out.targets.push(dst.clone());
            if let Some(src) = src_val.and_then(|v| py_as_path(v, dir)) {
                stage_copy_source(&src, dst, OverwriteMode::Force, out)?;
            } else if is_checked_source_or_config(&dst) {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "dynamic source in Python `shutil.copy()`".to_string(),
                });
            }
            Ok(PyVal::Unknown)
        }
        PyVal::Callable(PyCallable::BoundStrMethod) => Ok(PyVal::Unknown),
        _ => Ok(PyVal::Unknown),
    }
}
