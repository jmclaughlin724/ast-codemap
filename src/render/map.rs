use std::collections::{BTreeMap, HashSet};

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension};

use super::{Ctx, DEFAULT_MAX_CHARS, MapFile, Page, RepoMap, path_filter, under};
use crate::{
    analysis::imports::is_unresolved_import, facts::ImportKind, graph::Graph, project, repo::Lang,
};

fn skeleton(conn: &Connection, id: i64) -> Result<String> {
    {
        let mut stmt = conn.prepare_cached("SELECT text FROM skeletons WHERE file_id = ?1")?;
        if let Some(s) = stmt.query_row([id], |r| r.get::<_, String>(0)).optional()? {
            return Ok(s);
        }
    }
    let mut stmt = conn.prepare_cached(
        "SELECT signature, exported FROM symbols WHERE file_id = ?1 ORDER BY line",
    )?;
    let mut all: Vec<String> = Vec::new();
    let mut exported: Vec<String> = Vec::new();
    let mut rows = stmt.query([id])?;
    while let Some(r) = rows.next()? {
        let signature: String = r.get(0)?;
        if r.get::<_, bool>(1)? {
            exported.push(signature.clone());
        }
        all.push(signature);
    }
    Ok(if exported.is_empty() { all } else { exported }.join("\n"))
}

fn cut_to_fit(file: MapFile, budget: usize) -> Result<Option<MapFile>> {
    let full = file.skeleton;
    let lines: Vec<&str> = full.lines().collect();
    let mut cut = MapFile {
        skeleton: String::new(),
        truncated: true,
        ..file
    };
    let mut fits = |k: usize| -> Result<bool> {
        cut.skeleton = lines[..k].join("\n");
        Ok(serde_json::to_string(&cut)?.chars().count() <= budget)
    };
    if lines.len() < 2 || !fits(1)? {
        return Ok(None);
    }
    let (mut lo, mut hi) = (1, lines.len());
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if fits(mid)? {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    fits(lo)?;
    Ok(Some(cut))
}

fn trim_skeleton(skel: String, cap: usize) -> (String, bool) {
    if skel.chars().count() <= cap {
        return (skel, false);
    }
    let mut out = String::new();
    let mut used = 0usize;
    for line in skel.lines() {
        let len = line.chars().count();
        let extra = if out.is_empty() { len } else { len + 1 };
        if used + extra > cap {
            if out.is_empty() {
                out = line.chars().take(cap).collect();
            }
            return (out, true);
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
        used += extra;
    }
    (out, false)
}

struct MapRow {
    id: i64,
    path: String,
    lang: Lang,
    rank: f64,
}

fn diagnostics_counts(
    ctx: &Ctx<'_>,
    graph: &Graph,
    include: &impl Fn(&str) -> bool,
) -> Result<(usize, usize, usize)> {
    let import_cycles = graph
        .cycles()
        .into_iter()
        .filter(|c| c.iter().any(|p| include(p)))
        .count();
    let mut boundary_violations = 0usize;
    let mut unresolved_imports = 0usize;
    let mut stmt = ctx.store.conn().prepare(
        "SELECT f.path, i.target, i.kind, i.external, tf.id
         FROM imports i
         JOIN files f ON f.id = i.src
         LEFT JOIN files tf ON tf.path = i.target",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let from: String = r.get(0)?;
        if !include(&from) {
            continue;
        }
        let target: Option<String> = r.get(1)?;
        let kind: ImportKind = r.get(2)?;
        let external: bool = r.get(3)?;
        let target_indexed: Option<i64> = r.get(4)?;
        match target {
            Some(to) if target_indexed.is_some() => {
                boundary_violations += ctx
                    .repo
                    .config
                    .violated_rules(&from, &to, kind.is_type_only())
                    .len();
            }
            Some(_) if is_unresolved_import(kind) => {
                unresolved_imports += 1;
            }
            None if !external && is_unresolved_import(kind) => {
                unresolved_imports += 1;
            }
            _ => {}
        }
    }
    if ctx.repo.config.has_transitive_boundaries() {
        boundary_violations += graph
            .transitive_boundary_violations(&ctx.repo.config)
            .into_iter()
            .filter(|v| include(&v.from))
            .count();
    }
    Ok((import_cycles, boundary_violations, unresolved_imports))
}

pub(super) fn build_repo_map(
    ctx: &Ctx<'_>,
    focus: &[String],
    limit: Option<usize>,
    max_chars: Option<usize>,
) -> Result<RepoMap> {
    let max = max_chars.unwrap_or(DEFAULT_MAX_CHARS);
    let graph = Graph::load(ctx.store.conn())?;
    let focus: Vec<String> = focus
        .iter()
        .map(|f| path_filter(ctx.repo, f))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    let in_focus = |p: &str| focus.is_empty() || focus.iter().any(|f| under(p, Some(f)));
    let seeds: Vec<usize> = if focus.is_empty() {
        Vec::new()
    } else {
        (0..graph.len())
            .filter(|&i| in_focus(&graph.paths[i]))
            .collect()
    };
    if !focus.is_empty() && seeds.is_empty() {
        bail!("no indexed file is under {}", focus.join(", "));
    }
    let ranks = graph.rank(&seeds, &ctx.repo.config.pagerank)?;
    let rank_of = |p: &str| graph.node(p).map_or(0.0, |i| ranks[i]);
    let entry_points: Vec<String> = project::entry_point_files(ctx.repo, ctx.store)?
        .into_iter()
        .filter(|p| in_focus(p))
        .collect();
    let entry_set: HashSet<String> = entry_points.iter().cloned().collect();
    let mut rows: Vec<MapRow> = Vec::new();
    {
        let mut stmt = ctx.store.conn().prepare(
            "SELECT id, path, lang FROM files WHERE lang IS NOT NULL AND generated = 0 AND parsed = 1",
        )?;
        let mut q = stmt.query([])?;
        while let Some(r) = q.next()? {
            let path: String = r.get(1)?;
            if !in_focus(&path) {
                continue;
            }
            rows.push(MapRow {
                id: r.get(0)?,
                rank: rank_of(&path),
                path,
                lang: r.get(2)?,
            });
        }
    }
    let mut unparsed_files: usize = 0;
    let mut unparsed_reasons: BTreeMap<String, usize> = BTreeMap::new();
    {
        let mut stmt = ctx.store.conn().prepare(
            "SELECT path, coalesce(unparsed_reason, 'parse error') FROM files WHERE lang IS NOT NULL AND parsed = 0",
        )?;
        let mut q = stmt.query([])?;
        while let Some(r) = q.next()? {
            let path: String = r.get(0)?;
            if in_focus(&path) {
                unparsed_files += 1;
                let reason: String = r.get(1)?;
                *unparsed_reasons.entry(reason).or_insert(0) += 1;
            }
        }
    }
    rows.sort_by(|a, b| b.rank.total_cmp(&a.rank).then_with(|| a.path.cmp(&b.path)));
    let (import_cycles, boundary_violations, unresolved_imports) =
        diagnostics_counts(ctx, &graph, &in_focus)?;
    let mut map = RepoMap {
        root: ctx.repo.root.display().to_string(),
        focus,
        indexed_files: rows.len(),
        unparsed_files,
        unparsed_reasons,
        entry_points,
        files: Vec::new(),
        omitted_files: 0,
        page: Page::load(ctx)?,
        truncated: false,
        import_cycles,
        boundary_violations,
        unresolved_imports,
    };
    if limit == Some(0) {
        bail!("limit must be positive");
    }
    let (offset, revision) = Page::position(ctx, &map, rows.len())?;
    map.page.totals.insert("files".into(), rows.len());
    map.page.omitted.insert("files".into(), rows.len());
    let bounded_budget = max < usize::MAX;
    let cap_per_file = rows.len() > 1 && limit != Some(1) && bounded_budget;
    let per_file_skel_max = (max / 8).clamp(500, 1_200);
    map.omitted_files = rows.len();
    let mut used = serde_json::to_string(&map)?.chars().count();
    if rows.is_empty() && used > max {
        map.page.required_max_chars = Some(used);
    }
    for row in &rows[offset..] {
        if limit.is_some_and(|l| map.files.len() >= l) {
            break;
        }
        let raw_skel = skeleton(ctx.store.conn(), row.id)?;
        let (skel, pre_truncated) = if cap_per_file {
            trim_skeleton(raw_skel, per_file_skel_max)
        } else {
            (raw_skel, false)
        };
        let node = graph.node(&row.path);
        let importers = node.map_or(0, |n| graph.propagating_dependents_of(n).len());
        let transitive_dependents = if importers == 0 {
            0
        } else {
            node.map_or(0, |n| graph.reverse_reachable(&[n]).len())
        };
        let file = MapFile {
            rank: row.rank,
            importers,
            transitive_dependents,
            entry_point: entry_set.contains(row.path.as_str()),
            path: row.path.clone(),
            lang: row.lang.to_string(),
            skeleton: skel,
            truncated: pre_truncated,
        };
        if bounded_budget {
            let comma = usize::from(!map.files.is_empty());
            let size = serde_json::to_string(&file)?.chars().count() + comma;
            let end = offset + map.files.len() + 1;
            let reserve = if end < rows.len() {
                revision.len() + rows.len().to_string().len() + 1
            } else {
                0
            };
            if used + size + reserve > max {
                let avail = max.saturating_sub(used + reserve + comma);
                if let Some(cut) = cut_to_fit(file, avail)? {
                    map.files.push(cut);
                } else if map.files.is_empty() {
                    map.page.required_max_chars = Some(used + size + reserve);
                }
                break;
            }
            used += size;
        }
        map.files.push(file);
    }
    map.omitted_files = rows.len() - map.files.len();
    map.page.omitted.insert("files".into(), map.omitted_files);
    map.truncated = map.omitted_files > 0 || map.files.iter().any(|f| f.truncated);
    let end = offset + map.files.len();
    if end > offset && end < rows.len() {
        map.page.next_cursor = Some(format!("{revision}:{end}"));
    }
    Ok(map)
}
