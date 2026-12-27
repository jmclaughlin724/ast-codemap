use super::discovery::{ConfigFile, Manifest, ManifestKind};
use crate::{
    lang::js,
    repo::Repo,
    resolve::{go, rust},
    store::get_meta,
};
use anyhow::Result;
use rusqlite::Connection;
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};

#[derive(Default)]
pub(super) struct NpmPackages {
    pub(super) workspaces: HashMap<String, js::WorkspacePkg>,
    pub(super) jest_configs: Vec<js::JestRootConfig>,
    pub(super) jest_notes: Vec<String>,
    pub(super) errors: Vec<String>,
}

fn npm_packages_from_rels(
    root: &Path,
    mut rels: Vec<&str>,
    jest_config_files: &[&str],
    fs: &impl oxc_resolver::FileSystem,
) -> NpmPackages {
    rels.sort_by(|a, b| {
        a.matches('/')
            .count()
            .cmp(&b.matches('/').count())
            .then_with(|| a.cmp(b))
    });
    let mut out = NpmPackages::default();
    let mut jest_files_by_dir: HashMap<&str, Vec<&str>> = HashMap::new();
    for &cfg in jest_config_files {
        let dir = cfg.rsplit_once('/').map_or("", |(d, _)| d);
        jest_files_by_dir.entry(dir).or_default().push(cfg);
    }
    let mut pkg_jest_by_dir: HashMap<String, (bool, js::PackageJest)> = HashMap::new();
    let mut candidate_dirs: BTreeSet<String> = BTreeSet::new();
    for dir in jest_files_by_dir.keys() {
        candidate_dirs.insert((*dir).to_string());
    }
    for rel in rels {
        let abs = root.join(rel);
        let raw = match fs.read_to_string(&abs) {
            Ok(raw) => raw,
            Err(e) => {
                out.errors.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let pkg = match serde_json::from_str::<nodejs_package_json::PackageJson>(&raw) {
            Ok(pkg) => pkg,
            Err(e) => {
                out.errors.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let dir = rel
            .rsplit_once('/')
            .map_or_else(String::new, |(d, _)| d.to_string());
        let depends_on_jest = [&pkg.dependencies, &pkg.dev_dependencies]
            .into_iter()
            .flatten()
            .any(|deps| deps.contains_key("jest"));
        let pkg_jest = match js::parse_package_json_jest(&dir, &raw) {
            Ok(found) => found,
            Err(e) => {
                out.jest_notes.push(format!(
                    "{rel}: could not parse static `jest` config ({e}); using Jest defaults"
                ));
                js::PackageJest::None
            }
        };
        if depends_on_jest || !matches!(pkg_jest, js::PackageJest::None) {
            candidate_dirs.insert(dir.clone());
            pkg_jest_by_dir.insert(dir, (depends_on_jest, pkg_jest));
        }
        if let Some(name) = pkg.name.filter(|n| !n.is_empty())
            && let Some(dir) = abs.parent()
        {
            out.workspaces
                .entry(name)
                .or_insert_with(|| js::WorkspacePkg {
                    dir: dir.to_path_buf(),
                    has_exports: pkg.exports.is_some(),
                });
        }
    }
    for dir in candidate_dirs {
        let files = jest_files_by_dir
            .get(dir.as_str())
            .map_or(&[][..], Vec::as_slice);
        let json_cfg = files
            .iter()
            .copied()
            .find(|p| *p == "jest.config.json" || p.ends_with("/jest.config.json"));
        let dynamic_cfg = files
            .iter()
            .copied()
            .find(|p| !(*p == "jest.config.json" || p.ends_with("/jest.config.json")));
        let resolved = if let Some(rel) = json_cfg {
            match std::fs::read_to_string(root.join(rel))
                .map_err(anyhow::Error::from)
                .and_then(|raw| js::parse_jest_config_json(&dir, &raw))
            {
                Ok(cfg) => cfg,
                Err(e) => {
                    out.jest_notes.push(format!(
                        "{rel}: could not read static Jest config ({e}); using Jest defaults"
                    ));
                    js::JestRootConfig::defaults_for(dir.clone())
                }
            }
        } else if let Some(rel) = dynamic_cfg {
            out.jest_notes.push(format!(
                "{rel}: JavaScript/TypeScript Jest config cannot be read statically; using Jest defaults"
            ));
            js::JestRootConfig::defaults_for(dir.clone())
        } else {
            match pkg_jest_by_dir.remove(&dir) {
                Some((_, js::PackageJest::Config(cfg))) => cfg,
                Some((_, js::PackageJest::ConfigPath(path))) => {
                    match crate::repo::join_rel(&dir, &path) {
                        Some(target) if target.ends_with(".json") => {
                            match std::fs::read_to_string(root.join(&target))
                                .map_err(anyhow::Error::from)
                                .and_then(|raw| js::parse_jest_config_json(&dir, &raw))
                            {
                                Ok(cfg) => cfg,
                                Err(e) => {
                                    out.jest_notes.push(format!(
                                        "{target}: could not read static Jest config ({e}); using Jest defaults"
                                    ));
                                    js::JestRootConfig::defaults_for(dir.clone())
                                }
                            }
                        }
                        Some(target) => {
                            out.jest_notes.push(format!(
                                "{target}: JavaScript/TypeScript Jest config cannot be read statically; using Jest defaults"
                            ));
                            js::JestRootConfig::defaults_for(dir.clone())
                        }
                        None => {
                            out.jest_notes.push(format!(
                                "package.json jest config path {path:?} escapes repository root; using Jest defaults"
                            ));
                            js::JestRootConfig::defaults_for(dir.clone())
                        }
                    }
                }
                Some((_, js::PackageJest::None)) | None => {
                    js::JestRootConfig::defaults_for(dir.clone())
                }
            }
        };
        match js::JestMatcher::new(&resolved) {
            Ok(_) => out.jest_configs.push(resolved),
            Err(e) => {
                let label = if dir.is_empty() { "." } else { dir.as_str() };
                out.jest_notes.push(format!(
                    "{label}: invalid Jest config ({e}); using Jest defaults"
                ));
                out.jest_configs.push(js::JestRootConfig::defaults_for(dir));
            }
        }
    }
    out
}

pub(super) fn npm_packages(
    root: &Path,
    manifests: &[Manifest],
    jest_configs: &[ConfigFile],
) -> NpmPackages {
    let rels: Vec<&str> = manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Npm)
        .map(|m| m.rel.as_str())
        .collect();
    let cfgs: Vec<&str> = jest_configs.iter().map(|c| c.rel.as_str()).collect();
    npm_packages_from_rels(root, rels, &cfgs, &oxc_resolver::FileSystemOs)
}

fn package_paths(conn: &Connection) -> Result<BTreeSet<String>> {
    Ok(conn
        .prepare(
            "SELECT path FROM files WHERE path = 'package.json' OR path LIKE '%/package.json'",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn build_js_workspaces_from_db(
    root: &Path,
    conn: &Connection,
) -> Result<HashMap<String, js::WorkspacePkg>> {
    let rels = package_paths(conn)?;
    let refs = rels.iter().map(String::as_str).collect();
    Ok(npm_packages_from_rels(root, refs, &[], &oxc_resolver::FileSystemOs).workspaces)
}

pub(crate) fn proposed_js_workspaces(
    root: &Path,
    conn: &Connection,
    visible: &std::collections::HashSet<String>,
    removed: &std::collections::HashSet<String>,
    fs: &js::OverlayFs,
) -> Result<HashMap<String, js::WorkspacePkg>> {
    let mut rels = package_paths(conn)?;
    rels.retain(|rel| !removed.contains(rel));
    rels.extend(
        visible
            .iter()
            .filter(|rel| Path::new(rel).ends_with("package.json"))
            .cloned(),
    );
    let refs = rels.iter().map(String::as_str).collect();
    let packages = npm_packages_from_rels(root, refs, &[], fs);
    if !packages.errors.is_empty() {
        anyhow::bail!(
            "incomplete proposed workspace: {}",
            packages.errors.join("; ")
        );
    }
    Ok(packages.workspaces)
}

pub fn manifests_from_db(conn: &Connection) -> Result<Vec<Manifest>> {
    let mut stmt = conn.prepare(
        "SELECT path FROM files
         WHERE path IN ('package.json', 'Cargo.toml', 'pyproject.toml', 'go.mod', 'go.work')
            OR path LIKE '%/package.json'
            OR path LIKE '%/Cargo.toml'
            OR path LIKE '%/pyproject.toml'
            OR path LIKE '%/go.mod'
            OR path LIKE '%/go.work'
         ORDER BY path",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        let rel = row?;
        let name = rel.rsplit_once('/').map_or(rel.as_str(), |(_, n)| n);
        if let Some(kind) = ManifestKind::from_name(name) {
            out.push(Manifest {
                rel,
                kind,
                stamp: String::new(),
            });
        }
    }
    Ok(out)
}

pub fn cached_jest_configs(conn: &Connection) -> Result<Vec<js::JestRootConfig>> {
    get_meta(conn, "jest_configs")?.map_or(Ok(Vec::new()), |json| Ok(serde_json::from_str(&json)?))
}

pub fn cached_workspaces(conn: &Connection) -> Result<Vec<cargo_metadata::Metadata>> {
    get_meta(conn, "cargo_workspaces")?
        .map_or(Ok(Vec::new()), |json| Ok(serde_json::from_str(&json)?))
}

pub(crate) fn cargo_metadata(repo: &Repo, manifests: &[Manifest]) -> rust::WorkspacesResult {
    let cargo = manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Cargo)
        .map(|m| m.rel.as_str())
        .collect::<Vec<_>>();
    rust::workspaces(&repo.root, &cargo)
}

pub(crate) fn go_modules(repo: &Repo, manifests: &[Manifest]) -> go::Modules {
    let go_mods: Vec<&str> = manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Go && (m.rel == "go.mod" || m.rel.ends_with("/go.mod")))
        .map(|m| m.rel.as_str())
        .collect();
    let go_works: Vec<&str> = manifests
        .iter()
        .filter(|m| {
            m.kind == ManifestKind::Go && (m.rel == "go.work" || m.rel.ends_with("/go.work"))
        })
        .map(|m| m.rel.as_str())
        .collect();
    go::discover_modules(&repo.root, &go_mods, &go_works)
}

pub(crate) fn cargo_manifest_dirs(manifests: &[Manifest]) -> Vec<String> {
    manifests
        .iter()
        .filter(|m| m.kind == ManifestKind::Cargo)
        .map(|m| {
            m.rel
                .rsplit_once('/')
                .map_or(String::new(), |(d, _)| d.to_string())
        })
        .collect()
}
