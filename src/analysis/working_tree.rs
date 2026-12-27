use super::{
    Analysis,
    duplicates::{BaselineSymbols, SymbolChecks, symbol_kind_conflict_bucket},
    findings::{FindingKind, ProposedFinding},
    imports::file_problems,
    indirections::{ImportOwnership, db_forwarders, db_imports, db_indirections},
    is_dedicated_test_path,
};
use crate::{
    facts::{Symbol, SymbolKind},
    inventory::workspace::build_js_workspaces_from_db,
    lang::{Extractors, js, tags},
    repo::{Lang, Repo},
};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

struct WorkingFileMeta {
    file_id: i64,
    lang: Option<Lang>,
    parsed: bool,
    unparsed_reason: Option<String>,
    generated: bool,
}

fn head_symbols_for_path(
    repo: &Repo,
    head_tree: Option<&gix::Tree<'_>>,
    ex: &Extractors,
    js_workspaces: &HashMap<String, js::WorkspacePkg>,
    rel: &str,
    lang: Lang,
    worker: &mut tags::Worker,
) -> Result<BaselineSymbols> {
    let Some(tree) = head_tree else {
        return Ok(BaselineSymbols::default());
    };
    let Some(entry) = tree.lookup_entry_by_path(Path::new(rel))? else {
        return Ok(BaselineSymbols::default());
    };
    let obj = entry.object()?;
    let bytes = obj.data.as_slice();
    let abs = repo.root.join(rel);
    let x = ex.extract(repo, lang, &abs, bytes, js_workspaces, worker)?;
    let family = lang.family();
    let mut baseline = BaselineSymbols::default();
    for sym in x.symbols {
        if sym.test_only {
            continue;
        }
        if sym.exported {
            let bucket = symbol_kind_conflict_bucket(sym.kind, family);
            baseline
                .names
                .insert((sym.name.to_ascii_lowercase(), bucket));
        }
        if !sym.body_hash.is_empty() {
            baseline.body_hashes.insert(sym.body_hash);
        }
    }
    Ok(baseline)
}

fn check_indexed_file(
    conn: &Connection,
    repo: &Repo,
    rel: &str,
    ownership: &ImportOwnership<'_>,
    findings: &mut Vec<ProposedFinding>,
) -> Result<Option<(i64, Lang)>> {
    let row: Option<WorkingFileMeta> = conn
        .query_row(
            "SELECT id, lang, parsed, unparsed_reason, generated FROM files WHERE path = ?1",
            [rel],
            |r| {
                Ok(WorkingFileMeta {
                    file_id: r.get(0)?,
                    lang: r.get(1)?,
                    parsed: r.get(2)?,
                    unparsed_reason: r.get(3)?,
                    generated: r.get(4)?,
                })
            },
        )
        .optional()?;
    let Some(WorkingFileMeta {
        file_id,
        lang: Some(lang),
        parsed,
        unparsed_reason,
        generated,
    }) = row
    else {
        return Ok(None);
    };
    if !parsed {
        findings.push(ProposedFinding {
            path: rel.to_owned(),
            line: 1,
            kind: FindingKind::ParseError {
                reason: unparsed_reason.unwrap_or_else(|| "unparseable source".to_string()),
            },
        });
        return Ok(None);
    }
    {
        let mut stmt =
            conn.prepare("SELECT line, reason FROM parse_errors WHERE file_id = ?1 ORDER BY line")?;
        let mut rows = stmt.query([file_id])?;
        while let Some(r) = rows.next()? {
            findings.push(ProposedFinding {
                path: rel.to_owned(),
                line: r.get(0)?,
                kind: FindingKind::ParseError { reason: r.get(1)? },
            });
        }
    }
    findings.extend(
        file_problems(conn, repo, rel)?
            .into_iter()
            .map(|lp| lp.finding(rel)),
    );
    let imports = db_imports(conn, file_id)?;
    findings.extend(ownership.check(
        rel,
        &imports,
        &db_indirections(conn, file_id)?,
        &db_forwarders(conn, file_id)?,
    )?);
    Ok((!generated && !is_dedicated_test_path(rel)).then_some((file_id, lang)))
}

fn check_indexed_symbols(
    conn: &Connection,
    file_id: i64,
    rel: &str,
    lang: Lang,
    mut checks: SymbolChecks<'_>,
    findings: &mut Vec<ProposedFinding>,
) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "SELECT name, kind, line, exported, test_only, signature, body_hash
             FROM symbols
             WHERE file_id = ?1
             ORDER BY line, name",
    )?;
    let mut rows = stmt.query([file_id])?;
    while let Some(r) = rows.next()? {
        let name: String = r.get(0)?;
        let kind_str: String = r.get(1)?;
        let kind: SymbolKind = kind_str.parse()?;
        let line: u32 = r.get(2)?;
        let exported: bool = r.get(3)?;
        let test_only: bool = r.get(4)?;
        let signature: String = r.get(5)?;
        let body_hash: String = r.get(6)?;
        let sym = Symbol {
            name,
            kind,
            line,
            end_line: line,
            exported,
            test_only,
            signature,
            body_hash,
        };
        checks.check(rel, lang, &sym, findings)?;
    }
    Ok(())
}

pub fn analyze_working_tree_paths(
    repo: &Repo,
    conn: &Connection,
    ex: &Extractors,
    paths: &[String],
    baseline_commit_id: Option<gix::ObjectId>,
    deleted_paths: &[String],
) -> Result<Vec<ProposedFinding>> {
    let mut target_set: HashSet<String> = paths
        .iter()
        .filter(|p| Lang::from_path(Path::new(p)).is_some())
        .cloned()
        .collect();
    let deleted_stems: Vec<String> = deleted_paths
        .iter()
        .filter(|p| Lang::from_path(Path::new(p)).is_some())
        .filter_map(|p| {
            Path::new(p)
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_owned)
        })
        .collect();
    if !deleted_stems.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT f.path, i.specifier
             FROM imports i
             JOIN files f ON f.id = i.src
             WHERE i.target IS NULL AND i.external = 0",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let caller: String = row.get(0)?;
            let specifier: String = row.get(1)?;
            if deleted_stems.iter().any(|stem| {
                specifier == *stem
                    || specifier.ends_with(&format!("/{stem}"))
                    || specifier.ends_with(&format!("::{stem}"))
                    || specifier.ends_with(&format!(".{stem}"))
                    || specifier.contains(&format!("/{stem}."))
            }) {
                target_set.insert(caller);
            }
        }
    }
    if target_set.is_empty() {
        return Ok(Vec::new());
    }
    let lookup = Analysis::load(repo, conn)?;
    let graph = &lookup.graph;
    let has_js = target_set.iter().any(|p| {
        matches!(
            Lang::from_path(Path::new(p)),
            Some(Lang::TypeScript | Lang::JavaScript)
        )
    });
    let js_workspaces = if has_js {
        build_js_workspaces_from_db(&repo.root, conn)?
    } else {
        HashMap::new()
    };

    let mut findings = Vec::new();
    let mut sorted_paths: Vec<String> = target_set.iter().cloned().collect();
    sorted_paths.sort();
    let git = repo.open_git()?;
    let head_commit = match (baseline_commit_id, &git) {
        (Some(id), Some(git)) => Some(git.find_commit(id)?),
        (Some(_), None) => anyhow::bail!("baseline commit requires a git repository"),
        (None, Some(git)) => {
            let mut head_ref = git.head()?;
            match head_ref.try_peel_to_id()? {
                Some(id) => Some(id.object()?.peel_to_commit()?),
                None => None,
            }
        }
        (None, None) => None,
    };
    let head_tree = match &head_commit {
        Some(commit) => Some(commit.tree()?),
        None => None,
    };
    let mut head_worker = tags::Worker::default();
    let no_exclusions = HashSet::new();
    let import_ownership = ImportOwnership::new(conn, &lookup, &no_exclusions, &[]);
    for rel in &sorted_paths {
        let Some((file_id, lang)) =
            check_indexed_file(conn, repo, rel, &import_ownership, &mut findings)?
        else {
            continue;
        };
        let head = head_symbols_for_path(
            repo,
            head_tree.as_ref(),
            ex,
            &js_workspaces,
            rel,
            lang,
            &mut head_worker,
        )?;
        let self_only: HashSet<String> = std::iter::once(rel.clone()).collect();
        let checks = SymbolChecks {
            repo,
            conn,
            lookup: &lookup,
            excluded: &self_only,
            baseline: head,
            peers: None,
        };
        check_indexed_symbols(conn, file_id, rel, lang, checks, &mut findings)?;
    }

    for cycle in graph.cycles() {
        if let Some(anchor) = cycle.iter().find(|p| target_set.contains(*p)) {
            findings.push(ProposedFinding {
                path: anchor.clone(),
                line: 1,
                kind: FindingKind::Cycle { cycle },
            });
        }
    }

    if repo.config.has_transitive_boundaries() {
        for v in graph.transitive_boundary_violations(&repo.config) {
            if v.chain.iter().any(|p| target_set.contains(p)) {
                findings.push(ProposedFinding {
                    path: v.from,
                    line: v.line,
                    kind: FindingKind::Boundary {
                        rule: v.rule,
                        target: v.to,
                        chain: v.chain,
                    },
                });
            }
        }
    }

    Ok(findings)
}
