export interface CheckEditsOutput {
  ok: boolean;
  checked_paths: string[];
  summary: string;
  diagnostics: {
    [k: string]: unknown;
  }[];
}
