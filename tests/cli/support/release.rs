use std::{path::Path, process::Command};

use anyhow::{Result, anyhow, bail};
use tempfile::TempDir;

use crate::support::codemap_bin;

pub fn release_target() -> Result<&'static str> {
    Ok(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        other => bail!("release.yml builds no archive for {other:?}"),
    })
}

pub struct FakeRelease {
    pub dir: TempDir,
    pub archive: String,
}

pub fn sha256_hex(path: &Path) -> Result<String> {
    let out = Command::new("sh")
        .args([
            "-c",
            "if command -v sha256sum >/dev/null 2>&1; then sha256sum \"$1\"; else shasum -a 256 \"$1\"; fi",
            "sh",
        ])
        .arg(path)
        .output()?;
    if !out.status.success() {
        bail!(
            "hashing {} failed: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let text = String::from_utf8(out.stdout)?;
    text.split_whitespace()
        .next()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("no SHA-256 in {text:?}"))
}

#[cfg(unix)]
pub fn copy_in_child_process(from: &Path, to: &Path) -> Result<()> {
    let out = Command::new("cp").arg(from).arg(to).output()?;
    if !out.status.success() {
        bail!(
            "cp {} {}: {}",
            from.display(),
            to.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

#[cfg(unix)]
pub fn copy_executable_with_mtime(
    from: &Path,
    to: &Path,
    modified: std::time::SystemTime,
) -> Result<()> {
    copy_in_child_process(from, to)?;
    std::fs::File::open(to)?.set_modified(modified)?;
    Ok(())
}

#[cfg(not(unix))]
pub fn copy_executable_with_mtime(
    from: &Path,
    to: &Path,
    modified: std::time::SystemTime,
) -> Result<()> {
    std::fs::copy(from, to)?;
    std::fs::File::options()
        .write(true)
        .open(to)?
        .set_modified(modified)?;
    Ok(())
}

pub fn fake_release() -> Result<FakeRelease> {
    let target = release_target()?;
    let dir = TempDir::new()?;
    let stage_name = format!("codemap-{target}");
    let stage = dir.path().join(&stage_name);
    std::fs::create_dir_all(&stage)?;
    let (exe, archive) = ("codemap", format!("{stage_name}.tar.gz"));
    std::fs::copy(codemap_bin(), stage.join(exe))?;
    let packed = Command::new("tar")
        .current_dir(dir.path())
        .args(["-czf", &archive, &stage_name])
        .output()?;
    if !packed.status.success() {
        bail!(
            "packing {archive} failed: {}",
            String::from_utf8_lossy(&packed.stderr)
        );
    }
    let sum = sha256_hex(&dir.path().join(&archive))?;
    std::fs::write(dir.path().join("SHA256SUMS"), format!("{sum}  {archive}\n"))?;
    Ok(FakeRelease { dir, archive })
}
