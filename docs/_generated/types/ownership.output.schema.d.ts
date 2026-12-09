export interface OwnershipOutputSchema {
  path_prefix: string | null;
  codeowners_file: string | null;
  /**
   * Files by revision count, most changed first (code-maat hotspots).
   */
  files: FileOwnership[];
  /**
   * Logically coupled file pairs (including non-code files), strongest first.
   */
  couplings: CoupledPair[];
  truncated: boolean;
}
export interface FileOwnership {
  path: string;
  generated: boolean;
  revisions: number;
  codeowners: Owned | null;
  main_developer: Developer | null;
}
export interface Owned {
  /**
   * Owners of the file; empty when the last matching rule names none.
   */
  owners: string[];
  /**
   * The CODEOWNERS pattern that decided it.
   */
  pattern: string;
}
export interface Developer {
  name: string;
  /**
   * Commits by this author touching the file.
   */
  revisions: number;
  /**
   * All commits touching the file.
   */
  total_revisions: number;
  /**
   * `revisions / total_revisions` in whole percent.
   */
  ownership: number;
}
/**
 * A pair's logical coupling (code-maat `coupling`).
 */
export interface CoupledPair {
  a: string;
  b: string;
  /**
   * Percent of the pair's average revisions in which both changed.
   */
  degree: number;
  shared_revisions: number;
  average_revisions: number;
}
