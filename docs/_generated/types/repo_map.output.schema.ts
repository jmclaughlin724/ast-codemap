export interface RepoMapOutput {
  root: string;
  focus: string[];
  /**
   * Files in the map scope (parsed, non-generated source files).
   */
  indexed_files: number;
  /**
   * Indexed source files in scope that failed to parse and are excluded from the map.
   */
  unparsed_files: number;
  /**
   * Counts of unparsed source files in scope grouped by failure reason (`flow`, `syntax error`, ...).
   */
  unparsed_reasons: {
    [k: string]: number;
  };
  /**
   * Manifest-declared entry-point files (bin/lib/main/exports) in scope.
   */
  entry_points: string[];
  files: MapFile[];
  /**
   * Ranked files left out to stay under `limit` or `max_chars`.
   */
  omitted_files: number;
  /**
   * No known index notes, unparsed sources or recovered syntax errors across the configured work tree. Independent of page size.
   */
  coverage_complete: boolean;
  index_notes: string[];
  unparsed_count: number;
  parse_error_count: number;
  /**
   * Matching rows in each paged list across all pages.
   */
  totals: {
    [k: string]: number;
  };
  /**
   * Matching rows absent from this page, including earlier pages.
   */
  omitted: {
    [k: string]: number;
  };
  /**
   * Repeat the same query with this cursor to continue. A changed snapshot requires restarting.
   */
  next_cursor: string | null;
  /**
   * When no row fits, retry this page with at least this many characters using the CLI if necessary.
   */
  required_max_chars: number | null;
  truncated: boolean;
  import_cycles: number;
  boundary_violations: number;
  unresolved_imports: number;
}
export interface MapFile {
  path: string;
  /**
   * Weighted PageRank of the file in the import graph (personalized to `focus` when given).
   */
  rank: number;
  /**
   * Files that directly depend on this file (propagating import edges).
   */
  importers: number;
  /**
   * Files that depend on this file at any depth (propagating import edges).
   */
  transitive_dependents: number;
  lang: string;
  /**
   * True when a manifest declares this file as a repository entry point (bin, lib, main, exports).
   */
  entry_point: boolean;
  /**
   * Declaration skeleton (clean TypeScript `.d.ts` or structural exported declarations).
   */
  skeleton: string;
  /**
   * The skeleton was cut at a line boundary to fit the file or response budget.
   */
  truncated: boolean;
}
