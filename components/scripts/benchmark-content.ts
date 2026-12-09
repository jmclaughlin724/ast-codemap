/**
 * The text `BenchmarkDeck.astro` renders: the five accuracy tasks, the headless agent cards for
 * every task and token-accounting mode, and the Criterion rows. The copy lives here; each figure
 * in it comes from the two data files.
 */

import type {
  AgentBenchSummary,
  BlastRadiusPayload,
  PackageMapPayload,
  RunMetrics,
  SymbolLookupPayload,
  TaskComparison,
  TaskId,
} from "../../scripts/report-types.ts";
import {
  benchComparison,
  benchRun,
  measuredAgents,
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
  change,
  quotient,
} from "./format.ts";
import { missedHubNames, report, widgets } from "./measurements.ts";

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

export function accuracyTasks(): AccuracyTask[] {
  const blast = widgets.blast_radius;
  const tests = widgets.covering_tests;
  const hubs = widgets.hubs;
  const coupling = widgets.coupling;
  const environment = symbolLookup(widgets, "Environment");
  const lower = symbolLookup(widgets, "lower");
  const payloads = report.payloads;

  const dependents = String(blast.dependents);
  const suites = tests.suites.length;
  const suiteCount = String(suites);
  const missedSuites = String(suites - tests.grep_true_positives);
  const hubCount = String(hubs.hubs.length);
  const missedHubs = missedHubNames().slice(0, 3).join(", ");
  const pairCount = String(coupling.pairs);

  return [
    {
      id: "impact",
      label: "01 Blast Radius",
      short: "Blast Radius",
      withoutCodemap: {
        score: `${String(blast.grep_true_positives)} / ${dependents} found`,
        pct: blast.grep_recall_pct,
        description: `Grep "Pipeline" returns ${String(blast.grep_files)} matches: ${String(blast.grep_true_positives)} real dependents, ${String(blast.grep_false_positives)} false alarms in docs/comments, and ${String(blast.grep_false_negatives)} missed indirect callers.`,
        stats: [
          { label: "False alarms", value: `${String(blast.grep_false_positives)} files` },
          { label: "Missed", value: `${String(blast.grep_false_negatives)} files` },
          {
            label: "Payload",
            value: `${TOKEN_COUNT.format(payloads.blast_radius.default_tokens_o200k)} tok`,
          },
        ],
      },
      withCodemap: {
        score: `${dependents} / ${dependents} found`,
        pct: quotient(blast.dependents, blast.dependents, "blast_radius.dependents") * 100,
        description:
          "codemap impact walks resolved AST & workspace imports (pruning unrelated index.ts barrel exports) with zero false alarms.",
        stats: [
          { label: "Direct importers", value: String(blast.direct_dependents) },
          {
            label: "Pre-edit hook",
            value: `${String(payloads.blast_radius.codemap_tokens_o200k)} tok (${COUNT.format(quotient(payloads.blast_radius.default_tokens_o200k, payloads.blast_radius.codemap_tokens_o200k, "blast_radius token ratio"))}×)`,
          },
          { label: "In-process", value: MILLISECONDS.format(blast.impact_ms) },
        ],
      },
    },
    {
      id: "tests",
      label: "02 Tests",
      short: "Covering Tests",
      withoutCodemap: {
        score: `${String(tests.grep_true_positives)} / ${suiteCount} suites`,
        pct: tests.grep_recall_pct,
        description: `Glob "*pipeline*test*" hits ${String(tests.glob_true_positives)}/${suiteCount} suites; Grep "Pipeline" finds ${String(tests.grep_true_positives)} suites and misses ${missedSuites} indirect/cross-package suites.`,
        stats: [
          { label: "Glob hits", value: `${String(tests.glob_true_positives)} / ${suiteCount}` },
          { label: "Grep hits", value: `${String(tests.grep_true_positives)} / ${suiteCount}` },
          { label: "Missed suites", value: missedSuites },
        ],
      },
      withCodemap: {
        score: `${suiteCount} / ${suiteCount} suites`,
        pct: quotient(suites, suites, "covering_tests.suites") * 100,
        description: `ast-codemap surfaces all ${suiteCount} AST-detected covering test suites automatically.`,
        stats: [
          { label: "Suites found", value: suiteCount },
          {
            label: "Hook payload",
            value: `${TOKEN_COUNT.format(payloads.blast_radius.codemap_tokens_o200k)} tok`,
          },
          { label: "Impact query", value: MILLISECONDS.format(blast.impact_ms) },
        ],
      },
    },
    {
      id: "hubs",
      label: "03 Core Hubs",
      short: "Core Hubs",
      withoutCodemap: {
        score: `${String(hubs.glob_true_positives)} / ${hubCount} hubs`,
        pct: hubs.glob_recall_pct,
        description: `Filename Glob (*index*, *Entrypoint*) returns ${String(hubs.glob_files)} files, missing core modules like ${missedHubs}.`,
        stats: [
          {
            label: "Non-hub noise",
            value: `${String(hubs.glob_files - hubs.glob_true_positives)} files`,
          },
          { label: "Missed hubs", value: String(hubs.hubs.length - hubs.glob_true_positives) },
          {
            label: "Raw package",
            value: `${TOKEN_COUNT.format(payloads.package_map.default_tokens_o200k)} tok`,
          },
        ],
      },
      withCodemap: {
        score: `${hubCount} / ${hubCount} hubs`,
        pct: quotient(hubs.hubs.length, hubs.hubs.length, "hubs.hubs") * 100,
        description: `codemap map --focus ranks the ${hubCount} most-imported modules by weighted PageRank and renders compact public outlines.`,
        stats: [
          {
            label: "Outlines",
            value: `${TOKEN_COUNT.format(payloads.package_map.codemap_tokens_o200k)} tok`,
          },
          {
            label: "Compression",
            value: `${COUNT.format(quotient(payloads.package_map.default_tokens_o200k, payloads.package_map.codemap_tokens_o200k, "package_map token ratio"))}× fewer tok`,
          },
          { label: "Latency", value: MILLISECONDS.format(hubs.map_ms) },
        ],
      },
    },
    {
      id: "symbols",
      label: "04 Symbols",
      short: "Symbol Defs",
      withoutCodemap: {
        score: `${String(environment.declarations)} in ${String(environment.grep_lines)} lines`,
        pct: environment.grep_precision_pct,
        description: `Grep "Environment" dumps ${String(environment.grep_lines)} lines (comments, imports, and callsites); "lower" dumps ${String(lower.grep_lines)} lines.`,
        stats: [
          {
            label: "Noise lines",
            value: String(environment.grep_lines - environment.declarations),
          },
          {
            label: "Payload",
            value: `${TOKEN_COUNT.format(payloads.symbol_lookup.default_tokens_o200k)} tok`,
          },
          { label: "AST defs", value: String(environment.declarations) },
        ],
      },
      withCodemap: {
        score: `${String(environment.declarations)} / ${String(environment.declarations)} exact`,
        pct:
          quotient(
            environment.declarations,
            environment.declarations,
            "symbols Environment declarations",
          ) * 100,
        description: `codemap symbols queries indexed AST declarations directly (${String(environment.declarations)} exact defs for Environment; ${String(lower.declarations)} for lower) with zero noise.`,
        stats: [
          {
            label: "Payload",
            value: `${TOKEN_COUNT.format(payloads.symbol_lookup.codemap_tokens_o200k)} tok`,
          },
          {
            label: "Compression",
            value: `${COUNT.format(quotient(payloads.symbol_lookup.default_tokens_o200k, payloads.symbol_lookup.codemap_tokens_o200k, "symbol_lookup token ratio"))}× fewer tok`,
          },
          { label: "Latency", value: MILLISECONDS.format(environment.search_ms) },
        ],
      },
    },
    {
      id: "coupling",
      label: "05 Co-Changes",
      short: "Git Co-Changes",
      withoutCodemap: {
        score: `${String(coupling.grep_pairs)} / ${pairCount} pairs`,
        pct: coupling.grep_recall_pct,
        description: `Grep across .ts source files finds ${String(coupling.grep_pairs)} of ${pairCount} coupled .sql migrations because non-code schemas share no TypeScript identifiers.`,
        stats: [
          { label: "Coupled found", value: String(coupling.grep_pairs) },
          { label: "Missed pairs", value: String(coupling.pairs - coupling.grep_pairs) },
          { label: "Commits", value: String(coupling.commits) },
        ],
      },
      withCodemap: {
        score: `${String(coupling.found_pairs)} / ${pairCount} pairs`,
        pct: coupling.recall_pct,
        description: `gix walks the commit history and flags ${String(coupling.found_pairs)} of ${pairCount} coupled .ts <-> .sql migration pairs.`,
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
        barWidth: PERCENT.format(Math.max(5, logShare)),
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
    defaultRecallPct: aggregate.default_avg_recall_pct,
    codemapRecallPct: aggregate.codemap_avg_recall_pct,
  };
}

function taskComparison(runs: CompleteRuns): Comparison {
  return {
    default: runTotals(runs.default),
    codemap: runTotals(runs.codemap),
    defaultDetail: tokenDetail([runs], "default"),
    codemapDetail: tokenDetail([runs], "codemap"),
    defaultRecallPct: runs.default.recall_pct ?? undefined,
    codemapRecallPct: runs.codemap.recall_pct ?? undefined,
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
      ? ` · ${String(comparison.defaultRecallPct)}% → ${String(comparison.codemapRecallPct)}% ground-truth recall`
      : " · exact AST graph & symbol index";
  const taskShare = `${String(agent.completed_task_count)}/${String(report.tasks.length)} tasks`;
  return {
    kind: "comparison",
    name: agent.name,
    logo,
    subtitle: [subtitle(agent, agent.model), ...(partial ? [taskShare] : [])].join(" · "),
    badge: `${change(diffPct)} tok${speed}`,
    saved: diffPct >= 0,
    defaultBarWidth: PERCENT.format(Math.max(4, quotient(defaultValue, largest, what) * 100)),
    codemapBarWidth: PERCENT.format(Math.max(4, quotient(codemapValue, largest, what) * 100)),
    defaultTokens: `${TOKEN_COUNT.format(defaultValue)} tok`,
    defaultSeconds: SECONDS.format(comparison.default.durationMs / 1000),
    codemapTokens: `${TOKEN_COUNT.format(codemapValue)} tok`,
    codemapSeconds: SECONDS.format(comparison.codemap.durationMs / 1000),
    breakdown: breakdown(comparison, speedRatio),
    footnote: partial ? agent.note : undefined,
    turns: `${String(comparison.default.turns)} → ${String(comparison.codemap.turns)} LLM turns${recall}`,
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
  const measured = labelled.map((row) => ({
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
  const multiples = measured.map((entry) => entry.tokenMultiple);
  return {
    range: `${MULTIPLE.format(Math.min(...multiples))}× to ${MULTIPLE.format(Math.max(...multiples))}×`,
    rows: measured.map(({ row, tokenMultiple, byteMultiple }) => ({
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
