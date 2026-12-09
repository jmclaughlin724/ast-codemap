export interface SymbolSearchOutputSchema {
  query: string;
  /**
   * Total matching declarations before `limit` or `max_chars` truncation.
   */
  total_hits: number;
  hits: SymbolHit[];
  truncated: boolean;
}
export interface SymbolHit {
  path: string;
  name: string;
  kind: string;
  line: number;
  exported: boolean;
  generated: boolean;
  signature: string;
}
