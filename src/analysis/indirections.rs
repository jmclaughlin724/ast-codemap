use super::{
    Analysis,
    findings::{CanonicalOwner, FindingKind, ProposedFinding},
    is_dedicated_test_path, is_js_lang,
    ownership::generated_first,
};
use crate::{
    facts::{
        Extracted, Forwarder, Import, ImportKind, Indirection, IndirectionKind, Symbol, SymbolKind,
    },
    repo::Lang,
};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
};

fn db_export_declaration(conn: &Connection, target: &str, name: &str) -> Result<Option<bool>> {
    let mut stmt = conn.prepare_cached(
        "SELECT f.parsed,
                EXISTS (
                    SELECT 1 FROM symbols s
                    WHERE s.file_id = f.id AND s.name = ?2 AND s.exported = 1 AND s.test_only = 0 AND s.kind <> 'method'
                )
         FROM files f
         WHERE f.path = ?1",
    )?;
    let row: Option<(bool, bool)> = stmt
        .query_row(params![target, name], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    Ok(row.and_then(|(parsed, declared)| parsed.then_some(declared)))
}

struct DeclaringRow {
    path: String,
    line: u32,
    name: String,
    kind: SymbolKind,
    signature: String,
    generated: bool,
}

fn db_declaring_rows(
    conn: &Connection,
    name: &str,
    excluded_paths: &HashSet<String>,
) -> Result<Vec<DeclaringRow>> {
    let mut stmt = conn.prepare_cached(
        "SELECT f.path, f.lang, s.line, s.name, s.kind, s.signature, f.generated
         FROM symbols s
         JOIN files f ON f.id = s.file_id
         WHERE s.name = ?1
           AND s.exported = 1
           AND s.test_only = 0
           AND s.kind <> 'method'
         ORDER BY f.generated DESC, f.path, s.line",
    )?;
    let mut rows = stmt.query([name])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let path: String = r.get(0)?;
        if excluded_paths.contains(&path)
            || is_dedicated_test_path(&path)
            || !is_js_lang(r.get::<_, Option<Lang>>(1)?)
        {
            continue;
        }
        out.push(DeclaringRow {
            path,
            line: r.get(2)?,
            name: r.get(3)?,
            kind: r.get::<_, String>(4)?.parse()?,
            signature: r.get(5)?,
            generated: r.get(6)?,
        });
    }
    Ok(out)
}

fn query_db_declaring_owners(
    conn: &Connection,
    name: &str,
    excluded_paths: &HashSet<String>,
    lookup: &Analysis<'_>,
) -> Result<Vec<CanonicalOwner>> {
    let mut owners = Vec::new();
    let mut generated_owners = Vec::new();
    for row in db_declaring_rows(conn, name, excluded_paths)? {
        let owner = lookup.enrich(row.path, row.line, row.name, row.kind, row.signature)?;
        if row.generated {
            generated_owners.push(owner);
        } else {
            owners.push(owner);
        }
    }
    Ok(generated_first(generated_owners, owners))
}

struct UndeclaredImport<'i> {
    line: u32,
    name: &'i str,
    target: &'i str,
}

fn undeclared_imports<'i>(
    conn: &Connection,
    overlay_exports: &HashMap<String, HashSet<String>>,
    imports: &'i [Import],
) -> Result<Vec<UndeclaredImport<'i>>> {
    let mut out = Vec::new();
    for imp in imports {
        if imp.kind == ImportKind::ReExport || imp.external {
            continue;
        }
        let Some(target) = imp.target.as_deref() else {
            continue;
        };
        if !is_js_lang(Lang::from_path(Path::new(target))) {
            continue;
        }
        for name in imp.symbols.lines() {
            if matches!(name, "" | "*" | "default") {
                continue;
            }
            let declared = match overlay_exports.get(target) {
                Some(names) => Some(names.contains(name)),
                None => db_export_declaration(conn, target, name)?,
            };
            if declared == Some(false) {
                out.push(UndeclaredImport {
                    line: imp.line,
                    name,
                    target,
                });
            }
        }
    }
    Ok(out)
}

#[derive(Default)]
struct ModuleBindings {
    declared: HashSet<String>,
    bound: HashMap<String, String>,
}

impl ModuleBindings {
    fn of(x: &Extracted) -> ModuleBindings {
        ModuleBindings {
            declared: x
                .symbols
                .iter()
                .filter(|s| !s.test_only && s.kind != SymbolKind::Method)
                .map(|s| s.name.clone())
                .collect(),
            bound: x
                .import_bindings
                .iter()
                .map(|b| (b.name.clone(), b.origin.clone()))
                .collect(),
        }
    }

    fn rebound(&self, name: &str) -> Option<String> {
        if self.declared.contains(name) {
            return None;
        }
        self.bound.get(name).cloned()
    }
}

fn db_rebound_origin(conn: &Connection, target: &str, name: &str) -> Result<Option<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT b.origin
         FROM import_bindings b
         JOIN files f ON f.id = b.file_id
         WHERE f.path = ?1
           AND b.name = ?2
           AND NOT EXISTS (
               SELECT 1 FROM symbols s
               WHERE s.file_id = f.id AND s.name = ?2 AND s.test_only = 0 AND s.kind <> 'method'
           )
         ORDER BY b.line
         LIMIT 1",
    )?;
    Ok(stmt
        .query_row(params![target, name], |r| r.get(0))
        .optional()?)
}

struct ReboundImport<'i> {
    line: u32,
    name: &'i str,
    target: &'i str,
    origin: String,
}

fn rebound_imports<'i>(
    conn: &Connection,
    overlay_bindings: &HashMap<String, ModuleBindings>,
    imports: &'i [Import],
) -> Result<Vec<ReboundImport<'i>>> {
    let mut out = Vec::new();
    for imp in imports {
        if imp.external {
            continue;
        }
        let Some(target) = imp.target.as_deref() else {
            continue;
        };
        if !matches!(
            Lang::from_path(Path::new(target)),
            Some(Lang::Rust | Lang::Python)
        ) {
            continue;
        }
        for name in imp.symbols.lines() {
            if matches!(name, "" | "*") {
                continue;
            }
            let origin = match overlay_bindings.get(target) {
                Some(module) => module.rebound(name),
                None => db_rebound_origin(conn, target, name)?,
            };
            if let Some(origin) = origin {
                out.push(ReboundImport {
                    line: imp.line,
                    name,
                    target,
                    origin,
                });
            }
        }
    }
    Ok(out)
}

pub struct IndexedIndirectImport {
    pub path: String,
    pub line: u32,
    pub name: String,
    pub target: String,
    pub declared_in: Vec<String>,
}

pub fn indexed_indirect_imports(conn: &Connection) -> Result<Vec<IndexedIndirectImport>> {
    let mut stmt = conn.prepare(
        "SELECT id, path FROM files WHERE parsed = 1 AND lang IS NOT NULL ORDER BY path",
    )?;
    let files: Vec<(i64, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let no_overlay = HashMap::new();
    let no_bindings = HashMap::new();
    let no_exclusions = HashSet::new();
    let mut out = Vec::new();
    for (file_id, path) in files {
        let imports = db_imports(conn, file_id)?;
        for rebound in rebound_imports(conn, &no_bindings, &imports)? {
            out.push(IndexedIndirectImport {
                path: path.clone(),
                line: rebound.line,
                name: rebound.name.to_string(),
                target: rebound.target.to_string(),
                declared_in: declaring_row(conn, rebound.target, &rebound.origin)?
                    .map(|row| format!("{}:{}", row.path, row.line))
                    .into_iter()
                    .collect(),
            });
        }
        if !is_js_lang(Lang::from_path(Path::new(&path))) {
            continue;
        }
        for undeclared in undeclared_imports(conn, &no_overlay, &imports)? {
            let declared_in: Vec<String> =
                db_declaring_rows(conn, undeclared.name, &no_exclusions)?
                    .into_iter()
                    .map(|row| format!("{}:{}", row.path, row.line))
                    .collect();
            if declared_in.is_empty() {
                continue;
            }
            out.push(IndexedIndirectImport {
                path: path.clone(),
                line: undeclared.line,
                name: undeclared.name.to_string(),
                target: undeclared.target.to_string(),
                declared_in,
            });
        }
    }
    Ok(out)
}

pub(super) struct ImportOwnership<'a> {
    conn: &'a Connection,
    exports: HashMap<String, HashSet<String>>,
    declarations: HashMap<String, &'a [Symbol]>,
    bindings: HashMap<String, ModuleBindings>,
    excluded_paths: &'a HashSet<String>,
    lookup: &'a Analysis<'a>,
}

impl<'a> ImportOwnership<'a> {
    pub(super) fn new(
        conn: &'a Connection,
        lookup: &'a Analysis<'a>,
        excluded_paths: &'a HashSet<String>,
        files: &'a [(String, Lang, Extracted)],
    ) -> Self {
        let mut exports = HashMap::new();
        let mut declarations = HashMap::new();
        let mut bindings = HashMap::new();
        for (path, lang, facts) in files.iter().filter(|(_, _, x)| x.parsed) {
            match lang {
                Lang::TypeScript | Lang::JavaScript => {
                    declarations.insert(path.clone(), facts.symbols.as_slice());
                    exports.insert(
                        path.clone(),
                        facts
                            .symbols
                            .iter()
                            .filter(|s| s.exported && s.kind != SymbolKind::Method)
                            .map(|s| s.name.clone())
                            .collect(),
                    );
                }
                Lang::Rust | Lang::Python => {
                    bindings.insert(path.clone(), ModuleBindings::of(facts));
                }
                Lang::Go => {}
            }
        }
        Self {
            conn,
            lookup,
            excluded_paths,
            exports,
            declarations,
            bindings,
        }
    }

    pub(super) fn check(
        &self,
        path: &str,
        imports: &[Import],
        indirections: &[Indirection],
        forwarders: &[Forwarder],
    ) -> Result<Vec<ProposedFinding>> {
        let mut findings =
            indirection_findings(self.conn, self.lookup, path, indirections, imports)?;
        findings.extend(self.indirect_imports(path, imports)?);
        findings.extend(pass_through_wrappers(path, forwarders, imports));
        Ok(findings)
    }

    fn indirect_imports(&self, rel: &str, imports: &[Import]) -> Result<Vec<ProposedFinding>> {
        let mut findings = Vec::new();
        for ReboundImport {
            line,
            name,
            target,
            origin,
        } in rebound_imports(self.conn, &self.bindings, imports)?
        {
            findings.push(ProposedFinding {
                path: rel.to_string(),
                line,
                kind: FindingKind::IndirectImport {
                    name: name.to_string(),
                    target: target.to_string(),
                    owners: declaring_owner(self.conn, self.lookup, target, &origin)?
                        .into_iter()
                        .collect(),
                },
            });
        }
        for UndeclaredImport { line, name, target } in
            undeclared_imports(self.conn, &self.exports, imports)?
        {
            let mut owners =
                query_db_declaring_owners(self.conn, name, self.excluded_paths, self.lookup)?;
            for (path, declarations) in &self.declarations {
                if path == target
                    || is_dedicated_test_path(path)
                    || !self
                        .exports
                        .get(path)
                        .is_some_and(|exports| exports.contains(name))
                {
                    continue;
                }
                let overlay_owners = declarations
                    .iter()
                    .filter(|symbol| {
                        symbol.exported && symbol.name == name && symbol.kind != SymbolKind::Method
                    })
                    .map(|symbol| {
                        self.lookup.enrich(
                            path.clone(),
                            symbol.line,
                            symbol.name.clone(),
                            symbol.kind,
                            symbol.signature.clone(),
                        )
                    })
                    .collect::<Result<Vec<_>>>()?;
                owners.extend(overlay_owners);
            }
            owners.sort_by(|a, b| {
                a.path
                    .cmp(&b.path)
                    .then_with(|| a.line.cmp(&b.line))
                    .then_with(|| <&'static str>::from(a.kind).cmp(<&'static str>::from(b.kind)))
            });
            owners.dedup_by(|a, b| a.path == b.path && a.name == b.name && a.kind == b.kind);
            if owners.is_empty() {
                continue;
            }
            findings.push(ProposedFinding {
                path: rel.to_string(),
                line,
                kind: FindingKind::IndirectImport {
                    name: name.to_string(),
                    target: target.to_string(),
                    owners,
                },
            });
        }
        Ok(findings)
    }
}

fn pass_through_wrappers(
    rel: &str,
    forwarders: &[Forwarder],
    imports: &[Import],
) -> Vec<ProposedFinding> {
    let mut findings = Vec::new();
    for forwarder in forwarders {
        let target = match &forwarder.specifier {
            Some(specifier) => imports
                .iter()
                .find(|imp| &imp.specifier == specifier)
                .and_then(|imp| imp.target.clone())
                .unwrap_or_else(|| specifier.clone()),
            None => rel.to_string(),
        };
        findings.push(ProposedFinding {
            path: rel.to_string(),
            line: forwarder.line,
            kind: FindingKind::PassThroughWrapper {
                name: forwarder.name.clone(),
                callee: forwarder.callee.clone(),
                target,
            },
        });
    }
    findings
}

fn declaring_owner(
    conn: &Connection,
    lookup: &Analysis<'_>,
    start: &str,
    name: &str,
) -> Result<Option<CanonicalOwner>> {
    declaring_row(conn, start, name)?
        .map(|row| lookup.enrich(row.path, row.line, row.name, row.kind, row.signature))
        .transpose()
}

fn declaring_row(conn: &Connection, start: &str, name: &str) -> Result<Option<DeclaringRow>> {
    let mut declared = conn.prepare_cached(
        "SELECT s.line, s.kind, s.signature, f.generated
         FROM symbols s
         JOIN files f ON f.id = s.file_id
         WHERE f.path = ?1 AND s.name = ?2 AND s.test_only = 0 AND s.kind <> 'method'
         ORDER BY s.exported DESC, s.line
         LIMIT 1",
    )?;
    let mut onward = conn.prepare_cached(
        "SELECT i.target, i.symbols
         FROM imports i
         JOIN files f ON f.id = i.src
         WHERE f.path = ?1 AND i.target IS NOT NULL",
    )?;
    let mut queue = VecDeque::from([start.to_string()]);
    let mut seen = HashSet::new();
    while let Some(path) = queue.pop_front() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let row: Option<(u32, String, String, bool)> = declared
            .query_row(params![path, name], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?;
        if let Some((line, kind, signature, generated)) = row {
            return Ok(Some(DeclaringRow {
                path,
                line,
                name: name.to_string(),
                kind: kind.parse()?,
                signature,
                generated,
            }));
        }
        let mut rows = onward.query([&path])?;
        while let Some(r) = rows.next()? {
            let symbols: String = r.get(1)?;
            if symbols.lines().any(|s| s == name || s == "*") {
                queue.push_back(r.get(0)?);
            }
        }
    }
    Ok(None)
}

fn indirection_findings(
    conn: &Connection,
    lookup: &Analysis<'_>,
    rel: &str,
    indirections: &[Indirection],
    imports: &[Import],
) -> Result<Vec<ProposedFinding>> {
    let mut findings = Vec::with_capacity(indirections.len());
    for indirection in indirections {
        let specifier = indirection.specifier.trim_start_matches("::");
        let target = imports
            .iter()
            .filter(|imp| imp.specifier == specifier)
            .find_map(|imp| imp.target.as_deref());
        let owners = match target {
            None => Vec::new(),
            Some(target) => {
                let base = indirection
                    .name
                    .split_once('.')
                    .map_or(indirection.name.as_str(), |(base, _)| base);
                let declared = match base {
                    "*" | "default" => None,
                    name => declaring_owner(conn, lookup, target, name)?,
                };
                let owner = match declared {
                    Some(owner) => owner,
                    None => lookup.enrich(
                        target.to_string(),
                        1,
                        target.to_string(),
                        SymbolKind::Module,
                        indirection.specifier.clone(),
                    )?,
                };
                vec![owner]
            }
        };
        let kind = match indirection.kind {
            IndirectionKind::Alias => FindingKind::Alias {
                name: indirection.name.clone(),
                specifier: indirection.specifier.clone(),
                owners,
            },
            IndirectionKind::TypeAssertion => FindingKind::TypeAssertion {
                name: indirection.name.clone(),
            },
            IndirectionKind::ReExport => FindingKind::ReExport {
                name: indirection.name.clone(),
                specifier: indirection.specifier.clone(),
                owners,
            },
            IndirectionKind::GlobImport => FindingKind::GlobImport {
                specifier: indirection.specifier.clone(),
                owners,
            },
        };
        findings.push(ProposedFinding {
            path: rel.to_string(),
            line: indirection.line,
            kind,
        });
    }
    Ok(findings)
}

pub(super) fn db_indirections(conn: &Connection, file_id: i64) -> Result<Vec<Indirection>> {
    let mut stmt = conn.prepare_cached(
        "SELECT kind, name, specifier, line FROM indirections WHERE file_id = ?1 ORDER BY line, name",
    )?;
    let mut rows = stmt.query([file_id])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(Indirection {
            kind: r.get::<_, String>(0)?.parse()?,
            name: r.get(1)?,
            specifier: r.get(2)?,
            line: r.get(3)?,
        });
    }
    Ok(out)
}

pub(super) fn db_imports(conn: &Connection, file_id: i64) -> Result<Vec<Import>> {
    let mut stmt = conn.prepare_cached(
        "SELECT specifier, target, kind, line, external, weight, symbols FROM imports WHERE src = ?1",
    )?;
    let mut rows = stmt.query([file_id])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(Import {
            specifier: r.get(0)?,
            target: r.get(1)?,
            kind: r.get(2)?,
            line: r.get(3)?,
            external: r.get(4)?,
            weight: r.get(5)?,
            symbols: r.get(6)?,
        });
    }
    Ok(out)
}

pub(super) fn db_forwarders(conn: &Connection, file_id: i64) -> Result<Vec<Forwarder>> {
    let mut stmt = conn.prepare_cached(
        "SELECT name, line, callee, specifier FROM forwarders WHERE file_id = ?1 ORDER BY line, name",
    )?;
    let mut rows = stmt.query([file_id])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(Forwarder {
            name: r.get(0)?,
            line: r.get(1)?,
            callee: r.get(2)?,
            specifier: r.get(3)?,
        });
    }
    Ok(out)
}

pub struct IndexedWrapper {
    pub path: String,
    pub line: u32,
    pub name: String,
    pub callee: String,
    pub target: String,
}

pub fn indexed_pass_through_wrappers(conn: &Connection) -> Result<Vec<IndexedWrapper>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT f.id, f.path FROM forwarders w JOIN files f ON f.id = w.file_id ORDER BY f.path",
    )?;
    let files: Vec<(i64, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (file_id, path) in files {
        let imports = db_imports(conn, file_id)?;
        for finding in pass_through_wrappers(&path, &db_forwarders(conn, file_id)?, &imports) {
            if let FindingKind::PassThroughWrapper {
                name,
                callee,
                target,
            } = finding.kind
            {
                out.push(IndexedWrapper {
                    path: finding.path,
                    line: finding.line,
                    name,
                    callee,
                    target,
                });
            }
        }
    }
    Ok(out)
}
