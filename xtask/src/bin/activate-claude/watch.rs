use anyhow::{Context, Result, bail};
use notify::event::{Event, EventKind, ModifyKind};
use notify::fsevent::FsEventWatcher;
use notify::{RecursiveMode, Watcher};
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TrySendError, sync_channel};
use std::time::Duration;

const BUILD_FILES: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "build.rs",
    "package.json",
    "rust-toolchain",
    "rust-toolchain.toml",
    ".cargo/config",
    ".cargo/config.toml",
    "xtask/Cargo.toml",
    "xtask/src/lib.rs",
    "xtask/src/bin/activate-claude/watch.rs",
];

fn relevant(root: &Path, event: &Event) -> bool {
    if event.need_rescan() {
        return true;
    }
    let structural = matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    );
    event.paths.iter().any(|absolute| {
        let Ok(path) = absolute.strip_prefix(root) else {
            return false;
        };
        if path.as_os_str().is_empty() {
            return false;
        }
        if path.starts_with("src")
            || (path.starts_with("schemas") && !path.starts_with("schemas/node_modules"))
        {
            return true;
        }
        BUILD_FILES
            .iter()
            .chain(crate::VERIFICATION_INPUTS)
            .any(|input| {
                let input = Path::new(input);
                path == input || (structural && input.starts_with(path))
            })
    })
}

fn subscribe(root: &Path) -> Result<(FsEventWatcher, Receiver<()>)> {
    let (tx, rx) = sync_channel(1);
    let base = root.to_owned();
    let mut watcher = FsEventWatcher::new(
        move |event: notify::Result<Event>| {
            match event {
                Ok(event) if !relevant(&base, &event) => return,
                Ok(_) => (),
                Err(error) => eprintln!("FSEvents error, reconciling checkout: {error}"),
            }
            if let Err(TrySendError::Disconnected(())) = tx.try_send(()) {
                eprintln!("FSEvents receiver disconnected");
            }
        },
        Default::default(),
    )?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok((watcher, rx))
}

fn wait_for_quiet(events: &Receiver<()>) -> Result<()> {
    loop {
        match events.recv_timeout(Duration::from_millis(750)) {
            Ok(()) => continue,
            Err(RecvTimeoutError::Timeout) => return Ok(()),
            Err(RecvTimeoutError::Disconnected) => bail!("FSEvents stream closed"),
        }
    }
}

pub(super) fn run(root: &Path) -> Result<()> {
    let root = root.canonicalize()?;
    let (_watcher, events) = subscribe(&root)?;
    eprintln!("FSEvents: watching local Claude build inputs");
    loop {
        eprintln!("FSEvents: synchronizing");
        let result = Command::new("cargo")
            .current_dir(&root)
            .env("CARGO_NET_OFFLINE", "true")
            .env("RUSTUP_AUTO_INSTALL", "0")
            .args([
                "run",
                "--quiet",
                "--frozen",
                "-p",
                "xtask",
                "--bin",
                "activate-claude",
                "--",
                "--sync",
            ])
            .status();
        match result {
            Ok(status) if status.success() => eprintln!("FSEvents: synchronized"),
            Ok(status) => {
                eprintln!("FSEvents: sync failed ({status}); waiting for next input change")
            }
            Err(error) => eprintln!("FSEvents: failed to start sync: {error}"),
        }
        events.recv().context("FSEvents stream closed")?;
        wait_for_quiet(&events)?;
    }
}

#[cfg(test)]
mod tests {
    use super::{relevant, subscribe, wait_for_quiet};
    use anyhow::{Result, ensure};
    use notify::event::{Event, EventKind, Flag};
    use std::fs;
    use std::path::Path;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    #[test]
    fn scope_inputs_and_rescan_even_without_a_path() -> Result<()> {
        let root = Path::new("/checkout");
        let changed = |path: &str| Event::new(EventKind::Any).add_path(root.join(path));
        for path in [
            "src/schema.sql",
            "src/hooks/claude.rs",
            "schemas/claude-code-hooks.schema.json",
            "Cargo.lock",
            ".cargo/config.toml",
            "rust-toolchain.toml",
            "package.json",
            "build.rs",
            "xtask/Cargo.toml",
        ]
        .into_iter()
        .chain(crate::VERIFICATION_INPUTS.iter().copied())
        {
            ensure!(relevant(root, &changed(path)), "missed {path}");
        }
        for path in [
            "/checkout-2/src/main.rs",
            "src-2/main.rs",
            "docs/intro.mdx",
            "target/release/codemap",
            "schemas/node_modules/library/package.json",
            ".codemap/index.db",
            "claude/ast-codemap/scripts/codemap-bin",
            "claude/ast-codemap/scripts/codemap-bin-123/codemap",
        ] {
            ensure!(!relevant(root, &changed(path)), "unwanted wake: {path}");
        }
        ensure!(relevant(
            root,
            &Event::new(EventKind::Other).set_flag(Flag::Rescan)
        ));
        Ok(())
    }

    #[test]
    fn native_stream_coalesces_saves_and_keeps_changes_during_work() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        fs::create_dir_all(root.join("src/deep"))?;
        let (_watcher, events) = subscribe(&root)?;
        let input = root.join("src/deep/owner.rs");
        for revision in 0..5 {
            fs::write(root.join("pending"), revision.to_string())?;
            fs::rename(root.join("pending"), &input)?;
        }
        events.recv_timeout(Duration::from_secs(5))?;
        wait_for_quiet(&events)?;
        fs::write(root.join("README.md"), "ignored")?;
        ensure!(events.recv_timeout(Duration::from_millis(500)) == Err(RecvTimeoutError::Timeout));
        fs::remove_file(input)?;
        fs::write(root.join("Cargo.toml"), "changed during work")?;
        events.recv_timeout(Duration::from_secs(5))?;
        wait_for_quiet(&events)?;
        ensure!(events.try_recv().is_err());
        Ok(())
    }
}
