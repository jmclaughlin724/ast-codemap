use anyhow::Result;

use super::{
    BoundaryViolation, Ctx, DEFAULT_MAX_CHARS, Diagnostics, IndirectImportOut, IndirectionOut,
    Page, ParseErrorOut, PassThroughWrapperOut, StructuralDiagnostics, UnparsedFile,
    UnresolvedImport, path_filter, under,
};
use crate::{
    analysis::{
        imports::is_unresolved_import,
        indirections::{indexed_indirect_imports, indexed_pass_through_wrappers},
    },
    facts::ImportKind,
    graph::Graph,
    owners::CodeOwners,
};

pub(super) fn build_structural_diagnostics(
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

pub(super) fn build_diagnostics(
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
    } = build_structural_diagnostics(ctx, graph, pre)?;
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
