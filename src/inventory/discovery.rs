use crate::repo::{Lang, Repo, rel_string};
use anyhow::{Context, Result};
use rayon::iter::{IntoParallelRefIterator, IntoParallelRefMutIterator, ParallelIterator};
use rusqlite::{Connection, params};
use std::os::unix::fs::MetadataExt;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    pub(super) mtime_ns: i64,
    pub(super) size: i64,
}

#[derive(PartialEq, Eq)]
pub(super) struct Candidate {
    pub(super) rel: String,
    pub(super) abs: PathBuf,
    pub(super) lang: Option<Lang>,
    pub(super) stamp: Stamp,
    pub(super) digest: Option<blake3::Hash>,
    generation: Generation,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, strum::Display)]
#[strum(serialize_all = "lowercase")]
pub enum ManifestKind {
    Npm,
    Cargo,
    Python,
    Go,
}

impl ManifestKind {
    pub(crate) fn from_name(name: &str) -> Option<ManifestKind> {
        Some(match name {
            "package.json" => ManifestKind::Npm,
            "Cargo.toml" => ManifestKind::Cargo,
            "pyproject.toml" => ManifestKind::Python,
            "go.mod" | "go.work" => ManifestKind::Go,
            _ => return None,
        })
    }

    pub(super) fn for_lang(lang: Lang) -> Option<ManifestKind> {
        match lang {
            Lang::TypeScript | Lang::JavaScript => Some(ManifestKind::Npm),
            Lang::Rust => Some(ManifestKind::Cargo),
            Lang::Python => Some(ManifestKind::Python),
            Lang::Go => Some(ManifestKind::Go),
        }
    }
}

#[derive(PartialEq, Eq)]
pub struct Manifest {
    pub rel: String,
    pub kind: ManifestKind,
    pub(super) stamp: String,
}

#[derive(PartialEq, Eq)]
pub struct ConfigFile {
    pub rel: String,
    pub(super) stamp: String,
}

#[derive(PartialEq, Eq)]
struct Generation {
    dev: u64,
    ino: u64,
    changed: i64,
    nanos: i64,
}

impl Generation {
    fn of(meta: &std::fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            changed: meta.ctime(),
            nanos: meta.ctime_nsec(),
        }
    }

    fn verify(&self, path: &Path) -> Result<()> {
        let current = std::fs::symlink_metadata(path)
            .with_context(|| format!("checking {} before publication", path.display()))?;
        if *self != Self::of(&current) {
            anyhow::bail!(
                "{} changed during index preparation; retry sync",
                path.display()
            );
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
pub struct Scan {
    directories: Vec<(PathBuf, std::time::SystemTime)>,
    rules: super::selection::RuleInputs,
    pub(super) attributes: String,
    pub(super) candidates: Vec<Candidate>,
    pub manifests: Vec<Manifest>,
    pub ts_configs: Vec<ConfigFile>,
    pub jest_configs: Vec<ConfigFile>,
}

pub(crate) fn is_ts_config_name(name: &str) -> bool {
    name == "tsconfig.json"
        || name == "jsconfig.json"
        || (name.starts_with("tsconfig.") && name.ends_with(".json"))
}

fn is_jest_config_name(name: &str) -> bool {
    matches!(
        name,
        "jest.config.json"
            | "jest.config.js"
            | "jest.config.ts"
            | "jest.config.mjs"
            | "jest.config.cjs"
            | "jest.config.mts"
            | "jest.config.cts"
    )
}

fn stamp(meta: &std::fs::Metadata) -> Result<Stamp> {
    let mtime_ns = match meta.modified()?.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos())?,
        Err(before) => -i64::try_from(before.duration().as_nanos())?,
    };
    Ok(Stamp {
        mtime_ns,
        size: i64::try_from(meta.len())?,
    })
}

pub(super) fn digest(path: &Path) -> Result<blake3::Hash> {
    let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    Ok(blake3::Hasher::new()
        .update_reader(file)
        .with_context(|| format!("hashing {}", path.display()))?
        .finalize())
}

impl Scan {
    pub(super) fn verify(&self, repo: &Repo) -> Result<()> {
        repo.config.verify_source(&repo.root)?;
        self.rules.verify()?;
        if self.attributes != gitattributes_stamp(repo, &self.candidates)? {
            anyhow::bail!("attributes changed during index preparation; retry sync");
        }
        for (dir, mtime) in &self.directories {
            if *mtime != std::fs::symlink_metadata(dir)?.modified()? {
                let current = scan(repo)?;
                if current.candidates != self.candidates || current.rules != self.rules {
                    anyhow::bail!("visible files changed during index preparation; retry sync");
                }
                break;
            }
        }
        self.candidates
            .par_iter()
            .try_for_each(|candidate| candidate.generation.verify(&candidate.abs))
    }
}

pub fn scan(repo: &Repo) -> Result<Scan> {
    let mut selection = super::selection::Selection::new(repo)?;
    let walker = ignore::WalkBuilder::new(&repo.root)
        .current_dir(&repo.root)
        .hidden(false)
        .require_git(selection.require_git)
        .filter_entry(|entry| entry.file_name() != ".git")
        .overrides(selection.exclusions.clone())
        .build();
    let (mut candidates, mut manifests, mut ts_configs, mut jest_configs) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut directories = Vec::new();
    for entry in walker {
        let entry = entry.context("incomplete repository traversal")?;
        if entry.file_type().is_some_and(|t| t.is_dir()) {
            let meta = std::fs::symlink_metadata(entry.path())?;
            directories.push((entry.path().to_path_buf(), meta.modified()?));
            selection.visit(entry.path())?;
        }
        if let Some(error) = entry.error() {
            anyhow::bail!(
                "incomplete ignore rules in {}: {error}",
                entry.path().display()
            );
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let abs = entry.into_path();
        let Some(rel) = abs.strip_prefix(&repo.root).ok().and_then(rel_string) else {
            anyhow::bail!("unrepresentable path during traversal: {}", abs.display());
        };
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        let meta = std::fs::symlink_metadata(&abs)
            .with_context(|| format!("reading metadata of {rel}"))?;
        if !meta.is_file() {
            anyhow::bail!("{rel} changed during traversal");
        }
        let stamp = stamp(&meta)?;
        if let Some(kind) = ManifestKind::from_name(name) {
            manifests.push(Manifest {
                rel: rel.clone(),
                kind,
                stamp: format!("{rel}:{}", digest(&abs)?),
            });
        } else if is_ts_config_name(name) {
            ts_configs.push(ConfigFile {
                rel: rel.clone(),
                stamp: format!("{rel}:{}", digest(&abs)?),
            });
        } else if is_jest_config_name(name) {
            jest_configs.push(ConfigFile {
                rel: rel.clone(),
                stamp: format!("{rel}:{}", digest(&abs)?),
            });
        }
        let lang = Lang::from_path(&abs);
        candidates.push(Candidate {
            rel,
            abs,
            lang,
            stamp,
            generation: Generation::of(&meta),
            digest: None,
        });
    }
    candidates
        .par_iter_mut()
        .filter(|c| c.lang.is_some())
        .try_for_each(|c| -> Result<()> {
            c.digest = Some(digest(&c.abs)?);
            Ok(())
        })?;
    candidates.sort_unstable_by(|a, b| a.rel.cmp(&b.rel));
    manifests.sort_by(|a, b| a.rel.cmp(&b.rel));
    ts_configs.sort_by(|a, b| a.rel.cmp(&b.rel));
    jest_configs.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(Scan {
        directories,
        rules: selection.inputs,
        attributes: gitattributes_stamp(repo, &candidates)?,
        candidates,
        manifests,
        ts_configs,
        jest_configs,
    })
}

fn gitattributes_stamp(repo: &Repo, candidates: &[Candidate]) -> Result<String> {
    let mut s = String::new();
    let mut paths = candidates
        .iter()
        .filter(|c| c.abs.file_name().is_some_and(|n| n == ".gitattributes"))
        .map(|c| c.abs.clone())
        .collect::<Vec<_>>();
    if !paths
        .iter()
        .any(|path| path == &repo.root.join(".gitattributes"))
    {
        paths.push(repo.root.join(".gitattributes"));
    }
    if let Some(git) = repo.open_git()? {
        paths.push(git.common_dir().join("info/attributes"));
    }
    for p in paths {
        let m = match std::fs::metadata(&p) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(|| format!("reading {}", p.display())),
        };
        if !m.is_file() {
            anyhow::bail!("invalid attributes file: {}", p.display());
        }
        s.push_str(&format!("{}:{};", p.display(), digest(&p)?));
    }
    Ok(s)
}

pub(crate) fn generated_paths<'a>(
    repo: &Repo,
    paths: impl Iterator<Item = &'a str>,
) -> Result<HashSet<&'a str>> {
    use gix::attrs::StateRef;
    let mut generated = HashSet::new();
    let Some(git) = repo.open_git()? else {
        return Ok(generated);
    };
    let index = git.index_or_empty()?;
    let mut stack = git.attributes_only(
        &index,
        gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
    )?;
    let mut outcome = stack.selected_attribute_matches(["linguist-generated", "linguist-vendored"]);
    for path in paths {
        outcome.reset();
        stack
            .at_entry(Path::new(path), None)?
            .matching_attributes(&mut outcome);
        let mut attributes = [false, false];
        for m in outcome.iter_selected() {
            let index = if m.assignment.name.as_str() == "linguist-generated" {
                0
            } else {
                1
            };
            match m.assignment.state {
                StateRef::Set => attributes[index] = true,
                StateRef::Value(v) if v.as_bstr() == "true" => attributes[index] = true,
                StateRef::Unset => attributes[index] = false,
                StateRef::Value(v) if v.as_bstr() == "false" => attributes[index] = false,
                StateRef::Value(_) | StateRef::Unspecified => {}
            }
        }
        if attributes.into_iter().any(|value| value) {
            generated.insert(path);
        }
    }
    Ok(generated)
}

pub(crate) fn select_paths(repo: &Repo, conn: &Connection, path: &Path) -> Result<Vec<String>> {
    let absolute = repo.root.join(path);
    let whole = absolute == repo.root;
    let rel = if whole {
        String::new()
    } else {
        repo.relative_or_uncreated(&absolute)?
            .with_context(|| format!("{} is not inside {}", path.display(), repo.root.display()))?
    };
    match std::fs::symlink_metadata(&absolute) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(vec![rel]),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![rel]),
        Err(e) => return Err(e).with_context(|| format!("checking {}", absolute.display())),
    }
    let (start, end) = if whole {
        (String::new(), String::from(char::MAX))
    } else {
        (format!("{rel}/"), format!("{rel}0"))
    };
    let mut files = conn
        .prepare_cached("SELECT path FROM files WHERE path >= ?1 AND path < ?2 ORDER BY path")?
        .query_map(params![start, end], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if files.is_empty() {
        files.push(if whole { String::from(".") } else { rel });
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::scan;
    use crate::repo::Repo;
    use anyhow::{Result, bail};

    #[test]
    fn missing_walk_root_is_not_an_empty_repository() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("work");
        std::fs::create_dir(&root)?;
        std::fs::write(root.join(".codemap.toml"), "exclude = []")?;
        let repo = Repo::require(&root)?;
        let before = scan(&repo)?;
        let parked = temp.path().join("parked");
        std::fs::rename(&root, &parked)?;
        match scan(&repo) {
            Err(e) if e.to_string().contains("incomplete repository traversal") => {}
            _ => bail!("walk did not report the missing root"),
        }
        std::fs::rename(parked, root)?;
        assert!(scan(&repo)? == before);
        Ok(())
    }
}
