use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use ignore::{
    gitignore::{Gitignore, GitignoreBuilder, gitconfig_excludes_path},
    overrides::{Override, OverrideBuilder},
};

use crate::repo::Repo;

#[derive(Default, PartialEq, Eq)]
pub(super) struct RuleInputs {
    global: Option<PathBuf>,
    paths: HashMap<PathBuf, Option<blake3::Hash>>,
}

impl RuleInputs {
    fn capture(path: &Path) -> Result<Option<blake3::Hash>> {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("inspecting {}", path.display())),
            Ok(meta) if !meta.is_file() => bail!("not a regular ignore file: {}", path.display()),
            Ok(_) => {}
        }
        Ok(Some(super::discovery::digest(path)?))
    }

    pub(super) fn verify(&self) -> Result<()> {
        if self.global != gitconfig_excludes_path() {
            bail!("global ignore configuration changed during indexing; retry sync");
        }
        for (path, expected) in &self.paths {
            if *expected != Self::capture(path)? {
                bail!("{} changed during indexing; retry sync", path.display());
            }
        }
        Ok(())
    }

    fn rules(&mut self, base: &Path, path: &Path, watch_missing: bool) -> Result<Gitignore> {
        let input = Self::capture(path)?;
        if input.is_some() || watch_missing {
            self.paths.insert(path.to_owned(), input);
        }
        if input.is_none() {
            return Ok(Gitignore::empty());
        }
        let mut builder = GitignoreBuilder::new(base);
        if let Some(error) = builder.add(path) {
            bail!("incomplete ignore rules in {}: {error}", path.display());
        }
        builder
            .build()
            .with_context(|| format!("compiling {}", path.display()))
    }
}

struct Directory {
    local: Gitignore,
    git: Gitignore,
    exclude: Gitignore,
    boundary: bool,
}

impl Directory {
    fn load(
        dir: &Path,
        require_git: bool,
        inherited: bool,
        inputs: &mut RuleInputs,
    ) -> Result<Self> {
        let dot_git = dir.join(".git");
        let git_dir = match std::fs::symlink_metadata(&dot_git) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e).with_context(|| format!("inspecting {}", dot_git.display())),
            Ok(meta) if meta.is_dir() => Some(dot_git),
            Ok(meta) if meta.is_file() => {
                let git = gix::open(dir)
                    .with_context(|| format!("opening worktree {}", dir.display()))?;
                Some(
                    dunce::canonicalize(git.common_dir())
                        .with_context(|| format!("resolving {}", git.common_dir().display()))?,
                )
            }
            Ok(_) => bail!("invalid Git directory: {}", dot_git.display()),
        };
        let boundary = require_git && (git_dir.is_some() || dir.join(".jj").try_exists()?);
        let exclude = match git_dir {
            Some(git) => inputs.rules(dir, &git.join("info/exclude"), true)?,
            None => Gitignore::empty(),
        };
        Ok(Self {
            local: inputs.rules(dir, &dir.join(".ignore"), inherited)?,
            git: inputs.rules(dir, &dir.join(".gitignore"), inherited)?,
            exclude,
            boundary,
        })
    }
}

pub(crate) struct Selection<'a> {
    root: &'a Path,
    pub(super) exclusions: Override,
    pub(super) require_git: bool,
    global: Gitignore,
    pub(super) inputs: RuleInputs,
    directories: HashMap<PathBuf, Directory>,
}

impl<'a> Selection<'a> {
    pub(crate) fn new(repo: &'a Repo) -> Result<Self> {
        let root = repo.root.as_path();
        let mut patterns = OverrideBuilder::new(root);
        for pattern in &repo.config.exclude {
            patterns
                .add(&format!("!{pattern}"))
                .with_context(|| format!("invalid exclude pattern {pattern:?}"))?;
        }
        let mut inputs = RuleInputs::default();
        let global = match gitconfig_excludes_path() {
            Some(path) => {
                let matcher = inputs.rules(root, &path, true)?;
                inputs.global = Some(path);
                matcher
            }
            None => Gitignore::empty(),
        };
        let mut require_git = false;
        for dir in root.ancestors() {
            if dir.join(".git").try_exists()? || dir.join(".jj").try_exists()? {
                require_git = true;
                break;
            }
        }
        let mut selection = Self {
            root,
            global,
            inputs,
            require_git,
            exclusions: patterns.build()?,
            directories: HashMap::new(),
        };
        for dir in root.ancestors().skip(1) {
            selection.visit(dir)?;
        }
        Ok(selection)
    }

    pub(super) fn visit(&mut self, dir: &Path) -> Result<()> {
        if !self.directories.contains_key(dir) {
            self.directories.insert(
                dir.to_owned(),
                Directory::load(
                    dir,
                    self.require_git,
                    !dir.starts_with(self.root),
                    &mut self.inputs,
                )?,
            );
        }
        Ok(())
    }

    pub(crate) fn apply_rules<'b>(
        &mut self,
        removed: impl Iterator<Item = &'b str>,
        proposed: impl Iterator<Item = (&'b str, &'b [u8])>,
    ) -> Result<std::collections::BTreeSet<PathBuf>> {
        let mut roots = std::collections::BTreeSet::new();
        for (rel, bytes) in removed
            .map(|rel| (rel, None))
            .chain(proposed.map(|(rel, data)| (rel, Some(data))))
        {
            if self.overlay_rule(rel, bytes)? {
                roots.insert(
                    Path::new(rel)
                        .parent()
                        .context("missing rule parent")?
                        .to_owned(),
                );
            }
        }
        Ok(roots)
    }

    fn overlay_rule(&mut self, rel: &str, bytes: Option<&[u8]>) -> Result<bool> {
        let path = self.root.join(rel);
        let git = match path.file_name().and_then(|name| name.to_str()) {
            Some(".ignore") => false,
            Some(".gitignore") => true,
            _ => return Ok(false),
        };
        let dir = path.parent().context("ignore input has no parent")?;
        self.visit(dir)?;
        let mut builder = GitignoreBuilder::new(dir);
        if let Some(bytes) = bytes {
            let text =
                std::str::from_utf8(bytes).with_context(|| format!("reading proposed {rel}"))?;
            for (i, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
                builder
                    .add_line(Some(path.clone()), line)
                    .with_context(|| format!("{rel}:{}", i + 1))?;
            }
        }
        let rules = self
            .directories
            .get_mut(dir)
            .context("missing ignore directory")?;
        if git {
            rules.git = builder.build()?;
        } else {
            rules.local = builder.build()?;
        }
        Ok(true)
    }

    pub(crate) fn includes(&mut self, relative: &str) -> Result<bool> {
        self.includes_entry(relative, false)
    }

    pub(crate) fn visible_files(&mut self, base: &Path) -> Result<Vec<String>> {
        let mut files = Vec::new();
        let mut dirs = vec![self.root.join(base)];
        while let Some(dir) = dirs.pop() {
            if !dir.try_exists()? {
                continue;
            }
            if !std::fs::symlink_metadata(&dir)?.is_dir() {
                bail!("invalid rule directory: {}", dir.display());
            }
            for entry in std::fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                let kind = entry.file_type()?;
                let rel = crate::repo::rel_string(path.strip_prefix(self.root)?)
                    .with_context(|| format!("invalid inventory path {}", path.display()))?;
                if !self.includes_entry(&rel, kind.is_dir())? {
                    continue;
                }
                if kind.is_dir() {
                    dirs.push(path);
                } else if kind.is_file() {
                    files.push(rel);
                }
            }
        }
        Ok(files)
    }

    fn includes_entry(&mut self, relative: &str, is_dir: bool) -> Result<bool> {
        let mut dir = self.root.to_owned();
        let mut parts = Path::new(relative).components().peekable();
        while let Some(part) = parts.next() {
            let std::path::Component::Normal(name) = part else {
                bail!("invalid relative path: {relative}")
            };
            if name == ".git" {
                return Ok(false);
            }
            self.visit(&dir)?;
            let path = dir.join(name);
            let directory = is_dir || parts.peek().is_some();
            let overridden = self.exclusions.matched(&path, directory);
            if overridden.is_ignore()
                || (overridden.is_none() && self.ignored(&dir, &path, directory))
            {
                return Ok(false);
            }
            dir = path;
        }
        Ok(true)
    }

    fn ignored(&self, dir: &Path, path: &Path, directory: bool) -> bool {
        let mut git = None;
        let mut exclude = None;
        let mut boundary = false;
        for ancestor in dir.ancestors() {
            let Some(rules) = self.directories.get(ancestor) else {
                continue;
            };
            let local = rules.local.matched(path, directory);
            if !local.is_none() {
                return local.is_ignore();
            }
            if !boundary {
                let matched = rules.git.matched(path, directory);
                if git.is_none() && !matched.is_none() {
                    git = Some(matched.is_ignore());
                }
                let matched = rules.exclude.matched(path, directory);
                if exclude.is_none() && !matched.is_none() {
                    exclude = Some(matched.is_ignore());
                }
                boundary = rules.boundary;
            }
        }
        git.or(exclude)
            .unwrap_or_else(|| self.global.matched(path, directory).is_ignore())
    }
}
