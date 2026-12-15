export interface DiagnosticsOutput {
  path_prefix: string | null;
  /**
   * Load-time import cycles (type-only imports, `import()`, and Rust `mod` edges excluded).
   */
  import_cycles: string[][];
  boundary_violations: BoundaryViolation[];
  /**
   * Internal imports (relative JS/TS, TS path aliases, Python relative, Go intra-module) that do
   * not resolve to a file.
   */
  unresolved_imports: UnresolvedImport[];
  /**
   * Source files that failed to parse (`parsed = 0`), with the reason.
   */
  unparsed_files: UnparsedFile[];
  /**
   * Syntax errors the parser recovered from, in files that were otherwise indexed.
   */
  parse_errors: ParseErrorOut[];
  codeowners_errors: OwnersError[];
  /**
   * Conditions that limit the index (failed cargo metadata, shallow git history, skipped paths).
   */
  index_notes: string[];
  truncated: boolean;
}
export interface BoundaryViolation {
  rule: string;
  from: string;
  to: string;
  line: number;
  /**
   * Hop chain (`[from, ..., to]`) when the violation comes from a `transitive = true` boundary rule; omitted for direct 1-hop imports.
   */
  chain?: string[];
}
export interface UnresolvedImport {
  path: string;
  specifier: string;
  line: number;
}
export interface UnparsedFile {
  path: string;
  reason: string;
}
/**
 * A syntax error the parser recovered from in a file that was otherwise indexed.
 */
export interface ParseErrorOut {
  path: string;
  /**
   * 1-based line of the error.
   */
  line: number;
  /**
   * The parser's error message.
   */
  reason: string;
}
export interface OwnersError {
  file: string;
  line: number;
  message: string;
}
