//! Claude Code hook handlers (`codemap hook <action>`), wired in `hooks/hooks.json`.
//!
//! Wire format per code.claude.com/docs/en/hooks: JSON on stdin with `hook_event_name`; output is
//! nothing, or exactly one JSON object on stdout with `hookSpecificOutput`. `additionalContext` is
//! capped at 10,000 characters, so every note is built to stay under it. Outside a git work tree
//! the handlers do nothing.

use std::{
    io::{Read, Write},
    path::PathBuf,
};

use anyhow::{Context, Result, bail};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::{
    graph::Graph,
    history,
    inventory::{self, Extractors, Problem},
    owners::LOCATIONS,
    project,
    render::{self, Ctx},
    repo::Repo,
    store::Store,
};

/// Claude Code's limit for `additionalContext` (hooks.md, "JSON output").
pub const CONTEXT_LIMIT: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Action {
    /// SessionStart: refresh the index and describe the repository.
    SessionStart,
    /// SessionStart (async): bring commit history up to date.
    History,
    /// PreToolUse Write|Edit: once per file per session, note dependents, tests, owners, co-changes.
    PreEdit,
    /// PostToolUse Write|Edit: re-index the file and report problems the edit introduced.
    PostEdit,
    /// FileChanged (async): re-sync after HEAD or a watched configuration file changes.
    FileChanged,
    /// SessionEnd: forget the session's PreToolUse notes.
    SessionEnd,
}

#[derive(Debug, Deserialize)]
pub struct FileToolInput {
    pub file_path: Option<PathBuf>,
}

/// The fields codemap reads from each event's input; other fields are ignored.
#[derive(Debug, Deserialize)]
#[serde(tag = "hook_event_name")]
pub enum Input {
    SessionStart {
        session_id: String,
        cwd: PathBuf,
    },
    PreToolUse {
        session_id: String,
        cwd: PathBuf,
        tool_input: FileToolInput,
    },
    PostToolUse {
        session_id: String,
        cwd: PathBuf,
        tool_input: FileToolInput,
    },
    FileChanged {
        session_id: String,
        cwd: PathBuf,
    },
    SessionEnd {
        session_id: String,
        cwd: PathBuf,
    },
}

impl Input {
    fn cwd(&self) -> &PathBuf {
        match self {
            Input::SessionStart { cwd, .. }
            | Input::PreToolUse { cwd, .. }
            | Input::PostToolUse { cwd, .. }
            | Input::FileChanged { cwd, .. }
            | Input::SessionEnd { cwd, .. } => cwd,
        }
    }

    fn event(&self) -> &'static str {
        match self {
            Input::SessionStart { .. } => "SessionStart",
            Input::PreToolUse { .. } => "PreToolUse",
            Input::PostToolUse { .. } => "PostToolUse",
            Input::FileChanged { .. } => "FileChanged",
            Input::SessionEnd { .. } => "SessionEnd",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Output {
    hook_specific_output: Specific,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Specific {
    hook_event_name: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    additional_context: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    watch_paths: Vec<String>,
}

/// Lines joined with newlines, stopping before the total would pass `limit` characters.
fn bounded(lines: impl IntoIterator<Item = String>, limit: usize) -> String {
    let mut out = String::new();
    for line in lines {
        let extra = if out.is_empty() {
            line.chars().count()
        } else {
            line.chars().count() + 1
        };
        if out.chars().count() + extra > limit {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&line);
    }
    out
}

/// Items joined with ", " until `budget` characters, with a count of the rest.
fn joined(items: &[String], budget: usize) -> String {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if !out.is_empty() && out.len() + item.len() + 2 > budget {
            return format!("{out}, and {} more", items.len() - i);
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(item);
    }
    out
}

pub fn run(action: Action, stdin: &mut impl Read, stdout: &mut impl Write) -> Result<()> {
    let mut raw = String::new();
    stdin
        .read_to_string(&mut raw)
        .context("reading hook input")?;
    let input: Input = serde_json::from_str(&raw).context("parsing hook input")?;
    let expected = match action {
        Action::SessionStart | Action::History => "SessionStart",
        Action::PreEdit => "PreToolUse",
        Action::PostEdit => "PostToolUse",
        Action::FileChanged => "FileChanged",
        Action::SessionEnd => "SessionEnd",
    };
    if input.event() != expected {
        bail!(
            "`codemap hook {action:?}` handles {expected}, got {}",
            input.event()
        );
    }
    let Some(repo) = Repo::discover(input.cwd())? else {
        return Ok(());
    };
    let mut store = Store::open(&repo.db_path)?;
    let output = match (action, &input) {
        (Action::SessionStart, _) => Some(session_start(&repo, &mut store)?),
        (Action::History, _) => {
            history::update(&repo, &mut store)?;
            None
        }
        (
            Action::PreEdit,
            Input::PreToolUse {
                session_id,
                tool_input,
                ..
            },
        ) => match &tool_input.file_path {
            Some(p) => pre_edit(&repo, &mut store, session_id, p)?,
            None => None,
        },
        (Action::PostEdit, Input::PostToolUse { tool_input, .. }) => match &tool_input.file_path {
            Some(p) => post_edit(&repo, &mut store, p)?,
            None => None,
        },
        (Action::FileChanged, _) => {
            inventory::sync(&repo, &mut store, &Extractors::new()?)?;
            history::update(&repo, &mut store)?;
            None
        }
        (Action::SessionEnd, Input::SessionEnd { session_id, .. }) => {
            store.write(|tx| {
                Ok(tx.execute("DELETE FROM hook_seen WHERE session_id = ?1", [session_id])?)
            })?;
            None
        }
        _ => None,
    };
    if let Some(o) = output {
        serde_json::to_writer(&mut *stdout, &o)?;
        stdout.flush()?;
    }
    Ok(())
}

fn session_start(repo: &Repo, store: &mut Store) -> Result<Output> {
    let report = inventory::sync(repo, store, &Extractors::new()?)?;
    let ctx = Ctx { repo, store };
    let git = project::git_state(repo)?;
    let manifests = project::manifests(repo, store)?;
    // Each line gets an equal share of the context limit: header, git, changes, hubs, counts,
    // notes, tools, and one line per manifest.
    let share = CONTEXT_LIMIT / (7 + manifests.len());
    let mut lines = vec![format!(
        "codemap indexed {} source files in {}.",
        report.files,
        repo.root.display()
    )];
    match (&git.branch, &git.head) {
        (Some(b), Some(h)) => lines.push(format!("Branch {b} at {h}.")),
        (None, Some(h)) => lines.push(format!("Detached HEAD at {h}.")),
        _ => {}
    }
    if !git.changed_files.is_empty() {
        lines.push(format!(
            "{} files have uncommitted changes: {}.",
            git.changed_files.len(),
            joined(&git.changed_files, share)
        ));
    }
    for m in manifests {
        let mut parts = vec![format!(
            "{} ({}{})",
            m.path,
            m.ecosystem,
            m.name.map(|n| format!(" {n}")).unwrap_or_default()
        )];
        if let Some(r) = m.runner {
            parts.push(format!("runner {r}"));
        }
        if !m.scripts.is_empty() {
            parts.push(format!(
                "scripts {}",
                joined(
                    &m.scripts.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
                    share
                )
            ));
        }
        lines.push(format!("Manifest {}.", parts.join(", ")));
    }
    let graph = Graph::load(store.conn())?;
    if !graph.is_empty() {
        let ranks = graph.rank(&[])?;
        let mut order: Vec<usize> = (0..graph.len())
            .filter(|&i| !graph.dependents_of(i).is_empty())
            .collect();
        order.sort_by(|a, b| ranks[*b].total_cmp(&ranks[*a]).then(a.cmp(b)));
        let hubs: Vec<String> = order
            .iter()
            .take(repo.config.session_start.hubs)
            .map(|&i| {
                format!(
                    "{} ({} importers)",
                    graph.paths[i],
                    graph.dependents_of(i).len()
                )
            })
            .collect();
        if !hubs.is_empty() {
            lines.push(format!("Most depended-on files: {}.", hubs.join(", ")));
        }
    }
    let d = render::diagnostics(&ctx, None, Some(usize::MAX))?;
    lines.push(format!(
        "Import cycles: {}. Boundary violations: {}. Unresolved relative imports: {}.",
        d.import_cycles.len(),
        d.boundary_violations.len(),
        d.unresolved_imports.len()
    ));
    for note in &d.index_notes {
        lines.push(format!("{note}."));
    }
    lines.push(
        "The codemap MCP tools (repo_map, file_context, symbol_search, impact, ownership, diagnostics, project_info) answer questions about structure, dependents, tests, owners, co-changing files, and project commands; the LSP tool answers definitions, references, and type errors.".into(),
    );
    let mut watch: Vec<String> = vec![
        repo.git_dir.join("HEAD").display().to_string(),
        repo.root.join(".codemap.toml").display().to_string(),
    ];
    for rel in LOCATIONS.iter().chain([".gitattributes"].iter()) {
        let p = repo.root.join(rel);
        if p.is_file() {
            watch.push(p.display().to_string());
        }
    }
    for m in inventory::scan(repo)?.manifests {
        watch.push(repo.root.join(&m.rel).display().to_string());
    }
    Ok(Output {
        hook_specific_output: Specific {
            hook_event_name: "SessionStart",
            additional_context: Some(bounded(lines, CONTEXT_LIMIT)),
            watch_paths: watch,
        },
    })
}

fn pre_edit(
    repo: &Repo,
    store: &mut Store,
    session_id: &str,
    file: &std::path::Path,
) -> Result<Option<Output>> {
    let Some(rel) = repo.relative(file) else {
        return Ok(None);
    };
    let indexed: bool =
        store
            .conn()
            .query_row("SELECT count(*) FROM files WHERE path = ?1", [&rel], |r| {
                r.get::<_, i64>(0)
            })?
            > 0;
    if !indexed {
        return Ok(None);
    }
    let first = store.write(|tx| {
        Ok(tx.execute(
            "INSERT OR IGNORE INTO hook_seen(session_id, path) VALUES (?1, ?2)",
            params![session_id, rel],
        )? == 1)
    })?;
    if !first {
        return Ok(None);
    }
    let ctx = Ctx { repo, store };
    let fc = render::file_context(&ctx, &rel, Some(usize::MAX))?;
    // Header plus up to five facts share the context limit equally.
    let share = CONTEXT_LIMIT / 6;
    let mut facts = Vec::new();
    if !fc.dependents.is_empty() {
        let paths: Vec<String> = fc.dependents.iter().map(|d| d.path.clone()).collect();
        facts.push(format!(
            "{} files import it directly ({} at any depth): {}",
            paths.len(),
            fc.transitive_dependents,
            joined(&paths, share)
        ));
    }
    if !fc.tests.is_empty() {
        facts.push(format!(
            "tests that depend on it: {}",
            joined(&fc.tests, share)
        ));
    }
    if let Some(o) = &fc.codeowners
        && !o.owners.is_empty()
    {
        facts.push(format!("CODEOWNERS: {}", o.owners.join(" ")));
    }
    if let Some(d) = &fc.main_developer {
        facts.push(format!(
            "main developer by commits: {} ({} of {})",
            d.name, d.revisions, d.total_revisions
        ));
    }
    if !fc.co_changes.is_empty() {
        let pairs: Vec<String> = fc
            .co_changes
            .iter()
            .map(|c| format!("{} ({}% of commits)", c.path, c.degree))
            .collect();
        facts.push(format!(
            "usually changes together with: {}",
            joined(&pairs, share)
        ));
    }
    if facts.is_empty() {
        return Ok(None);
    }
    let text = bounded(
        std::iter::once(format!("codemap context for {rel}:"))
            .chain(facts.into_iter().map(|f| format!("- {f}"))),
        CONTEXT_LIMIT,
    );
    Ok(Some(Output {
        hook_specific_output: Specific {
            hook_event_name: "PreToolUse",
            additional_context: Some(text),
            watch_paths: Vec::new(),
        },
    }))
}

fn post_edit(repo: &Repo, store: &mut Store, file: &std::path::Path) -> Result<Option<Output>> {
    let Some(rel) = repo.relative(file) else {
        return Ok(None);
    };
    let added = inventory::sync_file(repo, store, &Extractors::new()?, file)?;
    if added.is_empty() {
        return Ok(None);
    }
    let lines = added.into_iter().map(|(p, line)| match p {
        Problem::Unresolved { specifier } => {
            format!("- line {line}: import {specifier:?} does not resolve to a file")
        }
        Problem::Boundary { rule, target } => format!(
            "- line {line}: importing {target} breaks the .codemap.toml boundary rule {rule:?}"
        ),
    });
    let text = bounded(
        std::iter::once(format!("codemap: the edit to {rel} added import problems:")).chain(lines),
        CONTEXT_LIMIT,
    );
    Ok(Some(Output {
        hook_specific_output: Specific {
            hook_event_name: "PostToolUse",
            additional_context: Some(text),
            watch_paths: Vec::new(),
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_stops_at_the_limit() {
        let s = bounded(["abc".to_string(), "defg".to_string(), "h".to_string()], 8);
        assert_eq!(s, "abc\ndefg");
        assert!(
            bounded((0..10_000).map(|i| format!("line {i}")), CONTEXT_LIMIT)
                .chars()
                .count()
                <= CONTEXT_LIMIT
        );
    }

    #[test]
    fn joined_counts_the_rest() {
        let items: Vec<String> = ["aaaa", "bbbb", "cccc"].map(String::from).to_vec();
        assert_eq!(joined(&items, 10), "aaaa, bbbb, and 1 more");
        assert_eq!(joined(&items, 100), "aaaa, bbbb, cccc");
    }

    #[test]
    fn parses_documented_inputs() {
        let i: Input = serde_json::from_str(
            r#"{"session_id":"s","transcript_path":"/t","cwd":"/r","permission_mode":"default","hook_event_name":"PostToolUse","tool_name":"Write","tool_input":{"file_path":"/r/a.ts","content":"x"},"tool_response":{"filePath":"/r/a.ts","type":"create"},"tool_use_id":"t","duration_ms":12}"#,
        )
        .unwrap();
        assert!(matches!(
            i,
            Input::PostToolUse {
                tool_input: FileToolInput { file_path: Some(_) },
                ..
            }
        ));
        let i: Input = serde_json::from_str(r#"{"session_id":"s","cwd":"/r","hook_event_name":"FileChanged","file_path":"/r/.git/HEAD","event":"change"}"#).unwrap();
        assert_eq!(i.event(), "FileChanged");
    }

    #[test]
    fn output_shape_matches_docs() {
        let o = Output {
            hook_specific_output: Specific {
                hook_event_name: "PostToolUse",
                additional_context: Some("x".into()),
                watch_paths: Vec::new(),
            },
        };
        assert_eq!(
            serde_json::to_string(&o).unwrap(),
            r#"{"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"x"}}"#
        );
    }
}
