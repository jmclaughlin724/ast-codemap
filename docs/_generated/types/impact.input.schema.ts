export interface ImpactInput {
  /**
   * Files or directories (indexed descendants). Empty selects uncommitted changes plus `base`. Check selection_complete before interpreting dependent counts.
   */
  paths?: string[];
  /**
   * Also include changes between the merge base of this revision and HEAD (e.g. `main`).
   */
  base?: string | null;
  repo?: string | null;
  /**
   * Character budget for pages including metadata. Check required_max_chars if a row cannot fit (default 16000; omit unless truncated).
   */
  max_chars?: number | null;
  /**
   * Opaque next_cursor from the same query. Restart if the index changed.
   */
  cursor?: string | null;
}
