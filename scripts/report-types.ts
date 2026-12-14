export type AgentId = "claude" | "codex" | "antigravity" | "hermes";
export type TaskId = "blast_radius" | "package_map" | "symbol_lookup";
export type RunMode = "default" | "codemap";

export interface RunStep {
  elapsed_ms: number;
  tools: string[];
  input_tokens: number;
  cache_creation_input_tokens: number;
  cache_read_input_tokens: number;
}

export interface CodemapBinary {
  version: string;
  sha256: string;
}

export interface RunMetrics {
  agent: AgentId;
  mode: RunMode;
  task: TaskId;
  model?: string | undefined;
  models?: string[] | undefined;
  provider?: string | undefined;
  conversation_id?: string | undefined;
  total_tokens: number;
  fresh_tokens: number;
  fresh_input_tokens?: number | undefined;
  cached_input_tokens?: number | undefined;
  output_tokens?: number | undefined;
  turns: number;
  tool_calls?: number | undefined;
  codemap_tool_calls?: number | undefined;
  spillovers?: number | undefined;
  duration_ms: number;
  cost_usd?: number | null | undefined;
  recall_pct?: number | null | undefined;
  accuracy_detail?: string | undefined;
  graded_against?: string | undefined;
  codemap?: CodemapBinary | undefined;
  answer?: string | undefined;
  answer_preview?: string | undefined;
  steps?: RunStep[] | undefined;
}

export interface TaskComparison {
  default: RunMetrics | null;
  codemap: RunMetrics | null;
  quota_limited?: boolean | undefined;
  total_reduction_pct?: number | undefined;
  total_ratio?: number | undefined;
  fresh_reduction_pct?: number | undefined;
  fresh_ratio?: number | undefined;
}

export interface AgentAggregate {
  default_total_tokens: number;
  codemap_total_tokens: number;
  total_reduction_pct: number;
  total_ratio: number;
  default_fresh_tokens: number;
  codemap_fresh_tokens: number;
  fresh_reduction_pct: number;
  fresh_ratio: number;
  default_turns: number;
  codemap_turns: number;
  default_duration_ms: number;
  codemap_duration_ms: number;
  default_avg_recall_pct?: number | undefined;
  codemap_avg_recall_pct?: number | undefined;
}

export type AgentTasks = {
  blast_radius?: TaskComparison | undefined;
  package_map?: TaskComparison | undefined;
  symbol_lookup?: TaskComparison | undefined;
};

export interface AgentBenchSummary {
  id: AgentId;
  name: string;
  logo: string;
  cli: string;
  cli_version: string;
  model?: string | undefined;
  turns_unit?: string | undefined;
  completed_task_count: number;
  note?: string | undefined;
  aggregate: AgentAggregate;
  tasks: AgentTasks;
}

export type BenchAgents = {
  claude?: AgentBenchSummary | undefined;
  codex?: AgentBenchSummary | undefined;
  antigravity?: AgentBenchSummary | undefined;
  hermes?: AgentBenchSummary | undefined;
};

export interface BlastRadiusPayload {
  default_bytes: number;
  default_tokens_o200k: number;
  default_tokens_cl100k: number;
  codemap_bytes: number;
  codemap_tokens_o200k: number;
  codemap_tokens_cl100k: number;
  codemap_impact_bytes: number;
  codemap_impact_tokens_o200k: number;
  codemap_impact_tokens_cl100k: number;
}

export interface PackageMapPayload {
  file_count: number;
  default_bytes: number;
  default_tokens_o200k: number;
  default_tokens_cl100k: number;
  codemap_bytes: number;
  codemap_tokens_o200k: number;
  codemap_tokens_cl100k: number;
}

export interface SymbolLookupPayload {
  default_lines: number;
  default_bytes: number;
  default_tokens_o200k: number;
  default_tokens_cl100k: number;
  codemap_decls: number;
  codemap_bytes: number;
  codemap_tokens_o200k: number;
  codemap_tokens_cl100k: number;
}

export interface PayloadMetrics {
  tokenizer: string;
  blast_radius: BlastRadiusPayload;
  package_map: PackageMapPayload;
  symbol_lookup: SymbolLookupPayload;
}

export interface BenchCorpus {
  repo: string;
  commit: string;
  indexed_files: number;
}

export interface BenchTaskSummary {
  id: TaskId;
  label: string;
  short: string;
}

export interface BenchReport {
  generated_at: string;
  corpus: BenchCorpus;
  codemap?: CodemapBinary | undefined;
  tasks: BenchTaskSummary[];
  payloads: PayloadMetrics;
  agents: BenchAgents;
}

export interface OgCard {
  file: string;
  width: number;
  height: number;
}

export interface InputHashes {
  benchmarks_sha256: string;
  visual_widgets_sha256: string;
  oracle_sha256: string;
}

export interface OgManifest extends InputHashes {
  version: string;
  cards: OgCard[];
}

export interface MarketingImage {
  file: string;
  width: number;
  height: number;
  bytes: number;
}

export interface MarketingVideo {
  file: string;
  width: number;
  height: number;
  fps: number;
  duration_s: number;
  bytes: number;
}

export interface MarketingGif {
  file: string;
  width: number;
  bytes: number;
}

export interface MarketingDocument {
  file: string;
  bytes: number;
  sha256: string;
}

export interface MarketingInputHashes extends InputHashes {
  config_sha256: string;
}

export interface MarketingManifest extends MarketingInputHashes {
  version: string;
  images: MarketingImage[];
  videos: MarketingVideo[];
  gifs: MarketingGif[];
  documents: MarketingDocument[];
}

export interface ReleaseStamp {
  version: string;
  head_sha: string;
  dirty: boolean;
  verified_at: string;
}

export interface AgyPrintUsage {
  input_tokens: number;
  output_tokens: number;
  thinking_tokens: number;
  cache_read_tokens: number;
  total_tokens: number;
}

export interface AgyJsonObject {
  [key: string]: unknown;
}

export interface AgyPrintResult {
  conversation_id: string;
  status: string;
  error?: string;
  structured_output?: AgyJsonObject;
  json_schema?: AgyJsonObject;
  response: string;
  duration_seconds: number;
  num_turns: number;
  usage: AgyPrintUsage;
  finished_reason?: string;
}

export interface AgyStreamInit {
  cwd: string;
  tools: string[];
  permission_mode: string;
  model?: string;
  agent?: string;
  json_schema?: AgyJsonObject;
}

export interface AgyToolArguments {
  [name: string]: unknown;
}

export interface AgyToolError {
  type: string;
  message: string;
}

export interface AgyToolInfo {
  name: string;
  parameters: AgyToolArguments;
  output?: string;
  error?: AgyToolError;
}

export interface AgyStepUpdate {
  conversation_id: string;
  step_index: number;
  state: string;
  step_type: string;
  tool_name?: string;
  text_delta?: string;
  duration_seconds?: number;
  usage?: AgyPrintUsage;
  tool_info?: AgyToolInfo;
  subagent_info?: AgyJsonObject;
}

export interface AgyStreamEvent {
  event: string;
  conversation_id?: string;
  init?: AgyStreamInit;
  step_update?: AgyStepUpdate;
  result?: AgyPrintResult;
}

export interface AgyPluginEntry {
  name: string;
  enabled: boolean;
  version?: string;
  source?: string;
  path?: string;
  skills?: string[];
  agents?: string[];
  rules?: string[];
  mcpServers?: string[];
  hooks?: string[];
}

export type AgyPluginList = AgyPluginEntry[];

export interface ClaudePluginListEntry {
  id: string;
  version?: string | undefined;
  scope?: string | undefined;
  enabled: boolean;
  installPath?: string | undefined;
}

export type ClaudePluginList = ClaudePluginListEntry[];

export interface CodexMarketplaceSource {
  sourceType: "git" | "local";
  source: string;
}

export interface CodexMarketplaceEntry {
  name: string;
  root: string;
  marketplaceSource?: CodexMarketplaceSource | undefined;
}

export interface CodexMarketplaceList {
  marketplaces: CodexMarketplaceEntry[];
}

export interface CargoMetadataPackage {
  name: string;
  manifest_path: string;
  edition: string;
  rust_version?: string | null;
}

export interface CargoMetadata {
  packages: CargoMetadataPackage[];
}

export interface BashEditDiff {
  changedFiles?: string[];
}

export interface BashToolResponse {
  bashEditDiff?: BashEditDiff;
}

export interface HermesAuxiliaryByTask {
  [task: string]: unknown;
}

export interface HermesAuxiliaryUsage {
  api_calls: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  reasoning_tokens: number;
  estimated_cost_usd: number;
  total_tokens: number;
  by_task: HermesAuxiliaryByTask;
}

export interface HermesUsageTotal {
  estimated_cost_usd: number;
  total_tokens: number;
  api_calls: number;
}

export interface HermesUsage {
  estimated_cost_usd: number;
  cost_status: string;
  cost_source: string;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  reasoning_tokens: number;
  total_tokens: number;
  api_calls: number;
  model: string;
  provider: string;
  session_id: string;
  completed: boolean;
  partial: boolean;
  interrupted: boolean;
  turn_exit_reason: string;
  failed: boolean;
  service_tier: string | null;
  auxiliary?: HermesAuxiliaryUsage;
  total_including_auxiliary?: HermesUsageTotal;
}

export interface OracleComparison {
  candidate: string;
  candidate_count: number;
  oracle_count: number;
  true_positives: number;
  false_positives: number;
  false_negatives: number;
  precision: number | null;
  recall: number | null;
  false_positive_items: string[];
  false_negative_items: string[];
}

export interface OracleTask {
  oracle_items: string[];
  codemap: OracleComparison;
  baselines: OracleComparison[];
}

export interface OracleGraph {
  tracked_files: number;
  source_files: number;
  declaration_files: number;
  tsconfig_files: number;
  import_references: number;
  internal_edges: number;
  external_references: number;
  unresolved_references: number;
}

export interface OracleConfigDiagnostic {
  tsconfig: string;
  code: number;
  message: string;
}

export interface OracleTestPackage {
  package_dir: string;
  jest_version: string | null;
  listed_tests: number;
  oracle_dependents: number;
}

export interface OracleSymbolQuery {
  query: string;
  declarations: OracleTask;
  grep_lines: number;
  codemap_outside_oracle_scope: string[];
  false_negatives_in_unparsed_files: string[];
}

export interface OracleHub {
  path: string;
  codemap_importers: number;
  oracle_importers: number;
  codemap_transitive_dependents: number;
  oracle_transitive_dependents: number;
}

export interface OracleHubs {
  focus: string;
  limit: number;
  oracle_ranking: OracleHub[];
  codemap: OracleComparison;
  baselines: OracleComparison[];
  rows: OracleHub[];
}

export type OracleEdgeKind = "static" | "type" | "re_export" | "require" | "dynamic";

export interface OraclePooled {
  true_positives: number;
  false_positives: number;
  false_negatives: number;
  precision: number | null;
  recall: number | null;
}

export interface OracleTargetSample {
  target: string;
  transitive_dependents: OracleComparison;
  transitive_dependents_parsed_importers: OracleComparison;
  direct_importers: OracleComparison;
  covering_tests: OracleComparison;
}

export interface OracleSampledTargets {
  selection: string;
  targets: OracleTargetSample[];
  transitive_dependents: OraclePooled;
  transitive_dependents_parsed_importers: OraclePooled;
  direct_importers: OraclePooled;
  covering_tests: OraclePooled;
}

export interface OracleRankedFile {
  path: string;
  score: number;
}

export interface NetworkxPageRank {
  networkx_version: string;
  ranks: OracleRankedFile[];
}

export interface OraclePageRank {
  focus: string;
  limit: number;
  networkx_version: string;
  alpha: number;
  max_iter: number;
  tol: number;
  oracle_ranking: OracleRankedFile[];
  codemap_ranking: OracleRankedFile[];
  codemap: OracleComparison;
}

export interface OracleDiagnostics {
  oracle_cycles: number;
  codemap_cycles: number;
  cycle_files: OracleComparison;
  unresolved_relative_imports: OracleComparison;
  codemap_unresolved_other: string[];
}

export interface OracleFloor {
  metric: string;
  floor: number;
}

export interface CorpusOracleComparison {
  metric: string;
  oracle: string;
  comparison: OracleComparison;
}

export interface CorpusOracleCorpus {
  name: string;
  repo: string;
  commit: string;
  language: string;
  tracked_files: number;
  comparisons: CorpusOracleComparison[];
}

export interface HyperfineStat {
  unit: string;
  count: number;
  mean: number;
  stddev?: number;
  median: number;
  min: number;
  max: number;
}

export interface HyperfineResult {
  command: string;
  summary: {
    time_wall_clock: HyperfineStat;
    memory_peak_resident: HyperfineStat;
  };
}

export interface HyperfineExport {
  schema_version: number;
  metadata: { hyperfine_version: string };
  results: HyperfineResult[];
}

export interface ResourceRuns {
  command: string;
  runs: number;
  wall_ms_median: number;
  wall_ms_min: number;
  wall_ms_max: number;
  peak_rss_bytes_max: number;
}

export interface McpLatency {
  tool: string;
  calls: number;
  ms_p50: number;
  ms_p95: number;
  ms_max: number;
}

export interface ResourceTier {
  name: string;
  repo: string;
  commit: string;
  tracked_files: number;
  source_files: number;
  index_bytes: number;
  full_index: ResourceRuns;
  resync_unchanged: ResourceRuns;
  resync_one_changed_file: ResourceRuns;
  post_edit_hook: ResourceRuns;
  mcp: McpLatency[];
}

export interface ResourcesReport {
  generated_at: string;
  codemap_version: string;
  hyperfine_version: string;
  machine: {
    platform: string;
    arch: string;
    cpu_model: string;
    cpus: number;
    total_memory_bytes: number;
    load_average_before: number[];
    load_average_after: number[];
  };
  tiers: ResourceTier[];
}

export interface DifferentialStep {
  commit: string;
  changed_files: number;
  rows: number;
  differences: number;
  incremental_only: string[];
  rebuild_only: string[];
}

export interface DifferentialCorpus {
  name: string;
  repo: string;
  commits: number;
  steps: DifferentialStep[];
}

export interface DifferentialReport {
  generated_at: string;
  codemap_version: string;
  corpora: DifferentialCorpus[];
}

export interface RuffGraph {
  [file: string]: string[];
}

export interface GoListModule {
  Path: string;
  Main?: boolean;
  Dir?: string;
  GoMod?: string;
  GoVersion?: string;
}

export interface GoListPackage {
  ImportPath: string;
  Dir: string;
  ForTest?: string;
  Module?: GoListModule;
  Imports?: string[];
  TestImports?: string[];
  XTestImports?: string[];
}

export interface CorpusOracleReport {
  generated_at: string;
  codemap_version: string;
  corpora: CorpusOracleCorpus[];
  gates: OracleGate[];
}

export interface OracleGate {
  metric: string;
  measured: number;
  floor: number | null;
  passed: boolean;
}

export interface OracleReport {
  generated_at: string;
  corpus_root: string;
  corpus_commit: string;
  typescript_version: string;
  codemap_version: string;
  graph: OracleGraph;
  config_diagnostics: OracleConfigDiagnostic[];
  target: string;
  transitive_dependents: OracleTask;
  direct_importers: OracleTask;
  test_packages: OracleTestPackage[];
  covering_tests: OracleTask;
  symbols: OracleSymbolQuery[];
  hubs: OracleHubs;
  codemap_unparsed_files: string[];
  edges: OracleComparison;
  edges_parsed_importers: OracleComparison;
  sampled_targets: OracleSampledTargets;
  pagerank: OraclePageRank;
  diagnostics: OracleDiagnostics;
  gates: OracleGate[];
}

export interface ClaudeEvalGraderSpec {
  name: string;
  type: "tool_used" | "tool_order" | "regex" | "file_exists" | "llm" | "baseline";
  tool?: string;
  input_match?: string;
  pattern?: string;
  match?: "contains" | "not_contains";
  min?: number;
  max?: number;
  arm?: "with-only" | "both" | "without-only";
  weight?: number;
}

export interface ClaudeEvalCase {
  schema_version: string;
  name: string;
  description: string;
  tags?: string[];
  runs?: number;
  context?: {
    scaffold_script?: string;
    history_file?: string;
  };
  execution: {
    prompt: string;
    max_turns?: number;
    timeout_seconds?: number;
  };
  graders: ClaudeEvalGraderSpec[];
}

export interface ClaudeEvalGraderRunResult {
  name: string;
  passed: boolean;
  weight: number;
  explanation: string;
  withOnly: boolean;
  scored: boolean;
}

export interface ClaudeEvalArmRun {
  score: number;
  passed: boolean;
  turns: number;
  costUsd: number;
  judgeCostUsd: number;
  durationSeconds: number;
  startedAt: string;
  error: string | null;
  tracePath?: string;
  skippedPaidGraders?: boolean;
  graders: ClaudeEvalGraderRunResult[];
}

export interface ClaudeEvalCaseResult {
  name: string;
  dir: string;
  source: string;
  promptMarkdown: string;
  runsPerCase: number;
  timeoutSeconds: number;
  maxTurns: number;
  arms: {
    with: ClaudeEvalArmRun[];
    without?: ClaudeEvalArmRun[];
  };
  aggregates: {
    score: number;
    passRate: number;
    scoreWithout?: number;
    passRateWithout?: number;
    delta?: number;
  };
}

export interface ClaudeEvalResults {
  schemaVersion: number;
  claudeVersion: string;
  startedAt: string;
  durationSeconds: number;
  costUsd: number;
  partial: boolean;
  suite: {
    root: string;
    ablation: string;
    threshold: number;
    concurrency: number;
  };
  cases: ClaudeEvalCaseResult[];
  aggregates: {
    casesTotal: number;
    casesPassed: number;
    overallScore: number;
    overallPassRate: number;
    meanDelta?: number;
  };
}

export interface OxcgenInspectModule {
  importer: string;
  specifier: string;
  start: number;
  end: number;
  kind: string;
  semantics: string;
  resolution: string;
  target?: string | null;
  packageName?: string | null;
  mode: string;
  program: string;
}

export interface OxcgenInspectProgram {
  config: string;
  configHash: string;
  roots: string[];
}

export interface OxcgenInspectReport {
  schemaVersion: number;
  backend: string;
  programs: OxcgenInspectProgram[];
  modules: OxcgenInspectModule[];
  runtimeModules: OxcgenInspectModule[];
}

export interface NpmPackageManifest {
  name?: string;
  version?: string;
  claudeCodeVersion?: string;
  bin?: string | { [name: string]: string };
  scripts?: { [name: string]: string };
  dependencies?: { [name: string]: string };
  devDependencies?: { [name: string]: string };
  peerDependencies?: { [name: string]: string };
  peerDependenciesMeta?: { [name: string]: { optional?: boolean } };
}

export interface CargoLockPackage {
  name: string;
  version: string;
}

export interface CargoLock {
  package: CargoLockPackage[];
}
