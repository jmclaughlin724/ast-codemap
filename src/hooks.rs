//! Claude Code hook handlers (`codemap hook <action>`), wired in `hooks/hooks.json`.
//!
//! Wire format per code.claude.com/docs/en/hooks: JSON on stdin with `hook_event_name`; output is
//! nothing, or exactly one JSON object on stdout with `hookSpecificOutput`. Input and output types
//! are generated from the Agent SDK's TypeScript declarations (see `generated`). `additionalContext` is
//! capped at 10,000 characters, so every note is built to stay under it. Outside a git work tree
//! the handlers do nothing.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use rusqlite::params;
use serde::de::DeserializeOwned;

use crate::{
    generated::{
        claude_code_hooks::{self as hooks, SyncHookJsonOutputHookSpecificOutput as Specific},
        claude_code_tools::{FileEditInput, FileWriteInput},
    },
    graph::Graph,
    history,
    inventory::{self, Extractors, LineProblem, Problem},
    owners::LOCATIONS,
    project,
    render::{self, Ctx},
    repo::{MissingConfig, Repo},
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

/// The hook input for `action`, parsed as the generated type for the event that action handles,
/// so a mismatched event or a malformed input is an error.
fn parse<T: DeserializeOwned>(raw: &str) -> Result<T> {
    serde_json::from_str(raw).context("parsing hook input")
}

/// The configured repository containing `cwd`; `None` outside a git work tree or without a
/// `.codemap.toml`, where the hooks stay silent.
fn configured(cwd: &str) -> Result<Option<Repo>> {
    match Repo::discover(Path::new(cwd)) {
        Err(e) if e.downcast_ref::<MissingConfig>().is_some() => Ok(None),
        other => other,
    }
}

/// The `file_path` of an `Edit` or `Write` tool input (generated from the Agent SDK's tool types).
fn edited_file(tool_name: &str, tool_input: &serde_json::Value) -> Result<Option<PathBuf>> {
    Ok(match tool_name {
        "Edit" => Some(
            serde_json::from_value::<FileEditInput>(tool_input.clone())?
                .file_path
                .into(),
        ),
        "Write" => Some(
            serde_json::from_value::<FileWriteInput>(tool_input.clone())?
                .file_path
                .into(),
        ),
        _ => None,
    })
}

pub fn run(action: Action, stdin: &mut impl Read, stdout: &mut impl Write) -> Result<()> {
    let mut raw = String::new();
    stdin
        .read_to_string(&mut raw)
        .context("reading hook input")?;
    let output = match action {
        Action::SessionStart | Action::History => {
            let input: hooks::SessionStartHookInput = parse(&raw)?;
            let Some(repo) = configured(&input.cwd)? else {
                return Ok(());
            };
            let mut store = Store::open(&repo.db_path)?;
            if action == Action::History {
                history::update(&repo, &mut store)?;
                None
            } else {
                Some(session_start(&repo, &mut store)?)
            }
        }
        Action::PreEdit => {
            let input: hooks::PreToolUseHookInput = parse(&raw)?;
            let Some(repo) = configured(&input.cwd)? else {
                return Ok(());
            };
            let Some(file) = edited_file(&input.tool_name, &input.tool_input)? else {
                return Ok(());
            };
            pre_edit(
                &repo,
                &mut Store::open(&repo.db_path)?,
                &input.session_id,
                &file,
            )?
        }
        Action::PostEdit => {
            let input: hooks::PostToolUseHookInput = parse(&raw)?;
            let Some(repo) = configured(&input.cwd)? else {
                return Ok(());
            };
            let Some(file) = edited_file(&input.tool_name, &input.tool_input)? else {
                return Ok(());
            };
            post_edit(&repo, &mut Store::open(&repo.db_path)?, &file)?
        }
        Action::FileChanged => {
            let input: hooks::FileChangedHookInput = parse(&raw)?;
            let Some(repo) = configured(&input.cwd)? else {
                return Ok(());
            };
            let mut store = Store::open(&repo.db_path)?;
            inventory::sync(&repo, &mut store, &Extractors::new()?)?;
            history::update(&repo, &mut store)?;
            None
        }
        Action::SessionEnd => {
            let input: hooks::SessionEndHookInput = parse(&raw)?;
            let Some(repo) = configured(&input.cwd)? else {
                return Ok(());
            };
            Store::open(&repo.db_path)?.write(|tx| {
                Ok(tx.execute(
                    "DELETE FROM hook_seen WHERE session_id = ?1",
                    [&input.session_id],
                )?)
            })?;
            None
        }
    };
    if let Some(specific) = output {
        let o = hooks::SyncHookJsonOutput {
            hook_specific_output: Some(specific),
            ..Default::default()
        };
        serde_json::to_writer(&mut *stdout, &o)?;
        stdout.flush()?;
    }
    Ok(())
}

fn session_start(repo: &Repo, store: &mut Store) -> Result<Specific> {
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
        let ranks = graph.rank(&[], &repo.config.pagerank)?;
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
    Ok(Specific::SessionStartHookSpecificOutput(
        hooks::SessionStartHookSpecificOutput {
            additional_context: Some(bounded(lines, CONTEXT_LIMIT)),
            hook_event_name: hooks::SessionStartHookSpecificOutputHookEventName::SessionStart,
            initial_user_message: None,
            reload_skills: None,
            session_title: None,
            watch_paths: watch,
        },
    ))
}

fn pre_edit(
    repo: &Repo,
    store: &mut Store,
    session_id: &str,
    file: &Path,
) -> Result<Option<Specific>> {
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
            .map(|c| format!("{} ({}% of commits)", c.path, c.strength.degree))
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
    Ok(Some(Specific::PreToolUseHookSpecificOutput(
        hooks::PreToolUseHookSpecificOutput {
            additional_context: Some(text),
            hook_event_name: hooks::PreToolUseHookSpecificOutputHookEventName::PreToolUse,
            permission_decision: None,
            permission_decision_reason: None,
            updated_input: serde_json::Map::new(),
        },
    )))
}

fn post_edit(repo: &Repo, store: &mut Store, file: &Path) -> Result<Option<Specific>> {
    let Some(rel) = repo.relative(file) else {
        return Ok(None);
    };
    let added = inventory::sync_file(repo, store, &Extractors::new()?, file)?;
    if added.is_empty() {
        return Ok(None);
    }
    let lines = added
        .into_iter()
        .map(|LineProblem { problem, line }| match problem {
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
    Ok(Some(Specific::PostToolUseHookSpecificOutput(
        hooks::PostToolUseHookSpecificOutput {
            additional_context: Some(text),
            classifier_context: None,
            hook_event_name: hooks::PostToolUseHookSpecificOutputHookEventName::PostToolUse,
            updated_mcp_tool_output: None,
            updated_tool_output: None,
        },
    )))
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
    fn generated_types_parse_documented_inputs() {
        let i: hooks::PostToolUseHookInput = parse(
            r#"{"session_id":"s","transcript_path":"/t","cwd":"/r","permission_mode":"default","hook_event_name":"PostToolUse","tool_name":"Write","tool_input":{"file_path":"/r/a.ts","content":"x"},"tool_response":{"filePath":"/r/a.ts","type":"create"},"tool_use_id":"t","duration_ms":12}"#,
        )
        .unwrap();
        assert_eq!(
            edited_file(&i.tool_name, &i.tool_input).unwrap(),
            Some(PathBuf::from("/r/a.ts"))
        );
        let wrong = parse::<hooks::PreToolUseHookInput>(
            r#"{"session_id":"s","transcript_path":"/t","cwd":"/r","hook_event_name":"SessionEnd","reason":"other"}"#,
        );
        assert!(wrong.is_err());
    }

    #[test]
    fn output_serializes_only_the_fields_set() {
        let o = hooks::SyncHookJsonOutput {
            hook_specific_output: Some(Specific::PostToolUseHookSpecificOutput(
                hooks::PostToolUseHookSpecificOutput {
                    additional_context: Some("x".into()),
                    classifier_context: None,
                    hook_event_name: hooks::PostToolUseHookSpecificOutputHookEventName::PostToolUse,
                    updated_mcp_tool_output: None,
                    updated_tool_output: None,
                },
            )),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&o).unwrap(),
            r#"{"hookSpecificOutput":{"additionalContext":"x","hookEventName":"PostToolUse"}}"#
        );
    }
}
