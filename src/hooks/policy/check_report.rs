use std::{
    collections::{BTreeMap, HashMap},
    io::ErrorKind,
    path::Path,
};

use anyhow::{Context, Result, anyhow};

use crate::{
    analysis::{
        cohesion::indexed_reviews, proposed::analyze_proposed_edits,
        working_tree::analyze_working_tree_paths,
    },
    hooks::{CONTEXT_LIMIT, bounded_text},
    lang::Extractors,
    project,
    repo::Repo,
    store::Store,
};

use super::{
    CheckReport, ProposedFileArg,
    divert::{findings_to_lsp_diagnostics, format_divert_context, format_findings_summary},
};

fn validated_check_path(repo: &Repo, raw: &Path) -> Result<String> {
    let abs = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        repo.root.join(raw)
    };
    repo.relative_or_uncreated(&abs)?.ok_or_else(|| {
        anyhow!(
            "{} is outside repository {}",
            abs.display(),
            repo.root.display()
        )
    })
}

pub(super) fn check_edits_report(
    repo: &Repo,
    store: &Store,
    ex: &Extractors,
    proposed: Vec<ProposedFileArg>,
    paths: &[String],
    base: Option<&str>,
    findings_only: bool,
) -> Result<CheckReport> {
    if !proposed.is_empty() {
        if !paths.is_empty() || base.is_some() {
            anyhow::bail!("choose only one of proposed files, working-tree paths, or --base");
        }
        let mut checked_paths = Vec::with_capacity(proposed.len());
        let mut seen_keys: BTreeMap<String, String> = BTreeMap::new();
        let mut dir_spellings: HashMap<String, String> = HashMap::new();
        let mut writes = Vec::new();
        let mut removed = Vec::new();
        for item in proposed {
            let (path, content) = match item {
                ProposedFileArg::Write { path, content } => (path, Some(content)),
                ProposedFileArg::Delete { path, .. } => (path, None),
            };
            if path.is_empty() || path.ends_with('/') || path.contains('\0') {
                anyhow::bail!("invalid file path {path:?}");
            }
            let raw_path = Path::new(&path);
            let raw_abs = if raw_path.is_absolute() {
                raw_path.to_path_buf()
            } else {
                repo.root.join(raw_path)
            };
            let identity = crate::repo::fs_identity::entry_identity(&raw_abs)?;
            if identity.non_dir_ancestor {
                anyhow::bail!("invalid parent of {path}");
            }
            let rel = identity
                .resolved
                .strip_prefix(&repo.root)
                .ok()
                .and_then(crate::repo::rel_string)
                .ok_or_else(|| {
                    anyhow!(
                        "{} is outside repository {}",
                        raw_abs.display(),
                        repo.root.display()
                    )
                })?;
            let abs = repo.root.join(&rel);
            let rel_key = repo.rel_fs_key(&rel)?;
            if seen_keys.insert(rel_key, rel.clone()).is_some() {
                anyhow::bail!("duplicate proposed path: {rel}");
            }
            if repo.root.join(&path) != abs {
                anyhow::bail!("redirected proposed path: {path}");
            }
            for parent in Path::new(&rel).ancestors().skip(1) {
                match std::fs::symlink_metadata(repo.root.join(parent)) {
                    Ok(meta) if !meta.is_dir() => anyhow::bail!("invalid parent of {rel}"),
                    Ok(_) => break,
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => return Err(e).with_context(|| format!("checking parent of {rel}")),
                }
            }
            match std::fs::symlink_metadata(&abs) {
                Ok(meta) if !meta.is_file() => anyhow::bail!("not a regular file: {rel}"),
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::NotFound && content.is_some() => {}
                Err(e) => return Err(e).with_context(|| format!("checking proposed path {rel}")),
            }
            match content {
                Some(text) => writes.push((abs, text.into_bytes())),
                None => removed.push(abs),
            }
            checked_paths.push(rel);
        }
        for (rel_key, rel) in &seen_keys {
            let mut prefix = rel_key.as_str();
            while let Some((parent, _)) = prefix.rsplit_once('/') {
                if seen_keys.contains_key(parent) {
                    anyhow::bail!(
                        "proposed file collides with parent: {}",
                        repo.root.join(rel).display()
                    );
                }
                prefix = parent;
            }
        }
        for rel in &checked_paths {
            let mut prefix = rel.as_str();
            while let Some((parent, _)) = prefix.rsplit_once('/') {
                let parent_key = repo.rel_fs_key(parent)?;
                if let Some(previous) = dir_spellings.insert(parent_key, parent.to_owned())
                    && previous != parent
                {
                    anyhow::bail!(
                        "conflicting proposed directory spelling: {previous} vs {parent}"
                    );
                }
                prefix = parent;
            }
        }
        let analysis = analyze_proposed_edits(repo, store, ex, &writes, &removed)?;
        let diagnostics =
            findings_to_lsp_diagnostics(repo, &analysis.findings, &analysis.proposed_texts)?;
        let ok = analysis.findings.is_empty();
        let summary = if ok {
            format!("codemap check: ok ({} proposed files)", checked_paths.len())
        } else {
            let base = format_findings_summary("codemap check found problems:", &analysis.findings);
            match format_divert_context(&analysis.findings) {
                Some(divert) => bounded_text(&format!("{base}\n{divert}"), CONTEXT_LIMIT),
                None => base,
            }
        };
        let summary = if findings_only {
            summary
        } else {
            std::iter::once(summary)
                .chain(analysis.reviews)
                .collect::<Vec<_>>()
                .join("\n")
        };
        return Ok(CheckReport {
            ok,
            checked_paths,
            summary,
            diagnostics,
        });
    }

    let (check_paths, baseline_commit_id, deleted_paths) = if let Some(base_rev) = base {
        if !paths.is_empty() {
            anyhow::bail!("choose either --base or explicit working-tree paths");
        }
        let git = repo
            .open_git()?
            .ok_or_else(|| anyhow!("check --base requires a git repository"))?;
        let diff = project::diff_from_commit(&git, &repo.root, base_rev)?;
        let changed = diff
            .changed
            .iter()
            .map(|path| validated_check_path(repo, Path::new(path)))
            .collect::<Result<Vec<_>>>()?;
        let deleted = diff
            .deleted
            .iter()
            .map(|path| validated_check_path(repo, Path::new(path)))
            .collect::<Result<Vec<_>>>()?;
        (changed, Some(diff.base_commit), deleted)
    } else if paths.is_empty() {
        let selected = match repo.open_git()? {
            Some(git) => project::working_changes(&git)?,
            None => store
                .conn()
                .prepare("SELECT path FROM files WHERE lang IS NOT NULL ORDER BY path")?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?,
        };
        (selected, None, Vec::new())
    } else {
        let selected = paths
            .iter()
            .map(|path| validated_check_path(repo, Path::new(path)))
            .collect::<Result<Vec<_>>>()?;
        (selected, None, Vec::new())
    };
    let findings = analyze_working_tree_paths(
        repo,
        store.conn(),
        ex,
        &check_paths,
        baseline_commit_id,
        &deleted_paths,
    )?;
    let empty_texts = HashMap::new();
    let diagnostics = findings_to_lsp_diagnostics(repo, &findings, &empty_texts)?;
    let ok = findings.is_empty();
    let summary = if ok {
        format!("codemap check: ok ({} paths)", check_paths.len())
    } else {
        let base = format_findings_summary("codemap check found problems:", &findings);
        match format_divert_context(&findings) {
            Some(divert) => bounded_text(&format!("{base}\n{divert}"), CONTEXT_LIMIT),
            None => base,
        }
    };
    let summary = if findings_only {
        summary
    } else {
        std::iter::once(summary)
            .chain(indexed_reviews(repo, store.conn(), ex, &check_paths)?)
            .collect::<Vec<_>>()
            .join("\n")
    };
    Ok(CheckReport {
        ok,
        checked_paths: check_paths,
        summary,
        diagnostics,
    })
}
