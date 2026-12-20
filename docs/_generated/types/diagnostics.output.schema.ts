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
   * Re-exports (`export … from`, `export *`, `export { imported }`, `export default imported`,
   * TypeScript `export import` and `export =`, CommonJS `module.exports = require(…)`, Rust `pub use`
   * and `pub extern crate`) and glob imports (`import * as`, Rust `use …::*`, Python `from … import *`,
   * Go `import .`). `PreToolUse`, `PostToolUse` and `codemap check` deny each one in a file they
   * check.
   */
  indirections: IndirectionOut[];
  /**
   * Imports of a name from a module that does not declare it, so the module passes on another
   * module's declaration: a JS/TS module that does not export it, or a Rust or Python module that
   * binds it only through its own import. `PreToolUse`, `PostToolUse` and `codemap check` deny each
   * one in a file they check.
   */
  indirect_imports: IndirectImportOut[];
  /**
   * Exported JS/TS functions whose body only forwards their parameters, in order, to an imported
   * or module-level binding, and exported top-level aliases of a module-level binding. `PreToolUse`,
   * `PostToolUse` and `codemap check` deny each one in a file they check.
   */
  pass_through_wrappers: PassThroughWrapperOut[];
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
export interface IndirectionOut {
  path: string;
  line: number;
  /**
   * `re_export`, `glob_import`, `alias` or `type_assertion`.
   */
  kind: string;
  /**
   * Original name, `*` for every export, or the assertion kind.
   */
  name: string;
  specifier: string;
}
export interface IndirectImportOut {
  path: string;
  line: number;
  /**
   * Imported name that `target` does not declare.
   */
  name: string;
  /**
   * Module the import resolves to.
   */
  target: string;
  /**
   * `path:line` of each module that declares `name`; the import must name one of them.
   */
  declared_in: string[];
}
export interface PassThroughWrapperOut {
  path: string;
  line: number;
  /**
   * Exported name of the wrapper.
   */
  name: string;
  /**
   * Binding the wrapper forwards to.
   */
  callee: string;
  /**
   * Module that owns `callee`; callers must import it from there.
   */
  target: string;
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
