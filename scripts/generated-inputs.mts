/**
 * Reads the generated data files the image generators and the release script share, validated
 * against their schemas, so each script holds no copy of a file shape.
 */

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import type { VisualWidgets } from "../docs/_generated/types/visual-widgets.schema.ts";
import type { AgentBenchSummary, AgentId, BenchReport } from "./report-types.ts";
import {
  errorsText,
  validateAgentPlugin,
  validateBenchReport,
  validateVisualWidgets,
} from "./validators.mts";

const REPO_ROOT = resolve(import.meta.dirname, "..");
const BENCH_PATH = join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json");
const WIDGETS_PATH = join(REPO_ROOT, "docs", "_generated", "visual-widgets.json");

/** The version every manifest carries; `tests/cli.rs` keeps it equal to `Cargo.toml`. */
export function readPluginVersion(): string {
  const manifest: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "plugin.json"), "utf8"));
  if (!validateAgentPlugin(manifest)) {
    throw new Error(`plugin.json fails its upstream schema: ${errorsText(validateAgentPlugin)}`);
  }
  if (manifest.version === undefined) {
    throw new Error("plugin.json has no version");
  }
  return manifest.version;
}

export interface BenchInput {
  report: BenchReport;
  sha256: string;
}

/** The benchmark report and the SHA-256 of its bytes, which both manifests record. */
export function readBenchReport(): BenchInput {
  const raw = readFileSync(BENCH_PATH, "utf8");
  const report: unknown = JSON.parse(raw);
  if (!validateBenchReport(report)) {
    throw new Error(`${BENCH_PATH} fails its schema: ${errorsText(validateBenchReport)}`);
  }
  return { report, sha256: createHash("sha256").update(raw, "utf8").digest("hex") };
}

export function benchAgent(report: BenchReport, id: AgentId): AgentBenchSummary {
  const agent = report.agents[id];
  if (agent === undefined) {
    throw new Error(`${BENCH_PATH} has no "${id}" agent`);
  }
  return agent;
}

/** What `examples/agent_vs_codemap.rs` measured, validated against the schema it derives. */
export function readVisualWidgets(): VisualWidgets {
  const widgets: unknown = JSON.parse(readFileSync(WIDGETS_PATH, "utf8"));
  if (!validateVisualWidgets(widgets)) {
    throw new Error(`${WIDGETS_PATH} fails its schema: ${errorsText(validateVisualWidgets)}`);
  }
  return widgets;
}
