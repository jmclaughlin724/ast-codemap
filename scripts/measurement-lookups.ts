/**
 * Record lookups in the two generated data files, shared by the image generators and the site
 * components. A missing record is an error: every caller names a record the generators write.
 * The module reads no file, so both the Node scripts and the Astro build import it.
 */

import type {
  SymbolLookup,
  VisualWidgets,
} from "../docs/_generated/types/visual-widgets.schema.ts";
import type {
  AgentBenchSummary,
  AgentId,
  BenchReport,
  RunMetrics,
  RunMode,
  TaskComparison,
  TaskId,
} from "./report-types.ts";

/** The Criterion median of one benchmark, by its `<group>/<benchmark>` id. */
export function microMedianMs(widgets: VisualWidgets, name: string): number {
  const bench = widgets.micro.find((candidate) => candidate.name === name);
  if (bench === undefined) {
    throw new Error(`visual-widgets.json: micro has no "${name}" record`);
  }
  return bench.median_ms;
}

export function symbolLookup(widgets: VisualWidgets, query: string): SymbolLookup {
  const lookup = widgets.symbols.find((candidate) => candidate.query === query);
  if (lookup === undefined) {
    throw new Error(`visual-widgets.json: symbols has no "${query}" record`);
  }
  return lookup;
}

/** Path of a ranked hub relative to the directory the map was focused on. */
export function hubName(widgets: VisualWidgets, path: string): string {
  const prefix = `${widgets.hubs.focus}/`;
  if (!path.startsWith(prefix)) {
    throw new Error(`visual-widgets.json: hub ${path} is outside ${widgets.hubs.focus}`);
  }
  return path.slice(prefix.length);
}

export function benchAgent(report: BenchReport, id: AgentId): AgentBenchSummary {
  const agent = report.agents[id];
  if (agent === undefined) {
    throw new Error(`headless-agent-benchmarks.json has no "${id}" agent`);
  }
  return agent;
}

export function benchComparison(agent: AgentBenchSummary, task: TaskId): TaskComparison {
  const comparison = agent.tasks[task];
  if (comparison === undefined) {
    throw new Error(`headless-agent-benchmarks.json: agent "${agent.id}" has no "${task}" record`);
  }
  return comparison;
}

export function benchRun(agent: AgentBenchSummary, task: TaskId, mode: RunMode): RunMetrics {
  const run = benchComparison(agent, task)[mode];
  if (run === null) {
    throw new Error(
      `headless-agent-benchmarks.json: agent "${agent.id}" has no ${mode} "${task}" run`,
    );
  }
  return run;
}

/**
 * The agents the report holds, in the order the report lists them. The spread gives the
 * `BenchAgents` interface an object-literal type, the form `Object.values` reads property types
 * from; on the interface itself it returns `any[]`.
 */
export function measuredAgents(report: BenchReport): AgentBenchSummary[] {
  return Object.values({ ...report.agents }).filter((agent) => agent !== undefined);
}
