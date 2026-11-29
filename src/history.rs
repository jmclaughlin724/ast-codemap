//! Commit history with gix, measured the way code-maat measures it:
//!
//! * input matches `git log --numstat --no-renames`: non-merge commits on HEAD's history, rename
//!   tracking off, authors through `.mailmap` (`%aN`);
//! * revisions per file (code-maat `revisions`), main developer by revisions (`main-dev-by-revs`);
//! * logical coupling (code-maat `coupling`): over commits with at most `max_changeset_size`
//!   files, degree = shared revisions / average revisions of the pair × 100, filtered by
//!   `min_revs` (on the average), `min_shared_revs`, `min_coupling`, and `max_coupling`.
//!
//! Counts are sums over commits, so after the first walk only commits new since the last
//! processed HEAD are walked; a rewritten history (HEAD no longer descends from it) is rebuilt.

use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::Serialize;

use crate::{
    repo::{Coupling, Repo},
    store::{Store, delete_meta, set_meta},
};

#[derive(Debug, Default, Serialize, schemars::JsonSchema)]
pub struct HistoryReport {
    /// Commits added to the history counts in this update.
    pub commits: usize,
    /// Whether the counts were rebuilt from scratch.
    pub rebuilt: bool,
}

#[derive(Default)]
struct Counts {
    revs: HashMap<String, (i64, i64)>,
    authors: HashMap<(String, String), i64>,
    pairs: HashMap<(String, String), i64>,
}

/// Add commits reachable from HEAD that are not yet counted.
pub fn update(repo: &Repo, store: &mut Store) -> Result<HistoryReport> {
    let mut git = repo.open_git()?;
    let head = match git.head_id() {
        Ok(id) => id.detach(),
        // Unborn HEAD: no commits yet.
        Err(_) if git.head()?.is_unborn() => return Ok(HistoryReport::default()),
        Err(e) => return Err(e).context("reading HEAD"),
    };
    let params_key = format!(
        "{}|{:?}",
        repo.config.coupling.max_changeset_size, repo.config.history.exclude_authors
    );
    let last: Option<gix::ObjectId> = store
        .meta("history_head")?
        .and_then(|s| gix::ObjectId::from_hex(s.as_bytes()).ok());
    let same_params = store.meta("history_params")?.as_deref() == Some(params_key.as_str());
    if same_params && last == Some(head) {
        return Ok(HistoryReport::default());
    }
    let incremental = match last {
        Some(old) if same_params => git
            .merge_base(old, head)
            .ok()
            .flatten()
            .is_some_and(|b| b.detach() == old),
        _ => false,
    };

    let index = git.index_or_empty()?;
    let cache = git.compute_object_cache_size_for_tree_diffs(&index);
    git.object_cache_size_if_unset(cache);
    let mailmap = git.open_mailmap();
    let max = usize::try_from(repo.config.coupling.max_changeset_size)?;

    let mut walk = git.rev_walk([head]);
    if incremental && let Some(old) = last {
        walk = walk.with_hidden([old]);
    }
    let mut counts = Counts::default();
    let mut commits = 0;
    let empty = git.empty_tree();
    for info in walk.all()? {
        let info = info?;
        let parents: Vec<gix::ObjectId> = info.parent_ids().map(gix::Id::detach).collect();
        if parents.len() > 1 {
            continue;
        }
        let commit = info.object()?;
        let author = commit.author()?;
        let resolved = mailmap.resolve(author);
        let identity = format!("{} <{}>", resolved.name, resolved.email);
        if repo.config.author_excluded(&identity) {
            continue;
        }
        let name = resolved.name.to_string();
        let tree = commit.tree()?;
        let parent_tree = match parents.first() {
            Some(p) => git.find_commit(*p)?.tree()?,
            None => empty.clone(),
        };
        let mut files: BTreeSet<String> = BTreeSet::new();
        parent_tree
            .changes()?
            .options(|o| {
                o.track_path().track_rewrites(None);
            })
            .for_each_to_obtain_tree(&tree, |change| {
                if !change.entry_mode().is_tree() {
                    files.insert(change.location().to_string());
                }
                Ok(std::ops::ControlFlow::Continue(()))
            })?;
        if files.is_empty() {
            continue;
        }
        commits += 1;
        let small = files.len() <= max;
        for f in &files {
            let e = counts.revs.entry(f.clone()).or_default();
            e.0 += 1;
            if small {
                e.1 += 1;
            }
            *counts.authors.entry((f.clone(), name.clone())).or_default() += 1;
        }
        if small {
            let v: Vec<&String> = files.iter().collect();
            for (i, a) in v.iter().enumerate() {
                for b in &v[i + 1..] {
                    *counts
                        .pairs
                        .entry(((*a).clone(), (*b).clone()))
                        .or_default() += 1;
                }
            }
        }
    }

    store.write(|tx| {
        if !incremental {
            tx.execute_batch("DELETE FROM file_revs; DELETE FROM author_revs; DELETE FROM pair_revs;")?;
        }
        let mut revs = tx.prepare_cached(
            "INSERT INTO file_revs(path, revs, small_revs) VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET revs = revs + excluded.revs, small_revs = small_revs + excluded.small_revs",
        )?;
        for (path, (r, s)) in &counts.revs {
            revs.execute(params![path, r, s])?;
        }
        let mut authors = tx.prepare_cached(
            "INSERT INTO author_revs(path, author, revs) VALUES (?1, ?2, ?3)
             ON CONFLICT(path, author) DO UPDATE SET revs = revs + excluded.revs",
        )?;
        for ((path, author), r) in &counts.authors {
            authors.execute(params![path, author, r])?;
        }
        let mut pairs = tx.prepare_cached(
            "INSERT INTO pair_revs(a, b, shared) VALUES (?1, ?2, ?3) ON CONFLICT(a, b) DO UPDATE SET shared = shared + excluded.shared",
        )?;
        for ((a, b), n) in &counts.pairs {
            pairs.execute(params![a, b, n])?;
        }
        set_meta(tx, "history_head", &head.to_string())?;
        set_meta(tx, "history_params", &params_key)?;
        delete_meta(tx, "history_note")?;
        Ok(())
    })?;
    Ok(HistoryReport {
        commits,
        rebuilt: !incremental,
    })
}

/// Coupling degree in whole percent, truncated as code-maat does.
pub fn degree(shared: i64, revs_a: i64, revs_b: i64) -> i64 {
    if revs_a + revs_b == 0 {
        0
    } else {
        shared * 200 / (revs_a + revs_b)
    }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct Coupled {
    pub path: String,
    /// Percent of the pair's average revisions in which both changed.
    pub degree: i64,
    pub shared_revisions: i64,
    pub average_revisions: i64,
}

/// Files logically coupled to `path`, strongest first.
pub fn coupled(conn: &Connection, path: &str, c: &Coupling) -> Result<Vec<Coupled>> {
    let mut stmt = conn.prepare(
        "SELECT other, shared, ra.small_revs, rb.small_revs FROM (
             SELECT b AS other, shared FROM pair_revs WHERE a = ?1
             UNION ALL SELECT a AS other, shared FROM pair_revs WHERE b = ?1
         ) JOIN file_revs ra ON ra.path = ?1 JOIN file_revs rb ON rb.path = other
         JOIN files f ON f.path = other",
    )?;
    let rows = stmt.query_map([path], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (other, shared, ra, rb) = row?;
        let d = degree(shared, ra, rb);
        // code-maat compares the unrounded average against min-revs.
        let avg_ok = ra + rb >= 2 * i64::from(c.min_revs);
        if avg_ok
            && shared >= i64::from(c.min_shared_revs)
            && d >= i64::from(c.min_coupling)
            && d <= i64::from(c.max_coupling)
        {
            out.push(Coupled {
                path: other,
                degree: d,
                shared_revisions: shared,
                average_revisions: (ra + rb + 1) / 2,
            });
        }
    }
    out.sort_by(|a, b| {
        b.degree
            .cmp(&a.degree)
            .then(b.shared_revisions.cmp(&a.shared_revisions))
            .then(a.path.cmp(&b.path))
    });
    Ok(out)
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct Developer {
    pub name: String,
    /// Commits by this author touching the file.
    pub revisions: i64,
    /// All commits touching the file.
    pub total_revisions: i64,
    /// `revisions / total_revisions` in whole percent.
    pub ownership: i64,
}

/// Main developer by revisions (code-maat `main-dev-by-revs`).
pub fn main_developer(conn: &Connection, path: &str) -> Result<Option<Developer>> {
    let total: Option<i64> = conn
        .query_row("SELECT revs FROM file_revs WHERE path = ?1", [path], |r| {
            r.get(0)
        })
        .ok();
    let Some(total) = total.filter(|t| *t > 0) else {
        return Ok(None);
    };
    let top: Option<(String, i64)> =
        conn.query_row("SELECT author, revs FROM author_revs WHERE path = ?1 ORDER BY revs DESC, author LIMIT 1", [path], |r| Ok((r.get(0)?, r.get(1)?))).ok();
    Ok(top.map(|(name, revisions)| Developer {
        name,
        revisions,
        total_revisions: total,
        ownership: revisions * 100 / total,
    }))
}

pub fn revisions(conn: &Connection, path: &str) -> Result<i64> {
    Ok(conn
        .query_row("SELECT revs FROM file_revs WHERE path = ?1", [path], |r| {
            r.get(0)
        })
        .unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degree_matches_code_maat() {
        // 5 shared revisions, 6 and 8 revisions: 5 / 7 = 71.4% -> 71.
        assert_eq!(degree(5, 6, 8), 71);
        assert_eq!(degree(4, 4, 4), 100);
        assert_eq!(degree(0, 0, 0), 0);
    }
}
