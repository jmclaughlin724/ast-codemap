export type AgentId = "claude" | "codex" | "antigravity" | "hermes";
export type RunMode = "default" | "codemap";
export type TaskId = "blast_radius" | "package_map" | "symbol_lookup";

export interface HeadlessAgentBenchmarksSchema {
  agents: BenchAgents;
  codemap?: CodemapBinary;
  corpus: BenchCorpus;
  generated_at: string;
  payloads: PayloadMetrics;
  tasks: BenchTaskSummary[];
}
export interface BenchAgents {
  antigravity?: AgentBenchSummary;
  claude?: AgentBenchSummary;
  codex?: AgentBenchSummary;
  hermes?: AgentBenchSummary;
}
export interface AgentBenchSummary {
  aggregate: AgentAggregate;
  cli: string;
  cli_version: string;
  completed_task_count: number;
  id: AgentId;
  logo: string;
  model?: string;
  name: string;
  note?: string;
  tasks: AgentTasks;
  turns_unit?: string;
}
export interface AgentAggregate {
  codemap_avg_recall_pct?: number;
  codemap_duration_ms: number;
  codemap_fresh_tokens: number;
  codemap_total_tokens: number;
  codemap_turns: number;
  default_avg_recall_pct?: number;
  default_duration_ms: number;
  default_fresh_tokens: number;
  default_total_tokens: number;
  default_turns: number;
  fresh_ratio: number;
  fresh_reduction_pct: number;
  total_ratio: number;
  total_reduction_pct: number;
}
export interface AgentTasks {
  blast_radius?: TaskComparison;
  package_map?: TaskComparison;
  symbol_lookup?: TaskComparison;
}
export interface TaskComparison {
  codemap: RunMetrics | null;
  default: RunMetrics | null;
  fresh_ratio?: number;
  fresh_reduction_pct?: number;
  quota_limited?: boolean;
  total_ratio?: number;
  total_reduction_pct?: number;
}
export interface RunMetrics {
  accuracy_detail?: string;
  agent: AgentId;
  answer?: string;
  answer_preview?: string;
  cached_input_tokens?: number;
  cli_version?: string;
  codemap?: CodemapBinary;
  codemap_tool_calls?: number;
  completed_at?: string;
  conversation_id?: string;
  cost_usd?: number | null;
  duration_ms: number;
  fresh_input_tokens?: number;
  fresh_tokens: number;
  graded_against?: string;
  mode: RunMode;
  model?: string;
  models?: string[];
  output_tokens?: number;
  provider?: string;
  recall_pct?: number | null;
  result_is_error?: boolean;
  result_ms?: number;
  spillovers?: number;
  started_at?: string;
  steps?: RunStep[];
  stream_closed_ms?: number;
  task: TaskId;
  tool_calls?: number;
  total_tokens: number;
  turns: number;
}
export interface CodemapBinary {
  sha256: string;
  version: string;
}
export interface RunStep {
  cache_creation_input_tokens: number;
  cache_read_input_tokens: number;
  elapsed_ms: number;
  input_tokens: number;
  tools: string[];
}
export interface BenchCorpus {
  commit: string;
  indexed_files: number;
  repo: string;
}
export interface PayloadMetrics {
  blast_radius: BlastRadiusPayload;
  package_map: PackageMapPayload;
  symbol_lookup: SymbolLookupPayload;
  tokenizer: string;
}
export interface BlastRadiusPayload {
  codemap_bytes: number;
  codemap_impact_bytes: number;
  codemap_impact_tokens_cl100k: number;
  codemap_impact_tokens_o200k: number;
  codemap_tokens_cl100k: number;
  codemap_tokens_o200k: number;
  default_bytes: number;
  default_tokens_cl100k: number;
  default_tokens_o200k: number;
}
export interface PackageMapPayload {
  codemap_bytes: number;
  codemap_tokens_cl100k: number;
  codemap_tokens_o200k: number;
  default_bytes: number;
  default_tokens_cl100k: number;
  default_tokens_o200k: number;
  file_count: number;
}
export interface SymbolLookupPayload {
  codemap_bytes: number;
  codemap_decls: number;
  codemap_tokens_cl100k: number;
  codemap_tokens_o200k: number;
  default_bytes: number;
  default_lines: number;
  default_tokens_cl100k: number;
  default_tokens_o200k: number;
}
export interface BenchTaskSummary {
  id: TaskId;
  label: string;
  short: string;
}
