//! The queries behind every surface. Each returns one serializable type that is the MCP tool's
//! structured output, the CLI's `--json` output, and (through `Display`) the CLI's text output.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt,
    path::Path,
};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    graph::Graph,
    history::{self, Coupled, Developer},
    inventory::{index_notes, is_js_import},
    owners::{CodeOwners, Owned, OwnersError},
    project::{self, GitState, ManifestInfo},
    repo::{Lang, Repo, is_test_path, rel_string},
    store::{ImportKind, Store},
};

/// Claude Code saves an MCP text result longer than 50,000 characters to a file instead of
/// showing it (code.claude.com/docs/en/mcp, "MCP output limits"); outputs stay under it by default.
pub const DEFAULT_MAX_CHARS: usize = 50_000;

pub struct Ctx<'a> {
    pub repo: &'a Repo,
    pub store: &'a Store,
}

impl Ctx<'_> {
    fn conn(&self) -> &Connection {
        self.store.conn()
    }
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
// Fitting output under a character budget.

trait Shrink {
    fn sizes(&self) -> Vec<usize>;
    fn keep(&mut self, n: usize);
}

impl<T: Serialize> Shrink for Vec<T> {
    fn sizes(&self) -> Vec<usize> {
        self.iter()
            .map(|v| serde_json::to_string(v).map_or(0, |s| s.len() + 1))
            .collect()
    }
    fn keep(&mut self, n: usize) {
        self.truncate(n);
    }
}

fn json_len<T: Serialize>(value: &T) -> usize {
    serde_json::to_string(value).map_or(0, |s| s.len())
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

#[derive(Debug, Serialize, JsonSchema)]
pub struct MapFile {
    pub path: String,
    /// PageRank of the file in the import graph (personalized to `focus` when given).
    pub rank: f64,
    pub lang: String,
    /// TypeScript: the file's isolated declarations (`.d.ts`). Other languages: exported definitions.
    pub skeleton: String,
    /// The skeleton was cut at a line boundary to fit `max_chars`.
    pub truncated: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RepoMap {
    pub root: String,
    pub focus: Vec<String>,
    /// Files in the index (generated and vendored files are not listed).
    pub indexed_files: usize,
    pub files: Vec<MapFile>,
    /// Ranked files left out to stay under the character budget.
    pub omitted_files: usize,
    pub import_cycles: usize,
    pub boundary_violations: usize,
    pub unresolved_imports: usize,
}

fn skeleton(conn: &Connection, id: i64) -> Result<String> {
    if let Some(s) = conn
        .query_row("SELECT text FROM skeletons WHERE file_id = ?1", [id], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    {
        return Ok(s);
    }
    let mut stmt =
        conn.prepare("SELECT signature, exported FROM symbols WHERE file_id = ?1 ORDER BY line")?;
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
/// `None` when not even one line fits. Aider's repo map likewise fills its token budget by binary
/// search over ranked definitions rather than dropping whole files.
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
        Ok(serde_json::to_string(&cut)?.len() < budget)
    };
    if lines.len() < 2 || !fits(1)? {
        return Ok(None);
    }
    // fits(lo) holds; the whole skeleton (hi lines) does not.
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

/// An indexed file with its rank, before its skeleton is read.
struct MapRow {
    id: i64,
    path: String,
    lang: Lang,
    rank: f64,
}

pub fn repo_map(ctx: &Ctx<'_>, focus: &[String], max_chars: Option<usize>) -> Result<RepoMap> {
    let max = max_chars.unwrap_or(DEFAULT_MAX_CHARS);
    let graph = Graph::load(ctx.conn())?;
    let focus: Vec<String> = focus
        .iter()
        .filter_map(|f| normalize_path(ctx.repo, f))
        .collect();
    let seeds: Vec<usize> = (0..graph.len())
        .filter(|&i| focus.iter().any(|f| under(&graph.paths[i], Some(f))))
        .collect();
    if !focus.is_empty() && seeds.is_empty() {
        bail!("no indexed file is under {}", focus.join(", "));
    }
    let ranks = graph.rank(&seeds, &ctx.repo.config.pagerank)?;
    let rank_of = |p: &str| graph.node(p).map_or(0.0, |i| ranks[i]);
    let mut rows: Vec<MapRow> = Vec::new();
    {
        let mut stmt = ctx
            .conn()
            .prepare("SELECT id, path, lang FROM files WHERE generated = 0 AND parsed = 1")?;
        let mut q = stmt.query([])?;
        while let Some(r) = q.next()? {
            let path: String = r.get(1)?;
            rows.push(MapRow {
                id: r.get(0)?,
                rank: rank_of(&path),
                path,
                lang: r.get(2)?,
            });
        }
    }
    rows.sort_by(|a, b| b.rank.total_cmp(&a.rank).then_with(|| a.path.cmp(&b.path)));
    let diagnostics = diagnostics(ctx, None, Some(usize::MAX))?;
    let mut map = RepoMap {
        root: ctx.repo.root.display().to_string(),
        focus,
        indexed_files: rows.len(),
        files: Vec::new(),
        omitted_files: 0,
        import_cycles: diagnostics.import_cycles.len(),
        boundary_violations: diagnostics.boundary_violations.len(),
        unresolved_imports: diagnostics.unresolved_imports.len(),
    };
    let mut used = serde_json::to_string(&map)?.len();
    for row in &rows {
        let file = MapFile {
            rank: row.rank,
            path: row.path.clone(),
            lang: row.lang.to_string(),
            skeleton: skeleton(ctx.conn(), row.id)?,
            truncated: false,
        };
        let size = serde_json::to_string(&file)?.len() + 1;
        if used + size > max {
            map.files
                .extend(cut_to_fit(file, max.saturating_sub(used))?);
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

#[derive(Debug, Serialize, JsonSchema)]
pub struct Dep {
    pub path: String,
    pub kind: String,
    pub line: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct UnresolvedImport {
    pub path: String,
    pub specifier: String,
    pub line: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SymbolOut {
    pub name: String,
    pub kind: String,
    pub line: u32,
    pub exported: bool,
    pub signature: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct FileContext {
    pub path: String,
    pub lang: String,
    /// Nearest manifest of the file's ecosystem.
    pub package: Option<String>,
    /// Marked `linguist-generated` or `linguist-vendored` in .gitattributes.
    pub generated: bool,
    pub parsed: bool,
    pub imports: Vec<Dep>,
    pub external_imports: Vec<String>,
    pub unresolved_imports: Vec<UnresolvedImport>,
    /// Files that import this file directly.
    pub dependents: Vec<Dep>,
    /// Files that depend on this file at any depth.
    pub transitive_dependents: usize,
    /// Test files that depend on this file at any depth, or sit beside it with the same stem.
    pub tests: Vec<String>,
    pub codeowners: Option<Owned>,
    pub main_developer: Option<Developer>,
    /// Non-merge commits touching the file.
    pub revisions: i64,
    /// Files that change in the same commits (code-maat logical coupling).
    pub co_changes: Vec<Coupled>,
    pub symbols: Vec<SymbolOut>,
    pub truncated: bool,
}

fn same_stem_tests(conn: &Connection, path: &str) -> Result<Vec<String>> {
    let (dir, name) = path.rsplit_once('/').map_or(("", path), |(d, n)| (d, n));
    let stem = name.split('.').next().unwrap_or(name);
    let mut stmt = conn.prepare("SELECT path FROM files WHERE path LIKE ?1 ESCAPE '\\'")?;
    let like = |s: &str| {
        s.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    };
    let pattern = if dir.is_empty() {
        "%".to_string()
    } else {
        format!("{}/%", like(dir))
    };
    let rows: Vec<String> = stmt
        .query_map([pattern], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .filter(|p| {
            let (d, n) = p.rsplit_once('/').map_or(("", p.as_str()), |(d, n)| (d, n));
            if d != dir || !is_test_path(p) || p == path {
                return false;
            }
            let s = n.split('.').next().unwrap_or(n);
            s == stem || s == format!("test_{stem}") || s == format!("{stem}_test")
        })
        .collect())
}

/// The `files` row of one file.
struct IndexedFile {
    id: i64,
    lang: Lang,
    package: Option<String>,
    generated: bool,
    parsed: bool,
}

pub fn file_context(ctx: &Ctx<'_>, path: &str, max_chars: Option<usize>) -> Result<FileContext> {
    let rel = normalize_path(ctx.repo, path)
        .with_context(|| format!("{path} is not inside {}", ctx.repo.root.display()))?;
    let conn = ctx.conn();
    let file: Option<IndexedFile> = conn
        .query_row(
            "SELECT id, lang, package, generated, parsed FROM files WHERE path = ?1",
            [&rel],
            |r| {
                Ok(IndexedFile {
                    id: r.get(0)?,
                    lang: r.get(1)?,
                    package: r.get(2)?,
                    generated: r.get(3)?,
                    parsed: r.get(4)?,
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
    }) = file
    else {
        bail!(
            "{rel} is not in the index (codemap indexes TypeScript, JavaScript, Rust, Python, and Go files that git does not ignore)"
        )
    };
    let mut imports = Vec::new();
    let mut external = BTreeSet::new();
    let mut unresolved = Vec::new();
    let mut seen = HashSet::new();
    {
        let mut stmt = conn.prepare("SELECT specifier, target, kind, line, external FROM imports WHERE src = ?1 ORDER BY line, specifier")?;
        let mut rows = stmt.query([id])?;
        while let Some(r) = rows.next()? {
            let specifier: String = r.get(0)?;
            let kind: ImportKind = r.get(2)?;
            let line: u32 = r.get(3)?;
            let ext: bool = r.get(4)?;
            match r.get::<_, Option<String>>(1)? {
                Some(t) if seen.insert(t.clone()) => imports.push(Dep {
                    path: t,
                    kind: kind.to_string(),
                    line,
                }),
                Some(_) => {}
                None if ext => {
                    external.insert(specifier);
                }
                None if is_js_import(kind) => unresolved.push(UnresolvedImport {
                    path: rel.clone(),
                    specifier,
                    line,
                }),
                None => {}
            }
        }
    }
    let mut dependents = Vec::new();
    {
        let mut stmt =
            conn.prepare("SELECT s.path, i.kind, i.line FROM imports i JOIN files s ON s.id = i.src WHERE i.target = ?1 ORDER BY s.path, i.line")?;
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
    let mut tests: BTreeSet<String> = reach
        .iter()
        .map(|r| graph.paths[r.node].clone())
        .filter(|p| is_test_path(p))
        .collect();
    tests.extend(same_stem_tests(conn, &rel)?);
    let symbols = {
        let mut stmt = conn.prepare("SELECT name, kind, line, exported, signature FROM symbols WHERE file_id = ?1 ORDER BY line, name")?;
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
    let mut out = FileContext {
        path: rel.clone(),
        lang: lang.to_string(),
        package,
        generated,
        parsed,
        imports,
        external_imports: external.into_iter().collect(),
        unresolved_imports: unresolved,
        dependents,
        transitive_dependents: reach.len(),
        tests: tests.into_iter().collect(),
        codeowners,
        main_developer: history::main_developer(conn, &rel)?,
        revisions: history::revisions(conn, &rel)?,
        co_changes: history::coupled(conn, &rel, &ctx.repo.config.coupling)?,
        symbols,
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

#[derive(Debug, Serialize, JsonSchema)]
pub struct SymbolHit {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub line: u32,
    pub exported: bool,
    pub signature: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SymbolHits {
    pub query: String,
    pub hits: Vec<SymbolHit>,
    pub truncated: bool,
}

/// Definitions whose name contains `query` (FTS5 trigram index; case-insensitive). Exact name
/// matches come first, then exported definitions, then BM25 rank.
pub fn symbol_search(
    ctx: &Ctx<'_>,
    query: &str,
    kind: Option<&str>,
    limit: Option<usize>,
    max_chars: Option<usize>,
) -> Result<SymbolHits> {
    let q = query.trim();
    if q.is_empty() {
        bail!("query must not be empty");
    }
    let limit = i64::try_from(limit.unwrap_or(usize::MAX)).unwrap_or(i64::MAX);
    let map = |r: &rusqlite::Row<'_>| {
        Ok(SymbolHit {
            path: r.get(0)?,
            name: r.get(1)?,
            kind: r.get(2)?,
            line: r.get(3)?,
            exported: r.get(4)?,
            signature: r.get(5)?,
        })
    };
    let hits: Vec<SymbolHit> = if q.chars().count() >= 3 {
        // FTS5 string syntax: a double-quoted phrase with embedded quotes doubled.
        let phrase = format!("\"{}\"", q.replace('"', "\"\""));
        let mut stmt = ctx.conn().prepare(
            "SELECT f.path, s.name, s.kind, s.line, s.exported, s.signature
             FROM symbols_fts JOIN symbols s ON s.id = symbols_fts.rowid JOIN files f ON f.id = s.file_id
             WHERE symbols_fts MATCH ?1 AND (?2 IS NULL OR s.kind = ?2)
             ORDER BY lower(s.name) = lower(?3) DESC, s.exported DESC, bm25(symbols_fts), f.path, s.line LIMIT ?4",
        )?;
        stmt.query_map(params![phrase, kind, q, limit], map)?
            .collect::<rusqlite::Result<_>>()?
    } else {
        // Trigram queries need at least three characters; shorter ones scan names.
        let like = format!(
            "%{}%",
            q.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let mut stmt = ctx.conn().prepare(
            "SELECT f.path, s.name, s.kind, s.line, s.exported, s.signature FROM symbols s JOIN files f ON f.id = s.file_id
             WHERE s.name LIKE ?1 ESCAPE '\\' AND (?2 IS NULL OR s.kind = ?2)
             ORDER BY lower(s.name) = lower(?3) DESC, s.exported DESC, length(s.name), f.path, s.line LIMIT ?4",
        )?;
        stmt.query_map(params![like, kind, q, limit], map)?
            .collect::<rusqlite::Result<_>>()?
    };
    let mut out = SymbolHits {
        query: q.to_string(),
        hits,
        truncated: false,
    };
    let total = json_len(&out);
    out.truncated = fit(
        total,
        max_chars.unwrap_or(DEFAULT_MAX_CHARS),
        vec![&mut out.hits],
    );
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// impact

#[derive(Debug, Serialize, JsonSchema)]
pub struct Dependent {
    pub path: String,
    /// Import distance from the nearest changed file.
    pub depth: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Impact {
    /// Revision the change set was compared with, if any.
    pub base: Option<String>,
    pub changed: Vec<String>,
    /// Changed files that are not indexed source files (docs, configs, ...).
    pub changed_not_indexed: Vec<String>,
    pub dependents: Vec<Dependent>,
    /// Test files among the changed files and their dependents.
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
    let graph = Graph::load(ctx.conn())?;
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
    let tests: BTreeSet<String> = changed
        .iter()
        .chain(dependents.iter().map(|d| &d.path))
        .filter(|p| is_test_path(p))
        .cloned()
        .collect();
    let owners = CodeOwners::load(&ctx.repo.root)?;
    let reviewers: BTreeSet<String> = changed
        .iter()
        .filter_map(|p| owners.as_ref()?.owners_of(p))
        .flat_map(|o| o.owners)
        .collect();
    let mut out = Impact {
        base: base.map(str::to_string),
        changed_not_indexed: changed
            .iter()
            .filter(|p| graph.node(p).is_none())
            .cloned()
            .collect(),
        changed: changed.into_iter().collect(),
        dependents,
        tests: tests.into_iter().collect(),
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

#[derive(Debug, Serialize, JsonSchema)]
pub struct FileOwnership {
    pub path: String,
    pub revisions: i64,
    pub codeowners: Option<Owned>,
    pub main_developer: Option<Developer>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CoupledPair {
    pub a: String,
    pub b: String,
    #[serde(flatten)]
    pub strength: history::Strength,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Ownership {
    pub path_prefix: Option<String>,
    pub codeowners_file: Option<String>,
    /// Files by revision count, most changed first (code-maat hotspots).
    pub files: Vec<FileOwnership>,
    /// Logically coupled file pairs, strongest first.
    pub couplings: Vec<CoupledPair>,
    pub truncated: bool,
}

pub fn ownership(
    ctx: &Ctx<'_>,
    prefix: Option<&str>,
    max_chars: Option<usize>,
) -> Result<Ownership> {
    let conn = ctx.conn();
    let prefix = prefix.and_then(|p| normalize_path(ctx.repo, p));
    let owners = CodeOwners::load(&ctx.repo.root)?;
    let mut files = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT f.path, coalesce(r.revs, 0) FROM files f LEFT JOIN file_revs r ON r.path = f.path ORDER BY coalesce(r.revs, 0) DESC, f.path")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let path: String = r.get(0)?;
            if under(&path, prefix.as_deref()) {
                files.push(FileOwnership {
                    codeowners: owners.as_ref().and_then(|o| o.owners_of(&path)),
                    main_developer: history::main_developer(conn, &path)?,
                    revisions: r.get(1)?,
                    path,
                });
            }
        }
    }
    let c = &ctx.repo.config.coupling;
    let mut couplings: Vec<CoupledPair> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT p.a, p.b, p.shared, ra.small_revs, rb.small_revs FROM pair_revs p
             JOIN file_revs ra ON ra.path = p.a JOIN file_revs rb ON rb.path = p.b
             JOIN files fa ON fa.path = p.a JOIN files fb ON fb.path = p.b WHERE p.shared >= ?1",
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
        truncated: false,
    };
    let total = json_len(&out);
    out.truncated = fit(
        total,
        max_chars.unwrap_or(DEFAULT_MAX_CHARS),
        vec![&mut out.files, &mut out.couplings],
    );
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// diagnostics

#[derive(Debug, Serialize, JsonSchema)]
pub struct BoundaryViolation {
    pub rule: String,
    pub from: String,
    pub to: String,
    pub line: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Diagnostics {
    pub path_prefix: Option<String>,
    /// Load-time import cycles (type-only imports and `import()` excluded).
    pub import_cycles: Vec<Vec<String>>,
    pub boundary_violations: Vec<BoundaryViolation>,
    /// Relative JavaScript/TypeScript imports that do not resolve to a file.
    pub unresolved_imports: Vec<UnresolvedImport>,
    pub codeowners_errors: Vec<OwnersError>,
    /// Conditions that limit the index (missing ruff, failed cargo metadata, skipped paths).
    pub index_notes: Vec<String>,
    pub truncated: bool,
}

pub fn diagnostics(
    ctx: &Ctx<'_>,
    prefix: Option<&str>,
    max_chars: Option<usize>,
) -> Result<Diagnostics> {
    let conn = ctx.conn();
    let prefix = prefix.and_then(|p| normalize_path(ctx.repo, p));
    let pre = prefix.as_deref();
    let graph = Graph::load(conn)?;
    let import_cycles: Vec<Vec<String>> = graph
        .cycles()
        .into_iter()
        .filter(|c| c.iter().any(|p| under(p, pre)))
        .collect();
    let mut boundary_violations = Vec::new();
    let mut unresolved_imports = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT f.path, i.specifier, i.target, i.kind, i.line, i.external FROM imports i JOIN files f ON f.id = i.src ORDER BY f.path, i.line")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, ImportKind>(3)?,
                r.get::<_, u32>(4)?,
                r.get::<_, bool>(5)?,
            ))
        })?;
        for row in rows {
            let (from, specifier, target, kind, line, external) = row?;
            if !under(&from, pre) {
                continue;
            }
            match target {
                Some(to) => {
                    for rule in ctx.repo.config.violated_rules(&from, &to) {
                        boundary_violations.push(BoundaryViolation {
                            rule: rule.to_string(),
                            from: from.clone(),
                            to: to.clone(),
                            line,
                        });
                    }
                }
                None if !external && is_js_import(kind) => {
                    unresolved_imports.push(UnresolvedImport {
                        path: from,
                        specifier,
                        line,
                    })
                }
                None => {}
            }
        }
    }
    let mut out = Diagnostics {
        path_prefix: prefix.clone(),
        import_cycles,
        boundary_violations,
        unresolved_imports,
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
            &mut out.import_cycles,
            &mut out.codeowners_errors,
        ],
    );
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// project_info

#[derive(Debug, Serialize, JsonSchema)]
pub struct ProjectInfo {
    pub root: String,
    pub git: GitState,
    pub languages: BTreeMap<String, i64>,
    pub manifests: Vec<ManifestInfo>,
    pub truncated: bool,
}

pub fn project_info(ctx: &Ctx<'_>, max_chars: Option<usize>) -> Result<ProjectInfo> {
    let languages: BTreeMap<String, i64> = ctx
        .conn()
        .prepare("SELECT lang, count(*) FROM files GROUP BY lang")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = ProjectInfo {
        root: ctx.repo.root.display().to_string(),
        git: project::git_state(ctx.repo)?,
        languages,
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

impl fmt::Display for RepoMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{}: {} files ranked; {} import cycles, {} boundary violations, {} unresolved imports",
            self.root,
            self.indexed_files,
            self.import_cycles,
            self.boundary_violations,
            self.unresolved_imports
        )?;
        for file in &self.files {
            writeln!(
                f,
                "\n## {} ({}, rank {:.5}{})",
                file.path,
                file.lang,
                file.rank,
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
        writeln!(
            f,
            "{} ({}{}{})",
            self.path,
            self.lang,
            if self.generated { ", generated" } else { "" },
            if self.parsed { "" } else { ", not parsed" }
        )?;
        if let Some(p) = &self.package {
            writeln!(f, "package: {p}")?;
        }
        list(
            f,
            "imports",
            &self
                .imports
                .iter()
                .map(|d| format!("{} ({}, line {})", d.path, d.kind, d.line))
                .collect::<Vec<_>>(),
        )?;
        list(f, "external imports", &self.external_imports)?;
        list(
            f,
            "unresolved imports",
            &self
                .unresolved_imports
                .iter()
                .map(|u| format!("{} (line {})", u.specifier, u.line))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            &format!("dependents ({} transitive)", self.transitive_dependents),
            &self
                .dependents
                .iter()
                .map(|d| format!("{} ({})", d.path, d.kind))
                .collect::<Vec<_>>(),
        )?;
        list(f, "tests", &self.tests)?;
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
            "changes together with",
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
        list(
            f,
            "symbols",
            &self
                .symbols
                .iter()
                .map(|s| {
                    format!(
                        "{}:{} {} {}{}",
                        self.path,
                        s.line,
                        s.kind,
                        s.name,
                        if s.exported { " (exported)" } else { "" }
                    )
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
        }
        for h in &self.hits {
            writeln!(
                f,
                "{}:{} {} {}{}",
                h.path,
                h.line,
                h.kind,
                h.name,
                if h.exported { " (exported)" } else { "" }
            )?;
            for line in h.signature.lines() {
                writeln!(f, "    {line}")?;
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
        list(f, "changed", &self.changed)?;
        list(
            f,
            "dependents",
            &self
                .dependents
                .iter()
                .map(|d| format!("{} (depth {})", d.path, d.depth))
                .collect::<Vec<_>>(),
        )?;
        list(f, "tests", &self.tests)?;
        list(f, "reviewers", &self.reviewers)?;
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
                "{} — {} commits; codeowners: {}; main developer: {}",
                o.path,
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
