/**
 * The one declaration of every data file a script in this repository writes.
 * `npm --prefix schemas run generate:reports` turns each root type into a JSON Schema under
 * `schemas/reports/`, and `scripts/validators.mts` compiles those schemas.
 */

export type AgentId = "claude" | "codex" | "antigravity" | "hermes";
export type TaskId = "blast_radius" | "package_map" | "symbol_lookup";
export type RunMode = "default" | "codemap";

/** One agent run of one task in one mode. */
/**
 * One model call of a Claude run, in the order the SDK streamed them: the tools the call asked
 * for and the input tokens it sent. Output tokens are left out because the SDK's assistant
 * messages carry the usage at message start; the result message holds the run's output total.
 */
export interface RunStep {
  /** Milliseconds from the start of the run to the first streamed part of this call. */
  elapsed_ms: number;
  tools: string[];
  input_tokens: number;
  cache_creation_input_tokens: number;
  cache_read_input_tokens: number;
}

/** The `codemap` binary a measurement ran: `codemap --version` and the SHA-256 of its bytes. */
export interface CodemapBinary {
  version: string;
  sha256: string;
}

export interface RunMetrics {
  agent: AgentId;
  mode: RunMode;
  task: TaskId;
  /** The model the agent's main loop ran. */
  model?: string | undefined;
  /** Every model whose tokens the run's totals count, sorted, when the agent reports them by model. */
  models?: string[] | undefined;
  provider?: string | undefined;
  conversation_id?: string | undefined;
  total_tokens: number;
  fresh_tokens: number;
  fresh_input_tokens?: number | undefined;
  cached_input_tokens?: number | undefined;
  output_tokens?: number | undefined;
  /** Counted in the agent's `turns_unit`. */
  turns: number;
  tool_calls?: number | undefined;
  codemap_tool_calls?: number | undefined;
  spillovers?: number | undefined;
  duration_ms: number;
  cost_usd?: number | null | undefined;
  /**
   * With `graded_against` set: the share, in percent, of the oracle's files for the task that the
   * answer names unambiguously by path. Without it, a score from an earlier grader.
   */
  recall_pct?: number | null | undefined;
  accuracy_detail?: string | undefined;
  /** How `recall_pct` was graded: `file-path recall against the typescript <version> oracle at <corpus commit>`. */
  graded_against?: string | undefined;
  /** The `codemap` binary a codemap-mode run served. */
  codemap?: CodemapBinary | undefined;
  /** The run's full final answer, so the run can be graded again without rerunning it. */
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

export interface AgentTasks {
  blast_radius?: TaskComparison | undefined;
  package_map?: TaskComparison | undefined;
  symbol_lookup?: TaskComparison | undefined;
}

export interface AgentBenchSummary {
  id: AgentId;
  name: string;
  logo: string;
  cli: string;
  cli_version: string;
  model?: string | undefined;
  /** What one of this agent's `turns` counts; each agent reports a different event. */
  turns_unit?: string | undefined;
  completed_task_count: number;
  note?: string | undefined;
  aggregate: AgentAggregate;
  tasks: AgentTasks;
}

export interface BenchAgents {
  claude?: AgentBenchSummary | undefined;
  codex?: AgentBenchSummary | undefined;
  antigravity?: AgentBenchSummary | undefined;
  hermes?: AgentBenchSummary | undefined;
}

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

/** `docs/_generated/headless-agent-benchmarks.json`, written by `scripts/bench-headless-agents.mts`. */
export interface BenchReport {
  generated_at: string;
  corpus: BenchCorpus;
  /** The binary that measured `payloads` and `corpus.indexed_files`, which every invocation measures again. */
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

/**
 * The SHA-256 of each generated data file the image generators read, which their manifests record
 * so the release check finds an image built from older data.
 */
export interface InputHashes {
  benchmarks_sha256: string;
  visual_widgets_sha256: string;
  oracle_sha256: string;
}

/** `public/og/manifest.json`, written by `scripts/generate-og-images.mts`. */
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

/** `marketing/assets/manifest.json`, written by `scripts/generate-marketing-assets.mts`. */
/** `InputHashes`, and `.codemap.toml`, whose boundary rule the marketing images show. */
export interface MarketingInputHashes extends InputHashes {
  config_sha256: string;
}

export interface MarketingManifest extends MarketingInputHashes {
  version: string;
  images: MarketingImage[];
  videos: MarketingVideo[];
  gifs: MarketingGif[];
}

/** `.blume/release-verified.json`, written by `scripts/release.mts`. */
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

/**
 * The `result` event of `agy -p --output-format stream-json`, the same shape as the `json`
 * envelope: the envelope fields table of https://antigravity.google/docs/cli/headless.md
 * ("The envelope contains these fields:"). `finished_reason` appears in a run captured with
 * `agy 1.5.27` on 2026-12-09 but not in that table. Antigravity publishes no JSON Schema.
 */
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

/** The `init` payload table of headless.md. */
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

/** headless.md, "Tool calls in the stream": `tool_info` holds `name`, `parameters`, `output` and `error`. */
export interface AgyToolInfo {
  name: string;
  parameters: AgyToolArguments;
  output?: string;
  error?: AgyToolError;
}

/** The `step_update` payload table of headless.md. */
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

/**
 * One line of `agy -p --output-format stream-json`: headless.md says "Every line is an event
 * object whose `event` field names its type" and that its payload sits under the key of that
 * name. The captured `init` event also carries a top-level `conversation_id`.
 */
export interface AgyStreamEvent {
  event: string;
  conversation_id?: string;
  init?: AgyStreamInit;
  step_update?: AgyStepUpdate;
  result?: AgyPrintResult;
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

/**
 * The `hermes -z --usage-file` report. Hermes publishes no schema; the keys are `_USAGE_KEYS` and
 * `_write_usage_file` in `hermes_cli/oneshot.py` (Hermes Agent v0.22.4). `input_tokens` is the
 * uncached input (`agent/turn_usage.py`, `session_input_tokens += canonical_usage.input_tokens`).
 */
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

/** One candidate answer set against the TypeScript oracle's answer to the same question. */
export interface OracleComparison {
  /** What produced the candidate set: the codemap command or the exact baseline search. */
  candidate: string;
  candidate_count: number;
  oracle_count: number;
  true_positives: number;
  false_positives: number;
  false_negatives: number;
  /** `true_positives / candidate_count`; null when the candidate returned nothing. */
  precision: number | null;
  /** `true_positives / oracle_count`; null when the oracle found nothing. */
  recall: number | null;
  /** Items the candidate returned that the oracle did not, sorted. */
  false_positive_items: string[];
  /** Items the oracle found that the candidate did not return, sorted. */
  false_negative_items: string[];
}

/** One question the oracle answers, with codemap's answer and the default searches' answers. */
export interface OracleTask {
  /** The oracle's full answer, sorted; other scripts grade against it. */
  oracle_items: string[];
  codemap: OracleComparison;
  /** The searches an agent runs without codemap (`git grep`, `git ls-files`), in a fixed order. */
  baselines: OracleComparison[];
}

/** The import graph TypeScript resolves over the corpus's tracked source files. */
export interface OracleGraph {
  tracked_files: number;
  /** Tracked files TypeScript parses as JS or TS and that are not declaration files. */
  source_files: number;
  declaration_files: number;
  tsconfig_files: number;
  /** `preProcessFile` import references in the source files. */
  import_references: number;
  /** Distinct importer-to-source-file pairs. */
  internal_edges: number;
  /** References TypeScript resolved to a file that is not a tracked source file. */
  external_references: number;
  unresolved_references: number;
}

export interface OracleConfigDiagnostic {
  tsconfig: string;
  code: number;
  message: string;
}

/** The Jest that decides which oracle dependents in one package are tests. */
export interface OracleTestPackage {
  /** Directory of the nearest `package.json` of one or more oracle dependents. */
  package_dir: string;
  /** `jest --version` of `<package_dir>/node_modules/.bin/jest`; null when yarn linked none there. */
  jest_version: string | null;
  /** Files `jest --listTests` lists when run in `package_dir`. */
  listed_tests: number;
  oracle_dependents: number;
}

export interface OracleSymbolQuery {
  query: string;
  /**
   * Declarations whose name contains `query`, case-insensitive, in the files TypeScript parses as
   * JS or TS. Items are `path:line`, the key a `git grep -n` line shares with a declaration; the
   * script fails when two matching declarations share one line.
   */
  declarations: OracleTask;
  /** Lines `git grep -n -F <query>` prints over the whole corpus, every file type included. */
  grep_lines: number;
  /** codemap hits in files TypeScript does not parse as JS or TS (Rust, Python, ...) as `path:line:name`, sorted. */
  codemap_outside_oracle_scope: string[];
}

export interface OracleHub {
  path: string;
  codemap_importers: number;
  oracle_importers: number;
  codemap_transitive_dependents: number;
  oracle_transitive_dependents: number;
}

/** The most depended-upon files under `focus`. */
export interface OracleHubs {
  focus: string;
  limit: number;
  /** The `limit` oracle source files under `focus` with the most oracle direct importers, ties broken by path. */
  oracle_ranking: OracleHub[];
  /** codemap's top-`limit` files (`codemap map`, ranked by PageRank) against the `oracle_ranking` paths. */
  codemap: OracleComparison;
  baselines: OracleComparison[];
  /** codemap's top-`limit` files in codemap's order. */
  rows: OracleHub[];
}

/** `docs/_generated/oracle-measurements.json`, written by `scripts/measure-oracle.mts`. */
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
}
