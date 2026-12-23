export interface OracleMeasurementsSchema {
  codemap_unparsed_files: string[];
  codemap_version: string;
  config_diagnostics: OracleConfigDiagnostic[];
  corpus_commit: string;
  corpus_root: string;
  covering_tests: OracleTask;
  diagnostics: OracleDiagnostics;
  direct_importers: OracleTask;
  edges: OracleComparison;
  edges_parsed_importers: OracleComparison;
  gates: OracleGate[];
  generated_at: string;
  graph: OracleGraph;
  hubs: OracleHubs;
  pagerank: OraclePageRank;
  sampled_targets: OracleSampledTargets;
  symbols: OracleSymbolQuery[];
  target: string;
  test_packages: OracleTestPackage[];
  transitive_dependents: OracleTask;
  typescript_version: string;
}
export interface OracleConfigDiagnostic {
  code: number;
  message: string;
  tsconfig: string;
}
export interface OracleTask {
  baselines: OracleComparison[];
  codemap: OracleComparison;
  oracle_items: string[];
}
export interface OracleComparison {
  candidate: string;
  candidate_count: number;
  false_negative_items: string[];
  false_negatives: number;
  false_positive_items: string[];
  false_positives: number;
  oracle_count: number;
  precision: number | null;
  recall: number | null;
  true_positives: number;
}
export interface OracleDiagnostics {
  codemap_cycles: number;
  codemap_unresolved_other: string[];
  cycle_files: OracleComparison;
  oracle_cycles: number;
  unresolved_relative_imports: OracleComparison;
}
export interface OracleGate {
  floor: number | null;
  measured: number;
  metric: string;
  passed: boolean;
}
export interface OracleGraph {
  declaration_files: number;
  external_references: number;
  import_references: number;
  internal_edges: number;
  source_files: number;
  tracked_files: number;
  tsconfig_files: number;
  unresolved_references: number;
}
export interface OracleHubs {
  baselines: OracleComparison[];
  codemap: OracleComparison;
  focus: string;
  limit: number;
  oracle_ranking: OracleHub[];
  rows: OracleHub[];
}
export interface OracleHub {
  codemap_importers: number;
  codemap_transitive_dependents: number;
  oracle_importers: number;
  oracle_transitive_dependents: number;
  path: string;
}
export interface OraclePageRank {
  alpha: number;
  codemap: OracleComparison;
  codemap_ranking: OracleRankedFile[];
  focus: string;
  limit: number;
  max_iter: number;
  networkx_version: string;
  oracle_ranking: OracleRankedFile[];
  tol: number;
}
export interface OracleRankedFile {
  path: string;
  score: number;
}
export interface OracleSampledTargets {
  covering_tests: OraclePooled;
  direct_importers: OraclePooled;
  selection: string;
  targets: OracleTargetSample[];
  transitive_dependents: OraclePooled;
  transitive_dependents_parsed_importers: OraclePooled;
}
export interface OraclePooled {
  false_negatives: number;
  false_positives: number;
  precision: number | null;
  recall: number | null;
  true_positives: number;
}
export interface OracleTargetSample {
  covering_tests: OracleComparison;
  direct_importers: OracleComparison;
  target: string;
  transitive_dependents: OracleComparison;
  transitive_dependents_parsed_importers: OracleComparison;
}
export interface OracleSymbolQuery {
  codemap_outside_oracle_scope: string[];
  declarations: OracleTask;
  false_negatives_in_unparsed_files: string[];
  grep_lines: number;
  query: string;
}
export interface OracleTestPackage {
  jest_version: string | null;
  listed_tests: number;
  oracle_dependents: number;
  package_dir: string;
}
