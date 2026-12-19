#[cfg(target_os = "linux")]
mod hook_inputs;
#[cfg(target_os = "linux")]
mod support;

#[cfg(target_os = "linux")]
use std::{
    ffi::OsString,
    hint::black_box,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
use anyhow::{Context, Result, bail};
#[cfg(target_os = "linux")]
use codemap::{
    graph::Graph,
    history::{self, HistoryReport},
    hooks::{self, Action, HookAgent},
    inventory::{self, Extractors, Scan, SyncReport},
    repo::{self, Repo},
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
pub const COLD_SYNC_MODULES: usize = 24;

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
fn write_fixture_file(dir: &Path, rel: &str, text: &str) -> Result<()> {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
}

#[cfg(target_os = "linux")]
fn cold_sync_fixture() -> Result<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/bench/cold-sync-fixture");
    let expected_files = COLD_SYNC_MODULES * 6 + 12;
    if !dir.join(".git").is_dir() {
        std::fs::create_dir_all(&dir)?;
        support::git(&dir, &["init", "-q", "-b", "main"])?;
        support::git(&dir, &["config", "user.name", "Bench"])?;
        support::git(&dir, &["config", "user.email", "bench@example.com"])?;
        support::git(&dir, &["config", "commit.gpgsign", "false"])?;
        repo::init(&dir, false)?;
        write_fixture_file(
            &dir,
            "CODEOWNERS",
            "/ts/ @ts-team\n/rust/ @rust-team\n/py/ @py-team\n/go/ @go-team\n/sql/ @db-team\n",
        )?;
        write_fixture_file(
            &dir,
            "package.json",
            "{\n  \"name\": \"cold-sync-bench\",\n  \"private\": true,\n  \"type\": \"module\",\n  \"devDependencies\": { \"vitest\": \"^3.0.0\" }\n}\n",
        )?;
        write_fixture_file(
            &dir,
            "tsconfig.json",
            "{\n  \"compilerOptions\": {\n    \"target\": \"ES2022\",\n    \"module\": \"NodeNext\",\n    \"moduleResolution\": \"NodeNext\",\n    \"strict\": true\n  }\n}\n",
        )?;
        write_fixture_file(
            &dir,
            "Cargo.toml",
            "[package]\nname = \"cold-sync-bench\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\npath = \"rust/lib.rs\"\n",
        )?;
        write_fixture_file(&dir, "go.mod", "module example.com/coldsync\n\ngo 1.24\n")?;
        write_fixture_file(
            &dir,
            "pyproject.toml",
            "[project]\nname = \"cold-sync-bench\"\nversion = \"0.1.0\"\n",
        )?;
        write_fixture_file(
            &dir,
            "ts/shared.ts",
            "export interface Metric { readonly id: string; readonly value: number; }\nexport function normalize(value: number): number { return Math.max(0, value); }\n",
        )?;
        write_fixture_file(&dir, "py/__init__.py", "from .shared import normalize\n")?;
        write_fixture_file(
            &dir,
            "py/shared.py",
            "DEFAULT_LIMIT = 100\n\ndef normalize(value: int) -> int:\n    return max(0, value)\n",
        )?;
        write_fixture_file(
            &dir,
            "go/shared/shared.go",
            "package shared\n\nfunc Normalize(value int) int {\n\tif value < 0 {\n\t\treturn 0\n\t}\n\treturn value\n}\n",
        )?;

        let mut rust_lib = String::from("pub fn normalize(value: usize) -> usize { value }\n");
        for i in 0..COLD_SYNC_MODULES {
            let prev = i.saturating_sub(1);
            let ts_prev_import = if i > 0 {
                format!("import {{ compute{prev} }} from \"./mod_{prev}.ts\";\n")
            } else {
                String::new()
            };
            let ts_prev_call = if i > 0 {
                format!("compute{prev}(base)")
            } else {
                String::from("base")
            };
            write_fixture_file(
                &dir,
                &format!("ts/mod_{i}.ts"),
                &format!(
                    "import {{ normalize }} from \"./shared.ts\";\nimport type {{ Metric }} from \"./shared.ts\";\n{ts_prev_import}export class Service{i} {{\n  run(metric: Metric): number {{\n    const base = normalize(metric.value + {i});\n    return {ts_prev_call};\n  }}\n}}\nexport function compute{i}(value: number): number {{\n  return normalize(value + {i});\n}}\n"
                ),
            )?;
            write_fixture_file(
                &dir,
                &format!("ts/mod_{i}.test.ts"),
                &format!(
                    "import {{ compute{i}, Service{i} }} from \"./mod_{i}.ts\";\nexport function verify{i}(): number {{\n  return new Service{i}().run({{ id: \"m{i}\", value: compute{i}({i}) }});\n}}\n"
                ),
            )?;
            rust_lib.push_str(&format!("pub mod mod_{i};\n"));
            let rust_prev_use = if i > 0 {
                format!("use crate::mod_{prev}::compute_{prev};\n")
            } else {
                String::new()
            };
            let rust_prev_call = if i > 0 {
                format!("compute_{prev}(base)")
            } else {
                String::from("base")
            };
            write_fixture_file(
                &dir,
                &format!("rust/mod_{i}.rs"),
                &format!(
                    "use crate::normalize;\n{rust_prev_use}pub struct Worker{i};\nimpl Worker{i} {{\n    pub fn run(&self, input: usize) -> usize {{\n        let base = normalize(input + {i});\n        {rust_prev_call}\n    }}\n}}\npub fn compute_{i}(input: usize) -> usize {{\n    normalize(input + {i})\n}}\n"
                ),
            )?;
            let py_prev_import = if i > 0 {
                format!("from .mod_{prev} import compute_{prev}\n")
            } else {
                String::new()
            };
            let py_prev_call = if i > 0 {
                format!("compute_{prev}(base)")
            } else {
                String::from("base")
            };
            write_fixture_file(
                &dir,
                &format!("py/mod_{i}.py"),
                &format!(
                    "from .shared import normalize\n{py_prev_import}\nclass Handler{i}:\n    def run(self, value: int) -> int:\n        base = normalize(value + {i})\n        return {py_prev_call}\n\ndef compute_{i}(value: int) -> int:\n    return normalize(value + {i})\n"
                ),
            )?;
            write_fixture_file(
                &dir,
                &format!("go/pkg{i}/mod.go"),
                &format!(
                    "package pkg{i}\n\nimport \"example.com/coldsync/go/shared\"\n\ntype Service{i} struct{{}}\n\nfunc (Service{i}) Run(v int) int {{\n\treturn shared.Normalize(v + {i})\n}}\n"
                ),
            )?;
            write_fixture_file(
                &dir,
                &format!("sql/table_{i}.sql"),
                &format!(
                    "CREATE TABLE IF NOT EXISTS records_{i} (id INTEGER PRIMARY KEY, score INTEGER NOT NULL);\n"
                ),
            )?;
        }
        write_fixture_file(&dir, "rust/lib.rs", &rust_lib)?;
        support::git(&dir, &["add", "-A"])?;
        support::git(&dir, &["commit", "-q", "-m", "init cold sync fixture"])?;
    }
    let tracked = String::from_utf8(support::git(&dir, &["ls-files"])?)
        .context("git ls-files printed non-UTF-8")?
        .lines()
        .filter(|line| !line.is_empty())
        .count();
    if tracked != expected_files {
        bail!(
            "{} holds {tracked} tracked files, not {expected_files}; remove it so the fixture is rebuilt",
            dir.display()
        );
    }
    Ok(dir)
}

#[cfg(target_os = "linux")]
struct Index {
    repo: Repo,
    store: Store,
    extractors: Extractors,
    _pool_on_this_thread: ThreadPool,
}

#[cfg(target_os = "linux")]
fn open(dir: &Path) -> Result<Index> {
    inventory::extractor_identity()?;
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
        _pool_on_this_thread: pool,
    })
}

#[cfg(target_os = "linux")]
fn synced(dir: &Path) -> Result<Index> {
    let mut index = open(dir)?;
    inventory::sync(&index.repo, &mut index.store, &index.extractors)?;
    Ok(index)
}

#[cfg(target_os = "linux")]
fn remove_sqlite_files(db_path: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut raw = OsString::from(db_path.as_os_str());
        raw.push(suffix);
        let path = Path::new(&raw);
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).with_context(|| format!("removing {}", path.display()));
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn open_fresh(dir: &Path) -> Result<Index> {
    let repo = Repo::discover(dir)?
        .with_context(|| format!("{} is not a git work tree", dir.display()))?;
    remove_sqlite_files(&repo.db_path)?;
    open(dir)
}

#[cfg(target_os = "linux")]
fn prepare_corpora() {
    or_exit((|| -> Result<()> {
        cold_sync_fixture()?;
        support::history_fixture()?;
        let grafana = support::grafana_corpus()?;
        let repo = Repo::discover(&grafana)?
            .with_context(|| format!("{} is not a git work tree", grafana.display()))?;
        let mut store = Store::open(&repo.db_path)?;
        let extractors = Extractors::new()?;
        inventory::sync(&repo, &mut store, &extractors)?;
        Ok(())
    })());
}

#[cfg(target_os = "linux")]
fn empty_cold_sync() -> Index {
    or_exit(cold_sync_fixture().and_then(|dir| open_fresh(&dir)))
}

#[cfg(target_os = "linux")]
fn synced_corpus() -> Index {
    or_exit(support::grafana_corpus().and_then(|dir| synced(&dir)))
}

#[cfg(target_os = "linux")]
fn edited_corpus() -> Index {
    or_exit(support::grafana_corpus().and_then(|dir| {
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
    or_exit(support::grafana_corpus().and_then(|dir| {
        support::git(&dir, &["checkout", "--", EDITED_FILE])?;
        Ok(())
    }));
}

#[cfg(target_os = "linux")]
fn empty_history() -> Index {
    or_exit(support::history_fixture().and_then(|dir| open_fresh(&dir)))
}

#[cfg(target_os = "linux")]
fn run_hook(action: Action, input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    hooks::run(HookAgent::Claude, action, &mut input.as_bytes(), &mut out)?;
    Ok(out)
}

#[cfg(target_os = "linux")]
fn hook_input(action: Action) -> (Index, Action, String) {
    or_exit(support::grafana_corpus().and_then(|dir| {
        let index = synced(&dir)?;
        let inputs = HookInputs::new(&dir, SESSION)?;
        run_hook(
            Action::SessionEnd,
            &inputs.payload(Action::SessionEnd, SESSION)?,
        )?;
        let input = inputs.payload(action, SESSION)?;
        Ok((index, action, input))
    }))
}

#[cfg(target_os = "linux")]
#[library_benchmark]
#[bench::first(setup = empty_cold_sync)]
#[bench::unchanged(setup = synced_corpus)]
#[bench::one_file_changed(setup = edited_corpus, teardown = restore_edited_file)]
fn sync(mut index: Index) -> (Index, SyncReport, Scan) {
    let (report, scan) = or_exit(inventory::sync(
        &index.repo,
        &mut index.store,
        &index.extractors,
    ));
    (index, black_box(report), black_box(scan))
}

#[cfg(target_os = "linux")]
#[library_benchmark]
#[bench::load_and_rank(setup = synced_corpus)]
fn graph(index: Index) -> (Index, Vec<f64>) {
    let ranks = or_exit(
        Graph::load(index.store.conn()).and_then(|g| g.rank(&[], &index.repo.config.pagerank)),
    );
    (index, black_box(ranks))
}

#[cfg(target_os = "linux")]
#[library_benchmark]
#[bench::session_start(args = (Action::SessionStart), setup = hook_input)]
#[bench::pre_edit_first(args = (Action::PreEdit), setup = hook_input)]
#[bench::post_edit_unchanged(args = (Action::PostEdit), setup = hook_input)]
#[bench::session_end(args = (Action::SessionEnd), setup = hook_input)]
fn hook((index, action, input): (Index, Action, String)) -> (Index, Vec<u8>) {
    let out = or_exit(run_hook(action, &input));
    (index, black_box(out))
}

#[cfg(target_os = "linux")]
#[library_benchmark]
#[bench::full(setup = empty_history)]
fn history_update(mut index: Index) -> (Index, HistoryReport) {
    let report = or_exit(history::update(&index.repo, &mut index.store));
    (index, black_box(report))
}

#[cfg(target_os = "linux")]
library_benchmark_group!(
    name = measured,
    benchmarks = [sync, graph, hook, history_update]
);

#[cfg(target_os = "linux")]
main!(
    config = LibraryBenchmarkConfig::default().tool(
        Callgrind::with_args([
            "--cache-sim=no",
            "--trace-children=no",
            "--toggle-collect=std::sys::*thread_start*"
        ])
        .soft_limits([(EventKind::Ir, 5.0)])
    ),
    setup = prepare_corpora(),
    library_benchmark_groups = measured
);

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("the instruction-count benchmarks run under Valgrind, which needs Linux");
    std::process::ExitCode::FAILURE
}
