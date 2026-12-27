use super::{
    Analysis,
    findings::{CanonicalOwner, FindingKind, ProposedFinding},
    is_dedicated_test_path,
    ownership::{generated_first, rank_owners},
};
use crate::{
    facts::{Symbol, SymbolKind},
    repo::{Lang, Repo},
};
use anyhow::Result;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};

fn is_js_framework_convention_file(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    let stem = file.split('.').next().unwrap_or(file);
    let stem = stem.strip_prefix('+').unwrap_or(stem);
    matches!(
        stem,
        "page"
            | "layout"
            | "template"
            | "default"
            | "loading"
            | "error"
            | "global-error"
            | "global-not-found"
            | "not-found"
            | "forbidden"
            | "unauthorized"
            | "route"
            | "server"
            | "opengraph-image"
            | "twitter-image"
            | "icon"
            | "apple-icon"
            | "sitemap"
            | "robots"
            | "manifest"
            | "middleware"
            | "proxy"
            | "instrumentation"
            | "instrumentation-client"
            | "mdx-components"
    ) || lower.starts_with("pages/")
        || lower.contains("/pages/")
        || lower.starts_with("routes/")
        || lower.contains("/routes/")
}

fn is_framework_convention_export(rel: &str, lang: Lang, name: &str) -> bool {
    if !matches!(lang, Lang::TypeScript | Lang::JavaScript) || !is_js_framework_convention_file(rel)
    {
        return false;
    }
    matches!(
        name,
        "dynamic"
            | "dynamicParams"
            | "revalidate"
            | "fetchCache"
            | "runtime"
            | "preferredRegion"
            | "maxDuration"
            | "experimental_ppr"
            | "instant"
            | "prefetch"
            | "metadata"
            | "generateMetadata"
            | "viewport"
            | "generateViewport"
            | "generateStaticParams"
            | "generateSitemaps"
            | "generateImageMetadata"
            | "alt"
            | "size"
            | "contentType"
            | "icon"
            | "register"
            | "onRequestError"
            | "config"
            | "middleware"
            | "proxy"
            | "getStaticProps"
            | "getServerSideProps"
            | "getStaticPaths"
    )
}

fn is_duplicate_checked_symbol_parts(rel: &str, lang: Lang, name: &str, kind: SymbolKind) -> bool {
    if matches!(kind, SymbolKind::Method | SymbolKind::Module) {
        return false;
    }
    if matches!(
        name,
        "main"
            | "init"
            | "default"
            | "GET"
            | "POST"
            | "PUT"
            | "PATCH"
            | "DELETE"
            | "HEAD"
            | "OPTIONS"
    ) {
        return false;
    }
    !is_framework_convention_export(rel, lang, name)
}

fn is_duplicate_checked_symbol(rel: &str, lang: Lang, sym: &Symbol) -> bool {
    !sym.test_only
        && sym.exported
        && is_duplicate_checked_symbol_parts(rel, lang, &sym.name, sym.kind)
}

fn is_duplicate_body_checked(rel: &str, lang: Lang, sym: &Symbol) -> bool {
    !sym.test_only
        && !sym.body_hash.is_empty()
        && !(is_framework_convention_export(rel, lang, &sym.name)
            && matches!(sym.kind, SymbolKind::Variable | SymbolKind::Constant))
}

#[derive(Default)]
pub(super) struct BaselineSymbols {
    pub(super) names: HashSet<(String, SymbolKind)>,
    pub(super) body_hashes: HashSet<String>,
}

pub(super) fn symbol_kind_conflict_bucket(kind: SymbolKind, family: &str) -> SymbolKind {
    if family == "js" {
        return match kind {
            SymbolKind::Variable | SymbolKind::Constant => SymbolKind::Function,
            SymbolKind::Interface => SymbolKind::Type,
            other => other,
        };
    }
    kind
}

pub(super) fn db_existing_symbol_keys(
    conn: &Connection,
    rel: &str,
    family: &str,
) -> Result<BaselineSymbols> {
    let mut baseline = BaselineSymbols::default();
    let mut stmt = conn.prepare(
        "SELECT s.name, s.kind, s.exported, s.body_hash
         FROM symbols s
         JOIN files f ON f.id = s.file_id
         WHERE f.path = ?1 AND s.test_only = 0",
    )?;
    let mut rows = stmt.query([rel])?;
    while let Some(r) = rows.next()? {
        let name: String = r.get(0)?;
        let kind_str: String = r.get(1)?;
        let exported: bool = r.get(2)?;
        let body_hash: String = r.get(3)?;
        if exported {
            let bucket = symbol_kind_conflict_bucket(kind_str.parse::<SymbolKind>()?, family);
            baseline.names.insert((name.to_ascii_lowercase(), bucket));
        }
        if !body_hash.is_empty() {
            baseline.body_hashes.insert(body_hash);
        }
    }
    Ok(baseline)
}

fn query_db_symbol_owners(
    conn: &Connection,
    name: &str,
    kind: SymbolKind,
    family: &str,
    excluded_paths: &HashSet<String>,
    lookup: &Analysis<'_>,
) -> Result<Vec<CanonicalOwner>> {
    let mut stmt = conn.prepare_cached(
        "SELECT f.path, f.lang, s.line, s.name, s.kind, s.signature, f.generated
         FROM symbols s
         JOIN files f ON f.id = s.file_id
         WHERE s.name = ?1 COLLATE NOCASE
           AND s.exported = 1
           AND s.test_only = 0",
    )?;
    let mut rows = stmt.query([name])?;
    let mut owners = Vec::new();
    let mut generated_owners = Vec::new();
    while let Some(r) = rows.next()? {
        let path: String = r.get(0)?;
        if excluded_paths.contains(&path) || is_dedicated_test_path(&path) {
            continue;
        }
        let Some(row_lang) = r.get::<_, Option<Lang>>(1)? else {
            continue;
        };
        if row_lang.family() != family {
            continue;
        }
        let row_kind: SymbolKind = r.get::<_, String>(4)?.parse()?;
        if symbol_kind_conflict_bucket(row_kind, family)
            != symbol_kind_conflict_bucket(kind, family)
        {
            continue;
        }
        let row_name: String = r.get(3)?;
        if !is_duplicate_checked_symbol_parts(&path, row_lang, &row_name, row_kind) {
            continue;
        }
        let owner = lookup.enrich(path, r.get(2)?, row_name, row_kind, r.get(5)?)?;
        if r.get::<_, bool>(6)? {
            generated_owners.push(owner);
        } else {
            owners.push(owner);
        }
    }
    Ok(generated_first(generated_owners, owners))
}

fn query_db_body_owners(
    conn: &Connection,
    body_hash: &str,
    family: &str,
    excluded_paths: &HashSet<String>,
    lookup: &Analysis<'_>,
) -> Result<Vec<CanonicalOwner>> {
    if body_hash.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT f.path, f.lang, s.line, s.name, s.kind, s.signature, f.generated
         FROM symbols s
         JOIN files f ON f.id = s.file_id
         WHERE s.body_hash = ?1 AND s.test_only = 0",
    )?;
    let mut rows = stmt.query([body_hash])?;
    let mut owners = Vec::new();
    let mut generated_owners = Vec::new();
    while let Some(r) = rows.next()? {
        let path: String = r.get(0)?;
        if excluded_paths.contains(&path) || is_dedicated_test_path(&path) {
            continue;
        }
        let Some(row_lang) = r.get::<_, Option<Lang>>(1)? else {
            continue;
        };
        if row_lang.family() != family {
            continue;
        }
        let row_kind: SymbolKind = r.get::<_, String>(4)?.parse()?;
        let row_name: String = r.get(3)?;
        if is_framework_convention_export(&path, row_lang, &row_name)
            && matches!(row_kind, SymbolKind::Variable | SymbolKind::Constant)
        {
            continue;
        }
        let owner = lookup.enrich(path, r.get(2)?, row_name, row_kind, r.get(5)?)?;
        if r.get::<_, bool>(6)? {
            generated_owners.push(owner);
        } else {
            owners.push(owner);
        }
    }
    Ok(generated_first(generated_owners, owners))
}

#[derive(Default)]
pub(super) struct BatchOwners {
    names: HashMap<(String, String, SymbolKind), CanonicalOwner>,
    bodies: HashMap<(String, String), CanonicalOwner>,
}

pub(super) struct SymbolChecks<'a> {
    pub(super) repo: &'a Repo,
    pub(super) conn: &'a Connection,
    pub(super) lookup: &'a Analysis<'a>,
    pub(super) excluded: &'a HashSet<String>,
    pub(super) baseline: BaselineSymbols,
    pub(super) peers: Option<&'a mut BatchOwners>,
}

impl SymbolChecks<'_> {
    pub(super) fn check(
        &mut self,
        rel: &str,
        lang: Lang,
        sym: &Symbol,
        findings: &mut Vec<ProposedFinding>,
    ) -> Result<()> {
        let family = lang.family();
        let name = &sym.name;
        let kind = sym.kind;
        let line = sym.line;
        let symbol_owners =
            || query_db_symbol_owners(self.conn, name, kind, family, self.excluded, self.lookup);
        let owner = || {
            self.lookup.enrich(
                rel.to_owned(),
                line,
                name.clone(),
                kind,
                sym.signature.clone(),
            )
        };
        let mut report = |kind| {
            findings.push(ProposedFinding {
                path: rel.to_owned(),
                line,
                kind,
            })
        };
        if sym.exported && !sym.test_only {
            for (rule, pattern) in self.repo.config.violated_single_owner_rules(rel, kind) {
                report(FindingKind::SingleOwner {
                    rule: rule.to_owned(),
                    owner: pattern.to_owned(),
                    name: name.clone(),
                    kind,
                    owners: symbol_owners()?,
                });
            }
        }
        let mut duplicate_name = false;
        if is_duplicate_checked_symbol(rel, lang, sym) {
            let key = (
                name.to_ascii_lowercase(),
                symbol_kind_conflict_bucket(kind, family),
            );
            if !self.baseline.names.contains(&key) {
                let mut owners = symbol_owners()?;
                if let Some(batch) = &mut self.peers {
                    include_peer(
                        &mut batch.names,
                        (family.to_owned(), key.0, key.1),
                        rel,
                        &mut owners,
                        owner,
                    )?;
                }
                if !owners.is_empty() {
                    duplicate_name = true;
                    report(FindingKind::DuplicateSymbol {
                        name: name.clone(),
                        kind,
                        owners,
                    });
                }
            }
        }
        if is_duplicate_body_checked(rel, lang, sym)
            && !self.baseline.body_hashes.contains(&sym.body_hash)
        {
            let mut owners = query_db_body_owners(
                self.conn,
                &sym.body_hash,
                family,
                self.excluded,
                self.lookup,
            )?;
            if let Some(batch) = &mut self.peers {
                include_peer(
                    &mut batch.bodies,
                    (family.to_owned(), sym.body_hash.clone()),
                    rel,
                    &mut owners,
                    owner,
                )?;
            }
            if !duplicate_name && !owners.is_empty() {
                report(FindingKind::DuplicateBody {
                    name: name.clone(),
                    kind,
                    owners,
                });
            }
        }
        Ok(())
    }
}

fn include_peer<K: Eq + std::hash::Hash>(
    peers: &mut HashMap<K, CanonicalOwner>,
    key: K,
    rel: &str,
    owners: &mut Vec<CanonicalOwner>,
    owner: impl FnOnce() -> Result<CanonicalOwner>,
) -> Result<()> {
    use std::collections::hash_map::Entry;
    match peers.entry(key) {
        Entry::Occupied(entry) if entry.get().path != rel => {
            owners.push(entry.get().clone());
            rank_owners(owners);
        }
        Entry::Vacant(entry) if owners.is_empty() => {
            entry.insert(owner()?);
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{is_duplicate_body_checked, is_duplicate_checked_symbol};
    use crate::{
        facts::{BodySyntax, Symbol, SymbolKind},
        repo::Lang,
    };
    use anyhow::{Result, bail};
    #[test]
    fn framework_convention_exports_are_scoped_to_route_files() -> Result<()> {
        let mk_sym = |name: &str, kind: SymbolKind| Symbol {
            name: name.to_string(),
            kind,
            line: 1,
            end_line: 1,
            exported: true,
            test_only: false,
            signature: String::new(),
            body_hash: "h".to_string(),
        };
        let dyn_sym = mk_sym("dynamic", SymbolKind::Variable);
        let meta_sym = mk_sym("metadata", SymbolKind::Variable);
        let domain_sym = mk_sym("calculateApr", SymbolKind::Function);
        if is_duplicate_checked_symbol("src/app/embed/[slug]/page.tsx", Lang::TypeScript, &dyn_sym)
            || is_duplicate_checked_symbol("src/app/api/ch/route.ts", Lang::TypeScript, &dyn_sym)
            || is_duplicate_checked_symbol(
                "src/app/embed/[slug]/page.tsx",
                Lang::TypeScript,
                &meta_sym,
            )
            || is_duplicate_body_checked(
                "src/app/embed/[slug]/page.tsx",
                Lang::TypeScript,
                &meta_sym,
            )
        {
            bail!("Next.js route convention exports should be exempt");
        }
        if !is_duplicate_checked_symbol(
            "src/app/embed/[slug]/page.tsx",
            Lang::TypeScript,
            &domain_sym,
        ) {
            bail!("domain functions in route files must still be duplicate-checked");
        }
        if !is_duplicate_checked_symbol("src/lib/meta.ts", Lang::TypeScript, &meta_sym) {
            bail!("non-route metadata export must still be duplicate-checked");
        }
        let tiny_type = "type Props = { readonly params: Promise<{ readonly slug: string }> }";
        if !BodySyntax::default()
            .normalized_body_hash(tiny_type, 0..tiny_type.len(), 5..10, SymbolKind::Type)
            .is_empty()
        {
            bail!("short type alias should not produce a duplicate body hash");
        }
        Ok(())
    }
}
