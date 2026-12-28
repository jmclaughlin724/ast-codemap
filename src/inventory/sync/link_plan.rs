use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
};

use anyhow::Result;
use rusqlite::Transaction;

use super::{LinkInputs, State, Work};
use crate::{
    facts::ImportKind,
    inventory::{
        discovery::{Manifest, ManifestKind, Scan, generated_paths},
        linking::{JsRelink, LinkedImport, link_go, link_python, link_rust},
        persistence::update_file_metadata,
        workspace::{cargo_metadata, go_modules},
    },
    lang::Extractors,
    repo::{Lang, Repo},
    resolve::{go, rust},
    store::{delete_meta, set_meta},
};

fn fingerprint<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let mut h = blake3::Hasher::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update(b"\n");
    }
    h.finalize().to_hex().to_string()
}

pub(super) fn tsconfig_note(repo: &Repo, ex: &Extractors, scan: &Scan) -> Option<String> {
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

pub(super) enum RustLink {
    Cached,
    Refresh(rust::WorkspacesResult),
}

pub(super) struct Fingerprints {
    aux_fp: String,
    js_cfg_fp: String,
    cargo_fp: String,
    py_fp: String,
    go_fp: String,
    pub(super) js_cfg_changed: bool,
    cargo_changed: bool,
    go_changed: bool,
    python_changed: bool,
    pub(super) aux_changed: bool,
}

impl Fingerprints {
    pub(super) fn compute(scan: &Scan, state: &State, full: bool) -> Self {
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
        Self {
            aux_fp,
            js_cfg_fp,
            cargo_fp,
            py_fp,
            go_fp,
            js_cfg_changed,
            cargo_changed,
            go_changed,
            python_changed,
            aux_changed,
        }
    }

    pub(super) fn plan_links(
        self,
        inputs: &LinkInputs<'_>,
        removed: &[String],
        work: &mut Vec<Work>,
    ) -> Result<Links> {
        let mut touched_langs: HashSet<_> = removed
            .iter()
            .filter_map(|p| Lang::from_path(Path::new(p)))
            .collect();
        for item in work.iter() {
            if let Work::Extract { lang, .. } = item {
                touched_langs.insert(*lang);
            }
        }
        let membership = inputs.added_any || !removed.is_empty();
        let needs_link = |lang| {
            inputs.sync_dirty
                || touched_langs.contains(&lang)
                || (membership && inputs.scan.candidates.iter().any(|c| c.lang == Some(lang)))
        };
        let js = if !inputs.full
            && !inputs.state.files.is_empty()
            && (self.js_cfg_changed || inputs.sync_dirty || membership)
        {
            let replaced = removed
                .iter()
                .chain(work.iter().filter_map(|w| match w {
                    Work::Extract { rel, .. } => Some(rel),
                    _ => None,
                }))
                .cloned()
                .collect();
            let js = JsRelink::prepare(
                inputs.repo,
                inputs.conn,
                &inputs.ex.resolvers,
                inputs.js_workspaces,
                replaced,
            )?;
            if !js.reextract.is_empty() {
                let refresh: Vec<_> = inputs
                    .scan
                    .candidates
                    .iter()
                    .filter(|c| js.reextract.contains(&c.rel))
                    .collect();
                work.retain(
                    |w| !matches!(w, Work::Touch { rel, .. } if js.reextract.contains(rel)),
                );
                work.extend(inputs.state.extract(
                    inputs.repo,
                    inputs.ex,
                    &refresh,
                    inputs.js_workspaces,
                    inputs.extractor,
                    true,
                )?);
            }
            Some(js)
        } else {
            None
        };
        let rust = (needs_link(Lang::Rust) || self.cargo_changed).then(|| {
            if self.cargo_changed || inputs.sync_dirty {
                RustLink::Refresh(cargo_metadata(inputs.repo, &inputs.scan.manifests))
            } else {
                RustLink::Cached
            }
        });
        let go = (needs_link(Lang::Go) || self.go_changed)
            .then(|| go_modules(inputs.repo, &inputs.scan.manifests));
        let python =
            inputs.sync_dirty || touched_langs.contains(&Lang::Python) || self.python_changed;
        let previous = (!inputs.state.files.is_empty()
            && (membership || self.aux_changed || inputs.sync_dirty))
            .then(|| LinkedImport::load(inputs.conn))
            .transpose()?;
        let generated = generated_paths(
            inputs.repo,
            inputs.scan.candidates.iter().map(|c| c.rel.as_str()),
        )?
        .into_iter()
        .map(str::to_owned)
        .collect();
        Ok(Links {
            previous,
            js,
            rust,
            python,
            go,
            generated,
            aux_fp: self.aux_fp,
            js_cfg_fp: self.js_cfg_fp,
            cargo_fp: self.cargo_fp,
            py_fp: self.py_fp,
            go_fp: self.go_fp,
        })
    }
}

pub(super) struct Links {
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

impl Links {
    pub(super) fn apply_js(&mut self, tx: &Transaction<'_>) -> Result<()> {
        if let Some(js) = self.js.take() {
            js.apply(tx)?;
        }
        Ok(())
    }

    pub(super) fn apply_remaining(
        self,
        repo: &Repo,
        tx: &Transaction<'_>,
        manifests: &[Manifest],
        dirty: bool,
        verify: &mut BTreeSet<String>,
    ) -> Result<()> {
        if let Some(refresh) = self.rust {
            let metadata = match refresh {
                RustLink::Cached => None,
                RustLink::Refresh(result) => Some(result),
            };
            link_rust(repo, tx, manifests, metadata, &self.cargo_fp)?;
        }
        if self.python {
            link_python(tx, manifests, &self.py_fp)?;
        }
        if let Some(modules) = self.go {
            link_go(tx, modules, &self.go_fp)?;
        }
        if let Some(previous) = self.previous {
            let current = LinkedImport::load(tx)?;
            verify.extend(
                previous
                    .symmetric_difference(&current)
                    .map(|link| link.caller.clone()),
            );
        }
        update_file_metadata(tx, manifests, &self.generated)?;
        set_meta(tx, "aux_fingerprint", &self.aux_fp)?;
        set_meta(tx, "js_config_fingerprint", &self.js_cfg_fp)?;
        if dirty {
            delete_meta(tx, "sync_dirty")?;
        }
        Ok(())
    }
}
