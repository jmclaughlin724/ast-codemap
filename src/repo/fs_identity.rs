use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use anyhow::{Context, Result};
use icu_normalizer::ComposingNormalizerBorrowed;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FsCapabilities {
    pub ignore_case: bool,
    pub precompose_unicode: bool,
}

impl Default for FsCapabilities {
    fn default() -> Self {
        Self {
            ignore_case: true,
            precompose_unicode: true,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct EntryIdentity {
    pub resolved: PathBuf,
    pub key: PathBuf,
    pub non_dir_ancestor: bool,
}

fn swap_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_lowercase() {
            out.extend(ch.to_uppercase());
        } else if ch.is_uppercase() {
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn fs_capabilities(existing_dir: &Path) -> Result<FsCapabilities> {
    static CACHE: OnceLock<Mutex<HashMap<u64, FsCapabilities>>> = OnceLock::new();
    let dir_meta = fs::symlink_metadata(existing_dir)
        .with_context(|| format!("inspecting {}", existing_dir.display()))?;
    let target_dev = dir_meta.dev();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(caps) = guard.get(&target_dev)
    {
        return Ok(*caps);
    }
    let mut probed = None;
    for cur in existing_dir.ancestors() {
        let cur_meta = match fs::symlink_metadata(cur) {
            Ok(meta) => meta,
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::NotFound | ErrorKind::PermissionDenied
                ) =>
            {
                break;
            }
            Err(err) => return Err(err).with_context(|| format!("inspecting {}", cur.display())),
        };
        if cur_meta.dev() != target_dev {
            break;
        }
        if let Ok(entries) = fs::read_dir(cur) {
            for entry in entries {
                let Ok(entry) = entry else {
                    continue;
                };
                let name = entry.file_name();
                let Some(text) = name.to_str() else {
                    continue;
                };
                let swapped = swap_case(text);
                if swapped == text {
                    continue;
                }
                let m1 = match fs::symlink_metadata(cur.join(&name)) {
                    Ok(meta) => meta,
                    Err(err)
                        if matches!(
                            err.kind(),
                            ErrorKind::NotFound | ErrorKind::PermissionDenied
                        ) =>
                    {
                        continue;
                    }
                    Err(err) => {
                        return Err(err)
                            .with_context(|| format!("inspecting {}", cur.join(&name).display()));
                    }
                };
                match fs::symlink_metadata(cur.join(&swapped)) {
                    Ok(m2) => {
                        probed = Some(FsCapabilities {
                            ignore_case: (m1.dev(), m1.ino()) == (m2.dev(), m2.ino()),
                            precompose_unicode: true,
                        });
                        break;
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        probed = Some(FsCapabilities {
                            ignore_case: false,
                            precompose_unicode: true,
                        });
                        break;
                    }
                    Err(err) if err.kind() == ErrorKind::PermissionDenied => continue,
                    Err(err) => {
                        return Err(err).with_context(|| {
                            format!("inspecting {}", cur.join(&swapped).display())
                        });
                    }
                }
            }
        }
        if probed.is_some() {
            break;
        }
        if let Some(parent) = cur.parent()
            && let Some(name) = cur.file_name().and_then(|n| n.to_str())
        {
            let swapped = swap_case(name);
            if swapped != name
                && let Ok(parent_meta) = fs::symlink_metadata(parent)
                && parent_meta.dev() == target_dev
            {
                match fs::symlink_metadata(parent.join(&swapped)) {
                    Ok(m2) => {
                        probed = Some(FsCapabilities {
                            ignore_case: (cur_meta.dev(), cur_meta.ino()) == (m2.dev(), m2.ino()),
                            precompose_unicode: true,
                        });
                        break;
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        probed = Some(FsCapabilities {
                            ignore_case: false,
                            precompose_unicode: true,
                        });
                        break;
                    }
                    Err(err) if err.kind() == ErrorKind::PermissionDenied => {}
                    Err(err) => {
                        return Err(err).with_context(|| {
                            format!("inspecting {}", parent.join(&swapped).display())
                        });
                    }
                }
            }
        }
    }
    let caps = probed.unwrap_or_default();
    if let Ok(mut guard) = cache.lock() {
        guard.insert(target_dev, caps);
    }
    Ok(caps)
}

pub(crate) fn normalize_fs_segment(segment: &str, caps: FsCapabilities) -> String {
    if caps.precompose_unicode {
        let nfc = ComposingNormalizerBorrowed::new_nfc().normalize(segment);
        if caps.ignore_case {
            nfc.to_lowercase()
        } else {
            nfc.into_owned()
        }
    } else if caps.ignore_case {
        segment.to_lowercase()
    } else {
        segment.to_owned()
    }
}

pub(crate) fn fs_key_path(path: &Path, caps: FsCapabilities) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(os) => match os.to_str() {
                Some(text) => out.push(OsString::from(normalize_fs_segment(text, caps))),
                None => out.push(os),
            },
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(crate) fn entry_identity(path: &Path) -> Result<EntryIdentity> {
    let mut current = path;
    let mut missing = Vec::new();
    let (mut resolved, caps, non_dir_ancestor) = loop {
        match fs::symlink_metadata(current) {
            Ok(meta) if missing.is_empty() && meta.is_symlink() => {
                let parent = current.parent().context("missing link parent")?;
                let name = current.file_name().context("missing link name")?;
                let canon_parent = dunce::canonicalize(parent)
                    .with_context(|| format!("resolving {}", parent.display()))?;
                let caps = fs_capabilities(&canon_parent)?;
                break (canon_parent.join(name), caps, false);
            }
            Ok(meta) => {
                let non_dir = !missing.is_empty() && !meta.is_dir();
                let canon = dunce::canonicalize(current)
                    .with_context(|| format!("resolving {}", current.display()))?;
                let caps_dir = if meta.is_dir() {
                    canon.as_path()
                } else {
                    canon.parent().unwrap_or(canon.as_path())
                };
                let caps = fs_capabilities(caps_dir)?;
                break (canon, caps, non_dir);
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                missing.push(
                    current
                        .file_name()
                        .with_context(|| format!("unresolved path {}", path.display()))?,
                );
                current = current.parent().context("missing parent directory")?;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("resolving {}", current.display()));
            }
        }
    };
    resolved.extend(missing.into_iter().rev());
    let key = fs_key_path(&resolved, caps);
    Ok(EntryIdentity {
        resolved,
        key,
        non_dir_ancestor,
    })
}

pub(crate) fn entry_path(path: &Path) -> Result<PathBuf> {
    Ok(entry_identity(path)?.resolved)
}
