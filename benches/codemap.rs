//! Criterion benchmarks over a fixed corpus: facebook/react at a pinned commit, fetched into
//! `target/bench/react` on first run. Criterion measures single operations in process, and the
//! `hooks` group times whole `codemap hook` invocations of the built binary
//! (`CARGO_BIN_EXE_codemap`), as Claude Code runs them.
//!
//! Run with `cargo bench`; compare against an earlier run with `cargo bench -- --baseline <name>`
//! after `cargo bench -- --save-baseline <name>` (criterion's documented baseline flags).

mod support;

use std::{
    hint::black_box,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use codemap::{
    graph::Graph,
    history,
    inventory::{self, Extractors},
    owners::CodeOwners,
    repo::Repo,
    store::Store,
};
use criterion::{Criterion, criterion_group, criterion_main};

/// The corpus work tree (`support::react_corpus`).
fn corpus() -> PathBuf {
    support::react_corpus().expect("preparing the facebook/react corpus")
}

/// The corpus's tracked files, work-tree relative.
fn tracked_files(dir: &Path) -> Vec<String> {
    String::from_utf8(support::git(dir, &["ls-files"]).expect("git ls-files"))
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
    let pre_edit_in = |session_id: String| {
        serde_json::to_string(&PreToolUseHookInput {
            agent_id: None,
            agent_type: None,
            cwd: cwd.clone(),
            effort: None,
            hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
            mcp_server: None,
            permission_mode: None,
            prompt_id: None,
            session_id,
            tool_input: edit.clone(),
            tool_name: "Edit".to_string(),
            tool_use_id: "u".to_string(),
            transcript_path: "/t".to_string(),
        })
        .expect("serializing PreToolUseHookInput")
    };
    let pre_edit = pre_edit_in("bench".to_string());
    // The index keeps each session's noted files, so a first edit needs a session id no earlier
    // run used.
    let run = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_nanos();
    let mut first_edits: u64 = 0;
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
        tool_input: edit.clone(),
        tool_name: "Edit".to_string(),
        tool_response: serde_json::Value::Object(serde_json::Map::new()),
        tool_use_id: "u".to_string(),
        transcript_path: "/t".to_string(),
    })
    .expect("serializing PostToolUseHookInput");
    let session_end = serde_json::to_string(&SessionEndHookInput {
        agent_id: None,
        agent_type: None,
        cwd: cwd.clone(),
        effort: None,
        hook_event_name: SessionEndHookInputHookEventName::SessionEnd,
        permission_mode: None,
        prompt_id: None,
        reason: ExitReason::Other,
        session_id: "bench".to_string(),
        transcript_path: "/t".to_string(),
    })
    .expect("serializing SessionEndHookInput");
    // Warm the index, and note the file once so `pre_edit_repeat` measures the repeat-edit path.
    hook("session-start", &session_start);
    hook("pre-edit", &pre_edit);
    let mut group = c.benchmark_group("hooks");
    group.bench_function("session_start", |b| {
        b.iter(|| hook("session-start", &session_start))
    });
    // Each iteration edits in a new session, so the hook takes the first-edit path: it syncs the
    // index and injects the file's context. Only the hook run is timed.
    group.bench_function("pre_edit_first", |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                first_edits += 1;
                let input = pre_edit_in(format!("bench-first-{run}-{first_edits}"));
                let start = Instant::now();
                hook("pre-edit", &input);
                total += start.elapsed();
            }
            total
        })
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

/// History benchmark over the generated co-change fixture (`support::history_fixture`), because
/// the React corpus is a `--depth 1` shallow clone.
fn history_bench(c: &mut Criterion) {
    let dir = support::history_fixture().expect("preparing the history fixture");
    let repo = Repo::discover(&dir)
        .expect("discover history fixture")
        .expect("git work tree");
    let mut store = Store::open(&repo.db_path).expect("opening index");
    let mut group = c.benchmark_group("history");
    group.sample_size(10);
    group.bench_function(format!("full_{}_commits", support::HISTORY_COMMITS), |b| {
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
