use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tower_lsp_server::gen_lsp_types::Diagnostic;

use crate::{
    graph::Graph,
    inventory::{self, CanonicalOwner, Extractors, FindingKind, ProposedFinding},
    lsp::{DiagnosticRelatedTarget, build_diagnostic},
    owners::LOCATIONS,
    project,
    render::{self, BatchContext, Ctx},
    repo::{Config, Repo},
    store::{Store, get_meta},
};

use super::{
    CONTEXT_LIMIT, Configured, HOOK_SEEN_ROWS, HookAgent, SESSION_START_LIMIT,
    SESSION_START_MAX_MANIFESTS, bounded, bounded_text, is_config_file, joined,
    write_intent::{IntentProblem, WriteIntent},
};

pub struct PreEditOutcome {
    pub deny_reason: Option<String>,
    pub context: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
}

pub struct PostEditCall<'a> {
    pub agent: HookAgent,
    pub session_id: &'a str,
    pub context: &'a str,
    pub tool_id: &'a str,
    pub batch: bool,
}

pub struct PostEditOutcome {
    pub block_reason: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct CheckReport {
    pub ok: bool,
    pub checked_paths: Vec<String>,
    pub summary: String,
    #[schemars(with = "Vec<serde_json::Map<String, serde_json::Value>>")]
    pub diagnostics: Vec<Diagnostic>,
}

impl std::fmt::Display for CheckReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "{}", self.summary)
    }
}

fn read_optional_source(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::InvalidData) => Ok(None),
        Err(err) => Err(err).with_context(|| format!("reading {}", path.display())),
    }
}

pub fn findings_to_lsp_diagnostics(
    repo: &Repo,
    findings: &[ProposedFinding],
    proposed_texts: &HashMap<String, String>,
) -> Result<Vec<Diagnostic>> {
    let mut out = Vec::with_capacity(findings.len());
    for finding in findings {
        let text_owned = if proposed_texts.contains_key(&finding.path) {
            None
        } else {
            read_optional_source(&repo.root.join(&finding.path))?
        };
        let text = proposed_texts
            .get(&finding.path)
            .map(String::as_str)
            .or(text_owned.as_deref());
        let related: Vec<DiagnosticRelatedTarget> = finding
            .related_owners()
            .iter()
            .map(|o| DiagnosticRelatedTarget {
                path: repo.root.join(&o.path),
                line: o.line,
                message: format_owner_related(o),
            })
            .collect();
        let data = match &finding.kind {
            FindingKind::Boundary { chain, .. } if !chain.is_empty() => serde_json::json!({
                "path": finding.path,
                "line": finding.line,
                "rule": finding.rule_code(),
                "chain": chain,
            }),
            _ => serde_json::json!({
                "path": finding.path,
                "line": finding.line,
                "rule": finding.rule_code(),
            }),
        };
        out.push(build_diagnostic(
            text,
            finding.line,
            finding.rule_code(),
            finding.message(),
            related,
            Some(data),
        ));
    }
    Ok(out)
}

fn format_owner_related(owner: &CanonicalOwner) -> String {
    let mut parts = vec![format!(
        "canonical owner {}:{} ({} `{}`, {} direct dependents)",
        owner.path, owner.line, owner.kind, owner.signature, owner.direct_dependents
    )];
    if !owner.tests.is_empty() {
        parts.push(format!("tests: {}", joined(&owner.tests, 120)));
    }
    if let Some(co) = &owner.codeowners
        && !co.is_empty()
    {
        parts.push(format!("CODEOWNERS: {}", co.join(" ")));
    }
    parts.join("; ")
}

fn format_divert_context(findings: &[ProposedFinding]) -> Option<String> {
    let mut lines = Vec::new();
    for finding in findings {
        match &finding.kind {
            FindingKind::DuplicateSymbol { name, kind, owners }
            | FindingKind::DuplicateBody { name, kind, owners } => {
                if !owners.is_empty() {
                    lines.push(format!(
                        "Divert for {kind} `{name}` proposed in {}:{} — reuse or extend an existing owner instead of creating a duplicate:",
                        finding.path, finding.line
                    ));
                    for owner in owners.iter().take(3) {
                        lines.push(format!("- {}", format_owner_related(owner)));
                    }
                }
            }
            FindingKind::SingleOwner {
                rule,
                owner,
                name,
                kind,
                owners,
            } => {
                lines.push(format!(
                    "Divert for single_owner rule {rule:?} on {kind} `{name}` in {}:{} — place or extend it under `{owner}`.",
                    finding.path, finding.line
                ));
                for existing in owners.iter().take(3) {
                    lines.push(format!("- {}", format_owner_related(existing)));
                }
            }
            FindingKind::Boundary {
                rule,
                target,
                chain,
            } => {
                if chain.is_empty() {
                    lines.push(format!(
                        "Boundary rule {rule:?} forbids {} from importing {target}; route through an allowed layer or existing public facade.",
                        finding.path
                    ));
                } else {
                    lines.push(format!(
                        "Transitive boundary rule {rule:?} forbids {} from reaching {target} via {}; break the runtime import chain or use `import type` if only types are needed.",
                        finding.path,
                        chain.join(" -> ")
                    ));
                }
            }
            FindingKind::Cycle { cycle } => {
                lines.push(format!(
                    "Load-time import cycle detected ({}); break the cycle by extracting shared types or moving the dependency to an existing lower layer.",
                    cycle.join(" -> ")
                ));
            }
            FindingKind::IndirectImport {
                name,
                target,
                owners,
            } => {
                lines.push(format!(
                    "Divert for `{name}` imported through {target} in {}:{} — import it by name from the module that declares it:",
                    finding.path, finding.line
                ));
                for owner in owners.iter().take(3) {
                    lines.push(format!("- {}", format_owner_related(owner)));
                }
            }
            FindingKind::PassThroughWrapper {
                name,
                callee,
                target,
            } => {
                lines.push(format!(
                    "Divert for `{name}` in {}:{} — it only forwards its parameters to `{callee}`; delete it and have callers import `{callee}` from {target}.",
                    finding.path, finding.line
                ));
            }
            FindingKind::UnresolvedImport { .. }
            | FindingKind::ParseError { .. }
            | FindingKind::TypeAssertion { .. } => {}
            FindingKind::Alias { owners, .. } => {
                for owner in owners {
                    lines.push(format!("- {}", format_owner_related(owner)));
                }
            }
            FindingKind::ReExport {
                name,
                specifier,
                owners,
            } => {
                lines.push(format!(
                    "Divert for the re-export of `{name}` from `{specifier}` in {}:{} — delete it, and import each item by name from its declaring module in every file that uses it:",
                    finding.path, finding.line
                ));
                for owner in owners.iter().take(3) {
                    lines.push(format!("- {}", format_owner_related(owner)));
                }
            }
            FindingKind::GlobImport { specifier, owners } => {
                lines.push(format!(
                    "Divert for the glob import of `{specifier}` in {}:{} — replace it with a named import of each item the file uses, from the module that declares it:",
                    finding.path, finding.line
                ));
                for owner in owners.iter().take(3) {
                    lines.push(format!("- {}", format_owner_related(owner)));
                }
            }
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(bounded(lines, CONTEXT_LIMIT))
}

pub fn format_findings_summary(header: &str, findings: &[ProposedFinding]) -> String {
    let lines = findings
        .iter()
        .map(|f| format!("- [{}] {}", f.rule_code(), f.message()));
    bounded(
        std::iter::once(header.to_string()).chain(lines),
        CONTEXT_LIMIT,
    )
}

pub fn format_pre_edit_note_with_batch(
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

pub fn pre_edit_notes_batch(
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

pub fn evaluate_invalid_config_pre_edit(message: &str, intent: &WriteIntent) -> PreEditOutcome {
    if !intent.problems.is_empty() {
        let detail = intent
            .problems
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        return PreEditOutcome {
            deny_reason: Some(bounded_text(&format!("codemap: {detail}"), CONTEXT_LIMIT)),
            context: None,
            diagnostics: Vec::new(),
        };
    }
    for (file, text) in &intent.proposed_contents {
        if is_config_file(file)
            && let Err(e) = Config::parse(file, text)
        {
            return PreEditOutcome {
                deny_reason: Some(bounded_text(
                    &format!("codemap: proposed {} is invalid: {e:#}", file.display()),
                    CONTEXT_LIMIT,
                )),
                context: None,
                diagnostics: Vec::new(),
            };
        }
    }
    let touches_only_config =
        !intent.targets.is_empty() && intent.targets.iter().all(|f| is_config_file(f));
    if touches_only_config {
        return PreEditOutcome {
            deny_reason: None,
            context: None,
            diagnostics: Vec::new(),
        };
    }
    if intent.targets.is_empty() && intent.proposed_contents.is_empty() {
        return PreEditOutcome {
            deny_reason: None,
            context: None,
            diagnostics: Vec::new(),
        };
    }
    PreEditOutcome {
        deny_reason: Some(bounded_text(
            &format!(
                "codemap: .codemap.toml is invalid ({message}); fix the configuration file before editing other files"
            ),
            CONTEXT_LIMIT,
        )),
        context: None,
        diagnostics: Vec::new(),
    }
}

pub fn evaluate_pre_edit(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    session_id: &str,
    intent: &WriteIntent,
    readonly: bool,
) -> Result<PreEditOutcome> {
    if !intent.problems.is_empty() {
        let mut reasons = Vec::new();
        let mut diagnostics = Vec::new();
        for problem in &intent.problems {
            let (code, path_rel) = match problem {
                IntentProblem::Shell(super::shell::ShellProblem::ParseError { .. }) => {
                    ("codemap/shell-parse-error", repo.root.clone())
                }
                IntentProblem::Shell(super::shell::ShellProblem::DynamicWriteTarget { .. }) => {
                    ("codemap/dynamic-shell-target", repo.root.clone())
                }
                IntentProblem::InvalidEdit { path, .. } => ("codemap/invalid-edit", path.clone()),
            };
            let msg = format!("codemap: {problem}");
            reasons.push(msg.clone());
            diagnostics.push(build_diagnostic(
                None,
                1,
                code,
                msg,
                Vec::new(),
                Some(serde_json::json!({
                    "path": repo.relative_or_uncreated(&path_rel)?.unwrap_or_else(|| path_rel.display().to_string()),
                })),
            ));
        }
        return Ok(PreEditOutcome {
            deny_reason: Some(bounded(reasons, CONTEXT_LIMIT)),
            context: None,
            diagnostics,
        });
    }

    for (file, text) in &intent.proposed_contents {
        if is_config_file(file)
            && let Err(e) = Config::parse(file, text)
        {
            let label = repo
                .relative_or_uncreated(file)?
                .unwrap_or_else(|| file.display().to_string());
            let reason = format!("codemap: proposed {label} is invalid: {e:#}");
            let diag = build_diagnostic(
                Some(text),
                1,
                "codemap/invalid-config",
                reason.clone(),
                Vec::new(),
                Some(serde_json::json!({ "path": label })),
            );
            return Ok(PreEditOutcome {
                deny_reason: Some(bounded_text(&reason, CONTEXT_LIMIT)),
                context: None,
                diagnostics: vec![diag],
            });
        }
    }

    let mut reviews = Vec::new();
    let proposal = !intent.proposed_contents.is_empty() || !intent.removed_paths.is_empty();
    if !readonly && !intent.read_only {
        inventory::sync(repo, store, ex)?;
    }

    if proposal {
        let proposed_bytes: Vec<(PathBuf, Vec<u8>)> = intent
            .proposed_contents
            .iter()
            .filter(|(p, _)| !is_config_file(p))
            .map(|(p, text)| (p.clone(), text.as_bytes().to_vec()))
            .collect();
        if !proposed_bytes.is_empty() || !intent.removed_paths.is_empty() {
            let analysis = inventory::analyze_proposed_edits(
                repo,
                store,
                ex,
                &proposed_bytes,
                &intent.removed_paths,
            )?;
            reviews = analysis.reviews;
            if !analysis.findings.is_empty() {
                let diagnostics = findings_to_lsp_diagnostics(
                    repo,
                    &analysis.findings,
                    &analysis.proposed_texts,
                )?;
                let header = "codemap blocked proposed edit:";
                let summary = format_findings_summary(header, &analysis.findings);
                let divert = format_divert_context(&analysis.findings);
                return Ok(PreEditOutcome {
                    deny_reason: Some(summary),
                    context: divert,
                    diagnostics,
                });
            }
        }
    }

    if intent.targets.is_empty() {
        return Ok(PreEditOutcome {
            deny_reason: None,
            context: None,
            diagnostics: Vec::new(),
        });
    }

    let mut notes = pre_edit_notes_batch(repo, store, session_id, &intent.targets, readonly)?;
    let reviews = reviews
        .into_iter()
        .map(|review| {
            let key = format!("/review/{}", blake3::hash(review.as_bytes()).to_hex());
            (key, vec![review])
        })
        .collect();
    notes.extend(first_delivery(store, session_id, readonly, reviews)?);
    let context = (!notes.is_empty()).then(|| bounded_text(&notes.join("\n"), CONTEXT_LIMIT));
    Ok(PreEditOutcome {
        deny_reason: None,
        context,
        diagnostics: Vec::new(),
    })
}

fn delivered_findings(
    store: &mut Store,
    context: &str,
    live: &BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    let (kept, resolved): (BTreeSet<_>, BTreeSet<_>) = store
        .conn()
        .prepare("SELECT path FROM hook_seen WHERE session_id = ?1 AND path GLOB '/finding/*'")?
        .query_map([context], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .partition(|key| {
            key.strip_prefix("/finding/")
                .and_then(|rest| rest.split_once('/'))
                .is_some_and(|(_, id)| live.contains(id))
        });
    if !resolved.is_empty() {
        store.write(|tx| {
            for key in &resolved {
                tx.execute(
                    "DELETE FROM hook_seen WHERE session_id = ?1 AND path = ?2",
                    params![context, key],
                )?;
            }
            Ok(())
        })?;
    }
    Ok(kept)
}

fn finding_key(conn: &Connection, finding: &ProposedFinding) -> Result<String> {
    let content: Option<String> = conn
        .query_row(
            "SELECT lower(hex(hash)) FROM files WHERE path = ?1",
            [&finding.path],
            |row| row.get(0),
        )
        .optional()?;
    Ok(format!(
        "/finding/{}/{}",
        content.unwrap_or_default(),
        finding.identity()
    ))
}

pub fn evaluate_post_edit(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    intent: &WriteIntent,
    call: &PostEditCall<'_>,
    inspect_unnamed: bool,
) -> Result<PostEditOutcome> {
    let mut named = BTreeSet::new();
    for file in &intent.targets {
        if let Some(rel) = repo.relative_or_uncreated(file)? {
            named.insert(rel);
        }
    }
    if !inspect_unnamed && named.is_empty() {
        return Ok(PostEditOutcome {
            block_reason: None,
            diagnostics: Vec::new(),
        });
    }
    let lock = inventory::acquire_sync_lock(repo)?;
    inventory::sync_tracking_changes(repo, store, ex, &lock, named.clone())?;
    let mut pending = inventory::pending_findings(store.conn())?;
    let mut receipts = BTreeMap::new();
    crate::store::load_finding_receipts(store.conn(), &mut receipts)?;
    receipts.retain(|path, _| pending.contains_key(path));
    let session = serde_json::to_string(&(call.agent, call.session_id))?;
    let mut expected = HashMap::new();
    for (file, content) in &intent.proposed_contents {
        if let Some(path) = repo.relative_or_uncreated(file)? {
            expected.insert(path, <[u8; 32]>::from(Sha256::digest(content.as_bytes())));
        }
    }
    let mut conflict = false;
    let mut inspect_list: Vec<String> = named.iter().cloned().collect();
    inspect_list.extend(
        pending
            .keys()
            .filter(|path| {
                receipts
                    .get(*path)
                    .map_or(inspect_unnamed, |(_, writer, _)| writer == &session)
            })
            .cloned(),
    );
    let after = inventory::analyze_working_tree_paths(repo, store.conn(), ex, &inspect_list)?;
    let live: BTreeSet<String> = pending
        .values()
        .flatten()
        .cloned()
        .chain(after.iter().map(ProposedFinding::identity))
        .collect();
    let delivered = delivered_findings(store, call.context, &live)?;
    let mut filtered = Vec::new();
    let mut unclaimed = BTreeSet::new();
    let mut verified = HashMap::new();
    for finding in after {
        let direct = named.contains(&finding.path);
        let always_reported = direct
            && matches!(
                finding.kind,
                FindingKind::Alias { .. }
                    | FindingKind::TypeAssertion { .. }
                    | FindingKind::ReExport { .. }
                    | FindingKind::GlobImport { .. }
                    | FindingKind::IndirectImport { .. }
                    | FindingKind::PassThroughWrapper { .. }
            );
        let chain = match &finding.kind {
            FindingKind::Boundary { chain, .. } => chain.as_slice(),
            FindingKind::Cycle { cycle } => cycle.as_slice(),
            _ => &[],
        };
        let id = finding.identity();
        let origin = std::iter::once(&finding.path)
            .chain(chain)
            .find(|path| pending.get(*path).is_some_and(|ids| ids.contains(&id)));
        if let Some(path) = origin
            && let Some(ids) = pending.get_mut(path)
            && let Some(index) = ids.iter().position(|item| *item == id)
        {
            ids.swap_remove(index);
            if !named.contains(path)
                && !inspect_unnamed
                && !receipts
                    .get(path)
                    .is_some_and(|(_, writer, _)| writer == &session)
            {
                continue;
            }
            let digest = match verified.entry(path.clone()) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let bytes = std::fs::read(repo.root.join(path))?;
                    let indexed: Vec<u8> = store.conn().query_row(
                        "SELECT hash FROM files WHERE path = ?1",
                        [path],
                        |row| row.get(0),
                    )?;
                    if blake3::hash(&bytes).as_bytes() != indexed.as_slice() {
                        anyhow::bail!("file changed during post-edit verification: {path}");
                    }
                    entry.insert(<[u8; 32]>::from(Sha256::digest(bytes)))
                }
            };
            if expected.get(path).is_some_and(|hash| hash != digest) {
                conflict = true;
                continue;
            }
            if let Some((sha, writer, _)) = receipts.get(path) {
                if sha != digest {
                    anyhow::bail!("stale post-edit receipt for {path}");
                }
                if writer != &session && !named.contains(path) && !always_reported {
                    continue;
                }
            } else if named.contains(path)
                && expected.contains_key(path)
                && !call.session_id.trim().is_empty()
                && !call.tool_id.trim().is_empty()
            {
                receipts.insert(
                    path.clone(),
                    (*digest, session.clone(), call.tool_id.into()),
                );
            } else {
                unclaimed.insert(id);
            }
            let explicit = !call.batch && (direct || named.contains(path));
            filtered.push((finding, explicit));
        } else if always_reported {
            filtered.push((finding, !call.batch));
        }
    }

    if filtered.is_empty() && !conflict {
        return Ok(PostEditOutcome {
            block_reason: None,
            diagnostics: Vec::new(),
        });
    }

    let mut keys = Vec::new();
    let mut fresh = Vec::new();
    for (finding, explicit) in filtered {
        let key = finding_key(store.conn(), &finding)?;
        if explicit || call.context.is_empty() || !delivered.contains(&key) {
            keys.push((key, finding.message()));
            fresh.push(finding);
        }
    }
    let filtered = fresh;

    let empty_texts = HashMap::new();
    let diagnostics = findings_to_lsp_diagnostics(repo, &filtered, &empty_texts)?;
    let summary = format_findings_summary(
        if conflict {
            "codemap cannot attribute the current bytes to this operation. The content changed before verification. Findings remain pending."
        } else if filtered
            .iter()
            .any(|finding| unclaimed.contains(&finding.identity()))
        {
            "codemap cannot attribute this opaque operation to a verified path. Unclaimed findings remain pending:"
        } else {
            "codemap post-edit verification found problems:"
        },
        &filtered,
    );
    let divert = format_divert_context(&filtered);
    let combined = match divert {
        Some(extra) => bounded_text(&format!("{summary}\n{extra}"), CONTEXT_LIMIT),
        None => summary,
    };
    store.write(|tx| {
        let mut current = BTreeMap::new();
        crate::store::load_finding_receipts(tx, &mut current)?;
        if current
            .iter()
            .any(|(path, receipt)| receipts.get(path) != Some(receipt))
        {
            anyhow::bail!("finding receipts changed during post-edit verification");
        }
        crate::store::save_finding_receipts(tx, &receipts)?;
        for (key, message) in &keys {
            if !call.context.is_empty() && combined.contains(message) {
                tx.execute(
                    "INSERT OR IGNORE INTO hook_seen(session_id, path) VALUES (?1, ?2)",
                    params![call.context, key],
                )?;
            }
        }
        Ok(())
    })?;
    if filtered.is_empty() && !conflict {
        return Ok(PostEditOutcome {
            block_reason: None,
            diagnostics: Vec::new(),
        });
    }
    Ok(PostEditOutcome {
        block_reason: Some(combined),
        diagnostics,
    })
}

pub fn referenced_repo_files(repo: &Repo, store: &Store, prompt: &str) -> Result<Vec<PathBuf>> {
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
    Ok(super::dedup_paths(candidates))
}

fn first_delivery(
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

pub fn evaluate_prompt_context(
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

pub fn evaluate_subagent_start(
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

pub fn evaluate_non_write_pre_tool(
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
        "Grep" => {
            let decoded: crate::generated::claude_code_tools::GrepInput =
                serde_json::from_value(tool_input.clone())?;
            let pat = decoded.pattern.trim();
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
                    "codemap AST symbol matches for {pat:?} ({} total; prefer ast-codemap symbol_search/file_context over Grep sweeps):",
                    hits.total_hits
                ))
                .chain(lines),
                CONTEXT_LIMIT / 2,
            )))
        }
        "Glob" => {
            let decoded: crate::generated::claude_code_tools::GlobInput =
                serde_json::from_value(tool_input.clone())?;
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
            Ok(Some(bounded(
                std::iter::once(format!(
                    "codemap ranked hubs for Glob {:?} (prefer ast-codemap repo_map for structural discovery):",
                    decoded.pattern
                ))
                .chain(lines),
                CONTEXT_LIMIT / 2,
            )))
        }
        "Agent" => {
            let decoded: crate::generated::claude_code_tools::AgentInput =
                serde_json::from_value(tool_input.clone())?;
            evaluate_prompt_context(repo, store, ex, session_id, &decoded.prompt)
        }
        "AskUserQuestion" => {
            let decoded: crate::generated::claude_code_tools::AskUserQuestionInput =
                serde_json::from_value(tool_input.clone())?;
            let mut prompt_parts = Vec::new();
            for q in &decoded.questions {
                prompt_parts.push(q.header.as_str());
                prompt_parts.push(q.question.as_str());
                for opt in &q.options {
                    prompt_parts.push(opt.label.as_str());
                    prompt_parts.push(opt.description.as_str());
                }
            }
            evaluate_prompt_context(repo, store, ex, session_id, &prompt_parts.join("\n"))
        }
        "Workflow" => {
            let decoded: crate::generated::claude_code_tools::WorkflowInput =
                serde_json::from_value(tool_input.clone())?;
            let mut prompt_parts = Vec::new();
            if let Some(name) = decoded.name.as_deref() {
                prompt_parts.push(name);
            }
            if let Some(path) = decoded.script_path.as_deref() {
                prompt_parts.push(path);
            }
            if let Some(script) = decoded.script.as_deref() {
                prompt_parts.push(script);
            }
            evaluate_prompt_context(repo, store, ex, session_id, &prompt_parts.join("\n"))
        }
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
        "ExitPlanMode" => {
            let dirty = match repo.open_git()? {
                Some(git) => project::working_changes(&git)?,
                None => Vec::new(),
            };
            let ctx = Ctx { repo, store };
            let graph = Graph::load(ctx.store.conn())?;
            let diag = render::structural_diagnostics(&ctx, &graph, None)?;
            let mut lines = vec![format!(
                "codemap pre-execution check: {} import cycles, {} boundary violations, {} unresolved imports, {} dirty files.",
                diag.import_cycles.len(),
                diag.boundary_violations.len(),
                diag.unresolved_imports.len(),
                dirty.len()
            )];
            if !diag.boundary_violations.is_empty() {
                for b in diag.boundary_violations.iter().take(5) {
                    if b.chain.is_empty() {
                        lines.push(format!("- boundary {:?}: {} -> {}", b.rule, b.from, b.to));
                    } else {
                        lines.push(format!("- boundary {:?}: {}", b.rule, b.chain.join(" -> ")));
                    }
                }
            }
            Ok(Some(bounded(lines, CONTEXT_LIMIT / 2)))
        }
        _ => Ok(None),
    }
}

pub fn session_start_summary(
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
            "Prefer the native ast-codemap tools (codemap_repo_map, codemap_file_context, codemap_impact, codemap_symbol_search, codemap_ownership, codemap_diagnostics, codemap_project_info, codemap_check_edits; repo defaults to the active workspace {:?}) {search_fallback} for repository structure, symbol declarations, importers, blast radius, tests, ownership/co-changes, diagnostics, and project commands, and check `codemap_impact` before editing a depended-on file. Every tool reads the live Oxc/tree-sitter AST and oxc_resolver index: `codemap_symbol_search` already includes both top-level declarations and methods of top-level classes (excluding imports/require/call sites), and reports output truncation separately from index coverage. Follow next_cursor and check coverage_complete and diagnostics before concluding absence. Avoid redundant {crosscheck_tools} and {type_fallback}.",
            repo.root.display().to_string()
        ),
        HookAgent::Claude | HookAgent::Codex | HookAgent::Antigravity => format!(
            "Prefer the ast-codemap MCP tools (repo={:?}) {search_fallback} for repository structure, symbol declarations, importers, blast radius, tests, ownership/co-changes, diagnostics, and project commands, and check `impact` before editing a depended-on file: repo_map({{focus?,limit?,repo?}}), file_context({{path,repo?}}), impact({{paths?,base?,repo?}}), symbol_search({{query,kind?,path_prefix?,exported_only?,limit?,repo?}}), ownership({{path_prefix?,repo?}}), diagnostics({{path_prefix?,repo?}}), project_info({{repo?}}), check_edits({{proposed_files?,paths?,repo?}}). Every tool reads the live Oxc/tree-sitter AST and oxc_resolver index: `symbol_search` already includes both top-level declarations and methods of top-level classes (excluding imports/require/call sites), and reports output truncation separately from index coverage. Follow next_cursor and check coverage_complete and diagnostics before concluding absence. Avoid redundant {crosscheck_tools} and {type_fallback}.",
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

pub fn watch_paths_for_repo(repo: &Repo, scan: &inventory::Scan) -> Vec<String> {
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

fn validated_check_path(repo: &Repo, raw: &Path) -> Result<String> {
    let abs = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        repo.root.join(raw)
    };
    repo.relative_or_uncreated(&abs)?.ok_or_else(|| {
        anyhow!(
            "{} is outside repository {}",
            abs.display(),
            repo.root.display()
        )
    })
}

#[derive(Debug, serde::Deserialize, Serialize, schemars::JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum ProposedFileArg {
    Write { path: String, content: String },
    Delete { path: String, content: () },
}

pub fn check_edits_report(
    repo: &Repo,
    store: &Store,
    ex: &Extractors,
    proposed: Vec<ProposedFileArg>,
    paths: &[String],
) -> Result<CheckReport> {
    if !proposed.is_empty() {
        if !paths.is_empty() {
            anyhow::bail!("choose either proposed files or working-tree paths");
        }
        let mut checked_paths = Vec::with_capacity(proposed.len());
        let mut seen = BTreeSet::new();
        let mut writes = Vec::new();
        let mut removed = Vec::new();
        for item in proposed {
            let (path, content) = match item {
                ProposedFileArg::Write { path, content } => (path, Some(content)),
                ProposedFileArg::Delete { path, .. } => (path, None),
            };
            if path.is_empty() || path.ends_with('/') || path.contains('\0') {
                anyhow::bail!("invalid file path {path:?}");
            }
            let rel = validated_check_path(repo, Path::new(&path))?;
            let abs = repo.root.join(&rel);
            if !seen.insert(abs.clone()) {
                anyhow::bail!("duplicate proposed path: {rel}");
            }
            if repo.root.join(&path) != abs {
                anyhow::bail!("redirected proposed path: {path}");
            }
            for parent in Path::new(&rel).ancestors().skip(1) {
                match std::fs::symlink_metadata(repo.root.join(parent)) {
                    Ok(meta) if !meta.is_dir() => anyhow::bail!("invalid parent of {rel}"),
                    Ok(_) => break,
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => return Err(e).with_context(|| format!("checking parent of {rel}")),
                }
            }
            match std::fs::symlink_metadata(&abs) {
                Ok(meta) if !meta.is_file() => anyhow::bail!("not a regular file: {rel}"),
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::NotFound && content.is_some() => {}
                Err(e) => return Err(e).with_context(|| format!("checking proposed path {rel}")),
            }
            match content {
                Some(text) => writes.push((abs, text.into_bytes())),
                None => removed.push(abs),
            }
            checked_paths.push(rel);
        }
        for path in &seen {
            if path.ancestors().skip(1).any(|p| seen.contains(p)) {
                anyhow::bail!("proposed file collides with parent: {}", path.display());
            }
        }
        let analysis = inventory::analyze_proposed_edits(repo, store, ex, &writes, &removed)?;
        let diagnostics =
            findings_to_lsp_diagnostics(repo, &analysis.findings, &analysis.proposed_texts)?;
        let ok = analysis.findings.is_empty();
        let summary = if ok {
            format!("codemap check: ok ({} proposed files)", checked_paths.len())
        } else {
            let base = format_findings_summary("codemap check found problems:", &analysis.findings);
            match format_divert_context(&analysis.findings) {
                Some(divert) => bounded_text(&format!("{base}\n{divert}"), CONTEXT_LIMIT),
                None => base,
            }
        };
        let summary = std::iter::once(summary)
            .chain(analysis.reviews)
            .collect::<Vec<_>>()
            .join("\n");
        return Ok(CheckReport {
            ok,
            checked_paths,
            summary,
            diagnostics,
        });
    }

    let check_paths = if paths.is_empty() {
        match repo.open_git()? {
            Some(git) => project::working_changes(&git)?,
            None => store
                .conn()
                .prepare("SELECT path FROM files WHERE lang IS NOT NULL ORDER BY path")?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?,
        }
    } else {
        paths
            .iter()
            .map(|path| validated_check_path(repo, Path::new(path)))
            .collect::<Result<_>>()?
    };
    let findings = inventory::analyze_working_tree_paths(repo, store.conn(), ex, &check_paths)?;
    let empty_texts = HashMap::new();
    let diagnostics = findings_to_lsp_diagnostics(repo, &findings, &empty_texts)?;
    let ok = findings.is_empty();
    let summary = if ok {
        format!("codemap check: ok ({} paths)", check_paths.len())
    } else {
        let base = format_findings_summary("codemap check found problems:", &findings);
        match format_divert_context(&findings) {
            Some(divert) => bounded_text(&format!("{base}\n{divert}"), CONTEXT_LIMIT),
            None => base,
        }
    };
    let summary = std::iter::once(summary)
        .chain(inventory::cohesion::indexed_reviews(
            repo,
            store.conn(),
            ex,
            &check_paths,
        )?)
        .collect::<Vec<_>>()
        .join("\n");
    Ok(CheckReport {
        ok,
        checked_paths: check_paths,
        summary,
        diagnostics,
    })
}

pub fn repo_watch_paths_for_cwd(cwd: &str, ex: &Extractors) -> Result<Vec<String>> {
    match super::configured(cwd)? {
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
