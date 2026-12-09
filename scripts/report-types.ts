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

export interface RunMetrics {
  agent: AgentId;
  mode: RunMode;
  task: TaskId;
  model?: string | undefined;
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
  tasks: BenchTaskSummary[];
  payloads: PayloadMetrics;
  agents: BenchAgents;
}

export interface OgCard {
  file: string;
  width: number;
  height: number;
}

/** `public/og/manifest.json`, written by `scripts/generate-og-images.mts`. */
export interface OgManifest {
  version: string;
  benchmarks_sha256: string;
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
export interface MarketingManifest {
  version: string;
  benchmarks_sha256: string;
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
