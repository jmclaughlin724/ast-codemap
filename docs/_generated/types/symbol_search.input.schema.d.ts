export interface SymbolSearchInputSchema {
  /**
   * Substring of the definition name (case-insensitive).
   */
  query: string;
  /**
   * Only definitions of this kind (function, method, class, struct, enum, trait, interface, type, const, static, variable, module, macro, table, view, materialized_view, procedure, trigger, index, sequence, schema, policy).
   */
  kind?: string | null;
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
