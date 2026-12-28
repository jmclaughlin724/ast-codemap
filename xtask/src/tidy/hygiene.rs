use std::process::Command;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::{CargoLock, git_live_files};
use crate::repo_root;

#[test]
fn no_private_host_paths_or_local_plans_in_tracked_files() -> Result<()> {
    let root = repo_root()?;
    let live_files = git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    let needles = [
        (concat!("/", "Users/"), true),
        (concat!("/", "home/"), true),
        (concat!("C:\\", "Users\\"), false),
    ];
    let has_host_path = |line: &str, needle: &str, posix_root: bool| -> bool {
        line.match_indices(needle).any(|(pos, _)| {
            if !posix_root || pos == 0 {
                return true;
            }
            let prev = line.as_bytes().get(pos.saturating_sub(1)).copied();
            !matches!(
                prev,
                Some(b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'-' | b'.')
            )
        })
    };
    if !has_host_path(
        concat!("path=\"/", "Users/alice/repo\""),
        needles[0].0,
        true,
    ) || !has_host_path(concat!("file:///", "home/bob/repo"), needles[1].0, true)
        || has_host_path(
            concat!(
                "\"public/app/features/",
                "home/AlertsIncidents/shiftTiming.ts\""
            ),
            needles[1].0,
            true,
        )
        || has_host_path(
            concat!(
                "\"public/app/features/admin/",
                "Users/UsersTable.test.tsx\""
            ),
            needles[0].0,
            true,
        )
    {
        bail!("host-path boundary matcher self-check failed");
    }
    let mut violations = Vec::new();
    for rel in &live_files {
        if rel.starts_with(".claude/plans/") {
            violations.push(format!("{rel}: local plan file must not be tracked"));
            continue;
        }
        let full = root.join(rel);
        if !full.is_file() {
            continue;
        }
        let bytes = std::fs::read(&full)?;
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        for (idx, line) in text.lines().enumerate() {
            for (needle, posix_root) in needles {
                if has_host_path(line, needle, posix_root) {
                    violations.push(format!(
                        "{rel}:{}: private host path marker {needle:?}",
                        idx + 1
                    ));
                }
            }
        }
    }
    if !violations.is_empty() {
        bail!(
            "private host paths or tracked local plans found:\n{}",
            violations.join("\n")
        );
    }
    Ok(())
}

#[test]
fn plugin_launchers_are_tracked_as_executable() -> Result<()> {
    let root = repo_root()?;
    let stage = Command::new("git")
        .args(["ls-files", "--stage", "-z"])
        .current_dir(root)
        .output()?;
    if !stage.status.success() {
        bail!("git ls-files --stage failed");
    }
    let mut launchers = 0usize;
    for record in String::from_utf8(stage.stdout)?.split('\0') {
        let Some((meta, path)) = record.split_once('\t') else {
            continue;
        };
        if !path.ends_with("/ast-codemap/scripts/codemap") {
            continue;
        }
        launchers += 1;
        if !meta.starts_with("100755 ") {
            bail!("{path}: expected git mode 100755, got {meta:?}");
        }
    }
    if launchers != 4 {
        bail!("expected four tracked plugin launchers, found {launchers}");
    }
    Ok(())
}

#[test]
fn fuzz_and_xtask_manifests_follow_the_root_crate() -> Result<()> {
    #[derive(Deserialize)]
    struct Workspace {
        lints: Option<toml::Value>,
    }
    #[derive(Deserialize)]
    struct Package {
        version: String,
        #[serde(rename = "rust-version")]
        rust_version: String,
    }
    #[derive(Deserialize)]
    struct Manifest {
        package: Package,
        workspace: Option<Workspace>,
        lints: Option<toml::Value>,
    }
    let root = repo_root()?;
    let read = |rel: &str| -> Result<Manifest> {
        Ok(toml::from_str(&std::fs::read_to_string(root.join(rel))?)?)
    };
    let main = read("Cargo.toml")?;
    let fuzz = read("fuzz/Cargo.toml")?;
    let xtask = read("xtask/Cargo.toml")?;
    for (rel, manifest) in [("fuzz/Cargo.toml", &fuzz), ("xtask/Cargo.toml", &xtask)] {
        if manifest.package.rust_version != main.package.rust_version {
            bail!("{rel} rust-version differs from the root crate");
        }
    }
    let workspace_lints = main.workspace.and_then(|workspace| workspace.lints);
    if workspace_lints.is_none() || fuzz.lints != workspace_lints {
        bail!("fuzz/Cargo.toml [lints] must match root [workspace.lints]");
    }
    let lock: CargoLock = toml::from_str(&std::fs::read_to_string(root.join("fuzz/Cargo.lock"))?)?;
    if !lock
        .package
        .iter()
        .any(|p| p.name == "ast-codemap" && p.version == main.package.version)
    {
        bail!("fuzz/Cargo.lock does not record the root crate version");
    }
    Ok(())
}
