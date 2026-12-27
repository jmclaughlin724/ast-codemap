use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use oxc::{
    allocator::Allocator,
    ast::{
        AstKind,
        ast::{Argument, Expression},
    },
    semantic::SemanticBuilder,
    span::SourceType,
};

use crate::repo::Lang;

use super::{dedup_paths, is_config_file, is_dev_null_or_fd, read_existing_for_append};

fn is_checked_source_or_config(path: &Path) -> bool {
    Lang::from_path(path).is_some() || is_config_file(path)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellProblem {
    ParseError { shell: &'static str, detail: String },
    DynamicWriteTarget { detail: String },
    UnresolvedEffects { detail: String },
}

impl std::fmt::Display for ShellProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShellProblem::ParseError { shell, detail } => {
                write!(
                    f,
                    "{shell} command has a syntax error and cannot be statically verified: {detail}"
                )
            }
            ShellProblem::UnresolvedEffects { detail } => {
                write!(f, "cannot verify shell effects: {detail}")
            }
            ShellProblem::DynamicWriteTarget { detail } => {
                write!(
                    f,
                    "shell command uses a runtime-resolved target or command ({detail}); pass a literal path or command instead"
                )
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RemovalScope {
    File,
    Recursive,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum ExitStatus {
    Success,
    Failure,
    Mutation,
    #[default]
    Unknown,
}

#[derive(Default)]
pub struct ShellAnalysis {
    pub read_only: bool,
    pub targets: Vec<PathBuf>,
    pub removed_paths: Vec<PathBuf>,
    pub proposed_contents: Vec<(PathBuf, String)>,
    pub problems: Vec<ShellProblem>,
    staged: HashMap<PathBuf, String>,
    staged_order: Vec<PathBuf>,
    directories: BTreeSet<PathBuf>,
    concealed: HashMap<PathBuf, PathBuf>,
    untracked: HashSet<PathBuf>,
    uncertain_index: bool,
    unresolved_cd: Option<usize>,
    status: ExitStatus,
}

impl ShellAnalysis {
    fn is_directory(&self, path: &Path) -> Result<bool> {
        if self.directories.contains(path) {
            return Ok(true);
        }
        if self.staged.contains_key(path) || self.was_removed(path) {
            return Ok(false);
        }
        match std::fs::symlink_metadata(path) {
            Ok(meta) => Ok(meta.is_dir()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e).with_context(|| format!("checking {}", path.display())),
        }
    }

    fn stage_remove(&mut self, path: PathBuf, scope: RemovalScope) -> Result<()> {
        let path = crate::repo::entry_path(&path)?;
        if scope == RemovalScope::File && self.is_directory(&path)? {
            self.problems.push(ShellProblem::UnresolvedEffects {
                detail: format!(
                    "file-only operation cannot remove directory {}",
                    path.display()
                ),
            });
            return Ok(());
        }
        self.directories.retain(|entry| !entry.starts_with(&path));
        self.concealed.retain(|entry, _| !entry.starts_with(&path));
        self.staged.retain(|staged, _| !staged.starts_with(&path));
        self.removed_paths.push(path);
        Ok(())
    }

    fn was_removed(&self, path: &Path) -> bool {
        self.removed_paths
            .iter()
            .any(|target| path.starts_with(target))
    }

    fn stage_write(&mut self, path: PathBuf, content: String, append: bool) -> Result<()> {
        let path = crate::repo::entry_path(&path)?;
        let proposed = if append {
            let existing = match self.staged.get(&path) {
                Some(prev) => prev.clone(),
                None if self.was_removed(&path) => String::new(),
                None => read_existing_for_append(&path)?,
            };
            format!("{existing}{content}")
        } else {
            content
        };
        if !self.staged.contains_key(&path) {
            self.staged_order.push(path.clone());
        }
        self.concealed.remove(&path);
        self.staged.insert(path, proposed);
        Ok(())
    }

    fn check_concealed(&self) -> Result<()> {
        use crate::{inventory::selection::Selection, repo::Repo};
        let roots: BTreeSet<_> = self.concealed.values().collect();
        for root in roots {
            let repo =
                Repo::discover_readonly(root)?.context("missing directory move configuration")?;
            let mut selection = Selection::new(&repo)?;
            let relative = |path: &PathBuf| {
                path.strip_prefix(root)
                    .ok()
                    .and_then(crate::repo::rel_string)
            };
            let removed: Vec<_> = self.removed_paths.iter().filter_map(relative).collect();
            let writes: Vec<_> = self
                .staged
                .iter()
                .filter_map(|(path, text)| Some((relative(path)?, text.as_bytes())))
                .collect();
            selection.apply_rules(
                removed.iter().map(String::as_str),
                writes.iter().map(|(rel, bytes)| (rel.as_str(), *bytes)),
            )?;
            for (path, origin) in &self.concealed {
                if origin == root
                    && selection
                        .includes(&relative(path).context("redirected move destination")?)?
                {
                    bail!("move would expose an excluded source at {}", path.display());
                }
            }
        }
        Ok(())
    }

    fn check_directory_effects(&mut self) {
        if self
            .unresolved_cd
            .is_some_and(|before| self.targets.len() > before)
        {
            self.problems.push(ShellProblem::UnresolvedEffects {
                detail: "write follows an unresolved working directory change".into(),
            });
        }
    }

    fn finalize(&mut self) {
        self.check_directory_effects();
        if let Err(error) = self.check_concealed() {
            self.problems.push(ShellProblem::UnresolvedEffects {
                detail: format!("{error:#}"),
            });
        }
        self.targets = dedup_paths(std::mem::take(&mut self.targets));
        self.removed_paths = dedup_paths(std::mem::take(&mut self.removed_paths));
        let mut out = Vec::with_capacity(self.staged_order.len());
        for path in std::mem::take(&mut self.staged_order) {
            if let Some(content) = self.staged.remove(&path) {
                out.push((path, content));
            }
        }
        self.proposed_contents = out;
    }
}

#[derive(Clone)]
struct BashRedirect {
    path: String,
    append: bool,
}

#[derive(Clone)]
struct BashHeredoc {
    body: String,
    quoted: bool,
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

fn eval_bash_word(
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

enum RedirectEval {
    NotWrite,
    Resolved(BashRedirect),
    Dynamic(String),
}

fn bash_redirect_eval(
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

fn bash_heredoc_info(node: tree_sitter::Node<'_>, source: &str) -> Option<BashHeredoc> {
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

fn eval_bash_herestring(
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

fn render_heredocs(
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

fn unescape_c_escapes(raw: &str) -> Option<String> {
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

fn render_posix_printf(fmt: &str, args: &[Option<String>]) -> Option<String> {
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

fn unified_diff_paths(text: &str) -> Vec<String> {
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

fn read_patch_file_paths(patch_path: &Path) -> Result<Vec<String>> {
    match std::fs::read_to_string(patch_path) {
        Ok(text) => Ok(unified_diff_paths(&text)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => {
            Err(err).with_context(|| format!("reading patch file {}", patch_path.display()))
        }
    }
}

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

fn js_eval_write_analysis(code: &str, dir: &Path, out: &mut ShellAnalysis) -> Result<()> {
    let allocator = Allocator::default();
    let parsed = oxc::parser::Parser::new(&allocator, code, SourceType::mjs()).parse();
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
                        stage_move(src, dst, out)?;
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
                        stage_copy_source(&dir.join(src_raw), dst, out)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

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

fn python_string_literal(node: tree_sitter::Node<'_>, source: &str) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    let raw = node.utf8_text(source.as_bytes()).ok()?;
    let prefix_len = raw
        .bytes()
        .take_while(|b| matches!(b, b'r' | b'R' | b'u' | b'U' | b'b' | b'B'))
        .count();
    let is_raw = raw[..prefix_len].contains(['r', 'R']);
    let trimmed = &raw[prefix_len..];
    for quote in ["\"\"\"", "'''", "\"", "'"] {
        if let Some(inner) = trimmed
            .strip_prefix(quote)
            .and_then(|s| s.strip_suffix(quote))
        {
            return Some(if is_raw {
                inner.to_string()
            } else {
                unescape_python_string(inner)
            });
        }
    }
    None
}

fn python_open_write_target(
    call_node: tree_sitter::Node<'_>,
    code: &str,
    dir: &Path,
) -> Option<(Option<PathBuf>, bool)> {
    if call_node.kind() != "call" {
        return None;
    }
    let func = call_node.child_by_field_name("function")?;
    let func_text = func.utf8_text(code.as_bytes()).ok()?;
    if func_text != "open" {
        return None;
    }
    let args_node = call_node.child_by_field_name("arguments")?;
    let mut pos_args = Vec::new();
    let mut kw_mode: Option<String> = None;
    let mut cursor = args_node.walk();
    for child in args_node.named_children(&mut cursor) {
        if child.kind() == "keyword_argument" {
            if let (Some(k), Some(v)) = (
                child.child_by_field_name("name"),
                child.child_by_field_name("value"),
            ) && k.utf8_text(code.as_bytes()).ok() == Some("mode")
            {
                kw_mode = python_string_literal(v, code);
            }
        } else {
            pos_args.push(child);
        }
    }
    let mode = pos_args
        .get(1)
        .and_then(|n| python_string_literal(*n, code))
        .or(kw_mode)?;
    if !mode.chars().any(|c| matches!(c, 'w' | 'a' | 'x' | '+')) {
        return None;
    }
    let target = pos_args
        .first()
        .and_then(|n| python_string_literal(*n, code))
        .filter(|p| !is_dev_null_or_fd(p))
        .map(|p| dir.join(p));
    Some((target, mode.contains('a')))
}

fn python_eval_write_analysis(code: &str, dir: &Path, out: &mut ShellAnalysis) -> Result<()> {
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
    let mut handle_vars: HashMap<String, (PathBuf, bool)> = HashMap::new();
    let mut path_vars = HashMap::new();
    let is_path = |obj: tree_sitter::Node<'_>| {
        obj.kind() == "call"
            && obj
                .child_by_field_name("function")
                .and_then(|f| f.utf8_text(code.as_bytes()).ok())
                .is_some_and(|f| f == "Path" || f.ends_with(".Path"))
    };
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "as_pattern" {
            let mut cursor = node.walk();
            let children: Vec<tree_sitter::Node<'_>> = node.named_children(&mut cursor).collect();
            if let [call_n, alias_n] = children.as_slice()
                && let Some((target_opt, append)) = python_open_write_target(*call_n, code, dir)
            {
                let alias_name = alias_n
                    .named_child(0)
                    .unwrap_or(*alias_n)
                    .utf8_text(code.as_bytes())
                    .ok()
                    .map(str::trim);
                if let (Some(target), Some(var_name)) = (target_opt, alias_name)
                    && !var_name.is_empty()
                {
                    handle_vars.insert(var_name.to_string(), (target, append));
                }
            }
        } else if node.kind() == "assignment"
            && let (Some(lhs), Some(rhs)) = (
                node.child_by_field_name("left"),
                node.child_by_field_name("right"),
            )
            && lhs.kind() == "identifier"
            && let Ok(var_name) = lhs.utf8_text(code.as_bytes())
        {
            path_vars.remove(var_name);
            handle_vars.remove(var_name);
            if is_path(rhs) {
                path_vars.insert(var_name, rhs);
            } else if let Some((Some(target), append)) = python_open_write_target(rhs, code, dir) {
                handle_vars.insert(var_name.to_string(), (target, append));
            }
        }
        if node.kind() == "call"
            && let Some(func) = node.child_by_field_name("function")
            && let Some(args_node) = node.child_by_field_name("arguments")
        {
            let mut pos_args = Vec::new();
            let mut kw_mode: Option<String> = None;
            let mut cursor = args_node.walk();
            for child in args_node.named_children(&mut cursor) {
                if child.kind() == "keyword_argument" {
                    if let (Some(k), Some(v)) = (
                        child.child_by_field_name("name"),
                        child.child_by_field_name("value"),
                    ) && k.utf8_text(code.as_bytes()).ok() == Some("mode")
                    {
                        kw_mode = python_string_literal(v, code);
                    }
                } else {
                    pos_args.push(child);
                }
            }
            let func_text = func.utf8_text(code.as_bytes()).unwrap_or_default();
            if func_text == "open" {
                let mode = pos_args
                    .get(1)
                    .and_then(|n| python_string_literal(*n, code))
                    .or(kw_mode);
                if let Some(mode_str) = mode
                    && mode_str.chars().any(|c| matches!(c, 'w' | 'a' | 'x' | '+'))
                {
                    let Some(p) = pos_args
                        .first()
                        .and_then(|n| python_string_literal(*n, code))
                    else {
                        out.problems.push(ShellProblem::DynamicWriteTarget {
                            detail: "dynamic path in Python `open()`".to_string(),
                        });
                        continue;
                    };
                    if !is_dev_null_or_fd(&p) {
                        let target = dir.join(&p);
                        out.targets.push(target.clone());
                        if let Some(parent) = node.parent()
                            && parent.kind() == "attribute"
                            && parent
                                .child_by_field_name("attribute")
                                .and_then(|a| a.utf8_text(code.as_bytes()).ok())
                                == Some("write")
                            && let Some(outer_call) = parent.parent()
                            && outer_call.kind() == "call"
                            && let Some(write_args) = outer_call.child_by_field_name("arguments")
                            && let Some(first_w) = write_args.named_child(0)
                        {
                            if let Some(body) = python_string_literal(first_w, code) {
                                out.stage_write(target, body, mode_str.contains('a'))?;
                            } else if is_checked_source_or_config(&target) {
                                out.problems.push(ShellProblem::DynamicWriteTarget {
                                    detail: format!(
                                        "dynamic content in Python `open({p:?}).write(...)`"
                                    ),
                                });
                            }
                        }
                    }
                }
            } else if func.kind() == "attribute"
                && let Some(attr) = func.child_by_field_name("attribute")
                && let Ok(attr_name) = attr.utf8_text(code.as_bytes())
            {
                let receiver = func.child_by_field_name("object").and_then(|obj| {
                    if is_path(obj) {
                        Some(obj)
                    } else {
                        path_vars.get(obj.utf8_text(code.as_bytes()).ok()?).copied()
                    }
                });
                let path_operand = receiver
                    .and_then(|obj| obj.child_by_field_name("arguments"))
                    .filter(|args| args.named_child_count() == 1)
                    .and_then(|args| args.named_child(0));
                match attr_name {
                    "write" | "writelines" => {
                        if let Some(obj) = func.child_by_field_name("object")
                            && obj.kind() == "identifier"
                            && let Ok(var_name) = obj.utf8_text(code.as_bytes())
                            && let Some((target, append)) = handle_vars.get(var_name).cloned()
                        {
                            out.targets.push(target.clone());
                            if attr_name == "write"
                                && let Some(body) = pos_args
                                    .first()
                                    .and_then(|n| python_string_literal(*n, code))
                            {
                                out.stage_write(target, body, append)?;
                            } else if is_checked_source_or_config(&target) {
                                out.problems.push(ShellProblem::DynamicWriteTarget {
                                    detail: format!(
                                        "dynamic content in Python `{var_name}.{attr_name}(...)`"
                                    ),
                                });
                            }
                        }
                    }
                    "write_text" | "write_bytes" | "unlink" | "touch" if receiver.is_some() => {
                        let Some(p) = path_operand.and_then(|arg| python_string_literal(arg, code))
                        else {
                            out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: format!("dynamic path in Python `Path().{attr_name}()`"),
                            });
                            continue;
                        };
                        if !is_dev_null_or_fd(&p) {
                            let target = dir.join(&p);
                            out.targets.push(target.clone());
                            if attr_name == "unlink" {
                                out.stage_remove(target, RemovalScope::File)?;
                            } else if matches!(attr_name, "write_text" | "write_bytes") {
                                if let Some(body) = pos_args
                                    .first()
                                    .and_then(|n| python_string_literal(*n, code))
                                {
                                    out.stage_write(target, body, false)?;
                                } else if is_checked_source_or_config(&target) {
                                    out.problems.push(ShellProblem::DynamicWriteTarget {
                                            detail: format!(
                                                "dynamic content in Python `Path({p:?}).{attr_name}(...)`"
                                            ),
                                        });
                                }
                            }
                        }
                    }
                    "remove" | "unlink" => {
                        if matches!(func_text, "os.remove" | "os.unlink") {
                            let Some(p) = pos_args
                                .first()
                                .and_then(|n| python_string_literal(*n, code))
                            else {
                                out.problems.push(ShellProblem::DynamicWriteTarget {
                                    detail: "dynamic path in Python `os.remove()`".to_string(),
                                });
                                continue;
                            };
                            if !is_dev_null_or_fd(&p) {
                                let target = dir.join(p);
                                out.targets.push(target.clone());
                                out.stage_remove(target, RemovalScope::File)?;
                            }
                        }
                    }
                    "rename" | "replace" | "move" => {
                        if receiver.is_some()
                            || matches!(func_text, "os.rename" | "os.replace" | "shutil.move")
                        {
                            let (from, to) = if receiver.is_some() {
                                (path_operand, pos_args.first().copied())
                            } else {
                                (pos_args.first().copied(), pos_args.get(1).copied())
                            };
                            let literal = |node| {
                                python_string_literal(node, code).filter(|p| !is_dev_null_or_fd(p))
                            };
                            let (Some(src), Some(dst)) =
                                (from.and_then(literal), to.and_then(literal))
                            else {
                                out.problems.push(ShellProblem::DynamicWriteTarget {
                                    detail: format!("unresolved Python {attr_name} operand"),
                                });
                                continue;
                            };
                            if func_text == "shutil.move" || attr_name == "move" {
                                push_mv_or_cp_targets(dir, &[src, dst], None, true, true, out)?;
                            } else {
                                let src = dir.join(src);
                                let dst = dir.join(dst);
                                out.targets.extend([src.clone(), dst.clone()]);
                                stage_move(src, dst, out)?;
                            }
                        }
                    }
                    "copy" | "copy2" | "copyfile" => {
                        let src = pos_args
                            .first()
                            .and_then(|n| python_string_literal(*n, code));
                        if let Some(p) = pos_args
                            .get(1)
                            .and_then(|n| python_string_literal(*n, code))
                            && !is_dev_null_or_fd(&p)
                        {
                            let dst = dir.join(p);
                            out.targets.push(dst.clone());
                            if let Some(src_raw) = src {
                                stage_copy_source(&dir.join(src_raw), dst, out)?;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut cursor = node.walk();
        let children: Vec<tree_sitter::Node<'_>> = node.named_children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    Ok(())
}

fn tracked_removals(dir: &Path, operands: &[String], recursive: bool) -> Result<Vec<PathBuf>> {
    use gix::index::entry::{Flags, Mode, Stage};
    let git = gix::discover(dir)?;
    let root = dunce::canonicalize(git.workdir().context("Git removal needs a work tree")?)?;
    let index = git.index()?;
    let mut files = Vec::new();
    for operand in operands {
        let path = dir.join(operand);
        let parent = path.parent().context("missing removal parent")?;
        let target =
            dunce::canonicalize(parent)?.join(path.file_name().context("invalid removal path")?);
        let rel = target
            .strip_prefix(&root)?
            .to_str()
            .context("non-UTF-8 Git path")?;
        let entries = if let Some(range) = index.entry_range(rel.as_bytes().into()) {
            &index.entries()[range]
        } else if recursive {
            index
                .prefixed_entries(format!("{rel}/").as_bytes().into())
                .context("unmatched Git directory")?
        } else {
            bail!("not a tracked file: {rel}");
        };
        for entry in entries {
            if entry.stage() != Stage::Unconflicted
                || entry.mode.is_sparse()
                || entry.mode == Mode::COMMIT
                || entry.flags.contains(Flags::SKIP_WORKTREE)
            {
                bail!("ambiguous, sparse or nested Git entry under {rel}");
            }
            let name = std::str::from_utf8(entry.path(&index))?;
            let file = root.join(name);
            match std::fs::symlink_metadata(&file) {
                Ok(meta) if meta.is_dir() => bail!("tracked file replaced by a directory: {name}"),
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error).with_context(|| format!("inspecting {name}")),
            }
            files.push(file);
        }
    }
    Ok(files)
}

fn stage_copy_source(src: &Path, dst: PathBuf, out: &mut ShellAnalysis) -> Result<()> {
    if let Some(staged) = out.staged.get(src).cloned() {
        out.stage_write(dst, staged, false)?;
        return Ok(());
    }
    if out.was_removed(src) {
        out.problems.push(ShellProblem::DynamicWriteTarget {
            detail: format!("copy or move from removed source {}", src.display()),
        });
        return Ok(());
    }
    if !src.try_exists()? {
        out.status = ExitStatus::Failure;
        return Ok(());
    }
    if let Some(parent) = src.parent()
        && let Some(repo) = crate::repo::Repo::discover_readonly(parent)?
        && let Some(rel) = repo.relative(src)?
        && !crate::inventory::selection::Selection::new(&repo)?.includes(&rel)?
    {
        out.concealed.insert(dst, repo.root);
        return Ok(());
    }
    if src.is_symlink()
        || src
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| name.starts_with(".env"))
    {
        out.problems.push(ShellProblem::UnresolvedEffects {
            detail: format!("cannot inspect copy source {}", src.display()),
        });
        return Ok(());
    }
    match std::fs::read_to_string(src) {
        Ok(content) => out.stage_write(dst, content, false),
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::NotFound | ErrorKind::InvalidData | ErrorKind::IsADirectory
            ) =>
        {
            Ok(())
        }
        Err(err) => Err(err).with_context(|| format!("reading copy source {}", src.display())),
    }
}

fn stage_directory_move(src: &Path, dst: &Path, out: &mut ShellAnalysis) -> Result<()> {
    use crate::{inventory::selection::Selection, repo::Repo};
    let parent = src.parent().context("missing directory move parent")?;
    let Some(repo) = Repo::discover_readonly(parent)? else {
        return Ok(());
    };
    let from = repo
        .relative_or_uncreated(src)?
        .context("source outside work tree")?;
    let to = repo
        .relative_or_uncreated(dst)?
        .context("destination outside work tree")?;
    if Path::new(&to).starts_with(&from)
        || (!out.was_removed(dst) && dst.try_exists()?)
        || dst.is_symlink()
        || out.directories.contains(dst)
        || out
            .staged
            .keys()
            .chain(out.concealed.keys())
            .any(|path| path.starts_with(dst))
    {
        bail!("colliding directory move from {from} to {to}");
    }
    let mut selection = Selection::new(&repo)?;
    let mut paths: BTreeSet<_> = out
        .staged
        .keys()
        .chain(out.concealed.keys())
        .filter(|path| path.starts_with(src))
        .cloned()
        .collect();
    let mut dirs = out
        .directories
        .iter()
        .filter_map(|path| path.strip_prefix(src).ok().map(|tail| dst.join(tail)))
        .collect::<BTreeSet<_>>();
    if src.try_exists()? && !out.was_removed(src) {
        let walker = ignore::WalkBuilder::new(src)
            .standard_filters(false)
            .follow_links(false)
            .build();
        for (index, entry) in walker.enumerate() {
            if index > 4096 {
                bail!("directory move exceeds the pre-edit limit of 4096 descendants");
            }
            let entry = entry?;
            let path = entry.path();
            if entry.path_is_symlink() || entry.file_name() == ".git" {
                bail!("cannot relocate a link or Git metadata: {}", path.display());
            }
            if entry.file_type().is_some_and(|kind| kind.is_dir()) {
                if !out.was_removed(path) {
                    dirs.insert(dst.join(path.strip_prefix(src)?));
                }
                continue;
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                bail!("unsupported directory entry: {}", path.display());
            }
            if !out.was_removed(path) {
                paths.insert(path.to_owned());
            }
        }
    } else if paths.is_empty() && dirs.is_empty() {
        bail!("directory move has no remaining source: {from}");
    }
    out.directories.extend(dirs);
    out.directories.insert(dst.to_owned());
    let mut budget = 16 * 1024 * 1024_u64;
    for path in paths {
        let target = dst.join(path.strip_prefix(src)?);
        if let Some(root) = out.concealed.get(&path).cloned() {
            out.concealed.insert(target, root);
            continue;
        }
        let content = match out.staged.get(&path) {
            Some(content) => content.clone(),
            None => {
                use std::io::Read;
                let source = repo.relative(&path)?.context("redirected move source")?;
                if !selection.includes(&source)? {
                    out.concealed.insert(target, repo.root.clone());
                    continue;
                }
                if path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|name| name.starts_with(".env"))
                    || !std::fs::symlink_metadata(&path)?.is_file()
                {
                    bail!("cannot inspect move source {source}");
                }
                let mut text = String::new();
                std::fs::File::open(&path)?
                    .take(budget + 1)
                    .read_to_string(&mut text)
                    .with_context(|| format!("reading {source}"))?;
                budget = budget
                    .checked_sub(u64::try_from(text.len())?)
                    .context("directory move exceeds the 16 MiB pre-edit read limit")?;
                text
            }
        };
        out.stage_write(target, content, false)?;
    }
    Ok(())
}

fn stage_move(src: PathBuf, dst: PathBuf, out: &mut ShellAnalysis) -> Result<()> {
    let src = crate::repo::entry_path(&src)?;
    let dst = crate::repo::entry_path(&dst)?;
    if src == dst || src.is_symlink() || dst.is_symlink() || out.is_directory(&dst)? {
        out.problems.push(ShellProblem::UnresolvedEffects {
            detail: "ambiguous, linked or colliding move target".into(),
        });
        return Ok(());
    }
    if out.is_directory(&src)? {
        if let Err(error) = stage_directory_move(&src, &dst, out) {
            out.problems.push(ShellProblem::UnresolvedEffects {
                detail: format!("incomplete directory move: {error:#}"),
            });
            return Ok(());
        }
        return out.stage_remove(src, RemovalScope::Recursive);
    }
    if let Some(root) = out.concealed.get(&src).cloned() {
        out.concealed.insert(dst, root);
    } else {
        stage_copy_source(&src, dst, out)?;
    }
    out.stage_remove(src, RemovalScope::File)
}

fn push_mv_or_cp_targets(
    dir: &Path,
    operands: &[String],
    target_dir: Option<&str>,
    include_sources: bool,
    stage_contents: bool,
    out: &mut ShellAnalysis,
) -> Result<()> {
    let (dst_raw, sources) = match (target_dir, operands) {
        (Some(dest), [_, ..]) => (dest, operands),
        (None, [sources @ .., dest]) if !sources.is_empty() => (dest.as_str(), sources),
        _ => {
            out.status = ExitStatus::Failure;
            if include_sources {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: "move requires a source and destination".into(),
                });
            }
            return Ok(());
        }
    };
    let dst = crate::repo::entry_path(&dir.join(dst_raw))?;
    let dst_is_dir = out.is_directory(&dst)?;
    if include_sources
        && (dst.is_symlink()
            || (!dst_is_dir
                && (target_dir.is_some() || dst_raw.ends_with('/') || sources.len() > 1)))
    {
        out.problems.push(ShellProblem::UnresolvedEffects {
            detail: "move needs an unambiguous source and destination directory".into(),
        });
        return Ok(());
    }
    let dst_is_dir =
        dst_is_dir || target_dir.is_some() || dst_raw.ends_with('/') || sources.len() > 1;
    for src in sources {
        let src_path = crate::repo::entry_path(&dir.join(src))?;
        let target = if dst_is_dir {
            let Some(name) = src_path.file_name() else {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "ambiguous source basename".into(),
                });
                continue;
            };
            dst.join(name)
        } else {
            dst.clone()
        };
        if include_sources {
            out.targets.push(src_path.clone());
        }
        out.targets.push(target.clone());
        if include_sources {
            stage_move(src_path, target, out)?;
        } else if stage_contents {
            stage_copy_source(&src_path, target, out)?;
        }
    }
    Ok(())
}

enum TransparentCommand<'a> {
    Resolved(String, &'a [Option<String>]),
    DynamicCommand,
    Empty,
}

fn strip_transparent_command<'a>(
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

fn literal_stdout_of_command(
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
                    if let Some(staged) = out.staged.get(&abs) {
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

struct BashCommandOuter<'a> {
    heredocs: &'a [BashHeredoc],
    redirects: &'a [BashRedirect],
    piped_stdin: Option<&'a str>,
}

fn analyze_bash_command(
    words: &[Option<String>],
    outer: &BashCommandOuter<'_>,
    dir: &mut PathBuf,
    vars: &HashMap<String, String>,
    depth: u8,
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
                let next = crate::repo::entry_path(&dir.join(target))?;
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
            collect_shell_write_analysis(&joined_cmd, &cmd_dir, vars, depth + 1, out)?;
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
            let mut operands = Vec::new();
            let mut target_dir: Option<String> = None;
            let mut end_opts = false;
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
                if !end_opts && arg.starts_with('-') {
                    if cmd == "install" && (arg == "-d" || arg == "--directory") {
                        return Ok(None);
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
            push_mv_or_cp_targets(
                &cmd_dir,
                &operands,
                target_dir.as_deref(),
                cmd == "mv",
                matches!(cmd.as_str(), "cp" | "mv" | "install"),
                out,
            )?;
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
                    match cmd.as_str() {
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
                match cmd.as_str() {
                    "rm" | "unlink" => {
                        let path = crate::repo::entry_path(&target)?;
                        if !force
                            && !out.staged.contains_key(&path)
                            && !out.directories.contains(&path)
                            && !out.concealed.contains_key(&path)
                            && (out.was_removed(&path)
                                || (!path.is_symlink() && !path.try_exists()?))
                        {
                            out.status = ExitStatus::Failure;
                        }
                        out.stage_remove(path, scope)?;
                    }
                    "mkdir" => {
                        let path = crate::repo::entry_path(&target)?;
                        let mut created = Vec::new();
                        for ancestor in path.ancestors() {
                            if out.is_directory(ancestor)? {
                                if !parents && ancestor == path {
                                    out.status = ExitStatus::Failure;
                                }
                                break;
                            }
                            if (!parents && ancestor != path)
                                || out.staged.contains_key(ancestor)
                                || out.concealed.contains_key(ancestor)
                                || (!out.was_removed(ancestor) && ancestor.try_exists()?)
                            {
                                out.status = ExitStatus::Failure;
                                created.clear();
                                break;
                            }
                            created.push(ancestor.to_owned());
                        }
                        out.directories.extend(created);
                    }
                    _ => {}
                }
            }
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
            let mut git_dir = cmd_dir.clone();
            let mut redirected = false;
            let mut i = 0usize;
            while i < args.len() {
                let Some(arg) = args[i].as_deref() else {
                    out.problems.push(ShellProblem::DynamicWriteTarget {
                        detail: "dynamic Git subcommand".into(),
                    });
                    return Ok(None);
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
                return Ok(None);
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
                        return Ok(None);
                    }
                    let mut end_opts = false;
                    let mut recursive = false;
                    let mut cached = false;
                    let mut operands = Vec::new();
                    for arg in rest {
                        let Some(arg) = arg.as_deref() else {
                            out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: "dynamic `git rm` pathspec".into(),
                            });
                            continue;
                        };
                        if !end_opts && arg == "--" {
                            end_opts = true;
                            continue;
                        }
                        if !end_opts && arg.starts_with('-') {
                            cached |= arg == "--cached";
                            if arg == "--dry-run" || (!arg.starts_with("--") && arg.contains('n')) {
                                return Ok(None);
                            }
                            recursive |= !arg.starts_with("--") && arg.contains('r');
                            if arg.starts_with("--pathspec-") || arg == "--sparse" {
                                out.problems.push(ShellProblem::DynamicWriteTarget {
                                    detail: "external `git rm` pathspec".into(),
                                });
                            }
                            continue;
                        }
                        if arg.starts_with(':') || arg.contains(['*', '?', '[']) {
                            out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: "nonliteral `git rm` pathspec".into(),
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
                        } else {
                            push_mv_or_cp_targets(&git_dir, &operands, None, true, true, out)?;
                        }
                        out.uncertain_index = true;
                    } else if out.problems.is_empty() {
                        match tracked_removals(&git_dir, &operands, recursive) {
                            Ok(files) => {
                                let mut selected = false;
                                for path in files {
                                    if !out.untracked.insert(path.clone()) {
                                        continue;
                                    }
                                    selected = true;
                                    if !cached {
                                        out.targets.push(path.clone());
                                        out.stage_remove(path, RemovalScope::File)?;
                                    }
                                }
                                if !selected {
                                    out.problems.push(ShellProblem::UnresolvedEffects {
                                        detail: "no remaining tracked paths for git rm".into(),
                                    });
                                }
                            }
                            Err(error) => out.problems.push(ShellProblem::DynamicWriteTarget {
                                detail: format!(
                                    "cannot establish the tracked `git rm` selection: {error:#}"
                                ),
                            }),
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
                            collect_shell_write_analysis(inner, &cmd_dir, vars, depth + 1, out)?;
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
                        let mut alternate = ShellAnalysis::default();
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
        let stdout = analyze_bash_command(&words, &call_outer, dir, &local_vars, depth, out)?;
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

fn first_error_snippet(root: tree_sitter::Node<'_>, source: &str) -> String {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.is_error() || node.is_missing() {
            let text = node
                .utf8_text(source.as_bytes())
                .unwrap_or("<non-utf8>")
                .trim();
            let pos = node.start_position();
            return format!(
                "line {}, column {} ({:?})",
                pos.row + 1,
                pos.column + 1,
                text.chars().take(60).collect::<String>()
            );
        }
        let mut cursor = node.walk();
        let children: Vec<tree_sitter::Node<'_>> = node.children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            if child.has_error() || child.is_error() || child.is_missing() {
                stack.push(child);
            }
        }
    }
    "syntax error".to_string()
}

fn collect_shell_write_analysis(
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

pub fn shell_write_analysis(cwd: &str, command: &str) -> Result<ShellAnalysis> {
    let mut analysis = ShellAnalysis::default();
    let vars = HashMap::new();
    collect_shell_write_analysis(command, Path::new(cwd), &vars, 0, &mut analysis)?;
    analysis.finalize();
    Ok(analysis)
}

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

enum PsArg {
    Param(String),
    Value(Option<String>),
}

struct PsCommandCall<'a> {
    cmd: &'a str,
    args: &'a [PsArg],
    redirects: &'a [BashRedirect],
    piped_stdin: Option<&'a str>,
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
                                None,
                                method == "move",
                                true,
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

fn analyze_ps_command(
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
                collect_ps_write_analysis(&expr_parts.join(" "), dir, vars, depth + 1, out)?;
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
                            collect_ps_write_analysis(inner, dir, vars, depth + 1, out)?;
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
                stage_move(src_path, dst, out)?;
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
        named_targets.extend(positional);
        named_targets.extend(destination);
        if named_targets.len() != 2 || named_targets.iter().any(|p| p.contains(['*', '?', '['])) {
            out.problems.push(ShellProblem::UnresolvedEffects {
                detail: format!("cannot establish PowerShell {cmd} operands"),
            });
        } else {
            push_mv_or_cp_targets(dir, &named_targets, None, moving, true, out)?;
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

fn collect_ps_write_analysis(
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

pub fn powershell_write_analysis(cwd: &str, command: &str) -> Result<ShellAnalysis> {
    let mut analysis = ShellAnalysis::default();
    let vars = HashMap::new();
    collect_ps_write_analysis(command, Path::new(cwd), &vars, 0, &mut analysis)?;
    analysis.finalize();
    Ok(analysis)
}

pub fn python_write_analysis(cwd: &str, code: &str) -> Result<ShellAnalysis> {
    let mut analysis = ShellAnalysis::default();
    python_eval_write_analysis(code, Path::new(cwd), &mut analysis)?;
    analysis.finalize();
    Ok(analysis)
}
