use std::{
    collections::BTreeSet,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::{
    generated::antigravity_hooks::AntigravityCommonInput,
    store::{Store, delete_meta, get_meta, set_meta},
};

use super::{CONTEXT_LIMIT, Configured, bounded_text, configured, parse};

#[derive(Default, Serialize, Deserialize)]
pub struct AntigravityPreInvocationState {
    pub last_initial_num_steps: Option<f64>,
    pub last_head: Option<String>,
    pub last_config_stamp: Option<String>,
    pub last_session_briefing_injected: bool,
    pub last_user_input_hash: Option<String>,
    pub last_invalid_config_hash: Option<String>,
    #[serde(default)]
    pub last_missing_workspace_hash: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceResolution {
    Empty,
    Active {
        cwd: PathBuf,
        missing_roots: Vec<PathBuf>,
    },
    AllMissing {
        missing_roots: Vec<PathBuf>,
    },
}

impl WorkspaceResolution {
    pub fn active_cwd(&self) -> Option<&Path> {
        match self {
            WorkspaceResolution::Active { cwd, .. } => Some(cwd.as_path()),
            WorkspaceResolution::Empty | WorkspaceResolution::AllMissing { .. } => None,
        }
    }
}

static ATOMIC_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn resolve_antigravity_workspace(
    cwd: &str,
    workspace_paths: &[String],
) -> Result<WorkspaceResolution> {
    let mut seen = BTreeSet::new();
    let mut candidates = Vec::new();
    for raw in std::iter::once(cwd).chain(workspace_paths.iter().map(String::as_str)) {
        if !raw.is_empty() && seen.insert(raw) {
            candidates.push(raw);
        }
    }
    if candidates.is_empty() {
        return Ok(WorkspaceResolution::Empty);
    }
    let mut active: Option<PathBuf> = None;
    let mut missing_roots = Vec::new();
    for raw in candidates {
        let path = Path::new(raw);
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_dir() => {
                if active.is_none() {
                    active = Some(path.to_path_buf());
                }
            }
            Ok(_) => bail!("workspace path {} is not a directory", path.display()),
            Err(err) if err.kind() == ErrorKind::NotFound => {
                missing_roots.push(path.to_path_buf());
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("inspecting workspace {}", path.display()));
            }
        }
    }
    match active {
        Some(cwd) => Ok(WorkspaceResolution::Active { cwd, missing_roots }),
        None => Ok(WorkspaceResolution::AllMissing { missing_roots }),
    }
}

pub fn antigravity_pre_invocation_file(artifact_dir: Option<&str>) -> Option<PathBuf> {
    let dir = artifact_dir.filter(|s| !s.is_empty())?;
    Some(
        Path::new(dir)
            .join("scratch")
            .join("codemap-pre-invocation.json"),
    )
}

fn antigravity_pre_invocation_meta_key(conversation_id: Option<&str>) -> String {
    format!(
        "antigravity_pre_invocation:{}",
        conversation_id
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
    )
}

fn antigravity_pending_file(
    artifact_dir: Option<&str>,
    conversation_id: Option<&str>,
    workspace: Option<&Path>,
) -> Result<Option<PathBuf>> {
    let Some(dir) = artifact_dir.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let scope = match workspace {
        Some(path) => Some(crate::repo::config_file(path)?.unwrap_or(dunce::canonicalize(path)?)),
        None => None,
    };
    let key = blake3::hash(&serde_json::to_vec(&(conversation_id, scope))?).to_hex();
    Ok(Some(
        Path::new(dir)
            .join("scratch")
            .join(format!("codemap-post-edit-{key}.txt")),
    ))
}

fn antigravity_pending_meta_key(conversation_id: Option<&str>) -> String {
    format!(
        "antigravity_post_edit:{}",
        conversation_id
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
    )
}

fn lock_antigravity_file(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let lock_path = path.with_extension("lock");
    let lock = std::fs::File::create(&lock_path)
        .with_context(|| format!("creating {}", lock_path.display()))?;
    lock.lock()
        .with_context(|| format!("locking {}", lock_path.display()))?;
    Ok(lock)
}

pub fn load_pre_invocation_state(
    artifact_dir: Option<&str>,
    conversation_id: Option<&str>,
    store: Option<&Store>,
) -> Result<AntigravityPreInvocationState> {
    if let Some(path) = antigravity_pre_invocation_file(artifact_dir) {
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => bail!("state path {} is not a regular file", path.display()),
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return Ok(AntigravityPreInvocationState::default());
            }
            Err(err) => {
                return Err(err).with_context(|| format!("inspecting {}", path.display()));
            }
        }
        let _lock = lock_antigravity_file(&path)?;
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Ok(AntigravityPreInvocationState::default());
            }
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        return serde_json::from_str(&content)
            .with_context(|| format!("parsing {}", path.display()));
    }
    if let Some(store) = store {
        let key = antigravity_pre_invocation_meta_key(conversation_id);
        if let Some(raw) = get_meta(store.conn(), &key)? {
            return serde_json::from_str(&raw).with_context(|| format!("parsing meta key {key}"));
        }
    }
    Ok(AntigravityPreInvocationState::default())
}

pub fn save_pre_invocation_state(
    artifact_dir: Option<&str>,
    conversation_id: Option<&str>,
    store: Option<&mut Store>,
    state: &AntigravityPreInvocationState,
) -> Result<()> {
    let encoded = serde_json::to_string(state)?;
    if let Some(path) = antigravity_pre_invocation_file(artifact_dir) {
        let _lock = lock_antigravity_file(&path)?;
        let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = path.with_extension(format!("tmp.{}.{seq}.json", std::process::id()));
        let mut file = std::fs::File::create(&tmp_path)
            .with_context(|| format!("creating {}", tmp_path.display()))?;
        file.write_all(encoded.as_bytes())
            .with_context(|| format!("writing {}", tmp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("flushing {}", tmp_path.display()))?;
        drop(file);
        std::fs::rename(&tmp_path, &path).with_context(|| {
            format!(
                "atomically replacing {} from {}",
                path.display(),
                tmp_path.display()
            )
        })?;
        return Ok(());
    }
    if let Some(store) = store {
        let key = antigravity_pre_invocation_meta_key(conversation_id);
        store.write(|tx| set_meta(tx, &key, &encoded))?;
    }
    Ok(())
}

pub fn queue_diagnostic(
    artifact_dir: Option<&str>,
    conversation_id: Option<&str>,
    workspace: Option<&Path>,
    store: Option<&mut Store>,
    text: &str,
) -> Result<()> {
    if let Some(path) = antigravity_pending_file(artifact_dir, conversation_id, workspace)? {
        let _lock = lock_antigravity_file(&path)?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        writeln!(file, "{text}")?;
        file.flush()?;
        return Ok(());
    }
    if let Some(store) = store {
        let key = antigravity_pending_meta_key(conversation_id);
        store.write(|tx| {
            let existing = get_meta(tx, &key)?;
            let combined = match existing {
                Some(prev) if !prev.is_empty() => format!("{prev}\n{text}"),
                _ => text.to_string(),
            };
            set_meta(tx, &key, &combined)
        })?;
    }
    Ok(())
}

pub fn drain_diagnostics(
    active_cwd: Option<&Path>,
    workspace_paths: &[String],
    artifact_dir: Option<&str>,
    conversation_id: Option<&str>,
) -> Result<Option<String>> {
    let mut parts = Vec::new();
    let mut queues = BTreeSet::new();
    for dir in std::iter::once(active_cwd).chain(workspace_paths.iter().map(|s| Some(Path::new(s))))
    {
        if let Some(path) = dir
            && (path.as_os_str().is_empty() || !path.try_exists()?)
        {
            continue;
        }
        if let Some(path) = antigravity_pending_file(artifact_dir, conversation_id, dir)? {
            queues.insert((true, path));
        } else if let Some(path) = dir
            && let Some(db) = crate::repo::discover_existing_db(path)?
        {
            queues.insert((false, db));
        }
    }
    if queues.is_empty()
        && let Some(path) = antigravity_pending_file(artifact_dir, conversation_id, None)?
    {
        queues.insert((true, path));
    }
    for (artifact, path) in queues {
        if artifact {
            match std::fs::metadata(&path) {
                Ok(meta) if meta.is_file() => {
                    let _lock = lock_antigravity_file(&path)?;
                    let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
                    let drain_path =
                        path.with_extension(format!("drain.{}.{seq}.txt", std::process::id()));
                    match std::fs::rename(&path, &drain_path) {
                        Ok(()) => {
                            let content = std::fs::read_to_string(&drain_path)?;
                            if let Err(err) = std::fs::remove_file(&drain_path)
                                && err.kind() != ErrorKind::NotFound
                            {
                                return Err(err)
                                    .with_context(|| format!("removing {}", drain_path.display()));
                            }
                            let trimmed = content.trim();
                            if !trimmed.is_empty() {
                                parts.push(trimmed.to_string());
                            }
                        }
                        Err(err) if err.kind() == ErrorKind::NotFound => {}
                        Err(err) => {
                            return Err(err)
                                .with_context(|| format!("draining {}", path.display()));
                        }
                    }
                }
                Ok(_) => bail!(
                    "pending queue path {} is not a regular file",
                    path.display()
                ),
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(err).with_context(|| format!("inspecting {}", path.display()));
                }
            }
        } else {
            let key = antigravity_pending_meta_key(conversation_id);
            let mut store = Store::open(&path)?;
            let stored = store.write(|tx| {
                let existing = get_meta(tx, &key)?;
                if existing.is_some() {
                    delete_meta(tx, &key)?;
                }
                Ok(existing)
            })?;
            if let Some(text) = stored {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_string());
                }
            }
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(bounded_text(&parts.join("\n"), CONTEXT_LIMIT)))
}

pub fn queue_hook_error(raw_ok: Option<&str>, msg: &str) -> Result<()> {
    let Some(raw) = raw_ok else {
        return Ok(());
    };
    let env = parse::<AntigravityCommonInput>(raw)?;
    let resolution = resolve_antigravity_workspace(&env.cwd, &env.workspace_paths)?;
    let mut store = if env
        .artifact_directory_path
        .as_deref()
        .is_some_and(|s| !s.is_empty())
    {
        None
    } else if let Some(cwd) = resolution.active_cwd() {
        match configured(cwd)? {
            Configured::Repo(repo) => Some(Store::open(&repo.db_path)?),
            Configured::InvalidConfig { .. } => crate::repo::discover_writable_db(cwd)?
                .map(|db| Store::open(&db))
                .transpose()?,
            Configured::None => None,
        }
    } else {
        None
    };
    queue_diagnostic(
        env.artifact_directory_path.as_deref(),
        env.conversation_id.as_deref(),
        resolution.active_cwd(),
        store.as_mut(),
        msg,
    )
}

#[cfg(test)]
mod tests {
    use anyhow::{Result, bail};

    use super::{drain_diagnostics, queue_diagnostic};

    #[test]
    fn antigravity_drain_is_atomic_under_concurrent_append() -> Result<()> {
        let dir = tempfile::TempDir::new()?;
        let art = dir
            .path()
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("tempdir not utf-8"))?
            .to_string();
        let writers = 4usize;
        let per_writer = 25usize;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| -> Result<()> {
            for w in 0..writers {
                let art_w = art.clone();
                s.spawn(move || -> Result<()> {
                    for i in 0..per_writer {
                        queue_diagnostic(
                            Some(&art_w),
                            Some("c"),
                            None,
                            None,
                            &format!("w{w}-i{i}"),
                        )?;
                    }
                    Ok(())
                });
            }
            let art_r = art.clone();
            let drainer = s.spawn(move || -> Result<Vec<String>> {
                let mut seen = Vec::new();
                for _ in 0..50 {
                    if let Some(chunk) = drain_diagnostics(None, &[], Some(&art_r), Some("c"))? {
                        seen.extend(chunk.lines().map(str::to_string));
                    }
                    std::thread::yield_now();
                }
                Ok(seen)
            });
            let partial = drainer
                .join()
                .map_err(|_| anyhow::anyhow!("drainer panicked"))??;
            tx.send(partial)?;
            Ok(())
        })?;
        let mut collected = rx.recv()?;
        if let Some(rest) = drain_diagnostics(None, &[], Some(&art), Some("c"))? {
            collected.extend(rest.lines().map(str::to_string));
        }
        let unique: std::collections::BTreeSet<String> = collected.iter().cloned().collect();
        if unique.len() != writers * per_writer || collected.len() != writers * per_writer {
            bail!(
                "atomic drain lost or duplicated lines: got {} ({} unique), want {}",
                collected.len(),
                unique.len(),
                writers * per_writer
            );
        }
        Ok(())
    }
}
