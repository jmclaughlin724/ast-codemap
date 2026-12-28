use std::{
    collections::BTreeSet,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use gix::index::entry::{Flags, Mode, Stage};

use crate::{
    inventory::selection::Selection,
    repo::{
        Repo,
        fs_identity::{entry_identity, entry_path},
    },
};

use super::{
    ShellAnalysis, ShellProblem,
    fs_state::{ExitStatus, OverwriteMode, RemovalScope},
};

pub(super) enum GitRmSelection {
    Matched(Vec<PathBuf>),
    UnmatchedOperand,
    ModifiedWithoutForce,
}

pub(super) fn select_git_removals(
    dir: &Path,
    operands: &[String],
    recursive: bool,
    force: bool,
    cached: bool,
    out: &ShellAnalysis,
) -> Result<GitRmSelection> {
    let git = gix::discover(dir)?;
    let root = dunce::canonicalize(git.workdir().context("Git removal needs a work tree")?)?;
    let index = git.index()?;
    if operands.is_empty() {
        return Ok(GitRmSelection::UnmatchedOperand);
    }
    let mut files = Vec::new();
    for operand in operands {
        let target_id = entry_identity(&dir.join(operand))?;
        let target = target_id.resolved;
        let rel = if target == root {
            ""
        } else {
            target
                .strip_prefix(&root)?
                .to_str()
                .context("non-UTF-8 Git path")?
        };
        let entries = if rel.is_empty() {
            if recursive {
                index.entries()
            } else {
                return Ok(GitRmSelection::UnmatchedOperand);
            }
        } else if let Some(range) = index.entry_range(rel.as_bytes().into()) {
            &index.entries()[range]
        } else if recursive {
            index
                .prefixed_entries(format!("{rel}/").as_bytes().into())
                .unwrap_or(&[])
        } else {
            &[]
        };
        let mut operand_matches = Vec::new();
        for entry in entries {
            if entry.stage() != Stage::Unconflicted
                || entry.mode.is_sparse()
                || entry.mode == Mode::COMMIT
                || entry.flags.contains(Flags::SKIP_WORKTREE)
            {
                bail!("ambiguous, sparse or nested Git entry under {rel}");
            }
            let name = std::str::from_utf8(entry.path(&index))?;
            let file = root.join(name);
            let file_id = entry_identity(&file)?;
            if out.untracked.contains(&file_id.key) {
                continue;
            }
            match std::fs::symlink_metadata(&file_id.resolved) {
                Ok(meta) if meta.is_dir() => bail!("tracked file replaced by a directory: {name}"),
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error).with_context(|| format!("inspecting {name}")),
            }
            if !force && !cached {
                if let Some(staged) = out.staged_content(&file_id.resolved)? {
                    let hash = gix::objs::compute_hash(
                        git.object_hash(),
                        gix::objs::Kind::Blob,
                        staged.as_bytes(),
                    )?;
                    if hash != entry.id {
                        return Ok(GitRmSelection::ModifiedWithoutForce);
                    }
                } else if !out.was_removed(&file_id.resolved)? {
                    match std::fs::read(&file_id.resolved) {
                        Ok(bytes) => {
                            let hash = gix::objs::compute_hash(
                                git.object_hash(),
                                gix::objs::Kind::Blob,
                                &bytes,
                            )?;
                            if hash != entry.id {
                                return Ok(GitRmSelection::ModifiedWithoutForce);
                            }
                        }
                        Err(error) if error.kind() == ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(error)
                                .with_context(|| format!("reading tracked file {name}"));
                        }
                    }
                }
            }
            operand_matches.push(file_id.resolved);
        }
        for (added_key, added_path) in &out.git_added {
            if out.untracked.contains(added_key) {
                continue;
            }
            let matches_added =
                added_key == &target_id.key || (recursive && added_key.starts_with(&target_id.key));
            if matches_added {
                operand_matches.push(added_path.clone());
            }
        }
        if operand_matches.is_empty() {
            return Ok(GitRmSelection::UnmatchedOperand);
        }
        files.extend(operand_matches);
    }
    Ok(GitRmSelection::Matched(files))
}

pub(super) fn stage_copy_source(
    src: &Path,
    dst: PathBuf,
    mode: OverwriteMode,
    out: &mut ShellAnalysis,
) -> Result<bool> {
    let src_id = entry_identity(src)?;
    let dst_id = entry_identity(&dst)?;
    if !out.parent_is_directory(&dst_id)? {
        out.status = ExitStatus::Failure;
        return Ok(false);
    }
    if out.entry_exists(&dst_id.resolved)? {
        match mode {
            OverwriteMode::NoClobber => {
                out.status = ExitStatus::Unknown;
                return Ok(false);
            }
            OverwriteMode::Interactive => {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: "interactive copy overwrite depends on standard input".into(),
                });
                return Ok(false);
            }
            OverwriteMode::RequireAbsent => {
                out.status = ExitStatus::Failure;
                return Ok(false);
            }
            OverwriteMode::FailUnresolvedIfExists => {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: "PowerShell copy destination already exists without -Force".into(),
                });
                return Ok(false);
            }
            OverwriteMode::Force => {}
        }
    }
    if let Some(staged) = out.staged_content(&src_id.resolved)?.map(str::to_owned) {
        return out.stage_write(dst_id.resolved, staged, false);
    }
    if out.was_removed_key(&src_id.key) {
        out.problems.push(ShellProblem::DynamicWriteTarget {
            detail: format!("copy or move from removed source {}", src.display()),
        });
        return Ok(false);
    }
    if out.live_fs && (src_id.non_dir_ancestor || !src_id.resolved.try_exists()?) {
        out.status = ExitStatus::Failure;
        return Ok(false);
    }
    if !out.live_fs {
        return Ok(true);
    }
    if let Some(parent) = src_id.resolved.parent()
        && let Some(repo) = Repo::discover_readonly(parent)?
        && let Some(rel) = repo.relative(&src_id.resolved)?
        && !Selection::new(&repo)?.includes(&rel)?
    {
        out.concealed
            .insert(dst_id.key, (dst_id.resolved, repo.root));
        return Ok(true);
    }
    if src_id.resolved.is_symlink()
        || src_id
            .resolved
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| name.starts_with(".env"))
    {
        out.problems.push(ShellProblem::UnresolvedEffects {
            detail: format!("cannot inspect copy source {}", src.display()),
        });
        return Ok(false);
    }
    match std::fs::read_to_string(&src_id.resolved) {
        Ok(content) => out.stage_write(dst_id.resolved, content, false),
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::NotFound | ErrorKind::InvalidData | ErrorKind::IsADirectory
            ) =>
        {
            Ok(true)
        }
        Err(err) => Err(err).with_context(|| format!("reading copy source {}", src.display())),
    }
}

fn stage_directory_move(src: &Path, dst: &Path, out: &mut ShellAnalysis) -> Result<()> {
    let parent = src.parent().context("missing directory move parent")?;
    let Some(repo) = Repo::discover_readonly(parent)? else {
        return Ok(());
    };
    let src_id = entry_identity(src)?;
    let dst_id = entry_identity(dst)?;
    let from = repo
        .relative_or_uncreated(&src_id.resolved)?
        .context("source outside work tree")?;
    let to = repo
        .relative_or_uncreated(&dst_id.resolved)?
        .context("destination outside work tree")?;
    if dst_id.key.starts_with(&src_id.key)
        || out.entry_exists(&dst_id.resolved)?
        || dst_id.resolved.is_symlink()
        || out
            .staged
            .keys()
            .chain(out.concealed.keys())
            .any(|key| key.starts_with(&dst_id.key))
    {
        bail!("colliding directory move from {from} to {to}");
    }
    let mut selection = Selection::new(&repo)?;
    let mut paths: BTreeSet<_> = out
        .staged
        .iter()
        .filter(|(key, _)| key.starts_with(&src_id.key))
        .map(|(_, (path, _))| path.clone())
        .chain(
            out.concealed
                .iter()
                .filter(|(key, _)| key.starts_with(&src_id.key))
                .map(|(_, (path, _))| path.clone()),
        )
        .collect();
    let mut dirs = out
        .directories
        .iter()
        .filter_map(|(key, path)| {
            if !key.starts_with(&src_id.key) {
                return None;
            }
            path.strip_prefix(&src_id.resolved)
                .ok()
                .map(|tail| dst_id.resolved.join(tail))
        })
        .collect::<BTreeSet<_>>();
    if src_id.resolved.try_exists()? && !out.was_removed_key(&src_id.key) {
        let walker = ignore::WalkBuilder::new(&src_id.resolved)
            .standard_filters(false)
            .follow_links(false)
            .build();
        for (index, entry) in walker.enumerate() {
            if index > 4096 {
                bail!("directory move exceeds the pre-edit limit of 4096 descendants");
            }
            let entry = entry?;
            let path = entry.path();
            if entry.path_is_symlink() || entry.file_name() == ".git" {
                bail!("cannot relocate a link or Git metadata: {}", path.display());
            }
            if entry.file_type().is_some_and(|kind| kind.is_dir()) {
                if !out.was_removed(path)? {
                    dirs.insert(dst_id.resolved.join(path.strip_prefix(&src_id.resolved)?));
                }
                continue;
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                bail!("unsupported directory entry: {}", path.display());
            }
            if !out.was_removed(path)? {
                paths.insert(path.to_owned());
            }
        }
    } else if paths.is_empty() && dirs.is_empty() {
        bail!("directory move has no remaining source: {from}");
    }
    for dir_path in dirs {
        let dir_id = entry_identity(&dir_path)?;
        out.directories.insert(dir_id.key, dir_id.resolved);
    }
    out.directories
        .insert(dst_id.key.clone(), dst_id.resolved.clone());
    let mut budget = 16 * 1024 * 1024_u64;
    for path in paths {
        let target = dst_id.resolved.join(path.strip_prefix(&src_id.resolved)?);
        let path_id = entry_identity(&path)?;
        let target_id = entry_identity(&target)?;
        if let Some((_, root)) = out.concealed.get(&path_id.key).cloned() {
            out.concealed
                .insert(target_id.key, (target_id.resolved, root));
            continue;
        }
        let content = match out.staged.get(&path_id.key) {
            Some((_, content)) => content.clone(),
            None => {
                let source = repo.relative(&path)?.context("redirected move source")?;
                if !selection.includes(&source)? {
                    out.concealed
                        .insert(target_id.key, (target_id.resolved, repo.root.clone()));
                    continue;
                }
                if path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|name| name.starts_with(".env"))
                    || !std::fs::symlink_metadata(&path)?.is_file()
                {
                    bail!("cannot inspect move source {source}");
                }
                let mut text = String::new();
                std::fs::File::open(&path)?
                    .take(budget + 1)
                    .read_to_string(&mut text)
                    .with_context(|| format!("reading {source}"))?;
                budget = budget
                    .checked_sub(u64::try_from(text.len())?)
                    .context("directory move exceeds the 16 MiB pre-edit read limit")?;
                text
            }
        };
        out.stage_write(target, content, false)?;
    }
    Ok(())
}

pub(super) fn stage_move(
    src: PathBuf,
    dst: PathBuf,
    mode: OverwriteMode,
    out: &mut ShellAnalysis,
) -> Result<()> {
    let src_id = entry_identity(&src)?;
    let dst_id = entry_identity(&dst)?;
    if !out.parent_is_directory(&dst_id)? {
        out.status = ExitStatus::Failure;
        return Ok(());
    }
    if out.was_removed_key(&src_id.key)
        && !out.staged.contains_key(&src_id.key)
        && !out.directories.contains_key(&src_id.key)
        && !out.concealed.contains_key(&src_id.key)
    {
        out.status = ExitStatus::Failure;
        out.problems.push(ShellProblem::DynamicWriteTarget {
            detail: format!("copy or move from removed source {}", src.display()),
        });
        return Ok(());
    }
    if out.live_fs && (src_id.non_dir_ancestor || !out.entry_exists(&src_id.resolved)?) {
        out.status = ExitStatus::Failure;
        return Ok(());
    }
    if src_id.key == dst_id.key {
        out.problems.push(ShellProblem::UnresolvedEffects {
            detail: "ambiguous, linked or colliding move target".into(),
        });
        return Ok(());
    }
    if out.entry_exists(&dst_id.resolved)? {
        match mode {
            OverwriteMode::NoClobber => {
                out.status = ExitStatus::Unknown;
                return Ok(());
            }
            OverwriteMode::Interactive => {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: "interactive move overwrite depends on standard input".into(),
                });
                return Ok(());
            }
            OverwriteMode::RequireAbsent => {
                out.status = ExitStatus::Failure;
                return Ok(());
            }
            OverwriteMode::FailUnresolvedIfExists => {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: "PowerShell move destination already exists without -Force".into(),
                });
                return Ok(());
            }
            OverwriteMode::Force => {}
        }
    }
    if src_id.resolved.is_symlink()
        || dst_id.resolved.is_symlink()
        || out.is_directory(&dst_id.resolved)?
    {
        out.problems.push(ShellProblem::UnresolvedEffects {
            detail: "ambiguous, linked or colliding move target".into(),
        });
        return Ok(());
    }
    if out.is_directory(&src_id.resolved)? {
        if let Err(error) = stage_directory_move(&src_id.resolved, &dst_id.resolved, out) {
            out.problems.push(ShellProblem::UnresolvedEffects {
                detail: format!("incomplete directory move: {error:#}"),
            });
            return Ok(());
        }
        return out.stage_remove(src_id.resolved, RemovalScope::Recursive);
    }
    if let Some((_, root)) = out.concealed.get(&src_id.key).cloned() {
        out.concealed.insert(dst_id.key, (dst_id.resolved, root));
    } else if !stage_copy_source(&src_id.resolved, dst_id.resolved, OverwriteMode::Force, out)? {
        return Ok(());
    }
    out.stage_remove(src_id.resolved, RemovalScope::File)
}

#[derive(Clone, Copy)]
pub(super) struct MoveCopyOpts<'a> {
    pub(super) target_dir: Option<&'a str>,
    pub(super) include_sources: bool,
    pub(super) stage_contents: bool,
    pub(super) mode: OverwriteMode,
    pub(super) no_target_dir: bool,
    pub(super) allow_dir_copy: bool,
}

pub(super) fn push_mv_or_cp_targets(
    dir: &Path,
    operands: &[String],
    opts: MoveCopyOpts<'_>,
    out: &mut ShellAnalysis,
) -> Result<()> {
    let MoveCopyOpts {
        target_dir,
        include_sources,
        stage_contents,
        mode,
        no_target_dir,
        allow_dir_copy,
    } = opts;
    if no_target_dir && (target_dir.is_some() || operands.len() != 2) {
        out.status = ExitStatus::Failure;
        return Ok(());
    }
    let (dst_raw, sources) = match (target_dir, operands) {
        (Some(dest), [_, ..]) => (dest, operands),
        (None, [sources @ .., dest]) if !sources.is_empty() => (dest.as_str(), sources),
        _ => {
            out.status = ExitStatus::Failure;
            if include_sources {
                out.problems.push(ShellProblem::UnresolvedEffects {
                    detail: "move requires a source and destination".into(),
                });
            }
            return Ok(());
        }
    };
    let dst_id = entry_identity(&dir.join(dst_raw))?;
    let dst = dst_id.resolved;
    let dst_is_existing_dir = !no_target_dir && out.is_directory(&dst)?;
    if include_sources && dst.is_symlink() {
        out.problems.push(ShellProblem::UnresolvedEffects {
            detail: "move needs an unambiguous source and destination directory".into(),
        });
        return Ok(());
    }
    if !dst_is_existing_dir && (target_dir.is_some() || dst_raw.ends_with('/') || sources.len() > 1)
    {
        if out.live_fs {
            out.status = ExitStatus::Failure;
            return Ok(());
        }
        if include_sources {
            out.problems.push(ShellProblem::UnresolvedEffects {
                detail: "move needs an unambiguous source and destination directory".into(),
            });
            return Ok(());
        }
    }
    let dst_is_dir = !no_target_dir
        && (dst_is_existing_dir
            || target_dir.is_some()
            || dst_raw.ends_with('/')
            || sources.len() > 1);
    for src in sources {
        let src_path = entry_path(&dir.join(src))?;
        let target = if dst_is_dir {
            let Some(name) = src_path.file_name() else {
                out.problems.push(ShellProblem::DynamicWriteTarget {
                    detail: "ambiguous source basename".into(),
                });
                continue;
            };
            dst.join(name)
        } else {
            dst.clone()
        };
        if include_sources {
            out.targets.push(src_path.clone());
        }
        out.targets.push(target.clone());
        if include_sources {
            stage_move(src_path, target, mode, out)?;
        } else if stage_contents {
            if !allow_dir_copy && out.live_fs && out.is_directory(&src_path)? {
                out.status = ExitStatus::Failure;
                continue;
            }
            stage_copy_source(&src_path, target, mode, out)?;
        }
    }
    Ok(())
}
