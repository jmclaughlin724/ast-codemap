use std::{
    io::{BufRead, BufReader, ErrorKind, Write},
    path::{Path, PathBuf},
    process::{Command, Output},
    time::Duration,
};

use anyhow::{Result, anyhow, bail};
use tempfile::TempDir;

use crate::support::codemap_bin;

pub fn release_target() -> Result<&'static str> {
    Ok(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        other => bail!("release.yml builds no archive for {other:?}"),
    })
}

pub struct FakeRelease {
    pub dir: TempDir,
    pub archive: String,
}

pub fn sha256_hex(path: &Path) -> Result<String> {
    let out = if cfg!(windows) {
        Command::new("pwsh")
            .args(["-NoProfile", "-Command"])
            .arg(format!(
                "(Get-FileHash -Algorithm SHA256 -LiteralPath '{}').Hash.ToLowerInvariant()",
                path.display()
            ))
            .output()?
    } else {
        Command::new("sh")
            .args([
                "-c",
                "if command -v sha256sum >/dev/null 2>&1; then sha256sum \"$1\"; else shasum -a 256 \"$1\"; fi",
                "sh",
            ])
            .arg(path)
            .output()?
    };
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
    let (exe, archive) = if cfg!(windows) {
        ("codemap.exe", format!("{stage_name}.zip"))
    } else {
        ("codemap", format!("{stage_name}.tar.gz"))
    };
    std::fs::copy(codemap_bin(), stage.join(exe))?;
    let packed = if cfg!(windows) {
        Command::new("pwsh")
            .current_dir(dir.path())
            .args(["-NoProfile", "-Command"])
            .arg(format!(
                "Compress-Archive -Path '{stage_name}' -DestinationPath '{archive}' -Force"
            ))
            .output()?
    } else {
        Command::new("tar")
            .current_dir(dir.path())
            .args(["-czf", &archive, &stage_name])
            .output()?
    };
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

fn serve_one(dir: &Path, mut stream: std::net::TcpStream) -> Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
    }
    let name = request
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .trim_start_matches('/');
    let found = if name.is_empty() || name.contains("..") {
        None
    } else {
        match std::fs::read(dir.join(name)) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
        }
    };
    let (status, body) = match found {
        Some(bytes) => ("200 OK", bytes),
        None => ("404 Not Found", Vec::new()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    std::io::copy(&mut reader, &mut std::io::sink())?;
    Ok(())
}

pub fn serve_directory(dir: PathBuf) -> Result<String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if let Err(error) = serve_one(&dir, stream) {
                eprintln!("test release server: {error:#}");
            }
        }
    });
    Ok(format!("http://{address}"))
}

pub fn installer_installs_a_verified_release_and_refuses_a_bad_checksum(
    shell: &str,
    shell_args: &[&str],
    script: &str,
    exe: &str,
) -> Result<()> {
    let release = fake_release()?;
    let base = serve_directory(release.dir.path().to_path_buf())?;
    let install_dir = TempDir::new()?;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join(script);
    let install = || -> Result<Output> {
        Ok(Command::new(shell)
            .args(shell_args)
            .arg(&script)
            .env("CODEMAP_RELEASE_BASE_URL", &base)
            .env("CODEMAP_INSTALL_DIR", install_dir.path())
            .env_remove("CODEMAP_VERSION")
            .output()?)
    };
    let installed = install_dir.path().join(exe);
    let ok = install()?;
    if !ok.status.success() {
        bail!(
            "{} must install the release: {}",
            script.display(),
            String::from_utf8_lossy(&ok.stderr)
        );
    }
    let version = Command::new(&installed).arg("--version").output()?;
    let expected = format!("codemap {}", env!("CARGO_PKG_VERSION"));
    if String::from_utf8_lossy(&version.stdout).trim() != expected {
        bail!(
            "the installed binary must print {expected}, got {}",
            String::from_utf8_lossy(&version.stdout)
        );
    }
    std::fs::remove_file(&installed)?;
    std::fs::write(
        release.dir.path().join("SHA256SUMS"),
        format!("{}  {}\n", "0".repeat(64), release.archive),
    )?;
    let bad = install()?;
    let stderr = String::from_utf8_lossy(&bad.stderr);
    if bad.status.success() || !stderr.contains("SHA-256 verification failed") || installed.exists()
    {
        bail!(
            "{} must refuse an archive whose SHA-256 differs and install nothing, got {}: {stderr}",
            script.display(),
            bad.status
        );
    }
    Ok(())
}
