use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
};

use oxc_resolver::{FileMetadata, FileSystem, FileSystemOs, ResolveError};

use super::OverlayFs;
use crate::repo::fs_identity::{fs_capabilities, fs_key_path};

impl OverlayFs {
    pub fn with_files(root: &Path, proposed: &[(PathBuf, Vec<u8>)], removed: &[PathBuf]) -> Self {
        let caps = fs_capabilities(root).unwrap_or_default();
        let root_key = fs_key_path(root, caps);
        let mut files: HashMap<PathBuf, (PathBuf, Vec<u8>)> =
            HashMap::with_capacity(proposed.len());
        for (path, bytes) in proposed {
            files.insert(fs_key_path(path, caps), (path.clone(), bytes.clone()));
        }
        let mut removed_keys: HashSet<PathBuf> =
            removed.iter().map(|path| fs_key_path(path, caps)).collect();
        for key in files.keys() {
            removed_keys.remove(key);
        }
        let mut directories = HashMap::new();
        for (path, _) in files.values() {
            for ancestor in path.ancestors().skip(1) {
                let anc_key = fs_key_path(ancestor, caps);
                if !anc_key.starts_with(&root_key) {
                    break;
                }
                directories.insert(anc_key, ancestor.to_path_buf());
            }
        }
        OverlayFs {
            root_key,
            caps,
            files,
            directories,
            removed: removed_keys,
        }
    }

    fn key(&self, path: &Path) -> PathBuf {
        fs_key_path(path, self.caps)
    }

    fn not_found(path: &Path) -> io::Error {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is removed from the proposed overlay", path.display()),
        )
    }

    fn overlay_metadata(&self, path: &Path) -> io::Result<Option<FileMetadata>> {
        let key = self.key(path);
        if self.removed.contains(&key) {
            return Err(Self::not_found(path));
        }
        if self.files.contains_key(&key) {
            return Ok(Some(FileMetadata::new(true, false, false)));
        }
        if self.directories.contains_key(&key) {
            return Ok(Some(FileMetadata::new(false, true, false)));
        }
        Ok(None)
    }
}

impl FileSystem for OverlayFs {
    fn new() -> Self {
        OverlayFs::default()
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let key = self.key(path);
        if self.removed.contains(&key) {
            return Err(Self::not_found(path));
        }
        if let Some((_, bytes)) = self.files.get(&key) {
            return Ok(bytes.clone());
        }
        FileSystemOs.read(path)
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        FileSystemOs::validate_string(self.read(path)?)
    }

    fn metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        match self.overlay_metadata(path)? {
            Some(metadata) => Ok(metadata),
            None => FileSystemOs::metadata(path),
        }
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        match self.overlay_metadata(path)? {
            Some(metadata) => Ok(metadata),
            None => FileSystemOs::symlink_metadata(path),
        }
    }

    fn read_link(&self, path: &Path) -> Result<PathBuf, ResolveError> {
        let key = self.key(path);
        if self.files.contains_key(&key) || self.removed.contains(&key) {
            return Err(ResolveError::PathNotSupported(path.to_path_buf()));
        }
        FileSystemOs.read_link(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        let key = self.key(path);
        if key.starts_with(&self.root_key) {
            if let Some((actual, _)) = self.files.get(&key) {
                return Ok(actual.clone());
            }
            if let Some(actual) = self.directories.get(&key) {
                return Ok(actual.clone());
            }
        }
        if self.removed.contains(&key) {
            return Err(Self::not_found(path));
        }
        FileSystemOs::canonicalize(path)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use anyhow::{Result, bail};
    use oxc_resolver::FileSystem;

    use crate::lang::js::OverlayFs;

    #[test]
    fn overlay_disk_fallback_preserves_symlink_metadata() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let target = temp.path().join("target.ts");
        let link = temp.path().join("link.ts");
        std::fs::write(&target, "export const target = 1;\n")?;
        std::os::unix::fs::symlink(&target, &link)?;
        let overlay = OverlayFs::with_files(temp.path(), &[], &[]);
        let followed = overlay.metadata(&link)?;
        let unfollowed = overlay.symlink_metadata(&link)?;
        if !followed.is_file()
            || followed.is_symlink()
            || unfollowed.is_file()
            || !unfollowed.is_symlink()
        {
            bail!(
                "unexpected link metadata: followed file={} symlink={}, no-follow file={} symlink={}",
                followed.is_file(),
                followed.is_symlink(),
                unfollowed.is_file(),
                unfollowed.is_symlink()
            );
        }
        Ok(())
    }
}
