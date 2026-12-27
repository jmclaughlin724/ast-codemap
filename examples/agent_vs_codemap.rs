#[path = "../benches/support.rs"]
mod support;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Context, Result, bail};
use codemap::{
    graph::Graph,
    history, inventory,
    lang::Extractors,
    render::{self, CoupledPair, Ctx},
    repo::{Lang, Repo, portable_schema_settings},
    store::Store,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use support::{COUPLED_PAIRS, GRAFANA_COMMIT, GRAFANA_REPO, HISTORY_COMMITS};

const TARGET_FILE: &str =
    "public/app/features/alerting/unified/gma-rule-list/rule-row/FolderPath.tsx";
const HUB_FOCUS: &str = "public/app/features/alerting/unified";
const SYMBOL_QUERIES: [&str; 2] = ["TemplateSrv", "BackendSrv"];
const HUB_COUNT: usize = 10;
const CRITERION_DIR: &str = "target/criterion";
const BENCH_HINT: &str = "run `cargo bench --bench codemap`";
const WIDGETS_JSON: &str = "docs/_generated/visual-widgets.json";
const WIDGETS_SCHEMA: &str = "schemas/reports/visual-widgets.schema.json";

fn git_paths(dir: &Path, args: &[&str]) -> Result<BTreeSet<String>> {
    let stdout = String::from_utf8(support::git(dir, args)?)
        .with_context(|| format!("git {args:?} printed a path that is not UTF-8"))?;
    Ok(stdout
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

fn to_f64(n: usize) -> Result<f64> {
    Ok(f64::from(u32::try_from(n).with_context(|| {
        format!("{n} does not fit the u32 range f64 converts exactly")
    })?))
}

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

struct Retrieval {
    precision: f64,
    recall: f64,
    f1: f64,
}

impl Retrieval {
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

fn visual_widgets_schema() -> schemars::Schema {
    portable_schema_settings()
        .into_generator()
        .into_root_schema_for::<VisualWidgets>()
}

#[test]
fn visual_widgets_schema_matches_the_rust_report() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(WIDGETS_SCHEMA);
    let recorded: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert_eq!(
        recorded,
        serde_json::to_value(visual_widgets_schema())?,
        "{WIDGETS_SCHEMA} is stale; regenerate with --schema-only"
    );
    Ok(())
}

fn write_visual_widgets_schema() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let schema = visual_widgets_schema();
    let path = root.join(WIDGETS_SCHEMA);
    std::fs::write(
        &path,
        format!("{}\n", serde_json::to_string_pretty(&schema)?),
    )
    .with_context(|| format!("writing {}", path.display()))?;
    println!("Wrote {}", path.display());
    Ok(())
}

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--schema-only") {
        return write_visual_widgets_schema();
    }
    let corpus_dir = support::grafana_corpus()?;
    let hist_dir = support::history_fixture()?;
    let ex = Extractors::new()?;

    let corpus_repo = Repo::discover(&corpus_dir)?
        .with_context(|| format!("{} is not a git work tree", corpus_dir.display()))?;
    let mut corpus_store = Store::open(&corpus_repo.db_path)?;
    let (corpus_sync, _) = inventory::sync(&corpus_repo, &mut corpus_store, &ex)?;
    let index_db_bytes = file_bytes(&corpus_repo.db_path)?;
    let corpus_ctx = Ctx {
        repo: &corpus_repo,
        store: &corpus_store,
    };
    let corpus_graph = Graph::load(corpus_store.conn())?;
    let import_edges: usize = (0..corpus_graph.len())
        .map(|node| corpus_graph.dependencies_of(node).count())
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

    println!("# codemap timings on {GRAFANA_REPO} and the co-change fixture");
    println!(
        "Corpus: {GRAFANA_REPO} @ {GRAFANA_COMMIT} + {HISTORY_COMMITS}-commit history-fixture ({} indexed files, {import_edges} import edges)\n",
        corpus_sync.files
    );

    let t0 = Instant::now();
    let imp = render::impact(&corpus_ctx, &[TARGET_FILE.to_string()], None, None)?;
    let impact_ms = elapsed_ms(t0);
    if imp.truncated {
        bail!(
            "codemap impact truncated its lists for {TARGET_FILE}; the JSON size would be partial"
        );
    }
    let impact_json_bytes = serde_json::to_string(&imp)?.len();
    println!(
        "1. Blast radius of `{TARGET_FILE}`: codemap impact in {impact_ms:.1} ms ({impact_json_bytes} B JSON)"
    );
    let blast_radius = BlastRadius {
        path: TARGET_FILE.to_string(),
        impact_ms,
        impact_json_bytes,
    };

    let t0 = Instant::now();
    let rmap = render::repo_map(&corpus_ctx, &[HUB_FOCUS.to_string()], Some(HUB_COUNT), None)?;
    let map_ms = elapsed_ms(t0);
    if !rmap
        .files
        .iter()
        .all(|f| f.path.starts_with(&format!("{HUB_FOCUS}/")))
    {
        bail!(
            "focused repo_map leaked out-of-focus files: {:?}",
            rmap.files.iter().map(|f| &f.path).collect::<Vec<_>>()
        );
    }
    println!("2. Hubs under `{HUB_FOCUS}`: codemap map of the top {HUB_COUNT} in {map_ms:.1} ms");
    let hub_discovery = Hubs {
        focus: HUB_FOCUS.to_string(),
        limit: HUB_COUNT,
        map_ms,
    };

    let mut symbols: Vec<SymbolLookup> = Vec::new();
    for query in SYMBOL_QUERIES {
        let t0 = Instant::now();
        let hits = render::symbol_search(&corpus_ctx, query, None, None, false, None, None)?;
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

    let t0 = Instant::now();
    let own = render::ownership(&hist_ctx, None, None)?;
    let ownership_ms = elapsed_ms(t0);
    if own.truncated {
        bail!(
            "codemap owners truncated its lists for the history fixture; the pair counts would be partial"
        );
    }
    let expected_pairs: BTreeSet<(String, String)> = (0..COUPLED_PAIRS)
        .map(|i| (format!("src/mod_{i}.ts"), format!("src/schema_{i}.sql")))
        .collect();
    let found_pairs: BTreeSet<(String, String)> = own
        .couplings
        .iter()
        .map(|c| ordered_pair(&c.a, &c.b))
        .collect();
    let tp_pairs = found_pairs.intersection(&expected_pairs).count();
    let fp_pairs = found_pairs.difference(&expected_pairs).count();
    let codemap_pairs = Retrieval::of(tp_pairs, found_pairs.len(), expected_pairs.len())?;
    let mut git_log_found: BTreeSet<(String, String)> = BTreeSet::new();
    for (code, _) in &expected_pairs {
        let changed_with = git_paths(
            &hist_dir,
            &["log", "--format=", "--name-only", "--full-diff", "--", code],
        )?;
        git_log_found.extend(
            changed_with
                .iter()
                .filter(|path| *path != code)
                .map(|path| ordered_pair(code, path)),
        );
    }
    let git_log_pairs = git_log_found.intersection(&expected_pairs).count();
    let git_log_false_pairs = git_log_found.difference(&expected_pairs).count();
    let git_log_recall_pct = ratio(git_log_pairs, expected_pairs.len())? * 100.0;
    let git_log_calls = expected_pairs.len();
    println!(
        "4. Co-changes (`history-fixture` — {COUPLED_PAIRS} `.ts` <-> `.sql` pairs across {HISTORY_COMMITS} commits):"
    );
    println!(
        "   - git log --name-only --full-diff, one call per `.ts` file ({git_log_calls} calls): {git_log_pairs}/{COUPLED_PAIRS} pairs, {git_log_false_pairs} false ({git_log_recall_pct:.1}% Recall)"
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
                repo: GRAFANA_REPO.to_string(),
                commit: GRAFANA_COMMIT.to_string(),
                indexed_files: corpus_sync.files,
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
                git_log_pairs,
                git_log_false_pairs,
                git_log_recall_pct,
                git_log_calls,
                ownership_ms,
                strongest_pair,
            },
            languages: Lang::ALL
                .iter()
                .map(|lang| lang.display_name().to_string())
                .collect(),
            micro: criterion_medians()?,
        })?;
    }

    Ok(())
}

fn ordered_pair(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

#[derive(Serialize, JsonSchema)]
#[schemars(
    deny_unknown_fields,
    description = "`docs/_generated/visual-widgets.json`: what `examples/agent_vs_codemap.rs` timed on the pinned\nbenchmark corpus, measured on its generated commit-history fixture, and read from Criterion's output."
)]
struct VisualWidgets {
    corpus: Corpus,
    blast_radius: BlastRadius,
    hubs: Hubs,
    #[schemars(description = "One record per query, in the order the program ran them.")]
    symbols: Vec<SymbolLookup>,
    coupling: CoChange,
    #[schemars(
        description = "The languages the measured binary extracts (`Lang::ALL`), by display name."
    )]
    languages: Vec<String>,
    #[schemars(
        description = "One record per benchmark directory under `target/criterion`, sorted by name."
    )]
    micro: Vec<MicroBench>,
}

#[derive(Serialize, JsonSchema)]
#[schemars(
    deny_unknown_fields,
    description = "The repository every measurement except `coupling` and `micro` ran against."
)]
struct Corpus {
    #[schemars(description = "GitHub `owner/name` of the corpus.")]
    repo: String,
    #[schemars(description = "The commit the corpus is checked out at.")]
    commit: String,
    #[schemars(
        description = "AST-indexed source files after `inventory::sync` (`SyncReport::files`)."
    )]
    indexed_files: usize,
    #[schemars(description = "Size of the SQLite index file on disk.")]
    index_db_bytes: usize,
    #[schemars(
        description = "Resolved file-to-file import edges, one per importer and target pair (`graph::Graph`)."
    )]
    import_edges: usize,
}

#[derive(Serialize, JsonSchema)]
#[schemars(
    deny_unknown_fields,
    description = "Task 1: the `render::impact` call for an edit to `path`."
)]
struct BlastRadius {
    #[schemars(description = "The edited file.")]
    path: String,
    #[schemars(description = "Wall time of the one in-process `render::impact` call.")]
    impact_ms: f64,
    #[schemars(description = "Size of that call's result serialized as JSON.")]
    impact_json_bytes: usize,
}

#[derive(Serialize, JsonSchema)]
#[schemars(
    deny_unknown_fields,
    description = "Task 2: the `render::repo_map` call for the top-ranked files of `focus`."
)]
struct Hubs {
    #[schemars(description = "The directory the map was focused on.")]
    focus: String,
    #[schemars(description = "How many top-ranked files the map was asked for.")]
    limit: usize,
    #[schemars(description = "Wall time of the one in-process `render::repo_map` call.")]
    map_ms: f64,
}

#[derive(Serialize, JsonSchema)]
#[schemars(
    deny_unknown_fields,
    description = "Task 3: the `render::symbol_search` call for declarations whose name contains `query`."
)]
struct SymbolLookup {
    query: String,
    #[schemars(description = "Wall time of the one in-process `render::symbol_search` call.")]
    search_ms: f64,
}

#[derive(Serialize, JsonSchema)]
#[schemars(
    deny_unknown_fields,
    description = "Task 4: logically coupled file pairs from `render::ownership` on a generated repository of\n`commits` commits, each changing one `.ts` file and its `.sql` file together."
)]
struct CoChange {
    #[schemars(description = "Commits the fixture holds.")]
    commits: usize,
    #[schemars(description = "`.ts` and `.sql` pairs the fixture changes together.")]
    pairs: usize,
    #[schemars(description = "Fixture pairs codemap reported.")]
    found_pairs: usize,
    #[schemars(description = "Pairs codemap reported that the fixture does not hold.")]
    false_pairs: usize,
    #[schemars(description = "`found_pairs / pairs` in percent.")]
    recall_pct: f64,
    #[schemars(
        description = "Fixture pairs that `git log --format= --name-only --full-diff -- <file>` listed, one call\nper `.ts` file of the fixture."
    )]
    git_log_pairs: usize,
    #[schemars(description = "Pairs those calls listed that the fixture does not hold.")]
    git_log_false_pairs: usize,
    #[schemars(description = "`git_log_pairs / pairs` in percent.")]
    git_log_recall_pct: f64,
    #[schemars(
        description = "`git log` calls the baseline made: one per `.ts` file of the fixture."
    )]
    git_log_calls: usize,
    #[schemars(description = "Wall time of the one in-process `render::ownership` call.")]
    ownership_ms: f64,
    #[schemars(
        description = "The first pair of `Ownership::couplings`, which lists the strongest first."
    )]
    strongest_pair: CoupledPair,
}

#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct MicroBench {
    #[schemars(description = "Criterion id, `<group directory>/<benchmark directory>`.")]
    name: String,
    #[schemars(
        description = "The median of `sample_measured_value / iteration_count` over the samples of\n`new/raw.csv`, in milliseconds."
    )]
    median_ms: f64,
}

#[derive(Deserialize)]
struct CriterionSample {
    sample_measured_value: f64,
    unit: String,
    iteration_count: f64,
}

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
    let path = root.join(WIDGETS_JSON);
    std::fs::write(
        &path,
        format!("{}\n", serde_json::to_string_pretty(widgets)?),
    )
    .with_context(|| format!("writing {}", path.display()))?;
    println!("Wrote {}", path.display());
    write_visual_widgets_schema()
}
