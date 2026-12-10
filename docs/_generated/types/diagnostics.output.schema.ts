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
   * SQL statements the parser rejected in files whose other statements were indexed.
   */
  rejected_statements: RejectedStatement[];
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
 * A statement the parser rejected in a file whose other statements parsed.
 */
export interface RejectedStatement {
  path: string;
  /**
   * 1-based line the statement starts on.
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
