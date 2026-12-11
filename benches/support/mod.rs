//! The fixtures the Criterion benchmarks and `examples/agent_vs_codemap.rs` share: the pinned
//! `facebook/react` corpus and the generated co-change history. The example includes this file
//! with `#[path]`, so both build each fixture from one definition.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail};
use codemap::repo;

/// GitHub `owner/name` of the corpus.
pub const REACT_REPO: &str = "facebook/react";
/// The commit the corpus is checked out at.
pub const REACT_COMMIT: &str = "edae846a9a17442c00429f2b15375afbfa0376c9";
/// Commits the co-change fixture holds.
pub const HISTORY_COMMITS: usize = 60;
/// `.ts` and `.sql` pairs the co-change fixture changes together.
pub const COUPLED_PAIRS: usize = 6;

/// Runs git in `dir` and returns its stdout. A nonzero exit is an error that carries git's stderr.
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

/// The one line a git command prints, without its line break.
fn git_line(dir: &Path, args: &[&str]) -> Result<String> {
    let stdout = String::from_utf8(git(dir, args)?)
        .with_context(|| format!("git {args:?} printed text that is not UTF-8"))?;
    Ok(stdout.trim_end().to_string())
}

/// `target/bench/react`: the corpus, fetched at `REACT_COMMIT` on first use and configured with
/// `codemap init`. A checkout at another commit is an error, because every figure names the commit.
pub fn react_corpus() -> Result<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/bench/react");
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
                &format!("https://github.com/{REACT_REPO}"),
                REACT_COMMIT,
            ],
        )?;
        git(
            &dir,
            &[
                "-c",
                "advice.detachedHead=false",
                "checkout",
                "-q",
                "FETCH_HEAD",
            ],
        )?;
    }
    let head = git_line(&dir, &["rev-parse", "HEAD"])?;
    if head != REACT_COMMIT {
        bail!(
            "{} is at {head}, not {REACT_COMMIT}; remove it so the pinned commit is fetched",
            dir.display()
        );
    }
    if !dir.join(repo::CONFIG_FILE).is_file() {
        repo::init(&dir, false)?;
    }
    Ok(dir)
}

/// `target/bench/history-fixture`: `HISTORY_COMMITS` commits, where commit `i` changes
/// `src/mod_{i % COUPLED_PAIRS}.ts` and `src/schema_{i % COUPLED_PAIRS}.sql` together, so the
/// coupled pairs are known by construction. A fixture with another commit count is an error.
pub fn history_fixture() -> Result<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/bench/history-fixture");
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
