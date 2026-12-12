export interface FileContextOutput {
  path: string;
  /**
   * Parsed language (`typescript`, `javascript`, `rust`, `python`, `go`), or `None` for tracked
   * non-AST work-tree files (SQL, docs, glossaries, configs, schemas, assets).
   */
  lang: string | null;
  /**
   * Nearest manifest of the file's ecosystem.
   */
  package: string | null;
  /**
   * Marked `linguist-generated` or `linguist-vendored` in .gitattributes.
   */
  generated: boolean;
  parsed: boolean;
  /**
   * Why parsing failed when `parsed` is false (`flow`, `syntax error`, `non-utf8`).
   */
  unparsed_reason: string | null;
  imports: Dep[];
  external_imports: string[];
  unresolved_imports: UnresolvedImport[];
  /**
   * Files that import this file directly (may be truncated to fit `max_chars`).
   */
  dependents: Dep[];
  /**
   * Total direct importers before truncation.
   */
  direct_dependents: number;
  /**
   * Files that depend on this file at any depth (propagating dependency edges).
   */
  transitive_dependents: number;
  /**
   * Test files that depend on this file at any depth (propagating dependency edges), or this
   * file itself when it is a test file or contains inline tests.
   */
  tests: string[];
  codeowners: Owned | null;
  main_developer: Developer | null;
  /**
   * Non-merge commits touching the file.
   */
  revisions: number;
  /**
   * Files that change in the same commits (code-maat logical coupling, including non-code files).
   */
  co_changes: Coupled[];
  /**
   * Definitions in this file (may be truncated to fit `max_chars`).
   */
  symbols: SymbolOut[];
  /**
   * Total definitions in this file before truncation.
   */
  total_symbols: number;
  truncated: boolean;
}
export interface Dep {
  path: string;
  kind: string;
  line: number;
}
export interface UnresolvedImport {
  path: string;
  specifier: string;
  line: number;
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
export interface Coupled {
  path: string;
  /**
   * Percent of the pair's average revisions in which both changed.
   */
  degree: number;
  shared_revisions: number;
  average_revisions: number;
}
export interface SymbolOut {
  name: string;
  kind: string;
  line: number;
  exported: boolean;
  signature: string;
}
