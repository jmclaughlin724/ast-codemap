/**
 * The figures and rows the benchmark tables on `docs/benchmarks.mdx` render. Every figure comes
 * from the two data files through `measurements.ts`; a cell whose value no file records reads
 * `NOT_RECORDED`.
 */

import type {
  AgentBenchSummary,
  AgentId,
  BenchTaskSummary,
  RunMetrics,
} from "../../scripts/report-types.ts";
import {
  benchAgent,
  benchComparison,
  benchRun,
  gradedByOracle,
  measuredAgents,
  oracleRecallPct,
} from "../../scripts/measurement-lookups.ts";
import { agentRuns, taskRuns, type CompleteRuns } from "./benchmark-content.ts";
import { COUNT, DOLLARS, MULTIPLE, PERCENT, SECONDS, change, quotient } from "./format.ts";
import { report } from "./measurements.ts";

export const NOT_RECORDED = "not recorded";
const NOT_RUN = "not run";

/** How many times faster the codemap run finished than the default run. */
function speed(defaultMs: number, codemapMs: number, what: string): string {
  return defaultMs >= codemapMs
    ? `${MULTIPLE.format(quotient(defaultMs, codemapMs, what))}× faster`
    : `${MULTIPLE.format(quotient(codemapMs, defaultMs, what))}× slower`;
}

function optionalCount(value: number | undefined): string {
  return value === undefined ? NOT_RECORDED : COUNT.format(value);
}

interface PairTotal {
  without: number;
  withCodemap: number;
}

/** Sums of one per-run value over the default and codemap runs; `undefined` when a run lacks it. */
function pairTotal(
  runs: CompleteRuns[],
  pick: (run: RunMetrics) => number | undefined,
): PairTotal | undefined {
  const total: PairTotal = { without: 0, withCodemap: 0 };
  for (const pair of runs) {
    const without = pick(pair.default);
    const withCodemap = pick(pair.codemap);
    if (without === undefined || withCodemap === undefined) {
      return undefined;
    }
    total.without += without;
    total.withCodemap += withCodemap;
  }
  return total;
}

function pairText(total: PairTotal | undefined, format: (value: number) => string): string {
  return total === undefined
    ? NOT_RECORDED
    : `${format(total.without)} → ${format(total.withCodemap)}`;
}

function recallText(without: number | undefined, withCodemap: number | undefined): string {
  return without === undefined || withCodemap === undefined
    ? NOT_RECORDED
    : `${PERCENT.format(without)} → ${PERCENT.format(withCodemap)}`;
}

/** `a → b turns (c → d calls)`, adding the calls and spills only when every run records them. */
function aggregateTurns(agent: AgentBenchSummary, runs: CompleteRuns[]): string {
  const aggregate = agent.aggregate;
  const turns = `${COUNT.format(aggregate.default_turns)} → ${COUNT.format(aggregate.codemap_turns)} turns`;
  const calls = pairTotal(runs, (run) => run.tool_calls);
  const spills = pairTotal(runs, (run) => run.spillovers);
  const details = [
    ...(calls === undefined ? [] : [`${pairText(calls, (value) => COUNT.format(value))} calls`]),
    ...(spills === undefined ? [] : [`${pairText(spills, (value) => COUNT.format(value))} spills`]),
  ];
  return details.length === 0 ? turns : `${turns} (${details.join(", ")})`;
}

export interface AgentSummaryRow {
  name: string;
  version: string;
  model: string | undefined;
  completed: string;
  note: string | undefined;
  totalTokens: string;
  totalChange: string;
  freshTokens: string;
  freshChange: string;
  turns: string;
  wallTime: string;
  speed: string;
  recall: string;
}

/** One row per agent, the largest total-token reduction first. */
export function agentSummaryRows(): AgentSummaryRow[] {
  return measuredAgents(report)
    .toSorted((a, b) => b.aggregate.total_reduction_pct - a.aggregate.total_reduction_pct)
    .map((agent) => {
      const aggregate = agent.aggregate;
      return {
        name: agent.name,
        version: agent.cli_version,
        model: agent.model,
        completed: `${COUNT.format(agent.completed_task_count)} / ${COUNT.format(report.tasks.length)}`,
        note: agent.note,
        totalTokens: `${COUNT.format(aggregate.default_total_tokens)} → ${COUNT.format(aggregate.codemap_total_tokens)}`,
        totalChange: change(aggregate.total_reduction_pct),
        freshTokens: `${COUNT.format(aggregate.default_fresh_tokens)} → ${COUNT.format(aggregate.codemap_fresh_tokens)}`,
        freshChange: change(aggregate.fresh_reduction_pct),
        turns: aggregateTurns(agent, agentRuns(agent)),
        wallTime: `${SECONDS.format(aggregate.default_duration_ms / 1000)} → ${SECONDS.format(aggregate.codemap_duration_ms / 1000)}`,
        speed: speed(
          aggregate.default_duration_ms,
          aggregate.codemap_duration_ms,
          `${agent.id} aggregate duration`,
        ),
        recall: agentRecall(agent),
      };
    });
}

export interface RunRow {
  task: string;
  mode: string;
  /** True for the codemap runs and the aggregate, which the table sets in bold. */
  strong: boolean;
  uncached: string;
  cached: string;
  output: string;
  fresh: string;
  total: string;
  totalChange: string;
  turnsCalls: string;
  wallTime: string;
  cost: string;
  recall: string;
}

export interface AgentRunTable {
  rows: RunRow[];
  note: string | undefined;
}

function runTurns(run: RunMetrics): string {
  const turns = `${COUNT.format(run.turns)} / ${optionalCount(run.tool_calls)}`;
  const details = [
    ...(run.mode === "codemap" && run.codemap_tool_calls !== undefined
      ? [`${COUNT.format(run.codemap_tool_calls)} codemap`]
      : []),
    ...(run.spillovers === undefined ? [] : [`${COUNT.format(run.spillovers)} spills`]),
  ];
  return details.length === 0 ? turns : `${turns} (${details.join(", ")})`;
}

/** Not graded against the TypeScript oracle, so its stored score measures nothing. */
const NOT_GRADED = "not graded by the oracle";

function runRecall(run: RunMetrics): string {
  const recall = oracleRecallPct(run);
  if (recall === undefined) {
    return NOT_GRADED;
  }
  return run.accuracy_detail === undefined
    ? PERCENT.format(recall)
    : `${PERCENT.format(recall)} (${run.accuracy_detail})`;
}

/** The agent's average file-path recall, when the oracle graded every run it holds. */
function agentRecall(agent: AgentBenchSummary): string {
  return gradedByOracle(agent)
    ? recallText(agent.aggregate.default_avg_recall_pct, agent.aggregate.codemap_avg_recall_pct)
    : NOT_GRADED;
}

function runRow(task: string, run: RunMetrics, totalChange: string, wallTime: string): RunRow {
  const cost = run.cost_usd ?? undefined;
  return {
    task,
    mode: run.mode === "codemap" ? "With codemap" : "Without",
    strong: run.mode === "codemap",
    uncached: optionalCount(run.fresh_input_tokens),
    cached: optionalCount(run.cached_input_tokens),
    output: optionalCount(run.output_tokens),
    fresh: COUNT.format(run.fresh_tokens),
    total: COUNT.format(run.total_tokens),
    totalChange,
    turnsCalls: runTurns(run),
    wallTime,
    cost: cost === undefined ? NOT_RECORDED : `$${cost.toFixed(4)}`,
    recall: runRecall(run),
  };
}

function notRunRow(task: string): RunRow {
  return {
    task,
    mode: "With codemap",
    strong: false,
    uncached: NOT_RUN,
    cached: NOT_RUN,
    output: NOT_RUN,
    fresh: NOT_RUN,
    total: NOT_RUN,
    totalChange: NOT_RUN,
    turnsCalls: NOT_RUN,
    wallTime: NOT_RUN,
    cost: NOT_RUN,
    recall: NOT_RUN,
  };
}

function taskRows(agent: AgentBenchSummary, task: BenchTaskSummary): RunRow[] {
  const defaultRun = benchRun(agent, task.id, "default");
  const defaultRow = runRow(
    task.label,
    defaultRun,
    "baseline",
    SECONDS.format(defaultRun.duration_ms / 1000),
  );
  const pair = taskRuns(agent, task.id);
  if (pair === undefined) {
    return [defaultRow, notRunRow(task.label)];
  }
  const reductionPct = benchComparison(agent, task.id).total_reduction_pct;
  const totalChange = reductionPct === undefined ? NOT_RECORDED : change(reductionPct);
  const wallTime = `${SECONDS.format(pair.codemap.duration_ms / 1000)} (${speed(pair.default.duration_ms, pair.codemap.duration_ms, `${agent.id} ${task.id} duration`)})`;
  return [defaultRow, runRow(task.label, pair.codemap, totalChange, wallTime)];
}

function aggregateRow(agent: AgentBenchSummary): RunRow {
  const aggregate = agent.aggregate;
  const runs = agentRuns(agent);
  return {
    task: `Aggregate (${COUNT.format(agent.completed_task_count)}/${COUNT.format(report.tasks.length)})`,
    mode: "Without → With",
    strong: true,
    uncached: pairText(
      pairTotal(runs, (run) => run.fresh_input_tokens),
      (value) => COUNT.format(value),
    ),
    cached: pairText(
      pairTotal(runs, (run) => run.cached_input_tokens),
      (value) => COUNT.format(value),
    ),
    output: pairText(
      pairTotal(runs, (run) => run.output_tokens),
      (value) => COUNT.format(value),
    ),
    fresh: `${COUNT.format(aggregate.default_fresh_tokens)} → ${COUNT.format(aggregate.codemap_fresh_tokens)}`,
    total: `${COUNT.format(aggregate.default_total_tokens)} → ${COUNT.format(aggregate.codemap_total_tokens)}`,
    totalChange: change(aggregate.total_reduction_pct),
    turnsCalls: aggregateTurns(agent, runs),
    wallTime: `${SECONDS.format(aggregate.default_duration_ms / 1000)} → ${SECONDS.format(aggregate.codemap_duration_ms / 1000)} (${speed(aggregate.default_duration_ms, aggregate.codemap_duration_ms, `${agent.id} aggregate duration`)})`,
    cost: pairText(
      pairTotal(runs, (run) => run.cost_usd ?? undefined),
      (usd) => DOLLARS.format(usd),
    ),
    recall: agentRecall(agent),
  };
}

/** Both runs of every task the report lists, then the agent's aggregate. */
export function agentRunTable(agentId: AgentId): AgentRunTable {
  const agent = benchAgent(report, agentId);
  return {
    rows: [...report.tasks.flatMap((task) => taskRows(agent, task)), aggregateRow(agent)],
    note: agent.note,
  };
}
