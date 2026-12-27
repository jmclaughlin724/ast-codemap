use super::{
    SyncReport,
    discovery::{self, Candidate, ManifestKind, Scan, Stamp, generated_paths},
    extractor_identity, index_notes,
    linking::{JsRelink, LinkedImport, link_go, link_python, link_rust},
    persistence::{update_file_metadata, write_file, write_non_code_file},
    workspace::{NpmPackages, cargo_metadata, go_modules, npm_packages},
};
use crate::{
    facts::{Extracted, ImportKind},
    lang::{Extractors, js, tags},
    repo::{self, Lang, Repo},
    resolve::{go, rust},
    store::{delete_meta, get_meta, set_meta},
};
use anyhow::{Context, Result, bail};
use rayon::iter::{IntoParallelRefIterator, ParallelIterator};
use rusqlite::{Connection, Transaction, params};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::Path,
};

#[derive(PartialEq, Eq)]
struct Stored {
    stamp: Stamp,
    hash: Vec<u8>,
    extractor: Option<String>,
}

enum Work {
    Touch {
        rel: String,
        stamp: Stamp,
    },
    TrackNonCode {
        rel: String,
        stamp: Stamp,
    },
    Extract {
        rel: String,
        lang: Lang,
        stamp: Stamp,
        hash: Vec<u8>,
        content_changed: bool,
        x: Box<Extracted>,
    },
}

fn fingerprint<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let mut h = blake3::Hasher::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update(b"\n");
    }
    h.finalize().to_hex().to_string()
}

#[derive(Default, PartialEq, Eq)]
struct State {
    files: HashMap<String, Stored>,
    dirty: bool,
    aux: Option<String>,
    js: Option<String>,
    cargo: Option<String>,
    python: Option<String>,
    go: Option<String>,
    jest_cached: bool,
}

impl State {
    fn extract(
        &self,
        repo: &Repo,
        ex: &Extractors,
        changed: &[&Candidate],
        js_workspaces: &HashMap<String, js::WorkspacePkg>,
        extractor: &str,
        full: bool,
    ) -> Result<Vec<Work>> {
        changed
            .par_iter()
            .map_init(tags::Worker::default, |worker, c| -> Result<Work> {
                let stored = self.files.get(&c.rel);
                let Some(lang) = c.lang else {
                    return Ok(Work::TrackNonCode {
                        rel: c.rel.clone(),
                        stamp: c.stamp,
                    });
                };
                let bytes = std::fs::read(&c.abs).with_context(|| format!("reading {}", c.rel))?;
                let hash = blake3::hash(&bytes).as_bytes().to_vec();
                if c.digest.as_ref().map(|d| d.as_bytes().as_slice()) != Some(hash.as_slice()) {
                    bail!("{} changed during extraction; retry sync", c.rel);
                }
                if !full
                    && stored.is_some_and(|s| {
                        s.extractor.as_deref() == Some(extractor) && s.hash == hash
                    })
                {
                    return Ok(Work::Touch {
                        rel: c.rel.clone(),
                        stamp: c.stamp,
                    });
                }
                let x = ex
                    .extract(repo, lang, &c.abs, &bytes, js_workspaces, worker)
                    .with_context(|| format!("extracting {}", c.rel))?;
                Ok(Work::Extract {
                    rel: c.rel.clone(),
                    lang,
                    stamp: c.stamp,
                    content_changed: stored.is_none_or(|s| s.hash != hash),
                    hash,
                    x: Box::new(x),
                })
            })
            .collect()
    }

    fn load(conn: &Connection) -> Result<Self> {
        let mut existing: HashMap<String, Stored> = HashMap::new();
        {
            let mut stmt =
                conn.prepare("SELECT path, mtime_ns, size, hash, extractor FROM files")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                existing.insert(
                    r.get(0)?,
                    Stored {
                        stamp: Stamp {
                            mtime_ns: r.get(1)?,
                            size: r.get(2)?,
                        },
                        hash: r.get(3)?,
                        extractor: r.get(4)?,
                    },
                );
            }
        }
        Ok(Self {
            files: existing,
            dirty: get_meta(conn, "sync_dirty")?.is_some(),
            aux: get_meta(conn, "aux_fingerprint")?,
            js: get_meta(conn, "js_config_fingerprint")?,
            cargo: get_meta(conn, "cargo_fingerprint")?,
            python: get_meta(conn, "python_fingerprint")?,
            go: get_meta(conn, "go_fingerprint")?,
            jest_cached: get_meta(conn, "jest_configs")?.is_some(),
        })
    }
}

enum RustLink {
    Cached,
    Refresh(rust::WorkspacesResult),
}

struct Links {
    previous: Option<HashSet<LinkedImport>>,
    js: Option<JsRelink>,
    rust: Option<RustLink>,
    go: Option<go::Modules>,
    python: bool,
    generated: HashSet<String>,
    aux_fp: String,
    js_cfg_fp: String,
    cargo_fp: String,
    py_fp: String,
    go_fp: String,
}

pub(super) struct Prepared {
    state: State,
    full: bool,
    scan: Scan,
    removed: Vec<String>,
    work: Vec<Work>,
    links: Option<Links>,
    notes: Vec<(&'static str, Option<String>)>,
    extractor: &'static str,
}

impl Prepared {
    pub(super) fn new(repo: &Repo, conn: &Connection, ex: &Extractors, full: bool) -> Result<Self> {
        repo::ensure_config_schema(&repo.root)?;
        let state = State::load(conn)?;
        let existing = &state.files;
        let sync_dirty = full || state.dirty;
        let scan = discovery::scan(repo)?;
        let present: HashSet<&str> = scan.candidates.iter().map(|c| c.rel.as_str()).collect();
        let removed: Vec<String> = existing
            .keys()
            .filter(|p| !present.contains(p.as_str()))
            .cloned()
            .collect();
        let extractor = extractor_identity()?;
        let other_extractor = |stored: &Stored| stored.extractor.as_deref() != Some(extractor);
        let changed: Vec<&Candidate> = scan
            .candidates
            .iter()
            .filter(|c| {
                existing.get(&c.rel).is_none_or(|stored| {
                    full || stored.stamp != c.stamp
                        || c.digest
                            .as_ref()
                            .is_some_and(|hash| hash.as_bytes().as_slice() != stored.hash)
                        || (c.lang.is_some() && other_extractor(stored))
                })
            })
            .collect();

        let manifests_fp = fingerprint(scan.manifests.iter().map(|m| m.stamp.as_str()));
        let cargo_fp = fingerprint(
            scan.manifests
                .iter()
                .filter(|m| m.kind == ManifestKind::Cargo)
                .map(|m| m.stamp.as_str())
                .chain(
                    scan.candidates
                        .iter()
                        .filter(|c| c.lang == Some(Lang::Rust))
                        .map(|c| c.rel.as_str()),
                ),
        );
        let go_fp = fingerprint(
            scan.manifests
                .iter()
                .filter(|m| m.kind == ManifestKind::Go)
                .map(|m| m.stamp.as_str()),
        );
        let py_fp = fingerprint(
            scan.manifests
                .iter()
                .filter(|m| m.kind == ManifestKind::Python)
                .map(|m| m.stamp.as_str()),
        );
        let js_cfg_fp = fingerprint(
            scan.manifests
                .iter()
                .filter(|m| m.kind == ManifestKind::Npm)
                .map(|m| m.stamp.as_str())
                .chain(scan.ts_configs.iter().map(|c| c.stamp.as_str()))
                .chain(scan.jest_configs.iter().map(|c| c.stamp.as_str())),
        );
        let attrs_fp = &scan.attributes;
        let aux_fp =
            fingerprint([manifests_fp.as_str(), js_cfg_fp.as_str(), attrs_fp.as_str()].into_iter());
        let js_cfg_changed = full || state.js.as_ref() != Some(&js_cfg_fp);
        let cargo_changed = state.cargo.as_ref() != Some(&cargo_fp);
        let go_changed = state.go.as_ref() != Some(&go_fp);
        let python_changed = state.python.as_ref() != Some(&py_fp);
        let aux_changed = state.aux.as_ref() != Some(&aux_fp)
            || js_cfg_changed
            || cargo_changed
            || go_changed
            || python_changed;
        let added_any = changed.iter().any(|c| !existing.contains_key(&c.rel));

        if !removed.is_empty() || !changed.is_empty() || aux_changed || sync_dirty {
            ex.resolvers.clear_cache();
        }

        let npm_read = changed
            .iter()
            .any(|c| matches!(c.lang, Some(Lang::TypeScript | Lang::JavaScript)))
            || js_cfg_changed
            || sync_dirty
            || added_any
            || !state.jest_cached
            || !removed.is_empty();
        let NpmPackages {
            workspaces: js_workspaces,
            jest_configs,
            jest_notes,
            errors: npm_errors,
        } = if npm_read {
            npm_packages(&repo.root, &scan.manifests, &scan.jest_configs)
        } else {
            NpmPackages::default()
        };

        let mut work = state.extract(repo, ex, &changed, &js_workspaces, extractor, full)?;

        let mut notes = Vec::new();
        if js_cfg_changed || sync_dirty {
            let js_note = tsconfig_note(repo, ex, &scan);
            let npm_note = (!npm_errors.is_empty()).then(|| {
                format!(
                    "package.json files that could not be read: {}",
                    npm_errors.join("; ")
                )
            });
            notes.extend([("js_note", js_note), ("npm_note", npm_note)]);
        }
        if js_cfg_changed || !state.jest_cached {
            notes.push(("jest_configs", Some(serde_json::to_string(&jest_configs)?)));
            notes.push((
                "jest_note",
                (!jest_notes.is_empty()).then(|| format!("Jest config: {}", jest_notes.join("; "))),
            ));
        }
        let structural =
            !removed.is_empty() || work.iter().any(|w| !matches!(w, Work::Touch { .. }));
        let needs_relink = structural || aux_changed || sync_dirty;
        let links = if needs_relink {
            let mut touched_langs: HashSet<_> = removed
                .iter()
                .filter_map(|p| Lang::from_path(Path::new(p)))
                .collect();
            for item in &work {
                if let Work::Extract { lang, .. } = item {
                    touched_langs.insert(*lang);
                }
            }
            let membership = added_any || !removed.is_empty();
            let needs_link = |lang| {
                sync_dirty
                    || touched_langs.contains(&lang)
                    || (membership && scan.candidates.iter().any(|c| c.lang == Some(lang)))
            };
            let js =
                if !full && !existing.is_empty() && (js_cfg_changed || sync_dirty || membership) {
                    let replaced = removed
                        .iter()
                        .chain(work.iter().filter_map(|w| match w {
                            Work::Extract { rel, .. } => Some(rel),
                            _ => None,
                        }))
                        .cloned()
                        .collect();
                    let js =
                        JsRelink::prepare(repo, conn, &ex.resolvers, &js_workspaces, replaced)?;
                    if !js.reextract.is_empty() {
                        let refresh: Vec<_> = scan
                            .candidates
                            .iter()
                            .filter(|c| js.reextract.contains(&c.rel))
                            .collect();
                        work.retain(
                            |w| !matches!(w, Work::Touch { rel, .. } if js.reextract.contains(rel)),
                        );
                        work.extend(state.extract(
                            repo,
                            ex,
                            &refresh,
                            &js_workspaces,
                            extractor,
                            true,
                        )?);
                    }
                    Some(js)
                } else {
                    None
                };
            let rust = (needs_link(Lang::Rust) || cargo_changed).then(|| {
                if cargo_changed || sync_dirty {
                    RustLink::Refresh(cargo_metadata(repo, &scan.manifests))
                } else {
                    RustLink::Cached
                }
            });
            let go =
                (needs_link(Lang::Go) || go_changed).then(|| go_modules(repo, &scan.manifests));
            let python = sync_dirty || touched_langs.contains(&Lang::Python) || python_changed;
            let previous = (!existing.is_empty() && (membership || aux_changed || sync_dirty))
                .then(|| LinkedImport::load(conn))
                .transpose()?;
            let generated = generated_paths(repo, scan.candidates.iter().map(|c| c.rel.as_str()))?
                .into_iter()
                .map(str::to_owned)
                .collect();
            Some(Links {
                previous,
                js,
                rust,
                python,
                go,
                generated,
                aux_fp,
                js_cfg_fp,
                cargo_fp,
                py_fp,
                go_fp,
            })
        } else {
            None
        };
        scan.verify(repo)?;
        Ok(Self {
            state,
            full,
            scan,
            removed,
            work,
            links,
            notes,
            extractor,
        })
    }

    pub(super) fn unchanged(&self) -> bool {
        !self.full
            && self.links.is_none()
            && self.removed.is_empty()
            && self.work.is_empty()
            && self.notes.is_empty()
    }

    pub(super) fn current(self, conn: &Connection) -> Result<(SyncReport, Scan)> {
        let mut report = SyncReport::default();
        report.read_totals(conn)?;
        Ok((report, self.scan))
    }

    pub(super) fn apply(
        mut self,
        repo: &Repo,
        tx: &Transaction<'_>,
        verify: &mut BTreeSet<String>,
    ) -> Result<(SyncReport, Scan, Vec<String>)> {
        if self.state != State::load(tx)? {
            bail!("index changed during preparation; retry sync");
        }
        self.scan.verify(repo)?;
        if self.full {
            tx.execute("DELETE FROM files", [])?;
        }
        if let Some(js) = self.links.as_mut().and_then(|links| links.js.take()) {
            js.apply(tx)?;
        }
        let Self {
            scan,
            removed,
            work,
            links,
            notes,
            extractor,
            ..
        } = self;
        let mut report = SyncReport::default();
        let mut changed_paths = removed.clone();
        if !self.full {
            for path in &removed {
                tx.execute("DELETE FROM files WHERE path = ?1", [path])?;
            }
        }
        for w in &work {
            match w {
                Work::Touch { rel, stamp } => {
                    tx.execute(
                        "UPDATE files SET mtime_ns = ?2, size = ?3 WHERE path = ?1",
                        params![rel, stamp.mtime_ns, stamp.size],
                    )?;
                }
                Work::TrackNonCode { rel, stamp } => {
                    write_non_code_file(tx, rel, *stamp)?;
                    if self
                        .state
                        .files
                        .get(rel)
                        .is_none_or(|old| old.stamp != *stamp)
                    {
                        changed_paths.push(rel.clone());
                    }
                }
                Work::Extract {
                    rel,
                    lang,
                    stamp,
                    hash,
                    content_changed,
                    x,
                } => {
                    write_file(tx, rel, *lang, *stamp, hash, extractor, x)?;
                    if *content_changed {
                        changed_paths.push(rel.clone());
                    }
                    report.extracted += 1;
                }
            }
        }
        report.removed += removed.len();

        if let Some(links) = links {
            if let Some(refresh) = links.rust {
                let metadata = match refresh {
                    RustLink::Cached => None,
                    RustLink::Refresh(result) => Some(result),
                };
                link_rust(repo, tx, &scan.manifests, metadata, &links.cargo_fp)?;
            }
            if links.python {
                link_python(tx, &scan.manifests, &links.py_fp)?;
            }
            if let Some(modules) = links.go {
                link_go(tx, modules, &links.go_fp)?;
            }
            if let Some(previous) = links.previous {
                let current = LinkedImport::load(tx)?;
                verify.extend(
                    previous
                        .symmetric_difference(&current)
                        .map(|link| link.caller.clone()),
                );
            }
            update_file_metadata(tx, &scan.manifests, &links.generated)?;
            set_meta(tx, "aux_fingerprint", &links.aux_fp)?;
            set_meta(tx, "js_config_fingerprint", &links.js_cfg_fp)?;
            if self.state.dirty {
                delete_meta(tx, "sync_dirty")?;
            }
        }
        for (key, note) in notes {
            match note {
                Some(value) => set_meta(tx, key, &value)?,
                None => delete_meta(tx, key)?,
            }
        }
        report.read_totals(tx)?;
        changed_paths.sort();
        changed_paths.dedup();
        Ok((report, scan, changed_paths))
    }
}

impl SyncReport {
    fn read_totals(&mut self, conn: &Connection) -> Result<()> {
        self.notes.extend(index_notes(conn)?);
        self.files = conn
            .query_row(
                "SELECT count(*) FROM files WHERE lang IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0),
            )?
            .try_into()?;
        self.tracked_files = conn
            .query_row("SELECT count(*) FROM files", [], |r| r.get::<_, i64>(0))?
            .try_into()?;
        self.unparsed = conn
            .query_row(
                "SELECT count(*) FROM files WHERE lang IS NOT NULL AND parsed = 0",
                [],
                |r| r.get::<_, i64>(0),
            )?
            .try_into()?;
        Ok(())
    }
}

fn tsconfig_note(repo: &Repo, ex: &Extractors, scan: &Scan) -> Option<String> {
    let failures: BTreeSet<String> = scan
        .ts_configs
        .iter()
        .flat_map(|c| {
            match ex
                .resolvers
                .of(ImportKind::Static)
                .resolve_tsconfig(repo.root.join(&c.rel))
            {
                Ok(tsconfig) => tsconfig
                    .diagnostics()
                    .iter()
                    .map(|d| {
                        let at = d.path.strip_prefix(&repo.root).unwrap_or(&d.path);
                        format!("{}: {}", at.display(), d.error)
                    })
                    .collect(),
                Err(e) => vec![format!("{}: {e}", c.rel)],
            }
        })
        .collect();
    (!failures.is_empty()).then(|| {
        format!(
            "tsconfig files the resolver could not load: {}",
            failures.into_iter().collect::<Vec<_>>().join("; ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::Prepared;
    use crate::{inventory::sync, lang::Extractors, repo::Repo, store::Store};
    use anyhow::{Result, bail};
    use std::collections::BTreeSet;

    #[test]
    fn inventory_rejects_changed_private_policy_during_publication() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let policy = crate::repo::init(root, true)?;
        std::fs::write(root.join("entry.ts"), "export const original = 1;")?;
        let repo = Repo::require(root)?;
        let mut store = Store::open(&repo.db_path)?;
        let ex = Extractors::new()?;
        let mut paths = BTreeSet::new();
        let plan = Prepared::new(&repo, store.conn(), &ex, false)?;
        std::fs::write(&policy, "exclude = ['entry.ts']\n")?;
        match store.write(|tx| plan.apply(&repo, tx, &mut paths)) {
            Err(e) if e.to_string().contains("changed during") => {}
            _ => bail!("published with superseded private policy"),
        }
        let (report, _) = sync(&Repo::require(root)?, &mut store, &ex)?;
        assert_eq!(report.files, 0);
        Ok(())
    }

    #[test]
    fn inventory_reopens_after_writer_exit_before_commit() -> Result<()> {
        const CHILD: &str = "CODEMAP_TEST_EXIT_BEFORE_COMMIT";
        if let Some(parent) = std::env::var_os(CHILD) {
            let root = std::path::PathBuf::from(parent).join("new-fixture");
            std::fs::create_dir(&root)?;
            std::fs::write(root.join(".codemap.toml"), "exclude = []")?;
            let source = root.join("entry.ts");
            std::fs::write(&source, "export const original = 1;")?;
            let repo = Repo::require(&root)?;
            let ex = Extractors::new()?;
            let mut store = Store::open(&repo.db_path)?;
            sync(&repo, &mut store, &ex)?;
            std::fs::write(source, "export const replacement = 2;")?;
            let mut paths = BTreeSet::new();
            let plan = Prepared::new(&repo, store.conn(), &ex, true)?;
            return store.write(|tx| {
                plan.apply(&repo, tx, &mut paths)?;
                assert_eq!(
                    tx.query_row("SELECT name FROM symbols", [], |r| r.get::<_, String>(0))?,
                    "replacement"
                );
                std::process::exit(73)
            });
        }
        let temp = tempfile::tempdir()?;
        let child = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "inventory::sync::tests::inventory_reopens_after_writer_exit_before_commit",
            ])
            .env(CHILD, temp.path())
            .output()?;
        assert_eq!(child.status.code(), Some(73), "{child:?}");
        let repo = Repo::require(&temp.path().join("new-fixture"))?;
        let mut store = Store::open(&repo.db_path)?;
        let snapshot = Store::open_snapshot(&repo.db_path)?;
        assert_eq!(
            snapshot
                .conn()
                .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?,
            "ok"
        );
        let name = |view: &Store| -> Result<String> {
            Ok(view
                .conn()
                .query_row("SELECT name FROM symbols", [], |r| r.get(0))?)
        };
        assert_eq!(name(&snapshot)?, "original");
        sync(&repo, &mut store, &Extractors::new()?)?;
        assert_eq!(name(&store)?, "replacement");
        assert_eq!(name(&snapshot)?, "original");
        Ok(())
    }

    #[test]
    fn inventory_rechecks_prepared_files_after_obtaining_the_writer() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        std::fs::write(root.join(".codemap.toml"), "exclude = []")?;
        let path = root.join("entry.ts");
        std::fs::write(&path, "export const original = 1;")?;
        let repo = Repo::require(root)?;
        let mut store = Store::open(&repo.db_path)?;
        let ex = Extractors::new()?;
        sync(&repo, &mut store, &ex)?;
        for full in [false, true] {
            std::fs::write(&path, "export const middle = 2;")?;
            let mut paths = BTreeSet::new();
            let snapshot = Store::open_snapshot(&repo.db_path)?;
            let mut blocker = Store::open(&repo.db_path)?;
            let plan = blocker.write(|_| {
                let plan = Prepared::new(&repo, snapshot.conn(), &ex, full)?;
                let mtime = std::fs::metadata(&path)?.modified()?;
                std::fs::write(&path, "export const latest = 3;")?;
                std::fs::File::options()
                    .write(true)
                    .open(&path)?
                    .set_modified(mtime)?;
                Ok(plan)
            })?;
            match store.write(|tx| plan.apply(&repo, tx, &mut paths)) {
                Err(e) if e.to_string().contains("changed during") => {}
                _ => bail!("published stale file contents after waiting for the writer"),
            }
            let read = Store::open_snapshot(&repo.db_path)?;
            assert_eq!(
                read.conn()
                    .query_row("SELECT name FROM symbols", [], |r| r.get::<_, String>(0))?,
                "original"
            );
        }
        sync(&repo, &mut store, &ex)?;
        assert_eq!(
            store
                .conn()
                .query_row("SELECT name FROM symbols", [], |r| r.get::<_, String>(0))?,
            "latest"
        );
        Ok(())
    }

    #[test]
    fn prepared_changes_reject_stale_rows_and_recover_on_retry() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        std::fs::write(root.join(".codemap.toml"), "exclude = []")?;
        std::fs::write(root.join("entry.ts"), "import './provider';")?;
        let repo = Repo::require(root)?;
        let mut store = Store::open(&repo.db_path)?;
        let ex = Extractors::new()?;
        sync(&repo, &mut store, &ex)?;
        std::fs::write(root.join("provider.ts"), "export const value = 1;")?;
        let mut paths = BTreeSet::new();
        let plan = Prepared::new(&repo, store.conn(), &ex, false)?;
        store.write(|tx| {
            tx.execute(
                "UPDATE imports SET specifier='./other' WHERE specifier='./provider'",
                [],
            )?;
            Ok(())
        })?;
        match store.write(|tx| plan.apply(&repo, tx, &mut paths)) {
            Err(e) if e.to_string().contains("imports changed during preparation") => {}
            _ => bail!("applied stale import resolution"),
        }
        let plan = Prepared::new(&repo, store.conn(), &ex, false)?;
        store.write(|tx| {
            tx.execute("UPDATE files SET extractor=NULL WHERE path='entry.ts'", [])?;
            Ok(())
        })?;
        match store.write(|tx| plan.apply(&repo, tx, &mut paths)) {
            Err(e) if e.to_string().contains("index changed during preparation") => {}
            _ => bail!("applied stale extraction"),
        }
        let (report, _) = sync(&repo, &mut store, &ex)?;
        assert_eq!(report.extracted, 2);
        let target: String = store.conn().query_row(
            "SELECT target FROM imports WHERE specifier='./provider'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(target, "provider.ts");
        Ok(())
    }
}
