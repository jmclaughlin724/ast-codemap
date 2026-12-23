export interface ClaudeBashResponseSchema {
  bashEditDiff?: BashEditDiff;
  [k: string]: unknown;
}
export interface BashEditDiff {
  changedFiles?: string[];
  [k: string]: unknown;
}
