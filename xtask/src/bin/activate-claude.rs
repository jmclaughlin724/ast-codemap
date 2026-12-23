use anyhow::{Context, Result, bail, ensure};
use data_encoding::HEXLOWER;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use xtask::repo_root;

fn digest(path: &Path) -> Result<String> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "not a regular file: {}",
        path.display()
    );
    Ok(HEXLOWER.encode(&Sha256::digest(fs::read(path)?)))
}

fn cargo(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO"));
    command.current_dir(root).stderr(Stdio::inherit());
    command
}

fn build(root: &Path) -> Result<PathBuf> {
    let output = cargo(root)
        .args([
            "build",
            "--quiet",
            "--locked",
            "--release",
            "--bin",
            "codemap",
            "--message-format=json-render-diagnostics",
        ])
        .output()?;
    ensure!(
        output.status.success(),
        "locked release build failed: {}",
        output.status
    );
    let mut binary = None;
    for line in std::str::from_utf8(&output.stdout)?.lines() {
        let message: Value = serde_json::from_str(line)?;
        if message["reason"] == "compiler-artifact"
            && message["target"]["name"] == "codemap"
            && let Some(path) = message["executable"].as_str()
        {
            ensure!(binary.is_none(), "ambiguous codemap build output");
            binary = Some(PathBuf::from(path));
        }
    }
    binary.context("Cargo reported no codemap executable")
}

#[cfg(target_os = "macos")]
#[path = "activate-claude/watch.rs"]
mod watch;

const VERIFICATION_INPUTS: &[&str] = &[
    "claude/ast-codemap/.claude-plugin/plugin.json",
    "claude/ast-codemap/scripts/codemap",
    "claude/ast-codemap/hooks/hooks.json",
    "tests/cli/main.rs",
    "tests/cli/launcher.rs",
    "tests/cli/support.rs",
    "tests/cli/support/hook_input.rs",
    "tests/cli/support/mcp.rs",
    "tests/cli/support/release.rs",
    "xtask/src/bin/activate-claude.rs",
];

fn verification_inputs(root: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    for path in VERIFICATION_INPUTS {
        hash.update(digest(&root.join(path))?);
    }
    Ok(HEXLOWER.encode(&hash.finalize()))
}

fn verify(root: &Path, inputs: &str, candidate: &Path, sha: &str) -> Result<()> {
    let output = cargo(root)
        .args([
            "test",
            "--locked",
            "--test",
            "cli",
            "launcher::local_claude_activation",
            "--",
            "--exact",
            "--show-output",
        ])
        .env("CODEMAP_TEST_BINARY", candidate)
        .output()?;
    let report = String::from_utf8(output.stdout)?;
    eprint!("{report}");
    let receipt = format!("verified local Claude executable sha256:{sha}");
    ensure!(
        output.status.success() && report.lines().any(|line| line == receipt),
        "missing successful launcher and MCP verification for {sha}"
    );
    ensure!(
        digest(&build(root)?)? == sha && inputs == verification_inputs(root)?,
        "build changed during verification; run activation again"
    );
    Ok(())
}

fn activate(
    scripts: &Path,
    source: &Path,
    check: bool,
    verify_candidate: impl FnOnce(&Path, &str) -> Result<()>,
) -> Result<String> {
    let active = scripts.join("codemap-bin");
    let previous = match fs::read_link(&active) {
        Ok(link) => {
            let hash = link
                .to_str()
                .and_then(|s| s.strip_prefix("codemap-bin-"))
                .context("refusing to replace an unmanaged staged link")?;
            ensure!(
                hash.len() == 64 && HEXLOWER.decode(hash.as_bytes()).is_ok(),
                "invalid staged link"
            );
            Some(link)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Err(err) => {
            return Err(err)
                .context("cannot inspect staged link; refusing to replace a standalone binary");
        }
    };
    let sha = digest(source)?;
    let name = PathBuf::from(format!("codemap-bin-{sha}"));
    let artifact = scripts.join(&name);
    if check {
        ensure!(
            previous.as_ref() == Some(&name) && digest(&artifact)? == sha,
            "local Claude activation is absent or stale; rerun without --check"
        );
        verify_candidate(&artifact, &sha)?;
        ensure!(
            digest(&artifact)? == sha && fs::read_link(active)? == name,
            "activation changed during verification"
        );
    } else {
        let work = tempfile::Builder::new()
            .prefix("codemap-bin-")
            .tempdir_in(scripts)?;
        let candidate = work.path().join("codemap");
        fs::copy(source, &candidate)?;
        ensure!(
            digest(&candidate)? == sha,
            "release build changed while staging"
        );
        verify_candidate(&candidate, &sha)?;
        ensure!(
            digest(&candidate)? == sha,
            "candidate changed during verification"
        );
        let next = work.path().join("next");
        symlink(name, &next)?;
        fs::rename(candidate, artifact)?;
        fs::rename(next, active)?;
    }
    Ok(sha)
}

fn sync(
    scripts: &Path,
    source: &Path,
    inputs: &str,
    verify_candidate: impl FnOnce(&Path, &str) -> Result<()>,
) -> Result<Option<String>> {
    use std::os::unix::fs::PermissionsExt;
    let receipt = source.with_file_name(".activate-claude.verified");
    let sha = digest(source)?;
    let name = PathBuf::from(format!("codemap-bin-{sha}"));
    let active = scripts.join("codemap-bin");
    let artifact = scripts.join(&name);
    let selected = active.is_symlink()
        && fs::read_link(&active)? == name
        && artifact.try_exists()?
        && artifact.metadata()?.permissions().mode() & 0o100 != 0
        && digest(&artifact)? == sha;
    let expected = format!("{sha} {inputs}\n");
    if selected && receipt.try_exists()? && fs::read(&receipt)? == expected.as_bytes() {
        return Ok(None);
    }
    let verified = activate(scripts, source, selected, verify_candidate)?;
    let work = tempfile::tempdir_in(source.parent().context("missing build directory")?)?;
    let next = work.path().join("verified");
    fs::write(&next, format!("{verified} {inputs}\n"))?;
    fs::rename(next, receipt)?;
    Ok(Some(verified))
}

fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let mode = match args.as_slice() {
        [] => "",
        [arg] if arg == "--check" || arg == "--sync" => arg.as_str(),
        #[cfg(target_os = "macos")]
        [arg] if arg == "--watch" => return watch::run(repo_root()?),
        _ => bail!("usage: activate-claude [--check | --sync | --watch]"),
    };
    let root = repo_root()?;
    let scripts = root.join("claude/ast-codemap/scripts");
    ensure!(
        scripts.canonicalize()? == root.canonicalize()?.join("claude/ast-codemap/scripts"),
        "unexpected plugin path"
    );
    let lock = File::open(&scripts)?;
    lock.lock()?;
    let inputs = verification_inputs(root)?;
    let source = build(root)?;
    let probe = |candidate: &Path, sha: &str| verify(root, &inputs, candidate, sha);
    let sha = if mode == "--sync" {
        let Some(sha) = sync(&scripts, &source, &inputs, probe)? else {
            return Ok(());
        };
        sha
    } else {
        activate(&scripts, &source, mode == "--check", probe)?
    };
    println!("{}: sha256:{sha}", scripts.join("codemap-bin").display());
    if mode != "--check" {
        println!("Reconnect ast-codemap in /mcp to replace an already running server.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::activate;
    use anyhow::{Result, bail, ensure};
    use std::fs;

    #[test]
    fn rejected_or_replaced_candidate_preserves_previous_activation() -> Result<()> {
        let work = tempfile::tempdir()?;
        let scripts = work.path();
        let source = scripts.join("build");
        let active = scripts.join("codemap-bin");
        fs::write(&source, "first")?;
        activate(scripts, &source, false, |_, _| Ok(()))?;
        let first = fs::read_link(&active)?;
        fs::write(&source, "second")?;
        ensure!(activate(scripts, &source, true, |_, _| Ok(())).is_err());
        ensure!(activate(scripts, &source, false, |_, _| bail!("failed MCP probe")).is_err());
        ensure!(
            activate(scripts, &source, false, |candidate, _| {
                fs::write(candidate, "changed after probe")?;
                Ok(())
            })
            .is_err()
        );
        ensure!(fs::read_link(&active)? == first && fs::read_to_string(&active)? == "first");
        activate(scripts, &source, false, |_, _| Ok(()))?;
        ensure!(fs::read_to_string(&active)? == "second");
        ensure!(fs::read_to_string(scripts.join(first))? == "first");
        fs::write(&active, "tampered")?;
        ensure!(activate(scripts, &source, true, |_, _| Ok(())).is_err());
        Ok(())
    }

    #[test]
    fn sync_skips_unchanged_builds_and_recovers_after_failed_verification() -> Result<()> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let work = tempfile::tempdir()?;
        let scripts = work.path().join("scripts");
        fs::create_dir(&scripts)?;
        let source = work.path().join("build");
        let active = scripts.join("codemap-bin");
        fs::write(&source, "first")?;
        fs::set_permissions(&source, fs::Permissions::from_mode(0o700))?;
        let run = |inputs: &str, pass: bool| {
            super::sync(&scripts, &source, inputs, |_, _| {
                ensure!(pass, "unexpected or failed verification");
                Ok(())
            })
        };
        ensure!(run("original", true)?.is_some());
        let inode = active.symlink_metadata()?.ino();
        ensure!(run("original", false)?.is_none());
        ensure!(active.symlink_metadata()?.ino() == inode);
        ensure!(run("changed launcher", false).is_err());
        ensure!(active.symlink_metadata()?.ino() == inode);
        fs::write(&source, "second")?;
        ensure!(run("original", false).is_err());
        ensure!(fs::read_to_string(&active)? == "first");
        ensure!(run("original", true)?.is_some());
        ensure!(fs::read_to_string(&active)? == "second");
        fs::write(&active, "tampered")?;
        ensure!(run("original", true)?.is_some());
        ensure!(fs::read_to_string(&active)? == "second");
        fs::remove_file(&active)?;
        ensure!(run("original", true)?.is_some());
        ensure!(fs::read_to_string(&active)? == "second");
        Ok(())
    }

    #[test]
    fn standalone_stage_is_not_owned_by_activation() -> Result<()> {
        let work = tempfile::tempdir()?;
        let source = work.path().join("build");
        let active = work.path().join("codemap-bin");
        fs::write(&source, "candidate")?;
        fs::write(&active, "standalone")?;
        ensure!(activate(work.path(), &source, false, |_, _| Ok(())).is_err());
        ensure!(fs::read_to_string(active)? == "standalone");
        Ok(())
    }
}
