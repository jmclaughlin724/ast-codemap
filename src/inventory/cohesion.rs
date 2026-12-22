use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension};

use super::{
    Extracted, Extractors, SymbolKind, build_js_workspaces_from_db, is_dedicated_test_path,
};
use crate::{
    history,
    lang::{js, tags},
    repo::Repo,
    store::get_meta,
};

pub(super) fn implementation_path(path: &str) -> bool {
    !is_dedicated_test_path(path)
        && !path.starts_with("fixtures/")
        && !path.starts_with("__tests__/")
}

#[derive(Default)]
pub(crate) struct Component {
    pub(crate) entries: BTreeSet<String>,
    pub(crate) private: BTreeSet<String>,
    pub(crate) imports: BTreeSet<String>,
}

pub(crate) enum Bindings {
    SyntaxOnly,
    Rust {
        public_functions: Vec<(String, u32, String)>,
    },
    Incomplete,
    Resolved(Vec<Component>),
}

#[derive(Default)]
pub(super) struct Consumers<'a> {
    replaced: BTreeSet<&'a str>,
    incoming: BTreeMap<&'a str, Vec<(&'a str, &'a str)>>,
}

impl<'a> Consumers<'a> {
    pub(super) fn proposed(
        implementation: &BTreeMap<&'a str, &'a Extracted>,
        excluded: &'a std::collections::HashSet<String>,
    ) -> Self {
        let mut overlay = Self {
            replaced: excluded.iter().map(String::as_str).collect(),
            incoming: BTreeMap::new(),
        };
        for (&caller, facts) in implementation {
            for import in &facts.imports {
                if let Some(target) = import.target.as_deref() {
                    overlay
                        .incoming
                        .entry(target)
                        .or_default()
                        .push((caller, &import.symbols));
                }
            }
        }
        overlay
    }

    pub(super) fn review_providers(
        &self,
        repo: &Repo,
        conn: &Connection,
        resolvers: &js::OverlayResolvers,
        workspaces: &HashMap<String, js::WorkspacePkg>,
        reviews: &mut Vec<String>,
    ) -> Result<()> {
        let mut query = conn.prepare_cached(
            "SELECT lang, hash FROM files f WHERE path = ?1 AND parsed AND NOT generated
             AND EXISTS (SELECT 1 FROM symbols s WHERE s.file_id = f.id AND s.exported LIMIT 1 OFFSET 1)",
        )?;
        for &path in self.incoming.keys() {
            if self.replaced.contains(path) || !implementation_path(path) {
                continue;
            }
            let Some((lang, hash)) = query
                .query_row([path], |r| Ok((r.get(0)?, r.get::<_, Vec<u8>>(1)?)))
                .optional()?
            else {
                continue;
            };
            if !super::is_js_lang(lang) {
                continue;
            }
            let abs = repo.root.join(path);
            let source = indexed_source(&abs, path, &hash)?;
            let facts = js::extract_overlay(&abs, &repo.root, &source, resolvers, workspaces)?;
            let Bindings::Resolved(groups) = &facts.bindings else {
                continue;
            };
            if !facts.parsed
                || !facts.parse_errors.is_empty()
                || groups.len() < 2
                || facts.imports.iter().any(|item| {
                    !item.external
                        && item.target.is_none()
                        && super::is_unresolved_import(item.kind)
                })
            {
                continue;
            }
            let clusters = separate_consumers(conn, path, groups, self)?;
            if clusters.len() > 1
                && clusters != separate_consumers(conn, path, groups, &Consumers::default())?
            {
                reviews.push(format!(
                    "advisory {path}: changed consumers; review separate public surfaces: {}; local bindings only; imported state and runtime effects unknown",
                    clusters.join("; ")
                ));
            }
        }
        Ok(())
    }
}

fn indexed_source(abs: &Path, rel: &str, hash: &[u8]) -> Result<String> {
    if dunce::canonicalize(abs)? != abs {
        bail!("redirected source during cohesion review: {rel}");
    }
    let source = std::fs::read_to_string(abs).with_context(|| format!("reading {rel}"))?;
    if blake3::hash(source.as_bytes()).as_bytes().as_slice() != hash {
        bail!("source changed during cohesion review: {rel}");
    }
    Ok(source)
}

fn separate_consumers(
    conn: &Connection,
    path: &str,
    components: &[Component],
    overlay: &Consumers<'_>,
) -> Result<Vec<String>> {
    let mut consumers = vec![BTreeSet::new(); components.len()];
    let mut query = conn.prepare_cached(
        "SELECT f.path, i.symbols FROM imports i JOIN files f ON f.id = i.src
         WHERE i.target = ?1 AND NOT f.generated AND f.parsed
         AND NOT EXISTS (SELECT 1 FROM parse_errors e WHERE e.file_id = f.id) ORDER BY f.path",
    )?;
    let mut rows = query.query([path])?;
    let mut callers = Vec::new();
    while let Some(row) = rows.next()? {
        let caller: String = row.get(0)?;
        if !overlay.replaced.contains(caller.as_str()) && implementation_path(&caller) {
            callers.push((caller, row.get::<_, String>(1)?));
        }
    }
    if let Some(incoming) = overlay.incoming.get(path) {
        for &(caller, names) in incoming {
            callers.push((caller.to_owned(), names.to_owned()));
        }
    }
    for (caller, names) in callers {
        if caller == path {
            continue;
        }
        if names.is_empty() || names.lines().any(|name| name == "*") {
            return Ok(Vec::new());
        }
        for (component, users) in components.iter().zip(&mut consumers) {
            if names.lines().any(|name| component.entries.contains(name)) {
                users.insert(caller.clone());
            }
        }
    }
    let mut evidence = Vec::new();
    for (i, users) in consumers.iter().enumerate() {
        if !users.is_empty()
            && consumers
                .iter()
                .enumerate()
                .any(|(j, other)| i != j && !other.is_empty() && users.is_disjoint(other))
        {
            let group = &components[i];
            evidence.push(format!(
                "exports {:?}, private {:?}, imported bindings {:?}, indexed consumers {users:?}",
                group.entries, group.private, group.imports
            ));
        }
    }
    evidence.sort();
    Ok(evidence)
}

pub(super) fn review_visibility(
    conn: &Connection,
    remaining: &BTreeMap<&str, &Extracted>,
    removed: &std::collections::HashSet<String>,
    reviews: &mut Vec<String>,
) -> Result<()> {
    let mut private = conn.prepare_cached(
        "SELECT f.path, s.line FROM symbols s JOIN files f ON s.file_id = f.id
         WHERE f.lang = 'rust' AND f.parsed AND NOT f.generated AND NOT s.exported
         AND NOT s.test_only AND s.kind = 'function' AND s.name = ?1 AND s.body_hash = ?2
         AND NOT EXISTS (SELECT 1 FROM parse_errors e WHERE e.file_id = f.id) LIMIT 2",
    )?;
    for (path, facts) in remaining {
        let Bindings::Rust { public_functions } = &facts.bindings else {
            continue;
        };
        for (name, line, body) in public_functions {
            let previous = private
                .query_map([name, body], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let [(old, original)] = previous.as_slice() else {
                continue;
            };
            if implementation_path(old)
                && (removed.contains(old)
                    || remaining.get(old.as_str()).is_some_and(|new| {
                        !new.symbols
                            .iter()
                            .any(|s| s.name == *name && s.body_hash == *body)
                    }))
            {
                reviews.push(format!("advisory {path}:{line}: review public visibility of {name}; matching private implementation at {old}:{original} removed. Check callers before widening scope."));
            }
        }
    }
    Ok(())
}

pub(super) fn review(
    repo: &Repo,
    conn: &Connection,
    path: &str,
    x: &Extracted,
    source: &str,
    consumers: &Consumers<'_>,
) -> Result<Option<String>> {
    if !x.parsed || !x.parse_errors.is_empty() {
        return Ok(None);
    }
    let mut spans = Vec::new();
    let mut long = Vec::new();
    for symbol in &x.symbols {
        let callable = match symbol.kind {
            SymbolKind::Function | SymbolKind::Method => true,
            SymbolKind::Variable => x.callable_variables.contains(&symbol.name),
            _ => false,
        };
        if symbol.test_only || !callable {
            continue;
        }
        let lines = symbol.end_line.saturating_sub(symbol.line) + 1;
        if lines >= 100 {
            long.push(format!("{}:{} ({lines} lines)", symbol.name, symbol.line));
        }
        spans.push((symbol.line, symbol.end_line));
    }
    spans.sort_unstable();
    let mut last = 0;
    let mut size = 0;
    for (start, end) in spans {
        size += end.saturating_sub(last.max(start.saturating_sub(1)));
        last = last.max(end);
    }
    let mut reasons = Vec::new();
    if size >= 500 {
        let priority = if size >= 1000 {
            "high priority"
        } else {
            "review"
        };
        reasons.push(format!("{priority}: {size} function/method span lines"));
    }
    if !long.is_empty() {
        reasons.push(format!("long functions: {}", long.join(", ")));
    }
    let coverage = match &x.bindings {
        Bindings::SyntaxOnly | Bindings::Rust { .. } => {
            "syntax only; local references and state not resolved"
        }
        Bindings::Incomplete => "unresolved or ambiguous references; clusters unknown",
        Bindings::Resolved(_)
            if x.imports.iter().any(|item| {
                !item.external && item.target.is_none() && super::is_unresolved_import(item.kind)
            }) =>
        {
            "unresolved imports; clusters unknown"
        }
        Bindings::Resolved(groups) => {
            if groups.len() > 1 {
                let clusters = separate_consumers(conn, path, groups, consumers)?;
                if clusters.len() > 1 {
                    reasons.push(format!(
                        "review separate public surfaces: {}",
                        clusters.join("; ")
                    ));
                }
            }
            "local bindings only; imported state and runtime effects unknown"
        }
    };
    if !reasons.is_empty()
        && let Some(head) = get_meta(conn, "history_head")?
        && let Some(pair) = history::coupled(conn, path, &repo.config.coupling)?.first()
    {
        reasons.push(format!("file co-change with {}: {} shared revisions ({}%, index at {head}); declaration history not measured", pair.path, pair.strength.shared_revisions, pair.strength.degree));
    }
    Ok((!reasons.is_empty()).then(|| {
        format!(
            "advisory {path} ({} source lines): {}; {coverage}",
            source.lines().count(),
            reasons.join("; ")
        )
    }))
}

pub(crate) fn indexed_reviews(
    repo: &Repo,
    conn: &Connection,
    ex: &Extractors,
    paths: &[String],
) -> Result<Vec<String>> {
    let mut worker = tags::Worker::default();
    let mut workspaces = None;
    let mut query = conn.prepare_cached(
        "SELECT lang, hash FROM files WHERE path = ?1 AND lang IS NOT NULL AND parsed AND NOT generated",
    )?;
    let mut reviews = BTreeMap::new();
    for rel in paths {
        if !implementation_path(rel) {
            continue;
        }
        let Some((lang, hash)) = query
            .query_row([rel], |r| Ok((r.get(0)?, r.get::<_, Vec<u8>>(1)?)))
            .optional()?
        else {
            continue;
        };
        let abs = repo.root.join(Path::new(rel));
        let source = indexed_source(&abs, rel, &hash)?;
        if super::is_js_lang(Some(lang)) && workspaces.is_none() {
            workspaces = Some(build_js_workspaces_from_db(&repo.root, conn)?);
        }
        let empty = HashMap::new();
        let facts = ex.extract(
            repo,
            lang,
            &abs,
            source.as_bytes(),
            workspaces.as_ref().unwrap_or(&empty),
            &mut worker,
        )?;
        if let Some(note) = review(repo, conn, rel, &facts, &source, &Consumers::default())? {
            reviews.insert(rel, note);
        }
    }
    Ok(reviews.into_values().collect())
}
