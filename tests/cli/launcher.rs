#[cfg(unix)]
use crate::support::release::copy_in_child_process;
use crate::support::release::fake_release;
use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use std::process::Command;
use std::process::Output;
use tempfile::TempDir;

#[cfg(unix)]
#[test]
fn plugin_folder_launchers_run_a_release_binary_or_name_the_release() -> Result<()> {
    let root = std::env::current_dir()?;
    let version = env!("CARGO_PKG_VERSION");
    let tmp = TempDir::new()?;
    let bin = tmp.path().join("bin");
    std::fs::create_dir(&bin)?;
    let cargo = std::env::var_os("CARGO").context("cargo test sets CARGO")?;
    std::os::unix::fs::symlink(&cargo, bin.join("cargo"))?;
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let launch = |folder: &str, extra: &[(&str, &str)]| -> Result<Output> {
        let mut cmd = Command::new(tmp.path().join(folder).join("scripts/codemap"));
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
        let source = root.join(folder).join("ast-codemap");
        let plugin = tmp.path().join(folder);
        let manifest = match folder {
            "claude" => ".claude-plugin/plugin.json",
            "hermes" => "plugin.yaml",
            _ => "plugin.json",
        };
        std::fs::create_dir_all(plugin.join("scripts"))?;
        std::fs::create_dir_all(
            plugin
                .join(manifest)
                .parent()
                .context("manifest directory")?,
        )?;
        std::fs::copy(source.join(manifest), plugin.join(manifest))?;
        copy_in_child_process(
            &source.join("scripts/codemap"),
            &plugin.join("scripts/codemap"),
        )?;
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
fn claude_preflight_receives_the_native_event_without_a_resident_server() -> Result<()> {
    use crate::support::{codemap_bin, typescript};
    use codemap::generated::claude_code_hooks::{
        HookPermissionDecision, SyncHookJsonOutput, SyncHookJsonOutputHookSpecificOutput,
    };
    use codemap::generated::claude_plugin_hooks::{
        ClaudePluginHooksManifest, ClaudePluginHooksManifestHooksValueItemHooksItem,
    };
    use std::process::Stdio;

    let f = typescript()?;
    let root = f.root()?;
    let plugin = std::env::current_dir()?.join("claude/ast-codemap");
    let manifest: ClaudePluginHooksManifest =
        serde_json::from_slice(&std::fs::read(plugin.join("hooks/hooks.json"))?)?;
    let group = manifest.hooks["PreToolUse"]
        .iter()
        .find(|group| {
            group
                .matcher
                .as_deref()
                .is_some_and(|names| names.split('|').any(|name| name == "Write"))
        })
        .context("missing Write registration")?;
    let [ClaudePluginHooksManifestHooksValueItemHooksItem::Command { command, args, .. }] =
        group.hooks.as_slice()
    else {
        bail!("Write must work without a resident server");
    };
    let launcher = plugin.join(
        command
            .strip_prefix("${CLAUDE_PLUGIN_ROOT}/")
            .context("plugin launcher")?,
    );
    let run = |event: &serde_json::Value| -> Result<Output> {
        let mut child = f
            .isolate(Command::new(&launcher).env_clear())
            .env("PATH", "/usr/bin:/bin")
            .env("CODEMAP_NO_DOWNLOAD", "1")
            .env("CODEMAP_BIN", codemap_bin())
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        serde_json::to_writer(child.stdin.take().context("hook stdin")?, event)?;
        Ok(child.wait_with_output()?)
    };
    let mut event = serde_json::json!({
        "session_id":"parent", "transcript_path":"/t", "cwd":root, "hook_event_name":"PreToolUse",
        "tool_name":"Write", "tool_use_id":"write", "tool_input":{"file_path":root.join("src/db/query.ts"),"content":"export const query = 2;"}
    });
    for agent in [None, Some("worker")] {
        if let Some(id) = agent {
            event["agent_id"] = id.into();
        }
        let output = run(&event)?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let reply: SyncHookJsonOutput = serde_json::from_slice(&output.stdout)?;
        let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(pre)) =
            reply.hook_specific_output
        else {
            bail!("missing first-edit context");
        };
        assert!(pre.permission_decision.is_none() && pre.additional_context.is_some());
        let repeat = run(&event)?;
        assert!(repeat.status.success() && repeat.stdout.is_empty());
    }
    event["tool_input"]["content"] = "export const query = ;".into();
    let output = run(&event)?;
    assert!(output.status.success());
    let reply: SyncHookJsonOutput = serde_json::from_slice(&output.stdout)?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(pre)) =
        reply.hook_specific_output
    else {
        bail!("invalid write must be denied");
    };
    assert_eq!(pre.permission_decision, Some(HookPermissionDecision::Deny));
    assert!(pre.permission_decision_reason.is_some());
    assert!(!run(&serde_json::json!({}))?.status.success());
    assert_eq!(
        std::fs::read_to_string(root.join("src/db/query.ts"))?,
        "export const query = 1;\n"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_downloads_and_verifies_prebuilt_release_archive() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let version = env!("CARGO_PKG_VERSION");
    let root = std::env::current_dir()?;
    let release = fake_release()?;
    let archive = &release.archive;
    let sums_path = release.dir.path().join("SHA256SUMS");

    let plugin = TempDir::new()?;
    let data = TempDir::new()?;
    std::fs::create_dir_all(plugin.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("claude/ast-codemap/scripts/codemap"),
        &plugin.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        plugin.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::copy(root.join("plugin.json"), plugin.path().join("plugin.json"))?;

    let base_url = format!("file://{}", release.dir.path().display());
    let curl = plugin.path().join("curl");
    std::fs::write(
        &curl,
        "#!/bin/sh\nprintf 'fetch\\n' >> \"$PLUGIN_DATA/requests\"\nexec /usr/bin/curl \"$@\"\n",
    )?;
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755))?;
    let run_launcher = || -> Result<Output> {
        Ok(Command::new(plugin.path().join("scripts/codemap"))
            .arg("--version")
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", plugin.path().display()))
            .env("PLUGIN_DATA", data.path())
            .env("CODEMAP_RELEASE_BASE_URL", &base_url)
            .output()?)
    };

    let (ok, concurrent) = std::thread::scope(|scope| -> Result<_> {
        let second = scope.spawn(run_launcher);
        let first = run_launcher()?;
        Ok((
            first,
            second
                .join()
                .map_err(|_| anyhow::anyhow!("launcher thread failed"))??,
        ))
    })?;
    if !concurrent.status.success()
        || concurrent.stdout != ok.stdout
        || std::fs::read_to_string(data.path().join("requests"))? != "fetch\n"
    {
        bail!("concurrent launches must share a single verified download: {ok:?}, {concurrent:?}");
    }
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

    let warm = run_launcher()?;
    assert!(warm.status.success() && warm.stdout == ok.stdout);
    assert_eq!(
        std::fs::read_to_string(data.path().join("requests"))?,
        "fetch\n"
    );
    std::fs::remove_dir_all(data.path().join("bin"))?;
    let archive_path = release.dir.path().join(archive);
    let missing = release.dir.path().join("withheld");
    std::fs::rename(&archive_path, &missing)?;
    let failed = run_launcher()?;
    assert!(!failed.status.success() && failed.stdout.is_empty());
    assert!(String::from_utf8(failed.stderr)?.contains("release download failed"));
    assert!(
        !data
            .path()
            .join(format!("bin/v{version}/codemap"))
            .try_exists()?
    );
    std::fs::rename(&missing, &archive_path)?;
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
fn launcher_charges_contention_to_the_transfer_deadline() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    let plugin = TempDir::new()?;
    let data = TempDir::new()?;
    let launcher = std::env::current_dir()?.join("claude/ast-codemap/scripts/codemap");
    let curl = plugin.path().join("curl");
    std::fs::write(
        &curl,
        r#"#!/bin/sh
printf '%s\n' "$@" >> "$PLUGIN_DATA/attempts"
if mkdir "$PLUGIN_DATA/first"; then
  sleep 2
  exit 18
fi
exit 28
"#,
    )?;
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755))?;
    let run = |event: &str| -> Result<Output> {
        Ok(Command::new(&launcher)
            .args(["hook", event])
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", plugin.path().display()))
            .env("PLUGIN_DATA", data.path())
            .env("CODEMAP_RELEASE_BASE_URL", "file:///unavailable")
            .output()?)
    };
    let start = Instant::now();
    std::thread::scope(|scope| -> Result<()> {
        let interrupted = scope.spawn(|| run("pre-edit"));
        while !data.path().join("first").try_exists()? {
            if start.elapsed() > Duration::from_secs(4) {
                bail!("first transfer never started");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let delayed = run("pre-compact")?;
        for out in [
            interrupted
                .join()
                .map_err(|_| anyhow::anyhow!("launcher thread failed"))??,
            delayed,
        ] {
            assert!(!out.status.success() && out.stdout.is_empty());
            assert!(String::from_utf8(out.stderr)?.contains("was not downloaded"));
        }
        Ok(())
    })?;
    let date = plugin.path().join("date");
    std::fs::write(
        &date,
        r#"#!/bin/sh
if mkdir "$PLUGIN_DATA/clock-step" 2>/dev/null; then
  echo 2000
else
  echo 1000
fi
"#,
    )?;
    std::fs::set_permissions(&date, std::fs::Permissions::from_mode(0o755))?;
    let stepped = run("session-end")?;
    assert!(!stepped.status.success() && stepped.stdout.is_empty());
    assert!(String::from_utf8(stepped.stderr)?.contains("was not downloaded"));

    let log = std::fs::read_to_string(data.path().join("attempts"))?;
    let args = log.lines().collect::<Vec<_>>();
    let budgets = args
        .windows(2)
        .filter(|pair| pair[0] == "--max-time")
        .map(|pair| pair[1].parse::<u64>())
        .collect::<Result<Vec<_>, _>>()?;
    assert!(matches!(budgets.as_slice(), [1..=12, 1..=6, 1]), "{log}");
    for flag in ["--parallel", "--fail-early"] {
        assert_eq!(args.iter().filter(|arg| **arg == flag).count(), 3, "{log}");
    }
    let dir = data
        .path()
        .join(format!("bin/v{}", env!("CARGO_PKG_VERSION")));
    for entry in std::fs::read_dir(dir)? {
        assert_eq!(entry?.file_name(), ".download.lock");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_prefers_path_over_cached_plugin_data_binary() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let version = env!("CARGO_PKG_VERSION");
    let root = std::env::current_dir()?;
    let plugin = TempDir::new()?;
    let data = TempDir::new()?;
    let path_dir = TempDir::new()?;
    std::fs::create_dir_all(plugin.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("claude/ast-codemap/scripts/codemap"),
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
    std::fs::copy(&path_bin, cached_bin)?;
    let rejected = Command::new(plugin.path().join("scripts/codemap"))
        .arg("probe")
        .env_clear()
        .env("PATH", &env_path)
        .env("PLUGIN_DATA", data.path())
        .output()?;
    if rejected.status.success()
        || !rejected.stdout.is_empty()
        || !String::from_utf8_lossy(&rejected.stderr).contains("cached binary reports")
    {
        bail!("stale binary must fail before the requested command: {rejected:?}");
    }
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
fn launcher_prefers_explicit_binary_over_path() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let version = env!("CARGO_PKG_VERSION");
    let root = std::env::current_dir()?;
    let workspace = TempDir::new()?;
    let path_dir = TempDir::new()?;
    std::fs::create_dir_all(workspace.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("claude/ast-codemap/scripts/codemap"),
        &workspace.path().join("scripts/codemap"),
    )?;
    std::fs::set_permissions(
        workspace.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::copy(
        root.join("plugin.json"),
        workspace.path().join("plugin.json"),
    )?;

    let path_bin = path_dir.path().join("codemap");
    let override_bin = path_dir.path().join("override-codemap");
    for (dest, body) in [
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
        bail!("a stale explicit binary ran or fell back to PATH");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn launcher_refuses_unset_home() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::current_dir()?;
    let plugin = TempDir::new()?;
    std::fs::create_dir_all(plugin.path().join("scripts"))?;
    copy_in_child_process(
        &root.join("claude/ast-codemap/scripts/codemap"),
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
    if out.status.code() != Some(1) || !stderr.contains("set PLUGIN_DATA") {
        bail!(
            "launcher must not choose a cache when HOME/XDG/PLUGIN_DATA are unset: {} stderr={stderr}",
            out.status
        );
    }
    Ok(())
}
