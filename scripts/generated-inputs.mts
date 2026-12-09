/**
 * The inputs the image generators and the release script share: the repository root, the
 * generated data files validated against their schemas, and the Google Fonts families the cards
 * render with. Each script holds no copy of a file shape or a font list.
 */

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import type { GoogleFontFamily } from "takumi-js/helpers";
import type { VisualWidgets } from "../docs/_generated/types/visual-widgets.schema.ts";
import type { BenchReport, OracleReport } from "./report-types.ts";
import {
  ajv2020,
  pluginIdentity,
  validateBenchReport,
  validateOracleReport,
  validateVisualWidgets,
} from "./validators.mts";

export const REPO_ROOT = resolve(import.meta.dirname, "..");
/** The pinned facebook/react checkout `examples/agent_vs_codemap.rs` clones. */
export const REACT_CORPUS = join(REPO_ROOT, "target", "bench", "react");
/** Child-process output limit: execFile's 1 MiB default is too small for corpus listings and agent streams. */
export const MAX_OUTPUT_BYTES = 256 * 1024 * 1024;
const BENCH_PATH = join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json");
const WIDGETS_PATH = join(REPO_ROOT, "docs", "_generated", "visual-widgets.json");
const ORACLE_PATH = join(REPO_ROOT, "docs", "_generated", "oracle-measurements.json");

/** The families `googleFonts` loads for every card, as `DISPLAY` and `MONO` name them. */
export const FONT_FAMILIES: GoogleFontFamily[] = [
  { name: "Hanken Grotesk", weight: [400, 500, 600, 700] },
  { name: "IBM Plex Mono", weight: [400, 500, 600, 700] },
];
export const DISPLAY = '"Hanken Grotesk"';
export const MONO = '"IBM Plex Mono"';

/** The version every manifest carries. */
export function readPluginVersion(): string {
  return pluginIdentity(JSON.parse(readFileSync(join(REPO_ROOT, "plugin.json"), "utf8"))).version;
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
    throw new Error(
      `${BENCH_PATH} fails its schema: ${ajv2020.errorsText(validateBenchReport.errors)}`,
    );
  }
  return { report, sha256: createHash("sha256").update(raw, "utf8").digest("hex") };
}

/** What `examples/agent_vs_codemap.rs` measured, validated against the schema it derives. */
export function readVisualWidgets(): VisualWidgets {
  const widgets: unknown = JSON.parse(readFileSync(WIDGETS_PATH, "utf8"));
  if (!validateVisualWidgets(widgets)) {
    throw new Error(
      `${WIDGETS_PATH} fails its schema: ${ajv2020.errorsText(validateVisualWidgets.errors)}`,
    );
  }
  return widgets;
}

/**
 * What `scripts/measure-oracle.mts` measured against the TypeScript-compiler and Jest oracle, the
 * owner of every accuracy figure, validated against its schema.
 */
export function readOracleReport(): OracleReport {
  const oracle: unknown = JSON.parse(readFileSync(ORACLE_PATH, "utf8"));
  if (!validateOracleReport(oracle)) {
    throw new Error(
      `${ORACLE_PATH} fails its schema: ${ajv2020.errorsText(validateOracleReport.errors)}`,
    );
  }
  return oracle;
}
