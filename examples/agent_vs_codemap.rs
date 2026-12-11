//! Times `codemap`'s answers on `facebook/react` and measures its co-change coupling on a
//! generated commit-history fixture whose coupled pairs are known by construction. Accuracy on
//! `facebook/react` is not measured here: `scripts/measure-oracle.mts` grades codemap and the
//! default searches against an independent TypeScript-compiler oracle, for the target, focus and
//! queries this program records.
//!
//! Run with:
//!   cargo run --release --example agent_vs_codemap
//!
//! With `CODEMAP_WRITE_VISUAL_WIDGETS` set it also writes what it measured to
//! `docs/_generated/visual-widgets.json` and that file's JSON Schema to
//! `schemas/reports/visual-widgets.schema.json`. The Criterion medians in that file come from
//! `target/criterion`, so run `cargo bench --bench codemap` first.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

use anyhow::{Context, Result, bail};
use codemap::{
    graph::Graph,
    history,
    inventory::{self, Extractors},
    render::{self, CoupledPair, Ctx},
    repo::{self, Repo},
    store::Store,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const REACT_REPO: &str = "facebook/react";
const REACT_COMMIT: &str = "edae846a9a17442c00429f2b15375afbfa0376c9";
const PIPELINE: &str = "compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts";
const COMPILER_SRC: &str = "compiler/packages/babel-plugin-react-compiler/src";
const SYMBOL_QUERIES: [&str; 2] = ["Environment", "lower"];
const HUB_COUNT: usize = 10;
const HISTORY_COMMITS: usize = 60;
const COUPLED_PAIRS: usize = 6;
const CRITERION_DIR: &str = "target/criterion";
const BENCH_HINT: &str = "run `cargo bench --bench codemap`";
const WIDGETS_JSON: &str = "docs/_generated/visual-widgets.json";
const WIDGETS_SCHEMA: &str = "schemas/reports/visual-widgets.schema.json";

/// Runs git in `dir` and returns its stdout. `git grep` exits 1 when nothing matches, which is a
/// result and not a failure.
fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    let no_match = args.first() == Some(&"grep") && out.status.code() == Some(1);
    if !(out.status.success() || no_match) {
        bail!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(out.stdout)
}

/// The non-empty lines of a git command that prints one path per line.
fn git_paths(dir: &Path, args: &[&str]) -> Result<BTreeSet<String>> {
    let stdout = String::from_utf8(git(dir, args)?)
        .with_context(|| format!("git {args:?} printed a path that is not UTF-8"))?;
    Ok(stdout
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

fn ensure_react_corpus() -> Result<PathBuf> {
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
    if !dir.join(repo::CONFIG_FILE).is_file() {
        repo::init(&dir, false)?;
    }
    Ok(dir)
}

fn ensure_history_fixture() -> Result<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/bench/history-fixture");
    if !dir.join(".git").is_dir() {
        std::fs::create_dir_all(&dir)?;
        git(&dir, &["init", "-q", "-b", "main"])?;
        git(&dir, &["config", "user.name", "Bench"])?;
        git(&dir, &["config", "user.email", "bench@example.com"])?;
        git(&dir, &["config", "commit.gpgsign", "false"])?;
        repo::init(&dir, false)?;
        for i in 0..HISTORY_COMMITS {
            let f1 = dir.join(format!("src/mod_{}.ts", i % COUPLED_PAIRS));
            let f2 = dir.join(format!("src/schema_{}.sql", i % COUPLED_PAIRS));
            if let Some(parent) = f1.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&f1, format!("export const v = {i};\n"))?;
            std::fs::write(&f2, format!("-- rev {i}\n"))?;
            git(&dir, &["add", "-A"])?;
            git(&dir, &["commit", "-q", "-m", &format!("commit {i}")])?;
        }
    }
    Ok(dir)
}

fn to_f64(n: usize) -> Result<f64> {
    Ok(f64::from(u32::try_from(n).with_context(|| {
        format!("{n} does not fit the u32 range f64 converts exactly")
    })?))
}

/// `num / den`. A zero denominator is an error, because every caller divides by something it
/// measured and expects to exist.
fn ratio(num: usize, den: usize) -> Result<f64> {
    if den == 0 {
        bail!("cannot divide {num} by a measured 0");
    }
    Ok(to_f64(num)? / to_f64(den)?)
}

fn file_bytes(path: &Path) -> Result<usize> {
    let len = std::fs::metadata(path)
        .with_context(|| format!("reading {}", path.display()))?
        .len();
    usize::try_from(len).with_context(|| format!("size of {}", path.display()))
}

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// Precision, recall and F1, in percent, of a retrieved set against a truth set.
struct Retrieval {
    precision: f64,
    recall: f64,
    f1: f64,
}

impl Retrieval {
    /// `retrieved` counts the true and the false positives. A search that retrieved nothing has
    /// precision 0, the information-retrieval convention. An empty truth set is an error.
    fn of(true_positives: usize, retrieved: usize, truth: usize) -> Result<Retrieval> {
        let precision = if retrieved == 0 {
            0.0
        } else {
            ratio(true_positives, retrieved)? * 100.0
        };
        let recall =
            ratio(true_positives, truth).context("recall against an empty truth set")? * 100.0;
        let f1 = if precision + recall == 0.0 {
            0.0
        } else {
            2.0 * precision * recall / (precision + recall)
        };
        Ok(Retrieval {
            precision,
            recall,
            f1,
        })
    }
}

fn main() -> Result<()> {
    let react_dir = ensure_react_corpus()?;
    let hist_dir = ensure_history_fixture()?;
    let ex = Extractors::new()?;

    let react_repo = Repo::discover(&react_dir)?
        .with_context(|| format!("{} is not a git work tree", react_dir.display()))?;
    let mut react_store = Store::open(&react_repo.db_path)?;
    let (react_sync, _) = inventory::sync(&react_repo, &mut react_store, &ex)?;
    let index_db_bytes = file_bytes(&react_repo.db_path)?;
    let react_ctx = Ctx {
        repo: &react_repo,
        store: &react_store,
    };
    let react_graph = Graph::load(react_store.conn())?;
    let import_edges: usize = (0..react_graph.len())
        .map(|node| react_graph.dependencies_of(node).count())
        .sum();

    let hist_repo = Repo::discover(&hist_dir)?
        .with_context(|| format!("{} is not a git work tree", hist_dir.display()))?;
    let mut hist_store = Store::open(&hist_repo.db_path)?;
    inventory::sync(&hist_repo, &mut hist_store, &ex)?;
    history::update(&hist_repo, &mut hist_store)?;
    let hist_ctx = Ctx {
        repo: &hist_repo,
        store: &hist_store,
    };

    println!("# codemap timings on {REACT_REPO} and the co-change fixture");
    println!(
        "Corpus: {REACT_REPO} @ {REACT_COMMIT} + {HISTORY_COMMITS}-commit history-fixture ({} indexed files, {import_edges} import edges)\n",
        react_sync.files
    );

    // -------------------------------------------------------------------------
    // Task 1: Blast radius of editing Entrypoint/Pipeline.ts
    // -------------------------------------------------------------------------
    let t0 = Instant::now();
    let imp = render::impact(&react_ctx, &[PIPELINE.to_string()], None, None)?;
    let impact_ms = elapsed_ms(t0);
    if imp.truncated {
        bail!("codemap impact truncated its lists for {PIPELINE}; the JSON size would be partial");
    }
    let impact_json_bytes = serde_json::to_string(&imp)?.len();
    println!(
        "1. Blast radius of `{PIPELINE}`: codemap impact in {impact_ms:.1} ms ({impact_json_bytes} B JSON)"
    );
    let blast_radius = BlastRadius {
        path: PIPELINE.to_string(),
        impact_ms,
        impact_json_bytes,
    };

    // -------------------------------------------------------------------------
    // Task 2: Core architectural hubs in babel-plugin-react-compiler/src
    // -------------------------------------------------------------------------
    let t0 = Instant::now();
    let rmap = render::repo_map(
        &react_ctx,
        &[COMPILER_SRC.to_string()],
        Some(HUB_COUNT),
        None,
    )?;
    let map_ms = elapsed_ms(t0);
    if !rmap
        .files
        .iter()
        .all(|f| f.path.starts_with(&format!("{COMPILER_SRC}/")))
    {
        bail!(
            "focused repo_map leaked out-of-focus files: {:?}",
            rmap.files.iter().map(|f| &f.path).collect::<Vec<_>>()
        );
    }
    println!(
        "2. Hubs under `{COMPILER_SRC}`: codemap map of the top {HUB_COUNT} in {map_ms:.1} ms"
    );
    let hub_discovery = Hubs {
        focus: COMPILER_SRC.to_string(),
        limit: HUB_COUNT,
        map_ms,
    };

    // -------------------------------------------------------------------------
    // Task 3: Symbol declaration lookup (`Environment` & `lower`)
    // -------------------------------------------------------------------------
    let mut symbols: Vec<SymbolLookup> = Vec::new();
    for query in SYMBOL_QUERIES {
        let t0 = Instant::now();
        let hits = render::symbol_search(&react_ctx, query, None, None, false, None, None)?;
        let search_ms = elapsed_ms(t0);
        if hits.truncated {
            bail!(
                "codemap symbols truncated its hits for `{query}`; the timing would cover a partial result"
            );
        }
        println!("3. Symbol lookup `{query}`: codemap symbols in {search_ms:.1} ms");
        symbols.push(SymbolLookup {
            query: query.to_string(),
            search_ms,
        });
    }
    println!();

    // -------------------------------------------------------------------------
    // Task 4: Hidden non-code co-change coupling (`history-fixture`, 60 commits)
    // -------------------------------------------------------------------------
    let t0 = Instant::now();
    let own = render::ownership(&hist_ctx, None, None)?;
    let ownership_ms = elapsed_ms(t0);
    if own.truncated {
        bail!(
            "codemap owners truncated its lists for the history fixture; the pair counts would be partial"
        );
    }
    let grep_sql_hits = git_paths(&hist_dir, &["grep", "-l", "schema_", "--", "src/*.ts"])?.len();
    let expected_pairs: BTreeSet<(String, String)> = (0..COUPLED_PAIRS)
        .map(|i| (format!("src/mod_{i}.ts"), format!("src/schema_{i}.sql")))
        .collect();
    let found_pairs: BTreeSet<(String, String)> = own
        .couplings
        .iter()
        .map(|c| {
            if c.a <= c.b {
                (c.a.clone(), c.b.clone())
            } else {
                (c.b.clone(), c.a.clone())
            }
        })
        .collect();
    let tp_pairs = found_pairs.intersection(&expected_pairs).count();
    let fp_pairs = found_pairs.difference(&expected_pairs).count();
    let codemap_pairs = Retrieval::of(tp_pairs, found_pairs.len(), expected_pairs.len())?;
    let grep_recall_pct = ratio(grep_sql_hits, expected_pairs.len())? * 100.0;
    println!(
        "4. Hidden Non-Code Co-Changes (`history-fixture` — {COUPLED_PAIRS} `.ts` <-> `.sql` pairs across {HISTORY_COMMITS} commits):"
    );
    println!(
        "   - Default Grep across `.ts` files: {grep_sql_hits}/{COUPLED_PAIRS} pairs found ({grep_recall_pct:.1}% Recall)"
    );
    println!(
        "   - codemap owners / file_context: {tp_pairs}/{COUPLED_PAIRS} pairs found ({:.1}% Precision, {:.1}% Recall, {:.1}% F1) in {ownership_ms:.1} ms",
        codemap_pairs.precision, codemap_pairs.recall, codemap_pairs.f1
    );
    let strongest_pair = own
        .couplings
        .into_iter()
        .next()
        .context("codemap owners found no coupled pair in the history fixture")?;

    if std::env::var_os("CODEMAP_WRITE_VISUAL_WIDGETS").is_some() {
        write_visual_widgets(&VisualWidgets {
            corpus: Corpus {
                repo: REACT_REPO.to_string(),
                commit: REACT_COMMIT.to_string(),
                indexed_files: react_sync.files,
                index_db_bytes,
                import_edges,
            },
            blast_radius,
            hubs: hub_discovery,
            symbols,
            coupling: CoChange {
                commits: HISTORY_COMMITS,
                pairs: COUPLED_PAIRS,
                found_pairs: tp_pairs,
                false_pairs: fp_pairs,
                recall_pct: codemap_pairs.recall,
                grep_pairs: grep_sql_hits,
                grep_recall_pct,
                ownership_ms,
                strongest_pair,
            },
            micro: criterion_medians()?,
        })?;
    }

    Ok(())
}

/// `docs/_generated/visual-widgets.json`: what `examples/agent_vs_codemap.rs` timed on the React
/// corpus, measured on its generated commit-history fixture, and read from Criterion's output.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct VisualWidgets {
    corpus: Corpus,
    blast_radius: BlastRadius,
    hubs: Hubs,
    /// One record per query, in the order the program ran them.
    symbols: Vec<SymbolLookup>,
    coupling: CoChange,
    /// One record per benchmark directory under `target/criterion`, sorted by name.
    micro: Vec<MicroBench>,
}

/// The repository every measurement except `coupling` and `micro` ran against.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct Corpus {
    /// GitHub `owner/name` of the corpus.
    repo: String,
    /// The commit the corpus is checked out at.
    commit: String,
    /// AST-indexed source files after `inventory::sync` (`SyncReport::files`).
    indexed_files: usize,
    /// Size of the SQLite index file on disk.
    index_db_bytes: usize,
    /// Resolved file-to-file import edges, one per importer and target pair (`graph::Graph`).
    import_edges: usize,
}

/// Task 1: the `render::impact` call for an edit to `path`.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct BlastRadius {
    /// The edited file.
    path: String,
    /// Wall time of the one in-process `render::impact` call.
    impact_ms: f64,
    /// Size of that call's result serialized as JSON.
    impact_json_bytes: usize,
}

/// Task 2: the `render::repo_map` call for the top-ranked files of `focus`.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct Hubs {
    /// The directory the map was focused on.
    focus: String,
    /// How many top-ranked files the map was asked for.
    limit: usize,
    /// Wall time of the one in-process `render::repo_map` call.
    map_ms: f64,
}

/// Task 3: the `render::symbol_search` call for declarations whose name contains `query`.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct SymbolLookup {
    query: String,
    /// Wall time of the one in-process `render::symbol_search` call.
    search_ms: f64,
}

/// Task 4: logically coupled file pairs from `render::ownership` on a generated repository of
/// `commits` commits, each changing one `.ts` file and its `.sql` file together.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct CoChange {
    /// Commits the fixture holds.
    commits: usize,
    /// `.ts` and `.sql` pairs the fixture changes together.
    pairs: usize,
    /// Fixture pairs codemap reported.
    found_pairs: usize,
    /// Pairs codemap reported that the fixture does not hold.
    false_pairs: usize,
    /// `found_pairs / pairs` in percent.
    recall_pct: f64,
    /// `.ts` files in which `git grep -l schema_` found a reference to a `.sql` file.
    grep_pairs: usize,
    /// `grep_pairs / pairs` in percent.
    grep_recall_pct: f64,
    /// Wall time of the one in-process `render::ownership` call.
    ownership_ms: f64,
    /// The first pair of `Ownership::couplings`, which lists the strongest first.
    strongest_pair: CoupledPair,
}

#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct MicroBench {
    /// Criterion id, `<group directory>/<benchmark directory>`.
    name: String,
    /// The median of `sample_measured_value / iteration_count` over the samples of
    /// `new/raw.csv`, in milliseconds.
    median_ms: f64,
}

/// One row of Criterion's `raw.csv`. The Criterion book documents this file as the stable
/// machine-readable output and calls the JSON files beside it private
/// (`book/src/user_guide/csv_output.md`); only the columns read here are named.
#[derive(Deserialize)]
struct CriterionSample {
    sample_measured_value: f64,
    unit: String,
    iteration_count: f64,
}

/// The median time per iteration of one `raw.csv`, in nanoseconds.
fn median_ns(path: &Path) -> Result<f64> {
    let mut reader = csv::Reader::from_path(path)
        .with_context(|| format!("missing Criterion samples {}; {BENCH_HINT}", path.display()))?;
    let mut per_iteration = Vec::new();
    for row in reader.deserialize() {
        let sample: CriterionSample =
            row.with_context(|| format!("unparsable Criterion sample in {}", path.display()))?;
        if sample.unit != "ns" {
            bail!("{} measures in {}, not ns", path.display(), sample.unit);
        }
        per_iteration.push(sample.sample_measured_value / sample.iteration_count);
    }
    per_iteration.sort_by(f64::total_cmp);
    let mid = per_iteration.len() / 2;
    let upper = per_iteration
        .get(mid)
        .with_context(|| format!("{} holds no sample; {BENCH_HINT}", path.display()))?;
    if per_iteration.len() % 2 == 1 {
        return Ok(*upper);
    }
    let lower = per_iteration
        .get(mid - 1)
        .with_context(|| format!("{} holds no sample; {BENCH_HINT}", path.display()))?;
    Ok((lower + upper) / 2.0)
}

/// The directories directly under `dir`, sorted.
fn subdirectories(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    let entries = std::fs::read_dir(dir)
        .with_context(|| format!("missing Criterion output {}; {BENCH_HINT}", dir.display()))?;
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn directory_name(dir: &Path) -> Result<&str> {
    dir.file_name()
        .and_then(|name| name.to_str())
        .with_context(|| format!("{} has no UTF-8 directory name", dir.display()))
}

/// The median of every benchmark Criterion has measured: each `<group>/<benchmark>` directory
/// that holds a `new` measurement directory. The `report` directories hold HTML and no `new`.
fn criterion_medians() -> Result<Vec<MicroBench>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(CRITERION_DIR);
    let mut micro = Vec::new();
    for group in subdirectories(&root)? {
        for bench in subdirectories(&group)? {
            let measurement = bench.join("new");
            if !measurement.is_dir() {
                continue;
            }
            micro.push(MicroBench {
                name: format!("{}/{}", directory_name(&group)?, directory_name(&bench)?),
                median_ms: median_ns(&measurement.join("raw.csv"))? / 1_000_000.0,
            });
        }
    }
    if micro.is_empty() {
        bail!(
            "no Criterion benchmark under {}; {BENCH_HINT}",
            root.display()
        );
    }
    Ok(micro)
}

fn write_visual_widgets(widgets: &VisualWidgets) -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let schema = schemars::schema_for!(VisualWidgets);
    for (rel, json) in [
        (WIDGETS_JSON, serde_json::to_string_pretty(widgets)?),
        (WIDGETS_SCHEMA, serde_json::to_string_pretty(&schema)?),
    ] {
        let path = root.join(rel);
        std::fs::write(&path, format!("{json}\n"))
            .with_context(|| format!("writing {}", path.display()))?;
        println!("Wrote {}", path.display());
    }
    Ok(())
}
