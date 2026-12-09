//! Criterion benchmarks over a fixed corpus: facebook/react at a pinned commit, fetched into
//! `target/bench/react` on first run. Criterion measures single operations in process, and the
//! `hooks` group times whole `codemap hook` invocations of the built binary
//! (`CARGO_BIN_EXE_codemap`), as Claude Code runs them.
//!
//! Run with `cargo bench`; compare against an earlier run with `cargo bench -- --baseline <name>`
//! after `cargo bench -- --save-baseline <name>` (criterion's documented baseline flags).

use std::{
    hint::black_box,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use codemap::{
    graph::Graph,
    history,
    inventory::{self, Extractors},
    owners::CodeOwners,
    repo::{self, Repo},
    store::Store,
};
use criterion::{Criterion, criterion_group, criterion_main};

const REACT: &str = "https://github.com/facebook/react";
const REACT_COMMIT: &str = "edae846a9a17442c00429f2b15375afbfa0376c9";

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .expect("running git");
    if !status.success() {
        panic!("git {args:?} failed with {status}");
    }
}

/// The corpus work tree, fetched at `REACT_COMMIT` and configured with `codemap init`.
fn corpus() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/bench/react");
    if !dir.join(".git").is_dir() {
        std::fs::create_dir_all(&dir).expect("creating the corpus directory");
        git(&dir, &["init", "-q"]);
        git(&dir, &["fetch", "-q", "--depth", "1", REACT, REACT_COMMIT]);
        git(
            &dir,
            &[
                "-c",
                "advice.detachedHead=false",
                "checkout",
                "-q",
                "FETCH_HEAD",
            ],
        );
    }
    if !dir.join(repo::CONFIG_FILE).is_file() {
        repo::init(&dir, false).expect("codemap init in the corpus");
    }
    dir
}

/// The corpus's tracked files, work-tree relative.
fn tracked_files(dir: &Path) -> Vec<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .arg("ls-files")
        .output()
        .expect("git ls-files");
    String::from_utf8(out.stdout)
        .expect("UTF-8 paths")
        .lines()
        .map(str::to_string)
        .collect()
}

/// A CODEOWNERS file with one rule per directory that holds tracked files, plus `*.md`: the
/// shape of a large monorepo's ownership file, built from the corpus itself.
fn codeowners_for(files: &[String]) -> String {
    let mut dirs: Vec<&str> = files
        .iter()
        .filter_map(|f| f.rsplit_once('/').map(|(d, _)| d))
        .collect();
    dirs.sort_unstable();
    dirs.dedup();
    let mut text: String = dirs
        .iter()
        .enumerate()
        .map(|(i, d)| format!("/{d}/ @team{i}\n"))
        .collect();
    text.push_str("*.md @docs\n");
    text
}

fn codeowners(c: &mut Criterion) {
    let dir = corpus();
    let files = tracked_files(&dir);
    let text = codeowners_for(&files);
    let mut group = c.benchmark_group("codeowners");
    group.bench_function("parse", |b| {
        b.iter(|| CodeOwners::parse("CODEOWNERS", black_box(&text)))
    });
    let owners = CodeOwners::parse("CODEOWNERS", &text);
    group.bench_function("owners_of_every_tracked_file", |b| {
        b.iter(|| {
            files
                .iter()
                .filter(|f| owners.owners_of(black_box(f)).is_some())
                .count()
        })
    });
    group.finish();
}

fn index(c: &mut Criterion) {
    let dir = corpus();
    let repo = Repo::discover(&dir)
        .expect("discovering the corpus")
        .expect("the corpus is a work tree");
    let ex = Extractors::new().expect("extractors");
    let mut store = Store::open(&repo.db_path).expect("opening the index");
    let mut group = c.benchmark_group("index");
    group
        .sample_size(10)
        .measurement_time(Duration::from_secs(30));
    // Each iteration empties the index first; only the sync is timed (criterion `iter_custom`).
    group.bench_function("first_sync", |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                inventory::reset(&mut store).expect("resetting the index");
                let start = Instant::now();
                black_box(inventory::sync(&repo, &mut store, &ex).expect("sync"));
                total += start.elapsed();
            }
            total
        })
    });
    inventory::sync(&repo, &mut store, &ex).expect("sync");
    group.bench_function("resync_unchanged", |b| {
        b.iter(|| inventory::sync(&repo, &mut store, &ex).expect("sync"))
    });
    group.finish();

    let mut group = c.benchmark_group("graph");
    group.bench_function("load_and_pagerank", |b| {
        b.iter(|| {
            let graph = Graph::load(store.conn()).expect("loading the graph");
            graph.rank(&[], &repo.config.pagerank).expect("pagerank")
        })
    });
    group.finish();
}

/// One `codemap hook <action>` run with `input` on stdin.
fn hook(action: &str, input: &str) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_codemap"))
        .args(["hook", action])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawning codemap");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("writing hook input");
    let status = child.wait().expect("waiting for codemap");
    if !status.success() {
        panic!("codemap hook {action} failed with {status}");
    }
}

fn hooks(c: &mut Criterion) {
    use codemap::generated::{
        claude_code_hooks::{
            ExitReason, PostToolUseHookInput, PostToolUseHookInputHookEventName,
            PreToolUseHookInput, PreToolUseHookInputHookEventName, SessionEndHookInput,
            SessionEndHookInputHookEventName, SessionStartHookInput,
            SessionStartHookInputHookEventName, SessionStartHookInputSource,
        },
        claude_code_tools::FileEditInput,
    };
    let dir = dunce::canonicalize(corpus()).expect("resolving the corpus");
    let cwd = dir.display().to_string();
    let file = dir
        .join("compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts")
        .display()
        .to_string();
    let session_start = serde_json::to_string(&SessionStartHookInput {
        agent_id: None,
        agent_type: None,
        context_tokens: None,
        cwd: cwd.clone(),
        effort: None,
        estimated_cache_write_usd: None,
        hook_event_name: SessionStartHookInputHookEventName::SessionStart,
        model: None,
        permission_mode: None,
        prompt_cache_likely_expired: None,
        prompt_id: None,
        seconds_since_last_response: None,
        session_id: "bench".to_string(),
        session_title: None,
        source: SessionStartHookInputSource::Startup,
        transcript_path: "/t".to_string(),
    })
    .expect("serializing SessionStartHookInput");
    let edit = serde_json::to_value(&FileEditInput {
        file_path: file,
        new_string: "b".to_string(),
        old_string: "a".to_string(),
        replace_all: None,
    })
    .expect("serializing FileEditInput");
    let pre_edit = serde_json::to_string(&PreToolUseHookInput {
        agent_id: None,
        agent_type: None,
        cwd: cwd.clone(),
        effort: None,
        hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
        mcp_server: None,
        permission_mode: None,
        prompt_id: None,
        session_id: "bench".to_string(),
        tool_input: edit.clone(),
        tool_name: "Edit".to_string(),
        tool_use_id: "u".to_string(),
        transcript_path: "/t".to_string(),
    })
    .expect("serializing PreToolUseHookInput");
    let post_edit = serde_json::to_string(&PostToolUseHookInput {
        agent_id: None,
        agent_type: None,
        cwd: cwd.clone(),
        duration_ms: None,
        effort: None,
        hook_event_name: PostToolUseHookInputHookEventName::PostToolUse,
        mcp_server: None,
        permission_mode: None,
        prompt_id: None,
        session_id: "bench".to_string(),
        tool_input: edit,
        tool_name: "Edit".to_string(),
        tool_response: serde_json::Value::Object(serde_json::Map::new()),
        tool_use_id: "u".to_string(),
        transcript_path: "/t".to_string(),
    })
    .expect("serializing PostToolUseHookInput");
    let session_end = serde_json::to_string(&SessionEndHookInput {
        agent_id: None,
        agent_type: None,
        cwd,
        effort: None,
        hook_event_name: SessionEndHookInputHookEventName::SessionEnd,
        permission_mode: None,
        prompt_id: None,
        reason: ExitReason::Other,
        session_id: "bench".to_string(),
        transcript_path: "/t".to_string(),
    })
    .expect("serializing SessionEndHookInput");
    // Warm the index, and note the file once so pre-edit measures the repeat-edit path.
    hook("session-start", &session_start);
    hook("pre-edit", &pre_edit);
    let mut group = c.benchmark_group("hooks");
    group.bench_function("session_start", |b| {
        b.iter(|| hook("session-start", &session_start))
    });
    group.bench_function("pre_edit_repeat", |b| {
        b.iter(|| hook("pre-edit", &pre_edit))
    });
    group.bench_function("post_edit_unchanged", |b| {
        b.iter(|| hook("post-edit", &post_edit))
    });
    group.finish();
    hook("session-end", &session_end);
}

/// Multi-commit history benchmark over a synthetic 60-commit fixture (the React corpus is a
/// `--depth 1` shallow clone).
fn history_bench(c: &mut Criterion) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/bench/history-fixture");
    if !dir.join(".git").is_dir() {
        std::fs::create_dir_all(&dir).expect("creating history fixture");
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "user.name", "Bench"]);
        git(&dir, &["config", "user.email", "bench@example.com"]);
        git(&dir, &["config", "commit.gpgsign", "false"]);
        repo::init(&dir, false).expect("init history fixture");
        for i in 0..60 {
            let f1 = dir.join(format!("src/mod_{}.ts", i % 6));
            let f2 = dir.join(format!("src/schema_{}.sql", i % 6));
            std::fs::create_dir_all(f1.parent().unwrap()).unwrap();
            std::fs::write(&f1, format!("export const v = {i};\n")).unwrap();
            std::fs::write(&f2, format!("-- rev {i}\n")).unwrap();
            git(&dir, &["add", "-A"]);
            git(&dir, &["commit", "-q", "-m", &format!("commit {i}")]);
        }
    }
    let repo = Repo::discover(&dir)
        .expect("discover history fixture")
        .expect("git work tree");
    let mut store = Store::open(&repo.db_path).expect("opening index");
    let mut group = c.benchmark_group("history");
    group.sample_size(10);
    group.bench_function("full_60_commits", |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                inventory::reset(&mut store).expect("reset");
                let start = Instant::now();
                black_box(history::update(&repo, &mut store).expect("history update"));
                total += start.elapsed();
            }
            total
        })
    });
    group.finish();
}

criterion_group!(benches, codeowners, index, hooks, history_bench);
criterion_main!(benches);
