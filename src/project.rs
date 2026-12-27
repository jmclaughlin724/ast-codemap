use std::{collections::BTreeSet, path::Path};

use anyhow::{Context, Result};
use cargo_metadata::Metadata;
use deno_package_json::PackageJsonBins;
use nodejs_package_json::{ImportExportField, PackageJson, WorkspacesField};
use pyproject_toml::PyProjectToml;
use serde::{Deserialize, Serialize};

use crate::{
    inventory::{
        discovery::{Manifest, ManifestKind},
        workspace::{cached_workspaces, manifests_from_db},
    },
    repo::{Lang, Repo, rel_string},
    resolve::go,
    store::Store,
};

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct Script {
    pub name: String,
    pub command: String,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct ManifestInfo {
    pub path: String,
    #[schemars(description = "`npm`, `cargo`, `python`, or `go`.")]
    pub ecosystem: String,
    pub name: Option<String>,
    #[schemars(
        description = "Package manager or runner declared by the manifest (`pnpm`, `cargo`, `go`, ...)."
    )]
    pub runner: Option<String>,
    pub scripts: Vec<Script>,
    pub entry_points: Vec<String>,
    pub members: Vec<String>,
    #[schemars(
        description = "Why the manifest could not be read; the fields above are then empty."
    )]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct GitState {
    #[schemars(description = "Current branch, or `None` when HEAD is detached or unborn.")]
    pub branch: Option<String>,
    #[schemars(description = "Abbreviated HEAD commit.")]
    pub head: Option<String>,
    #[schemars(description = "Files with staged, unstaged, or untracked changes.")]
    pub changed_files: Vec<String>,
}

fn manifest(rel: &str, kind: ManifestKind) -> ManifestInfo {
    ManifestInfo {
        path: rel.to_string(),
        ecosystem: kind.to_string(),
        name: None,
        runner: None,
        scripts: Vec::new(),
        entry_points: Vec::new(),
        members: Vec::new(),
        error: None,
    }
}

fn npm(root: &Path, rel: &str) -> Result<ManifestInfo> {
    let abs = root.join(rel);
    let raw = std::fs::read_to_string(&abs)?;
    let v: PackageJson = serde_json::from_str(&raw).with_context(|| format!("parsing {rel}"))?;
    let mut info = manifest(rel, ManifestKind::Npm);
    info.name = v.name;
    info.runner = v
        .package_manager
        .map(|p| p.split('@').next().unwrap_or_default().to_string());
    if let Some(scripts) = v.scripts {
        info.scripts = scripts
            .into_iter()
            .map(|(name, command)| Script { name, command })
            .collect();
    }
    if v.other_fields.contains_key("bin") {
        let bins = deno_package_json::PackageJson::load_from_string(abs.clone(), &raw)
            .map_err(anyhow::Error::from)
            .and_then(|deno_pkg| Ok(deno_pkg.resolve_bins()?));
        let pkg_dir = abs.parent().unwrap_or(root);
        match bins {
            Ok(PackageJsonBins::Directory(d)) => {
                let display = d
                    .strip_prefix(pkg_dir)
                    .ok()
                    .and_then(rel_string)
                    .unwrap_or_else(|| d.display().to_string());
                info.entry_points.push(format!("bin: {display}"));
            }
            Ok(PackageJsonBins::Bins(m)) => {
                for (k, p) in m {
                    let display = p
                        .strip_prefix(pkg_dir)
                        .ok()
                        .and_then(rel_string)
                        .unwrap_or_else(|| p.display().to_string());
                    info.entry_points.push(format!("bin {k}: {display}"));
                }
            }
            Err(e) => info.error = Some(format!("reading the bin field of {rel}: {e:#}")),
        }
    }
    if let Some(m) = v.main {
        info.entry_points.push(format!("main: {}", m.display()));
    }
    match v.exports {
        Some(ImportExportField::String(s)) => info.entry_points.push(format!("exports: {s}")),
        Some(ImportExportField::Map(m)) => info
            .entry_points
            .extend(m.keys().map(|k| format!("exports {k}"))),
        Some(ImportExportField::None | ImportExportField::Array(_)) | None => {}
    }
    info.members = match v.workspaces {
        Some(WorkspacesField::Globs(a)) => a,
        Some(WorkspacesField::Config { packages, .. }) => packages,
        None => Vec::new(),
    };
    Ok(info)
}

fn cargo(root: &Path, rel: &str, workspaces: &[Metadata]) -> ManifestInfo {
    let abs = root.join(rel);
    let mut info = manifest(rel, ManifestKind::Cargo);
    info.runner = Some("cargo".into());
    let relative = |p: &cargo_metadata::camino::Utf8Path| {
        p.as_std_path().strip_prefix(root).ok().and_then(rel_string)
    };
    if let Some(pkg) = workspaces
        .iter()
        .flat_map(|w| &w.packages)
        .find(|p| p.manifest_path.as_std_path() == abs)
    {
        info.name = Some(pkg.name.to_string());
        info.entry_points = pkg
            .targets
            .iter()
            .map(|t| {
                format!(
                    "{} {} ({})",
                    t.kind
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(","),
                    t.name,
                    relative(&t.src_path).unwrap_or_default()
                )
            })
            .collect();
    }
    if let Some(w) = workspaces
        .iter()
        .find(|w| w.workspace_root.join("Cargo.toml").as_std_path() == abs)
    {
        info.members = w
            .workspace_packages()
            .iter()
            .filter_map(|p| relative(p.manifest_path.parent()?))
            .collect();
    }
    info
}

fn python(root: &Path, rel: &str) -> Result<ManifestInfo> {
    let raw = std::fs::read_to_string(root.join(rel))?;
    let v = PyProjectToml::new(&raw).with_context(|| format!("parsing {rel}"))?;
    let mut info = manifest(rel, ManifestKind::Python);
    if let Some(project) = v.project {
        info.name = Some(project.name);
        info.entry_points = project
            .scripts
            .into_iter()
            .flatten()
            .chain(project.gui_scripts.into_iter().flatten())
            .map(|(k, e)| format!("{k} = {e}"))
            .collect();
    }
    Ok(info)
}

fn golang(root: &Path, rel: &str, main_go_files: &[String]) -> Result<ManifestInfo> {
    let mut info = manifest(rel, ManifestKind::Go);
    info.runner = Some("go".into());
    if rel == "go.work" || rel.ends_with("/go.work") {
        let parsed = go::parse_go_work(root, rel).with_context(|| format!("parsing {rel}"))?;
        info.members = parsed.uses;
        return Ok(info);
    }
    let text = std::fs::read_to_string(root.join(rel))?;
    let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
    let parsed = go::parse_go_mod(dir, &text).with_context(|| format!("parsing {rel}"))?;
    info.name = parsed.module;
    info.entry_points = go::main_packages(main_go_files, dir)
        .into_iter()
        .map(|d| format!("main: {d}"))
        .collect();
    Ok(info)
}

pub fn manifests(repo: &Repo, store: &Store) -> Result<Vec<ManifestInfo>> {
    let found = manifests_from_db(store.conn())?;
    manifests_from_scan(repo, store, &found)
}

pub fn manifests_from_scan(
    repo: &Repo,
    store: &Store,
    scanned: &[Manifest],
) -> Result<Vec<ManifestInfo>> {
    let workspaces = cached_workspaces(store.conn())?;
    let has_go = scanned.iter().any(|m| m.kind == ManifestKind::Go);
    let main_go_files: Vec<String> = if has_go {
        store
            .conn()
            .prepare(
                "SELECT path FROM files WHERE lang = ?1 AND has_tests = 0 AND go_main = 1 ORDER BY path",
            )?
            .query_map([Lang::Go], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    } else {
        Vec::new()
    };
    let mut found: Vec<&Manifest> = scanned.iter().collect();
    found.sort_by(|a, b| {
        a.rel
            .matches('/')
            .count()
            .cmp(&b.rel.matches('/').count())
            .then_with(|| a.rel.cmp(&b.rel))
    });
    Ok(found
        .iter()
        .map(|m| {
            match m.kind {
                ManifestKind::Npm => npm(&repo.root, &m.rel),
                ManifestKind::Cargo => Ok(cargo(&repo.root, &m.rel, &workspaces)),
                ManifestKind::Python => python(&repo.root, &m.rel),
                ManifestKind::Go => golang(&repo.root, &m.rel, &main_go_files),
            }
            .unwrap_or_else(|e| ManifestInfo {
                error: Some(format!("{e:#}")),
                ..manifest(&m.rel, m.kind)
            })
        })
        .collect())
}

fn collect_import_export_targets(field: &ImportExportField, out: &mut Vec<String>) {
    match field {
        ImportExportField::None => {}
        ImportExportField::String(s) => out.push(s.clone()),
        ImportExportField::Array(arr) => {
            for item in arr {
                collect_import_export_targets(item, out);
            }
        }
        ImportExportField::Map(map) => {
            for val in map.values() {
                collect_import_export_targets(val, out);
            }
        }
    }
}

pub fn entry_point_files(repo: &Repo, store: &Store) -> Result<Vec<String>> {
    let mut out = BTreeSet::new();
    let indexed: BTreeSet<String> = store
        .conn()
        .prepare("SELECT path FROM files WHERE lang IS NOT NULL AND generated = 0 AND parsed = 1")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for w in cached_workspaces(store.conn())? {
        for p in &w.packages {
            for t in &p.targets {
                if (t.is_bin() || t.is_lib() || t.is_proc_macro())
                    && let Ok(rel) = t.src_path.as_std_path().strip_prefix(&repo.root)
                    && let Some(s) = rel_string(rel)
                    && indexed.contains(&s)
                {
                    out.insert(s);
                }
            }
        }
    }
    let go_main_files: Vec<String> = store
        .conn()
        .prepare(
            "SELECT path FROM files WHERE lang = ?1 AND generated = 0 AND parsed = 1 AND has_tests = 0 AND go_main = 1",
        )?
        .query_map([Lang::Go], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for f in go_main_files {
        out.insert(f);
    }
    let mut pkg_stmt = store.conn().prepare(
        "SELECT path FROM files WHERE path = 'package.json' OR path LIKE '%/package.json' ORDER BY path",
    )?;
    let pkg_paths: Vec<String> = pkg_stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for rel in pkg_paths {
        let abs = repo.root.join(&rel);
        let text = std::fs::read_to_string(&abs).with_context(|| format!("reading {rel}"))?;
        let v: PackageJson =
            serde_json::from_str(&text).with_context(|| format!("parsing {rel}"))?;
        let base_dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let mut raw_paths = Vec::new();
        if let Some(m) = v.main {
            raw_paths.push(m.to_string_lossy().into_owned());
        }
        if v.other_fields.contains_key("bin")
            && let PackageJsonBins::Bins(bins) =
                deno_package_json::PackageJson::load_from_string(abs, &text)
                    .with_context(|| format!("parsing bins in {rel}"))?
                    .resolve_bins()
                    .with_context(|| format!("resolving bins in {rel}"))?
        {
            for p in bins.into_values() {
                if let Ok(r) = p.strip_prefix(&repo.root)
                    && let Some(norm) = rel_string(r)
                    && indexed.contains(&norm)
                {
                    out.insert(norm);
                }
            }
        }
        if let Some(exports) = &v.exports {
            collect_import_export_targets(exports, &mut raw_paths);
        }
        for rp in raw_paths {
            let candidate = if base_dir.is_empty() {
                Path::new(&rp).to_path_buf()
            } else {
                Path::new(base_dir).join(&rp)
            };
            if let Some(norm) = rel_string(&candidate)
                && indexed.contains(&norm)
            {
                out.insert(norm);
            }
        }
    }
    Ok(out.into_iter().collect())
}

pub fn git_state(repo: &Repo) -> Result<GitState> {
    let Some(git) = repo.open_git()? else {
        return Ok(GitState {
            branch: None,
            head: None,
            changed_files: Vec::new(),
        });
    };
    let branch = git.head_name()?.map(|n| n.shorten().to_string());
    let head = git
        .head()?
        .try_peel_to_id()?
        .map(|id| id.shorten_or_id().to_string());
    Ok(GitState {
        branch,
        head,
        changed_files: working_changes(&git)?,
    })
}

pub fn working_changes(git: &gix::Repository) -> Result<Vec<String>> {
    let mut out = BTreeSet::new();
    let iter = git
        .status(gix::progress::Discard)?
        .untracked_files(gix::status::UntrackedFiles::Files)
        .into_iter(Vec::new())?;
    for item in iter {
        out.insert(item?.location().to_string());
    }
    Ok(out.into_iter().collect())
}

pub fn changes_since(git: &gix::Repository, base: &str) -> Result<Vec<String>> {
    let base_id = git
        .rev_parse_single(base)
        .with_context(|| format!("resolving {base:?}"))?
        .detach();
    let head = git.head_id()?.detach();
    let merge_base = git
        .merge_base(base_id, head)
        .with_context(|| format!("finding the merge base of {base} and HEAD"))?
        .with_context(|| format!("{base} and HEAD have no common ancestor"))?
        .detach();
    let old = git.find_commit(merge_base)?.tree()?;
    let new = git.find_commit(head)?.tree()?;
    let mut out = BTreeSet::new();
    old.changes()?
        .options(|o| {
            o.track_path().track_rewrites(None);
        })
        .for_each_to_obtain_tree(&new, |c| {
            if !c.entry_mode().is_tree() {
                out.insert(c.location().to_string());
            }
            Ok(std::ops::ControlFlow::Continue(()))
        })?;
    Ok(out.into_iter().collect())
}

pub struct BaseDiff {
    pub base_commit: gix::ObjectId,
    pub changed: Vec<String>,
    pub deleted: Vec<String>,
}

pub fn diff_from_commit(git: &gix::Repository, root: &Path, base: &str) -> Result<BaseDiff> {
    if base.trim().is_empty() {
        anyhow::bail!("--base requires a non-empty git revision");
    }
    let base_commit = git
        .rev_parse_single(base)
        .with_context(|| format!("resolving base revision {base:?}"))?
        .object()
        .with_context(|| format!("reading base revision {base:?}"))?
        .peel_to_commit()
        .with_context(|| format!("base revision {base:?} is not a commit"))?;
    let head_commit = git
        .head_commit()
        .context("resolving HEAD commit for --base comparison")?;
    let old = base_commit.tree()?;
    let new = head_commit.tree()?;
    let mut touched = BTreeSet::new();
    old.changes()?
        .options(|o| {
            o.track_path().track_rewrites(None);
        })
        .for_each_to_obtain_tree(&new, |c| {
            if !c.entry_mode().is_tree() {
                touched.insert(c.location().to_string());
            }
            Ok(std::ops::ControlFlow::Continue(()))
        })?;
    for rel in working_changes(git)? {
        touched.insert(rel);
    }
    let mut changed = Vec::new();
    let mut deleted = Vec::new();
    for rel in touched {
        let abs = root.join(&rel);
        match std::fs::symlink_metadata(&abs) {
            Ok(meta) if meta.is_file() => changed.push(rel),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => deleted.push(rel),
            Err(e) => return Err(e).with_context(|| format!("checking candidate path {rel}")),
        }
    }
    Ok(BaseDiff {
        base_commit: base_commit.id,
        changed,
        deleted,
    })
}
