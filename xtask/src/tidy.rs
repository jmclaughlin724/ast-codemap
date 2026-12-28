mod hook_manifests;
mod hygiene;
mod js_ts_checks;
mod js_ts_policy;
mod python_policy;
mod release_manifests;
mod rust_policy;

use std::{path::Path, process::Command};

use anyhow::{Result, bail};
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct VersionedManifest {
    pub(super) version: String,
}

#[derive(Deserialize)]
pub(super) struct CargoLock {
    pub(super) package: Vec<CargoLockPackage>,
}

#[derive(Deserialize)]
pub(super) struct CargoLockPackage {
    pub(super) name: String,
    pub(super) version: String,
}

pub(super) fn crate_version(root: &Path) -> Result<String> {
    #[derive(Deserialize)]
    struct RootPkg {
        version: String,
    }
    #[derive(Deserialize)]
    struct RootManifest {
        package: RootPkg,
    }
    let manifest: RootManifest =
        toml::from_str(&std::fs::read_to_string(root.join("Cargo.toml"))?)?;
    Ok(manifest.package.version)
}

pub(super) fn git_live_files(
    root: &Path,
    args: &[&str],
) -> Result<std::collections::BTreeSet<String>> {
    let listed = Command::new("git").args(args).current_dir(root).output()?;
    if !listed.status.success() {
        bail!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&listed.stderr)
        );
    }
    let deleted_out = Command::new("git")
        .args(["ls-files", "-d", "-z"])
        .current_dir(root)
        .output()?;
    if !deleted_out.status.success() {
        bail!(
            "git ls-files -d -z failed: {}",
            String::from_utf8_lossy(&deleted_out.stderr)
        );
    }
    let deleted: std::collections::BTreeSet<String> = String::from_utf8(deleted_out.stdout)?
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect();
    Ok(String::from_utf8(listed.stdout)?
        .split('\0')
        .filter(|path| !path.is_empty() && !deleted.contains(*path))
        .map(str::to_string)
        .collect())
}
