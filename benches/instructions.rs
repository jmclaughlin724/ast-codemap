#[cfg(target_os = "linux")]
mod hook_inputs;
#[cfg(target_os = "linux")]
mod support;

#[cfg(target_os = "linux")]
use std::{hint::black_box, path::Path};

#[cfg(target_os = "linux")]
use anyhow::{Context, Result};
#[cfg(target_os = "linux")]
use codemap::{
    graph::Graph,
    history::{self, HistoryReport},
    hooks::{self, Action, HookAgent},
    inventory::{self, Extractors, Scan, SyncReport},
    repo::Repo,
    store::Store,
};
#[cfg(target_os = "linux")]
use gungraun::{
    Callgrind, EventKind, LibraryBenchmarkConfig, library_benchmark, library_benchmark_group, main,
};
#[cfg(target_os = "linux")]
use hook_inputs::{EDITED_FILE, HookInputs};
#[cfg(target_os = "linux")]
use rayon::{ThreadPool, ThreadPoolBuilder};

#[cfg(target_os = "linux")]
const SESSION: &str = "instructions";

#[cfg(target_os = "linux")]
fn or_exit<T>(result: Result<T>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => {
            eprintln!("instruction benchmark failed: {error:#}");
            std::process::exit(1)
        }
    }
}

#[cfg(target_os = "linux")]
struct Index {
    repo: Repo,
    store: Store,
    extractors: Extractors,
    pool: ThreadPool,
}

#[cfg(target_os = "linux")]
fn open(dir: &Path) -> Result<Index> {
    let repo = Repo::discover(dir)?
        .with_context(|| format!("{} is not a git work tree", dir.display()))?;
    let store = Store::open(&repo.db_path)?;
    let pool = ThreadPoolBuilder::new()
        .num_threads(1)
        .use_current_thread()
        .build()
        .context("building a one-thread rayon pool on the benchmark thread")?;
    Ok(Index {
        repo,
        store,
        extractors: Extractors::new()?,
        pool,
    })
}

#[cfg(target_os = "linux")]
fn synced(dir: &Path) -> Result<Index> {
    let mut index = open(dir)?;
    inventory::sync(&index.repo, &mut index.store, &index.extractors)?;
    Ok(index)
}

#[cfg(target_os = "linux")]
fn empty_react() -> Index {
    or_exit(support::react_corpus().and_then(|dir| {
        let mut index = open(&dir)?;
        inventory::reset(&mut index.store)?;
        Ok(index)
    }))
}

#[cfg(target_os = "linux")]
fn synced_react() -> Index {
    or_exit(support::react_corpus().and_then(|dir| synced(&dir)))
}

#[cfg(target_os = "linux")]
fn edited_react() -> Index {
    or_exit(support::react_corpus().and_then(|dir| {
        let index = synced(&dir)?;
        let file = dir.join(EDITED_FILE);
        let mut text = std::fs::read_to_string(&file)
            .with_context(|| format!("reading {}", file.display()))?;
        text.push_str("\nexport const instructionBenchmarkEdit = 1;\n");
        std::fs::write(&file, text).with_context(|| format!("writing {}", file.display()))?;
        Ok(index)
    }))
}

#[cfg(target_os = "linux")]
fn restore_edited_file(_: (Index, SyncReport, Scan)) {
    or_exit(support::react_corpus().and_then(|dir| {
        support::git(&dir, &["checkout", "--", EDITED_FILE])?;
        Ok(())
    }));
}

#[cfg(target_os = "linux")]
fn empty_history() -> Index {
    or_exit(support::history_fixture().and_then(|dir| {
        let mut index = open(&dir)?;
        inventory::reset(&mut index.store)?;
        Ok(index)
    }))
}

#[cfg(target_os = "linux")]
fn run_hook(action: Action, input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    hooks::run(HookAgent::Claude, action, &mut input.as_bytes(), &mut out)?;
    Ok(out)
}

#[cfg(target_os = "linux")]
fn hook_input(action: Action) -> (Index, Action, String) {
    or_exit(support::react_corpus().and_then(|dir| {
        let index = synced(&dir)?;
        let inputs = HookInputs::new(&dir, SESSION)?;
        index
            .pool
            .install(|| run_hook(Action::SessionEnd, &inputs.session_end))?;
        let input = match action {
            Action::SessionStart => inputs.session_start,
            Action::PreEdit => inputs.pre_edit(SESSION)?,
            Action::PostEdit => inputs.post_edit,
            Action::SessionEnd => inputs.session_end,
            Action::History | Action::FileChanged => {
                anyhow::bail!("no instruction benchmark measures the {action:?} hook")
            }
        };
        Ok((index, action, input))
    }))
}

#[cfg(target_os = "linux")]
#[library_benchmark]
#[bench::first(setup = empty_react)]
#[bench::unchanged(setup = synced_react)]
#[bench::one_file_changed(setup = edited_react, teardown = restore_edited_file)]
fn sync(mut index: Index) -> (Index, SyncReport, Scan) {
    let (report, scan) = index.pool.install(|| {
        or_exit(inventory::sync(
            &index.repo,
            &mut index.store,
            &index.extractors,
        ))
    });
    (index, black_box(report), black_box(scan))
}

#[cfg(target_os = "linux")]
#[library_benchmark]
#[bench::load_and_rank(setup = synced_react)]
fn graph(index: Index) -> (Index, Vec<f64>) {
    let ranks = index.pool.install(|| {
        or_exit(
            Graph::load(index.store.conn()).and_then(|g| g.rank(&[], &index.repo.config.pagerank)),
        )
    });
    (index, black_box(ranks))
}

#[cfg(target_os = "linux")]
#[library_benchmark]
#[bench::session_start(args = (Action::SessionStart), setup = hook_input)]
#[bench::pre_edit_first(args = (Action::PreEdit), setup = hook_input)]
#[bench::post_edit_unchanged(args = (Action::PostEdit), setup = hook_input)]
#[bench::session_end(args = (Action::SessionEnd), setup = hook_input)]
fn hook((index, action, input): (Index, Action, String)) -> (Index, Vec<u8>) {
    let out = index.pool.install(|| or_exit(run_hook(action, &input)));
    (index, black_box(out))
}

#[cfg(target_os = "linux")]
#[library_benchmark]
#[bench::full(setup = empty_history)]
fn history_update(mut index: Index) -> (Index, HistoryReport) {
    let report = index
        .pool
        .install(|| or_exit(history::update(&index.repo, &mut index.store)));
    (index, black_box(report))
}

#[cfg(target_os = "linux")]
library_benchmark_group!(
    name = codemap,
    benchmarks = [sync, graph, hook, history_update]
);

#[cfg(target_os = "linux")]
main!(
    config = LibraryBenchmarkConfig::default().tool(
        Callgrind::with_args([
            "--cache-sim=no",
            "--toggle-collect=std::sys::*thread_start*"
        ])
        .soft_limits([(EventKind::Ir, 5.0)])
    ),
    library_benchmark_groups = codemap
);

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("the instruction-count benchmarks run under Valgrind, which needs Linux");
    std::process::ExitCode::FAILURE
}
