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
import type { AgentBenchSummary, AgentId, BenchReport } from "./report-types.ts";
import {
  ajv2020,
  pluginIdentity,
  validateBenchReport,
  validateVisualWidgets,
} from "./validators.mts";

export const REPO_ROOT = resolve(import.meta.dirname, "..");
/** The pinned facebook/react checkout `examples/agent_vs_codemap.rs` clones. */
export const REACT_CORPUS = join(REPO_ROOT, "target", "bench", "react");
const BENCH_PATH = join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json");
const WIDGETS_PATH = join(REPO_ROOT, "docs", "_generated", "visual-widgets.json");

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

/**
 * Kept only for `generate-marketing-assets.mts`; `measurement-lookups.ts` owns this lookup.
 * Delete it once that script imports `benchAgent` from there.
 */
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
    throw new Error(
      `${WIDGETS_PATH} fails its schema: ${ajv2020.errorsText(validateVisualWidgets.errors)}`,
    );
  }
  return widgets;
}

/**
 * Kept only for `generate-marketing-assets.mts`: takumi's `image()` takes the file's bytes as its
 * `src` (`ImageNode.src: string | Uint8Array | ArrayBuffer | RgbaImage`), so no data URI is
 * needed. Delete it once that script passes `readFileSync` bytes.
 */
export function svgDataUri(relPath: string): string {
  const raw = readFileSync(join(REPO_ROOT, relPath), "utf8");
  return `data:image/svg+xml;base64,${Buffer.from(raw, "utf8").toString("base64")}`;
}

/**
 * Kept only for `bench-headless-agents.mts`: the repository stores LF (`.gitattributes`
 * `eol=lf`) and the CLIs it reads print LF, so `text.split("\n")` gives the same lines. Delete it
 * once that script calls `split` directly.
 */
export function splitLines(text: string): string[] {
  return text.split("\n").map((line) => (line.endsWith("\r") ? line.slice(0, -1) : line));
}
