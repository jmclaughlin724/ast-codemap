export interface FileContextInput {
  /**
   * File path, relative to the repository root or absolute.
   */
  path: string;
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
