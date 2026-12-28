use std::{collections::HashMap, io::ErrorKind, path::Path};

use anyhow::{Context, Result};

use crate::hooks::is_dev_null_or_fd;

use super::{ShellAnalysis, ShellProblem};

#[derive(Clone)]
pub(super) struct BashRedirect {
    pub(super) path: String,
    pub(super) append: bool,
}

#[derive(Clone)]
pub(super) struct BashHeredoc {
    pub(super) body: String,
    pub(super) quoted: bool,
}

fn eval_bash_expansion(
    node: tree_sitter::Node<'_>,
    source: &str,
    vars: &HashMap<String, String>,
) -> Option<String> {
    match node.kind() {
        "simple_expansion" => {
            let name = node
                .named_child(0)
                .and_then(|c| c.utf8_text(source.as_bytes()).ok())?;
            vars.get(name).cloned()
        }
        "expansion" => {
            if node.named_child_count() != 1 {
                return None;
            }
            let child = node.named_child(0)?;
            if child.kind() != "variable_name" {
                return None;
            }
            let name = child.utf8_text(source.as_bytes()).ok()?;
            vars.get(name).cloned()
        }
        _ => None,
    }
}

fn unescape_double_quoted_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut chars = segment.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some(next @ ('"' | '\\' | '$' | '`')) => out.push(next),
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

pub(super) fn eval_bash_word(
    node: tree_sitter::Node<'_>,
    source: &str,
    vars: &HashMap<String, String>,
) -> Option<String> {
    match node.kind() {
        "command_name" => {
            let child = node.named_child(0)?;
            eval_bash_word(child, source, vars)
        }
        "word" | "number" => {
            let text = node.utf8_text(source.as_bytes()).ok()?;
            if text.contains('$')
                || text.contains('`')
                || text.contains('*')
                || text.contains('?')
                || text.contains('[')
            {
                return None;
            }
            let mut out = String::with_capacity(text.len());
            let mut chars = text.chars();
            while let Some(ch) = chars.next() {
                if ch == '\\' {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                } else {
                    out.push(ch);
                }
            }
            Some(out)
        }
        "raw_string" => {
            let text = node.utf8_text(source.as_bytes()).ok()?;
            text.strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .map(str::to_string)
        }
        "simple_expansion" | "expansion" => eval_bash_expansion(node, source, vars),
        "string" => {
            let start = node.start_byte();
            let end = node.end_byte();
            let raw = source.get(start..end)?;
            if !raw.starts_with('"') || !raw.ends_with('"') || raw.len() < 2 {
                return None;
            }
            let inner_start = start + 1;
            let inner_end = end - 1;
            let mut out = String::new();
            let mut cursor_byte = inner_start;
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                let c_start = child.start_byte();
                let c_end = child.end_byte();
                if c_start > cursor_byte {
                    out.push_str(&unescape_double_quoted_segment(
                        source.get(cursor_byte..c_start)?,
                    ));
                }
                match child.kind() {
                    "string_content" => {
                        out.push_str(&unescape_double_quoted_segment(source.get(c_start..c_end)?));
                    }
                    "simple_expansion" | "expansion" => {
                        out.push_str(&eval_bash_expansion(child, source, vars)?);
                    }
                    "command_substitution" | "arithmetic_expansion" => return None,
                    _ => return None,
                }
                cursor_byte = c_end;
            }
            if cursor_byte < inner_end {
                out.push_str(&unescape_double_quoted_segment(
                    source.get(cursor_byte..inner_end)?,
                ));
            }
            Some(out)
        }
        "concatenation" => {
            let mut out = String::new();
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                out.push_str(&eval_bash_word(child, source, vars)?);
            }
            Some(out)
        }
        _ => None,
    }
}

pub(super) enum RedirectEval {
    NotWrite,
    Resolved(BashRedirect),
    Dynamic(String),
}

pub(super) fn bash_redirect_eval(
    node: tree_sitter::Node<'_>,
    source: &str,
    vars: &HashMap<String, String>,
) -> RedirectEval {
    let mut is_write = false;
    let mut append = false;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if !child.is_named() {
            let Ok(op) = child.utf8_text(source.as_bytes()) else {
                continue;
            };
            match op {
                ">" | ">|" | "&>" | "<>" => {
                    is_write = true;
                }
                ">>" | "&>>" => {
                    is_write = true;
                    append = true;
                }
                _ => {}
            }
        }
    }
    if !is_write {
        return RedirectEval::NotWrite;
    }
    let Some(dest) = node.child_by_field_name("destination") else {
        return RedirectEval::Dynamic("missing redirect destination".to_string());
    };
    let raw_dest = dest
        .utf8_text(source.as_bytes())
        .unwrap_or("<non-utf8>")
        .trim()
        .to_string();
    let Some(path) = eval_bash_word(dest, source, vars) else {
        return RedirectEval::Dynamic(format!("redirect destination {raw_dest:?}"));
    };
    if is_dev_null_or_fd(&path) {
        RedirectEval::NotWrite
    } else {
        RedirectEval::Resolved(BashRedirect { path, append })
    }
}

pub(super) fn bash_heredoc_info(node: tree_sitter::Node<'_>, source: &str) -> Option<BashHeredoc> {
    let mut body: Option<String> = None;
    let mut quoted = false;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "heredoc_start" => {
                if let Ok(raw) = child.utf8_text(source.as_bytes())
                    && (raw.contains('\'') || raw.contains('"') || raw.contains('\\'))
                {
                    quoted = true;
                }
            }
            "heredoc_body" => {
                if let Ok(text) = child.utf8_text(source.as_bytes()) {
                    body = Some(text.to_string());
                }
            }
            _ => {}
        }
    }
    let body = body?;
    Some(BashHeredoc { body, quoted })
}

pub(super) fn eval_bash_herestring(
    node: tree_sitter::Node<'_>,
    source: &str,
    vars: &HashMap<String, String>,
) -> std::result::Result<BashHeredoc, String> {
    let mut cursor = node.walk();
    let literal = node
        .named_children(&mut cursor)
        .filter(|c| c.kind() != "file_descriptor")
        .last();
    let Some(lit) = literal else {
        return Err("missing here-string operand".to_string());
    };
    let raw = lit
        .utf8_text(source.as_bytes())
        .unwrap_or("<non-utf8>")
        .trim()
        .to_string();
    let Some(val) = eval_bash_word(lit, source, vars) else {
        return Err(format!("dynamic here-string {raw:?}"));
    };
    Ok(BashHeredoc {
        body: format!("{val}\n"),
        quoted: true,
    })
}

fn render_heredoc_body(
    h: &BashHeredoc,
    vars: &HashMap<String, String>,
) -> std::result::Result<String, String> {
    if h.quoted {
        return Ok(h.body.clone());
    }
    let bytes = h.body.as_bytes();
    let mut out = String::with_capacity(h.body.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if let Some(&next) = bytes.get(i + 1)
                && matches!(next, b'$' | b'`' | b'\\' | b'\n')
            {
                if next != b'\n' {
                    out.push(char::from(next));
                }
                i += 2;
                continue;
            }
            out.push('\\');
            i += 1;
            continue;
        }
        if bytes[i] == b'`' {
            return Err("unquoted heredoc command substitution".to_string());
        }
        if bytes[i] == b'$' {
            match bytes.get(i + 1) {
                Some(b'(') => {
                    return Err("unquoted heredoc command substitution".to_string());
                }
                Some(b'{') => {
                    let start = i + 2;
                    let mut end = start;
                    while end < bytes.len()
                        && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                    {
                        end += 1;
                    }
                    if end > start
                        && bytes.get(end) == Some(&b'}')
                        && let Some(name) = h.body.get(start..end)
                        && let Some(val) = vars.get(name)
                    {
                        out.push_str(val);
                        i = end + 1;
                        continue;
                    }
                    return Err("unresolved heredoc parameter expansion".to_string());
                }
                Some(&b) if b.is_ascii_alphabetic() || b == b'_' => {
                    let start = i + 1;
                    let mut end = start;
                    while end < bytes.len()
                        && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                    {
                        end += 1;
                    }
                    if let Some(name) = h.body.get(start..end) {
                        if let Some(val) = vars.get(name) {
                            out.push_str(val);
                            i = end;
                            continue;
                        }
                        return Err(format!("unresolved heredoc expansion ${name}"));
                    }
                }
                Some(&b)
                    if b.is_ascii_digit()
                        || matches!(b, b'@' | b'*' | b'#' | b'?' | b'-' | b'!' | b'$') =>
                {
                    return Err("unresolved heredoc special parameter expansion".to_string());
                }
                _ => {}
            }
        }
        let next = h
            .body
            .get(i..)
            .and_then(|rest| rest.chars().next())
            .map_or(1, char::len_utf8);
        if let Some(ch) = h.body.get(i..i + next) {
            out.push_str(ch);
        }
        i += next;
    }
    Ok(out)
}

pub(super) fn render_heredocs(
    heredocs: &[BashHeredoc],
    vars: &HashMap<String, String>,
    out: &mut ShellAnalysis,
) -> Option<String> {
    let mut combined = String::new();
    for h in heredocs {
        match render_heredoc_body(h, vars) {
            Ok(rendered) => combined.push_str(&rendered),
            Err(detail) => {
                out.problems
                    .push(ShellProblem::DynamicWriteTarget { detail });
                return None;
            }
        }
    }
    Some(combined)
}

pub(super) fn unescape_c_escapes(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('\'') => out.push('\''),
            Some('"') => out.push('"'),
            Some('a') => out.push('\x07'),
            Some('b') => out.push('\x08'),
            Some('f') => out.push('\x0c'),
            Some('v') => out.push('\x0b'),
            Some(_) => return None,
            None => out.push('\\'),
        }
    }
    Some(out)
}

pub(super) fn render_posix_printf(fmt: &str, args: &[Option<String>]) -> Option<String> {
    let mut resolved_args = Vec::with_capacity(args.len());
    for item in args {
        resolved_args.push(item.as_deref()?);
    }
    let mut out = String::new();
    let mut arg_idx = 0usize;
    loop {
        let start_arg = arg_idx;
        let bytes = fmt.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                let seg_end = (i + 2).min(bytes.len());
                let seg = fmt.get(i..seg_end)?;
                out.push_str(&unescape_c_escapes(seg)?);
                i = seg_end;
                continue;
            }
            if bytes[i] == b'%' {
                match bytes.get(i + 1) {
                    Some(b'%') => {
                        out.push('%');
                        i += 2;
                        continue;
                    }
                    Some(b's') => {
                        if let Some(val) = resolved_args.get(arg_idx) {
                            out.push_str(val);
                            arg_idx += 1;
                        }
                        i += 2;
                        continue;
                    }
                    _ => return None,
                }
            }
            let next = fmt
                .get(i..)
                .and_then(|rest| rest.chars().next())
                .map_or(1, char::len_utf8);
            out.push_str(fmt.get(i..i + next)?);
            i += next;
        }
        if arg_idx >= resolved_args.len() || arg_idx == start_arg {
            break;
        }
    }
    Some(out)
}

pub(super) fn unified_diff_paths(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(rest) = line
            .strip_prefix("+++ ")
            .or_else(|| line.strip_prefix("--- "))
        else {
            continue;
        };
        let path_part = rest.split('\t').next().unwrap_or(rest).trim();
        if path_part == "/dev/null" || path_part.is_empty() {
            continue;
        }
        let cleaned = path_part
            .strip_prefix("a/")
            .or_else(|| path_part.strip_prefix("b/"))
            .unwrap_or(path_part);
        if !cleaned.is_empty() {
            out.push(cleaned.to_string());
        }
    }
    out
}

pub(super) fn read_patch_file_paths(patch_path: &Path) -> Result<Vec<String>> {
    match std::fs::read_to_string(patch_path) {
        Ok(text) => Ok(unified_diff_paths(&text)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => {
            Err(err).with_context(|| format!("reading patch file {}", patch_path.display()))
        }
    }
}
