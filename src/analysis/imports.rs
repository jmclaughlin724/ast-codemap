use super::findings::{FindingKind, ProposedFinding};
use crate::{facts::ImportKind, repo::Repo};
use anyhow::Result;
use rusqlite::Connection;
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Problem {
    Unresolved { specifier: String },
    Boundary { rule: String, target: String },
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::Unresolved { specifier } => {
                write!(f, "import {specifier:?} does not resolve to a file")
            }
            Problem::Boundary { rule, target } => write!(
                f,
                "importing {target} breaks the .codemap.toml boundary rule {rule:?}"
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LineProblem {
    pub problem: Problem,
    pub line: u32,
}

pub fn is_unresolved_import(kind: ImportKind) -> bool {
    !matches!(kind, ImportKind::Mod | ImportKind::Use)
}

impl LineProblem {
    pub(super) fn finding(self, path: &str) -> ProposedFinding {
        let kind = match self.problem {
            Problem::Boundary { rule, target } => FindingKind::Boundary {
                rule,
                target,
                chain: Vec::new(),
            },
            Problem::Unresolved { specifier } => FindingKind::UnresolvedImport { specifier },
        };
        ProposedFinding {
            path: path.to_owned(),
            line: self.line,
            kind,
        }
    }
}

pub(super) fn classify(
    repo: &Repo,
    path: &str,
    specifier: &str,
    kind: ImportKind,
    target: Option<&str>,
    external: bool,
) -> Vec<Problem> {
    match target {
        Some(t) => repo
            .config
            .violated_rules(path, t, kind.is_type_only())
            .into_iter()
            .map(|rule| Problem::Boundary {
                rule: rule.to_owned(),
                target: t.to_owned(),
            })
            .collect(),
        None if !external && is_unresolved_import(kind) => vec![Problem::Unresolved {
            specifier: specifier.to_owned(),
        }],
        None => Vec::new(),
    }
}

fn indexed_problems(
    conn: &Connection,
    repo: &Repo,
    path: &str,
    mut visit: impl FnMut(LineProblem, usize),
) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "SELECT i.specifier, i.line, i.kind, tf.path, i.target IS NULL AND i.external, i.weight
         FROM imports i JOIN files f ON f.id=i.src LEFT JOIN files tf ON tf.path=i.target WHERE f.path=?1",
    )?;
    let mut rows = stmt.query([path])?;
    while let Some(row) = rows.next()? {
        let specifier: String = row.get(0)?;
        let line = row.get(1)?;
        let target: Option<String> = row.get(3)?;
        let weight = usize::try_from(row.get::<_, u32>(5)?.max(1))?;
        for problem in classify(
            repo,
            path,
            &specifier,
            row.get(2)?,
            target.as_deref(),
            row.get(4)?,
        ) {
            visit(LineProblem { problem, line }, weight);
        }
    }
    Ok(())
}

pub(crate) fn file_problems(
    conn: &Connection,
    repo: &Repo,
    path: &str,
) -> Result<BTreeSet<LineProblem>> {
    let mut out = BTreeSet::new();
    indexed_problems(conn, repo, path, |lp, _| {
        out.insert(lp);
    })?;
    Ok(out)
}

pub(super) fn count_weighted_file_problems(
    conn: &Connection,
    repo: &Repo,
    path: &str,
) -> Result<HashMap<Problem, usize>> {
    let mut counts = HashMap::new();
    indexed_problems(conn, repo, path, |lp, w| {
        *counts.entry(lp.problem).or_default() += w
    })?;
    Ok(counts)
}
