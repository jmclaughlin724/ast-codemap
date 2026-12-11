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
    graph::Graph,
    history,
    inventory::{self, Extractors},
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
        inventory::reset(&mut store)?;
        timed(|| inventory::sync(&repo, &mut store, &ex))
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

fn hooks(c: &mut Criterion, corpus: &Path) -> Result<()> {
    use codemap::generated::{
        claude_code_hooks::{
            ExitReason, PostToolUseHookInput, PostToolUseHookInputHookEventName,
            PreToolUseHookInput, PreToolUseHookInputHookEventName, SessionEndHookInput,
            SessionEndHookInputHookEventName, SessionStartHookInput,
            SessionStartHookInputHookEventName, SessionStartHookInputSource,
        },
        claude_code_tools::FileEditInput,
    };
    let dir = dunce::canonicalize(corpus).context("resolving the corpus path")?;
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
    })?;
    let edit = serde_json::to_value(&FileEditInput {
        file_path: file,
        new_string: "b".to_string(),
        old_string: "a".to_string(),
        replace_all: None,
    })?;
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
    };
    let pre_edit = pre_edit_in("bench".to_string())?;
    let run = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("the system clock is before 1970")?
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
    })?;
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
    })?;
    hook("session-start", &session_start)?;
    hook("pre-edit", &pre_edit)?;
    let mut group = c.benchmark_group("hooks");
    bench_steps(&mut group, "session_start", || {
        timed(|| hook("session-start", &session_start))
    })?;
    bench_steps(&mut group, "pre_edit_first", || {
        first_edits += 1;
        let input = pre_edit_in(format!("bench-first-{run}-{first_edits}"))?;
        timed(|| hook("pre-edit", &input))
    })?;
    bench_steps(&mut group, "pre_edit_repeat", || {
        timed(|| hook("pre-edit", &pre_edit))
    })?;
    bench_steps(&mut group, "post_edit_unchanged", || {
        timed(|| hook("post-edit", &post_edit))
    })?;
    group.finish();
    hook("session-end", &session_end)
}

fn history_bench(c: &mut Criterion) -> Result<()> {
    let repo = work_tree(&support::history_fixture()?)?;
    let mut store = Store::open(&repo.db_path)?;
    let mut group = c.benchmark_group("history");
    group.sample_size(10);
    let name = format!("full_{}_commits", support::HISTORY_COMMITS);
    bench_steps(&mut group, &name, || {
        inventory::reset(&mut store)?;
        timed(|| history::update(&repo, &mut store))
    })?;
    group.finish();
    Ok(())
}

fn main() -> Result<()> {
    let corpus: PathBuf = support::react_corpus()?;
    let mut criterion = Criterion::default().configure_from_args();
    codeowners(&mut criterion, &corpus)?;
    index(&mut criterion, &corpus)?;
    hooks(&mut criterion, &corpus)?;
    history_bench(&mut criterion)?;
    criterion.final_summary();
    Ok(())
}
