use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
};

use anyhow::Result;
use sha2::{Digest, Sha256};

use crate::{
    analysis::{
        findings::{FindingKind, ProposedFinding},
        proposed::analyze_proposed_edits,
        working_tree::analyze_working_tree_paths,
    },
    hooks::{
        CONTEXT_LIMIT, bounded, bounded_text, is_config_file,
        shell::ShellProblem,
        write_intent::{IntentProblem, WriteIntent},
    },
    inventory::{self, discovery::select_paths},
    lang::Extractors,
    lsp::build_diagnostic,
    repo::{Config, Repo},
    store::{Store, delivered_findings, finding_key},
};

use super::{
    PostEditCall, PostEditOutcome, PreEditOutcome,
    context_notes::{first_delivery, pre_edit_notes_batch},
    divert::{findings_to_lsp_diagnostics, format_divert_context, format_findings_summary},
};

pub(super) fn evaluate_invalid_config_pre_edit(
    message: &str,
    intent: &WriteIntent,
) -> PreEditOutcome {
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

pub(super) fn evaluate_pre_edit(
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
                IntentProblem::Shell(ShellProblem::ParseError { .. }) => {
                    ("codemap/shell-parse-error", repo.root.clone())
                }
                IntentProblem::Shell(ShellProblem::UnresolvedEffects { .. }) => {
                    ("codemap/unresolved-shell-effects", repo.root.clone())
                }
                IntentProblem::Shell(ShellProblem::DynamicWriteTarget { .. }) => {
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
            let mut removed = BTreeSet::new();
            for path in &intent.removed_paths {
                if path == &repo.root {
                    return Ok(PreEditOutcome {
                        deny_reason: Some(
                            "codemap: cannot remove the configured repository root".into(),
                        ),
                        context: None,
                        diagnostics: Vec::new(),
                    });
                }
                let paths = match select_paths(repo, store.conn(), path) {
                    Ok(paths) => paths,
                    Err(error) => {
                        return Ok(PreEditOutcome {
                            deny_reason: Some(format!("codemap: unresolved removal: {error:#}")),
                            context: None,
                            diagnostics: Vec::new(),
                        });
                    }
                };
                removed.insert(path.clone());
                removed.extend(paths.into_iter().map(|rel| repo.root.join(rel)));
            }
            for (path, _) in &proposed_bytes {
                if let Some(rel) = repo.relative_or_uncreated(path)? {
                    removed.remove(&repo.root.join(rel));
                }
            }
            let removed: Vec<_> = removed.into_iter().collect();
            let analysis = match analyze_proposed_edits(repo, store, ex, &proposed_bytes, &removed)
            {
                Ok(analysis) => analysis,
                Err(error) => {
                    return Ok(PreEditOutcome {
                        deny_reason: Some(bounded_text(
                            &format!("codemap: cannot verify proposed changes: {error:#}"),
                            CONTEXT_LIMIT,
                        )),
                        ..Default::default()
                    });
                }
            };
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

pub(super) fn evaluate_post_edit(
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
    inventory::sync_tracking_changes(
        repo,
        store,
        ex,
        &lock,
        inventory::Refresh::Incremental(named.clone()),
    )?;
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
    let after = analyze_working_tree_paths(repo, store.conn(), ex, &inspect_list, None, &[])?;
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
        let key = finding_key(store.conn(), &finding.path, &finding.identity())?;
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
                    rusqlite::params![call.context, key],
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
