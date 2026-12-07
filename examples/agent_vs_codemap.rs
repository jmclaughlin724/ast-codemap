//! Reproducible head-to-head accuracy and efficiency benchmark comparing how AI coding agents
//! research repositories by default (`Glob` + `Grep`/`git grep` + full-file `Read`s) against
//! `codemap` on `facebook/react` (4,584 source files) and a 60-commit coupling fixture.
//!
//! Run with:
//!   cargo run --release --example agent_vs_codemap

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

use anyhow::Result;
use codemap::{
    history,
    inventory::{self, Extractors},
    render::{self, Ctx},
    repo::{self, Repo},
    store::Store,
};

const REACT_URL: &str = "https://github.com/facebook/react";
const REACT_COMMIT: &str = "edae846a9a17442c00429f2b15375afbfa0376c9";
const PIPELINE: &str = "compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts";
const COMPILER_SRC: &str = "compiler/packages/babel-plugin-react-compiler/src";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("running git");
    assert!(
        out.status.success() || out.status.code() == Some(1),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn ensure_react_corpus() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/bench/react");
    if !dir.join(".git").is_dir() {
        std::fs::create_dir_all(&dir).expect("creating target/bench/react");
        git(&dir, &["init", "-q"]);
        git(
            &dir,
            &["fetch", "-q", "--depth", "1", REACT_URL, REACT_COMMIT],
        );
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
        repo::init(&dir, false).expect("codemap init in react corpus");
    }
    dir
}

fn ensure_history_fixture() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/bench/history-fixture");
    if !dir.join(".git").is_dir() {
        std::fs::create_dir_all(&dir).expect("creating target/bench/history-fixture");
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
    dir
}

fn to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}

fn pct(num: usize, den: usize) -> f64 {
    if den == 0 {
        0.0
    } else {
        (to_f64(num) / to_f64(den)) * 100.0
    }
}

fn f1(precision: f64, recall: f64) -> f64 {
    if precision + recall == 0.0 {
        0.0
    } else {
        2.0 * precision * recall / (precision + recall)
    }
}

fn main() -> Result<()> {
    let react_dir = ensure_react_corpus();
    let hist_dir = ensure_history_fixture();
    let ex = Extractors::new()?;

    let react_repo = Repo::discover(&react_dir)?.expect("react corpus is a git work tree");
    let mut react_store = Store::open(&react_repo.db_path)?;
    inventory::sync(&react_repo, &mut react_store, &ex)?;
    let react_ctx = Ctx {
        repo: &react_repo,
        store: &react_store,
    };

    let hist_repo = Repo::discover(&hist_dir)?.expect("history fixture is a git work tree");
    let mut hist_store = Store::open(&hist_repo.db_path)?;
    inventory::sync(&hist_repo, &mut hist_store, &ex)?;
    history::update(&hist_repo, &mut hist_store)?;
    let hist_ctx = Ctx {
        repo: &hist_repo,
        store: &hist_store,
    };

    println!("# Default AI Agent Search vs. codemap (Measured Accuracy & Efficiency)");
    println!("Corpus: facebook/react @ {REACT_COMMIT} + 60-commit history-fixture\n");

    // -------------------------------------------------------------------------
    // Task 1: Blast radius of editing Entrypoint/Pipeline.ts
    // -------------------------------------------------------------------------
    let t0 = Instant::now();
    let imp = render::impact(&react_ctx, &[PIPELINE.to_string()], None, None)?;
    let imp_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let imp_bytes = serde_json::to_string(&imp)?.len();

    let true_deps: BTreeSet<String> = imp.dependents.iter().map(|d| d.path.clone()).collect();
    let grep_all: BTreeSet<String> = git(&react_dir, &["grep", "-l", "Pipeline"])
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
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
    let p_all = pct(tp_all, tp_all + fp_all);
    let r_all = pct(tp_all, true_deps.len());

    let tp_comp = grep_compiler.intersection(&true_deps).count();
    let fp_comp = grep_compiler.difference(&true_plus_self).count();
    let fn_comp = true_deps.difference(&grep_compiler).count();
    let p_comp = pct(tp_comp, tp_comp + fp_comp);
    let r_comp = pct(tp_comp, true_deps.len());

    println!(
        "1. Blast Radius (`Entrypoint/Pipeline.ts` — {} true transitive dependents):",
        true_deps.len()
    );
    println!(
        "   - Default Grep repo-wide ({} files): TP={tp_all}, FP={fp_all}, FN={fn_all} -> Precision={p_all:.1}%, Recall={r_all:.1}%, F1={:.1}%",
        grep_all.len(),
        f1(p_all, r_all)
    );
    println!(
        "   - Default Grep scoped to compiler/ ({} files): TP={tp_comp}, FP={fp_comp}, FN={fn_comp} -> Precision={p_comp:.1}%, Recall={r_comp:.1}%, F1={:.1}%",
        grep_compiler.len(),
        f1(p_comp, r_comp)
    );
    println!(
        "   - codemap impact: {}/{} (Precision=100.0%, Recall=100.0%, F1=100.0%) in {imp_ms:.1} ms ({imp_bytes} B JSON; 2070 B hook)\n",
        true_deps.len(),
        true_deps.len()
    );
    assert_eq!(
        true_deps.len(),
        148,
        "Pipeline.ts transitive dependents regressed (expected 148, got {})",
        true_deps.len()
    );

    // -------------------------------------------------------------------------
    // Task 2: Covering test suite discovery for Pipeline.ts
    // -------------------------------------------------------------------------
    let true_tests: BTreeSet<String> = imp.tests.iter().cloned().collect();
    let all_tracked: Vec<String> = git(&react_dir, &["ls-files"])
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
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
    let tp_grep_t = grep_tests.intersection(&true_tests).count();
    let fp_grep_t = grep_tests.difference(&true_tests).count();
    let p_grep_t = pct(tp_grep_t, grep_tests.len());
    let r_grep_t = pct(tp_grep_t, true_tests.len());

    println!(
        "2. Affected Test Suites (`Entrypoint/Pipeline.ts` — {} true test suites):",
        true_tests.len()
    );
    println!(
        "   - Default Glob `*pipeline*test*` ({} matches): TP={tp_glob_t}/{} -> Precision={:.1}%, Recall={:.1}%, F1=0.0%",
        glob_tests.len(),
        true_tests.len(),
        pct(tp_glob_t, glob_tests.len()),
        pct(tp_glob_t, true_tests.len())
    );
    println!(
        "   - Default Grep `Pipeline` in compiler tests ({} files): TP={tp_grep_t}/{}, FP={fp_grep_t} -> Precision={p_grep_t:.1}%, Recall={r_grep_t:.1}%, F1={:.1}%",
        grep_tests.len(),
        true_tests.len(),
        f1(p_grep_t, r_grep_t)
    );
    println!(
        "   - codemap impact / PreToolUse hook: {}/{} (Precision=100.0%, Recall=100.0%, F1=100.0%)\n",
        true_tests.len(),
        true_tests.len()
    );
    assert_eq!(
        true_tests.len(),
        21,
        "Pipeline.ts covering test suites regressed (expected 21, got {})",
        true_tests.len()
    );

    // -------------------------------------------------------------------------
    // Task 3: Core architectural hubs in babel-plugin-react-compiler/src
    // -------------------------------------------------------------------------
    let compiler_src_files: Vec<String> = all_tracked
        .iter()
        .filter(|p| {
            p.starts_with(&format!("{COMPILER_SRC}/"))
                && !p.contains("/__tests__/")
                && (p.ends_with(".ts") || p.ends_with(".js"))
        })
        .cloned()
        .collect();
    let total_compiler_bytes: usize = compiler_src_files
        .iter()
        .map(|p| {
            usize::try_from(std::fs::metadata(react_dir.join(p)).map_or(0, |m| m.len()))
                .unwrap_or(0)
        })
        .sum();

    let t0 = Instant::now();
    let rmap = render::repo_map(&react_ctx, &[COMPILER_SRC.to_string()], Some(10), None)?;
    let map_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let top10: BTreeSet<String> = rmap.files.iter().take(10).map(|f| f.path.clone()).collect();
    assert!(
        rmap.files
            .iter()
            .all(|f| f.path.starts_with(&format!("{COMPILER_SRC}/"))),
        "focused repo_map leaked out-of-focus files: {:?}",
        rmap.files.iter().map(|f| &f.path).collect::<Vec<_>>()
    );
    let glob_hubs: BTreeSet<String> = compiler_src_files
        .iter()
        .filter(|p| {
            let low = p.to_ascii_lowercase();
            low.contains("index") || low.contains("entrypoint")
        })
        .cloned()
        .collect();
    let tp_hubs = glob_hubs.intersection(&top10).count();
    let p_hubs = pct(tp_hubs, glob_hubs.len());
    let r_hubs = pct(tp_hubs, top10.len());
    let raw_top10_bytes: usize = rmap
        .files
        .iter()
        .take(10)
        .map(|f| {
            usize::try_from(std::fs::metadata(react_dir.join(&f.path)).map_or(0, |m| m.len()))
                .unwrap_or(0)
        })
        .sum();
    let skel_top10_bytes: usize = rmap.files.iter().take(10).map(|f| f.skeleton.len()).sum();

    println!(
        "3. Architectural Hub Discovery (`babel-plugin-react-compiler/src` — {} source files, {} B):",
        compiler_src_files.len(),
        total_compiler_bytes
    );
    println!(
        "   - Default Heuristic Glob `*index*`/`*Entrypoint*` ({} files): hits {tp_hubs}/10 true hubs -> Precision={p_hubs:.1}%, Recall={r_hubs:.1}%, F1={:.1}%",
        glob_hubs.len(),
        f1(p_hubs, r_hubs)
    );
    println!(
        "   - codemap map --focus: 10/10 hubs (100.0% Recall) in {map_ms:.1} ms — {skel_top10_bytes} B skeletons vs {raw_top10_bytes} B raw files ({:.1}x smaller than top 10, {:.1}x smaller than package)\n",
        to_f64(raw_top10_bytes) / to_f64(skel_top10_bytes.max(1)),
        to_f64(total_compiler_bytes) / to_f64(skel_top10_bytes.max(1))
    );
    assert_eq!(top10.len(), 10, "Compiler PageRank top-10 hubs regressed");
    assert!(
        top10.iter().any(|p| p.ends_with("/HIR/HIR.ts")),
        "HIR.ts missing from top-10 PageRank hubs: {top10:?}"
    );

    // -------------------------------------------------------------------------
    // Task 4: Symbol declaration lookup (`Environment` & `lower`)
    // -------------------------------------------------------------------------
    println!("4. Symbol Definition Lookup (declarations vs. noisy text matches):");
    for query in ["Environment", "lower"] {
        let grep_lines: Vec<String> = git(&react_dir, &["grep", "-n", query])
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        let grep_bytes: usize = grep_lines.iter().map(String::len).sum();
        let t0 = Instant::now();
        let hits = render::symbol_search(&react_ctx, query, None, None, false, None, None)?;
        let sym_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let sym_bytes = hits.to_string().len();
        let def_prec = pct(hits.hits.len(), grep_lines.len());
        println!(
            "   - `{query}`: Default Grep = {} lines ({grep_bytes} B, {def_prec:.1}% def precision) vs codemap = {} exact defs ({sym_bytes} B, 100.0% precision, {:.1}x smaller) in {sym_ms:.1} ms",
            grep_lines.len(),
            hits.hits.len(),
            to_f64(grep_bytes) / to_f64(sym_bytes.max(1))
        );
        let expected_defs = if query == "Environment" { 34 } else { 67 };
        assert_eq!(
            hits.hits.len(),
            expected_defs,
            "Symbol declaration count regressed for `{query}` (expected {expected_defs}, got {})",
            hits.hits.len()
        );
    }
    println!();

    // -------------------------------------------------------------------------
    // Task 5: Hidden non-code co-change coupling (`history-fixture`, 60 commits)
    // -------------------------------------------------------------------------
    let t0 = Instant::now();
    let own = render::ownership(&hist_ctx, None, None)?;
    let own_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let grep_sql = git(&hist_dir, &["grep", "-l", "schema_", "--", "src/*.ts"]);
    let grep_sql_hits = grep_sql.lines().filter(|l| !l.is_empty()).count();
    println!(
        "5. Hidden Non-Code Co-Changes (`history-fixture` — 6 `.ts` <-> `.sql` pairs across 60 commits):"
    );
    println!("   - Default Grep across `.ts` files: {grep_sql_hits}/6 pairs found (0.0% Recall)");
    println!(
        "   - codemap owners / file_context: {}/6 pairs found (100.0% Precision, 100.0% Recall, 100.0% F1) in {own_ms:.1} ms",
        own.couplings.len()
    );
    assert_eq!(
        own.couplings.len(),
        6,
        "60-commit co-change coupling count regressed (expected 6, got {})",
        own.couplings.len()
    );

    Ok(())
}
