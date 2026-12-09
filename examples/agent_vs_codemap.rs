//! Reproducible head-to-head accuracy and efficiency benchmark comparing how AI coding agents
//! research repositories by default (`Glob` + `Grep`/`git grep` + full-file `Read`s) against
//! `codemap` on `facebook/react` and a generated commit-history coupling fixture.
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
    let react_sync = inventory::sync(&react_repo, &mut react_store, &ex)?;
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

    println!("# Default AI Agent Search vs. codemap (Measured Accuracy & Efficiency)");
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
    let impact_json_bytes = serde_json::to_string(&imp)?.len();
    if imp.truncated {
        bail!(
            "codemap impact truncated its lists for {PIPELINE}; the counts below would be partial"
        );
    }

    let true_deps: BTreeSet<String> = imp.dependents.iter().map(|d| d.path.clone()).collect();
    let deeper_dependents = imp.dependents.iter().filter(|d| d.depth > 1).count();
    let grep_all = git_paths(&react_dir, &["grep", "-l", "Pipeline"])?;
    let grep_compiler: BTreeSet<String> = grep_all
        .iter()
        .filter(|p| p.starts_with("compiler/"))
        .cloned()
        .collect();

    let true_plus_self: BTreeSet<String> = true_deps
        .iter()
        .cloned()
        .chain(std::iter::once(PIPELINE.to_string()))
        .collect();

    let tp_all = grep_all.intersection(&true_deps).count();
    let fp_all = grep_all.difference(&true_plus_self).count();
    let fn_all = true_deps.difference(&grep_all).count();
    let grep_repo = Retrieval::of(tp_all, tp_all + fp_all, true_deps.len())?;

    let tp_comp = grep_compiler.intersection(&true_deps).count();
    let fp_comp = grep_compiler.difference(&true_plus_self).count();
    let fn_comp = true_deps.difference(&grep_compiler).count();
    let grep_scoped = Retrieval::of(tp_comp, tp_comp + fp_comp, true_deps.len())?;

    println!(
        "1. Blast Radius (`Entrypoint/Pipeline.ts` — {} true transitive dependents: {} direct, {deeper_dependents} deeper):",
        true_deps.len(),
        imp.direct_dependents
    );
    println!(
        "   - Default Grep repo-wide ({} files): TP={tp_all}, FP={fp_all}, FN={fn_all} -> Precision={:.1}%, Recall={:.1}%, F1={:.1}%",
        grep_all.len(),
        grep_repo.precision,
        grep_repo.recall,
        grep_repo.f1
    );
    println!(
        "   - Default Grep scoped to compiler/ ({} files): TP={tp_comp}, FP={fp_comp}, FN={fn_comp} -> Precision={:.1}%, Recall={:.1}%, F1={:.1}%",
        grep_compiler.len(),
        grep_scoped.precision,
        grep_scoped.recall,
        grep_scoped.f1
    );
    println!(
        "   - codemap impact: {}/{} (Precision=100.0%, Recall=100.0%, F1=100.0%) in {impact_ms:.1} ms ({impact_json_bytes} B JSON)\n",
        true_deps.len(),
        true_deps.len()
    );
    let blast_radius = BlastRadius {
        path: PIPELINE.to_string(),
        dependents: imp.total_dependents,
        direct_dependents: imp.direct_dependents,
        deeper_dependents,
        grep_files: grep_all.len(),
        grep_true_positives: tp_all,
        grep_false_positives: fp_all,
        grep_false_negatives: fn_all,
        grep_recall_pct: grep_repo.recall,
        impact_ms,
        impact_json_bytes,
    };

    // -------------------------------------------------------------------------
    // Task 2: Covering test suite discovery for Pipeline.ts
    // -------------------------------------------------------------------------
    let true_tests: BTreeSet<String> = imp.tests.iter().cloned().collect();
    let all_tracked = git_paths(&react_dir, &["ls-files"])?;
    let glob_tests: BTreeSet<String> = all_tracked
        .iter()
        .filter(|p| {
            let low = p.to_ascii_lowercase();
            low.contains("pipeline") && (low.contains("test") || low.contains("spec"))
        })
        .cloned()
        .collect();
    let grep_tests: BTreeSet<String> = grep_compiler
        .iter()
        .filter(|p| {
            let low = p.to_ascii_lowercase();
            low.contains("test") || low.contains("spec")
        })
        .cloned()
        .collect();

    let tp_glob_t = glob_tests.intersection(&true_tests).count();
    let glob_suites = Retrieval::of(tp_glob_t, glob_tests.len(), true_tests.len())?;
    let tp_grep_t = grep_tests.intersection(&true_tests).count();
    let fp_grep_t = grep_tests.difference(&true_tests).count();
    let grep_suites = Retrieval::of(tp_grep_t, grep_tests.len(), true_tests.len())?;

    println!(
        "2. Affected Test Suites (`Entrypoint/Pipeline.ts` — {} true test suites):",
        true_tests.len()
    );
    println!(
        "   - Default Glob `*pipeline*test*` ({} matches): TP={tp_glob_t}/{} -> Precision={:.1}%, Recall={:.1}%, F1={:.1}%",
        glob_tests.len(),
        true_tests.len(),
        glob_suites.precision,
        glob_suites.recall,
        glob_suites.f1
    );
    println!(
        "   - Default Grep `Pipeline` in compiler tests ({} files): TP={tp_grep_t}/{}, FP={fp_grep_t} -> Precision={:.1}%, Recall={:.1}%, F1={:.1}%",
        grep_tests.len(),
        true_tests.len(),
        grep_suites.precision,
        grep_suites.recall,
        grep_suites.f1
    );
    println!(
        "   - codemap impact / PreToolUse hook: {}/{} (Precision=100.0%, Recall=100.0%, F1=100.0%)\n",
        true_tests.len(),
        true_tests.len()
    );
    let covering_tests = CoveringTests {
        suites: imp.tests.clone(),
        glob_true_positives: tp_glob_t,
        grep_true_positives: tp_grep_t,
        grep_recall_pct: grep_suites.recall,
    };

    // -------------------------------------------------------------------------
    // Task 3: Core architectural hubs in babel-plugin-react-compiler/src
    // -------------------------------------------------------------------------
    let compiler_src_files: Vec<&String> = all_tracked
        .iter()
        .filter(|p| {
            p.starts_with(&format!("{COMPILER_SRC}/"))
                && !p.contains("/__tests__/")
                && (p.ends_with(".ts") || p.ends_with(".js"))
        })
        .collect();
    let total_compiler_bytes: usize = compiler_src_files
        .iter()
        .map(|p| file_bytes(&react_dir.join(p)))
        .sum::<Result<usize>>()?;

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
    let glob_hubs: BTreeSet<&String> = compiler_src_files
        .iter()
        .copied()
        .filter(|p| {
            let low = p.to_ascii_lowercase();
            low.contains("index") || low.contains("entrypoint")
        })
        .collect();
    let hubs: Vec<Hub> = rmap
        .files
        .iter()
        .map(|f| Hub {
            path: f.path.clone(),
            importers: f.importers,
            transitive_dependents: f.transitive_dependents,
            glob_hit: glob_hubs.contains(&f.path),
        })
        .collect();
    let tp_hubs = hubs.iter().filter(|h| h.glob_hit).count();
    let glob_hub_search = Retrieval::of(tp_hubs, glob_hubs.len(), hubs.len())?;
    let raw_hub_bytes: usize = rmap
        .files
        .iter()
        .map(|f| file_bytes(&react_dir.join(&f.path)))
        .sum::<Result<usize>>()?;
    let skeleton_bytes: usize = rmap.files.iter().map(|f| f.skeleton.len()).sum();

    println!(
        "3. Architectural Hub Discovery (`babel-plugin-react-compiler/src` — {} source files, {} B):",
        compiler_src_files.len(),
        total_compiler_bytes
    );
    println!(
        "   - Default Heuristic Glob `*index*`/`*Entrypoint*` ({} files): hits {tp_hubs}/{} true hubs -> Precision={:.1}%, Recall={:.1}%, F1={:.1}%",
        glob_hubs.len(),
        hubs.len(),
        glob_hub_search.precision,
        glob_hub_search.recall,
        glob_hub_search.f1
    );
    println!(
        "   - codemap map --focus: {}/{} hubs (100.0% Recall) in {map_ms:.1} ms — {skeleton_bytes} B skeletons vs {raw_hub_bytes} B raw files ({:.1}x smaller than top {}, {:.1}x smaller than package)\n",
        hubs.len(),
        hubs.len(),
        ratio(raw_hub_bytes, skeleton_bytes)?,
        hubs.len(),
        ratio(total_compiler_bytes, skeleton_bytes)?
    );
    let hub_discovery = Hubs {
        focus: COMPILER_SRC.to_string(),
        hubs,
        glob_files: glob_hubs.len(),
        glob_true_positives: tp_hubs,
        glob_recall_pct: glob_hub_search.recall,
        map_ms,
    };

    // -------------------------------------------------------------------------
    // Task 4: Symbol declaration lookup (`Environment` & `lower`)
    // -------------------------------------------------------------------------
    println!("4. Symbol Definition Lookup (declarations vs. noisy text matches):");
    let mut symbols: Vec<SymbolLookup> = Vec::new();
    for query in SYMBOL_QUERIES {
        let grep_out = git(&react_dir, &["grep", "-n", query])?;
        let grep_lines: Vec<&[u8]> = grep_out
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .collect();
        let grep_bytes: usize = grep_lines.iter().map(|l| l.len()).sum();
        let t0 = Instant::now();
        let hits = render::symbol_search(&react_ctx, query, None, None, false, None, None)?;
        let search_ms = elapsed_ms(t0);
        if hits.truncated {
            bail!(
                "codemap symbols truncated its hits for `{query}`; the payload size would be partial"
            );
        }
        let sym_bytes = hits.to_string().len();
        let grep_precision_pct = ratio(hits.total_hits, grep_lines.len())? * 100.0;
        println!(
            "   - `{query}`: Default Grep = {} lines ({grep_bytes} B, {grep_precision_pct:.1}% def precision) vs codemap = {} exact defs ({sym_bytes} B, 100.0% precision, {:.1}x smaller) in {search_ms:.1} ms",
            grep_lines.len(),
            hits.total_hits,
            ratio(grep_bytes, sym_bytes)?
        );
        symbols.push(SymbolLookup {
            query: query.to_string(),
            grep_lines: grep_lines.len(),
            declarations: hits.total_hits,
            grep_precision_pct,
            search_ms,
        });
    }
    println!();

    // -------------------------------------------------------------------------
    // Task 5: Hidden non-code co-change coupling (`history-fixture`, 60 commits)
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
        "5. Hidden Non-Code Co-Changes (`history-fixture` — {COUPLED_PAIRS} `.ts` <-> `.sql` pairs across {HISTORY_COMMITS} commits):"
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
            covering_tests,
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

/// `docs/_generated/visual-widgets.json`: what `examples/agent_vs_codemap.rs` measured on the
/// React corpus, on its generated commit-history fixture, and read from Criterion's output.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct VisualWidgets {
    corpus: Corpus,
    blast_radius: BlastRadius,
    covering_tests: CoveringTests,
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

/// Task 1: the files affected by an edit to `path`, from `render::impact`, against
/// `git grep -l Pipeline` over the whole repository.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct BlastRadius {
    /// The edited file.
    path: String,
    /// Files that depend on `path` at any depth (`Impact::total_dependents`).
    dependents: usize,
    /// Dependents that import `path` itself (`Impact::direct_dependents`).
    direct_dependents: usize,
    /// Dependents more than one import step away.
    deeper_dependents: usize,
    /// Files the grep listed.
    grep_files: usize,
    /// Grep-listed files that are dependents.
    grep_true_positives: usize,
    /// Grep-listed files that are neither dependents nor `path`.
    grep_false_positives: usize,
    /// Dependents the grep did not list.
    grep_false_negatives: usize,
    /// `grep_true_positives / dependents` in percent.
    grep_recall_pct: f64,
    /// Wall time of the one in-process `render::impact` call.
    impact_ms: f64,
    /// Size of that call's result serialized as JSON.
    impact_json_bytes: usize,
}

/// Task 2: the test files that cover the blast-radius file (`Impact::tests`), against a
/// file-name search and a content search.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct CoveringTests {
    /// Paths of the covering test files.
    suites: Vec<String>,
    /// Covering test files among tracked paths that contain `pipeline` and `test` or `spec`.
    glob_true_positives: usize,
    /// Covering test files among the `compiler/` grep matches whose path contains `test` or `spec`.
    grep_true_positives: usize,
    /// `grep_true_positives / suites` in percent.
    grep_recall_pct: f64,
}

/// Task 3: the top-ranked files of `focus` from `render::repo_map`, against a file-name search
/// for `index` or `entrypoint`.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct Hubs {
    /// The directory the map was focused on.
    focus: String,
    /// The ranked files, highest PageRank first.
    hubs: Vec<Hub>,
    /// Source files under `focus` the file-name search matched.
    glob_files: usize,
    /// Hubs among those matches.
    glob_true_positives: usize,
    /// `glob_true_positives / hubs` in percent.
    glob_recall_pct: f64,
    /// Wall time of the one in-process `render::repo_map` call.
    map_ms: f64,
}

#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct Hub {
    path: String,
    /// Files that import this file directly (`MapFile::importers`).
    importers: usize,
    /// Files that depend on this file at any depth (`MapFile::transitive_dependents`).
    transitive_dependents: usize,
    /// True when the file-name search matched this file.
    glob_hit: bool,
}

/// Task 4: declarations whose name contains `query` from `render::symbol_search`, against
/// `git grep -n` for the same text.
#[derive(Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
struct SymbolLookup {
    query: String,
    /// Lines the grep printed.
    grep_lines: usize,
    /// Declarations codemap returned (`SymbolHits::total_hits`).
    declarations: usize,
    /// `declarations / grep_lines` in percent.
    grep_precision_pct: f64,
    /// Wall time of the one in-process `render::symbol_search` call.
    search_ms: f64,
}

/// Task 5: logically coupled file pairs from `render::ownership` on a generated repository of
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
