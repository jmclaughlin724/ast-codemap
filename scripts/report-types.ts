/**
 * The one declaration of every data file a script in this repository writes.
 * `npm --prefix schemas run generate:reports` turns each root type into a JSON Schema under
 * `schemas/reports/`, and `scripts/validators.mts` compiles those schemas.
 */

export type AgentId = "claude" | "codex" | "antigravity" | "hermes";
export type TaskId = "blast_radius" | "package_map" | "symbol_lookup";
export type RunMode = "default" | "codemap";

/** One agent run of one task in one mode. */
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
