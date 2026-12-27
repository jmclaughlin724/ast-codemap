import { posix } from "node:path";
import type {
  AgentBenchSummary,
  BlastRadiusPayload,
  PackageMapPayload,
  RunMetrics,
  SymbolLookupPayload,
  TaskId,
} from "../../schemas/reports/headless-agent-benchmarks.schema.ts";
import type { OracleComparison } from "../../schemas/reports/oracle-measurements.schema.ts";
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
} from "../shared/format.ts";
import {
  dependentsBaseline,
  hubsBaseline,
  measuredAgents,
  oracle,
  recallOf,
  report,
  symbolMeasurements,
  testsBaseline,
  widgets,
} from "../shared/measurements.ts";

export interface Stat {
  label: string;
  value: string;
}

export interface AccuracySide {
  score: string;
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

function gradedSide(
  comparison: OracleComparison,
  unit: string,
  description: string,
  extra: Stat,
): AccuracySide {
  return {
    score: `${COUNT.format(comparison.true_positives)} / ${COUNT.format(comparison.oracle_count)} ${unit}`,
    pct: recallOf(comparison) * 100,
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
  const tests = oracle.covering_tests;
  const hubs = oracle.hubs;
  const targetName = posix.basename(oracle.target);
  const [primarySymbol] = symbolMeasurements;
  if (primarySymbol === undefined) {
    throw new Error("visual-widgets.json records no symbol query");
  }
  const primarySymbolBaseline = primarySymbol.baseline;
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
        `${dependentsBaseline.candidate} returns ${COUNT.format(dependentsBaseline.candidate_count)} files: ${COUNT.format(dependentsBaseline.true_positives)} of the ${COUNT.format(dependentsBaseline.oracle_count)} files the ${tsc} import graph makes depend on ${targetName}, and ${COUNT.format(dependentsBaseline.false_positives)} that do not.`,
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
        primarySymbolBaseline,
        "defs",
        `${primarySymbolBaseline.candidate} prints ${COUNT.format(primarySymbol.grep_lines)} lines; ${COUNT.format(primarySymbolBaseline.true_positives)} of them are among the ${COUNT.format(primarySymbolBaseline.oracle_count)} JS/TS declarations the ${tsc} AST holds.`,
        {
          label: "Payload",
          value: `${TOKEN_COUNT.format(payloads.symbol_lookup.default_tokens_o200k)} tok`,
        },
      ),
      withCodemap: gradedSide(
        primarySymbol.declarations.codemap,
        "defs",
        `codemap symbols returns ${COUNT.format(primarySymbol.declarations.codemap.true_positives)} of the ${COUNT.format(primarySymbol.declarations.codemap.oracle_count)} JS/TS declarations the ${tsc} AST holds, with ${COUNT.format(primarySymbol.declarations.codemap.false_positives)} false hits.`,
        {
          label: "Latency",
          value: MILLISECONDS.format(primarySymbol.search_ms),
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
  name: string;
  latency: string;
  barWidth: string;
  fast: boolean;
  search: string;
}

const FAST_MS = 15;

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

export interface QuotaCard extends AgentCardHeader {
  kind: "quota";
  badge: string;
  defaultTokens: string;
  note: string | undefined;
  completeTabs: string[];
}

export interface ComparisonCard extends AgentCardHeader {
  kind: "comparison";
  badge: string;
  saved: boolean;
  defaultBarWidth: string;
  codemapBarWidth: string;
  defaultTokens: string;
  defaultSeconds: string;
  codemapTokens: string;
  codemapSeconds: string;
  breakdown: Stat[];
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
}

export interface CompleteRuns {
  default: RunMetrics;
  codemap: RunMetrics;
}

export function callSummary(runs: CompleteRuns[]): string {
  const counts = (mode: "default" | "codemap") =>
    runs.flatMap((pair) => {
      const value = pair[mode].tool_calls;
      return value === undefined ? [] : [value];
    });
  const baseline = counts("default");
  const codemap = counts("codemap");
  if (baseline.length + codemap.length === 0) return "calls not recorded";
  const label = (values: number[]) => {
    if (values.length === 0) return "not recorded";
    if (values.length < runs.length)
      return `partial (${String(values.length)}/${String(runs.length)})`;
    return COUNT.format(values.reduce((total, value) => total + value, 0));
  };
  return `${label(baseline)} → ${label(codemap)} calls`;
}

interface Comparison {
  calls: string;
  default: ModeTotals;
  codemap: ModeTotals;
  defaultDetail: TokenDetail | undefined;
  codemapDetail: TokenDetail | undefined;
  defaultRecallPct: number | undefined;
  codemapRecallPct: number | undefined;
}

export function taskRuns(agent: AgentBenchSummary, task: TaskId) {
  const entry = agent.tasks[task];
  const source = `headless-agent-benchmarks.json: ${agent.id} / ${task}`;
  if (entry === undefined || entry.default === null) {
    throw new Error(`${source} lacks a default run`);
  }
  const { default: baseline, codemap } = entry;
  if (baseline.agent !== agent.id || baseline.task !== task || baseline.mode !== "default") {
    throw new Error(`${source} has a mismatched default run`);
  }
  if (entry.quota_limited === true) {
    if (codemap !== null || !agent.note?.trim()) {
      throw new Error(`${source} must disclose the missing quota-limited run`);
    }
    return { default: baseline, codemap: null };
  }
  if (
    codemap === null ||
    codemap.agent !== agent.id ||
    codemap.task !== task ||
    codemap.mode !== "codemap"
  ) {
    throw new Error(`${source} lacks a matching codemap run and is not marked quota_limited`);
  }
  return { default: baseline, codemap, reduction: entry.total_reduction_pct };
}

export function agentRuns(agent: AgentBenchSummary): CompleteRuns[] {
  const completed = report.tasks.flatMap(({ id }) => {
    const pair = taskRuns(agent, id);
    return pair.codemap === null ? [] : [pair];
  });
  if (completed.length !== agent.completed_task_count) {
    throw new Error(
      `headless-agent-benchmarks.json: inconsistent completed task count for ${agent.id}`,
    );
  }
  return completed;
}

const grader = `file-path recall against the typescript ${oracle.typescript_version} oracle at ${oracle.corpus_commit}`;

export function oracleRecallPct(run: RunMetrics): number | undefined {
  return run.graded_against === grader ? (run.recall_pct ?? undefined) : undefined;
}

export function gradedByOracle(runs: CompleteRuns[]): boolean {
  return (
    runs.length > 0 &&
    runs.every(
      (pair) =>
        oracleRecallPct(pair.default) !== undefined && oracleRecallPct(pair.codemap) !== undefined,
    )
  );
}

function addDetail(sum: TokenDetail, run: RunMetrics): TokenDetail {
  if (
    run.fresh_input_tokens === undefined ||
    run.cached_input_tokens === undefined ||
    run.output_tokens === undefined
  ) {
    throw new Error(`${run.agent} / ${run.task} / ${run.mode} records no token breakdown`);
  }
  return {
    freshInput: sum.freshInput + run.fresh_input_tokens,
    cached: sum.cached + run.cached_input_tokens,
    output: sum.output + run.output_tokens,
  };
}

const NO_DETAIL: TokenDetail = { freshInput: 0, cached: 0, output: 0 };

function tokenDetail(runs: CompleteRuns[], mode: "default" | "codemap"): TokenDetail | undefined {
  if (runs.length === 0 || runs.some((pair) => pair[mode].fresh_input_tokens === undefined)) {
    return undefined;
  }
  return runs.reduce((sum, pair) => addDetail(sum, pair[mode]), NO_DETAIL);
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
  const graded = gradedByOracle(runs);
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
    calls: callSummary(runs),
    defaultDetail: tokenDetail(runs, "default"),
    codemapDetail: tokenDetail(runs, "codemap"),
    defaultRecallPct: graded ? aggregate.default_avg_recall_pct : undefined,
    codemapRecallPct: graded ? aggregate.codemap_avg_recall_pct : undefined,
  };
}

function taskComparison(runs: CompleteRuns): Comparison {
  return {
    default: runTotals(runs.default),
    codemap: runTotals(runs.codemap),
    calls: callSummary([runs]),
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
        label: "Output",
        value: `${TOKEN_COUNT.format(defaultDetail.output)} → ${TOKEN_COUNT.format(codemapDetail.output)}`,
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
    turns: `${String(comparison.default.turns)} → ${String(comparison.codemap.turns)} ${agent.turns_unit ?? "turns"} · ${comparison.calls}${recall}`,
  };
}

function taskCard(
  agent: AgentBenchSummary,
  logo: string,
  task: TaskId,
  metric: string,
): QuotaCard | ComparisonCard {
  const runs = taskRuns(agent, task);
  if (runs.codemap === null) {
    return {
      kind: "quota",
      name: agent.name,
      logo,
      subtitle: subtitle(agent, agent.cli_version),
      badge: `Quota cap (${String(agent.completed_task_count)}/${String(report.tasks.length)})`,
      defaultTokens: `${TOKEN_COUNT.format(metricTokens(runTotals(runs.default), metric))} tok`,
      note: agent.note,
      completeTabs: [
        ALL_TASKS.label,
        ...report.tasks
          .filter((candidate) => taskRuns(agent, candidate.id).codemap !== null)
          .map((candidate) => candidate.label),
      ],
    };
  }
  return comparisonCard(agent, logo, taskComparison(runs), metric, false);
}

export function headlessPanels(logoUrl: (logo: string) => string): HeadlessPanel[] {
  const agents = measuredAgents.toSorted((a, b) => b.completed_task_count - a.completed_task_count);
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
  codemapBarWidth: string;
}

export interface PayloadFootprint {
  range: string;
  rows: PayloadRow[];
}

interface PayloadLabels {
  title: string;
  defaultLabel: string;
  codemapLabel: string;
  payload: BlastRadiusPayload | PackageMapPayload | SymbolLookupPayload;
}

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
      codemapBarWidth: PERCENT.format(Math.min(100, Math.max(0, 100 / tokenMultiple))),
    })),
  };
}
