export interface ProjectInfoOutputSchema {
  root: string;
  git: GitState;
  languages: {
    [k: string]: number;
  };
  /**
   * Non-ignored work-tree files without an AST extractor (docs, glossaries, configs, assets),
   * tracked for `file_context`, `ownership`, `impact`, and `PreEdit`.
   */
  other_files: number;
  manifests: ManifestInfo[];
  truncated: boolean;
}
export interface GitState {
  /**
   * Current branch, or `None` when HEAD is detached or unborn.
   */
  branch: string | null;
  /**
   * Abbreviated HEAD commit.
   */
  head: string | null;
  /**
   * Files with staged, unstaged, or untracked changes.
   */
  changed_files: string[];
}
export interface ManifestInfo {
  path: string;
  /**
   * `npm`, `cargo`, `python`, or `go`.
   */
  ecosystem: string;
  name: string | null;
  /**
   * Package manager or runner declared by the manifest (`pnpm`, `cargo`, `go`, ...).
   */
  runner: string | null;
  scripts: Script[];
  entry_points: string[];
  members: string[];
  /**
   * Why the manifest could not be read; the fields above are then empty.
   */
  error: string | null;
}
export interface Script {
  name: string;
  command: string;
}
