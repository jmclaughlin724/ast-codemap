//! Project manifests (commands, entry points, workspace members) and git work-tree state.

use std::{collections::BTreeSet, path::Path};

use anyhow::{Context, Result};
use serde::Serialize;

use crate::{
    inventory::{ManifestKind, scan},
    repo::Repo,
    resolve::rust::CrateRoot,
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

fn lockfile_runner(root: &Path, manifest: &str, locks: &[(&str, &str)]) -> Option<String> {
    let mut dir = manifest.rsplit_once('/').map_or("", |(d, _)| d);
    loop {
        for (file, runner) in locks {
            let p = if dir.is_empty() {
                root.join(file)
            } else {
                root.join(dir).join(file)
            };
            if p.is_file() {
                return Some((*runner).to_string());
            }
        }
        if dir.is_empty() {
            return None;
        }
        dir = dir.rsplit_once('/').map_or("", |(p, _)| p);
    }
}

fn npm(root: &Path, rel: &str) -> Result<ManifestInfo> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root.join(rel))?)
        .with_context(|| format!("parsing {rel}"))?;
    let name = v.get("name").and_then(|n| n.as_str()).map(str::to_string);
    let runner = v
        .get("packageManager")
        .and_then(|p| p.as_str())
        .map(|p| p.split('@').next().unwrap_or(p).to_string())
        .or_else(|| {
            lockfile_runner(
                root,
                rel,
                &[
                    ("pnpm-lock.yaml", "pnpm"),
                    ("yarn.lock", "yarn"),
                    ("bun.lock", "bun"),
                    ("bun.lockb", "bun"),
                    ("package-lock.json", "npm"),
                    ("npm-shrinkwrap.json", "npm"),
                ],
            )
        });
    let scripts = v
        .get("scripts")
        .and_then(|s| s.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, c)| {
                    Some(Script {
                        name: k.clone(),
                        command: c.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut entry_points = Vec::new();
    match v.get("bin") {
        Some(serde_json::Value::String(s)) => entry_points.push(format!("bin: {s}")),
        Some(serde_json::Value::Object(m)) => entry_points.extend(
            m.iter()
                .filter_map(|(k, p)| Some(format!("bin {k}: {}", p.as_str()?))),
        ),
        _ => {}
    }
    if let Some(m) = v.get("main").and_then(|m| m.as_str()) {
        entry_points.push(format!("main: {m}"));
    }
    match v.get("exports") {
        Some(serde_json::Value::String(s)) => entry_points.push(format!("exports: {s}")),
        Some(serde_json::Value::Object(m)) => {
            entry_points.extend(m.keys().map(|k| format!("exports {k}")))
        }
        _ => {}
    }
    let members = match v.get("workspaces") {
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .filter_map(|m| m.as_str().map(str::to_string))
            .collect(),
        Some(serde_json::Value::Object(o)) => o
            .get("packages")
            .and_then(|p| p.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|m| m.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    Ok(ManifestInfo {
        path: rel.to_string(),
        ecosystem: "npm".into(),
        name,
        runner,
        scripts,
        entry_points,
        members,
    })
}

fn cargo(root: &Path, rel: &str, targets: &[&CrateRoot]) -> Result<ManifestInfo> {
    let v: toml::Table = toml::from_str(&std::fs::read_to_string(root.join(rel))?)
        .with_context(|| format!("parsing {rel}"))?;
    let name = v
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .map(str::to_string);
    let entry_points = targets
        .iter()
        .map(|c| {
            format!(
                "{} {} ({})",
                if c.lib { "lib" } else { "target" },
                c.name,
                c.root
            )
        })
        .collect();
    let members = v
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(|m| m.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|m| m.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Ok(ManifestInfo {
        path: rel.to_string(),
        ecosystem: "cargo".into(),
        name,
        runner: Some("cargo".into()),
        scripts: Vec::new(),
        entry_points,
        members,
    })
}

fn python(root: &Path, rel: &str) -> Result<ManifestInfo> {
    let v: toml::Table = toml::from_str(&std::fs::read_to_string(root.join(rel))?)
        .with_context(|| format!("parsing {rel}"))?;
    let project = v.get("project");
    let name = project
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .map(str::to_string);
    let entry_points = project
        .and_then(|p| p.get("scripts"))
        .and_then(|s| s.as_table())
        .map(|t| {
            t.iter()
                .filter_map(|(k, e)| Some(format!("{k} = {}", e.as_str()?)))
                .collect()
        })
        .unwrap_or_default();
    let runner = lockfile_runner(
        root,
        rel,
        &[
            ("uv.lock", "uv"),
            ("poetry.lock", "poetry"),
            ("pdm.lock", "pdm"),
        ],
    );
    Ok(ManifestInfo {
        path: rel.to_string(),
        ecosystem: "python".into(),
        name,
        runner,
        scripts: Vec::new(),
        entry_points,
        members: Vec::new(),
    })
}

fn go(root: &Path, rel: &str) -> Result<ManifestInfo> {
    let text = std::fs::read_to_string(root.join(rel))?;
    let name = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("module "))
        .map(|m| m.trim().to_string());
    Ok(ManifestInfo {
        path: rel.to_string(),
        ecosystem: "go".into(),
        name,
        runner: Some("go".into()),
        scripts: Vec::new(),
        entry_points: Vec::new(),
        members: Vec::new(),
    })
}

pub fn manifests(repo: &Repo, store: &Store) -> Result<Vec<ManifestInfo>> {
    let crates: Vec<CrateRoot> = match store.meta("rust_crates")? {
        Some(json) => serde_json::from_str(&json)?,
        None => Vec::new(),
    };
    let mut found = scan(repo)?.manifests;
    found.sort_by(|a, b| {
        (a.rel.matches('/').count(), &a.rel).cmp(&(b.rel.matches('/').count(), &b.rel))
    });
    // Each crate root belongs to its nearest Cargo.toml.
    let cargo_dirs: BTreeSet<&str> = found
        .iter()
        .filter(|m| m.kind == ManifestKind::Cargo)
        .map(|m| m.rel.rsplit_once('/').map_or("", |(d, _)| d))
        .collect();
    let owner = |path: &str| -> Option<String> {
        let mut dir = path.rsplit_once('/').map_or("", |(d, _)| d);
        loop {
            if cargo_dirs.contains(dir) {
                return Some(if dir.is_empty() {
                    "Cargo.toml".to_string()
                } else {
                    format!("{dir}/Cargo.toml")
                });
            }
            if dir.is_empty() {
                return None;
            }
            dir = dir.rsplit_once('/').map_or("", |(p, _)| p);
        }
    };
    found
        .iter()
        .map(|m| match m.kind {
            ManifestKind::Npm => npm(&repo.root, &m.rel),
            ManifestKind::Cargo => {
                let targets: Vec<&CrateRoot> = crates
                    .iter()
                    .filter(|c| owner(&c.root).as_deref() == Some(m.rel.as_str()))
                    .collect();
                cargo(&repo.root, &m.rel, &targets)
            }
            ManifestKind::Python => python(&repo.root, &m.rel),
            ManifestKind::Go => go(&repo.root, &m.rel),
        })
        .collect()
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
