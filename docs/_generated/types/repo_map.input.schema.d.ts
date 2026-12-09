export interface RepoMapInputSchema {
  /**
   * Paths (files or directories) to center ranking on and filter results to; empty ranks the whole repository.
   */
  focus?: string[];
  /**
   * Maximum number of ranked files to return (default 15 over MCP).
   */
  limit?: number | null;
  /**
   * Any path inside the target git repository.
   */
  repo?: string | null;
  /**
   * Upper bound on structured result size in characters (default 10000; omit unless truncated).
   */
  max_chars?: number | null;
}
