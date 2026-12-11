//! The queries behind every surface. Each returns one serializable type that is the MCP tool's
//! structured output, the CLI's `--json` output, and (through `Display`) the CLI's text output.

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
    graph::Graph,
    history::{self, Coupled, Developer},
    inventory::{SymbolKind, cached_jest_roots, index_notes, is_unresolved_import},
    lang::js::JestDefaults,
    owners::{CodeOwners, Owned, OwnersError},
    project::{self, GitState, ManifestInfo},
    repo::{Lang, Repo, rel_string},
    store::{ImportKind, Store},
};

/// Claude Code saves an MCP text result longer than 50,000 characters to a file instead of
/// showing it (code.claude.com/docs/en/mcp, "MCP output limits"); outputs stay under it by default.
pub const DEFAULT_MAX_CHARS: usize = 50_000;

pub struct Ctx<'a> {
    pub repo: &'a Repo,
    pub store: &'a Store,
}

/// Normalize a user-supplied path (absolute, or relative to the work tree) to the index form.
pub fn normalize_path(repo: &Repo, input: &str) -> Option<String> {
    let p = Path::new(input);
    if p.is_absolute() {
        repo.relative(p)
    } else {
        rel_string(p)
    }
}

/// A path filter the user gave: `None` when it names the whole work tree (`.`, or the root
/// itself), the index form of a path inside the work tree, or an error that names the input,
/// so a filter that cannot apply never widens to the whole repository.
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
    normalize_path(repo, input).map(Some).with_context(|| {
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

// ---------------------------------------------------------------------------------------------
// Fitting output under a character budget (measured in Unicode characters).

trait Shrink {
    fn sizes(&self) -> Vec<usize>;
    fn keep(&mut self, n: usize);
}

impl<T: Serialize> Shrink for Vec<T> {
    fn sizes(&self) -> Vec<usize> {
        self.iter()
            .map(|v| serde_json::to_string(v).map_or(0, |s| s.chars().count() + 1))
            .collect()
    }
    fn keep(&mut self, n: usize) {
        self.truncate(n);
    }
}

fn json_len<T: Serialize>(value: &T) -> usize {
    serde_json::to_string(value).map_or(0, |s| s.chars().count())
}

/// Drop trailing items from the largest of `lists` until a value whose JSON form is `total` chars
/// long fits `max` chars. Returns whether anything was dropped.
fn fit(total: usize, max: usize, mut lists: Vec<&mut dyn Shrink>) -> bool {
    if total <= max {
        return false;
    }
    let sizes: Vec<Vec<usize>> = lists.iter().map(|l| l.sizes()).collect();
    let mut lens: Vec<usize> = sizes.iter().map(Vec::len).collect();
    let mut sums: Vec<usize> = sizes.iter().map(|s| s.iter().sum()).collect();
    let mut total = total;
    while total > max {
        let Some((i, _)) = sums
            .iter()
            .enumerate()
            .filter(|(i, _)| lens[*i] > 0)
            .max_by_key(|(_, s)| **s)
        else {
            break;
        };
        lens[i] -= 1;
        let s = sizes[i][lens[i]];
        sums[i] -= s;
        total = total.saturating_sub(s);
    }
    for (l, n) in lists.iter_mut().zip(lens) {
        l.keep(n);
    }
    true
}

// ---------------------------------------------------------------------------------------------
// repo_map

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct MapFile {
    pub path: String,
    /// Weighted PageRank of the file in the import graph (personalized to `focus` when given).
    pub rank: f64,
    /// Files that directly depend on this file (propagating import edges).
    pub importers: usize,
    /// Files that depend on this file at any depth (propagating import edges).
    pub transitive_dependents: usize,
    pub lang: String,
    /// True when a manifest declares this file as a repository entry point (bin, lib, main, exports).
    pub entry_point: bool,
    /// Declaration skeleton (clean TypeScript `.d.ts` or structural exported declarations).
    pub skeleton: String,
    /// The skeleton was cut at a line boundary to fit the file or response budget.
    pub truncated: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct RepoMap {
    pub root: String,
    pub focus: Vec<String>,
    /// Files in the map scope (parsed, non-generated source files).
    pub indexed_files: usize,
    /// Indexed source files in scope that failed to parse and are excluded from the map.
    pub unparsed_files: usize,
    /// Counts of unparsed source files in scope grouped by failure reason (`flow`, `syntax error`, ...).
    pub unparsed_reasons: BTreeMap<String, usize>,
    /// Manifest-declared entry-point files (bin/lib/main/exports) in scope.
    pub entry_points: Vec<String>,
    pub files: Vec<MapFile>,
    /// Ranked files left out to stay under `limit` or `max_chars`.
    pub omitted_files: usize,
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

/// The file with the longest leading run of skeleton lines whose JSON fits in `budget` chars, or
/// `None` when not even one line fits.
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

/// Trim a single file's skeleton to at most `cap` chars at a clean line boundary so one huge
/// types file cannot starve lower-ranked hubs in a multi-file `repo_map`.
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

/// An indexed file with its rank, before its skeleton is read.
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
    // A focus that names the whole work tree makes the union the whole work tree.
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
    let single_prefix = (focus.len() == 1).then(|| focus[0].as_str());
    let diagnostics = diagnostics(ctx, Some(&graph), single_prefix, Some(usize::MAX))?;
    let import_cycles = if focus.len() > 1 {
        diagnostics
            .import_cycles
            .iter()
            .filter(|c| c.iter().any(|p| in_focus(p)))
            .count()
    } else {
        diagnostics.import_cycles.len()
    };
    let boundary_violations = if focus.len() > 1 {
        diagnostics
            .boundary_violations
            .iter()
            .filter(|v| in_focus(&v.from))
            .count()
    } else {
        diagnostics.boundary_violations.len()
    };
    let unresolved_imports = if focus.len() > 1 {
        diagnostics
            .unresolved_imports
            .iter()
            .filter(|u| in_focus(&u.path))
            .count()
    } else {
        diagnostics.unresolved_imports.len()
    };
    let mut map = RepoMap {
        root: ctx.repo.root.display().to_string(),
        focus,
        indexed_files: rows.len(),
        unparsed_files,
        unparsed_reasons,
        entry_points,
        files: Vec::new(),
        omitted_files: 0,
        import_cycles,
        boundary_violations,
        unresolved_imports,
    };
    let cap_per_file = rows.len() > 1 && limit != Some(1) && max < usize::MAX;
    let per_file_skel_max = (max / 8).clamp(500, 1_200);
    let mut used = json_len(&map);
    for row in &rows {
        if limit.is_some_and(|l| map.files.len() >= l) {
            map.omitted_files = rows.len() - map.files.len();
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
        let transitive_dependents = node.map_or(0, |n| graph.reverse_reachable(&[n]).len());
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
        let comma = usize::from(!map.files.is_empty());
        let size = json_len(&file) + comma;
        if used + size > max {
            // Set provisional omitted_files before measuring remaining budget so digit growth cannot
            // push the final JSON past `max`.
            map.omitted_files = rows.len().saturating_sub(map.files.len() + 1);
            let current_used = json_len(&map);
            let avail = max.saturating_sub(current_used + comma);
            map.files.extend(cut_to_fit(file, avail)?);
            map.omitted_files = rows.len() - map.files.len();
            break;
        }
        used += size;
        map.files.push(file);
    }
    Ok(map)
}

// ---------------------------------------------------------------------------------------------
// file_context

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
pub struct UnparsedFile {
    pub path: String,
    pub reason: String,
}

/// A statement the parser rejected (SQL), or an error it recovered from (JavaScript and
/// TypeScript), in a file that was otherwise indexed.
#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct RejectedStatement {
    pub path: String,
    /// 1-based line the statement starts on.
    pub line: u32,
    /// The parser's error message.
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
    /// Parsed language (`typescript`, `javascript`, `rust`, `python`, `go`, `sql`), or `None` for
    /// tracked non-AST work-tree files (docs, glossaries, configs, schemas, assets).
    pub lang: Option<String>,
    /// Nearest manifest of the file's ecosystem.
    pub package: Option<String>,
    /// Marked `linguist-generated` or `linguist-vendored` in .gitattributes.
    pub generated: bool,
    pub parsed: bool,
    /// Why parsing failed when `parsed` is false (`flow`, `syntax error`, `non-utf8`).
    pub unparsed_reason: Option<String>,
    pub imports: Vec<Dep>,
    pub external_imports: Vec<String>,
    pub unresolved_imports: Vec<UnresolvedImport>,
    /// Files that import this file directly (may be truncated to fit `max_chars`).
    pub dependents: Vec<Dep>,
    /// Total direct importers before truncation.
    pub direct_dependents: usize,
    /// Files that depend on this file at any depth (propagating dependency edges).
    pub transitive_dependents: usize,
    /// Test files that depend on this file at any depth, sit beside it with the same stem, or
    /// inline unit tests in this file.
    pub tests: Vec<String>,
    pub codeowners: Option<Owned>,
    pub main_developer: Option<Developer>,
    /// Non-merge commits touching the file.
    pub revisions: i64,
    /// Files that change in the same commits (code-maat logical coupling, including non-code files).
    pub co_changes: Vec<Coupled>,
    /// Definitions in this file (may be truncated to fit `max_chars`).
    pub symbols: Vec<SymbolOut>,
    /// Total definitions in this file before truncation.
    pub total_symbols: usize,
    pub truncated: bool,
}

/// Paths of files that contain AST-detected tests (`files.has_tests = 1`), are Cargo test targets,
/// or are JS and TS files that Jest's default `testMatch` selects in a package that depends on
/// `jest`.
fn test_files(ctx: &Ctx<'_>) -> Result<HashSet<String>> {
    let mut out: HashSet<String> = ctx
        .store
        .conn()
        .prepare("SELECT path FROM files WHERE has_tests = 1")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let jest_roots = cached_jest_roots(ctx.store.conn())?;
    if !jest_roots.is_empty() {
        let jest = JestDefaults::new()?;
        let candidates: Vec<String> = ctx
            .store
            .conn()
            .prepare("SELECT path FROM files WHERE lang IN (?1, ?2) AND has_tests = 0")?
            .query_map(params![Lang::TypeScript, Lang::JavaScript], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        out.extend(candidates.into_iter().filter(|path| {
            jest_roots.iter().any(|root| under(path, Some(root))) && jest.selects(path)
        }));
    }
    for w in crate::inventory::cached_workspaces(ctx.store.conn())? {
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

/// The `files` row of one file.
struct IndexedFile {
    id: i64,
    lang: Option<Lang>,
    package: Option<String>,
    generated: bool,
    parsed: bool,
    unparsed_reason: Option<String>,
    has_tests: bool,
}

pub fn file_context(ctx: &Ctx<'_>, path: &str, max_chars: Option<usize>) -> Result<FileContext> {
    let rel = normalize_path(ctx.repo, path)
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
            let p: String = r.get(0)?;
            if seen.insert(p.clone()) {
                dependents.push(Dep {
                    path: p,
                    kind: r.get::<_, ImportKind>(1)?.to_string(),
                    line: r.get(2)?,
                });
            }
        }
    }
    let graph = Graph::load(conn)?;
    let reach = graph
        .node(&rel)
        .map(|n| graph.reverse_reachable(&[n]))
        .unwrap_or_default();
    let known_tests = test_files(ctx)?;
    let mut tests: BTreeSet<String> = reach
        .iter()
        .map(|r| graph.paths[r.node].clone())
        .filter(|p| known_tests.contains(p))
        .collect();
    if has_tests || known_tests.contains(&rel) {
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
    let codeowners = CodeOwners::load(&ctx.repo.root)?.and_then(|c| c.owners_of(&rel));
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
        truncated: false,
    };
    let total = json_len(&out);
    out.truncated = fit(
        total,
        max_chars.unwrap_or(DEFAULT_MAX_CHARS),
        vec![
            &mut out.symbols,
            &mut out.dependents,
            &mut out.imports,
            &mut out.tests,
            &mut out.co_changes,
            &mut out.external_imports,
            &mut out.unresolved_imports,
        ],
    );
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// symbol_search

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
    /// Total matching declarations before `limit` or `max_chars` truncation.
    pub total_hits: usize,
    pub hits: Vec<SymbolHit>,
    pub truncated: bool,
}

/// Definitions whose name contains `query` (FTS5 trigram index; case-insensitive). Exact name
/// matches come first, then non-generated files, then exported definitions, then BM25 rank.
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
    let mut limit_truncated = false;
    if let Some(lim) = limit
        && hits.len() > lim
    {
        hits.truncate(lim);
        limit_truncated = true;
    }
    let mut out = SymbolHits {
        query: q.to_string(),
        total_hits,
        hits,
        truncated: limit_truncated,
    };
    let total = json_len(&out);
    out.truncated |= fit(
        total,
        max_chars.unwrap_or(DEFAULT_MAX_CHARS),
        vec![&mut out.hits],
    );
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// impact

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct Dependent {
    pub path: String,
    /// Import distance from the nearest changed file.
    pub depth: u32,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct Impact {
    /// Revision the change set was compared with, if any.
    pub base: Option<String>,
    pub changed: Vec<String>,
    /// Changed files that are not indexed source files (docs, configs, ...).
    pub changed_not_indexed: Vec<String>,
    /// Total files depending on `changed` at any depth (before truncation).
    pub total_dependents: usize,
    /// Files directly importing `changed` (depth == 1, before truncation).
    pub direct_dependents: usize,
    pub dependents: Vec<Dependent>,
    /// Total covering test files (before truncation).
    pub total_tests: usize,
    /// Test files among the changed files and their dependents (including files with inline tests).
    pub tests: Vec<String>,
    /// CODEOWNERS owners of the changed files.
    pub reviewers: Vec<String>,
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
        let git = ctx.repo.open_git()?;
        changed.extend(project::working_changes(&git)?);
        if let Some(b) = base {
            changed.extend(project::changes_since(&git, b)?);
        }
    } else {
        for p in paths {
            changed.insert(
                normalize_path(ctx.repo, p)
                    .with_context(|| format!("{p} is not inside {}", ctx.repo.root.display()))?,
            );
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
        truncated: false,
    };
    let total = json_len(&out);
    out.truncated = fit(
        total,
        max_chars.unwrap_or(DEFAULT_MAX_CHARS),
        vec![
            &mut out.dependents,
            &mut out.changed_not_indexed,
            &mut out.tests,
            &mut out.changed,
        ],
    );
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// ownership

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
    /// Files by revision count, most changed first (code-maat hotspots).
    pub files: Vec<FileOwnership>,
    /// Logically coupled file pairs (including non-code files), strongest first.
    pub couplings: Vec<CoupledPair>,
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
    let mut pre_truncated = false;
    // Cap raw rows materialized for huge repos when `max_chars` is finite (avoids N*JSON bloat).
    let file_row_cap = if max == usize::MAX {
        usize::MAX
    } else {
        (max / 60).max(200)
    };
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
            if files.len() >= file_row_cap {
                pre_truncated = true;
                break;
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
        truncated: pre_truncated,
    };
    let total = json_len(&out);
    out.truncated |= fit(total, max, vec![&mut out.files, &mut out.couplings]);
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// diagnostics

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct BoundaryViolation {
    pub rule: String,
    pub from: String,
    pub to: String,
    pub line: u32,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct Diagnostics {
    pub path_prefix: Option<String>,
    /// Load-time import cycles (type-only imports, `import()`, and Rust `mod` edges excluded).
    pub import_cycles: Vec<Vec<String>>,
    pub boundary_violations: Vec<BoundaryViolation>,
    /// Internal imports (relative JS/TS, TS path aliases, Python relative, Go intra-module) that do
    /// not resolve to a file.
    pub unresolved_imports: Vec<UnresolvedImport>,
    /// Source files that failed to parse (`parsed = 0`), with the reason.
    pub unparsed_files: Vec<UnparsedFile>,
    /// SQL statements the parser rejected, and JavaScript or TypeScript errors the parser recovered
    /// from, in files that were otherwise indexed.
    pub rejected_statements: Vec<RejectedStatement>,
    pub codeowners_errors: Vec<OwnersError>,
    /// Conditions that limit the index (failed cargo metadata, shallow git history, skipped paths).
    pub index_notes: Vec<String>,
    pub truncated: bool,
}

/// The index's findings under `prefix`. `shared_graph` is the import graph when the caller has
/// already loaded it; otherwise it is loaded here.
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
                    for rule in ctx.repo.config.violated_rules(&from, &to) {
                        boundary_violations.push(BoundaryViolation {
                            rule: rule.to_string(),
                            from: from.clone(),
                            to: to.clone(),
                            line,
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
    let mut rejected_statements = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT f.path, e.line, e.reason FROM parse_errors e JOIN files f ON f.id = e.file_id ORDER BY f.path, e.line",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let path: String = r.get(0)?;
            if under(&path, pre) {
                rejected_statements.push(RejectedStatement {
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
        unparsed_files,
        rejected_statements,
        codeowners_errors: CodeOwners::load(&ctx.repo.root)?
            .map(|c| c.errors)
            .unwrap_or_default(),
        index_notes: index_notes(conn)?,
        truncated: false,
    };
    let total = json_len(&out);
    out.truncated = fit(
        total,
        max_chars.unwrap_or(DEFAULT_MAX_CHARS),
        vec![
            &mut out.unresolved_imports,
            &mut out.boundary_violations,
            &mut out.unparsed_files,
            &mut out.rejected_statements,
            &mut out.import_cycles,
            &mut out.codeowners_errors,
        ],
    );
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// project_info

#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct ProjectInfo {
    pub root: String,
    pub git: GitState,
    pub languages: BTreeMap<String, i64>,
    /// Non-ignored work-tree files without an AST extractor (docs, glossaries, configs, assets),
    /// tracked for `file_context`, `ownership`, `impact`, and `PreEdit`.
    pub other_files: i64,
    pub manifests: Vec<ManifestInfo>,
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
        git: project::git_state(ctx.repo)?,
        languages,
        other_files,
        manifests: project::manifests(ctx.repo, ctx.store)?,
        truncated: false,
    };
    let total = json_len(&out);
    out.truncated = fit(
        total,
        max_chars.unwrap_or(DEFAULT_MAX_CHARS),
        vec![&mut out.manifests],
    );
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Text output for the CLI.

fn list(f: &mut fmt::Formatter<'_>, title: &str, items: &[String]) -> fmt::Result {
    if !items.is_empty() {
        writeln!(f, "{title}:")?;
        for i in items {
            writeln!(f, "  {i}")?;
        }
    }
    Ok(())
}

fn truncated(f: &mut fmt::Formatter<'_>, t: bool) -> fmt::Result {
    if t {
        writeln!(f, "(output truncated to fit the character budget)")
    } else {
        Ok(())
    }
}

/// Longest directory prefix shared by at least 60% of `paths` (when `>= 4` paths and prefix
/// length >= 15 chars), used to avoid repeating 50-character monorepo prefixes on every line.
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
        if self.omitted_files > 0 {
            writeln!(f, "\n({} lower-ranked files omitted)", self.omitted_files)?;
        }
        Ok(())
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
        truncated(f, self.truncated)
    }
}

impl fmt::Display for SymbolHits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.hits.is_empty() {
            writeln!(f, "no definitions match {:?}", self.query)?;
            return Ok(());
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
        truncated(f, self.truncated)
    }
}

impl fmt::Display for Impact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(b) = &self.base {
            writeln!(f, "compared with {b}")?;
        }
        if self.changed.is_empty() && self.changed_not_indexed.is_empty() {
            writeln!(f, "no changes")?;
            return Ok(());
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
        truncated(f, self.truncated)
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
        truncated(f, self.truncated)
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
                .map(|v| format!("[{}] {}:{} imports {}", v.rule, v.from, v.line, v.to))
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
            "unparsed files",
            &self
                .unparsed_files
                .iter()
                .map(|u| format!("{} ({})", u.path, u.reason))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "rejected SQL statements",
            &self
                .rejected_statements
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
        list(f, "index notes", &self.index_notes)?;
        if self.import_cycles.is_empty()
            && self.boundary_violations.is_empty()
            && self.unresolved_imports.is_empty()
            && self.unparsed_files.is_empty()
            && self.rejected_statements.is_empty()
            && self.codeowners_errors.is_empty()
        {
            writeln!(f, "no diagnostics")?;
        }
        truncated(f, self.truncated)
    }
}

impl fmt::Display for ProjectInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.root)?;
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
        truncated(f, self.truncated)
    }
}
