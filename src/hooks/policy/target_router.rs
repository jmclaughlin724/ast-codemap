use std::{
    collections::HashMap,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

use crate::{
    hooks::{
        Configured, configured,
        write_intent::{IntentProblem, WriteIntent},
    },
    repo::Repo,
};

fn nearest_existing_dir(path: &Path) -> Result<Option<PathBuf>> {
    let mut cur = Some(path);
    while let Some(candidate) = cur {
        match std::fs::metadata(candidate) {
            Ok(meta) if meta.is_dir() => return Ok(Some(candidate.to_path_buf())),
            Ok(_) if candidate == path => {
                cur = candidate.parent();
            }
            Ok(_) => {
                bail!(
                    "ancestor {} of {} is not a directory",
                    candidate.display(),
                    path.display()
                );
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                cur = candidate.parent();
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("inspecting target path {}", candidate.display()));
            }
        }
    }
    Ok(None)
}

#[derive(Clone, Copy)]
pub(in crate::hooks) enum TargetBucketKey {
    Repo(usize),
    Invalid(usize),
    None,
}

pub(in crate::hooks) struct TargetGroups {
    dir_cache: HashMap<PathBuf, TargetBucketKey>,
    repo_index: HashMap<PathBuf, usize>,
    invalid_index: HashMap<PathBuf, usize>,
    pub(in crate::hooks) repos: Vec<(Box<Repo>, WriteIntent)>,
    pub(in crate::hooks) invalids: Vec<(PathBuf, String, WriteIntent)>,
    pub(in crate::hooks) unconfigured_proposed: Vec<(PathBuf, String)>,
}

impl TargetGroups {
    fn new() -> Self {
        Self {
            dir_cache: HashMap::new(),
            repo_index: HashMap::new(),
            invalid_index: HashMap::new(),
            repos: Vec::new(),
            invalids: Vec::new(),
            unconfigured_proposed: Vec::new(),
        }
    }

    fn classify_dir(&mut self, dir: &Path) -> Result<TargetBucketKey> {
        if let Some(&cached) = self.dir_cache.get(dir) {
            return Ok(cached);
        }
        let key = match configured(dir)? {
            Configured::None => TargetBucketKey::None,
            Configured::InvalidConfig { config, message } => {
                let dedup = config.unwrap_or_else(|| dir.to_path_buf());
                let idx = if let Some(&existing) = self.invalid_index.get(&dedup) {
                    existing
                } else {
                    let idx = self.invalids.len();
                    self.invalids
                        .push((dir.to_path_buf(), message, WriteIntent::default()));
                    self.invalid_index.insert(dedup, idx);
                    idx
                };
                TargetBucketKey::Invalid(idx)
            }
            Configured::Repo(repo) => {
                let idx = if let Some(&existing) = self.repo_index.get(&repo.root) {
                    existing
                } else {
                    let idx = self.repos.len();
                    self.repo_index.insert(repo.root.clone(), idx);
                    self.repos.push((repo, WriteIntent::default()));
                    idx
                };
                TargetBucketKey::Repo(idx)
            }
        };
        self.dir_cache.insert(dir.to_path_buf(), key);
        Ok(key)
    }

    fn classify_target(&mut self, path: &Path) -> Result<TargetBucketKey> {
        let Some(dir) = nearest_existing_dir(path)? else {
            return Ok(TargetBucketKey::None);
        };
        self.classify_dir(&dir)
    }

    pub(in crate::hooks) fn from_pre_edit(intent: &WriteIntent) -> Result<Self> {
        let mut groups = Self::new();
        let direct_file = intent.direct_file.clone();
        for path in &intent.targets {
            match groups.classify_target(path)? {
                TargetBucketKey::Repo(idx) => {
                    let bucket = &mut groups.repos[idx].1;
                    if direct_file.as_ref() == Some(path) {
                        bucket.direct_file = Some(path.clone());
                    }
                    bucket.targets.push(path.clone());
                }
                TargetBucketKey::Invalid(idx) => {
                    let bucket = &mut groups.invalids[idx].2;
                    if direct_file.as_ref() == Some(path) {
                        bucket.direct_file = Some(path.clone());
                    }
                    bucket.targets.push(path.clone());
                }
                TargetBucketKey::None => {}
            }
        }
        for path in &intent.removed_paths {
            match groups.classify_target(path)? {
                TargetBucketKey::Repo(idx) => {
                    groups.repos[idx].1.removed_paths.push(path.clone());
                }
                TargetBucketKey::Invalid(idx) => {
                    groups.invalids[idx].2.removed_paths.push(path.clone());
                }
                TargetBucketKey::None => {}
            }
        }
        for (path, text) in &intent.proposed_contents {
            match groups.classify_target(path)? {
                TargetBucketKey::Repo(idx) => {
                    groups.repos[idx]
                        .1
                        .proposed_contents
                        .push((path.clone(), text.clone()));
                }
                TargetBucketKey::Invalid(idx) => {
                    groups.invalids[idx]
                        .2
                        .proposed_contents
                        .push((path.clone(), text.clone()));
                }
                TargetBucketKey::None => {
                    groups
                        .unconfigured_proposed
                        .push((path.clone(), text.clone()));
                }
            }
        }
        for problem in &intent.problems {
            match problem {
                IntentProblem::InvalidEdit { path, .. } => match groups.classify_target(path)? {
                    TargetBucketKey::Repo(idx) => {
                        groups.repos[idx].1.problems.push(problem.clone())
                    }
                    TargetBucketKey::Invalid(idx) => {
                        groups.invalids[idx].2.problems.push(problem.clone());
                    }
                    TargetBucketKey::None => {}
                },
                IntentProblem::Shell(_) => {
                    for (_, bucket) in &mut groups.repos {
                        bucket.problems.push(problem.clone());
                    }
                    for (_, _, bucket) in &mut groups.invalids {
                        bucket.problems.push(problem.clone());
                    }
                }
            }
        }
        Ok(groups)
    }

    pub(in crate::hooks) fn from_post_edit(
        intent: &WriteIntent,
        active_cwd: Option<&Path>,
    ) -> Result<Self> {
        let mut groups = Self::new();
        for path in &intent.targets {
            if active_cwd.is_none() && !path.is_absolute() {
                continue;
            }
            match groups.classify_target(path)? {
                TargetBucketKey::Repo(idx) => {
                    groups.repos[idx].1.targets.push(path.clone());
                }
                TargetBucketKey::Invalid(idx) => {
                    groups.invalids[idx].2.targets.push(path.clone());
                }
                TargetBucketKey::None => {}
            }
        }
        for (path, text) in &intent.proposed_contents {
            if let TargetBucketKey::Repo(idx) = groups.classify_target(path)? {
                groups.repos[idx]
                    .1
                    .proposed_contents
                    .push((path.clone(), text.clone()));
            }
        }
        if intent.direct_file.is_none()
            && let Some(dir) = active_cwd
        {
            groups.classify_dir(dir)?;
        }
        Ok(groups)
    }
}
