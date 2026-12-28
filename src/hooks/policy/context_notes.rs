use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anyhow::Result;
use rusqlite::{OptionalExtension, params};

use crate::{
    graph::Graph,
    hooks::{
        CONTEXT_LIMIT, Configured, HOOK_SEEN_ROWS, HookAgent, SESSION_START_LIMIT,
        SESSION_START_MAX_MANIFESTS, bounded, bounded_text, configured, dedup_paths, joined,
    },
    inventory::{self, discovery::Scan},
    lang::Extractors,
    owners::LOCATIONS,
    project,
    render::{self, BatchContext, Ctx},
    repo::Repo,
    store::{Store, get_meta},
};

pub(super) fn format_pre_edit_note_with_batch(
    repo: &Repo,
    store: &Store,
    batch: &BatchContext,
    rel: &str,
    history_only: bool,
) -> Result<Option<String>> {
    let ctx = Ctx { repo, store };
    let fc = render::file_context_with_batch(&ctx, batch, rel, Some(usize::MAX))?;
    let share = CONTEXT_LIMIT / 6;
    let mut facts = Vec::new();
    if !history_only {
        if !fc.dependents.is_empty() {
            let paths: Vec<String> = fc.dependents.iter().map(|d| d.path.clone()).collect();
            let direct = paths.len();
            facts.push(format!(
                "{direct} {} it directly ({} at any depth): {}",
                if direct == 1 {
                    "file imports"
                } else {
                    "files import"
                },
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
    Ok(Some(text))
}

pub(super) fn pre_edit_notes_batch(
    repo: &Repo,
    store: &mut Store,
    session_id: &str,
    files: &[PathBuf],
    readonly: bool,
) -> Result<Vec<String>> {
    let mut rels = Vec::new();
    let mut seen_rels = BTreeSet::new();
    for file in files {
        if let Some(rel) = repo.relative_or_uncreated(file)?
            && seen_rels.insert(rel.clone())
        {
            rels.push(rel);
        }
    }
    if rels.is_empty() {
        return Ok(Vec::new());
    }
    let history_ready = get_meta(store.conn(), "history_head")?.is_some();
    let mut to_render: Vec<(String, bool)> = Vec::new();
    for rel in &rels {
        let indexed: bool =
            store
                .conn()
                .query_row("SELECT count(*) FROM files WHERE path = ?1", [rel], |r| {
                    r.get::<_, i64>(0)
                })?
                > 0;
        if !indexed {
            continue;
        }
        if readonly {
            to_render.push((rel.clone(), false));
            continue;
        }
        let seen_with_history: Option<bool> = store
            .conn()
            .query_row(
                "SELECT with_history FROM hook_seen WHERE session_id = ?1 AND path = ?2",
                params![session_id, rel],
                |r| r.get(0),
            )
            .optional()?;
        match seen_with_history {
            Some(true) => {}
            Some(false) if !history_ready => {}
            Some(false) => to_render.push((rel.clone(), true)),
            None => to_render.push((rel.clone(), false)),
        }
    }
    if to_render.is_empty() {
        return Ok(Vec::new());
    }
    let ctx = Ctx { repo, store };
    let batch = BatchContext::load(&ctx)?;
    let mut notes = Vec::new();
    for (rel, history_only) in &to_render {
        notes.extend(format_pre_edit_note_with_batch(
            repo,
            store,
            &batch,
            rel,
            *history_only,
        )?);
    }
    if !readonly {
        let history_ready = get_meta(store.conn(), "history_head")?.is_some();
        store.write(|tx| {
            for (rel, _) in &to_render {
                tx.execute(
                    "INSERT INTO hook_seen(session_id, path, with_history) VALUES (?1, ?2, ?3)
                     ON CONFLICT(session_id, path) DO UPDATE SET with_history = excluded.with_history",
                    params![session_id, rel, history_ready],
                )?;
            }
            tx.execute(
                "DELETE FROM hook_seen WHERE rowid <= (SELECT max(rowid) FROM hook_seen) - ?1",
                [HOOK_SEEN_ROWS],
            )?;
            Ok(())
        })?;
    }
    Ok(notes)
}

pub(super) fn referenced_repo_files(
    repo: &Repo,
    store: &Store,
    prompt: &str,
) -> Result<Vec<PathBuf>> {
    let mut candidates = Vec::new();
    for raw_tok in prompt.split_whitespace() {
        let trimmed = raw_tok.trim_matches(|c: char| {
            matches!(
                c,
                '`' | '\'' | '"' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '<' | '>'
            )
        });
        let trimmed = trimmed.trim_end_matches(['.', ':', '?', '!']);
        if trimmed.is_empty() {
            continue;
        }
        let without_anchor = trimmed
            .split_once("#L")
            .map_or(trimmed, |(prefix, _)| prefix);
        let without_line = match without_anchor.rsplit_once(':') {
            Some((prefix, suffix))
                if !suffix.is_empty()
                    && suffix
                        .chars()
                        .all(|c| c.is_ascii_digit() || matches!(c, '-' | 'L' | ':')) =>
            {
                prefix
            }
            _ => without_anchor,
        };
        let cleaned = without_line.trim_start_matches("./");
        if cleaned.is_empty() || (!cleaned.contains('/') && !cleaned.contains('.')) {
            continue;
        }
        let abs = if Path::new(cleaned).is_absolute() {
            PathBuf::from(cleaned)
        } else {
            repo.root.join(cleaned)
        };
        let Some(rel) = repo.relative(&abs)? else {
            continue;
        };
        let indexed: bool =
            store
                .conn()
                .query_row("SELECT count(*) FROM files WHERE path = ?1", [&rel], |r| {
                    r.get::<_, i64>(0)
                })?
                > 0;
        if indexed {
            candidates.push(repo.root.join(rel));
        }
    }
    Ok(dedup_paths(candidates))
}

pub(super) fn first_delivery(
    store: &mut Store,
    session_id: &str,
    readonly: bool,
    notes: Vec<(String, Vec<String>)>,
) -> Result<Vec<String>> {
    if readonly || notes.is_empty() {
        return Ok(notes.into_iter().flat_map(|(_, lines)| lines).collect());
    }
    store.write(|tx| {
        let mut claim =
            tx.prepare("INSERT OR IGNORE INTO hook_seen(session_id, path) VALUES (?1, ?2)")?;
        let mut fresh = Vec::new();
        for (key, lines) in notes {
            if claim.execute(params![session_id, key])? > 0 {
                fresh.extend(lines);
            }
        }
        Ok(fresh)
    })
}

fn referenced_symbol_tokens(prompt: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut seen = BTreeSet::new();
    for raw_tok in prompt.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if raw_tok.len() < 4 || raw_tok.len() > 80 {
            continue;
        }
        let has_code_shape = raw_tok.contains('_')
            || raw_tok
                .as_bytes()
                .windows(2)
                .any(|pair| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase());
        if !has_code_shape {
            continue;
        }
        if seen.insert(raw_tok.to_string()) {
            tokens.push(raw_tok.to_string());
        }
        if tokens.len() >= 12 {
            break;
        }
    }
    tokens
}

pub(super) fn evaluate_prompt_context(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    session_id: &str,
    prompt: &str,
) -> Result<Option<String>> {
    if prompt.trim().is_empty() {
        return Ok(None);
    }
    let indexed_count: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM files", [], |r| r.get(0))?;
    if indexed_count == 0 {
        inventory::sync(repo, store, ex)?;
    }
    let readonly = store.conn().is_readonly(rusqlite::MAIN_DB)?;
    let mut parts = Vec::new();
    let files = referenced_repo_files(repo, store, prompt)?;
    if !files.is_empty() {
        parts.extend(pre_edit_notes_batch(
            repo, store, session_id, &files, readonly,
        )?);
    }
    let sym_tokens = referenced_symbol_tokens(prompt);
    if !sym_tokens.is_empty() {
        let mut owners = Vec::new();
        {
            let mut stmt = store.conn().prepare(
                "SELECT f.path, s.line, s.name, s.kind, s.signature
                 FROM symbols s
                 JOIN files f ON f.id = s.file_id
                 WHERE s.name = ?1
                   AND s.exported = 1
                   AND s.test_only = 0
                   AND f.generated = 0
                 ORDER BY f.path, s.line
                 LIMIT 5",
            )?;
            for tok in &sym_tokens {
                let mut lines = Vec::new();
                let mut rows = stmt.query([tok])?;
                while let Some(r) = rows.next()? {
                    let path: String = r.get(0)?;
                    let line: u32 = r.get(1)?;
                    let name: String = r.get(2)?;
                    let kind: String = r.get(3)?;
                    let sig: String = r.get(4)?;
                    lines.push(format!("- {kind} `{name}` -> {path}:{line} (`{sig}`)"));
                }
                if !lines.is_empty() {
                    owners.push((format!("/symbol/{tok}"), lines));
                }
            }
        }
        let sym_lines = first_delivery(store, session_id, readonly, owners)?;
        if !sym_lines.is_empty() {
            parts.push(bounded(
                std::iter::once(
                    "codemap canonical owners for symbols mentioned in prompt:".to_string(),
                )
                .chain(sym_lines),
                CONTEXT_LIMIT / 2,
            ));
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(bounded_text(&parts.join("\n"), CONTEXT_LIMIT)))
}

pub(super) fn evaluate_subagent_start(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    agent: HookAgent,
    agent_type: &str,
) -> Result<Option<String>> {
    let (summary, _) = session_start_summary(repo, store, ex, agent)?;
    let header = format!(
        "codemap subagent context ({agent_type}) — subagents start without AGENTS.md or prior session context; reuse existing owners and query ast-codemap MCP before writing:"
    );
    Ok(Some(bounded_text(
        &format!("{header}\n{summary}"),
        SESSION_START_LIMIT,
    )))
}

pub(super) fn evaluate_non_write_pre_tool(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    session_id: &str,
    tool_name: &str,
    tool_input: &serde_json::Value,
) -> Result<Option<String>> {
    let indexed_count: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM files", [], |r| r.get(0))?;
    if indexed_count == 0 {
        inventory::sync(repo, store, ex)?;
    }
    match tool_name {
        "spawn_agent" => {
            let decoded: crate::generated::codex_tools::CodexSpawnAgentToolInput =
                serde_json::from_value(tool_input.clone())?;
            let mut prompt_parts = Vec::new();
            if let Some(task_name) = decoded.task_name.as_deref() {
                prompt_parts.push(task_name);
            }
            if let Some(msg) = decoded.message.as_deref() {
                prompt_parts.push(msg);
            }
            for item in &decoded.items {
                if item.type_ == "text"
                    && let Some(text) = item.text.as_deref()
                {
                    prompt_parts.push(text);
                }
            }
            evaluate_prompt_context(repo, store, ex, session_id, &prompt_parts.join("\n"))
        }
        "search_files" => {
            let decoded: crate::generated::hermes_hooks::HermesSearchFilesArgs =
                serde_json::from_value(tool_input.clone())?;
            let target = decoded.target.as_deref().unwrap_or("content");
            let pat = decoded.pattern.as_deref().unwrap_or("").trim();
            if target == "files" {
                let focus: Vec<String> = decoded
                    .path
                    .as_deref()
                    .map(|p| repo.relative(Path::new(p)))
                    .transpose()?
                    .flatten()
                    .into_iter()
                    .collect();
                let ctx = Ctx { repo, store };
                let map = render::repo_map(&ctx, &focus, Some(8), Some(3_000))?;
                if map.files.is_empty() {
                    return Ok(None);
                }
                let lines = map.files.iter().map(|f| {
                    format!(
                        "- {} ({} importers, {} transitive)",
                        f.path, f.importers, f.transitive_dependents
                    )
                });
                return Ok(Some(bounded(
                    std::iter::once(format!(
                        "codemap ranked hubs for search_files {:?} (prefer codemap_repo_map for structural discovery):",
                        pat
                    ))
                    .chain(lines),
                    CONTEXT_LIMIT / 2,
                )));
            }
            if pat.len() < 3 || pat.len() > 80 {
                return Ok(None);
            }
            let ident_only = pat
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$'));
            if !ident_only {
                return Ok(None);
            }
            let ctx = Ctx { repo, store };
            let hits = render::symbol_search(&ctx, pat, None, None, false, Some(8), Some(4_000))?;
            if hits.hits.is_empty() {
                return Ok(None);
            }
            let lines = hits.hits.iter().map(|h| {
                format!(
                    "- {} `{}` at {}:{} (`{}`)",
                    h.kind, h.name, h.path, h.line, h.signature
                )
            });
            Ok(Some(bounded(
                std::iter::once(format!(
                    "codemap AST symbol matches for {pat:?} ({} total; prefer codemap_symbol_search/codemap_file_context over search_files sweeps):",
                    hits.total_hits
                ))
                .chain(lines),
                CONTEXT_LIMIT / 2,
            )))
        }
        "delegate_task" => {
            let decoded: crate::generated::hermes_hooks::HermesDelegateTaskArgs =
                serde_json::from_value(tool_input.clone())?;
            let mut prompt_parts = Vec::new();
            if let Some(goal) = decoded.goal.as_deref() {
                prompt_parts.push(goal);
            }
            if let Some(context) = decoded.context.as_deref() {
                prompt_parts.push(context);
            }
            for task in &decoded.tasks {
                if let Some(goal) = task.goal.as_deref() {
                    prompt_parts.push(goal);
                }
                if let Some(context) = task.context.as_deref() {
                    prompt_parts.push(context);
                }
            }
            evaluate_prompt_context(repo, store, ex, session_id, &prompt_parts.join("\n"))
        }
        _ => Ok(None),
    }
}

pub(super) fn session_start_summary(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    agent: HookAgent,
) -> Result<(String, Vec<String>)> {
    let (report, scan) = inventory::sync(repo, store, ex)?;
    let ctx = Ctx { repo, store };
    let git = project::git_state(repo)?;
    let manifests = project::manifests_from_scan(repo, store, &scan.manifests)?;

    let mut header = format!(
        "codemap indexed {} source files in {}",
        report.files,
        repo.root.display()
    );
    if report.unparsed > 0 {
        let mut stmt = store.conn().prepare(
            "SELECT coalesce(unparsed_reason, 'parse error'), count(*)
             FROM files
             WHERE lang IS NOT NULL AND parsed = 0
             GROUP BY 1
             ORDER BY 2 DESC, 1 ASC",
        )?;
        let breakdown: Vec<String> = stmt
            .query_map([], |r| {
                Ok(format!(
                    "{} {}",
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(0)?
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        if breakdown.is_empty() {
            header.push_str(&format!(" ({} unparsed)", report.unparsed));
        } else {
            header.push_str(&format!(
                " ({} unparsed: {})",
                report.unparsed,
                breakdown.join(", ")
            ));
        }
    }
    header.push('.');

    let mut lines = vec![header];
    match (&git.branch, &git.head) {
        (Some(b), Some(h)) => lines.push(format!("Branch {b} at {h}.")),
        (None, Some(h)) => lines.push(format!("Detached HEAD at {h}.")),
        _ => {}
    }
    if !git.changed_files.is_empty() {
        let changed = git.changed_files.len();
        lines.push(format!(
            "{changed} {} uncommitted changes: {}.",
            if changed == 1 {
                "file has"
            } else {
                "files have"
            },
            joined(&git.changed_files, 200)
        ));
    }

    let graph = Graph::load(store.conn())?;
    if !graph.is_empty() {
        let ranks = graph.rank(&[], &repo.config.pagerank)?;
        let mut order: Vec<usize> = (0..graph.len())
            .filter(|&i| !graph.generated[i] && !graph.propagating_dependents_of(i).is_empty())
            .collect();
        order.sort_by(|a, b| {
            graph
                .propagating_dependents_of(*b)
                .len()
                .cmp(&graph.propagating_dependents_of(*a).len())
                .then_with(|| ranks[*b].total_cmp(&ranks[*a]))
                .then(a.cmp(b))
        });
        let hubs: Vec<String> = order
            .iter()
            .take(repo.config.session_start.hubs)
            .map(|&i| {
                let n = graph.propagating_dependents_of(i).len();
                format!(
                    "{} ({n} {})",
                    graph.paths[i],
                    if n == 1 { "importer" } else { "importers" }
                )
            })
            .collect();
        if !hubs.is_empty() {
            lines.push(format!("Most depended-on files: {}.", hubs.join(", ")));
        }
    }

    let d = render::structural_diagnostics(&ctx, &graph, None)?;
    let mut diag_line = format!(
        "Import cycles: {}. Boundary violations: {}. Unresolved internal imports: {}.",
        d.import_cycles.len(),
        d.boundary_violations.len(),
        d.unresolved_imports.len()
    );
    if !d.unparsed_files.is_empty() {
        diag_line.push_str(&format!(" Unparsed files: {}.", d.unparsed_files.len()));
    }
    lines.push(diag_line);
    for note in &inventory::index_notes(ctx.store.conn())? {
        lines.push(format!("{note}."));
    }

    let (search_fallback, crosscheck_tools, type_fallback) = match agent {
        HookAgent::Claude => (
            "over Grep/Glob",
            "Grep/Glob/Read loops",
            "use the LSP tool for references and type errors",
        ),
        HookAgent::Codex => (
            "over shell grep/find",
            "shell grep/find/rg loops",
            "use compiler checks or language servers for references and type errors",
        ),
        HookAgent::Antigravity => (
            "over ad-hoc file search or shell grep",
            "ad-hoc grep, find, or read_file loops",
            "use an MCP language server or compiler checks for references and type errors",
        ),
        HookAgent::Hermes => (
            "over search_files or terminal grep/find",
            "search_files, read_file, or terminal grep loops",
            "use compiler checks or language servers for references and type errors",
        ),
    };
    let tool_surface = match agent {
        HookAgent::Hermes => format!(
            "Prefer the native ast-codemap tools (codemap_repo_map, codemap_file_context, codemap_impact, codemap_symbol_search, codemap_ownership, codemap_diagnostics, codemap_project_info, codemap_check_edits; repo defaults to the active workspace {:?}) {search_fallback} for repository structure, symbol declarations, importers, blast radius, tests, ownership/co-changes, diagnostics, and project commands, and check `codemap_impact` before editing a depended-on file. Every tool reads the live Oxc/tree-sitter AST and oxc_resolver index: `codemap_symbol_search` already includes both top-level declarations and methods of top-level classes (excluding imports/require/call sites), and reports output truncation separately from index coverage. Follow next_cursor and check coverage_complete and diagnostics before concluding absence. For impact require selection_complete=true and no changed_not_indexed; missing means unknown. Check non-import consumers before removal. Avoid redundant {crosscheck_tools} and {type_fallback}.",
            repo.root.display().to_string()
        ),
        HookAgent::Antigravity => format!(
            "Prefer the ast-codemap MCP tools (repo={:?}) {search_fallback} and check `impact` before editing a depended-on file; avoid redundant {crosscheck_tools} and {type_fallback}.",
            repo.root.display().to_string()
        ),
        HookAgent::Claude | HookAgent::Codex => format!(
            "Prefer the ast-codemap MCP tools (repo={:?}) {search_fallback} for repository structure, symbol declarations, importers, blast radius, tests, ownership/co-changes, diagnostics, and project commands, and check `impact` before editing a depended-on file: repo_map({{focus?,limit?,repo?}}), file_context({{path,repo?}}), impact({{paths?,base?,repo?}}), symbol_search({{query,kind?,path_prefix?,exported_only?,limit?,repo?}}), ownership({{path_prefix?,repo?}}), diagnostics({{path_prefix?,repo?}}), project_info({{repo?}}), check_edits({{proposed_files?,paths?,repo?}}). Every tool reads the live Oxc/tree-sitter AST and oxc_resolver index: `symbol_search` already includes both top-level declarations and methods of top-level classes (excluding imports/require/call sites), and reports output truncation separately from index coverage. Follow next_cursor and check coverage_complete and diagnostics before concluding absence. For impact require selection_complete=true and no changed_not_indexed; missing means unknown. Check non-import consumers before removal. Avoid redundant {crosscheck_tools} and {type_fallback}.",
            repo.root.display().to_string()
        ),
    };
    lines.push(tool_surface);

    let total_manifests = manifests.len();
    let display_manifests: Vec<_> = manifests.iter().take(SESSION_START_MAX_MANIFESTS).collect();
    let script_budget = 120usize;
    for m in &display_manifests {
        let mut parts = vec![format!(
            "{} ({}{})",
            m.path,
            m.ecosystem,
            m.name
                .as_deref()
                .map(|n| format!(" {n}"))
                .unwrap_or_default()
        )];
        if let Some(r) = &m.runner {
            parts.push(format!("runner {r}"));
        }
        if !m.scripts.is_empty() {
            parts.push(format!(
                "scripts {}",
                joined(
                    &m.scripts.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
                    script_budget
                )
            ));
        }
        lines.push(format!("Manifest {}.", parts.join(", ")));
    }
    if total_manifests > display_manifests.len() {
        lines.push(format!(
            "(+ {} more manifests; call project_info for all.)",
            total_manifests - display_manifests.len()
        ));
    }

    let watch = watch_paths_for_repo(repo, &scan);
    Ok((bounded(lines, SESSION_START_LIMIT), watch))
}

pub(super) fn watch_paths_for_repo(repo: &Repo, scan: &Scan) -> Vec<String> {
    let mut watch = Vec::new();
    if let Some(git_dir) = &repo.git_dir {
        watch.push(git_dir.join("HEAD").display().to_string());
    }
    watch.push(repo.config.source_path.display().to_string());
    for rel in LOCATIONS.iter().chain([".gitattributes"].iter()) {
        let p = repo.root.join(rel);
        if p.is_file() {
            watch.push(p.display().to_string());
        }
    }
    for m in &scan.manifests {
        watch.push(repo.root.join(&m.rel).display().to_string());
    }
    for ts in &scan.ts_configs {
        watch.push(repo.root.join(&ts.rel).display().to_string());
    }
    watch
}

pub(super) fn repo_watch_paths_for_cwd(cwd: &str, ex: &Extractors) -> Result<Vec<String>> {
    match configured(cwd)? {
        Configured::None => Ok(Vec::new()),
        Configured::InvalidConfig { config, .. } => Ok(config
            .into_iter()
            .map(|p| p.display().to_string())
            .collect()),
        Configured::Repo(repo) => {
            let mut store = Store::open(&repo.db_path)?;
            let (_, scan) = inventory::sync(&repo, &mut store, ex)?;
            Ok(watch_paths_for_repo(&repo, &scan))
        }
    }
}
