export interface ImpactOutput {
  /**
   * Revision the change set was compared with, if any.
   */
  base: string | null;
  changed: string[];
  /**
   * All selected paths have graph nodes, before pagination. Check coverage_complete separately for index health.
   */
  selection_complete: boolean;
  /**
   * Selected paths with no graph node (including missing files and directories without indexed descendants). Counts exclude these paths.
   */
  changed_not_indexed: string[];
  /**
   * Total files depending on `changed` at any depth (before truncation).
   */
  total_dependents: number;
  /**
   * Files directly importing `changed` (depth == 1, before truncation).
   */
  direct_dependents: number;
  dependents: Dependent[];
  /**
   * Total covering test files (before truncation).
   */
  total_tests: number;
  /**
   * Test files among the changed files and their dependents (including files with inline tests).
   */
  tests: string[];
  /**
   * CODEOWNERS owners of the changed files.
   */
  reviewers: string[];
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
}
export interface Dependent {
  path: string;
  /**
   * Import distance from the nearest changed file.
   */
  depth: number;
}
