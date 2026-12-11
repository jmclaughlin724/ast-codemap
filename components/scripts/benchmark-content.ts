/**
 * The text `BenchmarkDeck.astro` renders: the five accuracy tasks, the headless agent cards for
 * every task and token-accounting mode, and the Criterion rows. The copy lives here; each figure
 * in it comes from the data files, and every accuracy figure from `oracle-measurements.json`
 * except co-change, whose ground truth is the pairs the history fixture plants.
 */

import { posix } from "node:path";
import type {
  AgentBenchSummary,
  BlastRadiusPayload,
  OracleComparison,
  PackageMapPayload,
  RunMetrics,
  SymbolLookupPayload,
  TaskComparison,
  TaskId,
} from "../../scripts/report-types.ts";
import {
  benchComparison,
  benchRun,
  bestBaseline,
  gradedByOracle,
  measured,
  measuredAgents,
  oracleRecallPct,
  oracleSymbols,
  symbolLookup,
} from "../../scripts/measurement-lookups.ts";
import {
  BYTES,
  COUNT,
  MILLISECONDS,
  MULTIPLE,
  PERCENT,
  SECONDS,
  TOKEN_COUNT,
  barPercent,
  change,
  quotient,
} from "./format.ts";
import { oracle, report, widgets } from "./measurements.ts";

export interface Stat {
  label: string;
  value: string;
}

export interface AccuracySide {
  score: string;
  /** Share found, in percent. */
  pct: number;
  description: string;
  stats: Stat[];
}

export interface AccuracyTask {
  id: string;
  label: string;
  short: string;
  withoutCodemap: AccuracySide;
  withCodemap: AccuracySide;
}

/**
 * One side of an accuracy task: a candidate's answer set graded against the oracle set of
 * `oracle-measurements.json`.
 */
function gradedSide(
  comparison: OracleComparison,
  unit: string,
  description: string,
  extra: Stat,
): AccuracySide {
  return {
    score: `${COUNT.format(comparison.true_positives)} / ${COUNT.format(comparison.oracle_count)} ${unit}`,
    pct: measured(comparison.recall, `${comparison.candidate} recall`) * 100,
    description,
    stats: [
      { label: "False hits", value: COUNT.format(comparison.false_positives) },
      { label: "Missed", value: COUNT.format(comparison.false_negatives) },
      extra,
    ],
  };
}

export function accuracyTasks(): AccuracyTask[] {
  const dependents = oracle.transitive_dependents;
  const dependentsBaseline = bestBaseline(dependents.baselines, "transitive dependents");
  const tests = oracle.covering_tests;
  const testsBaseline = bestBaseline(tests.baselines, "covering tests");
  const hubs = oracle.hubs;
  const hubsBaseline = bestBaseline(hubs.baselines, "hubs");
  const environment = oracleSymbols(oracle, "Environment");
  const environmentBaseline = bestBaseline(environment.declarations.baselines, "Environment");
  const coupling = widgets.coupling;
  const payloads = report.payloads;
  const tsc = `TypeScript ${oracle.typescript_version}`;
  const pairCount = String(coupling.pairs);

  return [
    {
      id: "impact",
      label: "01 Blast Radius",
      short: "Blast Radius",
      withoutCodemap: gradedSide(
        dependentsBaseline,
        "found",
        `${dependentsBaseline.candidate} returns ${COUNT.format(dependentsBaseline.candidate_count)} files: ${COUNT.format(dependentsBaseline.true_positives)} of the ${COUNT.format(dependentsBaseline.oracle_count)} files the ${tsc} import graph makes depend on Pipeline.ts, and ${COUNT.format(dependentsBaseline.false_positives)} that do not.`,
        {
          label: "Payload",
          value: `${TOKEN_COUNT.format(payloads.blast_radius.default_tokens_o200k)} tok`,
        },
      ),
      withCodemap: gradedSide(
        dependents.codemap,
        "found",
        `${dependents.codemap.candidate} returns ${COUNT.format(dependents.codemap.true_positives)} of the ${COUNT.format(dependents.codemap.oracle_count)} dependents the ${tsc} import graph holds, with ${COUNT.format(dependents.codemap.false_positives)} false hits.`,
        {
          label: "Pre-edit hook",
          value: `${String(payloads.blast_radius.codemap_tokens_o200k)} tok (${COUNT.format(quotient(payloads.blast_radius.default_tokens_o200k, payloads.blast_radius.codemap_tokens_o200k, "blast_radius token ratio"))}×)`,
        },
      ),
    },
    {
      id: "tests",
      label: "02 Tests",
      short: "Covering Tests",
      withoutCodemap: gradedSide(
        testsBaseline,
        "suites",
        `${testsBaseline.candidate} finds ${COUNT.format(testsBaseline.true_positives)} of the ${COUNT.format(testsBaseline.oracle_count)} test files that each package's own jest --listTests lists among the dependents.`,
        { label: "Matched files", value: COUNT.format(testsBaseline.candidate_count) },
      ),
      withCodemap: gradedSide(
        tests.codemap,
        "suites",
        `codemap lists ${COUNT.format(tests.codemap.true_positives)} of the ${COUNT.format(tests.codemap.oracle_count)} test files Jest lists among the dependents, with ${COUNT.format(tests.codemap.false_positives)} false hits.`,
        { label: "Impact query", value: MILLISECONDS.format(widgets.blast_radius.impact_ms) },
      ),
    },
    {
      id: "hubs",
      label: "03 Core Hubs",
      short: "Core Hubs",
      withoutCodemap: gradedSide(
        hubsBaseline,
        "hubs",
        `${hubsBaseline.candidate} returns ${COUNT.format(hubsBaseline.candidate_count)} files and misses ${hubsBaseline.false_negative_items
          .slice(0, 3)
          .map((path) => posix.basename(path))
          .join(
            ", ",
          )} among the ${COUNT.format(hubs.limit)} files with the most direct importers in the ${tsc} graph.`,
        {
          label: "Raw package",
          value: `${TOKEN_COUNT.format(payloads.package_map.default_tokens_o200k)} tok`,
        },
      ),
      withCodemap: gradedSide(
        hubs.codemap,
        "hubs",
        `codemap map ranks by PageRank; ${COUNT.format(hubs.codemap.true_positives)} of its top ${COUNT.format(hubs.limit)} are also among the ${COUNT.format(hubs.limit)} files with the most direct importers in the ${tsc} graph.`,
        { label: "Latency", value: MILLISECONDS.format(widgets.hubs.map_ms) },
      ),
    },
    {
      id: "symbols",
      label: "04 Symbols",
      short: "Symbol Defs",
      withoutCodemap: gradedSide(
        environmentBaseline,
        "defs",
        `${environmentBaseline.candidate} prints ${COUNT.format(environment.grep_lines)} lines; ${COUNT.format(environmentBaseline.true_positives)} of them are among the ${COUNT.format(environmentBaseline.oracle_count)} JS/TS declarations the ${tsc} AST holds.`,
        {
          label: "Payload",
          value: `${TOKEN_COUNT.format(payloads.symbol_lookup.default_tokens_o200k)} tok`,
        },
      ),
      withCodemap: gradedSide(
        environment.declarations.codemap,
        "defs",
        `codemap symbols returns ${COUNT.format(environment.declarations.codemap.true_positives)} of the ${COUNT.format(environment.declarations.codemap.oracle_count)} JS/TS declarations the ${tsc} AST holds, with ${COUNT.format(environment.declarations.codemap.false_positives)} false hits.`,
        {
          label: "Latency",
          value: MILLISECONDS.format(symbolLookup(widgets, "Environment").search_ms),
        },
      ),
    },
    {
      id: "coupling",
      label: "05 Co-Changes",
      short: "Git Co-Changes",
      withoutCodemap: {
        score: `${COUNT.format(coupling.git_log_pairs)} / ${pairCount} planted fixture pairs`,
        pct: coupling.git_log_recall_pct,
        description: `No oracle measures co-change; the ground truth is the ${pairCount} .ts and .sql pairs the ${COUNT.format(coupling.commits)}-commit fixture plants. git log --name-only --full-diff, run once per .ts file, lists ${COUNT.format(coupling.git_log_pairs)} of them. False pairs: ${COUNT.format(coupling.git_log_false_pairs)}.`,
        stats: [
          { label: "Coupled found", value: COUNT.format(coupling.git_log_pairs) },
          { label: "False pairs", value: COUNT.format(coupling.git_log_false_pairs) },
          { label: "git log calls", value: COUNT.format(coupling.git_log_calls) },
        ],
      },
      withCodemap: {
        score: `${String(coupling.found_pairs)} / ${pairCount} planted fixture pairs`,
        pct: coupling.recall_pct,
        description: `codemap owners finds ${String(coupling.found_pairs)} of the ${pairCount} pairs the fixture plants, with ${String(coupling.false_pairs)} false pairs.`,
        stats: [
          { label: "Commits walked", value: String(coupling.commits) },
          { label: "False pairs", value: String(coupling.false_pairs) },
          { label: "Query time", value: MILLISECONDS.format(coupling.ownership_ms) },
        ],
      },
    },
  ];
}

export interface MicroRow {
  /** Criterion id, `<group>/<benchmark>`. */
  name: string;
  latency: string;
  /** CSS width of the bar on a log scale against the slowest benchmark. */
  barWidth: string;
  /** True when the median is under the 15 ms the deck colours as fast. */
  fast: boolean;
  /** Lower-case text the filter field matches against. */
  search: string;
}

const FAST_MS = 15;

/** One row per measured Criterion benchmark, fastest first. */
export function microRows(): MicroRow[] {
  const slowestLog = Math.log10(Math.max(...widgets.micro.map((bench) => bench.median_ms)) + 1);
  const median = new Intl.NumberFormat("en-US", {
    style: "unit",
    unit: "millisecond",
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  });
  return widgets.micro
    .toSorted((a, b) => a.median_ms - b.median_ms)
    .map((bench) => {
      const latency = median.format(bench.median_ms);
      const logShare =
        quotient(Math.log10(bench.median_ms + 1), slowestLog, "slowest Criterion median") * 100;
      return {
        name: bench.name,
        latency,
        barWidth: PERCENT.format(barPercent(logShare, 5)),
        fast: bench.median_ms < FAST_MS,
        search: `${bench.name} ${latency}`.toLowerCase(),
      };
    });
}

export interface HeadlessTab {
  id: string;
  label: string;
}

const ALL_TASKS: HeadlessTab = { id: "all", label: "All Measured" };

/** The all-tasks aggregate, then one tab per task the report lists. */
export function headlessTaskTabs(): HeadlessTab[] {
  return [ALL_TASKS, ...report.tasks.map((task) => ({ id: task.id, label: task.label }))];
}

export const HEADLESS_METRIC_TABS: HeadlessTab[] = [
  { id: "total", label: "Total Session" },
  { id: "fresh", label: "Fresh + Output" },
];

interface AgentCardHeader {
  name: string;
  logo: string;
  subtitle: string;
}

/** An agent whose codemap run of the selected task hit its account quota. */
export interface QuotaCard extends AgentCardHeader {
  kind: "quota";
  badge: string;
  defaultTokens: string;
  note: string | undefined;
  /** Labels of the tabs that hold a complete comparison for this agent. */
  completeTabs: string[];
}

export interface ComparisonCard extends AgentCardHeader {
  kind: "comparison";
  badge: string;
  /** True when the codemap run used no more tokens than the default run. */
  saved: boolean;
  defaultBarWidth: string;
  codemapBarWidth: string;
  defaultTokens: string;
  defaultSeconds: string;
  codemapTokens: string;
  codemapSeconds: string;
  breakdown: Stat[];
  /** The agent's note, shown in place of the turns line when it completed only some tasks. */
  footnote: string | undefined;
  turns: string;
}

export interface HeadlessPanel {
  task: string;
  metric: string;
  cards: (QuotaCard | ComparisonCard)[];
}

interface ModeTotals {
  totalTokens: number;
  freshTokens: number;
  durationMs: number;
  turns: number;
}

interface TokenDetail {
  freshInput: number;
  cached: number;
  output: number;
  toolCalls: number;
}

export interface CompleteRuns {
  default: RunMetrics;
  codemap: RunMetrics;
}

interface Comparison {
  default: ModeTotals;
  codemap: ModeTotals;
  /** Present when the runs report input, cache and output tokens separately. */
  defaultDetail: TokenDetail | undefined;
  codemapDetail: TokenDetail | undefined;
  defaultRecallPct: number | undefined;
  codemapRecallPct: number | undefined;
}

function completeRuns(entry: TaskComparison | undefined): CompleteRuns | undefined {
  if (
    entry === undefined ||
    entry.quota_limited === true ||
    entry.default === null ||
    entry.codemap === null
  ) {
    return undefined;
  }
  return { default: entry.default, codemap: entry.codemap };
}

/** The tasks an agent ran in both modes, in the report's task order. */
export function agentRuns(agent: AgentBenchSummary): CompleteRuns[] {
  return report.tasks.flatMap((task) => {
    const pair = completeRuns(agent.tasks[task.id]);
    return pair === undefined ? [] : [pair];
  });
}

/**
 * Both runs of one task, or `undefined` when the agent's codemap run hit its account quota. A task
 * that is not quota-limited must hold both runs.
 */
export function taskRuns(agent: AgentBenchSummary, task: TaskId): CompleteRuns | undefined {
  const entry = benchComparison(agent, task);
  if (entry.quota_limited === true) {
    return undefined;
  }
  const runs = completeRuns(entry);
  if (runs === undefined) {
    throw new Error(
      `headless-agent-benchmarks.json: agent "${agent.id}" lacks a "${task}" run and is not marked quota_limited`,
    );
  }
  return runs;
}

function addDetail(sum: TokenDetail, run: RunMetrics): TokenDetail {
  if (
    run.fresh_input_tokens === undefined ||
    run.cached_input_tokens === undefined ||
    run.output_tokens === undefined ||
    run.tool_calls === undefined
  ) {
    throw new Error(`${run.agent} / ${run.task} / ${run.mode} records no token breakdown`);
  }
  return {
    freshInput: sum.freshInput + run.fresh_input_tokens,
    cached: sum.cached + run.cached_input_tokens,
    output: sum.output + run.output_tokens,
    toolCalls: sum.toolCalls + run.tool_calls,
  };
}

const NO_DETAIL: TokenDetail = { freshInput: 0, cached: 0, output: 0, toolCalls: 0 };

/** Per-kind token sums over the runs whose default run reports them; `undefined` when none does. */
function tokenDetail(runs: CompleteRuns[], mode: "default" | "codemap"): TokenDetail | undefined {
  const detailed = runs.filter((pair) => pair.default.fresh_input_tokens !== undefined);
  if (detailed.length === 0) {
    return undefined;
  }
  return detailed.reduce((sum, pair) => addDetail(sum, pair[mode]), NO_DETAIL);
}

function runTotals(run: RunMetrics): ModeTotals {
  return {
    totalTokens: run.total_tokens,
    freshTokens: run.fresh_tokens,
    durationMs: run.duration_ms,
    turns: run.turns,
  };
}

function aggregateComparison(agent: AgentBenchSummary): Comparison {
  const aggregate = agent.aggregate;
  const runs = agentRuns(agent);
  return {
    default: {
      totalTokens: aggregate.default_total_tokens,
      freshTokens: aggregate.default_fresh_tokens,
      durationMs: aggregate.default_duration_ms,
      turns: aggregate.default_turns,
    },
    codemap: {
      totalTokens: aggregate.codemap_total_tokens,
      freshTokens: aggregate.codemap_fresh_tokens,
      durationMs: aggregate.codemap_duration_ms,
      turns: aggregate.codemap_turns,
    },
    defaultDetail: tokenDetail(runs, "default"),
    codemapDetail: tokenDetail(runs, "codemap"),
    defaultRecallPct: gradedByOracle(agent) ? aggregate.default_avg_recall_pct : undefined,
    codemapRecallPct: gradedByOracle(agent) ? aggregate.codemap_avg_recall_pct : undefined,
  };
}

function taskComparison(runs: CompleteRuns): Comparison {
  return {
    default: runTotals(runs.default),
    codemap: runTotals(runs.codemap),
    defaultDetail: tokenDetail([runs], "default"),
    codemapDetail: tokenDetail([runs], "codemap"),
    defaultRecallPct: oracleRecallPct(runs.default),
    codemapRecallPct: oracleRecallPct(runs.codemap),
  };
}

function metricTokens(totals: ModeTotals, metric: string): number {
  return metric === "fresh" ? totals.freshTokens : totals.totalTokens;
}

function breakdown(comparison: Comparison, speedRatio: number): Stat[] {
  const { defaultDetail, codemapDetail } = comparison;
  if (defaultDetail !== undefined && codemapDetail !== undefined) {
    return [
      {
        label: "Uncached In",
        value: `${TOKEN_COUNT.format(defaultDetail.freshInput)} → ${TOKEN_COUNT.format(codemapDetail.freshInput)}`,
      },
      {
        label: "Cached Read",
        value: `${TOKEN_COUNT.format(defaultDetail.cached)} → ${TOKEN_COUNT.format(codemapDetail.cached)}`,
      },
      {
        label: "Output · Calls",
        value: `${TOKEN_COUNT.format(defaultDetail.output)}→${TOKEN_COUNT.format(codemapDetail.output)} · ${String(defaultDetail.toolCalls)}→${String(codemapDetail.toolCalls)}`,
      },
    ];
  }
  return [
    {
      label: "Fresh + Out",
      value: `${TOKEN_COUNT.format(comparison.default.freshTokens)} → ${TOKEN_COUNT.format(comparison.codemap.freshTokens)}`,
    },
    {
      label: "Cached Read",
      value: `${TOKEN_COUNT.format(comparison.default.totalTokens - comparison.default.freshTokens)} → ${TOKEN_COUNT.format(comparison.codemap.totalTokens - comparison.codemap.freshTokens)}`,
    },
    {
      label: "Wall Time",
      value: `${SECONDS.format(comparison.default.durationMs / 1000)} → ${SECONDS.format(comparison.codemap.durationMs / 1000)} (${MULTIPLE.format(speedRatio)}×)`,
    },
  ];
}

function subtitle(agent: AgentBenchSummary, detail: string | undefined): string {
  return [agent.cli, detail].filter((part) => part !== undefined).join(" · ");
}

/** `partial` marks the all-tasks card of an agent that completed only some tasks. */
function comparisonCard(
  agent: AgentBenchSummary,
  logo: string,
  comparison: Comparison,
  metric: string,
  partial: boolean,
): ComparisonCard {
  const what = `${agent.id} ${metric} tokens`;
  const defaultValue = metricTokens(comparison.default, metric);
  const codemapValue = metricTokens(comparison.codemap, metric);
  const diffPct = quotient(defaultValue - codemapValue, defaultValue, what) * 100;
  const speedRatio = quotient(
    comparison.default.durationMs,
    comparison.codemap.durationMs,
    `${agent.id} codemap duration`,
  );
  const largest = Math.max(defaultValue, codemapValue);
  const speed = speedRatio >= 1.05 ? ` · ${MULTIPLE.format(speedRatio)}× faster` : "";
  const recall =
    comparison.defaultRecallPct !== undefined && comparison.codemapRecallPct !== undefined
      ? ` · ${String(comparison.defaultRecallPct)}% → ${String(comparison.codemapRecallPct)}% file-path recall vs the TypeScript oracle`
      : "";
  const taskShare = `${String(agent.completed_task_count)}/${String(report.tasks.length)} tasks`;
  return {
    kind: "comparison",
    name: agent.name,
    logo,
    subtitle: [subtitle(agent, agent.model), ...(partial ? [taskShare] : [])].join(" · "),
    badge: `${change(diffPct)} tok${speed}`,
    saved: diffPct >= 0,
    defaultBarWidth: PERCENT.format(barPercent(quotient(defaultValue, largest, what) * 100, 4)),
    codemapBarWidth: PERCENT.format(barPercent(quotient(codemapValue, largest, what) * 100, 4)),
    defaultTokens: `${TOKEN_COUNT.format(defaultValue)} tok`,
    defaultSeconds: SECONDS.format(comparison.default.durationMs / 1000),
    codemapTokens: `${TOKEN_COUNT.format(codemapValue)} tok`,
    codemapSeconds: SECONDS.format(comparison.codemap.durationMs / 1000),
    breakdown: breakdown(comparison, speedRatio),
    footnote: partial ? agent.note : undefined,
    turns: `${String(comparison.default.turns)} → ${String(comparison.codemap.turns)} ${agent.turns_unit ?? "turns"}${recall}`,
  };
}

function taskCard(
  agent: AgentBenchSummary,
  logo: string,
  task: TaskId,
  metric: string,
): QuotaCard | ComparisonCard {
  const runs = taskRuns(agent, task);
  if (runs === undefined) {
    return {
      kind: "quota",
      name: agent.name,
      logo,
      subtitle: subtitle(agent, agent.cli_version),
      badge: `Quota cap (${String(agent.completed_task_count)}/${String(report.tasks.length)})`,
      defaultTokens: `${TOKEN_COUNT.format(metricTokens(runTotals(benchRun(agent, task, "default")), metric))} tok`,
      note: agent.note,
      completeTabs: [
        ALL_TASKS.label,
        ...report.tasks
          .filter((candidate) => completeRuns(agent.tasks[candidate.id]) !== undefined)
          .map((candidate) => candidate.label),
      ],
    };
  }
  return comparisonCard(agent, logo, taskComparison(runs), metric, false);
}

/**
 * One panel per task tab and token-accounting mode. Agents that completed every task come first;
 * within that, they keep the report's order. `logoUrl` resolves an agent's logo path for the page.
 */
export function headlessPanels(logoUrl: (logo: string) => string): HeadlessPanel[] {
  const agents = measuredAgents(report).toSorted(
    (a, b) => b.completed_task_count - a.completed_task_count,
  );
  const allTasks = HEADLESS_METRIC_TABS.map((metric) => ({
    task: ALL_TASKS.id,
    metric: metric.id,
    cards: agents.map((agent) =>
      comparisonCard(
        agent,
        logoUrl(agent.logo),
        aggregateComparison(agent),
        metric.id,
        agent.completed_task_count < report.tasks.length,
      ),
    ),
  }));
  const perTask = report.tasks.flatMap((task) =>
    HEADLESS_METRIC_TABS.map((metric) => ({
      task: task.id,
      metric: metric.id,
      cards: agents.map((agent) => taskCard(agent, logoUrl(agent.logo), task.id, metric.id)),
    })),
  );
  return [...allTasks, ...perTask];
}

export interface PayloadRow {
  title: string;
  ratio: string;
  defaultLabel: string;
  defaultValue: string;
  codemapLabel: string;
  codemapValue: string;
  /** CSS width of the codemap bar: its tokens as a share of the default payload's. */
  codemapBarWidth: string;
}

export interface PayloadFootprint {
  /** Smallest and largest token ratio across the three payloads. */
  range: string;
  rows: PayloadRow[];
}

interface PayloadLabels {
  title: string;
  defaultLabel: string;
  codemapLabel: string;
  payload: BlastRadiusPayload | PackageMapPayload | SymbolLookupPayload;
}

/** What each default search and each codemap call puts in the context window, in tokens and bytes. */
export function payloadFootprint(): PayloadFootprint {
  const payloads = report.payloads;
  const labelled: PayloadLabels[] = [
    {
      title: "Blast Radius",
      defaultLabel: "Grep direct",
      codemapLabel: "PreToolUse hook",
      payload: payloads.blast_radius,
    },
    {
      title: "Package Map",
      defaultLabel: `Raw ${COUNT.format(payloads.package_map.file_count)} files`,
      codemapLabel: "codemap map",
      payload: payloads.package_map,
    },
    {
      title: "Symbol Lookup",
      defaultLabel: `${COUNT.format(payloads.symbol_lookup.default_lines)} Grep lines`,
      codemapLabel: `${COUNT.format(payloads.symbol_lookup.codemap_decls)} AST decls`,
      payload: payloads.symbol_lookup,
    },
  ];
  const ratios = labelled.map((row) => ({
    row,
    tokenMultiple: quotient(
      row.payload.default_tokens_o200k,
      row.payload.codemap_tokens_o200k,
      `${row.title} token ratio`,
    ),
    byteMultiple: quotient(
      row.payload.default_bytes,
      row.payload.codemap_bytes,
      `${row.title} byte ratio`,
    ),
  }));
  const multiples = ratios.map((entry) => entry.tokenMultiple);
  return {
    range: `${MULTIPLE.format(Math.min(...multiples))}× to ${MULTIPLE.format(Math.max(...multiples))}×`,
    rows: ratios.map(({ row, tokenMultiple, byteMultiple }) => ({
      title: row.title,
      ratio: `${MULTIPLE.format(tokenMultiple)}× fewer tok · ${MULTIPLE.format(byteMultiple)}× bytes`,
      defaultLabel: row.defaultLabel,
      defaultValue: `${TOKEN_COUNT.format(row.payload.default_tokens_o200k)} tok · ${BYTES.format(row.payload.default_bytes)}`,
      codemapLabel: row.codemapLabel,
      codemapValue: `${TOKEN_COUNT.format(row.payload.codemap_tokens_o200k)} tok · ${BYTES.format(row.payload.codemap_bytes)}`,
      codemapBarWidth: PERCENT.format(100 / tokenMultiple),
    })),
  };
}
