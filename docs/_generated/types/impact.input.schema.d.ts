export interface ImpactInputSchema {
  /**
   * Changed files; empty means the work tree's uncommitted changes (plus `base` changes).
   */
  paths?: string[];
  /**
   * Also include changes between the merge base of this revision and HEAD (e.g. `main`).
   */
  base?: string | null;
  repo?: string | null;
  /**
   * Upper bound on structured result size in characters (default 16000; omit unless truncated).
   */
  max_chars?: number | null;
}
