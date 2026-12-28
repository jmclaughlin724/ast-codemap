use std::collections::{BTreeSet, HashSet};

use anyhow::{Context, Result, bail};
use rusqlite::{OptionalExtension, params};

use super::{
    BatchContext, Ctx, DEFAULT_MAX_CHARS, Dep, FileContext, Page, SymbolOut, UnresolvedImport,
    normalize_path,
};
use crate::{
    analysis::imports::is_unresolved_import,
    facts::ImportKind,
    graph::Graph,
    history,
    inventory::workspace::{cached_jest_configs, cached_workspaces},
    lang::js::JestMatcher,
    owners::CodeOwners,
    repo::{Lang, rel_string},
};

pub(super) fn test_files(ctx: &Ctx<'_>) -> Result<HashSet<String>> {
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

impl BatchContext {
    pub fn load(ctx: &Ctx<'_>) -> Result<BatchContext> {
        Ok(BatchContext {
            graph: Graph::load(ctx.store.conn())?,
            known_tests: test_files(ctx)?,
            codeowners: CodeOwners::load(&ctx.repo.root)?,
        })
    }
}

pub(super) fn build_file_context_with_batch(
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
