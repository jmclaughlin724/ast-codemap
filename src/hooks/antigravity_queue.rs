use std::{
    collections::BTreeSet,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    generated::antigravity_hooks::{
        AntigravityCommonInput, AntigravityPostToolUseInput, AntigravityPreToolUseInput,
    },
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

pub fn antigravity_pending_file(artifact_dir: Option<&str>) -> Option<PathBuf> {
    let dir = artifact_dir.filter(|s| !s.is_empty())?;
    Some(Path::new(dir).join("scratch").join("codemap-post-edit.txt"))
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
    store: Option<&mut Store>,
    text: &str,
) -> Result<()> {
    if let Some(path) = antigravity_pending_file(artifact_dir) {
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
    artifact_dir: Option<&str>,
    conversation_id: Option<&str>,
) -> Result<Option<String>> {
    let mut parts = Vec::new();
    if let Some(path) = antigravity_pending_file(artifact_dir) {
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
                        return Err(err).with_context(|| format!("draining {}", path.display()));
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
    } else if let Some(dir) = active_cwd
        && let Some(db_path) = crate::repo::discover_existing_db(dir)?
    {
        let key = antigravity_pending_meta_key(conversation_id);
        let mut store = Store::open(&db_path)?;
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
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(bounded_text(&parts.join("\n"), CONTEXT_LIMIT)))
}

pub struct AntigravityEnvelope {
    pub cwd: String,
    pub workspace_paths: Vec<String>,
    pub artifact_directory_path: Option<String>,
    pub conversation_id: Option<String>,
}

pub trait AntigravityHookEnvelope {
    fn envelope(&self) -> AntigravityEnvelope;
}

impl AntigravityHookEnvelope for AntigravityPreToolUseInput {
    fn envelope(&self) -> AntigravityEnvelope {
        AntigravityEnvelope {
            cwd: self.cwd.clone(),
            workspace_paths: self.workspace_paths.clone(),
            artifact_directory_path: self.artifact_directory_path.clone(),
            conversation_id: self.conversation_id.clone(),
        }
    }
}

impl AntigravityHookEnvelope for AntigravityPostToolUseInput {
    fn envelope(&self) -> AntigravityEnvelope {
        AntigravityEnvelope {
            cwd: self.cwd.clone(),
            workspace_paths: self.workspace_paths.clone(),
            artifact_directory_path: self.artifact_directory_path.clone(),
            conversation_id: self.conversation_id.clone(),
        }
    }
}

pub fn queue_hook_error<T: DeserializeOwned + AntigravityHookEnvelope>(
    raw_ok: Option<&str>,
    msg: &str,
) -> Result<()> {
    let Some(raw) = raw_ok else {
        return Ok(());
    };
    let env = match parse::<T>(raw) {
        Ok(input) => input.envelope(),
        Err(_) => {
            let common = parse::<AntigravityCommonInput>(raw)?;
            AntigravityEnvelope {
                cwd: common.cwd,
                workspace_paths: common.workspace_paths,
                artifact_directory_path: common.artifact_directory_path,
                conversation_id: common.conversation_id,
            }
        }
    };
    let mut store = if antigravity_pending_file(env.artifact_directory_path.as_deref()).is_some() {
        None
    } else if let WorkspaceResolution::Active { cwd, .. } =
        resolve_antigravity_workspace(&env.cwd, &env.workspace_paths)?
    {
        match configured(&cwd)? {
            Configured::Repo(repo) => Some(Store::open(&repo.db_path)?),
            Configured::InvalidConfig { .. } => crate::repo::discover_writable_db(&cwd)?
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
        store.as_mut(),
        msg,
    )
}
