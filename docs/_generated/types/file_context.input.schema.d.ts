export interface FileContextInputSchema {
  /**
   * File path, relative to the repository root or absolute.
   */
  path: string;
  repo?: string | null;
  /**
   * Upper bound on structured result size in characters (default 16000; omit unless truncated).
   */
  max_chars?: number | null;
}
