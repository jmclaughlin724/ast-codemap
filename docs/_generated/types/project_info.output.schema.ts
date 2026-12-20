export interface ProjectInfoOutput {
  root: string;
  config_path: string;
  readiness_reason: string;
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
  /**
   * No known index notes, unparsed sources or recovered syntax errors across the configured work tree. Independent of page size.
   */
  coverage_complete: boolean;
  index_notes: string[];
  unparsed_count: number;
  parse_error_count: number;
  /**
   * Matching rows in each paged list across all pages.
   */
  totals: {
    [k: string]: number;
  };
  /**
   * Matching rows absent from this page, including earlier pages.
   */
  omitted: {
    [k: string]: number;
  };
  /**
   * Repeat the same query with this cursor to continue. A changed snapshot requires restarting.
   */
  next_cursor: string | null;
  /**
   * When no row fits, retry this page with at least this many characters using the CLI if necessary.
   */
  required_max_chars: number | null;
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
