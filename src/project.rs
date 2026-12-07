//! Project manifests (commands, entry points, workspace members) and git work-tree state.

use std::{collections::BTreeSet, path::Path};

use anyhow::{Context, Result};
use cargo_metadata::Metadata;
use pyproject_toml::PyProjectToml;
use serde::Serialize;

use crate::{
    generated::package_json::{
        JsonSchemaForNpmPackageJsonFiles as PackageJson,
        JsonSchemaForNpmPackageJsonFilesBin as Bin,
        JsonSchemaForNpmPackageJsonFilesWorkspaces as Workspaces,
    },
    inventory::{Manifest, ManifestKind, cached_workspaces, scan},
    repo::{Lang, Repo, rel_string},
    resolve::go,
    store::Store,
};

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Script {
    pub name: String,
    pub command: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ManifestInfo {
    pub path: String,
    /// `npm`, `cargo`, `python`, or `go`.
    pub ecosystem: String,
    pub name: Option<String>,
    /// Package manager or runner named by the manifest or a lockfile (`pnpm`, `uv`, ...).
    pub runner: Option<String>,
    pub scripts: Vec<Script>,
    pub entry_points: Vec<String>,
    pub members: Vec<String>,
    /// Why the manifest could not be read; the fields above are then empty.
    pub error: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct GitState {
    /// Current branch, or `None` when HEAD is detached or unborn.
    pub branch: Option<String>,
    /// Abbreviated HEAD commit.
    pub head: Option<String>,
    /// Files with staged, unstaged, or untracked changes.
    pub changed_files: Vec<String>,
}

/// A lockfile name and the tool that writes it.
struct Lockfile {
    file: &'static str,
    runner: &'static str,
}

const NPM_LOCKFILES: [Lockfile; 6] = [
    Lockfile {
        file: "pnpm-lock.yaml",
        runner: "pnpm",
    },
    Lockfile {
        file: "yarn.lock",
        runner: "yarn",
    },
    Lockfile {
        file: "bun.lock",
        runner: "bun",
    },
    Lockfile {
        file: "bun.lockb",
        runner: "bun",
    },
    Lockfile {
        file: "package-lock.json",
        runner: "npm",
    },
    Lockfile {
        file: "npm-shrinkwrap.json",
        runner: "npm",
    },
];

const PYTHON_LOCKFILES: [Lockfile; 3] = [
    Lockfile {
        file: "uv.lock",
        runner: "uv",
    },
    Lockfile {
        file: "poetry.lock",
        runner: "poetry",
    },
    Lockfile {
        file: "pdm.lock",
        runner: "pdm",
    },
];

/// The runner of the nearest lockfile in the manifest's directory or above it.
fn lockfile_runner(root: &Path, manifest: &str, locks: &[Lockfile]) -> Option<String> {
    let mut dir = manifest.rsplit_once('/').map_or("", |(d, _)| d);
    loop {
        if let Some(l) = locks.iter().find(|l| root.join(dir).join(l.file).is_file()) {
            return Some(l.runner.to_string());
        }
        if dir.is_empty() {
            return None;
        }
        dir = dir.rsplit_once('/').map_or("", |(p, _)| p);
    }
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

/// package.json through the types generated from SchemaStore's package.json schema.
fn npm(root: &Path, rel: &str) -> Result<ManifestInfo> {
    let v: PackageJson = serde_json::from_str(&std::fs::read_to_string(root.join(rel))?)
        .with_context(|| format!("parsing {rel}"))?;
    let mut info = manifest(rel, ManifestKind::Npm);
    info.name = v.name.map(String::from);
    info.runner = v
        .package_manager
        .map(|p| {
            p.to_string()
                .split('@')
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .or_else(|| lockfile_runner(root, rel, &NPM_LOCKFILES));
    if let Some(scripts) = &v.scripts
        && let serde_json::Value::Object(m) = serde_json::to_value(scripts)?
    {
        info.scripts = m
            .into_iter()
            .filter_map(|(name, c)| {
                Some(Script {
                    name,
                    command: c.as_str()?.to_string(),
                })
            })
            .collect();
    }
    match v.bin {
        Some(Bin::String(s)) => info.entry_points.push(format!("bin: {s}")),
        Some(Bin::Object(m)) => info
            .entry_points
            .extend(m.into_iter().map(|(k, p)| format!("bin {k}: {p}"))),
        None => {}
    }
    if let Some(m) = v.main {
        info.entry_points.push(format!("main: {m}"));
    }
    match v.exports.as_ref().map(serde_json::to_value).transpose()? {
        Some(serde_json::Value::String(s)) => info.entry_points.push(format!("exports: {s}")),
        Some(serde_json::Value::Object(m)) => info
            .entry_points
            .extend(m.keys().map(|k| format!("exports {k}"))),
        _ => {}
    }
    info.members = match v.workspaces {
        Some(Workspaces::Array(a)) => a,
        Some(Workspaces::Object { packages, .. }) => packages,
        None => Vec::new(),
    };
    Ok(info)
}

/// Cargo.toml through `cargo metadata`'s own types (the cached workspaces).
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

/// pyproject.toml `[project]` (PEP 621) plus Poetry, uv workspace, Poe, and Hatch tables.
fn python(root: &Path, rel: &str) -> Result<ManifestInfo> {
    let raw = std::fs::read_to_string(root.join(rel))?;
    let v = PyProjectToml::new(&raw).with_context(|| format!("parsing {rel}"))?;
    let table: toml::Table = toml::from_str(&raw).with_context(|| format!("parsing {rel}"))?;
    let mut info = manifest(rel, ManifestKind::Python);
    if let Some(project) = v.project {
        info.name = Some(project.name);
        info.entry_points = project
            .scripts
            .into_iter()
            .flatten()
            .map(|(k, e)| format!("{k} = {e}"))
            .collect();
    }
    if let Some(tool) = table.get("tool").and_then(toml::Value::as_table) {
        if let Some(poetry) = tool.get("poetry").and_then(toml::Value::as_table) {
            if info.name.is_none()
                && let Some(n) = poetry.get("name").and_then(toml::Value::as_str)
            {
                info.name = Some(n.to_string());
            }
            if let Some(scripts) = poetry.get("scripts").and_then(toml::Value::as_table) {
                for (k, val) in scripts {
                    if let Some(s) = val.as_str() {
                        let entry = format!("{k} = {s}");
                        if !info.entry_points.contains(&entry) {
                            info.entry_points.push(entry);
                        }
                    }
                }
            }
        }
        if let Some(uv_ws) = tool
            .get("uv")
            .and_then(toml::Value::as_table)
            .and_then(|u| u.get("workspace"))
            .and_then(toml::Value::as_table)
            .and_then(|w| w.get("members"))
            .and_then(toml::Value::as_array)
        {
            info.members.extend(
                uv_ws
                    .iter()
                    .filter_map(toml::Value::as_str)
                    .map(str::to_string),
            );
        }
        if let Some(poe) = tool
            .get("poe")
            .and_then(toml::Value::as_table)
            .and_then(|p| p.get("tasks"))
            .and_then(toml::Value::as_table)
        {
            for (k, val) in poe {
                let cmd = val.as_str().map(str::to_string).or_else(|| {
                    val.as_table()
                        .and_then(|t| t.get("cmd").or_else(|| t.get("shell")))
                        .and_then(toml::Value::as_str)
                        .map(str::to_string)
                });
                if let Some(command) = cmd {
                    info.scripts.push(Script {
                        name: k.clone(),
                        command,
                    });
                }
            }
        }
        if let Some(hatch) = tool
            .get("hatch")
            .and_then(toml::Value::as_table)
            .and_then(|h| h.get("envs"))
            .and_then(toml::Value::as_table)
            .and_then(|e| e.get("default"))
            .and_then(toml::Value::as_table)
            .and_then(|d| d.get("scripts"))
            .and_then(toml::Value::as_table)
        {
            for (k, val) in hatch {
                if let Some(s) = val.as_str() {
                    info.scripts.push(Script {
                        name: k.clone(),
                        command: s.to_string(),
                    });
                }
            }
        }
    }
    info.runner = lockfile_runner(root, rel, &PYTHON_LOCKFILES);
    Ok(info)
}

fn golang(root: &Path, rel: &str, go_files: &[String]) -> Result<ManifestInfo> {
    let text = std::fs::read_to_string(root.join(rel))?;
    let mut info = manifest(rel, ManifestKind::Go);
    info.runner = Some("go".into());
    let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
    if rel.ends_with("go.work") {
        let parsed = go::parse_go_work(dir, &text);
        info.members = parsed.uses;
    } else {
        let parsed = go::parse_go_mod(dir, &text);
        info.name = parsed.module;
        info.entry_points = go::main_packages(root, go_files, dir)
            .into_iter()
            .map(|d| format!("main: {d}"))
            .collect();
    }
    Ok(info)
}

pub fn manifests(repo: &Repo, store: &Store) -> Result<Vec<ManifestInfo>> {
    let found = scan(repo)?.manifests;
    manifests_from_scan(repo, store, &found)
}

pub fn manifests_from_scan(
    repo: &Repo,
    store: &Store,
    scanned: &[Manifest],
) -> Result<Vec<ManifestInfo>> {
    let workspaces = cached_workspaces(store.conn())?;
    let has_go = scanned.iter().any(|m| m.kind == ManifestKind::Go);
    let go_files: Vec<String> = if has_go {
        store
            .conn()
            .prepare("SELECT path FROM files WHERE lang = ?1 ORDER BY path")?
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
                ManifestKind::Go => golang(&repo.root, &m.rel, &go_files),
            }
            .unwrap_or_else(|e| ManifestInfo {
                error: Some(format!("{e:#}")),
                ..manifest(&m.rel, m.kind)
            })
        })
        .collect())
}

/// Work-tree relative indexed source files that serve as repository entry points (Cargo bin/lib
/// roots, package.json main/bin/exports targets, Go `package main` files).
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
    let go_files: Vec<String> = indexed
        .iter()
        .filter(|p| p.ends_with(".go"))
        .cloned()
        .collect();
    if !go_files.is_empty() {
        for dir in go::main_packages(&repo.root, &go_files, "") {
            for f in &go_files {
                let fdir = f.rsplit_once('/').map_or(".", |(d, _)| d);
                if fdir == dir && !crate::repo::is_test_path(f) {
                    out.insert(f.clone());
                }
            }
        }
    }
    // Check package.json main / bin / exports targets.
    let mut pkg_stmt = store
        .conn()
        .prepare("SELECT DISTINCT package FROM files WHERE package LIKE '%package.json'")?;
    let pkg_paths: Vec<String> = pkg_stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for rel in pkg_paths {
        let Ok(text) = std::fs::read_to_string(repo.root.join(&rel)) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<PackageJson>(&text) else {
            continue;
        };
        let base_dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let mut raw_paths = Vec::new();
        if let Some(m) = v.main {
            raw_paths.push(m);
        }
        match v.bin {
            Some(Bin::String(s)) => raw_paths.push(s),
            Some(Bin::Object(m)) => raw_paths.extend(m.into_values()),
            None => {}
        }
        if let Ok(Some(val)) = v.exports.as_ref().map(serde_json::to_value).transpose() {
            collect_export_strings(&val, &mut raw_paths);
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

fn collect_export_strings(v: &serde_json::Value, out: &mut Vec<String>) {
    match v {
        serde_json::Value::String(s) => out.push(s.clone()),
        serde_json::Value::Object(m) => {
            for val in m.values() {
                collect_export_strings(val, out);
            }
        }
        serde_json::Value::Array(a) => {
            for val in a {
                collect_export_strings(val, out);
            }
        }
        _ => {}
    }
}

pub fn git_state(repo: &Repo) -> Result<GitState> {
    let git = repo.open_git()?;
    let branch = git.head_name()?.map(|n| n.shorten().to_string());
    let head = git.head_id().ok().map(|id| id.shorten_or_id().to_string());
    Ok(GitState {
        branch,
        head,
        changed_files: working_changes(&git)?,
    })
}

/// Staged, unstaged, and untracked files (`git status`), work-tree relative.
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

/// Files changed between the merge base of `base` and HEAD, and HEAD (`git diff base...HEAD`).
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
