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
   * Character budget for pages including metadata. Check required_max_chars if a row cannot fit (default 16000; omit unless truncated).
   */
  max_chars?: number | null;
  /**
   * Opaque next_cursor from the same query. Restart if the index changed.
   */
  cursor?: string | null;
}
