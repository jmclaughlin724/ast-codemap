/**
 * The two generated data files, validated against their schemas once per build. The components
 * and their view modules read every figure from here; nothing in the browser imports this module.
 */

import benchJson from "../../docs/_generated/headless-agent-benchmarks.json";
import type {
  SymbolLookup,
  VisualWidgets,
} from "../../docs/_generated/types/visual-widgets.schema.ts";
import widgetsJson from "../../docs/_generated/visual-widgets.json";
import type { AgentBenchSummary, BenchReport } from "../../scripts/report-types.ts";
import {
  errorsText,
  validateBenchReport,
  validateVisualWidgets,
} from "../../scripts/validators.mts";
import { fileName } from "./format.ts";

function validatedReport(): BenchReport {
  const candidate: unknown = benchJson;
  if (!validateBenchReport(candidate)) {
    throw new Error(
      `headless-agent-benchmarks.json fails its schema: ${errorsText(validateBenchReport)}`,
    );
  }
  return candidate;
}

function validatedWidgets(): VisualWidgets {
  const candidate: unknown = widgetsJson;
  if (!validateVisualWidgets(candidate)) {
    throw new Error(`visual-widgets.json fails its schema: ${errorsText(validateVisualWidgets)}`);
  }
  return candidate;
}

export const report: BenchReport = validatedReport();
export const widgets: VisualWidgets = validatedWidgets();

if (report.corpus.repo !== widgets.corpus.repo || report.corpus.commit !== widgets.corpus.commit) {
  throw new Error(
    `The two data files measured different corpora: ${report.corpus.repo}@${report.corpus.commit} and ${widgets.corpus.repo}@${widgets.corpus.commit}`,
  );
}

/** The Criterion median of one benchmark, by its `<group>/<benchmark>` id. */
export function microMedianMs(name: string): number {
  const bench = widgets.micro.find((candidate) => candidate.name === name);
  if (bench === undefined) {
    throw new Error(`visual-widgets.json: micro has no "${name}" record`);
  }
  return bench.median_ms;
}

export function symbolLookup(query: string): SymbolLookup {
  const lookup = widgets.symbols.find((candidate) => candidate.query === query);
  if (lookup === undefined) {
    throw new Error(`visual-widgets.json: symbols has no "${query}" record`);
  }
  return lookup;
}

/**
 * The agents the report holds, in the order the report lists them. The spread gives the
 * `BenchAgents` interface an object-literal type, the form `Object.values` reads property types
 * from; on the interface itself it returns `any[]`.
 */
export function measuredAgents(): AgentBenchSummary[] {
  return Object.values({ ...report.agents }).filter((agent) => agent !== undefined);
}

/** Path of a ranked hub relative to the directory the map was focused on. */
export function hubName(path: string): string {
  const prefix = `${widgets.hubs.focus}/`;
  if (!path.startsWith(prefix)) {
    throw new Error(`visual-widgets.json: hub ${path} is outside ${widgets.hubs.focus}`);
  }
  return path.slice(prefix.length);
}

/** File names of the ranked hubs the file-name search did not match. */
export function missedHubNames(): string[] {
  return widgets.hubs.hubs.filter((hub) => !hub.glob_hit).map((hub) => fileName(hub.path));
}
