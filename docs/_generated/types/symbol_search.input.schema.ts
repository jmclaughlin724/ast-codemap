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
      | "static"
      | "module"
      | "macro"
      | "table"
      | "view"
      | "materialized_view"
      | "procedure"
      | "index"
      | "trigger"
      | "sequence"
      | "schema"
      | "policy"
    )
  | "const"
  | "constant";

export interface SymbolSearchInput {
  /**
   * Substring of the definition name (case-insensitive).
   */
  query: string;
  /**
   * Only definitions of this kind.
   */
  kind?: SymbolKind | null;
  /**
   * Only definitions in files under this directory (relative to the repository root).
   */
  path_prefix?: string | null;
  /**
   * Only exported / public definitions.
   */
  exported_only?: boolean;
  limit?: number | null;
  repo?: string | null;
  /**
   * Upper bound on structured result size in characters (default 16000; omit unless truncated).
   */
  max_chars?: number | null;
}
