/**
 * `docs/_generated/visual-widgets.json`: what `examples/agent_vs_codemap.rs` measured on the
 * React corpus, on its generated commit-history fixture, and read from Criterion's output.
 */
export interface VisualWidgets {
  corpus: Corpus;
  blast_radius: BlastRadius;
  covering_tests: CoveringTests;
  hubs: Hubs;
  /**
   * One record per query, in the order the program ran them.
   */
  symbols: SymbolLookup[];
  coupling: CoChange;
  /**
   * One record per benchmark directory under `target/criterion`, sorted by name.
   */
  micro: MicroBench[];
}
/**
 * The repository every measurement except `coupling` and `micro` ran against.
 */
export interface Corpus {
  /**
   * GitHub `owner/name` of the corpus.
   */
  repo: string;
  /**
   * The commit the corpus is checked out at.
   */
  commit: string;
  /**
   * AST-indexed source files after `inventory::sync` (`SyncReport::files`).
   */
  indexed_files: number;
  /**
   * Size of the SQLite index file on disk.
   */
  index_db_bytes: number;
  /**
   * Resolved file-to-file import edges, one per importer and target pair (`graph::Graph`).
   */
  import_edges: number;
}
/**
 * Task 1: the files affected by an edit to `path`, from `render::impact`, against
 * `git grep -l Pipeline` over the whole repository.
 */
export interface BlastRadius {
  /**
   * The edited file.
   */
  path: string;
  /**
   * Files that depend on `path` at any depth (`Impact::total_dependents`).
   */
  dependents: number;
  /**
   * Dependents that import `path` itself (`Impact::direct_dependents`).
   */
  direct_dependents: number;
  /**
   * Dependents more than one import step away.
   */
  deeper_dependents: number;
  /**
   * Files the grep listed.
   */
  grep_files: number;
  /**
   * Grep-listed files that are dependents.
   */
  grep_true_positives: number;
  /**
   * Grep-listed files that are neither dependents nor `path`.
   */
  grep_false_positives: number;
  /**
   * Dependents the grep did not list.
   */
  grep_false_negatives: number;
  /**
   * `grep_true_positives / dependents` in percent.
   */
  grep_recall_pct: number;
  /**
   * Wall time of the one in-process `render::impact` call.
   */
  impact_ms: number;
  /**
   * Size of that call's result serialized as JSON.
   */
  impact_json_bytes: number;
}
/**
 * Task 2: the test files that cover the blast-radius file (`Impact::tests`), against a
 * file-name search and a content search.
 */
export interface CoveringTests {
  /**
   * Paths of the covering test files.
   */
  suites: string[];
  /**
   * Covering test files among tracked paths that contain `pipeline` and `test` or `spec`.
   */
  glob_true_positives: number;
  /**
   * Covering test files among the `compiler/` grep matches whose path contains `test` or `spec`.
   */
  grep_true_positives: number;
  /**
   * `grep_true_positives / suites` in percent.
   */
  grep_recall_pct: number;
}
/**
 * Task 3: the top-ranked files of `focus` from `render::repo_map`, against a file-name search
 * for `index` or `entrypoint`.
 */
export interface Hubs {
  /**
   * The directory the map was focused on.
   */
  focus: string;
  /**
   * The ranked files, highest PageRank first.
   */
  hubs: Hub[];
  /**
   * Source files under `focus` the file-name search matched.
   */
  glob_files: number;
  /**
   * Hubs among those matches.
   */
  glob_true_positives: number;
  /**
   * `glob_true_positives / hubs` in percent.
   */
  glob_recall_pct: number;
  /**
   * Wall time of the one in-process `render::repo_map` call.
   */
  map_ms: number;
}
export interface Hub {
  path: string;
  /**
   * Files that import this file directly (`MapFile::importers`).
   */
  importers: number;
  /**
   * Files that depend on this file at any depth (`MapFile::transitive_dependents`).
   */
  transitive_dependents: number;
  /**
   * True when the file-name search matched this file.
   */
  glob_hit: boolean;
}
/**
 * Task 4: declarations whose name contains `query` from `render::symbol_search`, against
 * `git grep -n` for the same text.
 */
export interface SymbolLookup {
  query: string;
  /**
   * Lines the grep printed.
   */
  grep_lines: number;
  /**
   * Declarations codemap returned (`SymbolHits::total_hits`).
   */
  declarations: number;
  /**
   * `declarations / grep_lines` in percent.
   */
  grep_precision_pct: number;
  /**
   * Wall time of the one in-process `render::symbol_search` call.
   */
  search_ms: number;
}
/**
 * Task 5: logically coupled file pairs from `render::ownership` on a generated repository of
 * `commits` commits, each changing one `.ts` file and its `.sql` file together.
 */
export interface CoChange {
  /**
   * Commits the fixture holds.
   */
  commits: number;
  /**
   * `.ts` and `.sql` pairs the fixture changes together.
   */
  pairs: number;
  /**
   * Fixture pairs codemap reported.
   */
  found_pairs: number;
  /**
   * Pairs codemap reported that the fixture does not hold.
   */
  false_pairs: number;
  /**
   * `found_pairs / pairs` in percent.
   */
  recall_pct: number;
  /**
   * `.ts` files in which `git grep -l schema_` found a reference to a `.sql` file.
   */
  grep_pairs: number;
  /**
   * `grep_pairs / pairs` in percent.
   */
  grep_recall_pct: number;
  /**
   * Wall time of the one in-process `render::ownership` call.
   */
  ownership_ms: number;
  strongest_pair: CoupledPair;
}
/**
 * The first pair of `Ownership::couplings`, which lists the strongest first.
 */
export interface CoupledPair {
  a: string;
  b: string;
  /**
   * Percent of the pair's average revisions in which both changed.
   */
  degree: number;
  shared_revisions: number;
  average_revisions: number;
}
export interface MicroBench {
  /**
   * Criterion id, `<group directory>/<benchmark directory>`.
   */
  name: string;
  /**
   * The median of `sample_measured_value / iteration_count` over the samples of
   * `new/raw.csv`, in milliseconds.
   */
  median_ms: number;
}
