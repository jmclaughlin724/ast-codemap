mod context;
mod diagnostics;
mod display;
mod map;
mod page;
mod queries;

use std::{
    collections::{BTreeMap, HashSet},
    path::{Component, Path},
};

use anyhow::{Context, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    facts::SymbolKind,
    graph::Graph,
    history::{self, Coupled, Developer},
    owners::{CodeOwners, Owned, OwnersError},
    project::{GitState, ManifestInfo},
    repo::{Repo, rel_string},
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

pub(super) fn path_filter(repo: &Repo, input: &str) -> Result<Option<String>> {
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

pub(super) fn under(path: &str, prefix: Option<&str>) -> bool {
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

pub fn repo_map(
    ctx: &Ctx<'_>,
    focus: &[String],
    limit: Option<usize>,
    max_chars: Option<usize>,
) -> Result<RepoMap> {
    map::build_repo_map(ctx, focus, limit, max_chars)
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

pub struct BatchContext {
    pub graph: Graph,
    pub known_tests: HashSet<String>,
    pub codeowners: Option<CodeOwners>,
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
    context::build_file_context_with_batch(ctx, batch, path, max_chars)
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
    queries::build_symbol_search(
        ctx,
        query,
        kind,
        path_prefix,
        exported_only,
        limit,
        max_chars,
    )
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
    queries::build_impact(ctx, paths, base, max_chars)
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
    queries::build_ownership(ctx, prefix, max_chars)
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
    diagnostics::build_structural_diagnostics(ctx, graph, pre)
}

pub fn diagnostics(
    ctx: &Ctx<'_>,
    shared_graph: Option<&Graph>,
    prefix: Option<&str>,
    max_chars: Option<usize>,
) -> Result<Diagnostics> {
    diagnostics::build_diagnostics(ctx, shared_graph, prefix, max_chars)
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
    queries::build_project_info(ctx, max_chars)
}
