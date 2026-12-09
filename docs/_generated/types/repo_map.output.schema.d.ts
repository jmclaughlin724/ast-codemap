export interface RepoMapOutputSchema {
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
