export interface OwnershipOutput {
  path_prefix: string | null;
  codeowners_file: string | null;
  /**
   * Files by revision count, most changed first (code-maat hotspots).
   */
  files: FileOwnership[];
  /**
   * Logically coupled file pairs (including non-code files), strongest first.
   */
  couplings: CoupledPair[];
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
export interface FileOwnership {
  path: string;
  generated: boolean;
  revisions: number;
  codeowners: Owned | null;
  main_developer: Developer | null;
}
export interface Owned {
  /**
   * Owners of the file; empty when the last matching rule names none.
   */
  owners: string[];
  /**
   * The CODEOWNERS pattern that decided it.
   */
  pattern: string;
}
export interface Developer {
  name: string;
  /**
   * Commits by this author touching the file.
   */
  revisions: number;
  /**
   * All commits touching the file.
   */
  total_revisions: number;
  /**
   * `revisions / total_revisions` in whole percent.
   */
  ownership: number;
}
/**
 * A pair's logical coupling (code-maat `coupling`).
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
