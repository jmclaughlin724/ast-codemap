export interface HermesUsage {
  estimated_cost_usd: number | null;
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
  failure?: string;
  auxiliary?: HermesAuxiliaryUsage;
  total_including_auxiliary?: HermesUsageTotal;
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
  by_task: {
    [k: string]: HermesAuxiliaryTaskCounters;
  };
}
export interface HermesAuxiliaryTaskCounters {
  api_calls: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  reasoning_tokens: number;
  estimated_cost_usd: number;
}
export interface HermesUsageTotal {
  estimated_cost_usd: number | null;
  total_tokens: number;
  api_calls: number;
}
