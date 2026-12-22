#[cfg(unix)]
use crate::support::release::copy_in_child_process;
use crate::support::release::fake_release;
use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use std::path::Path;
use std::process::Command;
use std::process::Output;
use tempfile::TempDir;

#[cfg(unix)]
#[test]
fn plugin_folder_launchers_run_a_release_binary_or_name_the_release() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let version = env!("CARGO_PKG_VERSION");
    let tmp = TempDir::new()?;
    let bin = tmp.path().join("bin");
    std::fs::create_dir(&bin)?;
    let cargo = std::env::var_os("CARGO").context("cargo test sets CARGO")?;
    std::os::unix::fs::symlink(&cargo, bin.join("cargo"))?;
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let launch = |folder: &str, extra: &[(&str, &str)]| -> Result<Output> {
        let mut cmd = Command::new(root.join(folder).join("ast-codemap/scripts/codemap"));
        cmd.arg("--version")
            .env_clear()
            .env("PATH", &path)
            .env("HOME", tmp.path())
            .env("PLUGIN_DATA", tmp.path().join("data").join(folder));
        for (key, value) in extra {
            cmd.env(key, value);
        }
        Ok(cmd.output()?)
    };

    for folder in ["claude", "codex", "antigravity", "hermes"] {
        let out = launch(folder, &[("CODEMAP_NO_DOWNLOAD", "1")])?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        let release =
            format!("https://github.com/jmclaughlin724/ast-codemap/releases/tag/v{version}");
        if out.status.code() != Some(1)
            || !stderr.contains(&format!("no codemap {version} binary for this plugin"))
            || !stderr.contains(&release)
            || !out.stdout.is_empty()
        {
            bail!(
                "{folder}: the launcher must stop with exit 1 and name {release}, got {}: {stderr}",
                out.status
            );
        }
    }

    let release = fake_release()?;
    let base = format!("file://{}", release.dir.path().display());
    let out = launch("claude", &[("CODEMAP_RELEASE_BASE_URL", &base)])?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || stdout.trim() != format!("codemap {version}") {
        bail!(
            "the launcher must download, check and run the release: {}: {stdout} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_downloads_and_verifies_prebuilt_release_archive() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let version = env!("CARGO_PKG_VERSION");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let release = fake_release()?;
    let archive = &release.archive;
    let sums_path = release.dir.path().join("SHA256SUMS");

    let plugin = TempDir::new()?;
    let data = TempDir::new()?;
    std::fs::create_dir_all(plugin.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &plugin.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        plugin.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::copy(root.join("Cargo.toml"), plugin.path().join("Cargo.toml"))?;
    std::fs::copy(root.join("plugin.json"), plugin.path().join("plugin.json"))?;

    let base_url = format!("file://{}", release.dir.path().display());
    let run_launcher = || -> Result<Output> {
        Ok(Command::new(plugin.path().join("scripts/codemap"))
            .arg("--version")
            .env("PATH", "/usr/bin:/bin")
            .env("PLUGIN_DATA", data.path())
            .env("CODEMAP_RELEASE_BASE_URL", &base_url)
            .env_remove("CODEMAP_NO_DOWNLOAD")
            .env_remove("CODEMAP_BUILD_FROM_SOURCE")
            .output()?)
    };

    let ok = run_launcher()?;
    if !ok.status.success() {
        bail!(
            "launcher download failed: {}",
            String::from_utf8_lossy(&ok.stderr)
        );
    }
    if String::from_utf8_lossy(&ok.stdout).trim() != format!("codemap {version}") {
        bail!(
            "unexpected launcher version: {}",
            String::from_utf8_lossy(&ok.stdout)
        );
    }
    if !data
        .path()
        .join(format!("bin/v{version}/codemap"))
        .is_file()
    {
        bail!("launcher should cache downloaded binary under PLUGIN_DATA/bin/v{version}/codemap");
    }

    std::fs::remove_dir_all(data.path().join("bin"))?;
    std::fs::write(&sums_path, format!("{}  {archive}\n", "0".repeat(64)))?;
    let bad = run_launcher()?;
    if bad.status.success() {
        bail!("launcher must reject archive with mismatched SHA-256");
    }
    if !String::from_utf8_lossy(&bad.stderr).contains("SHA-256 verification failed") {
        bail!(
            "expected SHA-256 error on stderr, got: {}",
            String::from_utf8_lossy(&bad.stderr)
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_prefers_path_over_cached_plugin_data_binary() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let version = env!("CARGO_PKG_VERSION");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let plugin = TempDir::new()?;
    let data = TempDir::new()?;
    let path_dir = TempDir::new()?;
    std::fs::create_dir_all(plugin.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &plugin.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        plugin.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::copy(root.join("plugin.json"), plugin.path().join("plugin.json"))?;

    let cached_dir = data.path().join(format!("bin/v{version}"));
    std::fs::create_dir_all(&cached_dir)?;
    let cached_bin = cached_dir.join("codemap");
    let path_bin = path_dir.path().join("codemap");
    for (dest, body) in [
        (
            &cached_bin,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codemap {version}'; else echo 'from-cache'; fi\n"
            ),
        ),
        (
            &path_bin,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codemap {version}'; else echo 'from-path'; fi\n"
            ),
        ),
    ] {
        let status = Command::new("sh")
            .args([
                "-c",
                "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
                "sh",
                dest.to_str().context("non-utf8 path")?,
                &body,
            ])
            .status()?;
        if !status.success() {
            bail!("creating stub launcher binary failed");
        }
    }

    let env_path = format!("{}:/usr/bin:/bin", path_dir.path().display());
    let out = Command::new(plugin.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("PLUGIN_DATA", data.path())
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "from-path" {
        bail!(
            "launcher must prefer matching PATH binary over PLUGIN_DATA cache, got {} stdout={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let stale_path = "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codemap 0.0.1'; else echo 'from-stale-path'; fi\n";
    let status = Command::new("sh")
        .args([
            "-c",
            "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
            "sh",
            path_bin.to_str().context("non-utf8 path")?,
            stale_path,
        ])
        .status()?;
    if !status.success() {
        bail!("updating stub path binary failed");
    }
    let fallback = Command::new(plugin.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("PLUGIN_DATA", data.path())
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    if !fallback.status.success()
        || String::from_utf8_lossy(&fallback.stdout).trim() != "from-cache"
    {
        bail!(
            "launcher must fall back to PLUGIN_DATA cache when PATH version mismatches, got {} stdout={} stderr={}",
            fallback.status,
            String::from_utf8_lossy(&fallback.stdout),
            String::from_utf8_lossy(&fallback.stderr)
        );
    }
    for (location, expected) in [
        (cached_bin, "cached binary reports"),
        (
            plugin.path().join("scripts/codemap-bin"),
            "staged binary reports",
        ),
    ] {
        std::fs::copy(&path_bin, location)?;
        let rejected = Command::new(plugin.path().join("scripts/codemap"))
            .arg("probe")
            .env_clear()
            .env("PATH", &env_path)
            .env("PLUGIN_DATA", data.path())
            .output()?;
        if rejected.status.success()
            || !rejected.stdout.is_empty()
            || !String::from_utf8_lossy(&rejected.stderr).contains(expected)
        {
            bail!("stale binary must fail before the requested command: {rejected:?}");
        }
    }
    std::fs::remove_file(plugin.path().join("scripts/codemap-bin"))?;
    std::fs::remove_file(plugin.path().join("plugin.json"))?;
    let unversioned = Command::new(plugin.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("PLUGIN_DATA", data.path())
        .output()?;
    if unversioned.status.code() != Some(1)
        || !unversioned.stdout.is_empty()
        || !String::from_utf8_lossy(&unversioned.stderr).contains("missing package version")
    {
        bail!("unversioned plugin dispatched a PATH binary: {unversioned:?}");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_uses_workspace_target_release_only_by_request() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let version = env!("CARGO_PKG_VERSION");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = TempDir::new()?;
    let path_dir = TempDir::new()?;
    std::fs::create_dir_all(workspace.path().join("scripts"))?;
    std::fs::create_dir_all(workspace.path().join("target/release"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &workspace.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        workspace.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::copy(root.join("Cargo.toml"), workspace.path().join("Cargo.toml"))?;
    std::fs::copy(
        root.join("plugin.json"),
        workspace.path().join("plugin.json"),
    )?;

    let local_bin = workspace.path().join("target/release/codemap");
    let path_bin = path_dir.path().join("codemap");
    let override_bin = path_dir.path().join("override-codemap");
    for (dest, body) in [
        (
            &local_bin,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codemap {version}'; else echo 'from-workspace'; fi\n"
            ),
        ),
        (
            &path_bin,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codemap {version}'; else echo 'from-installed'; fi\n"
            ),
        ),
        (
            &override_bin,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codemap {version}'; else echo 'from-codemap-bin'; fi\n"
            ),
        ),
    ] {
        let status = Command::new("sh")
            .args([
                "-c",
                "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
                "sh",
                dest.to_str().context("non-utf8 path")?,
                &body,
            ])
            .status()?;
        if !status.success() {
            bail!("creating stub binary failed");
        }
    }

    let env_path = format!("{}:/usr/bin:/bin", path_dir.path().display());
    let out = Command::new(workspace.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "from-installed" {
        bail!(
            "launcher must select the installed release by default, got {} stdout={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let cargo = path_dir.path().join("cargo");
    std::fs::write(&cargo, "#!/bin/sh\ntest \"$1\" = build\n")?;
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755))?;
    let dev = Command::new(workspace.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("CODEMAP_BUILD_FROM_SOURCE", "1")
        .output()?;
    if !dev.status.success() || String::from_utf8_lossy(&dev.stdout).trim() != "from-workspace" {
        bail!("explicit workspace selection failed: {dev:?}");
    }

    let env_override = Command::new(workspace.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("CODEMAP_BIN", &override_bin)
        .output()?;
    if !env_override.status.success()
        || String::from_utf8_lossy(&env_override.stdout).trim() != "from-codemap-bin"
    {
        bail!(
            "launcher must honor CODEMAP_BIN override first, got {} stdout={} stderr={}",
            env_override.status,
            String::from_utf8_lossy(&env_override.stdout),
            String::from_utf8_lossy(&env_override.stderr)
        );
    }
    std::fs::write(&override_bin, "#!/bin/sh\necho 'codemap 0.0.0'\n")?;
    let stale = Command::new(workspace.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("CODEMAP_BIN", &override_bin)
        .output()?;
    if stale.status.success()
        || !String::from_utf8_lossy(&stale.stderr).contains("CODEMAP_BIN reports")
        || !stale.stdout.is_empty()
    {
        bail!("a stale explicit binary ran or fell back to the workspace");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_parses_minified_json_and_object_repository() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let plugin = TempDir::new()?;
    let data = TempDir::new()?;
    std::fs::create_dir_all(plugin.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &plugin.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        plugin.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::write(
        plugin.path().join("plugin.json"),
        r#"{"name":"ast-codemap","nested":{"version":"9.9.9","url":"https://wrong.example/repo"},"version":"7.8.9","repository":{"type":"git","url":"https://github.com/example/ast-codemap.git"}}"#,
    )?;

    let out = Command::new(plugin.path().join("scripts/codemap"))
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("PLUGIN_DATA", data.path())
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() != Some(1)
        || !stderr.contains("no codemap 7.8.9 binary for this plugin")
        || !stderr.contains("https://github.com/example/ast-codemap/releases/tag/v7.8.9")
    {
        bail!(
            "launcher failed to parse minified JSON + object repository: {} stderr={stderr}",
            out.status
        );
    }

    let minimal_bin = TempDir::new()?;
    for tool in ["awk", "dirname", "pwd", "tr", "uname"] {
        for dir in ["/usr/bin", "/bin"] {
            let candidate = Path::new(dir).join(tool);
            if candidate.is_file() {
                std::os::unix::fs::symlink(&candidate, minimal_bin.path().join(tool))?;
                break;
            }
        }
    }
    let awk_only = Command::new("/bin/sh")
        .arg(plugin.path().join("scripts/codemap"))
        .arg("--version")
        .env_clear()
        .env("PATH", minimal_bin.path())
        .env("PLUGIN_DATA", data.path())
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    let awk_stderr = String::from_utf8_lossy(&awk_only.stderr);
    if awk_only.status.code() != Some(1)
        || !awk_stderr.contains("no codemap 7.8.9 binary for this plugin")
        || !awk_stderr.contains("https://github.com/example/ast-codemap/releases/tag/v7.8.9")
    {
        bail!(
            "launcher pure-awk JSON fallback failed on minified JSON + object repository: {} stderr={awk_stderr}",
            awk_only.status
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_scopes_cargo_toml_version_to_package_section() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let plugin = TempDir::new()?;
    let data = TempDir::new()?;
    std::fs::create_dir_all(plugin.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &plugin.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        plugin.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::write(
        plugin.path().join("Cargo.toml"),
        "[workspace.package]\nversion = \"9.9.9\"\n\n[dependencies]\nversion = \"8.8.8\"\n\n[package]\nname = \"ast-codemap\"\nversion_extra = \"7.7.7\"\nversion = \"1.2.3\" # crate version\n\n[dev-dependencies]\nversion = \"6.6.6\"\n",
    )?;
    std::fs::write(
        plugin.path().join("plugin.json"),
        r#"{"name":"ast-codemap","version":"0.0.1","repository":"https://github.com/example/ast-codemap"}"#,
    )?;

    let cached_dir = data.path().join("bin/v1.2.3");
    std::fs::create_dir_all(&cached_dir)?;
    let cached_bin = cached_dir.join("codemap");
    let status = Command::new("sh")
        .args([
            "-c",
            "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
            "sh",
            cached_bin.to_str().context("non-utf8 path")?,
            "#!/bin/sh\necho 'codemap 1.2.3'\n",
        ])
        .status()?;
    if !status.success() {
        bail!("creating cached stub binary failed");
    }

    let out = Command::new(plugin.path().join("scripts/codemap"))
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("PLUGIN_DATA", data.path())
        .env("CODEMAP_NO_DOWNLOAD", "1")
        .output()?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "codemap 1.2.3" {
        bail!(
            "launcher must extract [package].version = 1.2.3 and ignore other sections, got {} stdout={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_source_build_passes_locked_flag() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = TempDir::new()?;
    let bin_dir = TempDir::new()?;
    std::fs::create_dir_all(workspace.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &workspace.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        workspace.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::copy(root.join("Cargo.toml"), workspace.path().join("Cargo.toml"))?;

    let args_log = workspace.path().join("cargo-args.txt");
    let local_bin = workspace.path().join("target/release/codemap");
    let fake_cargo = bin_dir.path().join("cargo");
    let cargo_body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\nmkdir -p \"{}\"\nprintf '#!/bin/sh\\necho codemap $BUILD_VERSION\\n' > \"{}\"\nchmod 755 \"{}\"\n",
        args_log.display(),
        workspace.path().join("target/release").display(),
        local_bin.display(),
        local_bin.display(),
    );
    let status = Command::new("sh")
        .args([
            "-c",
            "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
            "sh",
            fake_cargo.to_str().context("non-utf8 path")?,
            &cargo_body,
        ])
        .status()?;
    if !status.success() {
        bail!("creating fake cargo stub failed");
    }

    let env_path = format!("{}:/usr/bin:/bin", bin_dir.path().display());
    for flag in ["--version", "-V", "--help", "-h", "help"] {
        let request = Command::new(workspace.path().join("scripts/codemap"))
            .arg(flag)
            .env_clear()
            .env("PATH", &env_path)
            .env("CODEMAP_BUILD_FROM_SOURCE", "1")
            .output()?;
        if request.status.code() != Some(1) || args_log.exists() {
            bail!("inspection triggered a build: {request:?}");
        }
    }
    let out = Command::new(workspace.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("CODEMAP_BUILD_FROM_SOURCE", "1")
        .env("BUILD_VERSION", env!("CARGO_PKG_VERSION"))
        .output()?;
    if !out.status.success()
        || String::from_utf8_lossy(&out.stdout).trim()
            != format!("codemap {}", env!("CARGO_PKG_VERSION"))
    {
        bail!(
            "launcher source build failed: {} stdout={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let recorded = std::fs::read_to_string(&args_log)?;
    let args: Vec<&str> = recorded.lines().collect();
    if !args.contains(&"build") || !args.contains(&"--release") || !args.contains(&"--locked") {
        bail!("launcher source build must pass --locked to cargo build --release, got {args:?}");
    }
    std::fs::remove_file(&local_bin)?;
    let outdated = Command::new(workspace.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("CODEMAP_BUILD_FROM_SOURCE", "1")
        .env("BUILD_VERSION", "0.0.0")
        .output()?;
    if outdated.status.code() != Some(1)
        || !outdated.stdout.is_empty()
        || !String::from_utf8_lossy(&outdated.stderr).contains("built binary reports")
    {
        bail!("wrong-version build reached dispatch: {outdated:?}");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_refuses_unset_home_and_rebuilds_on_manifest_schema_change() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let plugin = TempDir::new()?;
    std::fs::create_dir_all(plugin.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &plugin.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        plugin.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::write(
        plugin.path().join("plugin.json"),
        r#"{"name":"ast-codemap","version":"9.9.9","repository":"https://github.com/example/ast-codemap"}"#,
    )?;

    let out = Command::new(plugin.path().join("scripts/codemap"))
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() != Some(1) || !stderr.contains("refusing to cache in /tmp") {
        bail!(
            "launcher must refuse /tmp cache fallback when HOME/XDG/PLUGIN_DATA are unset: {} stderr={stderr}",
            out.status
        );
    }

    let install_out = Command::new("sh")
        .arg(root.join("scripts/install.sh"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()?;
    let install_err = String::from_utf8_lossy(&install_out.stderr);
    if install_out.status.code() != Some(1)
        || !install_err.contains("refusing to install into /tmp")
    {
        bail!(
            "install.sh must refuse /tmp install when CODEMAP_INSTALL_DIR and HOME are unset: {} stderr={install_err}",
            install_out.status
        );
    }

    let ws = TempDir::new()?;
    std::fs::create_dir_all(ws.path().join("scripts"))?;
    std::fs::create_dir_all(ws.path().join("schemas/manifests"))?;
    std::fs::create_dir_all(ws.path().join("target/release"))?;
    copy_in_child_process(
        &root.join("scripts/codemap"),
        &ws.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        ws.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::write(
        ws.path().join("Cargo.toml"),
        "[package]\nname = \"ast-codemap\"\nversion = \"0.5.1\"\n",
    )?;
    let stale_bin = ws.path().join("target/release/codemap");
    std::fs::write(&stale_bin, "#!/bin/sh\necho stale-bin\n")?;
    std::fs::set_permissions(&stale_bin, std::fs::Permissions::from_mode(0o755))?;
    for input in [
        "package.json",
        "schemas/oxcgen-patch.upstream",
        "schemas/manifests/claude-plugin-hooks.schema.json",
        "build.rs",
    ] {
        let file = ws.path().join(input);
        std::fs::write(&file, "{}\n")?;
        let rebuild_out = Command::new(ws.path().join("scripts/codemap"))
            .arg("probe")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("CODEMAP_NO_DOWNLOAD", "1")
            .env("CODEMAP_BUILD_FROM_SOURCE", "1")
            .output()?;
        let rebuild_err = String::from_utf8_lossy(&rebuild_out.stderr);
        if rebuild_out.status.success() || !rebuild_err.contains("cargo is not on PATH") {
            bail!("launcher skipped Cargo after {input} changed: {rebuild_out:?}");
        }
        std::fs::remove_file(file)?;
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn activated_binary_rejects_replacement_and_duplicate_dispatch() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let temp = TempDir::new()?;
    let stage = temp.path().canonicalize()?;
    let cargo_dir = stage.join("build");
    let source = cargo_dir.join("release/codemap");
    let dest = stage.join("active");
    std::fs::create_dir_all(cargo_dir.join("release"))?;
    std::fs::copy(crate::support::codemap_bin(), &source)?;
    let hash = Command::new("shasum")
        .args(["-a", "256"])
        .arg(&source)
        .output()?;
    if !hash.status.success() {
        bail!("shasum: {hash:?}");
    }
    let digest = String::from_utf8(hash.stdout)?;
    let digest = digest
        .split_whitespace()
        .next()
        .context("no executable digest")?;
    let mut install = Command::new("sh");
    install
        .arg(root.join("scripts/install.sh"))
        .args(["--activate", digest])
        .env("CODEMAP_INSTALL_DIR", &dest)
        .env("CARGO_TARGET_DIR", &cargo_dir);
    let invalid = cargo_dir.join("active");
    let refused = install.env("CODEMAP_INSTALL_DIR", &invalid).output()?;
    if refused.status.success() || invalid.exists() {
        bail!("activation used a Cargo-owned directory");
    }
    let initial = install.env("CODEMAP_INSTALL_DIR", &dest).output()?;
    if !initial.status.success() {
        bail!("installation failed: {initial:?}");
    }
    let lock = dest.join(".codemap.installing");
    std::fs::create_dir(&lock)?;
    if install.output()?.status.success() {
        bail!("concurrent install succeeded");
    }
    std::fs::remove_dir(lock)?;
    let repo = crate::support::Fixture::new()?;
    let entry = repo.root()?.join("input.ts");
    std::fs::write(&entry, "export const answer = 1;\n")?;
    let event = crate::support::hook_input::claude_pre_edit(&repo.root()?, "install", &entry)?;
    let input = temp.path().join("event.json");
    std::fs::write(&input, serde_json::to_vec(&event)?)?;
    let mut hook = Command::new(dest.join("codemap"));
    hook.args(["hook", "--agent", "claude", "pre-edit"])
        .current_dir(repo.root()?);
    let first = hook.stdin(std::fs::File::open(&input)?).output()?;
    if !first.status.success() {
        bail!("first delivery: {first:?}");
    }
    let dir = dest.join("verified-tools/dispatch");
    let claim = std::fs::read_dir(&dir)?
        .next()
        .context("claim missing")??
        .path();
    let recorded = std::fs::read_to_string(&claim)?;
    if !recorded.contains("returned ") {
        bail!("no terminal record");
    }
    let second = hook.stdin(std::fs::File::open(&input)?).output()?;
    if second.status.success()
        || !claim.with_extension("duplicate").exists()
        || std::fs::read_to_string(&claim)? != recorded
    {
        bail!("duplicate delivery reached the handler: {second:?}");
    }
    std::fs::remove_file(claim.with_extension("duplicate"))?;
    std::fs::write(&claim, "interrupted")?;
    if hook
        .stdin(std::fs::File::open(&input)?)
        .output()?
        .status
        .success()
        || std::fs::read_to_string(&claim)? != "interrupted"
    {
        bail!("interrupted claim accepted");
    }
    let target = dest.join("codemap").canonicalize()?;
    std::fs::remove_file(&target)?;
    std::fs::write(
        &target,
        format!("#!/bin/sh\necho codemap {}\n", env!("CARGO_PKG_VERSION")),
    )?;
    std::fs::set_permissions(&target, std::fs::metadata(&source)?.permissions())?;
    let replaced = Command::new(root.join("scripts/codemap"))
        .env("CODEMAP_BIN", dest.join("codemap"))
        .arg("--version")
        .output()?;
    if replaced.status.success() || install.output()?.status.success() {
        bail!("same-version replacement accepted");
    }
    std::fs::copy(&source, dest.join("unrelated"))?;
    std::fs::write(
        dest.join("codemap.sha256"),
        format!("{digest}  unrelated\n"),
    )?;
    let unrelated = Command::new(root.join("scripts/codemap"))
        .env("CODEMAP_BIN", dest.join("codemap"))
        .arg("--version")
        .output()?;
    if unrelated.status.success() || !unrelated.stdout.is_empty() {
        bail!("checksum for another file authorized the replaced binary");
    }
    std::fs::remove_file(dest.join("codemap.sha256"))?;
    std::os::unix::fs::symlink("missing", dest.join("codemap.sha256"))?;
    let broken = Command::new(root.join("scripts/codemap"))
        .env("CODEMAP_BIN", dest.join("codemap"))
        .arg("--version")
        .output()?;
    if broken.status.success() || !String::from_utf8_lossy(&broken.stderr).contains("SHA-256") {
        bail!("a redirected checksum was not rejected before dispatch: {broken:?}");
    }
    Ok(())
}
