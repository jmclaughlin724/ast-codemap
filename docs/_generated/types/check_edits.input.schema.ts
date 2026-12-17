export interface CheckEditsInput {
  /**
   * Proposed in-memory file contents to validate as an atomic multi-file overlay before writing to disk.
   */
  proposed_files?: ProposedFileArg[];
  /**
   * Working-tree paths to validate when `proposed_files` is empty; empty validates all uncommitted changes.
   */
  paths?: string[];
  /**
   * Any path inside the target configured work tree.
   */
  repo?: string | null;
}
export interface ProposedFileArg {
  /**
   * File path, relative to the repository root or absolute.
   */
  path: string;
  /**
   * Full proposed file contents to validate before writing.
   */
  content: string;
}
