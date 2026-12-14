export interface HyperfineExport {
  schema_version: number;
  metadata: Metadata;
  primary_metric: string;
  results: JsonBenchmarkResult[];
}
export interface Metadata {
  hyperfine_version: string;
  start_time?: string;
  platform: Platform;
}
export interface Platform {
  os?: string;
  architecture?: string;
}
export interface JsonBenchmarkResult {
  command: string;
  name?: string;
  parameters?: {
    [k: string]: Parameter;
  };
  environment?: {
    [k: string]: string;
  };
  summary: {
    [k: string]: StatisticalSummary;
  };
  [k: string]: unknown;
}
export interface Parameter {
  value: string;
}
export interface StatisticalSummary {
  unit?: string;
  count: number;
  mean: number;
  stddev: number | null;
  median: number;
  min: number;
  max: number;
}
