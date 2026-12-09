/**
 * Record lookups in the three generated data files, shared by the image generators and the site
 * components, and the derivations more than one of them shows: the baseline a compact figure
 * compares codemap with, and the agent recall the oracle graded. A missing record is an error:
 * every caller names a record the generators write. The module reads no file, so both the Node
 * scripts and the Astro build import it.
 */

import type {
  SymbolLookup,
  VisualWidgets,
} from "../docs/_generated/types/visual-widgets.schema.ts";
import type {
  AgentBenchSummary,
  AgentId,
  BenchReport,
  OracleComparison,
  OracleHubs,
  OracleReport,
  OracleSymbolQuery,
  RunMetrics,
  RunMode,
  TaskComparison,
  TaskId,
} from "./report-types.ts";

/** A value a figure shows; a value the data file left `null` or out is an error, not a blank. */
export function measured(value: number | null | undefined, field: string): number {
  if (value === undefined || value === null) {
    throw new Error(`no ${field} is recorded`);
  }
  return value;
}

/** The Criterion median of one benchmark, by its `<group>/<benchmark>` id. */
export function microMedianMs(widgets: VisualWidgets, name: string): number {
  const bench = widgets.micro.find((candidate) => candidate.name === name);
  if (bench === undefined) {
    throw new Error(`visual-widgets.json: micro has no "${name}" record`);
  }
  return bench.median_ms;
}

/** The wall time of one `render::symbol_search` call. */
export function symbolLookup(widgets: VisualWidgets, query: string): SymbolLookup {
  const lookup = widgets.symbols.find((candidate) => candidate.query === query);
  if (lookup === undefined) {
    throw new Error(`visual-widgets.json: symbols has no "${query}" record`);
  }
  return lookup;
}

/** codemap's and the searches' declarations for one query, against the oracle's. */
export function oracleSymbols(oracle: OracleReport, query: string): OracleSymbolQuery {
  const lookup = oracle.symbols.find((candidate) => candidate.query === query);
  if (lookup === undefined) {
    throw new Error(`oracle-measurements.json: symbols has no "${query}" record`);
  }
  return lookup;
}

/** Path of a ranked hub relative to the directory the map was focused on. */
export function hubName(hubs: OracleHubs, path: string): string {
  const prefix = `${hubs.focus}/`;
  if (!path.startsWith(prefix)) {
    throw new Error(`oracle-measurements.json: hub ${path} is outside ${hubs.focus}`);
  }
  return path.slice(prefix.length);
}

/**
 * The default search a single figure compares codemap with: the one with the highest recall
 * against the oracle, then the fewest false positives, so codemap is never set against the
 * weakest search.
 */
export function bestBaseline(baselines: OracleComparison[], what: string): OracleComparison {
  const [best] = baselines.toSorted((a, b) => {
    const byRecall =
      measured(b.recall, `${what} baseline recall`) - measured(a.recall, `${what} baseline recall`);
    return byRecall === 0 ? a.false_positives - b.false_positives : byRecall;
  });
  if (best === undefined) {
    throw new Error(`oracle-measurements.json: ${what} has no baseline`);
  }
  return best;
}

/**
 * A run's answer recall in percent when `scripts/bench-headless-agents.mts` graded it against the
 * oracle; `undefined` for a run graded against codemap's own output, which measures nothing.
 */
export function oracleRecallPct(run: RunMetrics): number | undefined {
  return run.graded_against === undefined ? undefined : (run.recall_pct ?? undefined);
}

/**
 * True when the oracle graded every run the agent recorded, so the aggregate's average recall
 * measures the answers rather than their agreement with codemap.
 */
export function gradedByOracle(agent: AgentBenchSummary): boolean {
  return Object.values({ ...agent.tasks }).every(
    (comparison) =>
      comparison === undefined ||
      [comparison.default, comparison.codemap].every(
        (run) => run === null || run.graded_against !== undefined,
      ),
  );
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
