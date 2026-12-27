mod hook_inputs;
mod support;

use std::{
    hint::black_box,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use codemap::{
    generated::claude_code_hooks::{PreToolUseHookInput, PreToolUseHookInputHookEventName},
    graph::Graph,
    history,
    hooks::Action,
    inventory,
    lang::Extractors,
    owners::CodeOwners,
    repo::Repo,
    store::Store,
};
use criterion::{BenchmarkGroup, Criterion, measurement::WallTime};

fn bench_steps(
    group: &mut BenchmarkGroup<'_, WallTime>,
    name: &str,
    mut step: impl FnMut() -> Result<Duration>,
) -> Result<()> {
    let mut failure = None;
    group.bench_function(name, |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                if failure.is_some() {
                    break;
                }
                match step() {
                    Ok(elapsed) => total += elapsed,
                    Err(error) => failure = Some(error),
                }
            }
            total
        })
    });
    match failure {
        Some(error) => Err(error.context(format!("benchmark {name}"))),
        None => Ok(()),
    }
}

fn timed<T>(op: impl FnOnce() -> Result<T>) -> Result<Duration> {
    let start = Instant::now();
    black_box(op()?);
    Ok(start.elapsed())
}

fn tracked_files(dir: &Path) -> Result<Vec<String>> {
    let out = String::from_utf8(support::git(dir, &["ls-files"])?)
        .context("git ls-files printed a path that is not UTF-8")?;
    Ok(out.lines().map(str::to_string).collect())
}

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

fn codeowners(c: &mut Criterion, dir: &Path) -> Result<()> {
    let files = tracked_files(dir)?;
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
    Ok(())
}

fn work_tree(dir: &Path) -> Result<Repo> {
    Repo::discover(dir)?.with_context(|| format!("{} is not a git work tree", dir.display()))
}

fn index(c: &mut Criterion, dir: &Path) -> Result<()> {
    let repo = work_tree(dir)?;
    let ex = Extractors::new()?;
    let mut store = Store::open(&repo.db_path)?;
    let mut group = c.benchmark_group("index");
    group
        .sample_size(10)
        .measurement_time(Duration::from_secs(30));
    bench_steps(&mut group, "first_sync", || {
        let temp = tempfile::tempdir()?;
        let mut fresh = work_tree(dir)?;
        fresh.db_path = temp.path().join("index.sqlite3");
        let mut empty = Store::open(&fresh.db_path)?;
        timed(|| inventory::sync(&fresh, &mut empty, &ex))
    })?;
    inventory::sync(&repo, &mut store, &ex)?;
    bench_steps(&mut group, "resync_unchanged", || {
        timed(|| inventory::sync(&repo, &mut store, &ex))
    })?;
    group.finish();

    let mut group = c.benchmark_group("graph");
    bench_steps(&mut group, "load_and_pagerank", || {
        timed(|| Graph::load(store.conn())?.rank(&[], &repo.config.pagerank))
    })?;
    group.finish();
    Ok(())
}

fn hook(action: &str, input: &str) -> Result<()> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_codemap"))
        .args(["hook", action])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .context("spawning codemap")?;
    child
        .stdin
        .take()
        .context("codemap has no stdin pipe")?
        .write_all(input.as_bytes())
        .context("writing the hook input")?;
    let status = child.wait().context("waiting for codemap")?;
    if !status.success() {
        bail!("codemap hook {action} failed with {status}");
    }
    Ok(())
}

fn batch_pre_edit_payload(corpus: &Path, session_id: &str) -> Result<String> {
    let cwd = dunce::canonicalize(corpus)
        .context("resolving the corpus path")?
        .display()
        .to_string();
    Ok(serde_json::to_string(&PreToolUseHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd,
        effort: None,
        hook_event_name: PreToolUseHookInputHookEventName::PreToolUse,
        mcp_server: None,
        model: None,
        permission_mode: None,
        prompt_id: None,
        session_id: session_id.to_string(),
        tool_input: serde_json::json!({
            "files": [
                { "path": hook_inputs::EDITED_FILE, "content": "export const benchOne = 1;\n" },
                { "path": "public/app/features/alerting/unified/gma-rule-list/rule-row/BenchTwo.ts", "content": "export const benchTwo = 2;\n" }
            ]
        }),
        tool_name: "mcp__oxcgen__oxcgen_publish".to_string(),
        tool_use_id: "u-batch".to_string(),
        transcript_path: "/t".to_string(),
    })?)
}

fn hooks(c: &mut Criterion, corpus: &Path) -> Result<()> {
    let inputs = hook_inputs::HookInputs::new(corpus, "bench")?;
    let session_start = inputs.payload(Action::SessionStart, "bench")?;
    let pre_edit = inputs.payload(Action::PreEdit, "bench")?;
    let post_edit = inputs.payload(Action::PostEdit, "bench")?;
    let session_end = inputs.payload(Action::SessionEnd, "bench")?;
    let run = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("the system clock is before 1970")?
        .as_nanos();
    let mut first_edits: u64 = 0;
    hook("session-start", &session_start)?;
    hook("pre-edit", &pre_edit)?;
    let mut group = c.benchmark_group("hooks");
    bench_steps(&mut group, "session_start", || {
        timed(|| hook("session-start", &session_start))
    })?;
    bench_steps(&mut group, "pre_edit_first", || {
        first_edits += 1;
        let input = inputs.payload(Action::PreEdit, &format!("bench-first-{run}-{first_edits}"))?;
        timed(|| hook("pre-edit", &input))
    })?;
    bench_steps(&mut group, "pre_edit_repeat", || {
        timed(|| hook("pre-edit", &pre_edit))
    })?;
    let pre_edit_batch = batch_pre_edit_payload(corpus, "bench-batch")?;
    bench_steps(&mut group, "pre_edit_batch", || {
        timed(|| hook("pre-edit", &pre_edit_batch))
    })?;
    bench_steps(&mut group, "post_edit_unchanged", || {
        timed(|| hook("post-edit", &post_edit))
    })?;
    group.finish();
    hook("session-end", &session_end)
}

fn history_bench(c: &mut Criterion) -> Result<()> {
    let mut repo = work_tree(&support::history_fixture()?)?;
    let mut group = c.benchmark_group("history");
    group.sample_size(10);
    let name = format!("full_{}_commits", support::HISTORY_COMMITS);
    bench_steps(&mut group, &name, || {
        let temp = tempfile::tempdir()?;
        repo.db_path = temp.path().join("history.sqlite3");
        let mut empty = Store::open(&repo.db_path)?;
        timed(|| history::update(&repo, &mut empty))
    })?;
    group.finish();
    Ok(())
}

fn main() -> Result<()> {
    let corpus: PathBuf = support::grafana_corpus()?;
    let mut criterion = Criterion::default().configure_from_args();
    codeowners(&mut criterion, &corpus)?;
    index(&mut criterion, &corpus)?;
    hooks(&mut criterion, &corpus)?;
    history_bench(&mut criterion)?;
    criterion.final_summary();
    Ok(())
}
