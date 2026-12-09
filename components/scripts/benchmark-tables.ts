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
import { measuredAgents } from "../../scripts/measurement-lookups.ts";
import { completeRuns, type CompleteRuns } from "./benchmark-content.ts";
import { quotient } from "./format.ts";
import { report } from "./measurements.ts";

export const NOT_RECORDED = "not recorded";
const NOT_RUN = "not run";

export function count(value: number): string {
  return value.toLocaleString("en-US");
}

export function percent(value: number): string {
  return `${value.toFixed(1)}%`;
}

/** A wall time in seconds to one decimal: `860.3 s`. */
function seconds(ms: number): string {
  return `${(ms / 1000).toFixed(1)} s`;
}

/** `found / total` in percent. */
export function share(found: number, total: number, what: string): string {
  return percent(quotient(found, total, what) * 100);
}

/** A stored reduction in percent as the change it describes: `53.3` reads `−53.3%`. */
function change(reductionPct: number): string {
  return reductionPct < 0 ? `+${percent(-reductionPct)}` : `−${percent(reductionPct)}`;
}

/** `numerator / denominator` to one decimal: `11.8×`. */
export function multiple(numerator: number, denominator: number, what: string): string {
  return `${quotient(numerator, denominator, what).toFixed(1)}×`;
}

/** How many times faster the codemap run finished than the default run. */
function speed(defaultMs: number, codemapMs: number, what: string): string {
  return defaultMs >= codemapMs
    ? `${multiple(defaultMs, codemapMs, what)} faster`
    : `${multiple(codemapMs, defaultMs, what)} slower`;
}

function optionalCount(value: number | undefined): string {
  return value === undefined ? NOT_RECORDED : count(value);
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
    : `${percent(without)} → ${percent(withCodemap)}`;
}

/** The tasks an agent ran in both modes, in the report's task order. */
function agentRuns(agent: AgentBenchSummary): CompleteRuns[] {
  return report.tasks.flatMap((task) => {
    const pair = completeRuns(agent.tasks[task.id]);
    return pair === undefined ? [] : [pair];
  });
}

/** `a → b turns (c → d calls)`, adding the calls and spills only when every run records them. */
function aggregateTurns(agent: AgentBenchSummary, runs: CompleteRuns[]): string {
  const aggregate = agent.aggregate;
  const turns = `${count(aggregate.default_turns)} → ${count(aggregate.codemap_turns)} turns`;
  const calls = pairTotal(runs, (run) => run.tool_calls);
  const spills = pairTotal(runs, (run) => run.spillovers);
  const details = [
    ...(calls === undefined ? [] : [`${pairText(calls, count)} calls`]),
    ...(spills === undefined ? [] : [`${pairText(spills, count)} spills`]),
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
        completed: `${count(agent.completed_task_count)} / ${count(report.tasks.length)}`,
        note: agent.note,
        totalTokens: `${count(aggregate.default_total_tokens)} → ${count(aggregate.codemap_total_tokens)}`,
        totalChange: change(aggregate.total_reduction_pct),
        freshTokens: `${count(aggregate.default_fresh_tokens)} → ${count(aggregate.codemap_fresh_tokens)}`,
        freshChange: change(aggregate.fresh_reduction_pct),
        turns: aggregateTurns(agent, agentRuns(agent)),
        wallTime: `${seconds(aggregate.default_duration_ms)} → ${seconds(aggregate.codemap_duration_ms)}`,
        speed: speed(
          aggregate.default_duration_ms,
          aggregate.codemap_duration_ms,
          `${agent.id} aggregate duration`,
        ),
        recall: recallText(aggregate.default_avg_recall_pct, aggregate.codemap_avg_recall_pct),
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
  const turns = `${count(run.turns)} / ${optionalCount(run.tool_calls)}`;
  const details = [
    ...(run.mode === "codemap" && run.codemap_tool_calls !== undefined
      ? [`${count(run.codemap_tool_calls)} codemap`]
      : []),
    ...(run.spillovers === undefined ? [] : [`${count(run.spillovers)} spills`]),
  ];
  return details.length === 0 ? turns : `${turns} (${details.join(", ")})`;
}

function runRecall(run: RunMetrics): string {
  const recall = run.recall_pct ?? undefined;
  if (recall === undefined) {
    return NOT_RECORDED;
  }
  return run.accuracy_detail === undefined
    ? percent(recall)
    : `${percent(recall)} (${run.accuracy_detail})`;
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
    fresh: count(run.fresh_tokens),
    total: count(run.total_tokens),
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
  const entry = agent.tasks[task.id];
  if (entry === undefined) {
    throw new Error(
      `headless-agent-benchmarks.json: agent "${agent.id}" has no "${task.id}" record`,
    );
  }
  if (entry.default === null) {
    throw new Error(
      `headless-agent-benchmarks.json: agent "${agent.id}" has no default "${task.id}" run`,
    );
  }
  const defaultRow = runRow(
    task.label,
    entry.default,
    "baseline",
    seconds(entry.default.duration_ms),
  );
  const pair = completeRuns(entry);
  if (pair === undefined) {
    if (entry.quota_limited !== true) {
      throw new Error(
        `headless-agent-benchmarks.json: agent "${agent.id}" lacks a "${task.id}" run and is not marked quota_limited`,
      );
    }
    return [defaultRow, notRunRow(task.label)];
  }
  const totalChange =
    entry.total_reduction_pct === undefined ? NOT_RECORDED : change(entry.total_reduction_pct);
  const wallTime = `${seconds(pair.codemap.duration_ms)} (${speed(pair.default.duration_ms, pair.codemap.duration_ms, `${agent.id} ${task.id} duration`)})`;
  return [defaultRow, runRow(task.label, pair.codemap, totalChange, wallTime)];
}

function aggregateRow(agent: AgentBenchSummary): RunRow {
  const aggregate = agent.aggregate;
  const runs = agentRuns(agent);
  return {
    task: `Aggregate (${count(agent.completed_task_count)}/${count(report.tasks.length)})`,
    mode: "Without → With",
    strong: true,
    uncached: pairText(
      pairTotal(runs, (run) => run.fresh_input_tokens),
      count,
    ),
    cached: pairText(
      pairTotal(runs, (run) => run.cached_input_tokens),
      count,
    ),
    output: pairText(
      pairTotal(runs, (run) => run.output_tokens),
      count,
    ),
    fresh: `${count(aggregate.default_fresh_tokens)} → ${count(aggregate.codemap_fresh_tokens)}`,
    total: `${count(aggregate.default_total_tokens)} → ${count(aggregate.codemap_total_tokens)}`,
    totalChange: change(aggregate.total_reduction_pct),
    turnsCalls: aggregateTurns(agent, runs),
    wallTime: `${seconds(aggregate.default_duration_ms)} → ${seconds(aggregate.codemap_duration_ms)} (${speed(aggregate.default_duration_ms, aggregate.codemap_duration_ms, `${agent.id} aggregate duration`)})`,
    cost: pairText(
      pairTotal(runs, (run) => run.cost_usd ?? undefined),
      (usd) => `$${usd.toFixed(2)}`,
    ),
    recall: recallText(aggregate.default_avg_recall_pct, aggregate.codemap_avg_recall_pct),
  };
}

/** Both runs of every task the report lists, then the agent's aggregate. */
export function agentRunTable(agentId: AgentId): AgentRunTable {
  const agent = report.agents[agentId];
  if (agent === undefined) {
    throw new Error(`headless-agent-benchmarks.json has no "${agentId}" agent`);
  }
  return {
    rows: [...report.tasks.flatMap((task) => taskRows(agent, task)), aggregateRow(agent)],
    note: agent.note,
  };
}
