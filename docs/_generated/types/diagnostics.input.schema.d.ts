export interface DiagnosticsInputSchema {
  /**
   * Only files under this directory (relative to the repository root).
   */
  path_prefix?: string | null;
  repo?: string | null;
  /**
   * Upper bound on structured result size in characters (default 16000; omit unless truncated).
   */
  max_chars?: number | null;
}
