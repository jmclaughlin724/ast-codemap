use super::{
    Analysis, cohesion,
    duplicates::{BatchOwners, SymbolChecks, db_existing_symbol_keys},
    findings::{FindingKind, ProposedFinding},
    imports::{LineProblem, classify, count_weighted_file_problems, is_unresolved_import},
    indirections::ImportOwnership,
    is_dedicated_test_path, is_js_lang,
    overlay::resolve_imports,
};
use crate::{
    facts::{Extracted, Import, ImportKind},
    graph::Graph,
    inventory::{
        discovery::{generated_paths, is_ts_config_name},
        linking::JsRelink,
        workspace::proposed_js_workspaces,
    },
    lang::{Extractors, js, tags},
    repo::{Lang, Repo},
    store::Store,
};
use anyhow::{Context, Result};
use rusqlite::Connection;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
};

pub struct ProposedAnalysis {
    pub reviews: Vec<String>,
    pub findings: Vec<ProposedFinding>,
    pub proposed_texts: HashMap<String, String>,
}

fn db_existing_parse_errors(conn: &Connection, rel: &str) -> Result<HashMap<String, usize>> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT pe.reason
         FROM parse_errors pe
         JOIN files f ON f.id = pe.file_id
         WHERE f.path = ?1",
    )?;
    let mut rows = stmt.query([rel])?;
    while let Some(r) = rows.next()? {
        let reason: String = r.get(0)?;
        *counts.entry(reason).or_insert(0) += 1;
    }
    Ok(counts)
}

struct Proposal {
    visible: HashSet<String>,
    staged: Vec<(String, PathBuf, Lang, Vec<u8>)>,
    removed: HashSet<String>,
    affected: BTreeMap<String, Vec<(String, ImportKind, u32)>>,
}

impl Proposal {
    fn stage(
        repo: &Repo,
        conn: &Connection,
        proposed: &[(PathBuf, Vec<u8>)],
        removed: &[PathBuf],
    ) -> Result<Self> {
        let mut writes = BTreeMap::new();
        for (abs, bytes) in proposed {
            if let Some(rel) = repo.relative_or_uncreated(abs)? {
                writes.insert(rel, bytes.as_slice());
            }
        }
        let mut removed_rels = HashSet::new();
        for rem in removed {
            if let Some(rel) = repo.relative_or_uncreated(rem)? {
                removed_rels.insert(rel);
            }
        }
        let mut selection = crate::inventory::selection::Selection::new(repo)?;
        let roots = selection.apply_rules(
            removed_rels.iter().map(String::as_str),
            writes.iter().map(|(rel, bytes)| (rel.as_str(), *bytes)),
        )?;
        let mut visible = HashSet::new();
        let mut staged = Vec::new();
        for (rel, bytes) in &writes {
            if !selection.includes(rel)? {
                removed_rels.insert(rel.clone());
                continue;
            }
            removed_rels.remove(rel);
            visible.insert(rel.clone());
            let path = repo.root.join(rel);
            if let Some(lang) = Lang::from_path(&path) {
                staged.push((rel.clone(), path, lang, bytes.to_vec()));
            }
        }
        if !roots.is_empty() {
            let indexed = conn
                .prepare("SELECT path FROM files")?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<HashSet<_>>>()?;
            for rel in &indexed {
                if !selection.includes(rel)? {
                    removed_rels.insert(rel.clone());
                }
            }
            for root in &roots {
                if root.ancestors().skip(1).any(|p| roots.contains(p)) {
                    continue;
                }
                for rel in selection.visible_files(root)? {
                    if indexed.contains(&rel)
                        || writes.contains_key(&rel)
                        || std::path::Path::new(&rel)
                            .ancestors()
                            .filter_map(|p| p.to_str())
                            .any(|p| removed_rels.contains(p))
                    {
                        continue;
                    }
                    let path = repo.root.join(&rel);
                    if let Some(lang) = Lang::from_path(&path) {
                        let bytes = std::fs::read(&path)
                            .with_context(|| format!("reading newly visible source {rel}"))?;
                        staged.push((rel.clone(), path, lang, bytes));
                    }
                    visible.insert(rel);
                }
            }
        }
        let mut affected = BTreeMap::new();
        if !removed_rels.is_empty() {
            let mut callers = conn.prepare(
            "SELECT f.path, f.lang, i.specifier, i.kind, i.line FROM imports i
             JOIN files f ON f.id = i.src WHERE i.target IN (SELECT value FROM json_each(?1)) ORDER BY f.path, i.line, i.specifier",
        )?;
            let mut rows = callers.query([serde_json::to_string(&removed_rels)?])?;
            while let Some(row) = rows.next()? {
                let path: String = row.get(0)?;
                if removed_rels.contains(&path) || visible.contains(&path) {
                    continue;
                }
                if !affected.contains_key(&path) {
                    let abs = repo.root.join(&path);
                    let bytes =
                        std::fs::read(&abs).with_context(|| format!("reading dependent {path}"))?;
                    staged.push((path.clone(), abs, row.get(1)?, bytes));
                }
                affected.entry(path).or_insert_with(Vec::new).push((
                    row.get::<_, String>(2)?,
                    row.get::<_, ImportKind>(3)?,
                    row.get::<_, u32>(4)?,
                ));
            }
        }
        Ok(Self {
            visible,
            staged,
            removed: removed_rels,
            affected,
        })
    }
}

#[derive(Default)]
struct OverlayEdges {
    load: HashMap<String, Vec<String>>,
    all: HashMap<String, Vec<(String, ImportKind, u32)>>,
}

impl OverlayEdges {
    fn check_imports(
        &mut self,
        conn: &Connection,
        repo: &Repo,
        rel: &str,
        imports: &[Import],
        previous: Option<&[(String, ImportKind, u32)]>,
        findings: &mut Vec<ProposedFinding>,
    ) -> Result<()> {
        let mut before_counts = count_weighted_file_problems(conn, repo, rel)?;
        let mut after_entries: Vec<(LineProblem, usize)> = Vec::new();
        let mut load_targets = Vec::new();
        let mut all_targets = Vec::new();
        for imp in imports {
            let w = usize::try_from(imp.weight.max(1))?;
            if let Some(target) = &imp.target {
                if imp.kind.is_load_time() {
                    load_targets.push(target.clone());
                }
                all_targets.push((target.clone(), imp.kind, imp.line));
            }
            for problem in classify(
                repo,
                rel,
                &imp.specifier,
                imp.kind,
                imp.target.as_deref(),
                imp.external,
            ) {
                after_entries.push((
                    LineProblem {
                        problem,
                        line: imp.line,
                    },
                    w,
                ));
            }
        }
        if let Some(previous) = previous {
            for (specifier, kind, line) in previous {
                if !imports.iter().any(|i| {
                    i.line == *line
                        && i.specifier == *specifier
                        && i.kind == *kind
                        && (i.target.is_some() || (!i.external && is_unresolved_import(i.kind)))
                }) {
                    findings.push(ProposedFinding {
                        path: rel.to_owned(),
                        line: *line,
                        kind: FindingKind::UnresolvedImport {
                            specifier: specifier.clone(),
                        },
                    });
                }
            }
        }
        self.load.insert(rel.to_owned(), load_targets);
        self.all.insert(rel.to_owned(), all_targets);
        for (lp, w) in after_entries {
            let existing = before_counts.get_mut(&lp.problem);
            let added = match existing {
                Some(rem) if *rem >= w => {
                    *rem -= w;
                    false
                }
                Some(rem) => {
                    *rem = 0;
                    true
                }
                None => true,
            };
            if !added {
                continue;
            }
            findings.push(lp.finding(rel));
        }
        Ok(())
    }
    fn check_graph(
        mut self,
        graph: &Graph,
        repo: &Repo,
        overlay_rels: &HashSet<String>,
        removed_rels: &HashSet<String>,
        findings: &mut Vec<ProposedFinding>,
    ) {
        for rel in removed_rels {
            self.load.insert(rel.clone(), Vec::new());
        }
        for cycle in graph.new_cycles_with_overlay(&self.load) {
            let anchor = cycle
                .iter()
                .find(|p| overlay_rels.contains(*p))
                .cloned()
                .unwrap_or_else(|| cycle.first().cloned().unwrap_or_default());
            findings.push(ProposedFinding {
                path: anchor,
                line: 1,
                kind: FindingKind::Cycle { cycle },
            });
        }

        if repo.config.has_transitive_boundaries() {
            for v in graph.new_transitive_boundary_violations_with_overlay(
                &repo.config,
                &self.all,
                removed_rels,
            ) {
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
}

pub fn analyze_proposed_edits(
    repo: &Repo,
    store: &Store,
    ex: &Extractors,
    proposed: &[(PathBuf, Vec<u8>)],
    removed: &[PathBuf],
) -> Result<ProposedAnalysis> {
    let conn = store.conn();
    let Proposal {
        visible,
        mut staged,
        removed: mut removed_rels,
        mut affected,
    } = Proposal::stage(repo, conn, proposed, removed)?;
    let resolver_input = visible.iter().chain(&removed_rels).any(|rel| {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        name == "package.json" || is_ts_config_name(name)
    });
    if staged.is_empty() && removed_rels.is_empty() && !resolver_input {
        return Ok(ProposedAnalysis {
            reviews: Vec::new(),
            findings: Vec::new(),
            proposed_texts: HashMap::new(),
        });
    }

    let has_js = resolver_input || staged.iter().any(|(_, _, lang, _)| is_js_lang(Some(*lang)));
    let (overlay_resolvers, js_workspaces) = if has_js {
        let fs = js::OverlayFs::with_files(&repo.root, proposed, removed);
        let workspaces = proposed_js_workspaces(&repo.root, conn, &visible, &removed_rels, &fs)?;
        let resolvers = js::Resolvers::new(fs);
        let added = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM json_each(?1) v
                           WHERE NOT EXISTS(SELECT 1 FROM files WHERE path = v.value))",
            [serde_json::to_string(&visible)?],
            |row| row.get::<_, bool>(0),
        )?;
        if resolver_input || added {
            let replaced = visible
                .iter()
                .chain(&removed_rels)
                .chain(affected.keys())
                .cloned()
                .collect();
            let relink = JsRelink::prepare(repo, conn, &resolvers, &workspaces, replaced)?;
            for path in relink.changed_callers() {
                let abs = repo.root.join(path);
                let lang = Lang::from_path(&abs).context("missing language for indexed caller")?;
                let bytes = std::fs::read(&abs)
                    .with_context(|| format!("reading displaced caller {path}"))?;
                staged.push((path.to_owned(), abs, lang, bytes));
                affected.entry(path.to_owned()).or_default();
            }
        }
        (Some(resolvers), workspaces)
    } else {
        (None, HashMap::new())
    };
    let mut overlay_rels: HashSet<String> = HashSet::with_capacity(staged.len());
    let mut excluded_db_rels = removed_rels.clone();
    let mut proposed_texts: HashMap<String, String> = HashMap::with_capacity(staged.len());
    let mut reviews = Vec::new();
    let mut extracted: Vec<(String, Lang, Extracted)> = Vec::with_capacity(staged.len());
    let mut worker = tags::Worker::default();
    for (rel, abs, lang, bytes) in &staged {
        overlay_rels.insert(rel.clone());
        excluded_db_rels.insert(rel.clone());
        if let Ok(text) = std::str::from_utf8(bytes) {
            proposed_texts.insert(rel.clone(), text.to_string());
        }
        let x = if matches!(lang, Lang::TypeScript | Lang::JavaScript)
            && let Ok(src) = std::str::from_utf8(bytes)
            && let Some(resolvers) = &overlay_resolvers
        {
            js::extract(abs, &repo.root, src, resolvers, &js_workspaces)?
        } else {
            ex.extract(repo, *lang, abs, bytes, &js_workspaces, &mut worker)?
        };
        extracted.push((rel.clone(), *lang, x));
    }
    for rel in &overlay_rels {
        removed_rels.remove(rel);
    }
    resolve_imports(repo, conn, &visible, &removed_rels, &mut extracted)?;
    let generated = generated_paths(repo, extracted.iter().map(|(rel, _, _)| rel.as_str()))?;
    let implementation: BTreeMap<_, _> = extracted
        .iter()
        .filter(|(rel, _, x)| {
            x.parsed
                && x.parse_errors.is_empty()
                && !generated.contains(rel.as_str())
                && cohesion::implementation_path(rel)
        })
        .map(|(rel, _, x)| (rel.as_str(), x))
        .collect();
    let consumers = cohesion::Consumers::proposed(&implementation, &excluded_db_rels);
    for (&rel, x) in &implementation {
        if !affected.contains_key(rel)
            && let Some(text) = proposed_texts.get(rel)
            && let Some(note) = cohesion::review(repo, conn, rel, x, text, &consumers)?
        {
            reviews.push(note);
        }
    }
    if let Some(resolvers) = &overlay_resolvers {
        consumers.review_providers(repo, conn, resolvers, &js_workspaces, &mut reviews)?;
    }
    cohesion::review_visibility(conn, &implementation, &removed_rels, &mut reviews)?;

    let lookup = Analysis::load(repo, conn)?;
    let import_ownership = ImportOwnership::new(conn, &lookup, &excluded_db_rels, &extracted);
    let mut batch = BatchOwners::default();
    let mut findings = Vec::new();
    let mut edges = OverlayEdges::default();
    for (rel, lang, x) in &extracted {
        if !x.parsed {
            findings.push(ProposedFinding {
                path: rel.clone(),
                line: 1,
                kind: FindingKind::ParseError {
                    reason: x
                        .unparsed_reason
                        .clone()
                        .unwrap_or_else(|| "unparseable source".to_string()),
                },
            });
            continue;
        }
        let mut before_parse = db_existing_parse_errors(conn, rel)?;
        for pe in &x.parse_errors {
            if let Some(count) = before_parse.get_mut(&pe.reason)
                && *count > 0
            {
                *count -= 1;
                continue;
            }
            findings.push(ProposedFinding {
                path: rel.clone(),
                line: pe.line,
                kind: FindingKind::ParseError {
                    reason: pe.reason.clone(),
                },
            });
        }

        edges.check_imports(
            conn,
            repo,
            rel,
            &x.imports,
            affected.get(rel).map(Vec::as_slice),
            &mut findings,
        )?;
        if affected.contains_key(rel) {
            continue;
        }
        findings.extend(import_ownership.check(rel, &x.imports, &x.indirections, &x.forwarders)?);
        if is_dedicated_test_path(rel) {
            continue;
        }
        let family = lang.family();
        let mut checks = SymbolChecks {
            repo,
            conn,
            lookup: &lookup,
            excluded: &excluded_db_rels,
            baseline: db_existing_symbol_keys(conn, rel, family)?,
            peers: Some(&mut batch),
        };
        for symbol in &x.symbols {
            checks.check(rel, *lang, symbol, &mut findings)?;
        }
    }

    edges.check_graph(
        &lookup.graph,
        repo,
        &overlay_rels,
        &removed_rels,
        &mut findings,
    );
    reviews.sort();
    Ok(ProposedAnalysis {
        reviews,
        findings,
        proposed_texts,
    })
}

#[cfg(test)]
mod tests {
    use super::analyze_proposed_edits;
    use crate::{
        analysis::findings::FindingKind, inventory::sync, lang::Extractors, repo::Repo,
        store::Store,
    };
    use anyhow::{Result, bail};
    fn proposed_fixture(
        files: &[(&str, &str)],
    ) -> Result<(tempfile::TempDir, Repo, Store, Extractors)> {
        let temp = tempfile::tempdir()?;
        let _repository = gix::init(temp.path())?;
        std::fs::write(temp.path().join(".codemap.toml"), "exclude = []\n")?;
        for (rel, text) in files {
            let path = temp.path().join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, text)?;
        }
        let repo = Repo::discover(temp.path())?
            .ok_or_else(|| anyhow::anyhow!("fixture did not discover a repository"))?;
        let mut store = Store::open(&repo.db_path)?;
        let extractors = Extractors::new()?;
        sync(&repo, &mut store, &extractors)?;
        Ok((temp, repo, store, extractors))
    }

    #[test]
    fn overlay_resolves_aliases_and_same_batch_declaring_owners() -> Result<()> {
        let (_temp, repo, store, extractors) = proposed_fixture(&[
            (
                "tsconfig.json",
                "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"@app/*\":[\"src/*\"]}}}",
            ),
            ("src/entry.ts", "export const base = 0;\n"),
        ])?;
        let proposed = vec![
            (
                repo.root.join("src/entry.ts"),
                b"import { thing } from '@app/barrel';\nexport const out = thing;\n".to_vec(),
            ),
            (
                repo.root.join("src/barrel.ts"),
                b"export { thing } from './owner';\n".to_vec(),
            ),
            (
                repo.root.join("src/owner.ts"),
                b"export const thing = 1;\n".to_vec(),
            ),
        ];
        let analysis = analyze_proposed_edits(&repo, &store, &extractors, &proposed, &[])?;
        let indirect = analysis.findings.iter().find(|finding| {
            matches!(
                &finding.kind,
                FindingKind::IndirectImport { owners, .. }
                    if finding.path == "src/entry.ts"
                        && owners.iter().any(|owner| owner.path == "src/owner.ts")
            )
        });
        if indirect.is_none() {
            bail!("aliased same-batch owner missing: {:?}", analysis.findings);
        }
        if analysis.findings.iter().any(|finding| {
            finding.path == "src/barrel.ts"
                && matches!(finding.kind, FindingKind::IndirectImport { .. })
        }) {
            bail!("re-export edge was double-flagged: {:?}", analysis.findings);
        }
        Ok(())
    }

    #[test]
    fn delete_only_overlay_reports_indexed_importers() -> Result<()> {
        let (_temp, repo, store, extractors) = proposed_fixture(&[
            (
                "src/entry.ts",
                "import { gone } from './gone';\nexport const out = gone;\n",
            ),
            ("src/gone.ts", "export const gone = 1;\n"),
        ])?;
        let analysis = analyze_proposed_edits(
            &repo,
            &store,
            &extractors,
            &[],
            &[repo.root.join("src/gone.ts")],
        )?;
        if !analysis.findings.iter().any(|finding| {
            finding.path == "src/entry.ts"
                && matches!(
                    &finding.kind,
                    FindingKind::UnresolvedImport { specifier } if specifier == "./gone"
                )
        }) {
            bail!(
                "delete-only overlay missed unresolved import: {:?}",
                analysis.findings
            );
        }
        Ok(())
    }
}
