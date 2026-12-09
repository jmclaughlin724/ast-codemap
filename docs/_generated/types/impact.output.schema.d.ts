export interface ImpactOutputSchema {
  /**
   * Revision the change set was compared with, if any.
   */
  base: string | null;
  changed: string[];
  /**
   * Changed files that are not indexed source files (docs, configs, ...).
   */
  changed_not_indexed: string[];
  /**
   * Total files depending on `changed` at any depth (before truncation).
   */
  total_dependents: number;
  /**
   * Files directly importing `changed` (depth == 1, before truncation).
   */
  direct_dependents: number;
  dependents: Dependent[];
  /**
   * Total covering test files (before truncation).
   */
  total_tests: number;
  /**
   * Test files among the changed files and their dependents (including files with inline tests).
   */
  tests: string[];
  /**
   * CODEOWNERS owners of the changed files.
   */
  reviewers: string[];
  truncated: boolean;
}
export interface Dependent {
  path: string;
  /**
   * Import distance from the nearest changed file.
   */
  depth: number;
}
