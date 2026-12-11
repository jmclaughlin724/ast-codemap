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

export function measured(value: number | null | undefined, field: string): number {
  if (value === undefined || value === null) {
    throw new Error(`no ${field} is recorded`);
  }
  return value;
}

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

export function oracleSymbols(oracle: OracleReport, query: string): OracleSymbolQuery {
  const lookup = oracle.symbols.find((candidate) => candidate.query === query);
  if (lookup === undefined) {
    throw new Error(`oracle-measurements.json: symbols has no "${query}" record`);
  }
  return lookup;
}

export function hubName(hubs: OracleHubs, path: string): string {
  const prefix = `${hubs.focus}/`;
  if (!path.startsWith(prefix)) {
    throw new Error(`oracle-measurements.json: hub ${path} is outside ${hubs.focus}`);
  }
  return path.slice(prefix.length);
}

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

export function oracleRecallPct(run: RunMetrics): number | undefined {
  return run.graded_against === undefined ? undefined : (run.recall_pct ?? undefined);
}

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

export function measuredAgents(report: BenchReport): AgentBenchSummary[] {
  return Object.values({ ...report.agents }).filter((agent) => agent !== undefined);
}
