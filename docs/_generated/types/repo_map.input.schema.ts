export interface RepoMapInput {
  /**
   * Paths (files or directories) to center ranking on and filter results to; empty ranks the whole repository.
   */
  focus?: string[];
  /**
   * Maximum number of ranked files to return (default 15 over MCP).
   */
  limit?: number | null;
  /**
   * Any path inside the target configured work tree.
   */
  repo?: string | null;
  /**
   * Character budget for pages including metadata. Check required_max_chars if a row cannot fit (default 10000; omit unless truncated).
   */
  max_chars?: number | null;
  /**
   * Opaque next_cursor from the same query. Restart if the index changed.
   */
  cursor?: string | null;
}
