use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt,
    path::{Component, Path},
};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    analysis::{
        imports::is_unresolved_import,
        indirections::{indexed_indirect_imports, indexed_pass_through_wrappers},
    },
    facts::{ImportKind, SymbolKind},
    graph::Graph,
    history::{self, Coupled, Developer},
    inventory::{
        discovery::select_paths,
        index_notes,
        workspace::{cached_jest_configs, cached_workspaces},
    },
    lang::js::JestMatcher,
    owners::{CodeOwners, Owned, OwnersError},
    project::{self, GitState, ManifestInfo},
    repo::{Lang, Repo, rel_string},
    store::Store,
};

pub const DEFAULT_MAX_CHARS: usize = 50_000;

pub struct Ctx<'a> {
    pub repo: &'a Repo,
    pub store: &'a Store,
}

pub fn normalize_path(repo: &Repo, input: &str) -> Result<Option<String>> {
    let p = Path::new(input);
    if p.is_absolute() {
        repo.relative(p)
    } else {
        Ok(rel_string(p))
    }
}

fn path_filter(repo: &Repo, input: &str) -> Result<Option<String>> {
    let p = Path::new(input);
    let whole = if p.is_absolute() {
        dunce::canonicalize(p).is_ok_and(|c| c == repo.root)
    } else {
        p.components().all(|c| c == Component::CurDir)
    };
    if whole {
        return Ok(None);
    }
    normalize_path(repo, input)?.map(Some).with_context(|| {
        format!(
            "{input} is not a path inside {} (give a path relative to the work-tree root, without `..`, or an absolute path inside it)",
            repo.root.display()
        )
    })
}

fn under(path: &str, prefix: Option<&str>) -> bool {
    match prefix
        .map(|p| p.trim_end_matches('/'))
        .filter(|p| !p.is_empty())
    {
        None => true,
        Some(p) => {
            path == p
                || path
                    .strip_prefix(p)
                    .is_some_and(|rest| rest.starts_with('/'))
        }
    }
}

trait Shrink {
    fn sizes(&self) -> Result<Vec<usize>>;
    fn retain_page(&mut self, start: usize, count: usize);
}

impl<T: Serialize> Shrink for Vec<T> {
    fn sizes(&self) -> Result<Vec<usize>> {
        self.iter()
            .map(|v| Ok(serde_json::to_string(v)?.chars().count()))
            .collect()
    }
    fn retain_page(&mut self, start: usize, count: usize) {
        self.truncate(start + count);
        self.drain(..start);
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct Page {
    #[schemars(
        description = "No known index notes, unparsed sources or recovered syntax errors across the configured work tree. Independent of page size."
    )]
    pub coverage_complete: bool,
    pub index_notes: Vec<String>,
    pub unparsed_count: usize,
    pub parse_error_count: usize,
    #[schemars(description = "Matching rows in each paged list across all pages.")]
    pub totals: BTreeMap<String, usize>,
    #[schemars(description = "Matching rows absent from this page, including earlier pages.")]
    pub omitted: BTreeMap<String, usize>,
    #[schemars(
        description = "Repeat the same query with this cursor to continue. A changed snapshot requires restarting."
    )]
    pub next_cursor: Option<String>,
    #[schemars(
        description = "When no row fits, retry this page with at least this many characters using the CLI if necessary."
    )]
    pub required_max_chars: Option<usize>,
}

impl Page {
    fn load(ctx: &Ctx<'_>) -> Result<Self> {
        let conn = ctx.store.conn();
        let index_notes = index_notes(conn)?;
        let (unparsed_count, parse_error_count) = conn.query_row(
            "SELECT count(*), (SELECT count(*) FROM parse_errors) FROM files WHERE lang IS NOT NULL AND parsed = 0",
            [], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        )?;
        let unparsed_count = usize::try_from(unparsed_count)?;
        let parse_error_count = usize::try_from(parse_error_count)?;
        Ok(Self {
            coverage_complete: index_notes.is_empty()
                && unparsed_count == 0
                && parse_error_count == 0,
            index_notes,
            unparsed_count,
            parse_error_count,
            totals: BTreeMap::new(),
            omitted: BTreeMap::new(),
            next_cursor: None,
            required_max_chars: None,
        })
    }

    fn position(ctx: &Ctx<'_>, query: impl Serialize, count: usize) -> Result<(usize, String)> {
        let mut digest = blake3::Hasher::new();
        serde_json::to_writer(&mut digest, &(&ctx.repo.root, &ctx.repo.config, query))?;
        let mut stmt = ctx
            .store
            .conn()
            .prepare("SELECT path, hash, mtime_ns, size, extractor FROM files ORDER BY path")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            digest.update(row.get_ref(0)?.as_str()?.as_bytes());
            digest.update(&[0]);
            digest.update(row.get_ref(1)?.as_blob()?);
            digest.update(&row.get::<_, i64>(2)?.to_le_bytes());
            digest.update(&row.get::<_, i64>(3)?.to_le_bytes());
            if let Some(extractor) = row.get_ref(4)?.as_str_or_null()? {
                digest.update(extractor.as_bytes());
            }
        }
        let revision = digest.finalize().to_hex().to_string();
        let Some(cursor) = &ctx.repo.query_cursor else {
            return Ok((0, revision));
        };
        let (token, offset) = cursor.split_once(':').context("invalid cursor")?;
        let start: usize = offset.parse().context("invalid cursor offset")?;
        if token != revision || start == 0 || start >= count {
            bail!("stale or invalid cursor: restart the query against the current index");
        }
        Ok((start, revision))
    }

    fn fit(
        &mut self,
        ctx: &Ctx<'_>,
        full: String,
        max: usize,
        limit: Option<usize>,
        lists: &mut [(&str, &mut dyn Shrink)],
    ) -> Result<bool> {
        if limit == Some(0) {
            bail!("limit must be positive");
        }
        let original = serde_json::to_string(self)?.chars().count();
        let mut header = full.chars().count() - original;
        let mut sizes = Vec::new();
        let mut count = 0;
        for (name, list) in lists.iter() {
            let lengths = list.sizes()?;
            count += lengths.len();
            header -= lengths.iter().sum::<usize>() + lengths.len().saturating_sub(1);
            self.totals.insert((*name).to_string(), lengths.len());
            sizes.push(lengths);
        }
        self.omitted.clone_from(&self.totals);
        let metadata = serde_json::to_string(self)?.chars().count();
        let total = full.chars().count() + metadata - original;
        if ctx.repo.query_cursor.is_none() && total <= max && limit.is_none_or(|n| n >= count) {
            self.omitted.values_mut().for_each(|n| *n = 0);
            return Ok(false);
        }
        let (start, revision) = Self::position(ctx, full, count)?;
        let reserve = revision.len() + count.to_string().len() + 1;
        let mut used = header + metadata;
        let mut skip = start;
        let mut end = start;
        let mut stopped = false;
        for ((name, list), lengths) in lists.iter_mut().zip(sizes) {
            let first = skip.min(lengths.len());
            skip -= first;
            let mut take = 0;
            for size in &lengths[first..] {
                if stopped || limit.is_some_and(|n| end - start >= n) {
                    break;
                }
                let next = used + size + usize::from(take > 0);
                let required = if end + 1 == count {
                    next
                } else {
                    next + reserve
                };
                if required > max {
                    if end == start {
                        self.required_max_chars = Some(required);
                    }
                    stopped = true;
                    break;
                }
                used = next;
                end += 1;
                take += 1;
            }
            self.omitted
                .insert((*name).to_string(), lengths.len() - take);
            list.retain_page(first, take);
        }
        if end < count && end > start {
            self.next_cursor = Some(format!("{revision}:{end}"));
        } else if count == 0 && used > max {
            self.required_max_chars = Some(used);
        }
        Ok(start > 0 || end < count)
    }
}

impl fmt::Display for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.coverage_complete {
            writeln!(
                f,
                "Incomplete index coverage ({} unparsed files, {} recovered errors)",
                self.unparsed_count, self.parse_error_count
            )?;
        }
        list(f, "index notes", &self.index_notes)?;
        for (name, omitted) in &self.omitted {
            if *omitted > 0 {
                writeln!(
                    f,
                    "{name}: {} total, {omitted} omitted on this page",
                    self.totals[name]
                )?;
            }
        }
        if let Some(cursor) = &self.next_cursor {
            writeln!(f, "Continue with --cursor {cursor}")?;
        }
        if let Some(required) = self.required_max_chars {
            writeln!(f, "Retry this page with --max-chars {required}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct MapFile {
    pub path: String,
    #[schemars(
        description = "Weighted PageRank of the file in the import graph (personalized to `focus` when given)."
    )]
    pub rank: f64,
    #[schemars(
        description = "Files that directly depend on this file (propagating import edges)."
    )]
    pub importers: usize,
    #[schemars(
        description = "Files that depend on this file at any depth (propagating import edges)."
    )]
    pub transitive_dependents: usize,
    pub lang: String,
    #[schemars(
        description = "True when a manifest declares this file as a repository entry point (bin, lib, main, exports)."
    )]
    pub entry_point: bool,
    #[schemars(
        description = "Declaration skeleton (clean TypeScript `.d.ts` or structural exported declarations)."
    )]
    pub skeleton: String,
    #[schemars(
        description = "The skeleton was cut at a line boundary to fit the file or response budget."
    )]
    pub truncated: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct RepoMap {
    pub root: String,
    pub focus: Vec<String>,
    #[schemars(description = "Files in the map scope (parsed, non-generated source files).")]
    pub indexed_files: usize,
    #[schemars(
        description = "Indexed source files in scope that failed to parse and are excluded from the map."
    )]
    pub unparsed_files: usize,
    #[schemars(
        description = "Counts of unparsed source files in scope grouped by failure reason (`flow`, `syntax error`, ...)."
    )]
    pub unparsed_reasons: BTreeMap<String, usize>,
    #[schemars(
        description = "Manifest-declared entry-point files (bin/lib/main/exports) in scope."
    )]
    pub entry_points: Vec<String>,
    pub files: Vec<MapFile>,
    #[schemars(description = "Ranked files left out to stay under `limit` or `max_chars`.")]
    pub omitted_files: usize,
    #[serde(flatten)]
    pub page: Page,
    pub truncated: bool,
    pub import_cycles: usize,
    pub boundary_violations: usize,
    pub unresolved_imports: usize,
}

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

pub fn repo_map(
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

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct Dep {
    pub path: String,
    pub kind: String,
    pub line: u32,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct UnresolvedImport {
    pub path: String,
    pub specifier: String,
    pub line: u32,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct IndirectionOut {
    pub path: String,
    pub line: u32,
    #[schemars(description = "`re_export`, `glob_import`, `alias` or `type_assertion`.")]
    pub kind: String,
    #[schemars(description = "Original name, `*` for every export, or the assertion kind.")]
    pub name: String,
    pub specifier: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct IndirectImportOut {
    pub path: String,
    pub line: u32,
    #[schemars(description = "Imported name that `target` does not declare.")]
    pub name: String,
    #[schemars(description = "Module the import resolves to.")]
    pub target: String,
    #[schemars(
        description = "`path:line` of each module that declares `name`; the import must name one of them."
    )]
    pub declared_in: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct PassThroughWrapperOut {
    pub path: String,
    pub line: u32,
    #[schemars(description = "Exported name of the wrapper.")]
    pub name: String,
    #[schemars(description = "Binding the wrapper forwards to.")]
    pub callee: String,
    #[schemars(description = "Module that owns `callee`; callers must import it from there.")]
    pub target: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct UnparsedFile {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[schemars(
    description = "A syntax error the parser recovered from in a file that was otherwise indexed."
)]
pub struct ParseErrorOut {
    pub path: String,
    #[schemars(description = "1-based line of the error.")]
    pub line: u32,
    #[schemars(description = "The parser's error message.")]
    pub reason: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct SymbolOut {
    pub name: String,
    pub kind: String,
    pub line: u32,
    pub exported: bool,
    pub signature: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct FileContext {
    pub path: String,
    #[schemars(
        description = "Parsed language (`typescript`, `javascript`, `rust`, `python`, `go`), or `None` for tracked\nnon-AST work-tree files (SQL, docs, glossaries, configs, schemas, assets)."
    )]
    pub lang: Option<String>,
    #[schemars(description = "Nearest manifest of the file's ecosystem.")]
    pub package: Option<String>,
    #[schemars(
        description = "Marked `linguist-generated` or `linguist-vendored` in .gitattributes."
    )]
    pub generated: bool,
    pub parsed: bool,
    #[schemars(
        description = "Why parsing failed when `parsed` is false (`flow`, `syntax error`, `non-utf8`)."
    )]
    pub unparsed_reason: Option<String>,
    pub imports: Vec<Dep>,
    pub external_imports: Vec<String>,
    pub unresolved_imports: Vec<UnresolvedImport>,
    #[schemars(
        description = "Files that import this file directly (may be truncated to fit `max_chars`)."
    )]
    pub dependents: Vec<Dep>,
    #[schemars(description = "Total direct importers before truncation.")]
    pub direct_dependents: usize,
    #[schemars(
        description = "Files that depend on this file at any depth (propagating dependency edges)."
    )]
    pub transitive_dependents: usize,
    #[schemars(
        description = "Test files that depend on this file at any depth (propagating dependency edges), or this\nfile itself when it is a test file or contains inline tests."
    )]
    pub tests: Vec<String>,
    pub codeowners: Option<Owned>,
    pub main_developer: Option<Developer>,
    #[schemars(description = "Non-merge commits touching the file.")]
    pub revisions: i64,
    #[schemars(
        description = "Files that change in the same commits (code-maat logical coupling, including non-code files)."
    )]
    pub co_changes: Vec<Coupled>,
    #[schemars(description = "Definitions in this file (may be truncated to fit `max_chars`).")]
    pub symbols: Vec<SymbolOut>,
    #[schemars(description = "Total definitions in this file before truncation.")]
    pub total_symbols: usize,
    #[serde(flatten)]
    pub page: Page,
    pub truncated: bool,
}

fn test_files(ctx: &Ctx<'_>) -> Result<HashSet<String>> {
    let mut out: HashSet<String> = ctx
        .store
        .conn()
        .prepare("SELECT path FROM files WHERE has_tests = 1")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let jest_configs = cached_jest_configs(ctx.store.conn())?;
    if !jest_configs.is_empty() {
        let mut matchers: Vec<JestMatcher> = jest_configs
            .iter()
            .map(JestMatcher::new)
            .collect::<Result<_>>()?;
        matchers.sort_by(|a, b| {
            b.root()
                .len()
                .cmp(&a.root().len())
                .then_with(|| a.root().cmp(b.root()))
        });
        let candidates: Vec<String> = ctx
            .store
            .conn()
            .prepare("SELECT path FROM files WHERE lang IN (?1, ?2) AND has_tests = 0")?
            .query_map(params![Lang::TypeScript, Lang::JavaScript], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        out.extend(candidates.into_iter().filter(|path| {
            if let Some(owner) = matchers.iter().find(|m| m.covers_root(path)) {
                owner.selects(path)
            } else {
                matchers
                    .iter()
                    .any(|m| m.covers_any_configured_root(path) && m.selects(path))
            }
        }));
    }
    for w in cached_workspaces(ctx.store.conn())? {
        for p in &w.packages {
            for t in &p.targets {
                if t.is_test()
                    && let Ok(rel) = t.src_path.as_std_path().strip_prefix(&ctx.repo.root)
                    && let Some(s) = rel_string(rel)
                {
                    out.insert(s);
                }
            }
        }
    }
    Ok(out)
}

struct IndexedFile {
    id: i64,
    lang: Option<Lang>,
    package: Option<String>,
    generated: bool,
    parsed: bool,
    unparsed_reason: Option<String>,
    has_tests: bool,
}

pub struct BatchContext {
    pub graph: Graph,
    pub known_tests: HashSet<String>,
    pub codeowners: Option<CodeOwners>,
}

impl BatchContext {
    pub fn load(ctx: &Ctx<'_>) -> Result<BatchContext> {
        Ok(BatchContext {
            graph: Graph::load(ctx.store.conn())?,
            known_tests: test_files(ctx)?,
            codeowners: CodeOwners::load(&ctx.repo.root)?,
        })
    }
}

pub fn file_context(ctx: &Ctx<'_>, path: &str, max_chars: Option<usize>) -> Result<FileContext> {
    let batch = BatchContext::load(ctx)?;
    file_context_with_batch(ctx, &batch, path, max_chars)
}

pub fn file_context_with_batch(
    ctx: &Ctx<'_>,
    batch: &BatchContext,
    path: &str,
    max_chars: Option<usize>,
) -> Result<FileContext> {
    let rel = normalize_path(ctx.repo, path)?
        .with_context(|| format!("{path} is not inside {}", ctx.repo.root.display()))?;
    let conn = ctx.store.conn();
    let file: Option<IndexedFile> = conn
        .query_row(
            "SELECT id, lang, package, generated, parsed, unparsed_reason, has_tests FROM files WHERE path = ?1",
            [&rel],
            |r| {
                Ok(IndexedFile {
                    id: r.get(0)?,
                    lang: r.get(1)?,
                    package: r.get(2)?,
                    generated: r.get(3)?,
                    parsed: r.get(4)?,
                    unparsed_reason: r.get(5)?,
                    has_tests: r.get(6)?,
                })
            },
        )
        .optional()?;
    let Some(IndexedFile {
        id,
        lang,
        package,
        generated,
        parsed,
        unparsed_reason,
        has_tests,
    }) = file
    else {
        bail!(
            "{rel} is not in the index (path does not exist or is excluded by gitignore / .codemap.toml)"
        )
    };
    let mut imports = Vec::new();
    let mut external = BTreeSet::new();
    let mut unresolved = Vec::new();
    let mut seen = HashSet::new();
    {
        let mut stmt = conn.prepare(
            "SELECT i.specifier, i.target, i.kind, i.line, i.external, tf.id
             FROM imports i
             LEFT JOIN files tf ON tf.path = i.target
             WHERE i.src = ?1
             ORDER BY i.line, i.specifier",
        )?;
        let mut rows = stmt.query([id])?;
        while let Some(r) = rows.next()? {
            let specifier: String = r.get(0)?;
            let target: Option<String> = r.get(1)?;
            let kind: ImportKind = r.get(2)?;
            let line: u32 = r.get(3)?;
            let ext: bool = r.get(4)?;
            let target_indexed: Option<i64> = r.get(5)?;
            match target {
                Some(t) if target_indexed.is_some() => {
                    if seen.insert(t.clone()) {
                        imports.push(Dep {
                            path: t,
                            kind: kind.to_string(),
                            line,
                        });
                    }
                }
                Some(_) if is_unresolved_import(kind) => unresolved.push(UnresolvedImport {
                    path: rel.clone(),
                    specifier,
                    line,
                }),
                None if ext => {
                    external.insert(specifier);
                }
                None if is_unresolved_import(kind) => unresolved.push(UnresolvedImport {
                    path: rel.clone(),
                    specifier,
                    line,
                }),
                _ => {}
            }
        }
    }
    let mut dependents = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT s.path, i.kind, i.line FROM imports i JOIN files s ON s.id = i.src WHERE i.target = ?1 ORDER BY s.path, i.line",
        )?;
        let mut seen = HashSet::new();
        let mut rows = stmt.query([&rel])?;
        while let Some(r) = rows.next()? {
            let kind: ImportKind = r.get(1)?;
            if !kind.propagates() {
                continue;
            }
            let p: String = r.get(0)?;
            if p != rel && seen.insert(p.clone()) {
                dependents.push(Dep {
                    path: p,
                    kind: kind.to_string(),
                    line: r.get(2)?,
                });
            }
        }
    }
    let reach = batch
        .graph
        .node(&rel)
        .map(|n| batch.graph.reverse_reachable(&[n]))
        .unwrap_or_default();
    let mut tests: BTreeSet<String> = reach
        .iter()
        .map(|r| batch.graph.paths[r.node].clone())
        .filter(|p| batch.known_tests.contains(p))
        .collect();
    if has_tests || batch.known_tests.contains(&rel) {
        tests.insert(rel.clone());
    }
    let symbols = {
        let mut stmt = conn.prepare(
            "SELECT name, kind, line, exported, signature FROM symbols WHERE file_id = ?1 ORDER BY line, name",
        )?;
        stmt.query_map([id], |r| {
            Ok(SymbolOut {
                name: r.get(0)?,
                kind: r.get(1)?,
                line: r.get(2)?,
                exported: r.get(3)?,
                signature: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let codeowners = batch.codeowners.as_ref().and_then(|c| c.owners_of(&rel));
    let direct_dependents = dependents.len();
    let total_symbols = symbols.len();
    let mut out = FileContext {
        path: rel.clone(),
        lang: lang.map(|l| l.to_string()),
        package,
        generated,
        parsed,
        unparsed_reason,
        imports,
        external_imports: external.into_iter().collect(),
        unresolved_imports: unresolved,
        dependents,
        direct_dependents,
        transitive_dependents: reach.len(),
        tests: tests.into_iter().collect(),
        codeowners,
        main_developer: history::main_developer(conn, &rel)?,
        revisions: history::revisions(conn, &rel)?,
        co_changes: history::coupled(conn, &rel, &ctx.repo.config.coupling)?,
        symbols,
        total_symbols,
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
            ("symbols", &mut out.symbols),
            ("dependents", &mut out.dependents),
            ("imports", &mut out.imports),
            ("tests", &mut out.tests),
            ("co_changes", &mut out.co_changes),
            ("external_imports", &mut out.external_imports),
            ("unresolved_imports", &mut out.unresolved_imports),
        ],
    )?;
    Ok(out)
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct SymbolHit {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub line: u32,
    pub exported: bool,
    pub generated: bool,
    pub signature: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct SymbolHits {
    pub query: String,
    #[schemars(
        description = "Total matching declarations before `limit` or `max_chars` truncation."
    )]
    pub total_hits: usize,
    pub hits: Vec<SymbolHit>,
    #[serde(flatten)]
    pub page: Page,
    pub truncated: bool,
}

pub fn symbol_search(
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

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct Dependent {
    pub path: String,
    #[schemars(description = "Import distance from the nearest changed file.")]
    pub depth: u32,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct Impact {
    #[schemars(description = "Revision the change set was compared with, if any.")]
    pub base: Option<String>,
    pub changed: Vec<String>,
    #[schemars(
        description = "All selected paths have graph nodes, before pagination. Check coverage_complete separately for index health."
    )]
    pub selection_complete: bool,
    #[schemars(
        description = "Selected paths with no graph node (including missing files and directories without indexed descendants). Counts exclude these paths."
    )]
    pub changed_not_indexed: Vec<String>,
    #[schemars(
        description = "Total files depending on `changed` at any depth (before truncation)."
    )]
    pub total_dependents: usize,
    #[schemars(
        description = "Files directly importing `changed` (depth == 1, before truncation)."
    )]
    pub direct_dependents: usize,
    pub dependents: Vec<Dependent>,
    #[schemars(description = "Total covering test files (before truncation).")]
    pub total_tests: usize,
    #[schemars(
        description = "Test files among the changed files and their dependents (including files with inline tests)."
    )]
    pub tests: Vec<String>,
    #[schemars(description = "CODEOWNERS owners of the changed files.")]
    pub reviewers: Vec<String>,
    #[serde(flatten)]
    pub page: Page,
    pub truncated: bool,
}

pub fn impact(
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

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct FileOwnership {
    pub path: String,
    pub generated: bool,
    pub revisions: i64,
    pub codeowners: Option<Owned>,
    pub main_developer: Option<Developer>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct CoupledPair {
    pub a: String,
    pub b: String,
    #[serde(flatten)]
    pub strength: history::Strength,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct Ownership {
    pub path_prefix: Option<String>,
    pub codeowners_file: Option<String>,
    #[schemars(description = "Files by revision count, most changed first (code-maat hotspots).")]
    pub files: Vec<FileOwnership>,
    #[schemars(
        description = "Logically coupled file pairs (including non-code files), strongest first."
    )]
    pub couplings: Vec<CoupledPair>,
    #[serde(flatten)]
    pub page: Page,
    pub truncated: bool,
}

pub fn ownership(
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

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct BoundaryViolation {
    pub rule: String,
    pub from: String,
    pub to: String,
    pub line: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(
        description = "Hop chain (`[from, ..., to]`) when the violation comes from a `transitive = true` boundary rule; omitted for direct 1-hop imports."
    )]
    pub chain: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct Diagnostics {
    pub path_prefix: Option<String>,
    #[schemars(
        description = "Load-time import cycles (type-only imports, `import()`, and Rust `mod` edges excluded)."
    )]
    pub import_cycles: Vec<Vec<String>>,
    pub boundary_violations: Vec<BoundaryViolation>,
    #[schemars(
        description = "Internal imports (relative JS/TS, TS path aliases, Python relative, Go intra-module) that do\nnot resolve to a file."
    )]
    pub unresolved_imports: Vec<UnresolvedImport>,
    #[schemars(
        description = "Re-exports (`export … from`, `export *`, `export { imported }`, `export default imported`,\nTypeScript `export import` and `export =`, CommonJS `module.exports = require(…)`, Rust `pub use`\nand `pub extern crate`) and glob imports (`import * as`, Rust `use …::*`, Python `from … import *`,\nGo `import .`). `PreToolUse`, `PostToolUse` and `codemap check` deny each one in a file they\ncheck."
    )]
    pub indirections: Vec<IndirectionOut>,
    #[schemars(
        description = "Imports of a name from a module that does not declare it, so the module passes on another\nmodule's declaration: a JS/TS module that does not export it, or a Rust or Python module that\nbinds it only through its own import. `PreToolUse`, `PostToolUse` and `codemap check` deny each\none in a file they check."
    )]
    pub indirect_imports: Vec<IndirectImportOut>,
    #[schemars(
        description = "Exported JS/TS functions whose body only forwards their parameters, in order, to an imported\nor module-level binding, and exported top-level aliases of a module-level binding. `PreToolUse`,\n`PostToolUse` and `codemap check` deny each one in a file they check."
    )]
    pub pass_through_wrappers: Vec<PassThroughWrapperOut>,
    #[schemars(description = "Source files that failed to parse (`parsed = 0`), with the reason.")]
    pub unparsed_files: Vec<UnparsedFile>,
    #[schemars(
        description = "Syntax errors the parser recovered from, in files that were otherwise indexed."
    )]
    pub parse_errors: Vec<ParseErrorOut>,
    pub codeowners_errors: Vec<OwnersError>,
    #[serde(flatten)]
    pub page: Page,
    pub truncated: bool,
}

pub struct StructuralDiagnostics {
    pub import_cycles: Vec<Vec<String>>,
    pub boundary_violations: Vec<BoundaryViolation>,
    pub unresolved_imports: Vec<UnresolvedImport>,
    pub unparsed_files: Vec<UnparsedFile>,
}

pub fn structural_diagnostics(
    ctx: &Ctx<'_>,
    graph: &Graph,
    pre: Option<&str>,
) -> Result<StructuralDiagnostics> {
    let conn = ctx.store.conn();
    let import_cycles: Vec<Vec<String>> = graph
        .cycles()
        .into_iter()
        .filter(|c| c.iter().any(|p| under(p, pre)))
        .collect();
    let mut boundary_violations = Vec::new();
    let mut unresolved_imports = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT f.path, i.specifier, i.target, i.kind, i.line, i.external, tf.id
             FROM imports i
             JOIN files f ON f.id = i.src
             LEFT JOIN files tf ON tf.path = i.target
             ORDER BY f.path, i.line",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let from: String = r.get(0)?;
            if !under(&from, pre) {
                continue;
            }
            let specifier: String = r.get(1)?;
            let target: Option<String> = r.get(2)?;
            let kind: ImportKind = r.get(3)?;
            let line: u32 = r.get(4)?;
            let external: bool = r.get(5)?;
            let target_indexed: Option<i64> = r.get(6)?;
            match target {
                Some(to) if target_indexed.is_some() => {
                    for rule in ctx
                        .repo
                        .config
                        .violated_rules(&from, &to, kind.is_type_only())
                    {
                        boundary_violations.push(BoundaryViolation {
                            rule: rule.to_string(),
                            from: from.clone(),
                            to: to.clone(),
                            line,
                            chain: Vec::new(),
                        });
                    }
                }
                Some(_) if is_unresolved_import(kind) => {
                    unresolved_imports.push(UnresolvedImport {
                        path: from,
                        specifier,
                        line,
                    });
                }
                None if !external && is_unresolved_import(kind) => {
                    unresolved_imports.push(UnresolvedImport {
                        path: from,
                        specifier,
                        line,
                    });
                }
                _ => {}
            }
        }
    }
    if ctx.repo.config.has_transitive_boundaries() {
        for v in graph.transitive_boundary_violations(&ctx.repo.config) {
            if under(&v.from, pre) {
                boundary_violations.push(BoundaryViolation {
                    rule: v.rule,
                    from: v.from,
                    to: v.to,
                    line: v.line,
                    chain: v.chain,
                });
            }
        }
        boundary_violations.sort_by(|a, b| {
            a.from
                .cmp(&b.from)
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.rule.cmp(&b.rule))
                .then_with(|| a.to.cmp(&b.to))
                .then_with(|| a.chain.cmp(&b.chain))
        });
    }
    let mut unparsed_files = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT path, coalesce(unparsed_reason, 'parse error') FROM files WHERE lang IS NOT NULL AND parsed = 0 ORDER BY path",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let path: String = r.get(0)?;
            if under(&path, pre) {
                unparsed_files.push(UnparsedFile {
                    path,
                    reason: r.get(1)?,
                });
            }
        }
    }
    Ok(StructuralDiagnostics {
        import_cycles,
        boundary_violations,
        unresolved_imports,
        unparsed_files,
    })
}

pub fn diagnostics(
    ctx: &Ctx<'_>,
    shared_graph: Option<&Graph>,
    prefix: Option<&str>,
    max_chars: Option<usize>,
) -> Result<Diagnostics> {
    let conn = ctx.store.conn();
    let prefix = prefix
        .map(|p| path_filter(ctx.repo, p))
        .transpose()?
        .flatten();
    let pre = prefix.as_deref();
    let owned_graph;
    let graph = match shared_graph {
        Some(g) => g,
        None => {
            owned_graph = Graph::load(conn)?;
            &owned_graph
        }
    };
    let StructuralDiagnostics {
        import_cycles,
        boundary_violations,
        unresolved_imports,
        unparsed_files,
    } = structural_diagnostics(ctx, graph, pre)?;
    let mut indirections = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT f.path, x.line, x.kind, x.name, x.specifier
             FROM indirections x
             JOIN files f ON f.id = x.file_id
             ORDER BY f.path, x.line, x.name",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let path: String = r.get(0)?;
            if under(&path, pre) {
                indirections.push(IndirectionOut {
                    path,
                    line: r.get(1)?,
                    kind: r.get(2)?,
                    name: r.get(3)?,
                    specifier: r.get(4)?,
                });
            }
        }
    }
    let indirect_imports: Vec<IndirectImportOut> = indexed_indirect_imports(conn)?
        .into_iter()
        .filter(|x| under(&x.path, pre))
        .map(|x| IndirectImportOut {
            path: x.path,
            line: x.line,
            name: x.name,
            target: x.target,
            declared_in: x.declared_in,
        })
        .collect();
    let pass_through_wrappers: Vec<PassThroughWrapperOut> = indexed_pass_through_wrappers(conn)?
        .into_iter()
        .filter(|x| under(&x.path, pre))
        .map(|x| PassThroughWrapperOut {
            path: x.path,
            line: x.line,
            name: x.name,
            callee: x.callee,
            target: x.target,
        })
        .collect();
    let mut parse_errors = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT f.path, e.line, e.reason FROM parse_errors e JOIN files f ON f.id = e.file_id ORDER BY f.path, e.line",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let path: String = r.get(0)?;
            if under(&path, pre) {
                parse_errors.push(ParseErrorOut {
                    path,
                    line: r.get(1)?,
                    reason: r.get(2)?,
                });
            }
        }
    }
    let mut out = Diagnostics {
        path_prefix: prefix,
        import_cycles,
        boundary_violations,
        unresolved_imports,
        indirections,
        indirect_imports,
        pass_through_wrappers,
        unparsed_files,
        parse_errors,
        codeowners_errors: CodeOwners::load(&ctx.repo.root)?
            .map(|c| c.errors)
            .unwrap_or_default(),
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
            ("unparsed_files", &mut out.unparsed_files),
            ("parse_errors", &mut out.parse_errors),
            ("unresolved_imports", &mut out.unresolved_imports),
            ("indirections", &mut out.indirections),
            ("indirect_imports", &mut out.indirect_imports),
            ("pass_through_wrappers", &mut out.pass_through_wrappers),
            ("boundary_violations", &mut out.boundary_violations),
            ("import_cycles", &mut out.import_cycles),
            ("codeowners_errors", &mut out.codeowners_errors),
        ],
    )?;
    Ok(out)
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct ProjectInfo {
    pub root: String,
    pub config_path: String,
    pub readiness_reason: String,
    pub git: GitState,
    pub languages: BTreeMap<String, i64>,
    #[schemars(
        description = "Non-ignored work-tree files without an AST extractor (docs, glossaries, configs, assets),\ntracked for `file_context`, `ownership`, `impact`, and `PreEdit`."
    )]
    pub other_files: i64,
    pub manifests: Vec<ManifestInfo>,
    #[serde(flatten)]
    pub page: Page,
    pub truncated: bool,
}

pub fn project_info(ctx: &Ctx<'_>, max_chars: Option<usize>) -> Result<ProjectInfo> {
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

fn list(f: &mut fmt::Formatter<'_>, title: &str, items: &[String]) -> fmt::Result {
    if !items.is_empty() {
        writeln!(f, "{title}:")?;
        for i in items {
            writeln!(f, "  {i}")?;
        }
    }
    Ok(())
}

fn dominant_dir_prefix(paths: &[&str]) -> Option<String> {
    if paths.len() < 4 {
        return None;
    }
    let threshold = (paths.len() * 6).div_ceil(10);
    let mut prefix_segs: Vec<&str> = Vec::new();
    loop {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for &p in paths {
            let mut segs = p.split('/');
            let mut ok = true;
            for &want in &prefix_segs {
                if segs.next() != Some(want) {
                    ok = false;
                    break;
                }
            }
            if !ok {
                continue;
            }
            if let Some(next) = segs.next()
                && segs.next().is_some()
            {
                *counts.entry(next).or_insert(0) += 1;
            }
        }
        let best = counts.into_iter().max_by_key(|&(_, c)| c);
        match best {
            Some((seg, count)) if count >= threshold => prefix_segs.push(seg),
            _ => break,
        }
    }
    let joined = prefix_segs.join("/");
    (joined.len() >= 15).then_some(joined)
}

fn single_line_sig(sig: &str) -> String {
    let mut out = String::with_capacity(sig.len().min(200));
    let mut in_space = false;
    for ch in sig.trim().chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

impl fmt::Display for RepoMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.root)?;
        if !self.focus.is_empty() {
            write!(f, " [focus: {}]", self.focus.join(", "))?;
        }
        write!(f, ": {} parsed files", self.indexed_files)?;
        if self.unparsed_files > 0 {
            if self.unparsed_reasons.is_empty() {
                write!(f, " ({} unparsed)", self.unparsed_files)?;
            } else {
                let breakdown: Vec<String> = self
                    .unparsed_reasons
                    .iter()
                    .map(|(k, v)| format!("{v} {k}"))
                    .collect();
                write!(
                    f,
                    " ({} unparsed: {})",
                    self.unparsed_files,
                    breakdown.join(", ")
                )?;
            }
        }
        writeln!(
            f,
            "; {} import cycles, {} boundary violations, {} unresolved imports",
            self.import_cycles, self.boundary_violations, self.unresolved_imports
        )?;
        if !self.entry_points.is_empty() {
            list(
                f,
                &format!("entry points ({})", self.entry_points.len()),
                &self.entry_points,
            )?;
        }
        for (idx, file) in self.files.iter().enumerate() {
            writeln!(
                f,
                "\n## {}. {} ({}, rank {:.5}, {} direct / {} transitive dependents{}{})",
                idx + 1,
                file.path,
                file.lang,
                file.rank,
                file.importers,
                file.transitive_dependents,
                if file.entry_point {
                    ", entry point"
                } else {
                    ""
                },
                if file.truncated { ", truncated" } else { "" }
            )?;
            for line in file.skeleton.lines() {
                writeln!(f, "  {line}")?;
            }
        }
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for FileContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parse_note = if self.parsed {
            String::new()
        } else if let Some(r) = &self.unparsed_reason {
            format!(", not parsed: {r}")
        } else {
            ", not parsed".to_string()
        };
        writeln!(
            f,
            "{} ({}, {} commits{}{})",
            self.path,
            self.lang.as_deref().unwrap_or("non-code"),
            self.revisions,
            if self.generated { ", generated" } else { "" },
            parse_note
        )?;
        if let Some(p) = &self.package {
            writeln!(f, "package: {p}")?;
        }
        list(
            f,
            &format!("imports ({})", self.imports.len()),
            &self
                .imports
                .iter()
                .map(|d| format!("{} ({}, L{})", d.path, d.kind, d.line))
                .collect::<Vec<_>>(),
        )?;
        if !self.external_imports.is_empty() {
            writeln!(
                f,
                "external imports ({}): {}",
                self.external_imports.len(),
                self.external_imports.join(", ")
            )?;
        }
        list(
            f,
            &format!("unresolved imports ({})", self.unresolved_imports.len()),
            &self
                .unresolved_imports
                .iter()
                .map(|u| format!("{} (L{})", u.specifier, u.line))
                .collect::<Vec<_>>(),
        )?;
        let dep_title = if self.dependents.len() < self.direct_dependents {
            format!(
                "dependents ({} direct [showing {}], {} transitive)",
                self.direct_dependents,
                self.dependents.len(),
                self.transitive_dependents
            )
        } else {
            format!(
                "dependents ({} direct, {} transitive)",
                self.direct_dependents, self.transitive_dependents
            )
        };
        list(
            f,
            &dep_title,
            &self
                .dependents
                .iter()
                .map(|d| format!("{} ({}, L{})", d.path, d.kind, d.line))
                .collect::<Vec<_>>(),
        )?;
        list(f, &format!("tests ({})", self.tests.len()), &self.tests)?;
        if let Some(o) = &self.codeowners {
            writeln!(
                f,
                "codeowners: {} (pattern {})",
                if o.owners.is_empty() {
                    "none".into()
                } else {
                    o.owners.join(" ")
                },
                o.pattern
            )?;
        }
        if let Some(d) = &self.main_developer {
            writeln!(
                f,
                "main developer: {} ({} of {} commits, {}%)",
                d.name, d.revisions, d.total_revisions, d.ownership
            )?;
        }
        list(
            f,
            &format!("changes together with ({})", self.co_changes.len()),
            &self
                .co_changes
                .iter()
                .map(|c| {
                    format!(
                        "{} ({}% of {} commits)",
                        c.path, c.strength.degree, c.strength.average_revisions
                    )
                })
                .collect::<Vec<_>>(),
        )?;
        let sym_title = if self.symbols.len() < self.total_symbols {
            format!(
                "symbols ({} total, showing {})",
                self.total_symbols,
                self.symbols.len()
            )
        } else {
            format!("symbols ({})", self.total_symbols)
        };
        list(
            f,
            &sym_title,
            &self
                .symbols
                .iter()
                .map(|s| {
                    let sig = single_line_sig(&s.signature);
                    if sig.is_empty() {
                        format!(
                            "L{} {} {}{}",
                            s.line,
                            s.kind,
                            s.name,
                            if s.exported { " (exported)" } else { "" }
                        )
                    } else {
                        format!(
                            "L{} {} {}{} — {}",
                            s.line,
                            s.kind,
                            s.name,
                            if s.exported { " (exported)" } else { "" },
                            sig
                        )
                    }
                })
                .collect::<Vec<_>>(),
        )?;
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for SymbolHits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.total_hits == 0 {
            writeln!(f, "no definitions match {:?}", self.query)?;
            return write!(f, "{}", self.page);
        }
        if self.hits.len() < self.total_hits {
            writeln!(
                f,
                "{} symbol declarations matching {:?} (showing {}):",
                self.total_hits,
                self.query,
                self.hits.len()
            )?;
        } else {
            writeln!(
                f,
                "{} symbol declarations matching {:?}:",
                self.total_hits, self.query
            )?;
        }
        for h in &self.hits {
            let sig = single_line_sig(&h.signature);
            if sig.is_empty() {
                writeln!(
                    f,
                    "{}:{} {} {}{}{}",
                    h.path,
                    h.line,
                    h.kind,
                    h.name,
                    if h.exported { " (exported)" } else { "" },
                    if h.generated { " [generated]" } else { "" }
                )?;
            } else {
                writeln!(
                    f,
                    "{}:{} {} {}{}{} — {}",
                    h.path,
                    h.line,
                    h.kind,
                    h.name,
                    if h.exported { " (exported)" } else { "" },
                    if h.generated { " [generated]" } else { "" },
                    sig
                )?;
            }
        }
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for Impact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(b) = &self.base {
            writeln!(f, "compared with {b}")?;
        }
        if !self.selection_complete {
            writeln!(
                f,
                "incomplete impact: dependent counts exclude paths without graph nodes"
            )?;
        }
        if self.changed.is_empty() && self.changed_not_indexed.is_empty() && !self.truncated {
            writeln!(f, "no changes")?;
            return write!(f, "{}", self.page);
        }
        list(
            f,
            &format!("changed ({})", self.changed.len()),
            &self.changed,
        )?;
        list(
            f,
            &format!("changed (not indexed, {})", self.changed_not_indexed.len()),
            &self.changed_not_indexed,
        )?;
        if self.total_dependents > 0 {
            if self.dependents.len() < self.total_dependents {
                writeln!(
                    f,
                    "dependents ({} total, {} direct; showing {}):",
                    self.total_dependents,
                    self.direct_dependents,
                    self.dependents.len()
                )?;
            } else {
                writeln!(
                    f,
                    "dependents ({} total, {} direct):",
                    self.total_dependents, self.direct_dependents
                )?;
            }
            let dep_paths: Vec<&str> = self.dependents.iter().map(|d| d.path.as_str()).collect();
            let base = dominant_dir_prefix(&dep_paths);
            let base_slash = base.as_deref().map(|b| format!("{b}/"));
            if let Some(b) = &base {
                writeln!(f, "  [base: {b}/]")?;
            }
            let mut by_depth: BTreeMap<u32, (Vec<&str>, Vec<&str>)> = BTreeMap::new();
            for d in &self.dependents {
                let entry = by_depth.entry(d.depth).or_default();
                if let Some(bs) = &base_slash
                    && let Some(rel) = d.path.strip_prefix(bs.as_str())
                {
                    entry.0.push(rel);
                } else {
                    entry.1.push(d.path.as_str());
                }
            }
            for (depth, (under_base, other)) in by_depth {
                let total_at_depth = under_base.len() + other.len();
                let mut combined: Vec<String> = Vec::with_capacity(total_at_depth);
                combined.extend(under_base.into_iter().map(str::to_string));
                combined.extend(other.into_iter().map(|p| {
                    if base.is_some() {
                        format!("/{p}")
                    } else {
                        p.to_string()
                    }
                }));
                writeln!(
                    f,
                    "  depth {depth} ({total_at_depth}): {}",
                    combined.join(", ")
                )?;
            }
        }
        list(f, &format!("tests ({})", self.total_tests), &self.tests)?;
        list(
            f,
            &format!("reviewers ({})", self.reviewers.len()),
            &self.reviewers,
        )?;
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for Ownership {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for o in &self.files {
            let owners = o.codeowners.as_ref().map(|c| {
                if c.owners.is_empty() {
                    "none".into()
                } else {
                    c.owners.join(" ")
                }
            });
            let dev = o
                .main_developer
                .as_ref()
                .map(|d| format!("{} {}%", d.name, d.ownership));
            writeln!(
                f,
                "{}{} — {} commits; codeowners: {}; main developer: {}",
                o.path,
                if o.generated { " [generated]" } else { "" },
                o.revisions,
                owners.unwrap_or("-".into()),
                dev.unwrap_or("-".into())
            )?;
        }
        list(
            f,
            "coupled pairs",
            &self
                .couplings
                .iter()
                .map(|c| {
                    format!(
                        "{} <-> {} ({}% of {} commits)",
                        c.a, c.b, c.strength.degree, c.strength.average_revisions
                    )
                })
                .collect::<Vec<_>>(),
        )?;
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for Diagnostics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        list(
            f,
            "import cycles",
            &self
                .import_cycles
                .iter()
                .map(|c| c.join(", "))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "boundary violations",
            &self
                .boundary_violations
                .iter()
                .map(|v| {
                    if v.chain.is_empty() {
                        format!("[{}] {}:{} imports {}", v.rule, v.from, v.line, v.to)
                    } else {
                        format!(
                            "[{}] {}:{} transitively imports {} ({})",
                            v.rule,
                            v.from,
                            v.line,
                            v.to,
                            v.chain.join(" -> ")
                        )
                    }
                })
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "unresolved imports",
            &self
                .unresolved_imports
                .iter()
                .map(|u| format!("{}:{} {}", u.path, u.line, u.specifier))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "re-exports and glob imports",
            &self
                .indirections
                .iter()
                .map(|x| {
                    format!(
                        "[{}] {}:{} {} from {}",
                        x.kind, x.path, x.line, x.name, x.specifier
                    )
                })
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "indirect imports",
            &self
                .indirect_imports
                .iter()
                .map(|x| {
                    format!(
                        "{}:{} {} from {} (declared in {})",
                        x.path,
                        x.line,
                        x.name,
                        x.target,
                        x.declared_in.join(", ")
                    )
                })
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "unparsed files",
            &self
                .unparsed_files
                .iter()
                .map(|u| format!("{} ({})", u.path, u.reason))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "recovered parse errors",
            &self
                .parse_errors
                .iter()
                .map(|r| format!("{}:{} {}", r.path, r.line, r.reason))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "CODEOWNERS errors",
            &self
                .codeowners_errors
                .iter()
                .map(|e| format!("{}:{} {}", e.file, e.line, e.message))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "pass-through wrappers",
            &self
                .pass_through_wrappers
                .iter()
                .map(|w| format!("{}:{} {} forwards to {}", w.path, w.line, w.name, w.callee))
                .collect::<Vec<_>>(),
        )?;
        if !self.truncated
            && self.page.coverage_complete
            && self.indirections.is_empty()
            && self.indirect_imports.is_empty()
            && self.pass_through_wrappers.is_empty()
            && self.import_cycles.is_empty()
            && self.boundary_violations.is_empty()
            && self.unresolved_imports.is_empty()
            && self.unparsed_files.is_empty()
            && self.parse_errors.is_empty()
            && self.codeowners_errors.is_empty()
        {
            writeln!(f, "no diagnostics")?;
        }
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for ProjectInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.root)?;
        writeln!(f, "{} ({})", self.config_path, self.readiness_reason)?;
        writeln!(
            f,
            "branch: {}  head: {}",
            self.git.branch.as_deref().unwrap_or("-"),
            self.git.head.as_deref().unwrap_or("-")
        )?;
        list(f, "changed files", &self.git.changed_files)?;
        writeln!(
            f,
            "languages: {}",
            self.languages
                .iter()
                .map(|(l, n)| format!("{l} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        )?;
        if self.other_files > 0 {
            writeln!(f, "other tracked files: {}", self.other_files)?;
        }
        for m in &self.manifests {
            writeln!(
                f,
                "\n{} ({}{}{})",
                m.path,
                m.ecosystem,
                m.name
                    .as_deref()
                    .map(|n| format!(" {n}"))
                    .unwrap_or_default(),
                m.runner
                    .as_deref()
                    .map(|r| format!(", runner {r}"))
                    .unwrap_or_default()
            )?;
            if let Some(err) = &m.error {
                writeln!(f, "  error: {err}")?;
            }
            list(
                f,
                "scripts",
                &m.scripts
                    .iter()
                    .map(|s| format!("{}: {}", s.name, s.command))
                    .collect::<Vec<_>>(),
            )?;
            list(f, "entry points", &m.entry_points)?;
            list(f, "members", &m.members)?;
        }
        write!(f, "{}", self.page)
    }
}
