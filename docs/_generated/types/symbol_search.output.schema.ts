export interface SymbolSearchOutput {
  query: string;
  /**
   * Total matching declarations before `limit` or `max_chars` truncation.
   */
  total_hits: number;
  hits: SymbolHit[];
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
export interface SymbolHit {
  path: string;
  name: string;
  kind: string;
  line: number;
  exported: boolean;
  generated: boolean;
  signature: string;
}
