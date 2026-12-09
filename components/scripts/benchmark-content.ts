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
} from "../../scripts/report-types.ts";
import {
  formatBytes,
  formatMs,
  formatMultiple,
  formatSeconds,
  formatTokenCount,
  formatTokens,
  quotient,
  roundToTenth,
} from "./format.ts";
import { measuredAgents, missedHubNames, report, symbolLookup, widgets } from "./measurements.ts";

export interface Stat {
  label: string;
  value: string;
}

export interface AccuracySide {
  score: string;
  /** Share found, in percent, rounded to one decimal. */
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

function tokenRatio(defaultTokens: number, codemapTokens: number, what: string): string {
  return String(Math.round(quotient(defaultTokens, codemapTokens, what)));
}

function sharePct(found: number, total: number, what: string): number {
  return roundToTenth(quotient(found, total, what) * 100);
}

export function accuracyTasks(): AccuracyTask[] {
  const blast = widgets.blast_radius;
  const tests = widgets.covering_tests;
  const hubs = widgets.hubs;
  const coupling = widgets.coupling;
  const environment = symbolLookup("Environment");
  const lower = symbolLookup("lower");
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
        pct: roundToTenth(blast.grep_recall_pct),
        description: `Grep "Pipeline" returns ${String(blast.grep_files)} matches: ${String(blast.grep_true_positives)} real dependents, ${String(blast.grep_false_positives)} false alarms in docs/comments, and ${String(blast.grep_false_negatives)} missed indirect callers.`,
        stats: [
          { label: "False alarms", value: `${String(blast.grep_false_positives)} files` },
          { label: "Missed", value: `${String(blast.grep_false_negatives)} files` },
          { label: "Payload", value: formatTokens(payloads.blast_radius.default_tokens_o200k) },
        ],
      },
      withCodemap: {
        score: `${dependents} / ${dependents} found`,
        pct: sharePct(blast.dependents, blast.dependents, "blast_radius.dependents"),
        description:
          "codemap impact walks resolved AST & workspace imports (pruning unrelated index.ts barrel exports) with zero false alarms.",
        stats: [
          { label: "Direct importers", value: String(blast.direct_dependents) },
          {
            label: "Pre-edit hook",
            value: `${String(payloads.blast_radius.codemap_tokens_o200k)} tok (${tokenRatio(payloads.blast_radius.default_tokens_o200k, payloads.blast_radius.codemap_tokens_o200k, "blast_radius token ratio")}×)`,
          },
          { label: "In-process", value: formatMs(blast.impact_ms, 1) },
        ],
      },
    },
    {
      id: "tests",
      label: "02 Tests",
      short: "Covering Tests",
      withoutCodemap: {
        score: `${String(tests.grep_true_positives)} / ${suiteCount} suites`,
        pct: roundToTenth(tests.grep_recall_pct),
        description: `Glob "*pipeline*test*" hits ${String(tests.glob_true_positives)}/${suiteCount} suites; Grep "Pipeline" finds ${String(tests.grep_true_positives)} suites and misses ${missedSuites} indirect/cross-package suites.`,
        stats: [
          { label: "Glob hits", value: `${String(tests.glob_true_positives)} / ${suiteCount}` },
          { label: "Grep hits", value: `${String(tests.grep_true_positives)} / ${suiteCount}` },
          { label: "Missed suites", value: missedSuites },
        ],
      },
      withCodemap: {
        score: `${suiteCount} / ${suiteCount} suites`,
        pct: sharePct(suites, suites, "covering_tests.suites"),
        description: `ast-codemap surfaces all ${suiteCount} AST-detected covering test suites automatically.`,
        stats: [
          { label: "Suites found", value: suiteCount },
          {
            label: "Hook payload",
            value: formatTokens(payloads.blast_radius.codemap_tokens_o200k),
          },
          { label: "Impact query", value: formatMs(blast.impact_ms, 1) },
        ],
      },
    },
    {
      id: "hubs",
      label: "03 Core Hubs",
      short: "Core Hubs",
      withoutCodemap: {
        score: `${String(hubs.glob_true_positives)} / ${hubCount} hubs`,
        pct: roundToTenth(hubs.glob_recall_pct),
        description: `Filename Glob (*index*, *Entrypoint*) returns ${String(hubs.glob_files)} files, missing core modules like ${missedHubs}.`,
        stats: [
          {
            label: "Non-hub noise",
            value: `${String(hubs.glob_files - hubs.glob_true_positives)} files`,
          },
          { label: "Missed hubs", value: String(hubs.hubs.length - hubs.glob_true_positives) },
          { label: "Raw package", value: formatTokens(payloads.package_map.default_tokens_o200k) },
        ],
      },
      withCodemap: {
        score: `${hubCount} / ${hubCount} hubs`,
        pct: sharePct(hubs.hubs.length, hubs.hubs.length, "hubs.hubs"),
        description: `codemap map --focus ranks the ${hubCount} most-imported modules by weighted PageRank and renders compact public outlines.`,
        stats: [
          { label: "Outlines", value: formatTokens(payloads.package_map.codemap_tokens_o200k) },
          {
            label: "Compression",
            value: `${tokenRatio(payloads.package_map.default_tokens_o200k, payloads.package_map.codemap_tokens_o200k, "package_map token ratio")}× fewer tok`,
          },
          { label: "Latency", value: formatMs(hubs.map_ms, 1) },
        ],
      },
    },
    {
      id: "symbols",
      label: "04 Symbols",
      short: "Symbol Defs",
      withoutCodemap: {
        score: `${String(environment.declarations)} in ${String(environment.grep_lines)} lines`,
        pct: roundToTenth(environment.grep_precision_pct),
        description: `Grep "Environment" dumps ${String(environment.grep_lines)} lines (comments, imports, and callsites); "lower" dumps ${String(lower.grep_lines)} lines.`,
        stats: [
          {
            label: "Noise lines",
            value: String(environment.grep_lines - environment.declarations),
          },
          { label: "Payload", value: formatTokens(payloads.symbol_lookup.default_tokens_o200k) },
          { label: "AST defs", value: String(environment.declarations) },
        ],
      },
      withCodemap: {
        score: `${String(environment.declarations)} / ${String(environment.declarations)} exact`,
        pct: sharePct(
          environment.declarations,
          environment.declarations,
          "symbols Environment declarations",
        ),
        description: `codemap symbols queries indexed AST declarations directly (${String(environment.declarations)} exact defs for Environment; ${String(lower.declarations)} for lower) with zero noise.`,
        stats: [
          { label: "Payload", value: formatTokens(payloads.symbol_lookup.codemap_tokens_o200k) },
          {
            label: "Compression",
            value: `${tokenRatio(payloads.symbol_lookup.default_tokens_o200k, payloads.symbol_lookup.codemap_tokens_o200k, "symbol_lookup token ratio")}× fewer tok`,
          },
          { label: "Latency", value: formatMs(environment.search_ms, 1) },
        ],
      },
    },
    {
      id: "coupling",
      label: "05 Co-Changes",
      short: "Git Co-Changes",
      withoutCodemap: {
        score: `${String(coupling.grep_pairs)} / ${pairCount} pairs`,
        pct: roundToTenth(coupling.grep_recall_pct),
        description: `Grep across .ts source files finds ${String(coupling.grep_pairs)} of ${pairCount} coupled .sql migrations because non-code schemas share no TypeScript identifiers.`,
        stats: [
          { label: "Coupled found", value: String(coupling.grep_pairs) },
          { label: "Missed pairs", value: String(coupling.pairs - coupling.grep_pairs) },
          { label: "Commits", value: String(coupling.commits) },
        ],
      },
      withCodemap: {
        score: `${String(coupling.found_pairs)} / ${pairCount} pairs`,
        pct: roundToTenth(coupling.recall_pct),
        description: `gix walks the commit history and flags ${String(coupling.found_pairs)} of ${pairCount} coupled .ts <-> .sql migration pairs.`,
        stats: [
          { label: "Commits walked", value: String(coupling.commits) },
          { label: "False pairs", value: String(coupling.false_pairs) },
          { label: "Query time", value: formatMs(coupling.ownership_ms, 1) },
        ],
      },
    },
  ];
}

export interface MicroRow {
  name: string;
  description: string;
  latency: string;
  /** CSS width of the bar on a log scale against the slowest benchmark. */
  barWidth: string;
  /** True when the median is under the 15 ms the deck colours as fast. */
  fast: boolean;
  /** Lower-case text the filter field matches against. */
  search: string;
}

const MICRO_DESCRIPTIONS = new Map<string, string>([
  ["codeowners/owners_of_every_tracked_file", "Owners for all tracked files"],
  ["codeowners/parse", "Compile CODEOWNERS rules"],
  ["hooks/pre_edit_repeat", "PreToolUse hook subprocess on seen file"],
  ["graph/load_and_pagerank", "AST edges + weighted PageRank"],
  ["hooks/post_edit_unchanged", "PostToolUse cycle & boundary check"],
  ["history/full_60_commits", "gix walk + rename tracking + SQLite write"],
  ["index/resync_unchanged", "Work-tree stat check"],
  ["hooks/session_start", "Full SessionStart repo briefing on React"],
  ["index/first_sync", "Cold full AST + SQLite index"],
]);
const FAST_MS = 15;

/** One row per measured Criterion benchmark, fastest first. */
export function microRows(): MicroRow[] {
  const slowestLog = Math.log10(Math.max(...widgets.micro.map((bench) => bench.median_ms)) + 1);
  return widgets.micro
    .toSorted((a, b) => a.median_ms - b.median_ms)
    .map((bench) => {
      const description = MICRO_DESCRIPTIONS.get(bench.name);
      if (description === undefined) {
        throw new Error(
          `BenchmarkDeck has no description for the Criterion benchmark "${bench.name}"; add one to MICRO_DESCRIPTIONS`,
        );
      }
      const latency = formatMs(bench.median_ms, 2);
      const logShare =
        quotient(Math.log10(bench.median_ms + 1), slowestLog, "slowest Criterion median") * 100;
      return {
        name: bench.name,
        description,
        latency,
        barWidth: `${Math.max(5, logShare).toFixed(1)}%`,
        fast: bench.median_ms < FAST_MS,
        search: `${bench.name} ${description} ${latency}`.toLowerCase(),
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

export function completeRuns(entry: TaskComparison | undefined): CompleteRuns | undefined {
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

function addDetail(sum: TokenDetail, run: RunMetrics): TokenDetail {
  return {
    freshInput: sum.freshInput + (run.fresh_input_tokens ?? 0),
    cached: sum.cached + (run.cached_input_tokens ?? 0),
    output: sum.output + (run.output_tokens ?? 0),
    toolCalls: sum.toolCalls + (run.tool_calls ?? 0),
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
  const runs = report.tasks.flatMap((task) => {
    const pair = completeRuns(agent.tasks[task.id]);
    return pair === undefined ? [] : [pair];
  });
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
        value: `${formatTokenCount(defaultDetail.freshInput)} → ${formatTokenCount(codemapDetail.freshInput)}`,
      },
      {
        label: "Cached Read",
        value: `${formatTokenCount(defaultDetail.cached)} → ${formatTokenCount(codemapDetail.cached)}`,
      },
      {
        label: "Output · Calls",
        value: `${formatTokenCount(defaultDetail.output)}→${formatTokenCount(codemapDetail.output)} · ${String(defaultDetail.toolCalls)}→${String(codemapDetail.toolCalls)}`,
      },
    ];
  }
  return [
    {
      label: "Fresh + Out",
      value: `${formatTokenCount(comparison.default.freshTokens)} → ${formatTokenCount(comparison.codemap.freshTokens)}`,
    },
    {
      label: "Cached Read",
      value: `${formatTokenCount(comparison.default.totalTokens - comparison.default.freshTokens)} → ${formatTokenCount(comparison.codemap.totalTokens - comparison.codemap.freshTokens)}`,
    },
    {
      label: "Wall Time",
      value: `${formatSeconds(comparison.default.durationMs)} → ${formatSeconds(comparison.codemap.durationMs)} (${speedRatio.toFixed(1)}×)`,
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
  const saved = diffPct >= 0;
  const change = saved ? `−${diffPct.toFixed(1)}% tok` : `+${Math.abs(diffPct).toFixed(1)}% tok`;
  const speed = speedRatio >= 1.05 ? ` · ${speedRatio.toFixed(1)}× faster` : "";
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
    badge: `${change}${speed}`,
    saved,
    defaultBarWidth: `${Math.max(4, quotient(defaultValue, largest, what) * 100).toFixed(1)}%`,
    codemapBarWidth: `${Math.max(4, quotient(codemapValue, largest, what) * 100).toFixed(1)}%`,
    defaultTokens: formatTokens(defaultValue),
    defaultSeconds: formatSeconds(comparison.default.durationMs),
    codemapTokens: formatTokens(codemapValue),
    codemapSeconds: formatSeconds(comparison.codemap.durationMs),
    breakdown: breakdown(comparison, speedRatio),
    footnote: partial ? agent.note : undefined,
    turns: `${String(comparison.default.turns)} → ${String(comparison.codemap.turns)} LLM turns${recall}`,
  };
}

function taskCard(
  agent: AgentBenchSummary,
  logo: string,
  task: HeadlessTab,
  entry: TaskComparison | undefined,
  metric: string,
): QuotaCard | ComparisonCard {
  if (entry === undefined) {
    throw new Error(
      `headless-agent-benchmarks.json: agent "${agent.id}" has no "${task.id}" record`,
    );
  }
  if (entry.quota_limited === true) {
    if (entry.default === null) {
      throw new Error(
        `headless-agent-benchmarks.json: agent "${agent.id}" has no default "${task.id}" run`,
      );
    }
    return {
      kind: "quota",
      name: agent.name,
      logo,
      subtitle: subtitle(agent, agent.cli_version),
      badge: `Quota cap (${String(agent.completed_task_count)}/${String(report.tasks.length)})`,
      defaultTokens: formatTokens(metricTokens(runTotals(entry.default), metric)),
      note: agent.note,
      completeTabs: [
        ALL_TASKS.label,
        ...report.tasks
          .filter((candidate) => completeRuns(agent.tasks[candidate.id]) !== undefined)
          .map((candidate) => candidate.label),
      ],
    };
  }
  const runs = completeRuns(entry);
  if (runs === undefined) {
    throw new Error(
      `headless-agent-benchmarks.json: agent "${agent.id}" lacks a "${task.id}" run and is not marked quota_limited`,
    );
  }
  return comparisonCard(agent, logo, taskComparison(runs), metric, false);
}

/**
 * One panel per task tab and token-accounting mode. Agents that completed every task come first;
 * within that, they keep the report's order. `logoUrl` resolves an agent's logo path for the page.
 */
export function headlessPanels(logoUrl: (logo: string) => string): HeadlessPanel[] {
  const agents = measuredAgents().toSorted(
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
      cards: agents.map((agent) =>
        taskCard(agent, logoUrl(agent.logo), task, agent.tasks[task.id], metric.id),
      ),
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
      defaultLabel: `Raw ${payloads.package_map.file_count.toLocaleString("en-US")} files`,
      codemapLabel: "codemap map",
      payload: payloads.package_map,
    },
    {
      title: "Symbol Lookup",
      defaultLabel: `${payloads.symbol_lookup.default_lines.toLocaleString("en-US")} Grep lines`,
      codemapLabel: `${payloads.symbol_lookup.codemap_decls.toLocaleString("en-US")} AST decls`,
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
    range: `${formatMultiple(Math.min(...multiples))} to ${formatMultiple(Math.max(...multiples))}`,
    rows: measured.map(({ row, tokenMultiple, byteMultiple }) => ({
      title: row.title,
      ratio: `${formatMultiple(tokenMultiple)} fewer tok · ${formatMultiple(byteMultiple)} bytes`,
      defaultLabel: row.defaultLabel,
      defaultValue: `${formatTokens(row.payload.default_tokens_o200k)} · ${formatBytes(row.payload.default_bytes)}`,
      codemapLabel: row.codemapLabel,
      codemapValue: `${formatTokens(row.payload.codemap_tokens_o200k)} · ${formatBytes(row.payload.codemap_bytes)}`,
      codemapBarWidth: `${(100 / tokenMultiple).toFixed(1)}%`,
    })),
  };
}
