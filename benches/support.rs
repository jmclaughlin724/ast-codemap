use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail};
use codemap::repo;

pub const GRAFANA_REPO: &str = "grafana/grafana";
pub const GRAFANA_COMMIT: &str = "f293200029fa95d6a11f2e41be737520e671df44";
pub const HISTORY_COMMITS: usize = 60;
pub const COUPLED_PAIRS: usize = 6;

pub fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .with_context(|| format!("running git {args:?}"))?;
    if !out.status.success() {
        bail!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(out.stdout)
}

fn git_line(dir: &Path, args: &[&str]) -> Result<String> {
    let stdout = String::from_utf8(git(dir, args)?)
        .with_context(|| format!("git {args:?} printed text that is not UTF-8"))?;
    Ok(stdout.trim_end().to_string())
}

pub fn grafana_corpus() -> Result<PathBuf> {
    let dir = std::env::var_os("CODEMAP_BENCH_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target/bench"))
        .join("grafana");
    if !dir.join(".git").is_dir() {
        std::fs::create_dir_all(&dir)?;
        git(&dir, &["init", "-q"])?;
        git(
            &dir,
            &[
                "fetch",
                "-q",
                "--depth",
                "1",
                &format!("https://github.com/{GRAFANA_REPO}"),
                GRAFANA_COMMIT,
            ],
        )?;
        git(
            &dir,
            &[
                "-c",
                "advice.detachedHead=false",
                "-c",
                "filter.lfs.smudge=",
                "-c",
                "filter.lfs.process=",
                "-c",
                "filter.lfs.required=false",
                "checkout",
                "-q",
                "FETCH_HEAD",
            ],
        )?;
    }
    let head = git_line(&dir, &["rev-parse", "HEAD"])?;
    if head != GRAFANA_COMMIT {
        bail!(
            "{} is at {head}, not {GRAFANA_COMMIT}; remove it so the pinned commit is fetched",
            dir.display()
        );
    }
    if !dir.join(repo::CONFIG_FILE).is_file() {
        repo::init(&dir, false)?;
    }
    Ok(dir)
}

pub fn history_fixture() -> Result<PathBuf> {
    let dir = std::env::var_os("CODEMAP_BENCH_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target/bench"))
        .join("history-fixture");
    if !dir.join(".git").is_dir() {
        std::fs::create_dir_all(&dir)?;
        git(&dir, &["init", "-q", "-b", "main"])?;
        git(&dir, &["config", "user.name", "Bench"])?;
        git(&dir, &["config", "user.email", "bench@example.com"])?;
        git(&dir, &["config", "commit.gpgsign", "false"])?;
        repo::init(&dir, false)?;
        for i in 0..HISTORY_COMMITS {
            let pair = i % COUPLED_PAIRS;
            let code = dir.join(format!("src/mod_{pair}.ts"));
            let schema = dir.join(format!("src/schema_{pair}.sql"));
            if let Some(parent) = code.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&code, format!("export const v = {i};\n"))?;
            std::fs::write(&schema, format!("-- rev {i}\n"))?;
            git(&dir, &["add", "-A"])?;
            git(&dir, &["commit", "-q", "-m", &format!("commit {i}")])?;
        }
    }
    let commits = git_line(&dir, &["rev-list", "--count", "HEAD"])?;
    if commits != HISTORY_COMMITS.to_string() {
        bail!(
            "{} holds {commits} commits, not {HISTORY_COMMITS}; remove it so the fixture is rebuilt",
            dir.display()
        );
    }
    Ok(dir)
}
