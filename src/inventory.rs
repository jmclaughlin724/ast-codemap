pub mod discovery;
pub(crate) mod linking;
mod persistence;
pub(crate) mod selection;
mod sync;
pub(crate) mod workspace;

use self::{discovery::Scan, sync::Prepared};
use crate::{
    analysis::{
        findings::{FindingKind, introduced_findings},
        working_tree::analyze_working_tree_paths,
    },
    lang::Extractors,
    repo::Repo,
    store::{Store, acquire_file_lock, delete_meta, get_meta, set_meta},
};
use anyhow::{Context, Result, anyhow, bail};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Debug, Default, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct SyncReport {
    #[schemars(description = "AST-indexed source files in the index after the sync.")]
    pub files: usize,
    #[schemars(
        description = "All non-ignored work-tree files tracked in the index after the sync."
    )]
    pub tracked_files: usize,
    #[schemars(description = "Indexed source files that failed to parse (`parsed = 0`).")]
    pub unparsed: usize,
    #[schemars(description = "Files extracted in this sync.")]
    pub extracted: usize,
    #[schemars(description = "Files removed from the index in this sync.")]
    pub removed: usize,
    #[schemars(
        description = "Conditions that limit the index, such as failed cargo metadata or shallow git history."
    )]
    pub notes: Vec<String>,
}

pub struct Indexer {
    extractors: Extractors,
    sync: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
}

impl Indexer {
    pub fn new() -> Result<Indexer> {
        Ok(Indexer {
            extractors: Extractors::new()?,
            sync: Mutex::new(HashMap::new()),
        })
    }

    pub fn extractors(&self) -> &Extractors {
        &self.extractors
    }

    pub fn synced_store(&self, repo: &Repo) -> Result<Store> {
        let mut store = Store::open(&repo.db_path)?;
        let sync_lock = {
            let mut locks = self
                .sync
                .lock()
                .map_err(|_| anyhow!("the sync lock table is poisoned"))?;
            Arc::clone(locks.entry(repo.root.clone()).or_default())
        };
        let _guard = sync_lock
            .lock()
            .map_err(|_| anyhow!("a previous sync panicked for {}", repo.root.display()))?;
        sync(repo, &mut store, &self.extractors)?;
        Ok(store)
    }
}

pub(crate) fn acquire_sync_lock(repo: &Repo) -> Result<std::fs::File> {
    let lock_path = repo.db_path.with_extension("sync.lock");
    acquire_file_lock(&lock_path)
}

pub fn sync(repo: &Repo, store: &mut Store, ex: &Extractors) -> Result<(SyncReport, Scan)> {
    let lock = acquire_sync_lock(repo)?;
    sync_tracking_changes(
        repo,
        store,
        ex,
        &lock,
        Refresh::Incremental(BTreeSet::new()),
    )
}

pub fn rebuild(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
) -> Result<(SyncReport, crate::history::HistoryReport)> {
    let lock = acquire_sync_lock(repo)?;
    let _history_lock = crate::history::lock_history(repo)?;
    let history = crate::history::prepare(repo, store.conn(), true)?;
    let (report, _) =
        sync_tracking_changes(repo, store, ex, &lock, Refresh::Full(history.as_ref()))?;
    Ok((report, history.map(|plan| plan.report).unwrap_or_default()))
}

pub(crate) enum Refresh<'a> {
    Full(Option<&'a crate::history::HistoryPlan>),
    Incremental(BTreeSet<String>),
}

pub(crate) fn sync_tracking_changes(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    _lock: &std::fs::File,
    mode: Refresh<'_>,
) -> Result<(SyncReport, Scan)> {
    let baseline = Store::open_snapshot(&repo.db_path)?;
    let full = matches!(mode, Refresh::Full(_));
    let (history, mut verify) = match mode {
        Refresh::Full(plan) => (plan, BTreeSet::new()),
        Refresh::Incremental(paths) => (None, paths),
    };
    let seeded = get_meta(baseline.conn(), "aux_fingerprint")?.is_some();
    let expected = pending_findings(baseline.conn())?;
    verify.extend(expected.keys().cloned());
    let prepared = Prepared::new(repo, baseline.conn(), ex, &verify, full)?;
    if prepared.unchanged() {
        return prepared.current(baseline.conn());
    }
    store.write(|tx| {
        let mut pending = pending_findings(tx)?;
        if pending != expected {
            bail!("pending findings changed during preparation; retry sync");
        }
        let (mut report, scan, changed) = prepared.apply(repo, tx, &mut verify)?;
        if full {
            if let Some(plan) = history {
                if !plan.publish(repo, tx)? {
                    bail!("history changed during rebuild; retry sync");
                }
            } else {
                crate::history::clear_history(tx)?;
            }
            report.notes = index_notes(tx)?;
        }
        if (changed.is_empty() && !full) || (!seeded && verify.is_empty()) {
            scan.verify(repo)?;
            return Ok((report, scan));
        }
        if seeded {
            verify.extend(changed.iter().cloned());
        }
        let paths: Vec<_> = verify.into_iter().collect();
        let after = analyze_working_tree_paths(repo, tx, ex, &paths)?;
        let mut before = if after.is_empty() {
            Vec::new()
        } else {
            analyze_working_tree_paths(repo, baseline.conn(), ex, &paths)?
        };
        let mut outstanding = HashMap::new();
        for (path, ids) in &pending {
            for id in ids {
                outstanding
                    .entry(id.clone())
                    .or_insert_with(Vec::new)
                    .push(path.clone());
            }
        }
        let mut carried = HashMap::new();
        before.retain(|finding| {
            let id = finding.identity();
            if let Some(origin) = outstanding.get_mut(&id).and_then(Vec::pop) {
                carried.entry(id).or_insert_with(Vec::new).push(origin);
                return false;
            }
            true
        });
        pending.clear();
        for finding in introduced_findings(before, after) {
            let id = finding.identity();
            let chain = match &finding.kind {
                FindingKind::Boundary { chain, .. } => chain.as_slice(),
                FindingKind::Cycle { cycle } => cycle.as_slice(),
                _ => &[],
            };
            let origin = carried
                .get_mut(&id)
                .and_then(Vec::pop)
                .filter(|p| *p == finding.path || chain.contains(p))
                .or_else(|| {
                    chain
                        .iter()
                        .find(|p| changed.binary_search(p).is_ok())
                        .cloned()
                })
                .unwrap_or(finding.path);
            pending.entry(origin).or_default().push(id);
        }
        let mut receipts = BTreeMap::new();
        crate::store::load_finding_receipts(tx, &mut receipts)?;
        receipts
            .retain(|path, _| pending.contains_key(path) && changed.binary_search(path).is_err());
        crate::store::save_finding_receipts(tx, &receipts)?;
        if pending.is_empty() {
            delete_meta(tx, PENDING_FINDINGS_KEY)?;
        } else {
            set_meta(tx, PENDING_FINDINGS_KEY, &serde_json::to_string(&pending)?)?;
        }
        scan.verify(repo)?;
        Ok((report, scan))
    })
}

const PENDING_FINDINGS_KEY: &str = "pending_findings";

pub(crate) fn pending_findings(conn: &Connection) -> Result<BTreeMap<String, Vec<String>>> {
    match get_meta(conn, PENDING_FINDINGS_KEY)? {
        Some(json) => serde_json::from_str(&json)
            .with_context(|| format!("parsing meta key {PENDING_FINDINGS_KEY}")),
        None => Ok(BTreeMap::new()),
    }
}

pub fn extractor_identity() -> Result<&'static str> {
    static IDENTITY: OnceLock<std::result::Result<String, String>> = OnceLock::new();
    IDENTITY
        .get_or_init(|| read_extractor_identity().map_err(|e| format!("{e:#}")))
        .as_deref()
        .map_err(|e| anyhow!("{e}"))
}

fn read_extractor_identity() -> Result<String> {
    let exe = std::env::current_exe().context("locating the running codemap binary")?;
    let file = std::fs::File::open(&exe)
        .with_context(|| format!("opening the executable {}", exe.display()))?;
    let digest = blake3::Hasher::new()
        .update_reader(file)
        .with_context(|| format!("hashing the executable {}", exe.display()))?
        .finalize();
    Ok(format!("{}:{}", env!("CARGO_PKG_VERSION"), digest.to_hex()))
}

pub fn index_notes(conn: &Connection) -> Result<Vec<String>> {
    [
        "rust_note",
        "js_note",
        "jest_note",
        "npm_note",
        "go_note",
        "go_work_note",
        "history_note",
    ]
    .iter()
    .filter_map(|k| get_meta(conn, k).transpose())
    .collect()
}
