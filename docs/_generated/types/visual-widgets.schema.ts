/**
 * `docs/_generated/visual-widgets.json`: what `examples/agent_vs_codemap.rs` timed on the pinned
 * benchmark corpus, measured on its generated commit-history fixture, and read from Criterion's output.
 */
export interface VisualWidgets {
  corpus: Corpus;
  blast_radius: BlastRadius;
  hubs: Hubs;
  /**
   * One record per query, in the order the program ran them.
   */
  symbols: SymbolLookup[];
  coupling: CoChange;
  /**
   * The languages the measured binary extracts (`Lang::ALL`), by display name.
   */
  languages: string[];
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
 * Task 1: the `render::impact` call for an edit to `path`.
 */
export interface BlastRadius {
  /**
   * The edited file.
   */
  path: string;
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
 * Task 2: the `render::repo_map` call for the top-ranked files of `focus`.
 */
export interface Hubs {
  /**
   * The directory the map was focused on.
   */
  focus: string;
  /**
   * How many top-ranked files the map was asked for.
   */
  limit: number;
  /**
   * Wall time of the one in-process `render::repo_map` call.
   */
  map_ms: number;
}
/**
 * Task 3: the `render::symbol_search` call for declarations whose name contains `query`.
 */
export interface SymbolLookup {
  query: string;
  /**
   * Wall time of the one in-process `render::symbol_search` call.
   */
  search_ms: number;
}
/**
 * Task 4: logically coupled file pairs from `render::ownership` on a generated repository of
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
   * Fixture pairs that `git log --format= --name-only --full-diff -- <file>` listed, one call
   * per `.ts` file of the fixture.
   */
  git_log_pairs: number;
  /**
   * Pairs those calls listed that the fixture does not hold.
   */
  git_log_false_pairs: number;
  /**
   * `git_log_pairs / pairs` in percent.
   */
  git_log_recall_pct: number;
  /**
   * `git log` calls the baseline made: one per `.ts` file of the fixture.
   */
  git_log_calls: number;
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
