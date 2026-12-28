use std::{
    collections::{BTreeSet, HashMap},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

use crate::{
    hooks::{dedup_paths, is_config_file, read_existing_for_append},
    inventory::selection::Selection,
    repo::{
        Lang, Repo,
        fs_identity::{EntryIdentity, entry_identity},
        rel_string,
    },
};

use super::{ShellAnalysis, ShellProblem};

pub(super) type NestedShellAnalyzer =
    fn(&str, &Path, &HashMap<String, String>, u8, &mut ShellAnalysis) -> Result<()>;

pub(super) fn is_checked_source_or_config(path: &Path) -> bool {
    Lang::from_path(path).is_some() || is_config_file(path)
}

pub(super) fn first_error_snippet(root: tree_sitter::Node<'_>, source: &str) -> String {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.is_error() || node.is_missing() {
            let text = node
                .utf8_text(source.as_bytes())
                .unwrap_or("<non-utf8>")
                .trim();
            let pos = node.start_position();
            return format!(
                "line {}, column {} ({:?})",
                pos.row + 1,
                pos.column + 1,
                text.chars().take(60).collect::<String>()
            );
        }
        let mut cursor = node.walk();
        let children: Vec<tree_sitter::Node<'_>> = node.children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            if child.has_error() || child.is_error() || child.is_missing() {
                stack.push(child);
            }
        }
    }
    "syntax error".to_string()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RemovalScope {
    File,
    Recursive,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExitStatus {
    Success,
    Failure,
    Mutation,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OverwriteMode {
    Force,
    NoClobber,
    Interactive,
    RequireAbsent,
    FailUnresolvedIfExists,
}

impl ShellAnalysis {
    pub(super) fn for_cwd(cwd: &Path) -> Self {
        let live_fs = match std::fs::symlink_metadata(cwd) {
            Ok(meta) => meta.is_dir(),
            Err(_) => false,
        };
        Self {
            live_fs,
            ..Self::default()
        }
    }

    pub(super) fn is_directory(&self, path: &Path) -> Result<bool> {
        let id = entry_identity(path)?;
        if id.non_dir_ancestor {
            return Ok(false);
        }
        if self.directories.contains_key(&id.key) {
            return Ok(true);
        }
        if self.staged.contains_key(&id.key) || self.was_removed_key(&id.key) {
            return Ok(false);
        }
        match std::fs::symlink_metadata(&id.resolved) {
            Ok(meta) => Ok(meta.is_dir()),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                Ok(false)
            }
            Err(e) => Err(e).with_context(|| format!("checking {}", path.display())),
        }
    }

    pub(super) fn entry_exists(&self, path: &Path) -> Result<bool> {
        let id = entry_identity(path)?;
        if id.non_dir_ancestor {
            return Ok(false);
        }
        if self.staged.contains_key(&id.key)
            || self.directories.contains_key(&id.key)
            || self.concealed.contains_key(&id.key)
        {
            return Ok(true);
        }
        if self.was_removed_key(&id.key) {
            return Ok(false);
        }
        if !self.live_fs {
            return Ok(false);
        }
        match std::fs::symlink_metadata(&id.resolved) {
            Ok(_) => Ok(true),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                Ok(false)
            }
            Err(e) => Err(e).with_context(|| format!("checking {}", path.display())),
        }
    }

    pub(super) fn parent_is_directory(&self, id: &EntryIdentity) -> Result<bool> {
        if !self.live_fs {
            return Ok(true);
        }
        if id.non_dir_ancestor {
            return Ok(false);
        }
        let Some(parent) = id.resolved.parent() else {
            return Ok(false);
        };
        self.is_directory(parent)
    }

    pub(super) fn stage_remove(&mut self, path: PathBuf, scope: RemovalScope) -> Result<()> {
        let id = entry_identity(&path)?;
        if scope == RemovalScope::File && self.is_directory(&id.resolved)? {
            self.problems.push(ShellProblem::UnresolvedEffects {
                detail: format!(
                    "file-only operation cannot remove directory {}",
                    id.resolved.display()
                ),
            });
            return Ok(());
        }
        self.directories.retain(|key, _| !key.starts_with(&id.key));
        self.concealed.retain(|key, _| !key.starts_with(&id.key));
        self.staged.retain(|key, _| !key.starts_with(&id.key));
        self.removed_keys.push(id.key);
        self.removed_paths.push(id.resolved);
        Ok(())
    }

    pub(super) fn was_removed_key(&self, key: &Path) -> bool {
        self.removed_keys
            .iter()
            .any(|target| key.starts_with(target))
    }

    pub(super) fn was_removed(&self, path: &Path) -> Result<bool> {
        Ok(self.was_removed_key(&entry_identity(path)?.key))
    }

    pub(super) fn staged_content(&self, path: &Path) -> Result<Option<&str>> {
        Ok(self
            .staged
            .get(&entry_identity(path)?.key)
            .map(|(_, text)| text.as_str()))
    }

    pub(super) fn stage_write(
        &mut self,
        path: PathBuf,
        content: String,
        append: bool,
    ) -> Result<bool> {
        let id = entry_identity(&path)?;
        if !self.parent_is_directory(&id)? || (self.live_fs && self.is_directory(&id.resolved)?) {
            self.status = ExitStatus::Failure;
            return Ok(false);
        }
        let proposed = if append {
            let existing = match self.staged.get(&id.key) {
                Some((_, prev)) => prev.clone(),
                None if self.was_removed_key(&id.key) => String::new(),
                None => read_existing_for_append(&id.resolved)?,
            };
            format!("{existing}{content}")
        } else {
            content
        };
        if !self.staged.contains_key(&id.key) {
            self.staged_order.push(id.key.clone());
        }
        self.concealed.remove(&id.key);
        self.staged.insert(id.key, (id.resolved, proposed));
        Ok(true)
    }

    fn check_concealed(&self) -> Result<()> {
        let roots: BTreeSet<_> = self.concealed.values().map(|(_, root)| root).collect();
        for root in roots {
            let repo =
                Repo::discover_readonly(root)?.context("missing directory move configuration")?;
            let mut selection = Selection::new(&repo)?;
            let relative = |path: &PathBuf| path.strip_prefix(root).ok().and_then(rel_string);
            let removed: Vec<_> = self.removed_paths.iter().filter_map(relative).collect();
            let writes: Vec<_> = self
                .staged
                .values()
                .filter_map(|(path, text)| Some((relative(path)?, text.as_bytes())))
                .collect();
            selection.apply_rules(
                removed.iter().map(String::as_str),
                writes.iter().map(|(rel, bytes)| (rel.as_str(), *bytes)),
            )?;
            for (path, origin) in self.concealed.values() {
                if origin == root
                    && selection
                        .includes(&relative(path).context("redirected move destination")?)?
                {
                    bail!("move would expose an excluded source at {}", path.display());
                }
            }
        }
        Ok(())
    }

    pub(super) fn check_directory_effects(&mut self) {
        if self
            .unresolved_cd
            .is_some_and(|before| self.targets.len() > before)
        {
            self.problems.push(ShellProblem::UnresolvedEffects {
                detail: "write follows an unresolved working directory change".into(),
            });
        }
    }

    pub(super) fn finalize(&mut self) {
        self.check_directory_effects();
        if let Err(error) = self.check_concealed() {
            self.problems.push(ShellProblem::UnresolvedEffects {
                detail: format!("{error:#}"),
            });
        }
        self.targets = dedup_paths(std::mem::take(&mut self.targets));
        self.removed_paths = dedup_paths(std::mem::take(&mut self.removed_paths));
        let mut out = Vec::with_capacity(self.staged_order.len());
        for key in std::mem::take(&mut self.staged_order) {
            if let Some((path, content)) = self.staged.remove(&key) {
                out.push((path, content));
            }
        }
        self.proposed_contents = out;
    }
}
