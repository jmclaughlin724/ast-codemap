//! Commit history with gix, measured the way code-maat measures it, enhanced with rename tracking,
//! shallow-clone detection, and configurable `max_commits` bounds:
//!
//! * non-merge commits on HEAD's history, authors resolved through `.mailmap` (`%aN`);
//! * pure `git mv` renames migrate `file_revs`, `author_revs`, and `pair_revs` to the new path
//!   without crediting the mover as an author unless the file contents also changed;
//! * revisions per file (`revisions`), main developer by revisions (`main-dev-by-revs`);
//! * logical coupling (`coupling`): over commits with at most `max_changeset_size` files,
//!   degree = shared revisions / average revisions of the pair × 100, filtered by `[coupling]`.

use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::{
    repo::{Coupling, Repo},
    store::{Store, delete_meta, get_meta, set_meta},
};

#[derive(Debug, Default, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct HistoryReport {
    /// Commits added to the history counts in this update.
    pub commits: usize,
    /// Whether the counts were rebuilt from scratch.
    pub rebuilt: bool,
}

/// Commits touching a file: all of them, and those within `max_changeset_size`.
#[derive(Default, Clone, Copy)]
struct FileRevs {
    revs: i64,
    small_revs: i64,
}

/// A file and an author who changed it.
#[derive(PartialEq, Eq, Hash, Clone)]
struct Authorship {
    path: String,
    author: String,
}

/// Two files (in sorted order) changed in the same commit.
#[derive(PartialEq, Eq, Hash, Clone)]
struct Pair {
    a: String,
    b: String,
}

impl Pair {
    fn ordered(x: String, y: String) -> Option<Pair> {
        if x == y {
            None
        } else if x < y {
            Some(Pair { a: x, b: y })
        } else {
            Some(Pair { a: y, b: x })
        }
    }
}

#[derive(Default)]
struct Counts {
    revs: HashMap<String, FileRevs>,
    authors: HashMap<Authorship, i64>,
    pairs: HashMap<Pair, i64>,
}

impl Counts {
    fn apply_rename(&mut self, old: &str, new: &str) {
        if old == new {
            return;
        }
        if let Some(old_r) = self.revs.remove(old) {
            let dst = self.revs.entry(new.to_string()).or_default();
            dst.revs += old_r.revs;
            dst.small_revs += old_r.small_revs;
        }
        let author_moves: Vec<(Authorship, i64)> = self
            .authors
            .iter()
            .filter(|(k, _)| k.path == old)
            .map(|(k, &v)| (k.clone(), v))
            .collect();
        for (k, v) in author_moves {
            self.authors.remove(&k);
            *self
                .authors
                .entry(Authorship {
                    path: new.to_string(),
                    author: k.author,
                })
                .or_default() += v;
        }
        let pair_moves: Vec<(Pair, i64)> = self
            .pairs
            .iter()
            .filter(|(p, _)| p.a == old || p.b == old)
            .map(|(p, &v)| (p.clone(), v))
            .collect();
        for (p, v) in pair_moves {
            self.pairs.remove(&p);
            let other = if p.a == old { p.b } else { p.a };
            if let Some(np) = Pair::ordered(new.to_string(), other) {
                *self.pairs.entry(np).or_default() += v;
            }
        }
    }
}

fn migrate_sqlite_rename(tx: &Transaction<'_>, old: &str, new: &str) -> Result<()> {
    if old == new {
        return Ok(());
    }
    if let Some((revs, small_revs)) = tx
        .query_row(
            "SELECT revs, small_revs FROM file_revs WHERE path = ?1",
            [old],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?
    {
        tx.execute("DELETE FROM file_revs WHERE path = ?1", [old])?;
        tx.execute(
            "INSERT INTO file_revs(path, revs, small_revs) VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET revs = revs + excluded.revs, small_revs = small_revs + excluded.small_revs",
            params![new, revs, small_revs],
        )?;
    }
    let author_rows: Vec<(String, i64)> = {
        let mut stmt = tx.prepare("SELECT author, revs FROM author_revs WHERE path = ?1")?;
        stmt.query_map([old], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    if !author_rows.is_empty() {
        tx.execute("DELETE FROM author_revs WHERE path = ?1", [old])?;
        let mut ins = tx.prepare_cached(
            "INSERT INTO author_revs(path, author, revs) VALUES (?1, ?2, ?3)
             ON CONFLICT(path, author) DO UPDATE SET revs = revs + excluded.revs",
        )?;
        for (author, revs) in author_rows {
            ins.execute(params![new, author, revs])?;
        }
    }
    let pair_rows: Vec<(String, String, i64)> = {
        let mut stmt = tx.prepare("SELECT a, b, shared FROM pair_revs WHERE a = ?1 OR b = ?1")?;
        stmt.query_map([old], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    if !pair_rows.is_empty() {
        tx.execute("DELETE FROM pair_revs WHERE a = ?1 OR b = ?1", [old])?;
        let mut ins = tx.prepare_cached(
            "INSERT INTO pair_revs(a, b, shared) VALUES (?1, ?2, ?3)
             ON CONFLICT(a, b) DO UPDATE SET shared = shared + excluded.shared",
        )?;
        for (a, b, shared) in pair_rows {
            let other = if a == old { b } else { a };
            if let Some(p) = Pair::ordered(new.to_string(), other) {
                ins.execute(params![p.a, p.b, shared])?;
            }
        }
    }
    Ok(())
}

/// Add commits reachable from HEAD that are not yet counted.
pub fn update(repo: &Repo, store: &mut Store) -> Result<HistoryReport> {
    let mut git = repo.open_git()?;
    let head = match git.head_id() {
        Ok(id) => id.detach(),
        Err(_) if git.head()?.is_unborn() => return Ok(HistoryReport::default()),
        Err(e) => return Err(e).context("reading HEAD"),
    };
    let params_key = format!(
        "{}|{:?}|{}",
        repo.config.coupling.max_changeset_size,
        repo.config.history.exclude_authors,
        repo.config.history.max_commits
    );
    let stored_head = get_meta(store.conn(), "history_head")?;
    let last: Option<gix::ObjectId> = stored_head
        .as_deref()
        .and_then(|s| gix::ObjectId::from_hex(s.as_bytes()).ok());
    let same_params =
        get_meta(store.conn(), "history_params")?.as_deref() == Some(params_key.as_str());
    if same_params && last == Some(head) {
        return Ok(HistoryReport::default());
    }
    // The counts extend from the stored head only when it is an ancestor of HEAD. A stored head that
    // git has since pruned (after a rewrite) has no merge base, so the counts are rebuilt; any other
    // failure of the traversal is an error (`merge_base`: "Traversal failures are returned as
    // errors").
    let incremental = match last {
        Some(old) if same_params && git.has_object(old) => git
            .merge_base(old, head)
            .context("finding the merge base of the stored history head and HEAD")?
            .is_some_and(|b| b.detach() == old),
        _ => false,
    };

    let shallow = git
        .is_shallow()
        .context("reading whether the repository is a shallow clone")?;
    let index = git.index_or_empty()?;
    let cache = git.compute_object_cache_size_for_tree_diffs(&index);
    git.object_cache_size_if_unset(cache);
    let mailmap = git.open_mailmap();
    let max_files = usize::try_from(repo.config.coupling.max_changeset_size)?;
    let max_commits = repo.config.history.max_commits;

    let mut walk = git.rev_walk([head]);
    if incremental && let Some(old) = last {
        walk = walk.with_hidden([old]);
    }

    // Collect non-merge commit IDs + parents, bounding initial walk by `max_commits`, then process
    // oldest-first so rename migrations flow forward chronologically.
    let mut commit_list: Vec<(gix::ObjectId, Option<gix::ObjectId>)> = Vec::new();
    let mut capped = false;
    for info in walk.all()? {
        let info = info?;
        let parents: Vec<gix::ObjectId> = info.parent_ids().map(gix::Id::detach).collect();
        if parents.len() > 1 {
            continue;
        }
        if !incremental && max_commits > 0 && commit_list.len() >= max_commits {
            capped = true;
            break;
        }
        commit_list.push((info.id, parents.first().copied()));
    }
    commit_list.reverse();

    let mut counts = Counts::default();
    let mut sqlite_renames: Vec<(String, String)> = Vec::new();
    let mut commits = 0;
    let empty = git.empty_tree();
    let rewrites = gix::diff::Rewrites {
        copies: None,
        percentage: Some(0.5),
        limit: 1000,
        ..Default::default()
    };

    for (cid, parent_id) in commit_list {
        let commit = git.find_commit(cid)?;
        let author = commit.author()?;
        let resolved = mailmap.resolve(author);
        let identity = format!("{} <{}>", resolved.name, resolved.email);
        if repo.config.author_excluded(&identity) {
            continue;
        }
        let name = resolved.name.to_string();
        let tree = commit.tree()?;
        let parent_tree = match parent_id {
            Some(p) => git.find_commit(p)?.tree()?,
            None => empty.clone(),
        };
        let mut files: BTreeSet<String> = BTreeSet::new();
        let mut commit_renames: Vec<(String, String)> = Vec::new();
        parent_tree
            .changes()?
            .options(|o| {
                o.track_path().track_rewrites(Some(rewrites));
            })
            .for_each_to_obtain_tree(&tree, |change| {
                use gix::object::tree::diff::Change;
                match change {
                    Change::Rewrite {
                        source_location,
                        source_id,
                        location,
                        id,
                        entry_mode,
                        copy: false,
                        ..
                    } => {
                        if !entry_mode.is_tree() {
                            let old = source_location.to_string();
                            let new = location.to_string();
                            commit_renames.push((old, new.clone()));
                            // Pure identical `git mv` migrates history without inflating authorship.
                            if source_id != id {
                                files.insert(new);
                            }
                        }
                    }
                    other => {
                        if !other.entry_mode().is_tree() {
                            files.insert(other.location().to_string());
                        }
                    }
                }
                Ok(std::ops::ControlFlow::Continue(()))
            })?;

        for (old, new) in commit_renames {
            counts.apply_rename(&old, &new);
            if incremental {
                sqlite_renames.push((old, new));
            }
        }
        if files.is_empty() {
            continue;
        }
        commits += 1;
        let small = files.len() <= max_files;
        for f in &files {
            let e = counts.revs.entry(f.clone()).or_default();
            e.revs += 1;
            if small {
                e.small_revs += 1;
            }
            *counts
                .authors
                .entry(Authorship {
                    path: f.clone(),
                    author: name.clone(),
                })
                .or_default() += 1;
        }
        if small {
            let v: Vec<&String> = files.iter().collect();
            for (i, a) in v.iter().enumerate() {
                for b in &v[i + 1..] {
                    if let Some(pair) = Pair::ordered((*a).clone(), (*b).clone()) {
                        *counts.pairs.entry(pair).or_default() += 1;
                    }
                }
            }
        }
    }

    let mut note_parts = Vec::new();
    if shallow {
        note_parts.push(
            "git history is shallow; commit counts and logical coupling are partial".to_string(),
        );
    }
    if capped {
        note_parts.push(format!(
            "history walk capped at {max_commits} commits (`[history].max_commits`)"
        ));
    }
    let history_note = (!note_parts.is_empty()).then(|| note_parts.join("; "));

    let written = store.write(|tx| {
        // Another process that started from the same head may have written first; adding these
        // counts again would count its commits twice.
        if get_meta(tx, "history_head")? != stored_head {
            return Ok(false);
        }
        if !incremental {
            tx.execute_batch(
                "DELETE FROM file_revs; DELETE FROM author_revs; DELETE FROM pair_revs;",
            )?;
        } else {
            for (old, new) in &sqlite_renames {
                migrate_sqlite_rename(tx, old, new)?;
            }
        }
        let mut revs = tx.prepare_cached(
            "INSERT INTO file_revs(path, revs, small_revs) VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET revs = revs + excluded.revs, small_revs = small_revs + excluded.small_revs",
        )?;
        for (path, f) in &counts.revs {
            revs.execute(params![path, f.revs, f.small_revs])?;
        }
        let mut authors = tx.prepare_cached(
            "INSERT INTO author_revs(path, author, revs) VALUES (?1, ?2, ?3)
             ON CONFLICT(path, author) DO UPDATE SET revs = revs + excluded.revs",
        )?;
        for (a, r) in &counts.authors {
            authors.execute(params![a.path, a.author, r])?;
        }
        let mut pairs = tx.prepare_cached(
            "INSERT INTO pair_revs(a, b, shared) VALUES (?1, ?2, ?3) ON CONFLICT(a, b) DO UPDATE SET shared = shared + excluded.shared",
        )?;
        for (pair, n) in &counts.pairs {
            pairs.execute(params![pair.a, pair.b, n])?;
        }
        set_meta(tx, "history_head", &head.to_string())?;
        set_meta(tx, "history_params", &params_key)?;
        match &history_note {
            Some(n) => set_meta(tx, "history_note", n)?,
            None => delete_meta(tx, "history_note")?,
        }
        Ok(true)
    })?;
    if !written {
        return Ok(HistoryReport::default());
    }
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

/// A pair's revision counts: commits that changed both, and the commits (with at most
/// `max_changeset_size` files) that changed each.
pub struct PairRevisions {
    pub shared: i64,
    pub revs_a: i64,
    pub revs_b: i64,
}

/// A pair's logical coupling (code-maat `coupling`).
#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq, PartialOrd, Ord,
)]
pub struct Strength {
    /// Percent of the pair's average revisions in which both changed.
    pub degree: i64,
    pub shared_revisions: i64,
    pub average_revisions: i64,
}

impl Strength {
    /// The coupling of a pair, or `None` when it fails the `[coupling]` thresholds. code-maat
    /// compares the unrounded average revisions against `min_revs`.
    pub fn of(p: &PairRevisions, c: &Coupling) -> Option<Strength> {
        let d = degree(p.shared, p.revs_a, p.revs_b);
        (p.revs_a + p.revs_b >= 2 * i64::from(c.min_revs)
            && p.shared >= i64::from(c.min_shared_revs)
            && d >= i64::from(c.min_coupling)
            && d <= i64::from(c.max_coupling))
        .then(|| Strength {
            degree: d,
            shared_revisions: p.shared,
            average_revisions: (p.revs_a + p.revs_b + 1) / 2,
        })
    }

    /// Strongest first: by degree, then shared revisions.
    pub fn strongest_first(&self, other: &Strength) -> std::cmp::Ordering {
        other
            .degree
            .cmp(&self.degree)
            .then(other.shared_revisions.cmp(&self.shared_revisions))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct Coupled {
    pub path: String,
    #[serde(flatten)]
    pub strength: Strength,
}

/// Files logically coupled to `path` (all non-ignored work-tree files currently tracked in
/// `files`), strongest first.
pub fn coupled(conn: &Connection, path: &str, c: &Coupling) -> Result<Vec<Coupled>> {
    let mut stmt = conn.prepare(
        "SELECT other, shared, ra.small_revs, rb.small_revs FROM (
             SELECT b AS other, shared FROM pair_revs WHERE a = ?1
             UNION ALL SELECT a AS other, shared FROM pair_revs WHERE b = ?1
         )
         JOIN files f ON f.path = other
         JOIN file_revs ra ON ra.path = ?1
         JOIN file_revs rb ON rb.path = other",
    )?;
    let mut rows = stmt.query([path])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let other: String = r.get(0)?;
        let revisions = PairRevisions {
            shared: r.get(1)?,
            revs_a: r.get(2)?,
            revs_b: r.get(3)?,
        };
        if let Some(strength) = Strength::of(&revisions, c) {
            out.push(Coupled {
                path: other,
                strength,
            });
        }
    }
    out.sort_by(|a, b| {
        a.strength
            .strongest_first(&b.strength)
            .then(a.path.cmp(&b.path))
    });
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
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
        .optional()?;
    let Some(total) = total.filter(|t| *t > 0) else {
        return Ok(None);
    };
    Ok(conn
        .query_row("SELECT author, revs FROM author_revs WHERE path = ?1 ORDER BY revs DESC, author LIMIT 1", [path], |r| {
            let revisions: i64 = r.get(1)?;
            Ok(Developer { name: r.get(0)?, revisions, total_revisions: total, ownership: revisions * 100 / total })
        })
        .optional()?)
}

pub fn revisions(conn: &Connection, path: &str) -> Result<i64> {
    Ok(conn
        .query_row("SELECT revs FROM file_revs WHERE path = ?1", [path], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
        .unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use anyhow::bail;

    use super::*;

    #[test]
    fn degree_matches_code_maat() -> Result<()> {
        if degree(5, 6, 8) != 71 || degree(4, 4, 4) != 100 || degree(0, 0, 0) != 0 {
            bail!("degree mismatch");
        }
        Ok(())
    }
}
