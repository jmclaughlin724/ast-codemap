/**
 * What a definition declares. Its text form is the `kind` column of `symbols` and the value that
 * the `kind` filter of `symbols` and `symbol_search` accepts.
 */
export type SymbolKind =
  | (
      | "class"
      | "function"
      | "method"
      | "interface"
      | "type"
      | "enum"
      | "namespace"
      | "variable"
      | "struct"
      | "union"
      | "trait"
      | "module"
      | "macro"
    )
  | "constant";

/**
 * `.codemap.toml` (or gitignored `.codemap/config.toml`) at the work-tree root. Omitted keys fall
 * back to the recommended values; unknown keys are an error.
 */
export interface Config {
  /**
   * Glob patterns (gitignore-style, relative to the root) to leave out of the index.
   */
  exclude?: string[];
  /**
   * Import rules: files matching `from` must not import files matching `deny`.
   */
  boundaries?: BoundaryRule[];
  /**
   * Domain ownership rules: exported declarations under `paths` must live in `owner`.
   */
  single_owner?: SingleOwnerRule[];
  coupling?: Coupling;
  history?: HistoryConfig;
  session_start?: SessionStartConfig;
  pagerank?: PageRankConfig;
}
export interface BoundaryRule {
  name: string;
  /**
   * Files the rule applies to.
   */
  from: string[];
  /**
   * Files those files must not import.
   */
  deny: string[];
  /**
   * When true, check transitive reachability through intermediate imports rather than only direct imports.
   */
  transitive?: boolean;
  /**
   * When true, ignore type-only imports (`import type` / Python `TYPE_CHECKING`) when checking this boundary.
   */
  ignore_type_only?: boolean;
}
export interface SingleOwnerRule {
  name: string;
  /**
   * Files governed by this ownership domain.
   */
  paths: string[];
  /**
   * Canonical owning file or directory glob for this domain.
   */
  owner: string;
  /**
   * Optional symbol kinds constrained by this rule (empty means all exported declarations).
   */
  kinds?: SymbolKind[];
}
/**
 * Logical-coupling thresholds, as code-maat's `coupling` analysis defines them.
 */
export interface Coupling {
  /**
   * Minimum average revisions of the pair.
   */
  min_revs?: number;
  /**
   * Minimum commits that changed both files.
   */
  min_shared_revs?: number;
  /**
   * Minimum coupling degree in percent.
   */
  min_coupling?: number;
  /**
   * Maximum coupling degree in percent.
   */
  max_coupling?: number;
  /**
   * Commits that change more files than this are left out of coupling.
   */
  max_changeset_size?: number;
}
export interface HistoryConfig {
  /**
   * Glob patterns matched against `Name <email>` (after .mailmap) for commits to leave out.
   */
  exclude_authors?: string[];
  /**
   * Maximum non-merge commits to walk on initial history build (0 means unlimited).
   */
  max_commits?: number;
}
export interface SessionStartConfig {
  /**
   * How many most-depended-on files the SessionStart context lists.
   */
  hubs?: number;
}
/**
 * Personalized PageRank over the import graph, computed by power iteration as networkx `pagerank` does.
 */
export interface PageRankConfig {
  /**
   * Damping factor.
   */
  alpha?: number;
  /**
   * Iteration limit; ranking fails if it has not converged by then.
   */
  max_iter?: number;
  /**
   * Convergence tolerance: iteration stops when the L1 change is below `tol` times the node count.
   */
  tol?: number;
}
