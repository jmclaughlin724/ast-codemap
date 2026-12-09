#!/usr/bin/env oxnode
/**
 * Generate the full Tier 2 shareable visual & video suite directly from live Cargo.toml
 * version & benchmark data using takumi-js (Hanken Grotesk + IBM Plex Mono) + ffmpeg.
 *
 * Billboard-grade typography & layout rules:
 *   - Minimum 22px on 1080x1350 LinkedIn slides & 1080x1080 square videos
 *   - Minimum 20px on 1600x900 landscape cards & 21px on 1920x1080 landscape videos
 *   - Minimum 26px on 1080x1920 vertical shorts
 *   - Zero prose paragraphs inside visuals; every panel filled cleanly with flex: 1
 */

import { execFileSync } from "node:child_process";
import {
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, extname, join, relative, resolve } from "node:path";
import { render } from "takumi-js";
import type { ContainerNode, FontLoader, Node } from "takumi-js";
import { container, googleFonts, image, text } from "takumi-js/helpers";
import {
  benchAgent,
  readBenchReport,
  readPluginVersion,
  readVisualWidgets,
} from "./generated-inputs.mts";
import type {
  AgentBenchSummary,
  MarketingManifest,
  RunMetrics,
  RunMode,
  TaskComparison,
  TaskId,
} from "./report-types.ts";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(
    `Marketing generator must execute from a .mts module, got ${import.meta.filename}`,
  );
}

const REPO_ROOT = resolve(import.meta.dirname, "..");
const IMG_DIR = join(REPO_ROOT, "marketing", "assets", "images");
const VID_DIR = join(REPO_ROOT, "marketing", "assets", "videos");
const GIF_DIR = join(REPO_ROOT, "marketing", "assets", "gifs");
const MANIFEST_PATH = join(REPO_ROOT, "marketing", "assets", "manifest.json");

const CRATE_VERSION = readPluginVersion();
const BENCH_INPUT = readBenchReport();
const BENCH = BENCH_INPUT.report;
const BENCH_SHA256 = BENCH_INPUT.sha256;
const WIDGETS = readVisualWidgets();

/* -------------------------------------------------------------------------- */
/* Every figure the visuals show, read or computed once from the two files    */
/* -------------------------------------------------------------------------- */

function microMs(name: string): number {
  const bench = WIDGETS.micro.find((entry) => entry.name === name);
  if (bench === undefined) {
    throw new Error(`visual-widgets.json has no micro benchmark "${name}"`);
  }
  return bench.median_ms;
}

function benchComparison(agent: AgentBenchSummary, task: TaskId): TaskComparison {
  const comparison = agent.tasks[task];
  if (comparison === undefined) {
    throw new Error(`headless-agent-benchmarks.json has no ${task} task for "${agent.id}"`);
  }
  return comparison;
}

function benchRun(agent: AgentBenchSummary, task: TaskId, mode: RunMode): RunMetrics {
  const run = benchComparison(agent, task)[mode];
  if (run === null) {
    throw new Error(`headless-agent-benchmarks.json has no ${mode} ${task} run for "${agent.id}"`);
  }
  return run;
}

/** An optional report field the visuals show; the report must hold it. */
function measured(value: number | null | undefined, field: string): number {
  if (value === undefined || value === null) {
    throw new Error(`headless-agent-benchmarks.json has no ${field}`);
  }
  return value;
}

interface AgentFigures {
  /** `aggregate.total_reduction_pct`, rounded. */
  cutPct: number;
  /** Default wall time over codemap wall time. */
  speedRatio: number;
  speedup: string;
  /** Codemap total tokens as a percent of default total tokens. */
  codemapPct: number;
}

function agentFigures(agent: AgentBenchSummary): AgentFigures {
  const totals = agent.aggregate;
  const speedRatio = totals.default_duration_ms / totals.codemap_duration_ms;
  return {
    cutPct: Math.round(totals.total_reduction_pct),
    speedRatio,
    speedup: speedRatio.toFixed(1),
    codemapPct: (totals.codemap_total_tokens / totals.default_total_tokens) * 100,
  };
}

const CLAUDE = benchAgent(BENCH, "claude");
const CODEX = benchAgent(BENCH, "codex");
const AGY = benchAgent(BENCH, "antigravity");
const HERMES = benchAgent(BENCH, "hermes");
const AGENTS = [HERMES, CLAUDE, CODEX, AGY];
const AGENT_COUNT = AGENTS.length;
const HERMES_FIG = agentFigures(HERMES);
const CLAUDE_FIG = agentFigures(CLAUDE);
const CODEX_FIG = agentFigures(CODEX);
const AGY_FIG = agentFigures(AGY);
const AGENT_FIGS = [HERMES_FIG, CLAUDE_FIG, CODEX_FIG, AGY_FIG];
const TOKEN_CUT_MIN = Math.min(...AGENT_FIGS.map((fig) => fig.cutPct));
const TOKEN_CUT_MAX = Math.max(...AGENT_FIGS.map((fig) => fig.cutPct));
const SPEEDUP_MAX = Math.max(...AGENT_FIGS.map((fig) => fig.speedRatio)).toFixed(1);
const GRADED_RECALLS = AGENTS.flatMap((agent) =>
  agent.aggregate.codemap_avg_recall_pct === undefined
    ? []
    : [agent.aggregate.codemap_avg_recall_pct],
);
if (GRADED_RECALLS.length === 0) {
  throw new Error("headless-agent-benchmarks.json grades no agent's codemap recall");
}
const GRADED_RECALL_MIN = Math.min(...GRADED_RECALLS);

const CLAUDE_RECALL = measured(
  CLAUDE.aggregate.codemap_avg_recall_pct,
  "claude aggregate codemap_avg_recall_pct",
);
const CLAUDE_COST_DEFAULT = BENCH.tasks.reduce(
  (sum, task) =>
    sum + measured(benchRun(CLAUDE, task.id, "default").cost_usd, `claude ${task.id} default cost`),
  0,
);
const CLAUDE_COST_CODEMAP = BENCH.tasks.reduce(
  (sum, task) =>
    sum + measured(benchRun(CLAUDE, task.id, "codemap").cost_usd, `claude ${task.id} codemap cost`),
  0,
);
const CLAUDE_COST_CUT = Math.round((1 - CLAUDE_COST_CODEMAP / CLAUDE_COST_DEFAULT) * 100);

/* Claude Code's Blast Radius runs, which the split-screen race replays. */
const RACE_DEFAULT = benchRun(CLAUDE, "blast_radius", "default");
const RACE_CODEMAP = benchRun(CLAUDE, "blast_radius", "codemap");
const RACE_DEFAULT_SEC = RACE_DEFAULT.duration_ms / 1000;
const RACE_CODEMAP_SEC = RACE_CODEMAP.duration_ms / 1000;
const RACE_DEFAULT_COST = measured(RACE_DEFAULT.cost_usd, "claude blast_radius default cost");
const RACE_CODEMAP_COST = measured(RACE_CODEMAP.cost_usd, "claude blast_radius codemap cost");
const RACE_DEFAULT_CALLS = measured(RACE_DEFAULT.tool_calls, "claude blast_radius default calls");
const RACE_CODEMAP_CALLS = measured(RACE_CODEMAP.tool_calls, "claude blast_radius codemap calls");
const RACE_DEFAULT_RECALL = measured(RACE_DEFAULT.recall_pct, "claude blast_radius default recall");
const RACE_CODEMAP_RECALL = measured(RACE_CODEMAP.recall_pct, "claude blast_radius codemap recall");
const RACE_SPEEDUP = (RACE_DEFAULT.duration_ms / RACE_CODEMAP.duration_ms).toFixed(1);
const RACE_TOKEN_CUT = Math.round(
  measured(
    benchComparison(CLAUDE, "blast_radius").total_reduction_pct,
    "claude blast_radius total_reduction_pct",
  ),
);

const CODEX_BLAST_DEFAULT = benchRun(CODEX, "blast_radius", "default");
const CODEX_BLAST_CODEMAP = benchRun(CODEX, "blast_radius", "codemap");
const CODEX_BLAST_CUT = Math.round(
  measured(
    benchComparison(CODEX, "blast_radius").total_reduction_pct,
    "codex blast_radius total_reduction_pct",
  ),
);
const CODEX_BLAST_SPEEDUP = (
  CODEX_BLAST_DEFAULT.duration_ms / CODEX_BLAST_CODEMAP.duration_ms
).toFixed(1);
const CODEX_BLAST_DEFAULT_TOK = fmtTok(CODEX_BLAST_DEFAULT.total_tokens);
const CODEX_BLAST_CODEMAP_TOK = fmtTok(CODEX_BLAST_CODEMAP.total_tokens);

const AGY_RECALL = measured(
  AGY.aggregate.codemap_avg_recall_pct,
  "antigravity aggregate codemap_avg_recall_pct",
);
const AGY_SPILLS = BENCH.tasks.reduce(
  (sum, task) =>
    sum +
    measured(
      benchRun(AGY, task.id, "codemap").spillovers,
      `antigravity ${task.id} codemap spillovers`,
    ),
  0,
);
const AGY_BLAST_CUT = Math.round(
  measured(
    benchComparison(AGY, "blast_radius").total_reduction_pct,
    "antigravity blast_radius total_reduction_pct",
  ),
);
const AGY_BLAST_SPEEDUP = (
  benchRun(AGY, "blast_radius", "default").duration_ms /
  benchRun(AGY, "blast_radius", "codemap").duration_ms
).toFixed(1);

const HERMES_DEFAULT_TOK = fmtTok(HERMES.aggregate.default_total_tokens);
const HERMES_CODEMAP_TOK = fmtTok(HERMES.aggregate.codemap_total_tokens);
const HERMES_SYMBOL_SPEEDUP = (
  benchRun(HERMES, "symbol_lookup", "default").duration_ms /
  benchRun(HERMES, "symbol_lookup", "codemap").duration_ms
).toFixed(1);

/* What the pre-edit hook injects for the blast-radius file, against the grep output. */
const BLAST_PAYLOAD = BENCH.payloads.blast_radius;
const HOOK_TOKENS = BLAST_PAYLOAD.codemap_tokens_o200k;
const BLAST_GREP_TOK = `${(BLAST_PAYLOAD.default_tokens_o200k / 1000).toFixed(1)}k`;
const BLAST_TOKEN_RATIO = Math.round(
  BLAST_PAYLOAD.default_tokens_o200k / BLAST_PAYLOAD.codemap_tokens_o200k,
);

/* The focused package map, against reading the package's source. */
const MAP_PAYLOAD = BENCH.payloads.package_map;
const MAP_DEFAULT_TOK = fmtTok(MAP_PAYLOAD.default_tokens_o200k);
const MAP_CODEMAP_TOK = `${(MAP_PAYLOAD.codemap_tokens_o200k / 1000).toFixed(1)}k`;
const MAP_CODEMAP_TOK_EXACT = fmtComma(MAP_PAYLOAD.codemap_tokens_o200k);
const MAP_TOKEN_RATIO = Math.round(
  MAP_PAYLOAD.default_tokens_o200k / MAP_PAYLOAD.codemap_tokens_o200k,
);
const MAP_DEFAULT_MB = (MAP_PAYLOAD.default_bytes / 1_000_000).toFixed(2);
const MAP_CODEMAP_KB = (MAP_PAYLOAD.codemap_bytes / 1000).toFixed(1);

const BLAST = WIDGETS.blast_radius;
const GREP_RECALL = BLAST.grep_recall_pct.toFixed(1);
const GREP_MISSED_PCT = Math.round(100 - BLAST.grep_recall_pct);
const IMPACT_MS_TEXT = BLAST.impact_ms.toFixed(1);
const IMPORT_EDGES = fmtComma(WIDGETS.corpus.import_edges);
const INDEX_MIB = (WIDGETS.corpus.index_db_bytes / (1024 * 1024)).toFixed(1);

const SUITES = WIDGETS.covering_tests.suites;
const SUITE_COUNT = SUITES.length;
const GLOB_SUITES = WIDGETS.covering_tests.glob_true_positives;
const GLOB_SUITE_PCT = (GLOB_SUITES / SUITE_COUNT) * 100;
const [FIRST_SUITE, SECOND_SUITE] = SUITES;
if (FIRST_SUITE === undefined || SECOND_SUITE === undefined) {
  throw new Error("visual-widgets.json lists fewer than two covering test suites");
}
const SUITE_SAMPLE = `${basename(FIRST_SUITE, extname(FIRST_SUITE))}, ${basename(SECOND_SUITE, extname(SECOND_SUITE))}, +${SUITE_COUNT - 2}`;

const HUBS = WIDGETS.hubs;
const HUB_COUNT = HUBS.hubs.length;
const HUB_GLOB_PCT = Math.round(HUBS.glob_recall_pct);
const HUBS_MISSED_BY_GLOB = HUB_COUNT - HUBS.glob_true_positives;
const MAP_MS_TEXT = String(Math.round(HUBS.map_ms));
const TOP_HUBS = HUBS.hubs.slice(0, 4).map((hub, index) => ({
  rank: `#${index + 1}`,
  file: relative(HUBS.focus, hub.path),
  deps: `${hub.importers} importers`,
}));
const TOP_HUB_NAMES = TOP_HUBS.slice(0, 2)
  .map((hub) => hub.file)
  .join(" · ");

const COUPLING = WIDGETS.coupling;
const OWNERSHIP_MS_TEXT = COUPLING.ownership_ms.toFixed(1);
const COUPLING_GREP_PCT = Math.round(COUPLING.grep_recall_pct);

const PRE_EDIT_MS = microMs("hooks/pre_edit_repeat");
const PRE_EDIT_MS_TEXT = PRE_EDIT_MS.toFixed(1);
const POST_EDIT_MS = microMs("hooks/post_edit_unchanged");
const POST_EDIT_MS_TEXT = POST_EDIT_MS.toFixed(1);
const SESSION_START_MS = microMs("hooks/session_start");
const SESSION_START_MS_TEXT = String(Math.round(SESSION_START_MS));
const FIRST_SYNC_MS = microMs("index/first_sync");
const FIRST_SYNC_MS_TEXT = String(Math.round(FIRST_SYNC_MS));
const RESYNC_MS_TEXT = String(Math.round(microMs("index/resync_unchanged")));
const PAGERANK_MS_TEXT = microMs("graph/load_and_pagerank").toFixed(1);
const CODEOWNERS_MS_TEXT = microMs("codeowners/owners_of_every_tracked_file").toFixed(1);

function svgDataUri(relPath: string): string {
  const raw = readFileSync(join(REPO_ROOT, relPath), "utf8");
  return `data:image/svg+xml;base64,${Buffer.from(raw, "utf8").toString("base64")}`;
}

const ICONS = {
  logo: svgDataUri("public/logo.svg"),
  claude: svgDataUri("public/agents/claude.svg"),
  codex: svgDataUri("public/agents/codex.svg"),
  antigravity: svgDataUri("public/agents/antigravity.svg"),
  hermes: svgDataUri("public/agents/hermes.svg"),
  mcp: svgDataUri("public/agents/mcp.svg"),
};

const PALETTE = {
  bg: "#0E0E0D",
  terminal: "#0A0A09",
  card: "#151513",
  cardInset: "#1C1C19",
  border: "#2D2C28",
  borderSoft: "#23221F",
  ink: "#F4F3EE",
  muted: "#B5B3AB",
  dim: "#85837B",
  barTrack: "#262522",
  barDef: "#6E6C65",
  brand: "#F26A1B",
  brandBright: "#FF8A47",
  brandTint: "rgba(242, 106, 27, 0.16)",
  brandBorder: "rgba(242, 106, 27, 0.45)",
  green: "#34B374",
  greenTint: "rgba(52, 179, 116, 0.15)",
  greenBorder: "rgba(52, 179, 116, 0.45)",
  amber: "#E2A632",
  amberTint: "rgba(226, 166, 50, 0.15)",
  amberBorder: "rgba(226, 166, 50, 0.45)",
  red: "#E56350",
  redTint: "rgba(229, 99, 80, 0.15)",
  redBorder: "rgba(229, 99, 80, 0.45)",
  blue: "#74B0FF",
  blueTint: "rgba(116, 176, 255, 0.15)",
  blueBorder: "rgba(116, 176, 255, 0.45)",
};

const DISPLAY = '"Hanken Grotesk"';
const MONO = '"IBM Plex Mono"';

function fmtTok(n: number): string {
  if (n < 1000) return `${Math.round(n)}`;
  return `${Math.round(n / 1000)}k`;
}

function fmtComma(n: number): string {
  return Math.round(n).toLocaleString("en-US");
}

function clamp(v: number, lo: number, hi: number): number {
  return Math.max(lo, Math.min(hi, v));
}

function easeOut(t: number): number {
  const x = clamp(t, 0, 1);
  return 1 - Math.pow(1 - x, 3);
}

function pill(
  label: string,
  {
    color = PALETTE.brandBright,
    bg = PALETTE.brandTint,
    border = PALETTE.brandBorder,
    fontSize = 20,
    padX = 16,
    padY = 7,
  }: {
    color?: string;
    bg?: string;
    border?: string;
    fontSize?: number;
    padX?: number;
    padY?: number;
  } = {},
): ContainerNode {
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      backgroundColor: bg,
      border: `1.5px solid ${border}`,
      borderRadius: 999,
      paddingLeft: padX,
      paddingRight: padX,
      paddingTop: padY,
      paddingBottom: padY,
    },
    children: [
      text(label, {
        color,
        fontFamily: MONO,
        fontSize,
        fontWeight: 600,
      }),
    ],
  });
}

function cardHeader(
  title: string,
  { titleSize = 54, compactLogo = false }: { titleSize?: number; compactLogo?: boolean } = {},
): ContainerNode {
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      justifyContent: "space-between",
      gap: 24,
    },
    children: [
      text(title, {
        color: PALETTE.ink,
        fontFamily: DISPLAY,
        fontSize: titleSize,
        fontWeight: 700,
        letterSpacing: "-0.035em",
        lineHeight: 1.05,
        flex: 1,
      }),
      compactLogo
        ? image({ src: ICONS.logo, width: 44, height: 44 })
        : container({
            style: { display: "flex", alignItems: "center", gap: 10 },
            children: [
              image({ src: ICONS.logo, width: 40, height: 40 }),
              text("ast-codemap", {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: 30,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
            ],
          }),
    ],
  });
}

function cardFooter(leftText: string | null, rightText: string, fontSize = 20): ContainerNode {
  const children: Node[] = [];
  if (leftText) {
    children.push(
      text(leftText, {
        color: PALETTE.muted,
        fontFamily: MONO,
        fontSize,
        fontWeight: 500,
      }),
    );
  }
  children.push(
    text(rightText, {
      color: PALETTE.brandBright,
      fontFamily: MONO,
      fontSize,
      fontWeight: 600,
    }),
  );
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      justifyContent: leftText ? "space-between" : "flex-end",
      paddingTop: 14,
      borderTop: `1.5px solid ${PALETTE.border}`,
    },
    children,
  });
}

function bar(pct: number, color: string, height = 16): ContainerNode {
  return container({
    style: {
      display: "flex",
      width: "100%",
      height,
      borderRadius: 999,
      backgroundColor: PALETTE.barTrack,
      overflow: "hidden",
    },
    children: [
      container({
        style: {
          width: `${Math.max(3, Math.min(100, pct))}%`,
          height,
          borderRadius: 999,
          backgroundColor: color,
        },
      }),
    ],
  });
}

function windowDots(title: string, rightBadge: Node | null = null, titleSize = 20): ContainerNode {
  const children: Node[] = [
    container({
      style: { display: "flex", alignItems: "center", gap: 16 },
      children: [
        container({
          style: { display: "flex", alignItems: "center", gap: 9 },
          children: [
            container({
              style: { width: 14, height: 14, borderRadius: 999, backgroundColor: "#E56350" },
            }),
            container({
              style: { width: 14, height: 14, borderRadius: 999, backgroundColor: "#E2A632" },
            }),
            container({
              style: { width: 14, height: 14, borderRadius: 999, backgroundColor: "#34B374" },
            }),
          ],
        }),
        text(title, { color: PALETTE.ink, fontFamily: MONO, fontSize: titleSize, fontWeight: 600 }),
      ],
    }),
  ];
  if (rightBadge) {
    children.push(rightBadge);
  }
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      justifyContent: "space-between",
      paddingLeft: 24,
      paddingRight: 24,
      paddingTop: 15,
      paddingBottom: 15,
      backgroundColor: PALETTE.card,
      borderBottom: `1.5px solid ${PALETTE.border}`,
    },
    children,
  });
}

function agentLogoRow(size = "md") {
  const dims =
    size === "lg"
      ? { tile: 68, icon: 38, gap: 20, radius: 16 }
      : size === "sm"
        ? { tile: 44, icon: 24, gap: 12, radius: 11 }
        : { tile: 58, icon: 32, gap: 16, radius: 14 };
  const icons = [ICONS.claude, ICONS.codex, ICONS.antigravity, ICONS.hermes, ICONS.mcp];
  return container({
    style: {
      display: "flex",
      flexDirection: "row",
      flexWrap: "nowrap",
      gap: dims.gap,
      justifyContent: "center",
      alignItems: "center",
    },
    children: icons.map((src) =>
      container({
        style: {
          width: dims.tile,
          height: dims.tile,
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          backgroundColor: PALETTE.card,
          border: `1.5px solid ${PALETTE.border}`,
          borderRadius: dims.radius,
        },
        children: [image({ src, width: dims.icon, height: dims.icon })],
      }),
    ),
  });
}

/* -------------------------------------------------------------------------- */
/* 16:9 Social Graphics 01–04 (1600×900)                                      */
/* -------------------------------------------------------------------------- */

function buildCard01Anatomy() {
  const stepBox = (
    label: string,
    sub: string,
    {
      border = PALETTE.border,
      bg = PALETTE.cardInset,
      accent = PALETTE.ink,
    }: { border?: string; bg?: string; accent?: string } = {},
  ) =>
    container({
      style: {
        display: "flex",
        flexDirection: "column",
        justifyContent: "center",
        gap: 8,
        backgroundColor: bg,
        border: `2px solid ${border}`,
        borderRadius: 16,
        paddingLeft: 24,
        paddingRight: 24,
        paddingTop: 20,
        paddingBottom: 20,
        flex: 1,
      },
      children: [
        text(label, {
          color: accent,
          fontFamily: DISPLAY,
          fontSize: 32,
          fontWeight: 700,
          letterSpacing: "-0.025em",
        }),
        text(sub, { color: PALETTE.muted, fontFamily: MONO, fontSize: 20, fontWeight: 500 }),
      ],
    });

  const arrow = (color = PALETTE.dim) =>
    text("->", { color, fontFamily: MONO, fontSize: 30, fontWeight: 700 });

  return container({
    style: {
      width: 1600,
      height: 900,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 44,
      paddingBottom: 38,
      gap: 22,
    },
    children: [
      cardHeader(`Why Grep misses ${GREP_MISSED_PCT}% of blast radius`),
      container({
        style: { display: "flex", flexDirection: "column", gap: 22, flex: 1 },
        children: [
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              gap: 18,
              backgroundColor: PALETTE.card,
              border: `2px solid ${PALETTE.border}`,
              borderRadius: 20,
              padding: 28,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("DEFAULT GREP + GLOB", {
                    color: PALETTE.muted,
                    fontFamily: MONO,
                    fontSize: 22,
                    fontWeight: 700,
                  }),
                  pill(`${GREP_RECALL}% RECALL · ${BLAST_GREP_TOK} TOK`, {
                    color: PALETTE.amber,
                    bg: PALETTE.amberTint,
                    border: PALETTE.amberBorder,
                    fontSize: 21,
                  }),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 18, flex: 1 },
                children: [
                  stepBox('Grep "Pipeline"', `${BLAST.grep_files} raw text hits`),
                  arrow(PALETTE.amber),
                  stepBox(`${BLAST.grep_false_positives} False Hits`, "Not dependents", {
                    border: PALETTE.amberBorder,
                    bg: PALETTE.amberTint,
                    accent: PALETTE.amber,
                  }),
                  arrow(PALETTE.red),
                  stepBox(
                    `${BLAST.grep_true_positives} / ${BLAST.dependents} Callers`,
                    `${GLOB_SUITES} / ${SUITE_COUNT} Glob tests`,
                    {
                      border: PALETTE.redBorder,
                      bg: PALETTE.redTint,
                      accent: PALETTE.red,
                    },
                  ),
                ],
              }),
              bar(BLAST.grep_recall_pct, PALETTE.red, 22),
            ],
          }),
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              gap: 18,
              backgroundColor: PALETTE.card,
              border: `2px solid ${PALETTE.brandBorder}`,
              borderRadius: 20,
              padding: 28,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("AST-CODEMAP", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 22,
                    fontWeight: 700,
                  }),
                  pill(
                    `${RACE_CODEMAP_RECALL}% RECALL · ${HOOK_TOKENS} TOK (${BLAST_TOKEN_RATIO}× SMALLER)`,
                    {
                      color: PALETTE.green,
                      bg: PALETTE.greenTint,
                      border: PALETTE.greenBorder,
                      fontSize: 21,
                    },
                  ),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 18, flex: 1 },
                children: [
                  stepBox("PreToolUse Hook", `${PRE_EDIT_MS_TEXT} ms`, {
                    border: PALETTE.brandBorder,
                  }),
                  arrow(PALETTE.brand),
                  stepBox("AST Barrel Graph", `${IMPORT_EDGES} import edges`, {
                    border: PALETTE.brandBorder,
                    bg: PALETTE.brandTint,
                    accent: PALETTE.brandBright,
                  }),
                  arrow(PALETTE.green),
                  stepBox(
                    `${BLAST.dependents} / ${BLAST.dependents} Callers`,
                    `${SUITE_COUNT} / ${SUITE_COUNT} test suites`,
                    {
                      border: PALETTE.greenBorder,
                      bg: PALETTE.greenTint,
                      accent: PALETTE.green,
                    },
                  ),
                ],
              }),
              bar(RACE_CODEMAP_RECALL, PALETTE.green, 22),
            ],
          }),
        ],
      }),
      cardFooter(null, "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

function buildCard02Scorecard() {
  interface AgentCardSpec {
    name: string;
    icon: string;
    delta: string;
    speed: string;
    proof: string;
    pctLeft: number;
  }
  const cards: [AgentCardSpec, AgentCardSpec, AgentCardSpec, AgentCardSpec] = [
    {
      name: "Nous Hermes",
      icon: ICONS.hermes,
      delta: `-${HERMES.aggregate.total_reduction_pct}%`,
      speed: `${HERMES_FIG.speedup}× faster`,
      proof: `${HERMES_DEFAULT_TOK} -> ${HERMES_CODEMAP_TOK} tok · Symbol ${HERMES_SYMBOL_SPEEDUP}× faster`,
      pctLeft: HERMES_FIG.codemapPct,
    },
    {
      name: "Claude Code",
      icon: ICONS.claude,
      delta: `-${CLAUDE.aggregate.total_reduction_pct}%`,
      speed: `${CLAUDE_FIG.speedup}× faster`,
      proof: `${CLAUDE.aggregate.default_turns} -> ${CLAUDE.aggregate.codemap_turns} turns · -${CLAUDE_COST_CUT}% cost · ${CLAUDE_RECALL}% recall`,
      pctLeft: CLAUDE_FIG.codemapPct,
    },
    {
      name: "OpenAI Codex",
      icon: ICONS.codex,
      delta: `-${CODEX.aggregate.total_reduction_pct}%`,
      speed: `${CODEX_FIG.speedup}× faster`,
      proof: `Blast Radius -${CODEX_BLAST_CUT}% · ${CODEX_BLAST_SPEEDUP}× faster`,
      pctLeft: CODEX_FIG.codemapPct,
    },
    {
      name: "Antigravity",
      icon: ICONS.antigravity,
      delta: `-${AGY.aggregate.total_reduction_pct}%`,
      speed: `${AGY_FIG.speedup}× faster`,
      proof: `Blast -${AGY_BLAST_CUT}% (${AGY_BLAST_SPEEDUP}×) · ${AGY_SPILLS} spills · ${AGY_RECALL}% recall`,
      pctLeft: AGY_FIG.codemapPct,
    },
  ];

  const agentTile = (c: {
    name: string;
    icon: string;
    delta: string;
    speed: string;
    proof: string;
    pctLeft: number;
  }) =>
    container({
      style: {
        flex: 1,
        display: "flex",
        flexDirection: "column",
        justifyContent: "space-between",
        gap: 16,
        backgroundColor: PALETTE.card,
        border: `2px solid ${PALETTE.border}`,
        borderRadius: 20,
        padding: 30,
      },
      children: [
        container({
          style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
          children: [
            container({
              style: { display: "flex", alignItems: "center", gap: 14 },
              children: [
                image({ src: c.icon, width: 40, height: 40 }),
                text(c.name, {
                  color: PALETTE.ink,
                  fontFamily: DISPLAY,
                  fontSize: 34,
                  fontWeight: 700,
                }),
              ],
            }),
            container({
              style: { display: "flex", alignItems: "center", gap: 12 },
              children: [
                text(c.delta, {
                  color: PALETTE.brandBright,
                  fontFamily: DISPLAY,
                  fontSize: 44,
                  fontWeight: 700,
                  letterSpacing: "-0.03em",
                }),
                pill(c.speed, {
                  color: PALETTE.green,
                  bg: PALETTE.greenTint,
                  border: PALETTE.greenBorder,
                  fontSize: 20,
                  padX: 14,
                  padY: 6,
                }),
              ],
            }),
          ],
        }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 12 },
          children: [bar(100, PALETTE.barDef, 20), bar(c.pctLeft, PALETTE.brand, 20)],
        }),
        text(c.proof, { color: PALETTE.muted, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
      ],
    });

  return container({
    style: {
      width: 1600,
      height: 900,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 44,
      paddingBottom: 38,
      gap: 22,
    },
    children: [
      cardHeader(`${TOKEN_CUT_MIN}%–${TOKEN_CUT_MAX}% fewer tokens across ${AGENT_COUNT} agents`),
      container({
        style: { display: "flex", flexDirection: "column", gap: 22, flex: 1 },
        children: [
          container({
            style: { display: "flex", gap: 24, flex: 1 },
            children: [agentTile(cards[0]), agentTile(cards[1])],
          }),
          container({
            style: { display: "flex", gap: 24, flex: 1 },
            children: [agentTile(cards[2]), agentTile(cards[3])],
          }),
        ],
      }),
      cardFooter(
        "Default (gray) vs. ast-codemap (orange)",
        "jmclaughlin724.github.io/ast-codemap/benchmarks",
      ),
    ],
  });
}

function buildCard03DecisionMatrix() {
  const rows = [
    {
      q: "Blast radius & tests",
      cm: { dot: PALETTE.brandBright, text: `${RACE_CODEMAP_RECALL}% (${PRE_EDIT_MS_TEXT} ms)` },
      lsp: { dot: PALETTE.amber, text: "Single-symbol" },
      grep: { dot: PALETTE.red, text: `Misses ${GREP_MISSED_PCT}%` },
      rag: { dot: PALETTE.amber, text: "Top-K guess" },
    },
    {
      q: "Architecture hubs",
      cm: { dot: PALETTE.brandBright, text: `PageRank (${PAGERANK_MS_TEXT} ms)` },
      lsp: { dot: PALETTE.red, text: "None" },
      grep: { dot: PALETTE.red, text: `${HUB_GLOB_PCT}% by name` },
      rag: { dot: PALETTE.red, text: "No graph" },
    },
    {
      q: ".sql & git co-changes",
      cm: { dot: PALETTE.brandBright, text: "gix + SQL AST" },
      lsp: { dot: PALETTE.red, text: "No git" },
      grep: { dot: PALETTE.red, text: `${COUPLING_GREP_PCT}% match` },
      rag: { dot: PALETTE.red, text: "No commits" },
    },
    {
      q: "Layer & cycle gates",
      cm: { dot: PALETTE.brandBright, text: `${POST_EDIT_MS_TEXT} ms live` },
      lsp: { dot: PALETTE.red, text: "No rules" },
      grep: { dot: PALETTE.red, text: "Unresolved" },
      rag: { dot: PALETTE.red, text: "Cannot gate" },
    },
    {
      q: "Types & go-to-def",
      cm: { dot: PALETTE.muted, text: "Pairs with LSP" },
      lsp: { dot: PALETTE.green, text: "Compiler AST" },
      grep: { dot: PALETTE.red, text: "Text only" },
      rag: { dot: PALETTE.red, text: "Text only" },
    },
  ];
  const colW: [number, number, number, number, number] = [368, 300, 270, 275, 275];
  const cell = (
    val: string | { dot: string; text: string },
    width: number,
    {
      color = PALETTE.muted,
      bg = "transparent",
      bold = false,
      size = 22,
      borderRight = true,
    }: { color?: string; bg?: string; bold?: boolean; size?: number; borderRight?: boolean } = {},
  ) => {
    const isObj = typeof val === "object" && val !== null;
    const label = isObj ? val.text : val;
    const dotColor = isObj ? val.dot : null;
    return container({
      style: {
        display: "flex",
        alignItems: "center",
        gap: 10,
        width,
        backgroundColor: bg,
        paddingLeft: 22,
        paddingRight: 18,
        borderRight: borderRight ? `1.5px solid ${PALETTE.borderSoft}` : "none",
      },
      children: [
        ...(dotColor
          ? [
              container({
                style: {
                  width: 10,
                  height: 10,
                  borderRadius: 999,
                  backgroundColor: dotColor,
                  flexShrink: 0,
                },
              }),
            ]
          : []),
        text(label, {
          color,
          fontFamily: bold ? DISPLAY : MONO,
          fontSize: size,
          fontWeight: bold ? 700 : 600,
        }),
      ],
    });
  };

  return container({
    style: {
      width: 1600,
      height: 900,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 44,
      paddingBottom: 38,
      gap: 22,
    },
    children: [
      cardHeader("ast-codemap vs. LSP vs. Grep vs. RAG"),
      container({
        style: {
          flex: 1,
          display: "flex",
          flexDirection: "column",
          backgroundColor: PALETTE.card,
          border: `2px solid ${PALETTE.border}`,
          borderRadius: 20,
          overflow: "hidden",
        },
        children: [
          container({
            style: {
              display: "flex",
              height: 82,
              backgroundColor: PALETTE.terminal,
              borderBottom: `2px solid ${PALETTE.border}`,
            },
            children: [
              cell("CAPABILITY", colW[0], { color: PALETTE.dim, bold: true, size: 22 }),
              cell("AST-CODEMAP", colW[1], {
                color: PALETTE.brandBright,
                bg: PALETTE.brandTint,
                bold: true,
                size: 23,
              }),
              cell("EDITOR LSP", colW[2], { color: PALETTE.ink, bold: true, size: 22 }),
              cell("GLOB / GREP", colW[3], { color: PALETTE.muted, bold: true, size: 22 }),
              cell("VECTOR RAG", colW[4], {
                color: PALETTE.muted,
                bold: true,
                size: 22,
                borderRight: false,
              }),
            ],
          }),
          ...rows.map((r, i) =>
            container({
              style: {
                flex: 1,
                display: "flex",
                borderBottom: i < rows.length - 1 ? `1.5px solid ${PALETTE.borderSoft}` : "none",
              },
              children: [
                cell(r.q, colW[0], { color: PALETTE.ink, bold: true, size: 26 }),
                cell(r.cm, colW[1], {
                  color: i === 4 ? PALETTE.muted : PALETTE.brandBright,
                  bg: i === 4 ? PALETTE.cardInset : "rgba(242, 106, 27, 0.08)",
                  size: 23,
                }),
                cell(r.lsp, colW[2], { color: i === 4 ? PALETTE.green : PALETTE.muted, size: 22 }),
                cell(r.grep, colW[3], { color: PALETTE.dim, size: 22 }),
                cell(r.rag, colW[4], { color: PALETTE.dim, size: 22, borderRight: false }),
              ],
            }),
          ),
        ],
      }),
      cardFooter(null, "jmclaughlin724.github.io/ast-codemap"),
    ],
  });
}

function buildCard04Ecosystem() {
  const stageCard = (
    num: string,
    title: string,
    items: string[],
    footerText: string,
    highlight = false,
  ) =>
    container({
      style: {
        display: "flex",
        flexDirection: "column",
        justifyContent: "space-between",
        flex: 1,
        backgroundColor: highlight ? PALETTE.terminal : PALETTE.card,
        border: `2px solid ${highlight ? PALETTE.brandBorder : PALETTE.border}`,
        borderRadius: 20,
        padding: 28,
        gap: 18,
      },
      children: [
        container({
          style: { display: "flex", flexDirection: "column", gap: 6 },
          children: [
            text(num, {
              color: PALETTE.brandBright,
              fontFamily: MONO,
              fontSize: 20,
              fontWeight: 700,
              letterSpacing: "0.06em",
            }),
            text(title, {
              color: PALETTE.ink,
              fontFamily: DISPLAY,
              fontSize: 36,
              fontWeight: 700,
              letterSpacing: "-0.025em",
            }),
          ],
        }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 14, flex: 1 },
          children: items.map((it) =>
            container({
              style: {
                flex: 1,
                display: "flex",
                alignItems: "center",
                backgroundColor: PALETTE.cardInset,
                border: `1.5px solid ${PALETTE.borderSoft}`,
                borderRadius: 12,
                paddingLeft: 20,
                paddingRight: 20,
              },
              children: [
                text(it, { color: PALETTE.ink, fontFamily: MONO, fontSize: 22, fontWeight: 600 }),
              ],
            }),
          ),
        }),
        text(footerText, {
          color: highlight ? PALETTE.brandBright : PALETTE.green,
          fontFamily: MONO,
          fontSize: 20,
          fontWeight: 700,
        }),
      ],
    });

  return container({
    style: {
      width: 1600,
      height: 900,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 44,
      paddingBottom: 38,
      gap: 20,
    },
    children: [
      cardHeader("One repo graph for every AI agent"),
      container({
        style: { display: "flex", flexDirection: "column", gap: 20, flex: 1 },
        children: [
          container({
            style: { display: "flex", gap: 22, flex: 1 },
            children: [
              stageCard(
                "01 · PARSE",
                "Languages + Git",
                ["TS / JS (oxc)", "Rust · Python · Go", "SQL + gix history"],
                `${FIRST_SYNC_MS_TEXT} ms cold · ${RESYNC_MS_TEXT} ms sync`,
              ),
              stageCard(
                "02 · GRAPH",
                "Local SQLite",
                [
                  `PageRank hubs (${PAGERANK_MS_TEXT} ms)`,
                  "Barrel blast radius",
                  "Cycles & [[boundaries]]",
                ],
                `${INDEX_MIB} MiB SQLite index`,
                true,
              ),
              stageCard(
                "03 · DELIVER",
                "Hooks + MCP + CI",
                [
                  `${PRE_EDIT_MS_TEXT} ms PreToolUse`,
                  "Read-only MCP tools",
                  "GitHub Actions PR gate",
                ],
                `${PRE_EDIT_MS_TEXT} ms pre · ${POST_EDIT_MS_TEXT} ms post`,
              ),
            ],
          }),
          container({
            style: { display: "flex", justifyContent: "center", alignItems: "center" },
            children: [agentLogoRow("lg")],
          }),
        ],
      }),
      cardFooter(
        "brew install jmclaughlin724/tap/ast-codemap",
        "github.com/jmclaughlin724/ast-codemap",
      ),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* 16:9 Bookmark-Worthy Terminal & Code Shot Cards 05–07 (1600×900)           */
/* -------------------------------------------------------------------------- */

function buildCard05PreToolUseShot() {
  const row = (label: string, val: string, color = PALETTE.ink, labelColor = PALETTE.muted) =>
    container({
      style: {
        flex: 1,
        display: "flex",
        alignItems: "center",
        gap: 20,
        backgroundColor: PALETTE.card,
        border: `1px solid ${PALETTE.borderSoft}`,
        borderRadius: 12,
        paddingLeft: 24,
        paddingRight: 24,
      },
      children: [
        text(label, {
          color: labelColor,
          fontFamily: MONO,
          fontSize: 23,
          fontWeight: 700,
          width: 240,
        }),
        text(val, { color, fontFamily: MONO, fontSize: 24, fontWeight: 600 }),
      ],
    });

  return container({
    style: {
      width: 1600,
      height: 900,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 44,
      paddingBottom: 38,
      gap: 20,
    },
    children: [
      cardHeader(`${HOOK_TOKENS} tokens injected in ${PRE_EDIT_MS_TEXT} ms before edit`),
      container({
        style: {
          flex: 1,
          display: "flex",
          flexDirection: "column",
          backgroundColor: PALETTE.terminal,
          border: `2px solid ${PALETTE.brandBorder}`,
          borderRadius: 20,
          overflow: "hidden",
        },
        children: [
          windowDots(
            "codemap hook pre-edit · Entrypoint/Pipeline.ts",
            pill(`${PRE_EDIT_MS_TEXT} ms · ${HOOK_TOKENS} tok`, {
              color: PALETTE.green,
              bg: PALETTE.greenTint,
              border: PALETTE.greenBorder,
              fontSize: 20,
            }),
          ),
          container({
            style: { flex: 1, display: "flex", flexDirection: "column", gap: 14, padding: 26 },
            children: [
              row(
                "Blast radius",
                `${BLAST.dependents} dependents (${BLAST.direct_dependents} direct, ${BLAST.deeper_dependents} indirect)`,
                PALETTE.brandBright,
                PALETTE.brandBright,
              ),
              row(
                "Test suites",
                `${SUITE_COUNT} suites (${SUITE_SAMPLE})`,
                PALETTE.green,
                PALETTE.green,
              ),
              row(
                "CODEOWNERS",
                `owners of every tracked file in ${CODEOWNERS_MS_TEXT} ms`,
                PALETTE.blue,
                PALETTE.blue,
              ),
              container({
                style: {
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  backgroundColor: PALETTE.brandTint,
                  border: `1.5px solid ${PALETTE.brandBorder}`,
                  borderRadius: 14,
                  paddingLeft: 24,
                  paddingRight: 24,
                  paddingTop: 18,
                  paddingBottom: 18,
                },
                children: [
                  text(
                    `${BLAST_TOKEN_RATIO}× fewer tokens than Grep · lists all ${SUITE_COUNT} covering tests`,
                    {
                      color: PALETTE.ink,
                      fontFamily: DISPLAY,
                      fontSize: 26,
                      fontWeight: 700,
                    },
                  ),
                  text(`${RACE_CODEMAP_RECALL}% recall`, {
                    color: PALETTE.green,
                    fontFamily: MONO,
                    fontSize: 24,
                    fontWeight: 700,
                  }),
                ],
              }),
            ],
          }),
        ],
      }),
      container({
        style: {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          paddingTop: 14,
          borderTop: `1.5px solid ${PALETTE.border}`,
        },
        children: [
          agentLogoRow("sm"),
          text("github.com/jmclaughlin724/ast-codemap", {
            color: PALETTE.brandBright,
            fontFamily: MONO,
            fontSize: 20,
            fontWeight: 600,
          }),
        ],
      }),
    ],
  });
}

function buildCard06SqlCrossLangShot() {
  const codeBlock = (title: string, lines: string[], color: string) =>
    container({
      style: {
        flex: 1,
        display: "flex",
        flexDirection: "column",
        justifyContent: "center",
        gap: 8,
        backgroundColor: PALETTE.card,
        border: `1px solid ${PALETTE.borderSoft}`,
        borderRadius: 14,
        paddingLeft: 22,
        paddingRight: 22,
        paddingTop: 14,
        paddingBottom: 14,
      },
      children: [
        text(title, { color, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
        ...lines.map((l) =>
          text(l, { color: PALETTE.ink, fontFamily: MONO, fontSize: 21, fontWeight: 500 }),
        ),
      ],
    });

  const impactRow = (tag: string, file: string, color: string) =>
    container({
      style: {
        flex: 1,
        display: "flex",
        alignItems: "center",
        gap: 16,
        backgroundColor: PALETTE.card,
        border: `1px solid ${PALETTE.borderSoft}`,
        borderRadius: 12,
        paddingLeft: 20,
        paddingRight: 20,
      },
      children: [
        text(tag, { color, fontFamily: MONO, fontSize: 21, fontWeight: 700, width: 150 }),
        text(file, { color: PALETTE.ink, fontFamily: MONO, fontSize: 22, fontWeight: 600 }),
      ],
    });

  return container({
    style: {
      width: 1600,
      height: 900,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 44,
      paddingBottom: 38,
      gap: 20,
    },
    children: [
      cardHeader("Edit .sql — catch every Rust, Go & TS caller"),
      container({
        style: { display: "flex", gap: 24, flex: 1 },
        children: [
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              backgroundColor: PALETTE.terminal,
              border: `2px solid ${PALETTE.border}`,
              borderRadius: 20,
              overflow: "hidden",
            },
            children: [
              windowDots("Cross-language SQL sources", pill("Rust · Go · SQL", { fontSize: 19 })),
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", gap: 16, padding: 22 },
                children: [
                  codeBlock(
                    "db/002_active_users.sql",
                    ["CREATE VIEW active_users AS", "  SELECT id, plan_tier FROM users;"],
                    PALETTE.brandBright,
                  ),
                  codeBlock(
                    "src/db/users.rs",
                    ['sqlx::query_file!("db/002_active_users.sql")'],
                    PALETTE.green,
                  ),
                  codeBlock(
                    "internal/store/embed.go",
                    ["//go:embed ../../db/*.sql", "var Migrations embed.FS"],
                    PALETTE.blue,
                  ),
                ],
              }),
            ],
          }),
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              backgroundColor: PALETTE.terminal,
              border: `2px solid ${PALETTE.brandBorder}`,
              borderRadius: 20,
              overflow: "hidden",
            },
            children: [
              windowDots(
                "codemap impact 002_active_users.sql",
                pill(`${OWNERSHIP_MS_TEXT} ms · ${COUPLING.found_pairs}/${COUPLING.pairs}`, {
                  color: PALETTE.green,
                  bg: PALETTE.greenTint,
                  border: PALETTE.greenBorder,
                  fontSize: 19,
                }),
              ),
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", gap: 14, padding: 22 },
                children: [
                  impactRow("[sqlx]", "src/db/users.rs", PALETTE.green),
                  impactRow("[go:embed]", "internal/store/embed.go", PALETTE.blue),
                  impactRow("[tests]", "users_integration.rs · store_test.go", PALETTE.brandBright),
                  container({
                    style: {
                      display: "flex",
                      justifyContent: "center",
                      backgroundColor: PALETTE.greenTint,
                      border: `1.5px solid ${PALETTE.greenBorder}`,
                      borderRadius: 12,
                      padding: 16,
                    },
                    children: [
                      text(
                        `Grep finds ${COUPLING.grep_pairs} / ${COUPLING.pairs} SQL pairs · ast-codemap finds ${COUPLING.found_pairs} / ${COUPLING.pairs}`,
                        {
                          color: PALETTE.ink,
                          fontFamily: DISPLAY,
                          fontSize: 24,
                          fontWeight: 700,
                        },
                      ),
                    ],
                  }),
                ],
              }),
            ],
          }),
        ],
      }),
      cardFooter(null, "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

function buildCard07BoundariesShot() {
  return container({
    style: {
      width: 1600,
      height: 900,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 44,
      paddingBottom: 38,
      gap: 20,
    },
    children: [
      cardHeader(`Enforce layer rules in ${POST_EDIT_MS_TEXT} ms`),
      container({
        style: { display: "flex", gap: 24, flex: 1 },
        children: [
          container({
            style: {
              flex: 0.92,
              display: "flex",
              flexDirection: "column",
              backgroundColor: PALETTE.terminal,
              border: `2px solid ${PALETTE.border}`,
              borderRadius: 20,
              overflow: "hidden",
            },
            children: [
              windowDots(
                ".codemap.toml",
                pill("Team rules", {
                  color: PALETTE.muted,
                  bg: PALETTE.cardInset,
                  border: PALETTE.border,
                  fontSize: 19,
                }),
              ),
              container({
                style: {
                  flex: 1,
                  display: "flex",
                  flexDirection: "column",
                  justifyContent: "center",
                  gap: 16,
                  padding: 34,
                },
                children: [
                  text("[[boundaries]]", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 26,
                    fontWeight: 700,
                  }),
                  text('name = "core-no-interfaces"', {
                    color: PALETTE.ink,
                    fontFamily: MONO,
                    fontSize: 24,
                    fontWeight: 600,
                  }),
                  text('from = ["src/lang/**", "src/graph.rs"]', {
                    color: PALETTE.green,
                    fontFamily: MONO,
                    fontSize: 23,
                    fontWeight: 600,
                  }),
                  text('deny = ["src/cli.rs", "src/mcp.rs"]', {
                    color: PALETTE.red,
                    fontFamily: MONO,
                    fontSize: 23,
                    fontWeight: 600,
                  }),
                  text("[sql]", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 26,
                    fontWeight: 700,
                    marginTop: 12,
                  }),
                  text('dialect = "auto"', {
                    color: PALETTE.muted,
                    fontFamily: MONO,
                    fontSize: 23,
                    fontWeight: 500,
                  }),
                ],
              }),
            ],
          }),
          container({
            style: {
              flex: 1.08,
              display: "flex",
              flexDirection: "column",
              backgroundColor: PALETTE.terminal,
              border: `2px solid ${PALETTE.brandBorder}`,
              borderRadius: 20,
              overflow: "hidden",
            },
            children: [
              windowDots(
                "codemap diagnostics --json",
                pill(`${POST_EDIT_MS_TEXT} ms`, { fontSize: 19 }),
              ),
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", gap: 20, padding: 28 },
                children: [
                  container({
                    style: {
                      flex: 1,
                      display: "flex",
                      flexDirection: "column",
                      justifyContent: "center",
                      gap: 12,
                      backgroundColor: PALETTE.redTint,
                      border: `2px solid ${PALETTE.redBorder}`,
                      borderRadius: 16,
                      padding: 26,
                    },
                    children: [
                      text(`VIOLATION CAUGHT LIVE (${POST_EDIT_MS_TEXT} ms)`, {
                        color: PALETTE.red,
                        fontFamily: MONO,
                        fontSize: 22,
                        fontWeight: 700,
                      }),
                      text("src/graph.rs -> src/cli.rs", {
                        color: PALETTE.ink,
                        fontFamily: MONO,
                        fontSize: 28,
                        fontWeight: 700,
                      }),
                      text("rule: core-no-interfaces", {
                        color: PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 22,
                      }),
                    ],
                  }),
                  container({
                    style: {
                      flex: 1,
                      display: "flex",
                      flexDirection: "column",
                      justifyContent: "center",
                      gap: 12,
                      backgroundColor: PALETTE.greenTint,
                      border: `2px solid ${PALETTE.greenBorder}`,
                      borderRadius: 16,
                      padding: 26,
                    },
                    children: [
                      text("TYPE-ONLY IMPORTS", {
                        color: PALETTE.green,
                        fontFamily: MONO,
                        fontSize: 22,
                        fontWeight: 700,
                      }),
                      text("import type edges skipped", {
                        color: PALETTE.ink,
                        fontFamily: MONO,
                        fontSize: 26,
                        fontWeight: 700,
                      }),
                      text("Python TYPE_CHECKING also ignored", {
                        color: PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 21,
                      }),
                    ],
                  }),
                ],
              }),
            ],
          }),
        ],
      }),
      cardFooter(null, "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* 4:5 Portrait Carousel Slides (1080×1350) for LinkedIn & Reddit             */
/* -------------------------------------------------------------------------- */

function portraitShell(
  slideNum: number,
  totalSlides: number,
  headline: string,
  bodyNodes: Node[],
  footerLeft: string | null,
  { titleSize = 46 }: { titleSize?: number } = {},
): ContainerNode {
  return container({
    style: {
      width: 1080,
      height: 1350,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 50,
      paddingBottom: 46,
      gap: 26,
    },
    children: [
      container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 14 },
            children: [
              image({ src: ICONS.logo, width: 42, height: 42 }),
              text("ast-codemap", {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: 32,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
            ],
          }),
          pill(`0${slideNum} / 0${totalSlides}`, { fontSize: 21, padX: 16, padY: 6 }),
        ],
      }),
      text(headline, {
        color: PALETTE.ink,
        fontFamily: DISPLAY,
        fontSize: titleSize,
        fontWeight: 700,
        letterSpacing: "-0.035em",
        lineHeight: 1.05,
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 22, flex: 1 },
        children: bodyNodes,
      }),
      cardFooter(footerLeft, "ast-codemap", 22),
    ],
  });
}

function buildLinkedInSlide01() {
  const statCard = (
    big: string,
    title: string,
    sub: string,
    pct: number,
    color: string,
    borderColor: string,
    bgTint: string,
  ) =>
    container({
      style: {
        flex: 1,
        display: "flex",
        alignItems: "center",
        gap: 28,
        backgroundColor: PALETTE.card,
        border: `2px solid ${borderColor}`,
        borderRadius: 22,
        paddingLeft: 28,
        paddingRight: 28,
        paddingTop: 24,
        paddingBottom: 24,
      },
      children: [
        container({
          style: {
            width: 240,
            height: "100%",
            display: "flex",
            justifyContent: "center",
            alignItems: "center",
            backgroundColor: bgTint,
            border: `1.5px solid ${borderColor}`,
            borderRadius: 16,
          },
          children: [
            text(big, {
              color,
              fontFamily: DISPLAY,
              fontSize: 70,
              fontWeight: 700,
              letterSpacing: "-0.04em",
            }),
          ],
        }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 14, flex: 1 },
          children: [
            text(title, {
              color: PALETTE.ink,
              fontFamily: DISPLAY,
              fontSize: 38,
              fontWeight: 700,
              letterSpacing: "-0.025em",
            }),
            bar(pct, color, 18),
            text(sub, { color: PALETTE.muted, fontFamily: MONO, fontSize: 24, fontWeight: 500 }),
          ],
        }),
      ],
    });

  return portraitShell(
    1,
    4,
    "Grep is lying to your coding agent.",
    [
      statCard(
        `${GREP_MISSED_PCT}%`,
        "Blast radius missed",
        `Grep found ${BLAST.grep_true_positives} of ${BLAST.dependents} callers`,
        BLAST.grep_recall_pct,
        PALETTE.amber,
        PALETTE.amberBorder,
        PALETTE.amberTint,
      ),
      statCard(
        `${GLOB_SUITES}/${SUITE_COUNT}`,
        "Tests missed by Glob",
        `${GLOB_SUITES} real suites matched by name`,
        GLOB_SUITE_PCT,
        PALETTE.red,
        PALETTE.redBorder,
        PALETTE.redTint,
      ),
      statCard(
        `${RACE_CODEMAP_RECALL}%`,
        `Found in ${PRE_EDIT_MS_TEXT} ms`,
        `${BLAST.dependents} callers + ${SUITE_COUNT} tests · ${HOOK_TOKENS} tok`,
        RACE_CODEMAP_RECALL,
        PALETTE.green,
        PALETTE.greenBorder,
        PALETTE.greenTint,
      ),
    ],
    `Swipe: ${AGENT_COUNT}-agent benchmark ->`,
  );
}

function buildLinkedInSlide02() {
  const rows = [
    {
      icon: ICONS.hermes,
      name: "Nous Hermes",
      cut: `-${HERMES_FIG.cutPct}%`,
      speed: `${HERMES_FIG.speedup}× faster`,
      proof: `${HERMES_DEFAULT_TOK} -> ${HERMES_CODEMAP_TOK} total tokens`,
      pct: HERMES_FIG.codemapPct,
    },
    {
      icon: ICONS.claude,
      name: "Claude Code",
      cut: `-${CLAUDE_FIG.cutPct}%`,
      speed: `-${CLAUDE_COST_CUT}% cost`,
      proof: `${CLAUDE.aggregate.default_turns} -> ${CLAUDE.aggregate.codemap_turns} turns · ${CLAUDE_RECALL}% recall`,
      pct: CLAUDE_FIG.codemapPct,
    },
    {
      icon: ICONS.codex,
      name: "OpenAI Codex",
      cut: `-${CODEX_FIG.cutPct}%`,
      speed: `${CODEX_FIG.speedup}× faster`,
      proof: `-${CODEX_BLAST_CUT}% tokens on Blast Radius`,
      pct: CODEX_FIG.codemapPct,
    },
    {
      icon: ICONS.antigravity,
      name: "Antigravity",
      cut: `-${AGY_FIG.cutPct}%`,
      speed: `${AGY_BLAST_SPEEDUP}× Blast`,
      proof: `${AGY_SPILLS} disk spills · ${AGY_RECALL}% recall`,
      pct: AGY_FIG.codemapPct,
    },
  ];

  return portraitShell(
    2,
    4,
    `${TOKEN_CUT_MIN}%–${TOKEN_CUT_MAX}% fewer tokens across ${AGENT_COUNT} agents.`,
    rows.map((r) =>
      container({
        style: {
          flex: 1,
          display: "flex",
          flexDirection: "column",
          justifyContent: "space-between",
          gap: 12,
          backgroundColor: PALETTE.card,
          border: `2px solid ${PALETTE.border}`,
          borderRadius: 20,
          paddingLeft: 28,
          paddingRight: 28,
          paddingTop: 22,
          paddingBottom: 22,
        },
        children: [
          container({
            style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
            children: [
              container({
                style: { display: "flex", alignItems: "center", gap: 14 },
                children: [
                  image({ src: r.icon, width: 38, height: 38 }),
                  text(r.name, {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 34,
                    fontWeight: 700,
                  }),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 12 },
                children: [
                  text(r.cut, {
                    color: PALETTE.brandBright,
                    fontFamily: DISPLAY,
                    fontSize: 42,
                    fontWeight: 700,
                    letterSpacing: "-0.03em",
                  }),
                  pill(r.speed, {
                    color: PALETTE.green,
                    bg: PALETTE.greenTint,
                    border: PALETTE.greenBorder,
                    fontSize: 21,
                    padX: 14,
                    padY: 6,
                  }),
                ],
              }),
            ],
          }),
          container({
            style: { display: "flex", flexDirection: "column", gap: 10 },
            children: [bar(100, PALETTE.barDef, 18), bar(r.pct, PALETTE.brand, 18)],
          }),
          text(r.proof, { color: PALETTE.muted, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
        ],
      }),
    ),
    "Swipe: automatic edit hooks ->",
    { titleSize: 44 },
  );
}

function buildLinkedInSlide03() {
  const hookCard = (
    stage: string,
    timing: string,
    title: string,
    sub: string,
    color: string,
    borderColor: string,
  ) =>
    container({
      style: {
        flex: 1,
        display: "flex",
        flexDirection: "column",
        justifyContent: "center",
        gap: 14,
        backgroundColor: PALETTE.card,
        border: `2px solid ${borderColor}`,
        borderRadius: 22,
        paddingLeft: 34,
        paddingRight: 34,
        paddingTop: 26,
        paddingBottom: 26,
      },
      children: [
        container({
          style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
          children: [
            text(stage, { color, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
            pill(timing, {
              color: PALETTE.ink,
              bg: PALETTE.cardInset,
              border: PALETTE.border,
              fontSize: 22,
              padX: 16,
              padY: 6,
            }),
          ],
        }),
        text(title, {
          color: PALETTE.ink,
          fontFamily: DISPLAY,
          fontSize: 40,
          fontWeight: 700,
          letterSpacing: "-0.025em",
        }),
        text(sub, { color: PALETTE.muted, fontFamily: MONO, fontSize: 24, fontWeight: 500 }),
      ],
    });

  return portraitShell(
    3,
    4,
    "Automatic guardrails on every edit.",
    [
      hookCard(
        "01 · SessionStart",
        `${SESSION_START_MS_TEXT} ms`,
        "PageRank repo map",
        "Top hubs, scripts & CODEOWNERS",
        PALETTE.ink,
        PALETTE.border,
      ),
      hookCard(
        "02 · PreToolUse",
        `${PRE_EDIT_MS_TEXT} ms · ${HOOK_TOKENS} tok`,
        "Pre-edit blast radius",
        "Callers, tests & .sql co-changes",
        PALETTE.brandBright,
        PALETTE.brandBorder,
      ),
      hookCard(
        "03 · PostToolUse",
        `${POST_EDIT_MS_TEXT} ms`,
        "Live architecture gate",
        "Cycles & layer rules",
        PALETTE.green,
        PALETTE.greenBorder,
      ),
    ],
    "Swipe: local setup ->",
  );
}

function buildLinkedInSlide04() {
  const tile = (label: string, value: string, accent = PALETTE.ink) =>
    container({
      style: {
        flex: 1,
        display: "flex",
        flexDirection: "column",
        justifyContent: "center",
        gap: 10,
        backgroundColor: PALETTE.card,
        border: `2px solid ${PALETTE.border}`,
        borderRadius: 20,
        paddingLeft: 28,
        paddingRight: 28,
        paddingTop: 24,
        paddingBottom: 24,
      },
      children: [
        text(label, {
          color: PALETTE.brandBright,
          fontFamily: MONO,
          fontSize: 21,
          fontWeight: 700,
        }),
        text(value, {
          color: accent,
          fontFamily: DISPLAY,
          fontSize: 32,
          fontWeight: 700,
          letterSpacing: "-0.02em",
        }),
      ],
    });

  return portraitShell(
    4,
    4,
    "One binary. Installs locally.",
    [
      container({
        style: { flex: 1, display: "flex", flexDirection: "column", gap: 20 },
        children: [
          container({
            style: { flex: 1, display: "flex", gap: 20 },
            children: [
              tile("LANGUAGES", "TS · JS · Rust · Py · Go · SQL"),
              tile("INDEX SPEED", `${FIRST_SYNC_MS_TEXT} ms cold · ${RESYNC_MS_TEXT} ms sync`),
            ],
          }),
          container({
            style: { flex: 1, display: "flex", gap: 20 },
            children: [
              tile(
                "HOOK LATENCY",
                `${PRE_EDIT_MS_TEXT} ms pre · ${POST_EDIT_MS_TEXT} ms post`,
                PALETTE.green,
              ),
              tile("PR CI GATE", "codemap diagnostics"),
            ],
          }),
        ],
      }),
      agentLogoRow("md"),
      container({
        style: {
          display: "flex",
          flexDirection: "column",
          gap: 14,
          backgroundColor: PALETTE.terminal,
          border: `2px solid ${PALETTE.brandBorder}`,
          borderRadius: 22,
          padding: 32,
        },
        children: [
          text("INSTALL", {
            color: PALETTE.brandBright,
            fontFamily: MONO,
            fontSize: 22,
            fontWeight: 700,
          }),
          text("$ brew install jmclaughlin724/tap/ast-codemap", {
            color: PALETTE.ink,
            fontFamily: MONO,
            fontSize: 25,
            fontWeight: 700,
          }),
          text("$ cargo install ast-codemap", {
            color: PALETTE.muted,
            fontFamily: MONO,
            fontSize: 25,
            fontWeight: 600,
          }),
          text("$ codemap init --local && codemap map", {
            color: PALETTE.green,
            fontFamily: MONO,
            fontSize: 25,
            fontWeight: 700,
          }),
        ],
      }),
    ],
    "jmclaughlin724.github.io/ast-codemap",
  );
}

/* -------------------------------------------------------------------------- */
/* Shared CTA End-Card Builders                                               */
/* -------------------------------------------------------------------------- */

function buildLandscapeCta(
  headline: string,
  metricsLine: string,
  commandLine = "$ brew install jmclaughlin724/tap/ast-codemap",
): ContainerNode {
  return container({
    style: {
      width: 1920,
      height: 1080,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "center",
      alignItems: "center",
      gap: 34,
      padding: 80,
    },
    children: [
      container({
        style: { display: "flex", alignItems: "center", gap: 20 },
        children: [
          image({ src: ICONS.logo, width: 76, height: 76 }),
          text("ast-codemap", {
            color: PALETTE.ink,
            fontFamily: DISPLAY,
            fontSize: 70,
            fontWeight: 700,
            letterSpacing: "-0.04em",
          }),
        ],
      }),
      text(headline, {
        color: PALETTE.ink,
        fontFamily: DISPLAY,
        fontSize: 52,
        fontWeight: 700,
        letterSpacing: "-0.03em",
      }),
      text(metricsLine, {
        color: PALETTE.brandBright,
        fontFamily: MONO,
        fontSize: 28,
        fontWeight: 700,
      }),
      container({
        style: {
          display: "flex",
          flexDirection: "column",
          gap: 12,
          backgroundColor: PALETTE.terminal,
          border: `2px solid ${PALETTE.brandBorder}`,
          borderRadius: 20,
          paddingLeft: 40,
          paddingRight: 40,
          paddingTop: 26,
          paddingBottom: 26,
        },
        children: [
          text(commandLine, {
            color: PALETTE.ink,
            fontFamily: MONO,
            fontSize: 30,
            fontWeight: 700,
          }),
          text("$ codemap init --local && codemap map", {
            color: PALETTE.green,
            fontFamily: MONO,
            fontSize: 30,
            fontWeight: 700,
          }),
        ],
      }),
      agentLogoRow("lg"),
    ],
  });
}

function buildSquareCta(
  headline: string,
  subline: string,
  cmd1: string,
  cmd2: string,
): ContainerNode {
  return container({
    style: {
      width: 1080,
      height: 1080,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "center",
      alignItems: "center",
      gap: 30,
      padding: 64,
    },
    children: [
      container({
        style: { display: "flex", alignItems: "center", gap: 16 },
        children: [
          image({ src: ICONS.logo, width: 64, height: 64 }),
          text("ast-codemap", {
            color: PALETTE.ink,
            fontFamily: DISPLAY,
            fontSize: 58,
            fontWeight: 700,
          }),
        ],
      }),
      text(headline, {
        color: PALETTE.ink,
        fontFamily: DISPLAY,
        fontSize: 44,
        fontWeight: 700,
        letterSpacing: "-0.03em",
      }),
      text(subline, {
        color: PALETTE.brandBright,
        fontFamily: MONO,
        fontSize: 24,
        fontWeight: 700,
      }),
      container({
        style: {
          display: "flex",
          flexDirection: "column",
          gap: 14,
          backgroundColor: PALETTE.terminal,
          border: `2px solid ${PALETTE.brandBorder}`,
          borderRadius: 18,
          padding: 30,
          width: "100%",
        },
        children: [
          text(cmd1, { color: PALETTE.ink, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
          text(cmd2, { color: PALETTE.green, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
        ],
      }),
      agentLogoRow("md"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 1: Split-Screen Agent Race (1920×1080, ~23.8s)                       */
/* -------------------------------------------------------------------------- */

function renderRaceFrame(tSim: number, phase: "race" | "cta"): ContainerNode {
  if (phase === "cta") {
    return buildLandscapeCta(
      `${RACE_CODEMAP_RECALL}% recall. ${RACE_SPEEDUP}× faster. -${RACE_TOKEN_CUT}% tokens.`,
      `${BLAST.dependents} / ${BLAST.dependents} callers · ${SUITE_COUNT} / ${SUITE_COUNT} tests · ${PRE_EDIT_MS_TEXT} ms hook`,
    );
  }
  const leftDone = tSim >= RACE_DEFAULT_SEC;
  const rightDone = tSim >= RACE_CODEMAP_SEC;
  const leftTime = Math.min(tSim, RACE_DEFAULT_SEC);
  const rightTime = Math.min(tSim, RACE_CODEMAP_SEC);
  const leftProg = leftTime / RACE_DEFAULT_SEC;
  const rightProg = rightTime / RACE_CODEMAP_SEC;
  const leftTok = Math.round(RACE_DEFAULT.total_tokens * leftProg);
  const rightTok = Math.round(RACE_CODEMAP.total_tokens * rightProg);
  const leftCost = (RACE_DEFAULT_COST * leftProg).toFixed(2);
  const rightCost = (RACE_CODEMAP_COST * rightProg).toFixed(2);

  const leftSteps = [
    {
      at: 0.03,
      line: `> Grep "Pipeline" -> ${BLAST.grep_false_positives} false hits`,
      color: PALETTE.amber,
    },
    {
      at: 0.17,
      line: `> Glob "*pipeline*test*" -> ${GLOB_SUITES} / ${SUITE_COUNT} tests`,
      color: PALETTE.red,
    },
    {
      at: 0.34,
      line: `> Read index.ts -> grep misses ${BLAST.grep_false_negatives} callers`,
      color: PALETTE.muted,
    },
    { at: 0.56, line: "> Grep workspace packages -> partial hits", color: PALETTE.muted },
    {
      at: 0.84,
      line: `> ${RACE_DEFAULT_CALLS} tool calls -> partial answer`,
      color: PALETTE.red,
    },
  ].filter((s) => leftProg >= s.at);

  const rightSteps = [
    {
      at: 0.05,
      line: `[SessionStart ${SESSION_START_MS_TEXT} ms] AST graph ready`,
      color: PALETTE.muted,
    },
    {
      at: 0.21,
      line: `> impact(Pipeline.ts) -> ${BLAST.dependents} callers (${IMPACT_MS_TEXT} ms)`,
      color: PALETTE.brandBright,
    },
    {
      at: 0.53,
      line: `> file_context -> ${SUITE_COUNT} test suites`,
      color: PALETTE.green,
    },
    {
      at: 0.83,
      line: `> Verified answer in ${RACE_CODEMAP_CALLS} calls`,
      color: PALETTE.green,
    },
  ].filter((s) => rightProg >= s.at);

  const pane = ({
    title,
    badge,
    borderColor,
    timeSec,
    tok,
    cost,
    calls,
    done,
    doneBanner,
    steps,
    accent,
  }: {
    title: string;
    badge: Node;
    borderColor: string;
    timeSec: number;
    tok: number;
    cost: string;
    calls: number;
    done: boolean;
    doneBanner: Node;
    steps: { at: number; line: string; color: string }[];
    accent: string;
  }) =>
    container({
      style: {
        display: "flex",
        flexDirection: "column",
        justifyContent: "space-between",
        flex: 1,
        backgroundColor: PALETTE.card,
        border: `2.5px solid ${borderColor}`,
        borderRadius: 22,
        padding: 30,
        gap: 20,
      },
      children: [
        container({
          style: {
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
            paddingBottom: 14,
            borderBottom: `1.5px solid ${PALETTE.border}`,
          },
          children: [
            text(title, { color: accent, fontFamily: MONO, fontSize: 23, fontWeight: 700 }),
            badge,
          ],
        }),
        container({
          style: { display: "flex", gap: 14 },
          children: [
            { l: "TIME", v: `${timeSec.toFixed(1)}s` },
            { l: "TOKENS", v: fmtTok(tok) },
            { l: "COST", v: `$${cost}` },
            { l: "CALLS", v: `${calls}` },
          ].map((k) =>
            container({
              style: {
                flex: 1,
                display: "flex",
                flexDirection: "column",
                gap: 4,
                backgroundColor: PALETTE.terminal,
                border: `1.5px solid ${PALETTE.borderSoft}`,
                borderRadius: 14,
                paddingLeft: 16,
                paddingRight: 16,
                paddingTop: 12,
                paddingBottom: 12,
              },
              children: [
                text(k.l, { color: PALETTE.dim, fontFamily: MONO, fontSize: 18, fontWeight: 700 }),
                text(k.v, { color: PALETTE.ink, fontFamily: MONO, fontSize: 34, fontWeight: 700 }),
              ],
            }),
          ),
        }),
        bar(
          (tok / RACE_DEFAULT.total_tokens) * 100,
          done && accent === PALETTE.brandBright
            ? PALETTE.green
            : accent === PALETTE.brandBright
              ? PALETTE.brand
              : PALETTE.amber,
          16,
        ),
        container({
          style: {
            display: "flex",
            flexDirection: "column",
            gap: 16,
            flex: 1,
            backgroundColor: PALETTE.terminal,
            border: `1.5px solid ${PALETTE.borderSoft}`,
            borderRadius: 16,
            padding: 26,
          },
          children: steps
            .slice(-5)
            .map((s) =>
              text(s.line, { color: s.color, fontFamily: MONO, fontSize: 24, fontWeight: 600 }),
            ),
        }),
        doneBanner,
      ],
    });

  const leftBanner = leftDone
    ? container({
        style: {
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          backgroundColor: PALETTE.redTint,
          border: `2px solid ${PALETTE.redBorder}`,
          borderRadius: 16,
          padding: 22,
        },
        children: [
          text(
            `${RACE_DEFAULT_SEC.toFixed(1)}s · ${RACE_DEFAULT.turns} turns · ${RACE_DEFAULT_CALLS} calls`,
            {
              color: PALETTE.ink,
              fontFamily: DISPLAY,
              fontSize: 28,
              fontWeight: 700,
            },
          ),
          text(`${RACE_DEFAULT_RECALL}% RECALL`, {
            color: PALETTE.red,
            fontFamily: MONO,
            fontSize: 24,
            fontWeight: 700,
          }),
        ],
      })
    : container({
        style: {
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          backgroundColor: PALETTE.cardInset,
          border: `1.5px solid ${PALETTE.border}`,
          borderRadius: 16,
          padding: 22,
        },
        children: [
          text("Grepping workspace imports...", {
            color: PALETTE.amber,
            fontFamily: MONO,
            fontSize: 23,
            fontWeight: 600,
          }),
          text("RUNNING", {
            color: PALETTE.amber,
            fontFamily: MONO,
            fontSize: 21,
            fontWeight: 700,
          }),
        ],
      });

  const rightBanner = rightDone
    ? container({
        style: {
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          backgroundColor: PALETTE.greenTint,
          border: `2px solid ${PALETTE.greenBorder}`,
          borderRadius: 16,
          padding: 22,
        },
        children: [
          text(
            `${RACE_CODEMAP_SEC.toFixed(1)}s (${RACE_SPEEDUP}× faster) · ${BLAST.dependents} callers + ${SUITE_COUNT} tests`,
            {
              color: PALETTE.ink,
              fontFamily: DISPLAY,
              fontSize: 28,
              fontWeight: 700,
            },
          ),
          text(`${RACE_CODEMAP_RECALL}% RECALL`, {
            color: PALETTE.green,
            fontFamily: MONO,
            fontSize: 24,
            fontWeight: 700,
          }),
        ],
      })
    : container({
        style: {
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          backgroundColor: PALETTE.brandTint,
          border: `1.5px solid ${PALETTE.brandBorder}`,
          borderRadius: 16,
          padding: 22,
        },
        children: [
          text("Querying local SQLite AST graph...", {
            color: PALETTE.brandBright,
            fontFamily: MONO,
            fontSize: 23,
            fontWeight: 600,
          }),
          text("RUNNING", {
            color: PALETTE.brandBright,
            fontFamily: MONO,
            fontSize: 21,
            fontWeight: 700,
          }),
        ],
      });

  return container({
    style: {
      width: 1920,
      height: 1080,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 42,
      paddingBottom: 38,
      gap: 22,
    },
    children: [
      cardHeader("Blast radius & tests for Pipeline.ts", { titleSize: 48 }),
      container({
        style: { display: "flex", gap: 28, flex: 1 },
        children: [
          pane({
            title: "WITHOUT AST-CODEMAP",
            badge: pill(leftDone ? `${RACE_DEFAULT_RECALL}% RECALL` : "GREPPING", {
              color: leftDone ? PALETTE.red : PALETTE.amber,
              bg: leftDone ? PALETTE.redTint : PALETTE.amberTint,
              border: leftDone ? PALETTE.redBorder : PALETTE.amberBorder,
              fontSize: 20,
            }),
            borderColor: leftDone ? PALETTE.redBorder : PALETTE.border,
            timeSec: leftTime,
            tok: leftTok,
            cost: leftCost,
            calls: Math.min(
              RACE_DEFAULT_CALLS,
              Math.max(1, Math.ceil(leftProg * RACE_DEFAULT_CALLS)),
            ),
            done: leftDone,
            doneBanner: leftBanner,
            steps: leftSteps,
            accent: PALETTE.muted,
          }),
          pane({
            title: "WITH AST-CODEMAP",
            badge: pill(rightDone ? `${RACE_CODEMAP_RECALL}% RECALL` : "INDEX READY", {
              color: rightDone ? PALETTE.green : PALETTE.brandBright,
              bg: rightDone ? PALETTE.greenTint : PALETTE.brandTint,
              border: rightDone ? PALETTE.greenBorder : PALETTE.brandBorder,
              fontSize: 20,
            }),
            borderColor: rightDone ? PALETTE.greenBorder : PALETTE.brandBorder,
            timeSec: rightTime,
            tok: rightTok,
            cost: rightCost,
            calls: Math.min(RACE_CODEMAP_CALLS, Math.ceil(rightProg * RACE_CODEMAP_CALLS)),
            done: rightDone,
            doneBanner: rightBanner,
            steps: rightSteps,
            accent: PALETTE.brandBright,
          }),
        ],
      }),
      cardFooter(null, "jmclaughlin724.github.io/ast-codemap", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 2: Fluid Lifecycle Guardrails (1080×1080 Square, ~18s)               */
/* -------------------------------------------------------------------------- */

function renderGuardrailFluidFrame(t: number): ContainerNode {
  if (t >= 14.8) {
    return buildSquareCta(
      "Automatic guardrails on every edit.",
      `PreToolUse ${PRE_EDIT_MS_TEXT} ms · PostToolUse ${POST_EDIT_MS_TEXT} ms`,
      "$ brew install jmclaughlin724/tap/ast-codemap",
      "$ codemap init --local && codemap map",
    );
  }

  const s1Lines = [
    { at: 0.3, text: `Indexed ${IMPORT_EDGES} import edges · PageRank ready`, color: PALETTE.ink },
    { at: 1.4, text: `Hubs: ${TOP_HUB_NAMES} · CODEOWNERS`, color: PALETTE.brandBright },
  ].filter((l) => t >= l.at);

  const s2Lines = [
    {
      at: 3.9,
      text: `Blast radius: ${BLAST.dependents} callers (${BLAST.deeper_dependents} indirect)`,
      color: PALETTE.brandBright,
    },
    { at: 5.1, text: `Tests: ${SUITE_COUNT} suites`, color: PALETTE.green },
  ].filter((l) => t >= l.at);

  const isFixing = t >= 11.8;
  const s3Lines = isFixing
    ? [
        { at: 11.8, text: "- use crate::cli::Args;  // denied", color: PALETTE.red },
        { at: 12.6, text: "+ use crate::repo::Config;  // allowed", color: PALETTE.green },
      ].filter((l) => t >= l.at)
    : [
        { at: 8.3, text: "VIOLATION: src/graph.rs -> src/cli.rs", color: PALETTE.red },
        { at: 9.6, text: "import type edges skipped -> fixing", color: PALETTE.amber },
      ].filter((l) => t >= l.at);

  const s1Ms = (SESSION_START_MS * easeOut(t / 2.2)).toFixed(0);
  const s2Ms = (PRE_EDIT_MS * easeOut((t - 3.6) / 1.8)).toFixed(1);
  const s3Ms = (POST_EDIT_MS * easeOut((t - 8.0) / 1.5)).toFixed(1);

  type ToneKey = "brand" | "green" | "red" | "dim";
  const stageCards: {
    visible: boolean;
    title: string;
    titleColor: string;
    badge: string;
    badgeTone: ToneKey;
    lines: { text: string; color: string }[];
    border: string;
  }[] = [
    {
      visible: true,
      title: "01 · SessionStart",
      titleColor: PALETTE.ink,
      badge: `${s1Ms} ms`,
      badgeTone: "brand",
      lines: s1Lines,
      border: t < 3.6 ? PALETTE.brandBorder : PALETTE.border,
    },
    {
      visible: t >= 3.6,
      title: "02 · PreToolUse",
      titleColor: PALETTE.brandBright,
      badge: t >= 3.6 ? `${s2Ms} ms · ${HOOK_TOKENS} tok` : "WAITING",
      badgeTone: t >= 3.6 ? "brand" : "dim",
      lines: s2Lines,
      border: t >= 3.6 && t < 8.0 ? PALETTE.brandBorder : PALETTE.border,
    },
    {
      visible: t >= 8.0,
      title: isFixing ? "03 · PostToolUse (Auto-Fixed)" : "03 · PostToolUse",
      titleColor: isFixing ? PALETTE.green : PALETTE.red,
      badge: t < 8.0 ? "WAITING" : isFixing ? "FIXED" : `${s3Ms} ms · CAUGHT`,
      badgeTone: t < 8.0 ? "dim" : isFixing ? "green" : "red",
      lines: s3Lines,
      border: t < 8.0 ? PALETTE.borderSoft : isFixing ? PALETTE.greenBorder : PALETTE.redBorder,
    },
  ];

  const toneMap: Record<ToneKey, { color: string; bg: string; border: string }> = {
    brand: { color: PALETTE.brandBright, bg: PALETTE.brandTint, border: PALETTE.brandBorder },
    green: { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder },
    red: { color: PALETTE.red, bg: PALETTE.redTint, border: PALETTE.redBorder },
    dim: { color: PALETTE.dim, bg: PALETTE.cardInset, border: PALETTE.border },
  };

  return container({
    style: {
      width: 1080,
      height: 1080,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      padding: 48,
      gap: 22,
    },
    children: [
      cardHeader("Guardrails on every edit", { titleSize: 48, compactLogo: true }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 20, flex: 1 },
        children: stageCards.map((st) =>
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              gap: 14,
              backgroundColor: st.visible ? PALETTE.card : PALETTE.terminal,
              border: `2px solid ${st.border}`,
              borderRadius: 18,
              padding: 26,
              opacity: st.visible ? 1 : 0.4,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text(st.title, {
                    color: st.visible ? st.titleColor : PALETTE.dim,
                    fontFamily: MONO,
                    fontSize: 24,
                    fontWeight: 700,
                  }),
                  pill(st.badge, { ...toneMap[st.badgeTone], fontSize: 21 }),
                ],
              }),
              container({
                style: {
                  flex: 1,
                  display: "flex",
                  flexDirection: "column",
                  justifyContent: "center",
                  gap: 10,
                  backgroundColor: PALETTE.terminal,
                  borderRadius: 12,
                  paddingLeft: 20,
                  paddingRight: 20,
                },
                children: st.visible
                  ? st.lines.map((l) =>
                      text(l.text, {
                        color: l.color,
                        fontFamily: MONO,
                        fontSize: 22,
                        fontWeight: 600,
                      }),
                    )
                  : [
                      text("Waiting for next agent hook...", {
                        color: PALETTE.dim,
                        fontFamily: MONO,
                        fontSize: 22,
                      }),
                    ],
              }),
            ],
          }),
        ),
      }),
      cardFooter(null, "ast-codemap", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 3: Zero-Touch 15s Agent Self-Install (1920×1080, ~15.5s)             */
/* -------------------------------------------------------------------------- */

function renderZeroTouchFrame(t: number): ContainerNode {
  if (t >= 12.5) {
    return buildLandscapeCta(
      `Install & index your repo in ${FIRST_SYNC_MS_TEXT} ms.`,
      `${FIRST_SYNC_MS_TEXT} ms cold index · ${RESYNC_MS_TEXT} ms sync · ${PAGERANK_MS_TEXT} ms PageRank`,
    );
  }

  const installCmd = "$ brew install jmclaughlin724/tap/ast-codemap";
  const typedLen = Math.min(
    installCmd.length,
    Math.round(installCmd.length * clamp(t / 1.8, 0, 1)),
  );
  const idxProg = easeOut((t - 3.6) / 3.2);
  const edgesDone = Math.round(WIDGETS.corpus.import_edges * idxProg);
  const msDone = Math.round(FIRST_SYNC_MS * idxProg);

  const hubs = TOP_HUBS.filter((_hub, index) => t >= 8.2 + index * 0.7);

  return container({
    style: {
      width: 1920,
      height: 1080,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 42,
      paddingBottom: 38,
      gap: 22,
    },
    children: [
      cardHeader(`Install & index a monorepo in ${FIRST_SYNC_MS_TEXT} ms`, { titleSize: 52 }),
      container({
        style: {
          flex: 1,
          display: "flex",
          flexDirection: "column",
          backgroundColor: PALETTE.terminal,
          border: `2px solid ${PALETTE.brandBorder}`,
          borderRadius: 22,
          overflow: "hidden",
        },
        children: [
          windowDots(
            "~/src/facebook/react",
            pill(t >= 7.2 ? `READY · ${FIRST_SYNC_MS_TEXT} ms` : "INDEXING", {
              color: t >= 7.2 ? PALETTE.green : PALETTE.brandBright,
              bg: t >= 7.2 ? PALETTE.greenTint : PALETTE.brandTint,
              border: t >= 7.2 ? PALETTE.greenBorder : PALETTE.brandBorder,
              fontSize: 20,
            }),
            22,
          ),
          container({
            style: { flex: 1, display: "flex", flexDirection: "column", gap: 22, padding: 34 },
            children: [
              container({
                style: { display: "flex", flexDirection: "column", gap: 10 },
                children: [
                  text(installCmd.slice(0, typedLen) + (t < 1.9 ? "_" : ""), {
                    color: PALETTE.ink,
                    fontFamily: MONO,
                    fontSize: 30,
                    fontWeight: 700,
                  }),
                  ...(t >= 2.1
                    ? [
                        text("[ok] Installed codemap", {
                          color: PALETTE.green,
                          fontFamily: MONO,
                          fontSize: 24,
                          fontWeight: 600,
                        }),
                      ]
                    : []),
                ],
              }),
              ...(t >= 3.4
                ? [
                    container({
                      style: {
                        display: "flex",
                        flexDirection: "column",
                        gap: 16,
                        backgroundColor: PALETTE.card,
                        border: `1.5px solid ${PALETTE.border}`,
                        borderRadius: 16,
                        padding: 26,
                      },
                      children: [
                        container({
                          style: {
                            display: "flex",
                            justifyContent: "space-between",
                            alignItems: "center",
                          },
                          children: [
                            text("$ codemap init --local && codemap index --full", {
                              color: PALETTE.ink,
                              fontFamily: MONO,
                              fontSize: 26,
                              fontWeight: 700,
                            }),
                            text(`${fmtComma(edgesDone)} import edges · ${msDone} ms`, {
                              color: idxProg >= 0.99 ? PALETTE.green : PALETTE.brandBright,
                              fontFamily: MONO,
                              fontSize: 24,
                              fontWeight: 700,
                            }),
                          ],
                        }),
                        bar(idxProg * 100, idxProg >= 0.99 ? PALETTE.green : PALETTE.brand, 18),
                      ],
                    }),
                  ]
                : []),
              ...(t >= 7.8
                ? [
                    container({
                      style: {
                        flex: 1,
                        display: "flex",
                        flexDirection: "column",
                        gap: 14,
                        backgroundColor: PALETTE.card,
                        border: `2px solid ${PALETTE.brandBorder}`,
                        borderRadius: 16,
                        padding: 26,
                      },
                      children: [
                        container({
                          style: {
                            display: "flex",
                            justifyContent: "space-between",
                            alignItems: "center",
                          },
                          children: [
                            text("$ codemap map --focus react-compiler/src", {
                              color: PALETTE.brandBright,
                              fontFamily: MONO,
                              fontSize: 26,
                              fontWeight: 700,
                            }),
                            pill(`${MAP_MS_TEXT} ms · ${MAP_TOKEN_RATIO}× smaller`, {
                              color: PALETTE.green,
                              bg: PALETTE.greenTint,
                              border: PALETTE.greenBorder,
                              fontSize: 21,
                            }),
                          ],
                        }),
                        ...hubs.map((h) =>
                          container({
                            style: { display: "flex", alignItems: "center", gap: 22 },
                            children: [
                              text(h.rank, {
                                color: PALETTE.brandBright,
                                fontFamily: MONO,
                                fontSize: 24,
                                fontWeight: 700,
                                width: 52,
                              }),
                              text(h.file, {
                                color: PALETTE.ink,
                                fontFamily: MONO,
                                fontSize: 25,
                                fontWeight: 700,
                                flex: 1,
                              }),
                              text(h.deps, {
                                color: PALETTE.green,
                                fontFamily: MONO,
                                fontSize: 24,
                                fontWeight: 700,
                              }),
                            ],
                          }),
                        ),
                      ],
                    }),
                  ]
                : []),
            ],
          }),
        ],
      }),
      cardFooter(null, "github.com/jmclaughlin724/ast-codemap", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 4: 4-Agent Battle Royale 2×2 Race (1920×1080, ~18.5s)                */
/* -------------------------------------------------------------------------- */

function renderBattleRoyaleFrame(t: number): ContainerNode {
  if (t >= 15.5) {
    return buildLandscapeCta(
      `Every coding agent saves ${TOKEN_CUT_MIN}%–${TOKEN_CUT_MAX}% tokens.`,
      `${TOKEN_CUT_MIN}%–${TOKEN_CUT_MAX}% fewer tokens · up to ${SPEEDUP_MAX}× faster · ${GRADED_RECALL_MIN}% recall`,
    );
  }

  interface BattleAgent {
    name: string;
    icon: string;
    defTok: number;
    cmTok: number;
    redPct: number;
    speed: string;
    cmFinishAt: number;
    defFinishAt: number;
    extra: string;
  }
  const agents: [BattleAgent, BattleAgent, BattleAgent, BattleAgent] = [
    {
      name: "Nous Hermes",
      icon: ICONS.hermes,
      defTok: HERMES.aggregate.default_total_tokens,
      cmTok: HERMES.aggregate.codemap_total_tokens,
      redPct: HERMES_FIG.cutPct,
      speed: `${HERMES_FIG.speedup}× faster`,
      cmFinishAt: 11.2 / HERMES_FIG.speedRatio,
      defFinishAt: 11.2,
      extra: `${HERMES_DEFAULT_TOK} -> ${HERMES_CODEMAP_TOK} tok · Symbol ${HERMES_SYMBOL_SPEEDUP}× faster`,
    },
    {
      name: "Claude Code",
      icon: ICONS.claude,
      defTok: CLAUDE.aggregate.default_total_tokens,
      cmTok: CLAUDE.aggregate.codemap_total_tokens,
      redPct: CLAUDE_FIG.cutPct,
      speed: `${CLAUDE_FIG.speedup}× faster`,
      cmFinishAt: 11.0 / CLAUDE_FIG.speedRatio,
      defFinishAt: 11.0,
      extra: `${CLAUDE.aggregate.default_turns} -> ${CLAUDE.aggregate.codemap_turns} turns · -${CLAUDE_COST_CUT}% cost · ${CLAUDE_RECALL}% recall`,
    },
    {
      name: "OpenAI Codex",
      icon: ICONS.codex,
      defTok: CODEX.aggregate.default_total_tokens,
      cmTok: CODEX.aggregate.codemap_total_tokens,
      redPct: CODEX_FIG.cutPct,
      speed: `${CODEX_FIG.speedup}× faster`,
      cmFinishAt: 11.1 / CODEX_FIG.speedRatio,
      defFinishAt: 11.1,
      extra: `Blast Radius: ${CODEX_BLAST_DEFAULT_TOK} -> ${CODEX_BLAST_CODEMAP_TOK} (-${CODEX_BLAST_CUT}% · ${CODEX_BLAST_SPEEDUP}×)`,
    },
    {
      name: "Antigravity",
      icon: ICONS.antigravity,
      defTok: AGY.aggregate.default_total_tokens,
      cmTok: AGY.aggregate.codemap_total_tokens,
      redPct: AGY_FIG.cutPct,
      speed: `${AGY_FIG.speedup}× faster`,
      cmFinishAt: 11.4 / AGY_FIG.speedRatio,
      defFinishAt: 11.4,
      extra: `Blast -${AGY_BLAST_CUT}% (${AGY_BLAST_SPEEDUP}×) · ${AGY_SPILLS} spills · ${AGY_RECALL}% recall`,
    },
  ];

  const quad = (a: {
    name: string;
    icon: string;
    defTok: number;
    cmTok: number;
    redPct: number;
    speed: string;
    cmFinishAt: number;
    defFinishAt: number;
    extra: string;
  }) => {
    const defP = easeOut(t / a.defFinishAt);
    const cmP = easeOut(t / a.cmFinishAt);
    const cmDone = t >= a.cmFinishAt;
    const defDone = t >= a.defFinishAt;
    const curDef = Math.round(a.defTok * defP);
    const curCm = Math.round(a.cmTok * cmP);

    return container({
      style: {
        flex: 1,
        display: "flex",
        flexDirection: "column",
        justifyContent: "space-between",
        gap: 18,
        backgroundColor: PALETTE.card,
        border: `2.5px solid ${cmDone ? PALETTE.brandBorder : PALETTE.border}`,
        borderRadius: 22,
        padding: 30,
      },
      children: [
        container({
          style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
          children: [
            container({
              style: { display: "flex", alignItems: "center", gap: 14 },
              children: [
                image({ src: a.icon, width: 42, height: 42 }),
                text(a.name, {
                  color: PALETTE.ink,
                  fontFamily: DISPLAY,
                  fontSize: 36,
                  fontWeight: 700,
                }),
              ],
            }),
            cmDone
              ? container({
                  style: { display: "flex", alignItems: "center", gap: 12 },
                  children: [
                    text(`-${a.redPct}%`, {
                      color: PALETTE.brandBright,
                      fontFamily: DISPLAY,
                      fontSize: 44,
                      fontWeight: 700,
                    }),
                    pill(a.speed, {
                      color: PALETTE.green,
                      bg: PALETTE.greenTint,
                      border: PALETTE.greenBorder,
                      fontSize: 21,
                    }),
                  ],
                })
              : pill("RACING...", {
                  color: PALETTE.amber,
                  bg: PALETTE.amberTint,
                  border: PALETTE.amberBorder,
                  fontSize: 21,
                }),
          ],
        }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 14 },
          children: [
            container({
              style: { display: "flex", flexDirection: "column", gap: 8 },
              children: [
                container({
                  style: { display: "flex", justifyContent: "space-between" },
                  children: [
                    text(defDone ? "WITHOUT (DONE)" : "WITHOUT (GREPPING...)", {
                      color: defDone ? PALETTE.muted : PALETTE.amber,
                      fontFamily: MONO,
                      fontSize: 21,
                      fontWeight: 700,
                    }),
                    text(`${fmtTok(curDef)} tok`, {
                      color: PALETTE.muted,
                      fontFamily: MONO,
                      fontSize: 23,
                      fontWeight: 700,
                    }),
                  ],
                }),
                bar((curDef / a.defTok) * 100, defDone ? PALETTE.barDef : PALETTE.amber, 18),
              ],
            }),
            container({
              style: { display: "flex", flexDirection: "column", gap: 8 },
              children: [
                container({
                  style: { display: "flex", justifyContent: "space-between" },
                  children: [
                    text(cmDone ? "WITH AST-CODEMAP (DONE)" : "WITH AST-CODEMAP", {
                      color: cmDone ? PALETTE.green : PALETTE.brandBright,
                      fontFamily: MONO,
                      fontSize: 21,
                      fontWeight: 700,
                    }),
                    text(`${fmtTok(curCm)} tok`, {
                      color: PALETTE.ink,
                      fontFamily: MONO,
                      fontSize: 23,
                      fontWeight: 700,
                    }),
                  ],
                }),
                bar((curCm / a.defTok) * 100, cmDone ? PALETTE.green : PALETTE.brand, 18),
              ],
            }),
          ],
        }),
        text(a.extra, {
          color: cmDone ? PALETTE.ink : PALETTE.dim,
          fontFamily: MONO,
          fontSize: 22,
          fontWeight: 600,
        }),
      ],
    });
  };

  return container({
    style: {
      width: 1920,
      height: 1080,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 42,
      paddingBottom: 38,
      gap: 22,
    },
    children: [
      cardHeader(`${AGENT_COUNT} coding agents: Default vs. ast-codemap`, { titleSize: 50 }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 24, flex: 1 },
        children: [
          container({
            style: { display: "flex", gap: 28, flex: 1 },
            children: [quad(agents[0]), quad(agents[1])],
          }),
          container({
            style: { display: "flex", gap: 28, flex: 1 },
            children: [quad(agents[2]), quad(agents[3])],
          }),
        ],
      }),
      cardFooter(null, "jmclaughlin724.github.io/ast-codemap/benchmarks", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 5: Polyglot .sql + sqlx + go:embed Co-Change (1920×1080, ~17s)       */
/* -------------------------------------------------------------------------- */

function renderPolyglotSqlFrame(t: number): ContainerNode {
  if (t >= 14.0) {
    return buildLandscapeCta(
      "Catch cross-language & .sql blast radius live.",
      "SQL AST · sqlx · //go:embed · git co-changes",
    );
  }

  const edges = [
    { at: 5.5, tag: "[sqlx]", color: PALETTE.green, file: "src/db/users.rs" },
    { at: 6.8, tag: "[include]", color: PALETTE.green, file: "src/migrations.rs" },
    { at: 8.1, tag: "[go:embed]", color: PALETTE.blue, file: "internal/store/embed.go" },
    {
      at: 10.7,
      tag: "[tests]",
      color: PALETTE.brandBright,
      file: "users_integration.rs · store_test.go",
    },
  ].filter((e) => t >= e.at);

  return container({
    style: {
      width: 1920,
      height: 1080,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 42,
      paddingBottom: 38,
      gap: 22,
    },
    children: [
      cardHeader("Cross-language SQL & git co-changes", { titleSize: 50 }),
      container({
        style: { display: "flex", gap: 28, flex: 1 },
        children: [
          container({
            style: { flex: 0.92, display: "flex", flexDirection: "column", gap: 22 },
            children: [
              container({
                style: {
                  flex: 1,
                  display: "flex",
                  flexDirection: "column",
                  backgroundColor: PALETTE.terminal,
                  border: `2px solid ${PALETTE.border}`,
                  borderRadius: 20,
                  overflow: "hidden",
                },
                children: [
                  windowDots("db/002_active_users.sql", pill("PostgreSQL", { fontSize: 19 }), 22),
                  container({
                    style: {
                      flex: 1,
                      display: "flex",
                      flexDirection: "column",
                      justifyContent: "center",
                      gap: 14,
                      padding: 30,
                    },
                    children: [
                      text("CREATE OR REPLACE VIEW active_users AS", {
                        color: PALETTE.ink,
                        fontFamily: MONO,
                        fontSize: 23,
                        fontWeight: 600,
                      }),
                      text("- SELECT id, legacy_tier FROM users", {
                        color: t >= 0.8 ? PALETTE.red : PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 23,
                        fontWeight: 700,
                      }),
                      ...(t >= 1.5
                        ? [
                            text("+ SELECT id, plan_tier FROM users", {
                              color: PALETTE.green,
                              fontFamily: MONO,
                              fontSize: 23,
                              fontWeight: 700,
                            }),
                          ]
                        : []),
                      text("  WHERE deleted_at IS NULL;", {
                        color: PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 23,
                      }),
                    ],
                  }),
                ],
              }),
              container({
                style: {
                  display: "flex",
                  flexDirection: "column",
                  gap: 14,
                  backgroundColor: t >= 2.6 ? PALETTE.redTint : PALETTE.card,
                  border: `2px solid ${t >= 2.6 ? PALETTE.redBorder : PALETTE.border}`,
                  borderRadius: 20,
                  padding: 28,
                },
                children: [
                  container({
                    style: {
                      display: "flex",
                      justifyContent: "space-between",
                      alignItems: "center",
                    },
                    children: [
                      text("DEFAULT GREP", {
                        color: PALETTE.red,
                        fontFamily: MONO,
                        fontSize: 23,
                        fontWeight: 700,
                      }),
                      pill(
                        t >= 2.6
                          ? `${COUPLING.grep_pairs} / ${COUPLING.pairs} PAIRS FOUND`
                          : "SCANNING...",
                        {
                          color: PALETTE.red,
                          bg: PALETTE.redTint,
                          border: PALETTE.redBorder,
                          fontSize: 21,
                        },
                      ),
                    ],
                  }),
                  text('> Grep "active_users" src/', {
                    color: PALETTE.ink,
                    fontFamily: MONO,
                    fontSize: 23,
                    fontWeight: 600,
                  }),
                ],
              }),
            ],
          }),
          container({
            style: {
              flex: 1.08,
              display: "flex",
              flexDirection: "column",
              backgroundColor: PALETTE.terminal,
              border: `2.5px solid ${t >= 4.5 ? PALETTE.brandBorder : PALETTE.border}`,
              borderRadius: 20,
              overflow: "hidden",
            },
            children: [
              windowDots(
                "codemap impact 002_active_users.sql",
                pill(
                  t >= 10.7
                    ? `${COUPLING.found_pairs}/${COUPLING.pairs} PAIRS · ${OWNERSHIP_MS_TEXT} ms`
                    : "RESOLVING...",
                  {
                    color: t >= 10.7 ? PALETTE.green : PALETTE.brandBright,
                    bg: t >= 10.7 ? PALETTE.greenTint : PALETTE.brandTint,
                    border: t >= 10.7 ? PALETTE.greenBorder : PALETTE.brandBorder,
                    fontSize: 20,
                  },
                ),
                22,
              ),
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", gap: 16, padding: 28 },
                children: edges.map((e) =>
                  container({
                    style: {
                      flex: 1,
                      display: "flex",
                      alignItems: "center",
                      gap: 18,
                      backgroundColor: PALETTE.card,
                      border: `1.5px solid ${PALETTE.border}`,
                      borderRadius: 14,
                      paddingLeft: 24,
                      paddingRight: 24,
                    },
                    children: [
                      text(e.tag, {
                        color: e.color,
                        fontFamily: MONO,
                        fontSize: 23,
                        fontWeight: 700,
                        width: 170,
                      }),
                      text(e.file, {
                        color: PALETTE.ink,
                        fontFamily: MONO,
                        fontSize: 24,
                        fontWeight: 700,
                      }),
                    ],
                  }),
                ),
              }),
            ],
          }),
        ],
      }),
      cardFooter(
        `${COUPLING.found_pairs}/${COUPLING.pairs} .ts <-> .sql pairs caught in ${OWNERSHIP_MS_TEXT} ms`,
        "github.com/jmclaughlin724/ast-codemap",
        22,
      ),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 6: 155× PageRank Context Crush (1080×1080 Square, ~16s)              */
/* -------------------------------------------------------------------------- */

function renderContextCrushFrame(t: number): ContainerNode {
  if (t >= 13.0) {
    return buildSquareCta(
      `${MAP_TOKEN_RATIO}× smaller context. ${HUB_COUNT}/${HUB_COUNT} hubs.`,
      `${MAP_DEFAULT_TOK} -> ${MAP_CODEMAP_TOK} tokens in ${MAP_MS_TEXT} ms`,
      "$ brew install jmclaughlin724/tap/ast-codemap",
      "$ codemap init --local && codemap map",
    );
  }

  const rawP = easeOut(t / 4.2);
  const rawTok = Math.round(MAP_PAYLOAD.default_tokens_o200k * rawP);
  const cmP = easeOut((t - 5.2) / 3.0);
  const cmTok = Math.round(MAP_PAYLOAD.codemap_tokens_o200k * cmP);

  return container({
    style: {
      width: 1080,
      height: 1080,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      padding: 50,
      gap: 24,
    },
    children: [
      cardHeader(
        `${MAP_PAYLOAD.file_count} files: ${MAP_DEFAULT_TOK} -> ${MAP_CODEMAP_TOK} tokens`,
        {
          titleSize: 48,
          compactLogo: true,
        },
      ),
      container({
        style: { display: "flex", flexDirection: "column", gap: 24, flex: 1 },
        children: [
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              gap: 16,
              backgroundColor: PALETTE.card,
              border: `2.5px solid ${t >= 3.6 ? PALETTE.redBorder : PALETTE.border}`,
              borderRadius: 22,
              padding: 32,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("DEFAULT · READ + GLOB", {
                    color: PALETTE.muted,
                    fontFamily: MONO,
                    fontSize: 22,
                    fontWeight: 700,
                  }),
                  pill(
                    t >= 3.6 ? `${HUBS.glob_true_positives} / ${HUB_COUNT} HUBS` : "READING...",
                    {
                      color: PALETTE.red,
                      bg: PALETTE.redTint,
                      border: PALETTE.redBorder,
                      fontSize: 21,
                    },
                  ),
                ],
              }),
              text(`${fmtComma(rawTok)} tokens`, {
                color: PALETTE.red,
                fontFamily: DISPLAY,
                fontSize: 64,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
              bar(rawP * 100, PALETTE.red, 24),
              text(`${MAP_DEFAULT_MB} MB raw source · misses ${HUBS_MISSED_BY_GLOB} core hubs`, {
                color: PALETTE.muted,
                fontFamily: MONO,
                fontSize: 22,
                fontWeight: 600,
              }),
            ],
          }),
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              gap: 16,
              backgroundColor: PALETTE.card,
              border: `2.5px solid ${t >= 5.2 ? PALETTE.brandBorder : PALETTE.borderSoft}`,
              borderRadius: 22,
              padding: 32,
              opacity: t >= 5.0 ? 1 : 0.35,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("AST-CODEMAP · PAGERANK", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 22,
                    fontWeight: 700,
                  }),
                  pill(
                    t >= 8.2
                      ? `${MAP_TOKEN_RATIO}× SMALLER · ${HUB_COUNT}/${HUB_COUNT}`
                      : `${PAGERANK_MS_TEXT} ms...`,
                    {
                      color: PALETTE.green,
                      bg: PALETTE.greenTint,
                      border: PALETTE.greenBorder,
                      fontSize: 21,
                    },
                  ),
                ],
              }),
              text(`${fmtComma(cmTok)} tokens`, {
                color: PALETTE.green,
                fontFamily: DISPLAY,
                fontSize: 64,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
              bar(Math.max(3, (cmTok / MAP_PAYLOAD.default_tokens_o200k) * 100), PALETTE.green, 24),
              text(`${MAP_CODEMAP_KB} KB stripped signatures · ${HUB_COUNT} / ${HUB_COUNT} hubs`, {
                color: PALETTE.ink,
                fontFamily: MONO,
                fontSize: 22,
                fontWeight: 600,
              }),
            ],
          }),
        ],
      }),
      cardFooter(null, "ast-codemap", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 7: Vertical 9:16 Short #1 — "Grep Is Lying" (1080×1920, ~19s)        */
/* -------------------------------------------------------------------------- */

function renderVerticalShortGrepLie(t: number): ContainerNode {
  if (t >= 15.6) {
    return container({
      style: {
        width: 1080,
        height: 1920,
        backgroundColor: PALETTE.bg,
        display: "flex",
        flexDirection: "column",
        justifyContent: "center",
        alignItems: "center",
        gap: 44,
        padding: 72,
      },
      children: [
        container({
          style: { display: "flex", alignItems: "center", gap: 22 },
          children: [
            image({ src: ICONS.logo, width: 84, height: 84 }),
            text("ast-codemap", {
              color: PALETTE.ink,
              fontFamily: DISPLAY,
              fontSize: 74,
              fontWeight: 700,
              letterSpacing: "-0.04em",
            }),
          ],
        }),
        text(`${RACE_CODEMAP_RECALL}% recall in ${PRE_EDIT_MS_TEXT} ms.`, {
          color: PALETTE.ink,
          fontFamily: DISPLAY,
          fontSize: 52,
          fontWeight: 700,
          letterSpacing: "-0.03em",
          lineHeight: 1.05,
        }),
        container({
          style: {
            display: "flex",
            flexDirection: "column",
            gap: 18,
            width: "100%",
            backgroundColor: PALETTE.terminal,
            border: `2.5px solid ${PALETTE.brandBorder}`,
            borderRadius: 24,
            padding: 38,
          },
          children: [
            text("$ brew install jmclaughlin724/tap/ast-codemap", {
              color: PALETTE.ink,
              fontFamily: MONO,
              fontSize: 26,
              fontWeight: 700,
            }),
            text("$ codemap init --local && codemap map", {
              color: PALETTE.green,
              fontFamily: MONO,
              fontSize: 26,
              fontWeight: 700,
            }),
          ],
        }),
        agentLogoRow("md"),
        text("github.com/jmclaughlin724/ast-codemap", {
          color: PALETTE.muted,
          fontFamily: MONO,
          fontSize: 28,
          fontWeight: 600,
        }),
      ],
    });
  }

  const grepP = easeOut((t - 2.2) / 3.0);
  const cmP = easeOut((t - 8.6) / 3.0);
  const foundGrep = Math.round(BLAST.grep_true_positives * grepP);
  const foundCm = Math.round(BLAST.dependents * cmP);
  const testsCm = Math.round(SUITE_COUNT * cmP);

  return container({
    style: {
      width: 1080,
      height: 1920,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 60,
      paddingRight: 60,
      paddingTop: 100,
      paddingBottom: 100,
      gap: 36,
    },
    children: [
      container({
        style: { display: "flex", flexDirection: "column", gap: 22 },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 12 },
            children: [
              image({ src: ICONS.logo, width: 44, height: 44 }),
              text("ast-codemap", {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: 32,
                fontWeight: 700,
              }),
            ],
          }),
          text("Grep is lying to your agent.", {
            color: PALETTE.ink,
            fontFamily: DISPLAY,
            fontSize: 56,
            fontWeight: 700,
            letterSpacing: "-0.035em",
            lineHeight: 1.04,
          }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 32, flex: 1 },
        children: [
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              gap: 18,
              backgroundColor: PALETTE.card,
              border: `2.5px solid ${t >= 2.2 ? PALETTE.redBorder : PALETTE.border}`,
              borderRadius: 26,
              padding: 40,
              opacity: t >= 1.8 ? 1 : 0.3,
            },
            children: [
              text('DEFAULT · GREP "Pipeline"', {
                color: PALETTE.red,
                fontFamily: MONO,
                fontSize: 26,
                fontWeight: 700,
              }),
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "baseline" },
                children: [
                  text(`${foundGrep} / ${BLAST.dependents} callers`, {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 68,
                    fontWeight: 700,
                  }),
                  text(`${GREP_RECALL}%`, {
                    color: PALETTE.red,
                    fontFamily: MONO,
                    fontSize: 44,
                    fontWeight: 700,
                  }),
                ],
              }),
              bar((foundGrep / BLAST.dependents) * 100, PALETTE.red, 24),
              text(`Glob tests: ${GLOB_SUITES} / ${SUITE_COUNT} real suites`, {
                color: PALETTE.amber,
                fontFamily: MONO,
                fontSize: 28,
                fontWeight: 700,
              }),
            ],
          }),
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              gap: 18,
              backgroundColor: PALETTE.card,
              border: `2.5px solid ${t >= 8.5 ? PALETTE.brandBorder : PALETTE.borderSoft}`,
              borderRadius: 26,
              padding: 40,
              opacity: t >= 8.2 ? 1 : 0.25,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("AST-CODEMAP · RUST AST", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 26,
                    fontWeight: 700,
                  }),
                  pill(`${PRE_EDIT_MS_TEXT} ms · ${HOOK_TOKENS} tok`, {
                    color: PALETTE.green,
                    bg: PALETTE.greenTint,
                    border: PALETTE.greenBorder,
                    fontSize: 23,
                  }),
                ],
              }),
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "baseline" },
                children: [
                  text(`${foundCm} / ${BLAST.dependents} callers`, {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 68,
                    fontWeight: 700,
                  }),
                  text(`${Math.round((foundCm / BLAST.dependents) * 100)}%`, {
                    color: PALETTE.green,
                    fontFamily: MONO,
                    fontSize: 44,
                    fontWeight: 700,
                  }),
                ],
              }),
              bar((foundCm / BLAST.dependents) * 100, PALETTE.brand, 24),
              text(`Covering tests: ${testsCm} / ${SUITE_COUNT} suites`, {
                color: PALETTE.green,
                fontFamily: MONO,
                fontSize: 28,
                fontWeight: 700,
              }),
              ...(t >= 12.2
                ? [
                    container({
                      style: {
                        display: "flex",
                        justifyContent: "center",
                        backgroundColor: PALETTE.greenTint,
                        border: `2px solid ${PALETTE.greenBorder}`,
                        borderRadius: 16,
                        padding: 22,
                      },
                      children: [
                        text(
                          `Opus: ${RACE_SPEEDUP}× faster · -${CLAUDE_COST_CUT}% cost · ${RACE_CODEMAP_RECALL}% recall`,
                          {
                            color: PALETTE.ink,
                            fontFamily: MONO,
                            fontSize: 25,
                            fontWeight: 700,
                          },
                        ),
                      ],
                    }),
                  ]
                : []),
            ],
          }),
        ],
      }),
      cardFooter(null, "ast-codemap", 26),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 8: Vertical 9:16 Short #2 — "155× Compression" (1080×1920, ~17s)     */
/* -------------------------------------------------------------------------- */

function renderVerticalShort155x(t: number): ContainerNode {
  if (t >= 14.0) {
    return container({
      style: {
        width: 1080,
        height: 1920,
        backgroundColor: PALETTE.bg,
        display: "flex",
        flexDirection: "column",
        justifyContent: "center",
        alignItems: "center",
        gap: 44,
        padding: 72,
      },
      children: [
        container({
          style: { display: "flex", alignItems: "center", gap: 22 },
          children: [
            image({ src: ICONS.logo, width: 84, height: 84 }),
            text("ast-codemap", {
              color: PALETTE.ink,
              fontFamily: DISPLAY,
              fontSize: 74,
              fontWeight: 700,
            }),
          ],
        }),
        text(`${MAP_TOKEN_RATIO}× smaller maps. -${TOKEN_CUT_MAX}% tokens.`, {
          color: PALETTE.ink,
          fontFamily: DISPLAY,
          fontSize: 46,
          fontWeight: 700,
          letterSpacing: "-0.03em",
          lineHeight: 1.05,
        }),
        container({
          style: {
            display: "flex",
            flexDirection: "column",
            gap: 18,
            width: "100%",
            backgroundColor: PALETTE.terminal,
            border: `2.5px solid ${PALETTE.brandBorder}`,
            borderRadius: 24,
            padding: 38,
          },
          children: [
            text("$ brew install jmclaughlin724/tap/ast-codemap", {
              color: PALETTE.ink,
              fontFamily: MONO,
              fontSize: 26,
              fontWeight: 700,
            }),
            text("$ codemap init --local && codemap map", {
              color: PALETTE.green,
              fontFamily: MONO,
              fontSize: 26,
              fontWeight: 700,
            }),
          ],
        }),
        agentLogoRow("md"),
        text("jmclaughlin724.github.io/ast-codemap", {
          color: PALETTE.brandBright,
          fontFamily: MONO,
          fontSize: 28,
          fontWeight: 600,
        }),
      ],
    });
  }

  const crushP = easeOut((t - 2.0) / 4.0);
  const curTok = Math.round(
    MAP_PAYLOAD.default_tokens_o200k -
      (MAP_PAYLOAD.default_tokens_o200k - MAP_PAYLOAD.codemap_tokens_o200k) * crushP,
  );
  const barPct = Math.max(3, (curTok / MAP_PAYLOAD.default_tokens_o200k) * 100);
  const agents = [
    {
      at: 8.5,
      icon: ICONS.hermes,
      name: "Nous Hermes",
      delta: `-${HERMES_FIG.cutPct}% · ${HERMES_FIG.speedup}×`,
      pct: HERMES_FIG.codemapPct,
    },
    {
      at: 9.4,
      icon: ICONS.claude,
      name: "Claude Code",
      delta: `-${CLAUDE_FIG.cutPct}% · -${CLAUDE_COST_CUT}% $`,
      pct: CLAUDE_FIG.codemapPct,
    },
    {
      at: 10.3,
      icon: ICONS.codex,
      name: "OpenAI Codex",
      delta: `-${CODEX_FIG.cutPct}% · ${CODEX_FIG.speedup}×`,
      pct: CODEX_FIG.codemapPct,
    },
    {
      at: 11.2,
      icon: ICONS.antigravity,
      name: "Antigravity",
      delta: `-${AGY_FIG.cutPct}% · ${AGY_SPILLS} spills`,
      pct: AGY_FIG.codemapPct,
    },
  ].filter((a) => t >= a.at);

  return container({
    style: {
      width: 1080,
      height: 1920,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 60,
      paddingRight: 60,
      paddingTop: 100,
      paddingBottom: 100,
      gap: 34,
    },
    children: [
      container({
        style: { display: "flex", flexDirection: "column", gap: 22 },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 12 },
            children: [
              image({ src: ICONS.logo, width: 44, height: 44 }),
              text("ast-codemap", {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: 32,
                fontWeight: 700,
              }),
            ],
          }),
          text(`${MAP_PAYLOAD.file_count} files -> ${MAP_CODEMAP_TOK_EXACT} tokens.`, {
            color: PALETTE.ink,
            fontFamily: DISPLAY,
            fontSize: 56,
            fontWeight: 700,
            letterSpacing: "-0.035em",
            lineHeight: 1.04,
          }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 28, flex: 1 },
        children: [
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              gap: 22,
              backgroundColor: PALETTE.card,
              border: `2.5px solid ${crushP > 0.9 ? PALETTE.greenBorder : PALETTE.brandBorder}`,
              borderRadius: 26,
              padding: 40,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text(`PAGERANK MAP (${MAP_MS_TEXT} ms)`, {
                    color: PALETTE.muted,
                    fontFamily: MONO,
                    fontSize: 24,
                    fontWeight: 700,
                  }),
                  pill(crushP > 0.9 ? `${MAP_TOKEN_RATIO}× SMALLER` : "COMPRESSING", {
                    color: crushP > 0.9 ? PALETTE.green : PALETTE.brandBright,
                    bg: crushP > 0.9 ? PALETTE.greenTint : PALETTE.brandTint,
                    border: crushP > 0.9 ? PALETTE.greenBorder : PALETTE.brandBorder,
                    fontSize: 23,
                  }),
                ],
              }),
              text(`${fmtComma(curTok)} tokens`, {
                color: crushP > 0.9 ? PALETTE.green : PALETTE.brandBright,
                fontFamily: DISPLAY,
                fontSize: 82,
                fontWeight: 700,
                letterSpacing: "-0.04em",
              }),
              bar(barPct, crushP > 0.9 ? PALETTE.green : PALETTE.brand, 26),
              text(
                `${MAP_DEFAULT_MB} MB -> ${MAP_CODEMAP_KB} KB · ${HUB_COUNT} / ${HUB_COUNT} core hubs`,
                {
                  color: PALETTE.ink,
                  fontFamily: MONO,
                  fontSize: 25,
                  fontWeight: 600,
                },
              ),
            ],
          }),
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              gap: 22,
              backgroundColor: PALETTE.card,
              border: `2px solid ${PALETTE.border}`,
              borderRadius: 26,
              padding: 38,
            },
            children: [
              text("HEADLESS AGENT SAVINGS", {
                color: PALETTE.brandBright,
                fontFamily: MONO,
                fontSize: 24,
                fontWeight: 700,
              }),
              ...agents.map((a) =>
                container({
                  style: { display: "flex", flexDirection: "column", gap: 10 },
                  children: [
                    container({
                      style: {
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                      },
                      children: [
                        container({
                          style: { display: "flex", alignItems: "center", gap: 14 },
                          children: [
                            image({ src: a.icon, width: 34, height: 34 }),
                            text(a.name, {
                              color: PALETTE.ink,
                              fontFamily: DISPLAY,
                              fontSize: 32,
                              fontWeight: 700,
                            }),
                          ],
                        }),
                        pill(a.delta, { fontSize: 22, padX: 16, padY: 6 }),
                      ],
                    }),
                    bar(a.pct, PALETTE.brand, 14),
                  ],
                }),
              ),
            ],
          }),
        ],
      }),
      cardFooter(null, "ast-codemap", 26),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* Video & GIF Encoding Pipelines                                             */
/* -------------------------------------------------------------------------- */

interface SlideFrame {
  node: ContainerNode;
  duration: number;
}

async function encodeSlidesToMp4({
  fonts,
  width,
  height,
  frames,
  outPath,
}: {
  fonts: FontLoader[];
  width: number;
  height: number;
  frames: SlideFrame[];
  outPath: string;
}): Promise<void> {
  const workDir = mkdtempSync(join(tmpdir(), "codemap-vid-"));
  try {
    const rendered = await Promise.all(
      frames.map(async (f, i) => {
        const pngPath = join(workDir, `frame_${String(i).padStart(4, "0")}.png`);
        const buf = await render(f.node, { fonts, format: "png", width, height });
        writeFileSync(pngPath, buf);
        return { pngPath, duration: f.duration };
      }),
    );
    const concatLines = ["ffconcat version 1.0"];
    for (const item of rendered) {
      concatLines.push(`file '${item.pngPath}'`);
      concatLines.push(`duration ${String(item.duration)}`);
    }
    const lastPath = join(workDir, `frame_${String(frames.length - 1).padStart(4, "0")}.png`);
    concatLines.push(`file '${lastPath}'`);

    const concatPath = join(workDir, "list.txt");
    writeFileSync(concatPath, concatLines.join("\n") + "\n", "utf8");

    execFileSync(
      "ffmpeg",
      [
        "-y",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
        concatPath,
        "-r",
        "24",
        "-c:v",
        "libx264",
        "-preset",
        "medium",
        "-crf",
        "20",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
        outPath,
      ],
      { stdio: ["ignore", "ignore", "pipe"] },
    );
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
}

function encodeMp4ToGif(mp4Path: string, gifPath: string, width: number): void {
  execFileSync(
    "ffmpeg",
    [
      "-y",
      "-i",
      mp4Path,
      "-vf",
      `fps=10,scale=${width}:-1:flags=lanczos,split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle`,
      "-loop",
      "0",
      gifPath,
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
}

function sampleTimeline(
  totalSec: number,
  stepSec: number,
  holdLastSec: number,
  buildFn: (t: number) => ContainerNode,
): SlideFrame[] {
  const frames: SlideFrame[] = [];
  const count = Math.floor(totalSec / stepSec);
  for (let i = 0; i <= count; i++) {
    const t = Math.min(totalSec, +(i * stepSec).toFixed(3));
    frames.push({ node: buildFn(t), duration: i === count ? holdLastSec : stepSec });
  }
  return frames;
}

async function main() {
  mkdirSync(IMG_DIR, { recursive: true });
  mkdirSync(VID_DIR, { recursive: true });
  mkdirSync(GIF_DIR, { recursive: true });

  console.log("Loading Hanken Grotesk & IBM Plex Mono fonts via takumi-js...");
  const fonts = await googleFonts([
    { name: "Hanken Grotesk", weight: [400, 500, 600, 700] },
    { name: "IBM Plex Mono", weight: [400, 500, 600, 700] },
  ]);

  const imageSpecs = [
    {
      file: "01-anatomy-missed-blast-radius.png",
      width: 1600,
      height: 900,
      node: buildCard01Anatomy(),
    },
    {
      file: "02-headless-4-agent-scorecard.png",
      width: 1600,
      height: 900,
      node: buildCard02Scorecard(),
    },
    {
      file: "03-codemap-vs-lsp-grep-rag.png",
      width: 1600,
      height: 900,
      node: buildCard03DecisionMatrix(),
    },
    {
      file: "04-ecosystem-architecture.png",
      width: 1600,
      height: 900,
      node: buildCard04Ecosystem(),
    },
    {
      file: "05-terminal-shot-pretooluse-hook.png",
      width: 1600,
      height: 900,
      node: buildCard05PreToolUseShot(),
    },
    {
      file: "06-terminal-shot-sql-cross-lang.png",
      width: 1600,
      height: 900,
      node: buildCard06SqlCrossLangShot(),
    },
    {
      file: "07-terminal-shot-boundaries-toml.png",
      width: 1600,
      height: 900,
      node: buildCard07BoundariesShot(),
    },
    { file: "linkedin-slide-01-hook.png", width: 1080, height: 1350, node: buildLinkedInSlide01() },
    {
      file: "linkedin-slide-02-react-proof.png",
      width: 1080,
      height: 1350,
      node: buildLinkedInSlide02(),
    },
    {
      file: "linkedin-slide-03-guardrails.png",
      width: 1080,
      height: 1350,
      node: buildLinkedInSlide03(),
    },
    {
      file: "linkedin-slide-04-local-rollout.png",
      width: 1080,
      height: 1350,
      node: buildLinkedInSlide04(),
    },
  ];

  const imageManifest = await Promise.all(
    imageSpecs.map(async (spec) => {
      const buf = await render(spec.node, {
        fonts,
        format: "png",
        width: spec.width,
        height: spec.height,
      });
      const outPath = join(IMG_DIR, spec.file);
      writeFileSync(outPath, buf);
      console.log(
        `✓ PNG ${spec.file} (${String(spec.width)}×${String(spec.height)}, ${(buf.length / 1024).toFixed(1)} KB)`,
      );
      return {
        file: `images/${spec.file}`,
        width: spec.width,
        height: spec.height,
        bytes: buf.length,
      };
    }),
  );

  const raceFrames: SlideFrame[] = [];
  for (let i = 0; i <= 72; i++) {
    raceFrames.push({
      node: renderRaceFrame((i / 72) * RACE_DEFAULT_SEC, "race"),
      duration: i === 72 ? 2.2 : 0.25,
    });
  }
  raceFrames.push({ node: renderRaceFrame(RACE_DEFAULT_SEC, "cta"), duration: 3.6 });

  const videoSpecs = [
    {
      file: "agent-race-react-1080p.mp4",
      gif: { file: "agent-race-react.gif", width: 1040 },
      publicMedia: true,
      width: 1920,
      height: 1080,
      duration_s: 23.8,
      frames: raceFrames,
    },
    {
      file: "lifecycle-guardrails-square.mp4",
      gif: { file: "lifecycle-guardrails-square.gif", width: 760 },
      publicMedia: true,
      width: 1080,
      height: 1080,
      duration_s: 18.0,
      frames: [
        ...sampleTimeline(14.5, 0.35, 0.35, renderGuardrailFluidFrame),
        { node: renderGuardrailFluidFrame(15.0), duration: 3.2 },
      ],
    },
    {
      file: "zero-touch-install-1080p.mp4",
      gif: { file: "zero-touch-install.gif", width: 1040 },
      publicMedia: false,
      width: 1920,
      height: 1080,
      duration_s: 15.5,
      frames: [
        ...sampleTimeline(12.2, 0.3, 0.3, renderZeroTouchFrame),
        { node: renderZeroTouchFrame(13.0), duration: 3.0 },
      ],
    },
    {
      file: "four-agent-battle-royale-1080p.mp4",
      gif: { file: "four-agent-battle-royale.gif", width: 1040 },
      publicMedia: true,
      width: 1920,
      height: 1080,
      duration_s: 18.5,
      frames: [
        ...sampleTimeline(12.6, 0.3, 2.7, renderBattleRoyaleFrame),
        { node: renderBattleRoyaleFrame(16.0), duration: 3.2 },
      ],
    },
    {
      file: "polyglot-sql-cochange-1080p.mp4",
      gif: { file: "polyglot-sql-cochange.gif", width: 1040 },
      publicMedia: true,
      width: 1920,
      height: 1080,
      duration_s: 17.0,
      frames: [
        ...sampleTimeline(12.0, 0.35, 1.8, renderPolyglotSqlFrame),
        { node: renderPolyglotSqlFrame(14.5), duration: 3.2 },
      ],
    },
    {
      file: "pagerank-context-crush-square.mp4",
      gif: { file: "pagerank-context-crush-square.gif", width: 760 },
      publicMedia: true,
      width: 1080,
      height: 1080,
      duration_s: 16.0,
      frames: [
        ...sampleTimeline(11.0, 0.3, 1.8, renderContextCrushFrame),
        { node: renderContextCrushFrame(13.5), duration: 3.2 },
      ],
    },
    {
      file: "vertical-short-grep-lie-9x16.mp4",
      gif: null,
      publicMedia: false,
      width: 1080,
      height: 1920,
      duration_s: 19.0,
      frames: [
        ...sampleTimeline(14.0, 0.35, 1.6, renderVerticalShortGrepLie),
        { node: renderVerticalShortGrepLie(16.0), duration: 3.4 },
      ],
    },
    {
      file: "vertical-short-155x-context-9x16.mp4",
      gif: null,
      publicMedia: false,
      width: 1080,
      height: 1920,
      duration_s: 17.0,
      frames: [
        ...sampleTimeline(12.4, 0.35, 1.4, renderVerticalShort155x),
        { node: renderVerticalShort155x(14.5), duration: 3.2 },
      ],
    },
  ];

  const videoManifest: {
    file: string;
    width: number;
    height: number;
    fps: number;
    duration_s: number;
    bytes: number;
  }[] = [];
  const gifManifest: { file: string; width: number; bytes: number }[] = [];

  async function renderVideos(idx: number): Promise<void> {
    const spec = videoSpecs[idx];
    if (!spec) return;
    const outPath = join(VID_DIR, spec.file);
    console.log(`Rendering ${String(spec.frames.length)} keyframes -> ${spec.file}...`);
    await encodeSlidesToMp4({
      fonts,
      width: spec.width,
      height: spec.height,
      frames: spec.frames,
      outPath,
    });
    const bytes = statSync(outPath).size;
    videoManifest.push({
      file: `videos/${spec.file}`,
      width: spec.width,
      height: spec.height,
      fps: 24,
      duration_s: spec.duration_s,
      bytes,
    });
    console.log(
      `✓ MP4 ${spec.file} (${String(spec.width)}×${String(spec.height)}, ${(bytes / 1024).toFixed(1)} KB)`,
    );

    if (spec.gif) {
      const gifPath = join(GIF_DIR, spec.gif.file);
      encodeMp4ToGif(outPath, gifPath, spec.gif.width);
      const gifBytes = statSync(gifPath).size;
      gifManifest.push({ file: `gifs/${spec.gif.file}`, width: spec.gif.width, bytes: gifBytes });
      console.log(
        `✓ GIF ${spec.gif.file} (${String(spec.gif.width)}px wide, ${(gifBytes / 1024).toFixed(1)} KB)`,
      );
    }
    return renderVideos(idx + 1);
  }
  await renderVideos(0);

  const manifest: MarketingManifest = {
    version: CRATE_VERSION,
    benchmarks_sha256: BENCH_SHA256,
    images: imageManifest,
    videos: videoManifest,
    gifs: gifManifest,
  };
  writeFileSync(MANIFEST_PATH, JSON.stringify(manifest, null, 2) + "\n", "utf8");
  console.log(`✓ Wrote ${MANIFEST_PATH}`);

  const publicMediaDir = join(REPO_ROOT, "public", "media");
  mkdirSync(publicMediaDir, { recursive: true });
  const publicVideos = videoSpecs.filter((spec) => spec.publicMedia);
  for (const spec of publicVideos) {
    copyFileSync(join(VID_DIR, spec.file), join(publicMediaDir, spec.file));
  }
  console.log(`✓ Synced ${publicVideos.length} MP4 videos to ${publicMediaDir}`);
}

main().catch((err: unknown) => {
  console.error(err);
  process.exit(1);
});
