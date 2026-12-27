use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::{
    repo::{Coupling, Repo},
    store::{Store, acquire_file_lock, delete_meta, get_meta, set_meta},
};

#[derive(Debug, Default, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct HistoryReport {
    #[schemars(description = "Commits added to the history counts in this update.")]
    pub commits: usize,
    #[schemars(description = "Whether the counts were rebuilt from scratch.")]
    pub rebuilt: bool,
}

#[derive(Default, Clone, Copy)]
struct FileRevs {
    revs: i64,
    small_revs: i64,
}

#[derive(PartialEq, Eq, Hash, Clone)]
struct Authorship {
    path: String,
    author: String,
}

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
    authors_by_path: HashMap<String, HashSet<String>>,
    pairs: HashMap<Pair, i64>,
    neighbors: HashMap<String, HashSet<String>>,
}

impl Counts {
    fn add_author(&mut self, path: String, author: String, delta: i64) {
        self.authors_by_path
            .entry(path.clone())
            .or_default()
            .insert(author.clone());
        *self.authors.entry(Authorship { path, author }).or_default() += delta;
    }

    fn add_pair(&mut self, a: String, b: String, delta: i64) {
        if let Some(pair) = Pair::ordered(a, b) {
            self.neighbors
                .entry(pair.a.clone())
                .or_default()
                .insert(pair.b.clone());
            self.neighbors
                .entry(pair.b.clone())
                .or_default()
                .insert(pair.a.clone());
            *self.pairs.entry(pair).or_default() += delta;
        }
    }

    fn apply_renames(&mut self, renames: &[(String, String)]) {
        let map: HashMap<&str, &str> = renames
            .iter()
            .filter(|(old, new)| old != new)
            .map(|(old, new)| (old.as_str(), new.as_str()))
            .collect();
        if map.is_empty() {
            return;
        }
        let mut moved_revs: Vec<(&str, FileRevs)> = Vec::new();
        for (&old, &new) in &map {
            if let Some(old_r) = self.revs.remove(old) {
                moved_revs.push((new, old_r));
            }
        }
        for (new, old_r) in moved_revs {
            let dst = self.revs.entry(new.to_string()).or_default();
            dst.revs += old_r.revs;
            dst.small_revs += old_r.small_revs;
        }
        let mut author_moves: Vec<(String, String, i64)> = Vec::new();
        for (&old, &new) in &map {
            if let Some(names) = self.authors_by_path.remove(old) {
                for author in names {
                    let key = Authorship {
                        path: old.to_string(),
                        author,
                    };
                    if let Some(v) = self.authors.remove(&key) {
                        author_moves.push((new.to_string(), key.author, v));
                    }
                }
            }
        }
        for (new_path, author, v) in author_moves {
            self.add_author(new_path, author, v);
        }
        let mut moved_pairs: HashMap<Pair, i64> = HashMap::new();
        for &old in map.keys() {
            if let Some(others) = self.neighbors.remove(old) {
                for other in others {
                    if let Some(set) = self.neighbors.get_mut(&other) {
                        set.remove(old);
                        if set.is_empty() {
                            self.neighbors.remove(&other);
                        }
                    }
                    if let Some(p) = Pair::ordered(old.to_string(), other)
                        && let Some(v) = self.pairs.remove(&p)
                    {
                        moved_pairs.insert(p, v);
                    }
                }
            }
        }
        for (p, v) in moved_pairs {
            let na = map.get(p.a.as_str()).copied().unwrap_or(p.a.as_str());
            let nb = map.get(p.b.as_str()).copied().unwrap_or(p.b.as_str());
            self.add_pair(na.to_string(), nb.to_string(), v);
        }
    }
}

fn migrate_sqlite_renames(tx: &Transaction<'_>, renames: &[(String, String)]) -> Result<()> {
    let map: HashMap<&str, &str> = renames
        .iter()
        .filter(|(old, new)| old != new)
        .map(|(old, new)| (old.as_str(), new.as_str()))
        .collect();
    if map.is_empty() {
        return Ok(());
    }
    let mut rev_moves: Vec<(&str, i64, i64)> = Vec::new();
    for (&old, &new) in &map {
        if let Some((revs, small_revs)) = tx
            .query_row(
                "SELECT revs, small_revs FROM file_revs WHERE path = ?1",
                [old],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
        {
            tx.execute("DELETE FROM file_revs WHERE path = ?1", [old])?;
            rev_moves.push((new, revs, small_revs));
        }
    }
    if !rev_moves.is_empty() {
        let mut ins = tx.prepare_cached(
            "INSERT INTO file_revs(path, revs, small_revs) VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET revs = revs + excluded.revs, small_revs = small_revs + excluded.small_revs",
        )?;
        for (new, revs, small_revs) in rev_moves {
            ins.execute(params![new, revs, small_revs])?;
        }
    }
    let mut author_moves: Vec<(&str, String, i64)> = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT author, revs FROM author_revs WHERE path = ?1")?;
        for (&old, &new) in &map {
            let rows: Vec<(String, i64)> = stmt
                .query_map([old], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            if !rows.is_empty() {
                tx.execute("DELETE FROM author_revs WHERE path = ?1", [old])?;
                for (author, revs) in rows {
                    author_moves.push((new, author, revs));
                }
            }
        }
    }
    if !author_moves.is_empty() {
        let mut ins = tx.prepare_cached(
            "INSERT INTO author_revs(path, author, revs) VALUES (?1, ?2, ?3)
             ON CONFLICT(path, author) DO UPDATE SET revs = revs + excluded.revs",
        )?;
        for (new, author, revs) in author_moves {
            ins.execute(params![new, author, revs])?;
        }
    }
    let mut pair_rows: HashMap<(String, String), i64> = HashMap::new();
    {
        let mut stmt = tx.prepare("SELECT a, b, shared FROM pair_revs WHERE a = ?1 OR b = ?1")?;
        for &old in map.keys() {
            let rows: Vec<(String, String, i64)> = stmt
                .query_map([old], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (a, b, shared) in rows {
                pair_rows.insert((a, b), shared);
            }
        }
    }
    if !pair_rows.is_empty() {
        let mut del = tx.prepare_cached("DELETE FROM pair_revs WHERE a = ?1 AND b = ?2")?;
        for (a, b) in pair_rows.keys() {
            del.execute(params![a, b])?;
        }
        let mut ins = tx.prepare_cached(
            "INSERT INTO pair_revs(a, b, shared) VALUES (?1, ?2, ?3)
             ON CONFLICT(a, b) DO UPDATE SET shared = shared + excluded.shared",
        )?;
        for ((a, b), shared) in pair_rows {
            let na = map.get(a.as_str()).copied().unwrap_or(a.as_str());
            let nb = map.get(b.as_str()).copied().unwrap_or(b.as_str());
            if let Some(p) = Pair::ordered(na.to_string(), nb.to_string()) {
                ins.execute(params![p.a, p.b, shared])?;
            }
        }
    }
    Ok(())
}

const MAX_CAS_ATTEMPTS: usize = 3;

pub(crate) fn lock_history(repo: &Repo) -> Result<std::fs::File> {
    let lock_path = repo.db_path.with_extension("history.lock");
    acquire_file_lock(&lock_path)
}

pub fn update(repo: &Repo, store: &mut Store) -> Result<HistoryReport> {
    let _lock = lock_history(repo)?;
    for _attempt in 0..MAX_CAS_ATTEMPTS {
        let Some(plan) = prepare(repo, store.conn(), false)? else {
            return Ok(HistoryReport::default());
        };
        if store.write(|tx| plan.publish(repo, tx))? {
            return Ok(plan.report);
        }
    }
    bail!(
        "history update for {} did not commit after {MAX_CAS_ATTEMPTS} compare-and-swap attempts",
        repo.root.display()
    )
}

pub(crate) struct HistoryPlan {
    pub(crate) report: HistoryReport,
    expected: Option<String>,
    action: HistoryAction,
}

enum HistoryAction {
    NonGit,
    Unborn,
    Commit(Box<CommitPlan>),
}

struct CommitPlan {
    head: gix::ObjectId,
    params_key: String,
    counts: Counts,
    renames: Vec<Vec<(String, String)>>,
    capped: bool,
    note: Option<String>,
}

struct HistoryInputs {
    key: String,
    shallow: bool,
    mailmap: gix::mailmap::Snapshot,
}

impl HistoryInputs {
    fn read(repo: &Repo, git: &gix::Repository) -> Result<Self> {
        let boundaries = git
            .shallow_commits()
            .context("reading shallow boundaries")?;
        let mut mailmap = gix::mailmap::Snapshot::default();
        git.open_mailmap_into(&mut mailmap)
            .context("reading history mailmap")?;
        let mut digest = blake3::Hasher::new();
        if let Some(commits) = &boundaries {
            for id in commits.iter() {
                digest.update(id.to_string().as_bytes());
            }
        }
        digest.update(b"|");
        for entry in mailmap.entries() {
            for field in [
                Some(entry.old_email()),
                entry.old_name(),
                entry.new_email(),
                entry.new_name(),
            ] {
                if let Some(bytes) = field {
                    digest.update(&u64::try_from(bytes.len())?.to_le_bytes());
                    digest.update(bytes);
                } else {
                    digest.update(&u64::MAX.to_le_bytes());
                }
            }
        }
        let key = format!(
            "{}|{:?}|{}|{}",
            repo.config.coupling.max_changeset_size,
            repo.config.history.exclude_authors,
            repo.config.history.max_commits,
            digest.finalize().to_hex()
        );
        Ok(Self {
            key,
            shallow: boundaries.is_some(),
            mailmap,
        })
    }
}

pub(crate) fn prepare(repo: &Repo, conn: &Connection, full: bool) -> Result<Option<HistoryPlan>> {
    let stored_head = get_meta(conn, "history_head")?;
    let empty = |action| {
        (full || stored_head.is_some()).then(|| HistoryPlan {
            report: HistoryReport::default(),
            expected: stored_head.clone(),
            action,
        })
    };
    let Some(mut git) = repo.open_git()? else {
        return Ok(empty(HistoryAction::NonGit));
    };
    let head = match git.head_id() {
        Ok(id) => id.detach(),
        Err(_) if git.head()?.is_unborn() => return Ok(empty(HistoryAction::Unborn)),
        Err(e) => return Err(e).context("reading HEAD"),
    };
    let HistoryInputs {
        key: params_key,
        shallow,
        mailmap,
    } = HistoryInputs::read(repo, &git)?;
    let index = git.index_or_empty()?;
    let cache = git.compute_object_cache_size_for_tree_diffs(&index);
    git.object_cache_size_if_unset(cache);
    let max_files = usize::try_from(repo.config.coupling.max_changeset_size)?;
    let max_commits = repo.config.history.max_commits;
    let empty = git.empty_tree();
    let rewrites = gix::diff::Rewrites {
        copies: None,
        percentage: Some(0.5),
        limit: 1000,
        ..Default::default()
    };

    let last: Option<gix::ObjectId> = stored_head
        .as_deref()
        .filter(|_| !full)
        .map(|s| gix::ObjectId::from_hex(s.as_bytes()))
        .transpose()
        .context("decoding stored history head")?;
    let same_params =
        !full && get_meta(conn, "history_params")?.as_deref() == Some(params_key.as_str());
    if same_params && last == Some(head) {
        return Ok(None);
    }
    let incremental = match last {
        Some(old) if same_params && git.has_object(old) => git
            .merge_base(old, head)
            .context("finding the merge base of the stored history head and HEAD")?
            .is_some_and(|b| b.detach() == old),
        _ => false,
    };
    let prior_capped = incremental && get_meta(conn, "history_capped")?.is_some();

    let mut walk = git.rev_walk([head]);
    if incremental && let Some(old) = last {
        walk = walk.with_hidden([old]);
    }

    let mut commit_list: Vec<(gix::ObjectId, Option<gix::ObjectId>)> = Vec::new();
    let mut capped = prior_capped;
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
    let mut sqlite_renames: Vec<Vec<(String, String)>> = Vec::new();
    let mut commits = 0;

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

        if !commit_renames.is_empty() {
            counts.apply_renames(&commit_renames);
            if incremental {
                sqlite_renames.push(commit_renames);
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
            counts.add_author(f.clone(), name.clone(), 1);
        }
        if small {
            let v: Vec<&String> = files.iter().collect();
            for (i, a) in v.iter().enumerate() {
                for b in &v[i + 1..] {
                    counts.add_pair((*a).clone(), (*b).clone(), 1);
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

    Ok(Some(HistoryPlan {
        report: HistoryReport {
            commits,
            rebuilt: !incremental,
        },
        expected: stored_head,
        action: HistoryAction::Commit(Box::new(CommitPlan {
            head,
            params_key,
            counts,
            renames: sqlite_renames,
            capped,
            note: history_note,
        })),
    }))
}

fn clear_history(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("DELETE FROM file_revs; DELETE FROM author_revs; DELETE FROM pair_revs;")?;
    for key in [
        "history_head",
        "history_params",
        "history_capped",
        "history_note",
    ] {
        delete_meta(tx, key)?;
    }
    Ok(())
}

impl HistoryPlan {
    pub(crate) fn publish(&self, repo: &Repo, tx: &Transaction<'_>) -> Result<bool> {
        if get_meta(tx, "history_head")? != self.expected {
            return Ok(false);
        }
        let current = Repo::discover_readonly(&repo.root)?
            .context("repository disappeared during history preparation")?;
        if current.root != repo.root || current.git_dir != repo.git_dir {
            return Ok(false);
        }
        match (&self.action, current.open_git()?) {
            (HistoryAction::NonGit, None) => clear_history(tx)?,
            (HistoryAction::Unborn, Some(git)) if git.head()?.is_unborn() => clear_history(tx)?,
            (HistoryAction::Commit(plan), Some(git))
                if git.head_id()?.detach() == plan.head
                    && HistoryInputs::read(&current, &git)?.key == plan.params_key =>
            {
                plan.publish(tx, self.report.rebuilt)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl CommitPlan {
    fn publish(&self, tx: &Transaction<'_>, rebuilt: bool) -> Result<()> {
        if rebuilt {
            clear_history(tx)?;
        } else {
            for batch in &self.renames {
                migrate_sqlite_renames(tx, batch)?;
            }
        }
        let mut revs = tx.prepare_cached(
                "INSERT INTO file_revs(path, revs, small_revs) VALUES (?1, ?2, ?3)
                 ON CONFLICT(path) DO UPDATE SET revs = revs + excluded.revs, small_revs = small_revs + excluded.small_revs",
            )?;
        for (path, f) in &self.counts.revs {
            revs.execute(params![path, f.revs, f.small_revs])?;
        }
        let mut authors = tx.prepare_cached(
            "INSERT INTO author_revs(path, author, revs) VALUES (?1, ?2, ?3)
                 ON CONFLICT(path, author) DO UPDATE SET revs = revs + excluded.revs",
        )?;
        for (a, r) in &self.counts.authors {
            authors.execute(params![a.path, a.author, r])?;
        }
        let mut pairs = tx.prepare_cached(
                "INSERT INTO pair_revs(a, b, shared) VALUES (?1, ?2, ?3) ON CONFLICT(a, b) DO UPDATE SET shared = shared + excluded.shared",
            )?;
        for (pair, n) in &self.counts.pairs {
            pairs.execute(params![pair.a, pair.b, n])?;
        }
        set_meta(tx, "history_head", &self.head.to_string())?;
        set_meta(tx, "history_params", &self.params_key)?;
        if self.capped {
            set_meta(tx, "history_capped", "1")?;
        } else {
            delete_meta(tx, "history_capped")?;
        }
        match &self.note {
            Some(n) => set_meta(tx, "history_note", n)?,
            None => delete_meta(tx, "history_note")?,
        }
        Ok(())
    }
}

pub fn degree(shared: i64, revs_a: i64, revs_b: i64) -> i64 {
    if revs_a + revs_b == 0 {
        0
    } else {
        shared * 200 / (revs_a + revs_b)
    }
}

pub struct PairRevisions {
    pub shared: i64,
    pub revs_a: i64,
    pub revs_b: i64,
}

#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq, PartialOrd, Ord,
)]
#[schemars(description = "A pair's logical coupling (code-maat `coupling`).")]
pub struct Strength {
    #[schemars(description = "Percent of the pair's average revisions in which both changed.")]
    pub degree: i64,
    pub shared_revisions: i64,
    pub average_revisions: i64,
}

impl Strength {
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
    #[schemars(description = "Commits by this author touching the file.")]
    pub revisions: i64,
    #[schemars(description = "All commits touching the file.")]
    pub total_revisions: i64,
    #[schemars(description = "`revisions / total_revisions` in whole percent.")]
    pub ownership: i64,
}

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
    use anyhow::Result;

    use super::{
        Authorship, Counts, FileRevs, Pair, degree, main_developer, migrate_sqlite_renames,
        revisions,
    };
    use crate::store::Store;
    use anyhow::bail;

    #[test]
    fn degree_matches_code_maat() -> Result<()> {
        if degree(5, 6, 8) != 71 || degree(4, 4, 4) != 100 || degree(0, 0, 0) != 0 {
            bail!("degree mismatch");
        }
        Ok(())
    }

    #[test]
    fn counts_apply_renames_handles_swaps_and_chains_atomically() -> Result<()> {
        let mut counts = Counts::default();
        counts.revs.insert(
            "a.rs".to_string(),
            FileRevs {
                revs: 3,
                small_revs: 3,
            },
        );
        counts.revs.insert(
            "b.rs".to_string(),
            FileRevs {
                revs: 7,
                small_revs: 5,
            },
        );
        counts.add_author("a.rs".to_string(), "Ada".to_string(), 3);
        counts.add_author("b.rs".to_string(), "Grace".to_string(), 7);
        counts.add_pair("a.rs".to_string(), "c.rs".to_string(), 2);
        counts.add_pair("b.rs".to_string(), "c.rs".to_string(), 4);
        counts.apply_renames(&[
            ("b.rs".to_string(), "a.rs".to_string()),
            ("a.rs".to_string(), "z.rs".to_string()),
        ]);
        let path_a = "a.rs";
        let path_b = "b.rs";
        let path_z = "z.rs";
        if counts.revs.get(path_a).map(|r| r.revs) != Some(7)
            || counts.revs.get(path_z).map(|r| r.revs) != Some(3)
            || counts.revs.contains_key(path_b)
        {
            bail!("chain rename corrupted file_revs");
        }
        if counts.authors.get(&Authorship {
            path: "a.rs".to_string(),
            author: "Grace".to_string(),
        }) != Some(&7)
            || counts.authors.get(&Authorship {
                path: "z.rs".to_string(),
                author: "Ada".to_string(),
            }) != Some(&3)
        {
            bail!("chain rename corrupted author_revs");
        }
        counts.apply_renames(&[
            ("a.rs".to_string(), "z.rs".to_string()),
            ("z.rs".to_string(), "a.rs".to_string()),
        ]);
        if counts.revs.get(path_z).map(|r| r.revs) != Some(7)
            || counts.revs.get(path_a).map(|r| r.revs) != Some(3)
        {
            bail!("swap rename corrupted file_revs");
        }
        let ac = Pair::ordered("a.rs".to_string(), "c.rs".to_string());
        let zc = Pair::ordered("z.rs".to_string(), "c.rs".to_string());
        if ac.and_then(|p| counts.pairs.get(&p).copied()) != Some(2)
            || zc.and_then(|p| counts.pairs.get(&p).copied()) != Some(4)
        {
            bail!("swap rename corrupted pair_revs");
        }
        Ok(())
    }

    #[test]
    fn migrate_sqlite_renames_handles_swaps_and_chains() -> Result<()> {
        let dir = tempfile::TempDir::new()?;
        let mut store = Store::open(&dir.path().join("index.sqlite3"))?;
        store.write(|tx| {
            tx.execute(
                "INSERT INTO file_revs(path, revs, small_revs) VALUES ('a.rs', 2, 2), ('b.rs', 5, 5)",
                [],
            )?;
            tx.execute(
                "INSERT INTO author_revs(path, author, revs) VALUES ('a.rs', 'Ada', 2), ('b.rs', 'Grace', 5)",
                [],
            )?;
            tx.execute(
                "INSERT INTO pair_revs(a, b, shared) VALUES ('a.rs', 'c.rs', 1), ('b.rs', 'c.rs', 4)",
                [],
            )?;
            migrate_sqlite_renames(
                tx,
                &[
                    ("b.rs".to_string(), "a.rs".to_string()),
                    ("a.rs".to_string(), "z.rs".to_string()),
                ],
            )?;
            migrate_sqlite_renames(
                tx,
                &[
                    ("a.rs".to_string(), "z.rs".to_string()),
                    ("z.rs".to_string(), "a.rs".to_string()),
                ],
            )?;
            Ok(())
        })?;
        if revisions(store.conn(), "a.rs")? != 2
            || revisions(store.conn(), "z.rs")? != 5
            || revisions(store.conn(), "b.rs")? != 0
        {
            bail!("sqlite rename migration corrupted file_revs");
        }
        let a_dev = main_developer(store.conn(), "a.rs")?;
        let z_dev = main_developer(store.conn(), "z.rs")?;
        if a_dev.as_ref().map(|d| d.name.as_str()) != Some("Ada")
            || z_dev.as_ref().map(|d| d.name.as_str()) != Some("Grace")
        {
            bail!("sqlite rename migration corrupted author_revs: {a_dev:?} {z_dev:?}");
        }
        let ac_shared: i64 = store.conn().query_row(
            "SELECT shared FROM pair_revs WHERE a = 'a.rs' AND b = 'c.rs'",
            [],
            |r| r.get(0),
        )?;
        let zc_shared: i64 = store.conn().query_row(
            "SELECT shared FROM pair_revs WHERE a = 'c.rs' AND b = 'z.rs'",
            [],
            |r| r.get(0),
        )?;
        if ac_shared != 1 || zc_shared != 4 {
            bail!("sqlite rename migration corrupted pair_revs: ac={ac_shared} zc={zc_shared}");
        }
        Ok(())
    }
}
