export type ProposedFileArg =
  | {
      path: string;
      content: string;
    }
  | {
      path: string;
      content: null;
    };

export interface CheckEditsInput {
  /**
   * One overlay. Each path requires content (string to write, empty string for an empty file, null to delete). Include all caller updates.
   */
  proposed_files?: ProposedFileArg[];
  /**
   * Working-tree paths to validate when `proposed_files` is empty; empty validates all uncommitted changes.
   */
  paths?: string[];
  /**
   * Immutable git revision to compare the candidate work tree against instead of only uncommitted changes.
   */
  base?: string | null;
  /**
   * Any path inside the target configured work tree.
   */
  repo?: string | null;
}
