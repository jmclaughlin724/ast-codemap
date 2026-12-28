use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path},
};

use anyhow::{Result, bail};
use rusqlite::params;

use super::{
    CoupledPair, Ctx, DEFAULT_MAX_CHARS, Dependent, FileOwnership, Impact, Ownership, Page,
    ProjectInfo, SymbolHit, SymbolHits, context::test_files, path_filter, under,
};
use crate::{
    facts::SymbolKind,
    graph::Graph,
    history::{self, Developer},
    inventory::discovery::select_paths,
    owners::CodeOwners,
    project,
};

pub(super) fn build_symbol_search(
    ctx: &Ctx<'_>,
    query: &str,
    kind: Option<SymbolKind>,
    path_prefix: Option<&str>,
    exported_only: bool,
    limit: Option<usize>,
    max_chars: Option<usize>,
) -> Result<SymbolHits> {
    let q = query.trim();
    if q.is_empty() {
        bail!("query must not be empty");
    }
    let kind = kind.map(<&'static str>::from);
    let prefix = path_prefix
        .map(|p| path_filter(ctx.repo, p))
        .transpose()?
        .flatten();
    let pre = prefix.as_deref();
    let map = |r: &rusqlite::Row<'_>| {
        Ok(SymbolHit {
            path: r.get(0)?,
            name: r.get(1)?,
            kind: r.get(2)?,
            line: r.get(3)?,
            exported: r.get(4)?,
            generated: r.get(5)?,
            signature: r.get(6)?,
        })
    };
    let mut hits: Vec<SymbolHit> = if q.chars().count() >= 3 {
        let phrase = format!("\"{}\"", q.replace('"', "\"\""));
        let mut stmt = ctx.store.conn().prepare(
            "SELECT f.path, s.name, s.kind, s.line, s.exported, f.generated, s.signature
             FROM symbols_fts JOIN symbols s ON s.id = symbols_fts.rowid JOIN files f ON f.id = s.file_id
             WHERE symbols_fts MATCH ?1 AND (?2 IS NULL OR s.kind = ?2) AND (?3 = 0 OR s.exported = 1)
             ORDER BY f.generated ASC, lower(s.name) = lower(?4) DESC, s.exported DESC, bm25(symbols_fts), f.path, s.line",
        )?;
        stmt.query_map(params![phrase, kind, i32::from(exported_only), q], map)?
            .collect::<rusqlite::Result<_>>()?
    } else {
        let like = format!(
            "%{}%",
            q.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let mut stmt = ctx.store.conn().prepare(
            "SELECT f.path, s.name, s.kind, s.line, s.exported, f.generated, s.signature
             FROM symbols s JOIN files f ON f.id = s.file_id
             WHERE s.name LIKE ?1 ESCAPE '\\' AND (?2 IS NULL OR s.kind = ?2) AND (?3 = 0 OR s.exported = 1)
             ORDER BY f.generated ASC, lower(s.name) = lower(?4) DESC, s.exported DESC, length(s.name), f.path, s.line",
        )?;
        stmt.query_map(params![like, kind, i32::from(exported_only), q], map)?
            .collect::<rusqlite::Result<_>>()?
    };
    if pre.is_some() {
        hits.retain(|h| under(&h.path, pre));
    }
    let total_hits = hits.len();
    let mut out = SymbolHits {
        query: q.to_string(),
        total_hits,
        hits,
        page: Page::load(ctx)?,
        truncated: false,
    };
    let full = serde_json::to_string(&out)?;
    out.truncated = out.page.fit(
        ctx,
        full,
        max_chars.unwrap_or(DEFAULT_MAX_CHARS),
        limit,
        &mut [("hits", &mut out.hits)],
    )?;
    Ok(out)
}

pub(super) fn build_impact(
    ctx: &Ctx<'_>,
    paths: &[String],
    base: Option<&str>,
    max_chars: Option<usize>,
) -> Result<Impact> {
    if let Some(b) = base
        && !paths.is_empty()
    {
        bail!(
            "base {b} applies only without paths: it adds the commits since the merge base to the uncommitted changes, and paths name the change instead"
        );
    }
    let mut changed: BTreeSet<String> = BTreeSet::new();
    if paths.is_empty() {
        if let Some(git) = ctx.repo.open_git()? {
            changed.extend(project::working_changes(&git)?);
            if let Some(b) = base {
                changed.extend(project::changes_since(&git, b)?);
            }
        } else if base.is_some() {
            bail!("impact --base requires a git repository");
        }
    } else {
        for p in paths {
            if p.is_empty() || Path::new(p).components().any(|c| c == Component::ParentDir) {
                bail!("invalid impact path {p:?}: use a path inside the work tree without `..`");
            }
            changed.extend(select_paths(ctx.repo, ctx.store.conn(), Path::new(p))?);
        }
    }
    let graph = Graph::load(ctx.store.conn())?;
    let seeds: Vec<usize> = changed.iter().filter_map(|p| graph.node(p)).collect();
    let mut reach = graph.reverse_reachable(&seeds);
    reach.sort_by(|a, b| {
        a.depth
            .cmp(&b.depth)
            .then_with(|| graph.paths[a.node].cmp(&graph.paths[b.node]))
    });
    let dependents: Vec<Dependent> = reach
        .iter()
        .map(|r| Dependent {
            path: graph.paths[r.node].clone(),
            depth: r.depth,
        })
        .collect();
    let known_tests = test_files(ctx)?;
    let tests: BTreeSet<String> = changed
        .iter()
        .chain(dependents.iter().map(|d| &d.path))
        .filter(|p| known_tests.contains(p.as_str()))
        .cloned()
        .collect();
    let owners = CodeOwners::load(&ctx.repo.root)?;
    let reviewers: BTreeSet<String> = changed
        .iter()
        .filter_map(|p| owners.as_ref()?.owners_of(p))
        .flat_map(|o| o.owners)
        .collect();
    let total_dependents = dependents.len();
    let direct_dependents = dependents.iter().filter(|d| d.depth == 1).count();
    let tests_vec: Vec<String> = tests.into_iter().collect();
    let total_tests = tests_vec.len();
    let mut out = Impact {
        base: base.map(str::to_string),
        selection_complete: seeds.len() == changed.len(),
        changed_not_indexed: changed
            .iter()
            .filter(|p| graph.node(p).is_none())
            .cloned()
            .collect(),
        changed: changed.into_iter().collect(),
        total_dependents,
        direct_dependents,
        dependents,
        total_tests,
        tests: tests_vec,
        reviewers: reviewers.into_iter().collect(),
        page: Page::load(ctx)?,
        truncated: false,
    };
    let full = serde_json::to_string(&out)?;
    out.truncated = out.page.fit(
        ctx,
        full,
        max_chars.unwrap_or(DEFAULT_MAX_CHARS),
        None,
        &mut [
            ("changed", &mut out.changed),
            ("changed_not_indexed", &mut out.changed_not_indexed),
            ("dependents", &mut out.dependents),
            ("tests", &mut out.tests),
            ("reviewers", &mut out.reviewers),
        ],
    )?;
    Ok(out)
}

pub(super) fn build_ownership(
    ctx: &Ctx<'_>,
    prefix: Option<&str>,
    max_chars: Option<usize>,
) -> Result<Ownership> {
    let conn = ctx.store.conn();
    let max = max_chars.unwrap_or(DEFAULT_MAX_CHARS);
    let prefix = prefix
        .map(|p| path_filter(ctx.repo, p))
        .transpose()?
        .flatten();
    let owners = CodeOwners::load(&ctx.repo.root)?;
    let mut files = Vec::new();
    {
        let mut stmt = conn.prepare(
            "WITH top_author AS (
                 SELECT path, author, revs,
                        ROW_NUMBER() OVER (PARTITION BY path ORDER BY revs DESC, author ASC) AS rn
                 FROM author_revs
             )
             SELECT f.path, f.generated, coalesce(r.revs, 0) AS total_revs, ta.author, ta.revs
             FROM files f
             LEFT JOIN file_revs r ON r.path = f.path
             LEFT JOIN top_author ta ON ta.path = f.path AND ta.rn = 1
             ORDER BY total_revs DESC, f.path",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let path: String = r.get(0)?;
            if !under(&path, prefix.as_deref()) {
                continue;
            }
            let total_revs: i64 = r.get(2)?;
            let author: Option<String> = r.get(3)?;
            let author_revs: Option<i64> = r.get(4)?;
            let main_developer = match (author, author_revs) {
                (Some(name), Some(revisions)) if total_revs > 0 => Some(Developer {
                    name,
                    revisions,
                    total_revisions: total_revs,
                    ownership: revisions * 100 / total_revs,
                }),
                _ => None,
            };
            files.push(FileOwnership {
                codeowners: owners.as_ref().and_then(|o| o.owners_of(&path)),
                main_developer,
                generated: r.get(1)?,
                revisions: total_revs,
                path,
            });
        }
    }
    let c = &ctx.repo.config.coupling;
    let mut couplings: Vec<CoupledPair> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT p.a, p.b, p.shared, ra.small_revs, rb.small_revs FROM pair_revs p
             JOIN files fa ON fa.path = p.a
             JOIN files fb ON fb.path = p.b
             JOIN file_revs ra ON ra.path = p.a
             JOIN file_revs rb ON rb.path = p.b
             WHERE p.shared >= ?1",
        )?;
        let mut rows = stmt.query([i64::from(c.min_shared_revs)])?;
        while let Some(r) = rows.next()? {
            let a: String = r.get(0)?;
            let b: String = r.get(1)?;
            if !under(&a, prefix.as_deref()) && !under(&b, prefix.as_deref()) {
                continue;
            }
            let revisions = history::PairRevisions {
                shared: r.get(2)?,
                revs_a: r.get(3)?,
                revs_b: r.get(4)?,
            };
            if let Some(strength) = history::Strength::of(&revisions, c) {
                couplings.push(CoupledPair { a, b, strength });
            }
        }
    }
    couplings.sort_by(|x, y| {
        x.strength
            .strongest_first(&y.strength)
            .then_with(|| x.a.cmp(&y.a))
            .then_with(|| x.b.cmp(&y.b))
    });
    let mut out = Ownership {
        path_prefix: prefix,
        codeowners_file: owners.map(|o| o.file),
        files,
        couplings,
        page: Page::load(ctx)?,
        truncated: false,
    };
    let full = serde_json::to_string(&out)?;
    out.truncated = out.page.fit(
        ctx,
        full,
        max,
        None,
        &mut [("files", &mut out.files), ("couplings", &mut out.couplings)],
    )?;
    Ok(out)
}

pub(super) fn build_project_info(ctx: &Ctx<'_>, max_chars: Option<usize>) -> Result<ProjectInfo> {
    let languages: BTreeMap<String, i64> = ctx
        .store
        .conn()
        .prepare("SELECT lang, count(*) FROM files WHERE lang IS NOT NULL GROUP BY lang")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let other_files: i64 =
        ctx.store
            .conn()
            .query_row("SELECT count(*) FROM files WHERE lang IS NULL", [], |r| {
                r.get(0)
            })?;
    let mut out = ProjectInfo {
        root: ctx.repo.root.display().to_string(),
        config_path: ctx.repo.config.source_path.display().to_string(),
        readiness_reason: if ctx.repo.config.source_path
            == ctx.repo.root.join(crate::repo::CONFIG_FILE)
        {
            "Shared repository policy loaded. It takes precedence over private configuration."
        } else {
            "Private configuration loaded. No shared policy is present."
        }
        .to_string(),
        git: project::git_state(ctx.repo)?,
        languages,
        other_files,
        manifests: project::manifests(ctx.repo, ctx.store)?,
        page: Page::load(ctx)?,
        truncated: false,
    };
    for manifest in &out.manifests {
        if let Some(error) = &manifest.error {
            out.page.coverage_complete = false;
            out.page
                .index_notes
                .push(format!("{}: {error}", manifest.path));
        }
    }
    let full = serde_json::to_string(&out)?;
    out.truncated = out.page.fit(
        ctx,
        full,
        max_chars.unwrap_or(DEFAULT_MAX_CHARS),
        None,
        &mut [
            ("manifests", &mut out.manifests),
            ("git.changed_files", &mut out.git.changed_files),
        ],
    )?;
    Ok(out)
}
