use std::{collections::HashMap, path::Path};

use anyhow::{Context, Result, anyhow};

use super::{
    ShellAnalysis, ShellProblem,
    fs_state::first_error_snippet,
    python_calls::{
        PathMethod, PyCallable, PyKwArgs, PyModule, PyVal, bind_py_target, eval_py_call,
        invalidate_py_assigned_names, join_py_envs, py_module_attr, py_module_from_name,
        py_path_method,
    },
};

fn unescape_python_string(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some('\'') => out.push('\''),
                Some('"') => out.push('"'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn decode_python_string_node(node: tree_sitter::Node<'_>, source: &str) -> Option<PyVal> {
    if node.kind() != "string" {
        return None;
    }
    let mut cursor = node.walk();
    if node
        .named_children(&mut cursor)
        .any(|child| child.kind() == "interpolation")
    {
        return None;
    }
    let raw = node.utf8_text(source.as_bytes()).ok()?;
    let prefix_len = raw
        .bytes()
        .take_while(|b| matches!(b, b'r' | b'R' | b'u' | b'U' | b'b' | b'B' | b'f' | b'F'))
        .count();
    let prefix = &raw[..prefix_len];
    let is_raw = prefix.contains(['r', 'R']);
    let is_bytes = prefix.contains(['b', 'B']);
    let trimmed = &raw[prefix_len..];
    for quote in ["\"\"\"", "'''", "\"", "'"] {
        if let Some(inner) = trimmed
            .strip_prefix(quote)
            .and_then(|s| s.strip_suffix(quote))
        {
            let value = if is_raw {
                inner.to_string()
            } else {
                unescape_python_string(inner)
            };
            return Some(if is_bytes {
                PyVal::Bytes(value)
            } else {
                PyVal::Str(value)
            });
        }
    }
    None
}

fn eval_py_expr(
    node: tree_sitter::Node<'_>,
    code: &str,
    dir: &Path,
    env: &mut HashMap<String, PyVal>,
    out: &mut ShellAnalysis,
) -> Result<PyVal> {
    match node.kind() {
        "string" => Ok(decode_python_string_node(node, code).unwrap_or(PyVal::Unknown)),
        "concatenated_string" => {
            let mut cursor = node.walk();
            let mut combined = String::new();
            let mut is_bytes = None;
            for child in node.named_children(&mut cursor) {
                match decode_python_string_node(child, code) {
                    Some(PyVal::Str(s)) if is_bytes != Some(true) => {
                        is_bytes = Some(false);
                        combined.push_str(&s);
                    }
                    Some(PyVal::Bytes(b)) if is_bytes != Some(false) => {
                        is_bytes = Some(true);
                        combined.push_str(&b);
                    }
                    _ => return Ok(PyVal::Unknown),
                }
            }
            Ok(match is_bytes {
                Some(false) => PyVal::Str(combined),
                Some(true) => PyVal::Bytes(combined),
                None => PyVal::Unknown,
            })
        }
        "identifier" => {
            let Ok(name) = node.utf8_text(code.as_bytes()) else {
                return Ok(PyVal::Unknown);
            };
            Ok(env.get(name).cloned().unwrap_or(PyVal::Unknown))
        }
        "parenthesized_expression" => match node.named_child(0) {
            Some(inner) => eval_py_expr(inner, code, dir, env, out),
            None => Ok(PyVal::Unknown),
        },
        "tuple" | "list" | "expression_list" => {
            let mut cursor = node.walk();
            let mut items = Vec::new();
            for child in node.named_children(&mut cursor) {
                items.push(eval_py_expr(child, code, dir, env, out)?);
            }
            Ok(PyVal::Tuple(items))
        }
        "named_expression" => {
            let val = match node.child_by_field_name("value") {
                Some(rhs) => eval_py_expr(rhs, code, dir, env, out)?,
                None => PyVal::Unknown,
            };
            if let Some(lhs) = node.child_by_field_name("name") {
                bind_py_target(lhs, &val, code, env);
            }
            Ok(val)
        }
        "assignment" => {
            let val = match node.child_by_field_name("right") {
                Some(rhs) => eval_py_expr(rhs, code, dir, env, out)?,
                None => PyVal::Unknown,
            };
            if let Some(lhs) = node.child_by_field_name("left") {
                bind_py_target(lhs, &val, code, env);
            }
            Ok(val)
        }
        "binary_operator" => {
            let left = match node.child_by_field_name("left") {
                Some(l) => eval_py_expr(l, code, dir, env, out)?,
                None => PyVal::Unknown,
            };
            let right = match node.child_by_field_name("right") {
                Some(r) => eval_py_expr(r, code, dir, env, out)?,
                None => PyVal::Unknown,
            };
            let op = node
                .child_by_field_name("operator")
                .and_then(|o| o.utf8_text(code.as_bytes()).ok());
            match (op, left, right) {
                (Some("+"), PyVal::Str(a), PyVal::Str(b)) => Ok(PyVal::Str(format!("{a}{b}"))),
                (Some("/"), PyVal::Path(Some(base)), PyVal::Str(seg)) => {
                    Ok(PyVal::Path(Some(base.join(seg))))
                }
                (Some("/"), PyVal::Path(Some(base)), PyVal::Path(Some(seg))) => {
                    Ok(PyVal::Path(Some(base.join(seg))))
                }
                (Some("/"), PyVal::Str(base), PyVal::Path(Some(seg))) => {
                    Ok(PyVal::Path(Some(dir.join(base).join(seg))))
                }
                (Some("/"), PyVal::Path(_), _) | (Some("/"), _, PyVal::Path(_)) => {
                    Ok(PyVal::Path(None))
                }
                _ => Ok(PyVal::Unknown),
            }
        }
        "attribute" => {
            let recv = match node.child_by_field_name("object") {
                Some(obj) => eval_py_expr(obj, code, dir, env, out)?,
                None => PyVal::Unknown,
            };
            let Some(attr) = node
                .child_by_field_name("attribute")
                .and_then(|a| a.utf8_text(code.as_bytes()).ok())
            else {
                return Ok(PyVal::Unknown);
            };
            match recv {
                PyVal::Module(m) => Ok(py_module_attr(m, attr)),
                PyVal::Path(opt) => {
                    if attr == "parent" {
                        Ok(PyVal::Path(
                            opt.and_then(|p| p.parent().map(Path::to_path_buf)),
                        ))
                    } else if let Some(method) = py_path_method(attr) {
                        Ok(PyVal::Callable(PyCallable::BoundPathMethod {
                            receiver: opt,
                            method,
                        }))
                    } else {
                        Ok(PyVal::Unknown)
                    }
                }
                PyVal::Handle { target, append } => match attr {
                    "write" | "writelines" => Ok(PyVal::Callable(PyCallable::BoundHandleWrite {
                        target,
                        append,
                        lines: attr == "writelines",
                    })),
                    _ => Ok(PyVal::Unknown),
                },
                PyVal::Str(_) | PyVal::Bytes(_) => Ok(PyVal::Callable(PyCallable::BoundStrMethod)),
                PyVal::Unknown => {
                    if let Some(method) = py_path_method(attr)
                        && !matches!(
                            method,
                            PathMethod::Open
                                | PathMethod::Joinpath
                                | PathMethod::WithName
                                | PathMethod::WithSuffix
                        )
                    {
                        Ok(PyVal::Callable(PyCallable::BoundPathMethod {
                            receiver: None,
                            method,
                        }))
                    } else if matches!(attr, "write" | "writelines") {
                        Ok(PyVal::Callable(PyCallable::BoundHandleWrite {
                            target: None,
                            append: false,
                            lines: attr == "writelines",
                        }))
                    } else {
                        Ok(PyVal::Unknown)
                    }
                }
                _ => Ok(PyVal::Unknown),
            }
        }
        "call" => {
            let callee = match node.child_by_field_name("function") {
                Some(func) => eval_py_expr(func, code, dir, env, out)?,
                None => PyVal::Unknown,
            };
            let mut pos_args = Vec::new();
            let mut kw_args = PyKwArgs::default();
            let mut has_splat = false;
            if let Some(args_node) = node.child_by_field_name("arguments") {
                let mut cursor = args_node.walk();
                for child in args_node.named_children(&mut cursor) {
                    match child.kind() {
                        "keyword_argument" => {
                            let key = child
                                .child_by_field_name("name")
                                .and_then(|k| k.utf8_text(code.as_bytes()).ok());
                            let val = match child.child_by_field_name("value") {
                                Some(v) => eval_py_expr(v, code, dir, env, out)?,
                                None => PyVal::Unknown,
                            };
                            match key {
                                Some("mode") => kw_args.mode = Some(val),
                                Some("file") => kw_args.file = Some(val),
                                Some("data") => kw_args.data = Some(val),
                                Some("target") => kw_args.target = Some(val),
                                Some("path") => kw_args.path = Some(val),
                                Some("name") => kw_args.name = Some(val),
                                Some("src") => kw_args.src = Some(val),
                                Some("dst") => kw_args.dst = Some(val),
                                _ => {}
                            }
                        }
                        "list_splat" | "dictionary_splat" => {
                            has_splat = true;
                            let mut sc = child.walk();
                            for sub in child.named_children(&mut sc) {
                                eval_py_expr(sub, code, dir, env, out)?;
                            }
                        }
                        _ => {
                            pos_args.push(eval_py_expr(child, code, dir, env, out)?);
                        }
                    }
                }
            }
            eval_py_call(callee, &pos_args, &kw_args, has_splat, dir, out)
        }
        "lambda" => {
            let before = (out.targets.len(), out.removed_paths.len(), out.staged.len());
            let mut lambda_env = env.clone();
            if let Some(params) = node.child_by_field_name("parameters") {
                bind_py_target(params, &PyVal::Unknown, code, &mut lambda_env);
            }
            if let Some(body) = node.child_by_field_name("body") {
                eval_py_expr(body, code, dir, &mut lambda_env, out)?;
            }
            if (out.targets.len(), out.removed_paths.len(), out.staged.len()) != before {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: "conditional or deferred Python filesystem mutation".into(),
                });
            }
            Ok(PyVal::Unknown)
        }
        _ => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                eval_py_expr(child, code, dir, env, out)?;
            }
            Ok(PyVal::Unknown)
        }
    }
}

fn exec_py_stmt(
    node: tree_sitter::Node<'_>,
    code: &str,
    dir: &Path,
    env: &mut HashMap<String, PyVal>,
    out: &mut ShellAnalysis,
) -> Result<()> {
    match node.kind() {
        "module" | "block" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                exec_py_stmt(child, code, dir, env, out)?;
            }
        }
        "import_statement" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "dotted_name" => {
                        if let Ok(name) = child.utf8_text(code.as_bytes())
                            && let Some(m) = py_module_from_name(name)
                        {
                            env.insert(name.to_owned(), PyVal::Module(m));
                        }
                    }
                    "aliased_import" => {
                        if let (Some(name_n), Some(alias_n)) = (
                            child.child_by_field_name("name"),
                            child.child_by_field_name("alias"),
                        ) && let (Ok(name), Ok(alias)) = (
                            name_n.utf8_text(code.as_bytes()),
                            alias_n.utf8_text(code.as_bytes()),
                        ) && let Some(m) = py_module_from_name(name)
                        {
                            env.insert(alias.to_owned(), PyVal::Module(m));
                        }
                    }
                    _ => {}
                }
            }
        }
        "import_from_statement" => {
            let module = node
                .child_by_field_name("module_name")
                .and_then(|m| m.utf8_text(code.as_bytes()).ok())
                .and_then(py_module_from_name);
            let Some(m) = module else {
                return Ok(());
            };
            let module_span = node
                .child_by_field_name("module_name")
                .map(|n| n.byte_range());
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if Some(child.byte_range()) == module_span {
                    continue;
                }
                match child.kind() {
                    "dotted_name" | "identifier" => {
                        if let Ok(name) = child.utf8_text(code.as_bytes()) {
                            let val = py_module_attr(m, name);
                            if val != PyVal::Unknown {
                                env.insert(name.to_owned(), val);
                            }
                        }
                    }
                    "aliased_import" => {
                        if let (Some(name_n), Some(alias_n)) = (
                            child.child_by_field_name("name"),
                            child.child_by_field_name("alias"),
                        ) && let (Ok(name), Ok(alias)) = (
                            name_n.utf8_text(code.as_bytes()),
                            alias_n.utf8_text(code.as_bytes()),
                        ) {
                            let val = py_module_attr(m, name);
                            if val != PyVal::Unknown {
                                env.insert(alias.to_owned(), val);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        "expression_statement" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                eval_py_expr(child, code, dir, env, out)?;
            }
        }
        "assignment" => {
            eval_py_expr(node, code, dir, env, out)?;
        }
        "augmented_assignment" => {
            let left = match node.child_by_field_name("left") {
                Some(l) => eval_py_expr(l, code, dir, env, out)?,
                None => PyVal::Unknown,
            };
            let right = match node.child_by_field_name("right") {
                Some(r) => eval_py_expr(r, code, dir, env, out)?,
                None => PyVal::Unknown,
            };
            let op = node
                .child_by_field_name("operator")
                .and_then(|o| o.utf8_text(code.as_bytes()).ok());
            let next = match (op, left, right) {
                (Some("+="), PyVal::Str(a), PyVal::Str(b)) => PyVal::Str(format!("{a}{b}")),
                (Some("/="), PyVal::Path(Some(base)), PyVal::Str(seg)) => {
                    PyVal::Path(Some(base.join(seg)))
                }
                (Some("/="), PyVal::Path(_), _) => PyVal::Path(None),
                _ => PyVal::Unknown,
            };
            if let Some(lhs) = node.child_by_field_name("left") {
                bind_py_target(lhs, &next, code, env);
            }
        }
        "with_statement" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "with_clause" => {
                        let mut wc = child.walk();
                        for item in child.named_children(&mut wc) {
                            let mut ic = item.walk();
                            for part in item.named_children(&mut ic) {
                                if part.kind() == "as_pattern" {
                                    let mut ac = part.walk();
                                    let children: Vec<_> = part.named_children(&mut ac).collect();
                                    if let [expr_n, alias_n] = children.as_slice() {
                                        let val = eval_py_expr(*expr_n, code, dir, env, out)?;
                                        bind_py_target(*alias_n, &val, code, env);
                                    }
                                } else {
                                    eval_py_expr(part, code, dir, env, out)?;
                                }
                            }
                        }
                    }
                    "block" => exec_py_stmt(child, code, dir, env, out)?,
                    _ => {}
                }
            }
        }
        "if_statement" => {
            if let Some(cond) = node.child_by_field_name("condition") {
                eval_py_expr(cond, code, dir, env, out)?;
            }
            let before = (out.targets.len(), out.removed_paths.len(), out.staged.len());
            let mut branches = Vec::new();
            let mut has_else = false;
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "block" => {
                        let mut branch_env = env.clone();
                        exec_py_stmt(child, code, dir, &mut branch_env, out)?;
                        branches.push(branch_env);
                    }
                    "elif_clause" => {
                        let mut branch_env = env.clone();
                        if let Some(cond) = child.child_by_field_name("condition") {
                            eval_py_expr(cond, code, dir, &mut branch_env, out)?;
                        }
                        if let Some(conseq) = child.child_by_field_name("consequence") {
                            exec_py_stmt(conseq, code, dir, &mut branch_env, out)?;
                        }
                        branches.push(branch_env);
                    }
                    "else_clause" => {
                        has_else = true;
                        let mut branch_env = env.clone();
                        if let Some(body) = child.child_by_field_name("body") {
                            exec_py_stmt(body, code, dir, &mut branch_env, out)?;
                        }
                        branches.push(branch_env);
                    }
                    _ => {}
                }
            }
            if !has_else {
                branches.push(env.clone());
            }
            join_py_envs(env, &branches);
            if (out.targets.len(), out.removed_paths.len(), out.staged.len()) != before {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: "conditional Python filesystem mutation".into(),
                });
            }
        }
        "for_statement" | "while_statement" | "try_statement" | "match_statement" => {
            let before = (out.targets.len(), out.removed_paths.len(), out.staged.len());
            let mut body_env = env.clone();
            invalidate_py_assigned_names(node, code, &mut body_env);
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if matches!(
                    child.kind(),
                    "block" | "except_clause" | "else_clause" | "finally_clause" | "case_clause"
                ) {
                    exec_py_stmt(child, code, dir, &mut body_env, out)?;
                } else {
                    eval_py_expr(child, code, dir, &mut body_env, out)?;
                }
            }
            invalidate_py_assigned_names(node, code, env);
            if (out.targets.len(), out.removed_paths.len(), out.staged.len()) != before {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: format!("conditional or looped Python mutation in {}", node.kind()),
                });
            }
        }
        "function_definition" | "class_definition" => {
            let before = (out.targets.len(), out.removed_paths.len(), out.staged.len());
            if let Some(name_n) = node.child_by_field_name("name") {
                bind_py_target(name_n, &PyVal::Unknown, code, env);
            }
            let mut inner_env = env.clone();
            if let Some(params) = node.child_by_field_name("parameters") {
                bind_py_target(params, &PyVal::Unknown, code, &mut inner_env);
            }
            if let Some(body) = node.child_by_field_name("body") {
                invalidate_py_assigned_names(body, code, &mut inner_env);
                exec_py_stmt(body, code, dir, &mut inner_env, out)?;
            }
            if (out.targets.len(), out.removed_paths.len(), out.staged.len()) != before {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: "deferred Python filesystem mutation".into(),
                });
            }
        }
        "except_clause" | "else_clause" | "finally_clause" | "case_clause" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "block" {
                    exec_py_stmt(child, code, dir, env, out)?;
                }
            }
        }
        _ => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                eval_py_expr(child, code, dir, env, out)?;
            }
        }
    }
    Ok(())
}

pub(super) fn python_eval_write_analysis(
    code: &str,
    dir: &Path,
    out: &mut ShellAnalysis,
) -> Result<()> {
    let mut parser = tree_sitter::Parser::new();
    let lang: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
    parser
        .set_language(&lang)
        .context("loading tree-sitter-python grammar")?;
    let tree = parser
        .parse(code, None)
        .ok_or_else(|| anyhow!("tree-sitter-python failed to parse inline python command"))?;
    let root = tree.root_node();
    if root.has_error() {
        out.problems.push(ShellProblem::ParseError {
            shell: "python",
            detail: first_error_snippet(root, code),
        });
        return Ok(());
    }
    let mut env = HashMap::from([
        ("open".to_owned(), PyVal::Callable(PyCallable::Open)),
        ("Path".to_owned(), PyVal::Callable(PyCallable::PathCtor)),
        ("PurePath".to_owned(), PyVal::Callable(PyCallable::PathCtor)),
        (
            "PosixPath".to_owned(),
            PyVal::Callable(PyCallable::PathCtor),
        ),
        ("os".to_owned(), PyVal::Module(PyModule::Os)),
        ("pathlib".to_owned(), PyVal::Module(PyModule::Pathlib)),
        ("shutil".to_owned(), PyVal::Module(PyModule::Shutil)),
        ("io".to_owned(), PyVal::Module(PyModule::Io)),
    ]);
    exec_py_stmt(root, code, dir, &mut env, out)
}
