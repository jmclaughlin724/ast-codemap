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
import { join } from "node:path";
import { render } from "takumi-js";
import type { ContainerNode, FontLoader, Node } from "takumi-js";
import { container, googleFonts, image, text } from "takumi-js/helpers";
import { PALETTE, agentLogoRow, bar } from "./image-theme.ts";
import type { LogoRowDims } from "./image-theme.ts";
import { COUNT, PERCENT, SHARE, TOKEN_COUNT } from "../components/scripts/format.ts";
import {
  DISPLAY,
  FONT_FAMILIES,
  MONO,
  REPO_ROOT,
  readBenchReport,
  readOracleReport,
  readPluginVersion,
  readVisualWidgets,
} from "./generated-inputs.mts";
import {
  benchAgent,
  benchComparison,
  benchRun,
  bestBaseline,
  gradedByOracle,
  hubName,
  measured,
  measuredAgents,
  microMedianMs,
  oracleRecallPct,
} from "./measurement-lookups.ts";
import type {
  AgentBenchSummary,
  MarketingGif,
  MarketingManifest,
  MarketingVideo,
  RunMetrics,
} from "./report-types.ts";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(
    `Marketing generator must execute from a .mts module, got ${import.meta.filename}`,
  );
}

const IMG_DIR = join(REPO_ROOT, "marketing", "assets", "images");
const VID_DIR = join(REPO_ROOT, "marketing", "assets", "videos");
const GIF_DIR = join(REPO_ROOT, "marketing", "assets", "gifs");
const MANIFEST_PATH = join(REPO_ROOT, "marketing", "assets", "manifest.json");

const CRATE_VERSION = readPluginVersion();
const BENCH_INPUT = readBenchReport();
const BENCH = BENCH_INPUT.report;
const BENCH_SHA256 = BENCH_INPUT.sha256;
const WIDGETS = readVisualWidgets();
const ORACLE = readOracleReport();

/* -------------------------------------------------------------------------- */
/* Every figure the visuals show, read or computed once from the three files  */
/* -------------------------------------------------------------------------- */

interface AgentFigures {
  /** The report's display name. */
  name: string;
  icon: Uint8Array;
  defaultTokens: number;
  codemapTokens: number;
  /** `aggregate.total_reduction_pct`, rounded. */
  cutPct: number;
  /** Default wall time over codemap wall time. */
  speedRatio: number;
  speedup: string;
  /** Codemap total tokens as a percent of default total tokens. */
  codemapPct: number;
  /** Total tokens and turns, default against codemap. */
  proof: string;
}

function agentFigures(agent: AgentBenchSummary): AgentFigures {
  const totals = agent.aggregate;
  const speedRatio = totals.default_duration_ms / totals.codemap_duration_ms;
  return {
    name: agent.name,
    icon: readFileSync(join(REPO_ROOT, `public${agent.logo}`)),
    defaultTokens: totals.default_total_tokens,
    codemapTokens: totals.codemap_total_tokens,
    cutPct: Math.round(totals.total_reduction_pct),
    speedRatio,
    speedup: speedRatio.toFixed(1),
    codemapPct: (totals.codemap_total_tokens / totals.default_total_tokens) * 100,
    proof: `${TOKEN_COUNT.format(totals.default_total_tokens)} -> ${TOKEN_COUNT.format(totals.codemap_total_tokens)} tok · ${totals.default_turns} -> ${totals.codemap_turns} turns`,
  };
}

/* Every agent the report holds, the largest token cut first. */
const AGENTS = measuredAgents(BENCH).toSorted(
  (a, b) => b.aggregate.total_reduction_pct - a.aggregate.total_reduction_pct,
);
const AGENT_COUNT = AGENTS.length;
const AGENT_FIGS = AGENTS.map((agent) => agentFigures(agent));
const TOKEN_CUT_MIN = Math.min(...AGENT_FIGS.map((fig) => fig.cutPct));
const TOKEN_CUT_MAX = Math.max(...AGENT_FIGS.map((fig) => fig.cutPct));
const SPEEDUP_MAX = Math.max(...AGENT_FIGS.map((fig) => fig.speedRatio)).toFixed(1);
/* The lowest codemap-mode answer recall, shown only when the oracle graded every agent's runs. */
const GRADED_RECALL_MIN = AGENTS.every((agent) => gradedByOracle(agent))
  ? Math.min(
      ...AGENTS.map((agent) =>
        measured(agent.aggregate.codemap_avg_recall_pct, `${agent.id} codemap_avg_recall_pct`),
      ),
    )
  : undefined;

/* Claude Code's runs, which the split-screen race replays. */
const CLAUDE = benchAgent(BENCH, "claude");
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

const RACE_DEFAULT = benchRun(CLAUDE, "blast_radius", "default");
const RACE_CODEMAP = benchRun(CLAUDE, "blast_radius", "codemap");
const RACE_DEFAULT_SEC = RACE_DEFAULT.duration_ms / 1000;
const RACE_CODEMAP_SEC = RACE_CODEMAP.duration_ms / 1000;
const RACE_DEFAULT_CALLS = measured(RACE_DEFAULT.tool_calls, "claude blast_radius default calls");
const RACE_CODEMAP_CALLS = measured(RACE_CODEMAP.tool_calls, "claude blast_radius codemap calls");
/* Each run's answer recall, shown only when the oracle graded the run. */
const RACE_DEFAULT_RECALL = oracleRecallPct(RACE_DEFAULT);
const RACE_CODEMAP_RECALL = oracleRecallPct(RACE_CODEMAP);
const RACE_SPEEDUP = (RACE_DEFAULT.duration_ms / RACE_CODEMAP.duration_ms).toFixed(1);
const RACE_TOKEN_CUT = Math.round(
  measured(
    benchComparison(CLAUDE, "blast_radius").total_reduction_pct,
    "claude blast_radius total_reduction_pct",
  ),
);

/* What the pre-edit hook injects for the blast-radius file, against the grep output. */
const BLAST_PAYLOAD = BENCH.payloads.blast_radius;
const HOOK_TOKENS = BLAST_PAYLOAD.codemap_tokens_o200k;
const BLAST_GREP_TOK = `${(BLAST_PAYLOAD.default_tokens_o200k / 1000).toFixed(1)}k`;
const BLAST_TOKEN_RATIO = Math.round(
  BLAST_PAYLOAD.default_tokens_o200k / BLAST_PAYLOAD.codemap_tokens_o200k,
);

/* The focused package map, against reading the package's source. */
const MAP_PAYLOAD = BENCH.payloads.package_map;
const MAP_DEFAULT_TOK = TOKEN_COUNT.format(MAP_PAYLOAD.default_tokens_o200k);
const MAP_CODEMAP_TOK = `${(MAP_PAYLOAD.codemap_tokens_o200k / 1000).toFixed(1)}k`;
const MAP_CODEMAP_TOK_EXACT = COUNT.format(MAP_PAYLOAD.codemap_tokens_o200k);
const MAP_TOKEN_RATIO = Math.round(
  MAP_PAYLOAD.default_tokens_o200k / MAP_PAYLOAD.codemap_tokens_o200k,
);
const MAP_DEFAULT_MB = (MAP_PAYLOAD.default_bytes / 1_000_000).toFixed(2);
const MAP_CODEMAP_KB = (MAP_PAYLOAD.codemap_bytes / 1000).toFixed(1);

const IMPORT_EDGES = COUNT.format(WIDGETS.corpus.import_edges);
const INDEX_MIB = (WIDGETS.corpus.index_db_bytes / (1024 * 1024)).toFixed(1);

/*
 * codemap's answers and the best default search's answers for the blast-radius file, graded
 * against the oracle: TypeScript's import graph decides the dependents and Jest's own test lists
 * decide which dependents are tests.
 */
const ORACLE_NAME = `TypeScript ${ORACLE.typescript_version} import graph + Jest test lists`;
const DEPENDENTS = ORACLE.transitive_dependents.codemap;
const DEPENDENTS_RECALL = measured(DEPENDENTS.recall, "transitive_dependents codemap recall");
const DEPENDENTS_PRECISION = measured(
  DEPENDENTS.precision,
  "transitive_dependents codemap precision",
);
const DEPENDENTS_FOUND = `${DEPENDENTS.true_positives} / ${DEPENDENTS.oracle_count}`;
const DEPENDENTS_GREP = bestBaseline(
  ORACLE.transitive_dependents.baselines,
  "transitive_dependents",
);
const DEPENDENTS_GREP_RECALL = measured(
  DEPENDENTS_GREP.recall,
  "transitive_dependents baseline recall",
);
const DEPENDENTS_GREP_PRECISION = measured(
  DEPENDENTS_GREP.precision,
  "transitive_dependents baseline precision",
);
const DEPENDENTS_GREP_FOUND = `${DEPENDENTS_GREP.true_positives} / ${DEPENDENTS_GREP.oracle_count}`;
const DIRECT = ORACLE.direct_importers.codemap;

const TESTS = ORACLE.covering_tests.codemap;
const TESTS_RECALL = measured(TESTS.recall, "covering_tests codemap recall");
const TESTS_FOUND = `${TESTS.true_positives} / ${TESTS.oracle_count}`;
const TESTS_SEARCH = bestBaseline(ORACLE.covering_tests.baselines, "covering_tests");
const TESTS_SEARCH_RECALL = measured(TESTS_SEARCH.recall, "covering_tests baseline recall");
const TESTS_SEARCH_FOUND = `${TESTS_SEARCH.true_positives} / ${TESTS_SEARCH.oracle_count}`;

/*
 * codemap's top-ranked files under the focus against the oracle's files with the most importers,
 * and the one file-name search against the same files.
 */
const HUB_RANKING = ORACLE.hubs.codemap;
const HUBS_FOUND = `${HUB_RANKING.true_positives} / ${HUB_RANKING.oracle_count}`;
const HUBS_AGREEMENT = measured(HUB_RANKING.recall, "hubs codemap recall");
const HUB_SEARCH = bestBaseline(ORACLE.hubs.baselines, "hubs");
const HUB_SEARCH_FOUND = `${HUB_SEARCH.true_positives} / ${HUB_SEARCH.oracle_count}`;
const HUB_SEARCH_RECALL = measured(HUB_SEARCH.recall, "hubs baseline recall");
const HUB_SEARCH_MISSED = HUB_SEARCH.false_negatives;
const MAP_MS_TEXT = String(Math.round(WIDGETS.hubs.map_ms));
const TOP_HUBS = ORACLE.hubs.rows.slice(0, 4).map((hub, index) => ({
  rank: `#${index + 1}`,
  file: hubName(ORACLE.hubs, hub.path),
  deps: `${hub.codemap_importers} importers`,
}));
const TOP_HUB_NAMES = TOP_HUBS.slice(0, 2)
  .map((hub) => hub.file)
  .join(" · ");

const COUPLING = WIDGETS.coupling;
const OWNERSHIP_MS_TEXT = COUPLING.ownership_ms.toFixed(1);
const COUPLING_GREP_PCT = Math.round(COUPLING.grep_recall_pct);
const STRONGEST_PAIR_TEXT = `${COUPLING.strongest_pair.a} <-> ${COUPLING.strongest_pair.b}`;
const STRONGEST_DEGREE_TEXT = `${COUPLING.strongest_pair.degree}% · ${COUPLING.strongest_pair.shared_revisions} of ${COUPLING.strongest_pair.average_revisions} revisions`;

const PRE_EDIT_MS = microMedianMs(WIDGETS, "hooks/pre_edit_repeat");
const PRE_EDIT_MS_TEXT = PRE_EDIT_MS.toFixed(1);
const POST_EDIT_MS = microMedianMs(WIDGETS, "hooks/post_edit_unchanged");
const POST_EDIT_MS_TEXT = POST_EDIT_MS.toFixed(1);
const SESSION_START_MS = microMedianMs(WIDGETS, "hooks/session_start");
const SESSION_START_MS_TEXT = String(Math.round(SESSION_START_MS));
const FIRST_SYNC_MS = microMedianMs(WIDGETS, "index/first_sync");
const FIRST_SYNC_MS_TEXT = String(Math.round(FIRST_SYNC_MS));
const RESYNC_MS_TEXT = String(Math.round(microMedianMs(WIDGETS, "index/resync_unchanged")));
const PAGERANK_MS_TEXT = microMedianMs(WIDGETS, "graph/load_and_pagerank").toFixed(1);
const CODEOWNERS_MS_TEXT = microMedianMs(
  WIDGETS,
  "codeowners/owners_of_every_tracked_file",
).toFixed(1);

const ICONS = {
  logo: readFileSync(join(REPO_ROOT, "public", "logo.svg")),
  mcp: readFileSync(join(REPO_ROOT, "public", "agents", "mcp.svg")),
};

const LOGO_ICONS = [...AGENT_FIGS.map((fig) => fig.icon), ICONS.mcp];
const LOGO_LG: LogoRowDims = { tile: 68, icon: 38, gap: 20, radius: 16 };
const LOGO_MD: LogoRowDims = { tile: 58, icon: 32, gap: 16, radius: 14 };
const LOGO_SM: LogoRowDims = { tile: 44, icon: 24, gap: 12, radius: 11 };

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

/* -------------------------------------------------------------------------- */
/* 16:9 Social Graphics 01–04 (1600×900)                                      */
/* -------------------------------------------------------------------------- */

function buildCard01Anatomy() {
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
      cardHeader(
        `Why Grep misses ${DEPENDENTS_GREP.false_negatives} of ${DEPENDENTS_GREP.oracle_count} dependents`,
      ),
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
                  pill(
                    `${SHARE.format(DEPENDENTS_GREP_RECALL)} RECALL · ${SHARE.format(DEPENDENTS_GREP_PRECISION)} PRECISION · ${BLAST_GREP_TOK} TOK`,
                    {
                      color: PALETTE.amber,
                      bg: PALETTE.amberTint,
                      border: PALETTE.amberBorder,
                      fontSize: 21,
                    },
                  ),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 18, flex: 1 },
                children: [
                  stepBox('Grep "Pipeline"', `${DEPENDENTS_GREP.candidate_count} raw text hits`),
                  arrow(PALETTE.amber),
                  stepBox(`${DEPENDENTS_GREP.false_positives} False Hits`, "Not dependents", {
                    border: PALETTE.amberBorder,
                    bg: PALETTE.amberTint,
                    accent: PALETTE.amber,
                  }),
                  arrow(PALETTE.red),
                  stepBox(
                    `${DEPENDENTS_GREP_FOUND} Dependents`,
                    `${TESTS_SEARCH_FOUND} tests found`,
                    {
                      border: PALETTE.redBorder,
                      bg: PALETTE.redTint,
                      accent: PALETTE.red,
                    },
                  ),
                ],
              }),
              bar(DEPENDENTS_GREP_RECALL * 100, PALETTE.red, 22),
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
                    `${SHARE.format(DEPENDENTS_RECALL)} RECALL · ${SHARE.format(DEPENDENTS_PRECISION)} PRECISION · ${HOOK_TOKENS} TOK (${BLAST_TOKEN_RATIO}× SMALLER)`,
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
                  stepBox(`${DEPENDENTS_FOUND} Dependents`, `${TESTS_FOUND} tests found`, {
                    border: PALETTE.greenBorder,
                    bg: PALETTE.greenTint,
                    accent: PALETTE.green,
                  }),
                ],
              }),
              bar(DEPENDENTS_RECALL * 100, PALETTE.green, 22),
            ],
          }),
        ],
      }),
      cardFooter(`vs ${ORACLE_NAME}`, "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

const agentTile = (c: AgentFigures) =>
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
              text(`-${c.cutPct}%`, {
                color: PALETTE.brandBright,
                fontFamily: DISPLAY,
                fontSize: 44,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
              pill(`${c.speedup}× faster`, {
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
        children: [bar(100, PALETTE.barDef, 20), bar(c.codemapPct, PALETTE.brand, 20)],
      }),
      text(c.proof, { color: PALETTE.muted, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
    ],
  });

function buildCard02Scorecard() {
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
        children: AGENT_FIGS.filter((_, index) => index % 2 === 0).map((_, rowIndex) =>
          container({
            style: { display: "flex", gap: 24, flex: 1 },
            children: AGENT_FIGS.slice(rowIndex * 2, rowIndex * 2 + 2).map((fig) => agentTile(fig)),
          }),
        ),
      }),
      cardFooter(
        "Default (gray) vs. ast-codemap (orange)",
        "jmclaughlin724.github.io/ast-codemap/benchmarks",
      ),
    ],
  });
}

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

function buildCard03DecisionMatrix() {
  const rows = [
    {
      q: "Blast radius recall",
      cm: {
        dot: PALETTE.brandBright,
        text: `${SHARE.format(DEPENDENTS_RECALL)} · ${PRE_EDIT_MS_TEXT} ms`,
      },
      lsp: { dot: PALETTE.amber, text: "Single-symbol" },
      grep: { dot: PALETTE.red, text: `${SHARE.format(DEPENDENTS_GREP_RECALL)} text` },
      rag: { dot: PALETTE.amber, text: "Top-K guess" },
    },
    {
      q: "Top-10 hubs",
      cm: { dot: PALETTE.brandBright, text: `PageRank ${SHARE.format(HUBS_AGREEMENT)}` },
      lsp: { dot: PALETTE.red, text: "None" },
      grep: { dot: PALETTE.red, text: `${SHARE.format(HUB_SEARCH_RECALL)} by name` },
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
      cardFooter(
        `Recall vs TypeScript ${ORACLE.typescript_version} import graph · co-changes vs ${COUPLING.commits}-commit fixture`,
        "jmclaughlin724.github.io/ast-codemap",
      ),
    ],
  });
}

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

function buildCard04Ecosystem() {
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
            children: [agentLogoRow(LOGO_ICONS, LOGO_LG)],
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

/* -------------------------------------------------------------------------- */
/* 16:9 Bookmark-Worthy Terminal & Code Shot Cards 05–07 (1600×900)           */
/* -------------------------------------------------------------------------- */

function buildCard05PreToolUseShot() {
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
                `${DEPENDENTS_FOUND} dependents (${SHARE.format(DEPENDENTS_RECALL)}) · ${DIRECT.true_positives} / ${DIRECT.oracle_count} direct`,
                PALETTE.brandBright,
                PALETTE.brandBright,
              ),
              row(
                "Test files",
                `${TESTS_FOUND} tests (${SHARE.format(TESTS_RECALL)}) · ${TESTS.false_positives} false`,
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
                  text(`${BLAST_TOKEN_RATIO}× fewer tokens than Grep`, {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 26,
                    fontWeight: 700,
                  }),
                  text(`vs TypeScript ${ORACLE.typescript_version} + Jest`, {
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
          agentLogoRow(LOGO_ICONS, LOGO_SM),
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

function buildCard06SqlCrossLangShot() {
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
      cardHeader(
        `${COUPLING.found_pairs} / ${COUPLING.pairs} co-changed pairs from ${COUPLING.commits} commits`,
      ),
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
              windowDots(
                "Default: git grep",
                pill(`${COUPLING_GREP_PCT}% recall`, {
                  color: PALETTE.red,
                  bg: PALETTE.redTint,
                  border: PALETTE.redBorder,
                  fontSize: 19,
                }),
              ),
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", gap: 14, padding: 22 },
                children: [
                  impactRow("[commits]", `${COUPLING.commits} in the history`, PALETTE.muted),
                  impactRow("[pairs]", `${COUPLING.pairs} change together`, PALETTE.muted),
                  impactRow(
                    "[grep]",
                    `${COUPLING.grep_pairs} / ${COUPLING.pairs} pairs found`,
                    PALETTE.red,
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
                "codemap owners",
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
                  impactRow("[pair]", STRONGEST_PAIR_TEXT, PALETTE.green),
                  impactRow("[degree]", STRONGEST_DEGREE_TEXT, PALETTE.blue),
                  impactRow("[false]", `${COUPLING.false_pairs} false pairs`, PALETTE.brandBright),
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
                        `Grep finds ${COUPLING.grep_pairs} / ${COUPLING.pairs} pairs · ast-codemap finds ${COUPLING.found_pairs} / ${COUPLING.pairs}`,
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

function buildLinkedInSlide01() {
  return portraitShell(
    1,
    4,
    "Grep is lying to your coding agent.",
    [
      statCard(
        String(DEPENDENTS_GREP.false_negatives),
        "Dependents Grep missed",
        `Grep found ${DEPENDENTS_GREP.true_positives} of ${DEPENDENTS_GREP.oracle_count} (${SHARE.format(DEPENDENTS_GREP_RECALL)})`,
        DEPENDENTS_GREP_RECALL * 100,
        PALETTE.amber,
        PALETTE.amberBorder,
        PALETTE.amberTint,
      ),
      statCard(
        TESTS_SEARCH_FOUND,
        "Tests found by search",
        `${TESTS_SEARCH.false_positives} false hits · vs Jest lists`,
        TESTS_SEARCH_RECALL * 100,
        PALETTE.red,
        PALETTE.redBorder,
        PALETTE.redTint,
      ),
      statCard(
        SHARE.format(DEPENDENTS_RECALL),
        `Found in ${PRE_EDIT_MS_TEXT} ms · ${DEPENDENTS.false_positives} false`,
        `${DEPENDENTS_FOUND} dependents · ${TESTS_FOUND} tests`,
        DEPENDENTS_RECALL * 100,
        PALETTE.green,
        PALETTE.greenBorder,
        PALETTE.greenTint,
      ),
    ],
    `vs TypeScript ${ORACLE.typescript_version} graph · Swipe ->`,
  );
}

function buildLinkedInSlide02() {
  return portraitShell(
    2,
    4,
    `${TOKEN_CUT_MIN}%–${TOKEN_CUT_MAX}% fewer tokens across ${AGENT_COUNT} agents.`,
    AGENT_FIGS.map((r) =>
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
                  text(`-${r.cutPct}%`, {
                    color: PALETTE.brandBright,
                    fontFamily: DISPLAY,
                    fontSize: 42,
                    fontWeight: 700,
                    letterSpacing: "-0.03em",
                  }),
                  pill(`${r.speedup}× faster`, {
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
            children: [bar(100, PALETTE.barDef, 18), bar(r.codemapPct, PALETTE.brand, 18)],
          }),
          text(r.proof, { color: PALETTE.muted, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
        ],
      }),
    ),
    "Swipe: automatic edit hooks ->",
    { titleSize: 44 },
  );
}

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

function buildLinkedInSlide03() {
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

function buildLinkedInSlide04() {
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
      agentLogoRow(LOGO_ICONS, LOGO_MD),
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
      agentLogoRow(LOGO_ICONS, LOGO_LG),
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
      agentLogoRow(LOGO_ICONS, LOGO_MD),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 1: Split-Screen Agent Race (1920×1080, ~23.8s)                       */
/* -------------------------------------------------------------------------- */

interface RaceLine {
  at: number;
  line: string;
  color: string;
}

interface RaceProgress {
  done: boolean;
  timeSec: number;
  tokens: number;
  calls: number;
  cost: string;
  lines: RaceLine[];
}

/**
 * A recorded run replayed at `tSim` seconds: each step appears at its measured `elapsed_ms`
 * with the tools it called, and the totals are the sums of the steps shown so far.
 */
function raceProgress(run: RunMetrics, tSim: number, color: string): RaceProgress {
  if (run.steps === undefined) {
    throw new Error(
      `headless-agent-benchmarks.json: ${run.agent} ${run.mode} ${run.task} has no steps`,
    );
  }
  const shown = run.steps.filter((step) => step.elapsed_ms <= tSim * 1000);
  const done = tSim * 1000 >= run.duration_ms;
  return {
    done,
    timeSec: Math.min(tSim, run.duration_ms / 1000),
    tokens: done
      ? run.total_tokens
      : shown.reduce(
          (sum, step) =>
            sum +
            step.input_tokens +
            step.cache_creation_input_tokens +
            step.cache_read_input_tokens,
          0,
        ),
    calls: shown.reduce((sum, step) => sum + step.tools.length, 0),
    cost: done ? measured(run.cost_usd, `${run.mode} ${run.task} cost`).toFixed(2) : "…",
    lines: shown.map((step) => ({
      at: step.elapsed_ms / 1000,
      line:
        step.tools.length === 0
          ? "> answer"
          : `> ${step.tools
              .map((tool) => (tool.includes("__") ? tool.slice(tool.lastIndexOf("__") + 2) : tool))
              .join(" · ")}`,
      color,
    })),
  };
}

function renderRaceFrame(tSim: number, phase: "race" | "cta"): ContainerNode {
  if (phase === "cta") {
    return buildLandscapeCta(
      [
        ...(RACE_CODEMAP_RECALL === undefined
          ? []
          : [`${PERCENT.format(RACE_CODEMAP_RECALL)} oracle recall.`]),
        `${RACE_SPEEDUP}× faster.`,
        `-${RACE_TOKEN_CUT}% tokens.`,
      ].join(" "),
      `${DEPENDENTS_FOUND} dependents · ${TESTS_FOUND} tests vs TS oracle · ${PRE_EDIT_MS_TEXT} ms hook`,
    );
  }
  const left = raceProgress(RACE_DEFAULT, tSim, PALETTE.amber);
  const right = raceProgress(RACE_CODEMAP, tSim, PALETTE.brandBright);
  const leftDone = left.done;
  const rightDone = right.done;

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
    /** Absent once a run is done and the oracle did not grade its answer. */
    badge: Node | null;
    borderColor: string;
    timeSec: number;
    tok: number;
    cost: string;
    calls: number;
    done: boolean;
    doneBanner: Node;
    steps: RaceLine[];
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
            ...(badge === null ? [] : [badge]),
          ],
        }),
        container({
          style: { display: "flex", gap: 14 },
          children: [
            { l: "TIME", v: `${timeSec.toFixed(1)}s` },
            { l: "TOKENS", v: TOKEN_COUNT.format(tok) },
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
          ...(RACE_DEFAULT_RECALL === undefined
            ? []
            : [
                text(`${PERCENT.format(RACE_DEFAULT_RECALL)} RECALL`, {
                  color: PALETTE.red,
                  fontFamily: MONO,
                  fontSize: 24,
                  fontWeight: 700,
                }),
              ]),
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
            `${RACE_CODEMAP_SEC.toFixed(1)}s (${RACE_SPEEDUP}× faster) · ${RACE_CODEMAP.turns} turns · ${RACE_CODEMAP_CALLS} calls`,
            {
              color: PALETTE.ink,
              fontFamily: DISPLAY,
              fontSize: 28,
              fontWeight: 700,
            },
          ),
          ...(RACE_CODEMAP_RECALL === undefined
            ? []
            : [
                text(`${PERCENT.format(RACE_CODEMAP_RECALL)} RECALL`, {
                  color: PALETTE.green,
                  fontFamily: MONO,
                  fontSize: 24,
                  fontWeight: 700,
                }),
              ]),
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
            badge: leftDone
              ? RACE_DEFAULT_RECALL === undefined
                ? null
                : pill(`${PERCENT.format(RACE_DEFAULT_RECALL)} RECALL`, {
                    color: PALETTE.red,
                    bg: PALETTE.redTint,
                    border: PALETTE.redBorder,
                    fontSize: 20,
                  })
              : pill("GREPPING", {
                  color: PALETTE.amber,
                  bg: PALETTE.amberTint,
                  border: PALETTE.amberBorder,
                  fontSize: 20,
                }),
            borderColor: leftDone ? PALETTE.redBorder : PALETTE.border,
            timeSec: left.timeSec,
            tok: left.tokens,
            cost: left.cost,
            calls: left.calls,
            done: leftDone,
            doneBanner: leftBanner,
            steps: left.lines,
            accent: PALETTE.muted,
          }),
          pane({
            title: "WITH AST-CODEMAP",
            badge: rightDone
              ? RACE_CODEMAP_RECALL === undefined
                ? null
                : pill(`${PERCENT.format(RACE_CODEMAP_RECALL)} RECALL`, {
                    color: PALETTE.green,
                    bg: PALETTE.greenTint,
                    border: PALETTE.greenBorder,
                    fontSize: 20,
                  })
              : pill("INDEX READY", {
                  color: PALETTE.brandBright,
                  bg: PALETTE.brandTint,
                  border: PALETTE.brandBorder,
                  fontSize: 20,
                }),
            borderColor: rightDone ? PALETTE.greenBorder : PALETTE.brandBorder,
            timeSec: right.timeSec,
            tok: right.tokens,
            cost: right.cost,
            calls: right.calls,
            done: rightDone,
            doneBanner: rightBanner,
            steps: right.lines,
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
      text: `Blast radius: ${DEPENDENTS_FOUND} dependents (${SHARE.format(DEPENDENTS_RECALL)})`,
      color: PALETTE.brandBright,
    },
    {
      at: 5.1,
      text: `Tests: ${TESTS_FOUND} files (${SHARE.format(TESTS_RECALL)})`,
      color: PALETTE.green,
    },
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

  interface ToneStyle {
    color: string;
    bg: string;
    border: string;
  }
  interface ToneMap {
    brand: ToneStyle;
    green: ToneStyle;
    red: ToneStyle;
    dim: ToneStyle;
  }
  const toneMap: ToneMap = {
    brand: { color: PALETTE.brandBright, bg: PALETTE.brandTint, border: PALETTE.brandBorder },
    green: { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder },
    red: { color: PALETTE.red, bg: PALETTE.redTint, border: PALETTE.redBorder },
    dim: { color: PALETTE.dim, bg: PALETTE.cardInset, border: PALETTE.border },
  };
  const stageCards: {
    visible: boolean;
    title: string;
    titleColor: string;
    badge: string;
    badgeTone: ToneStyle;
    lines: { text: string; color: string }[];
    border: string;
  }[] = [
    {
      visible: true,
      title: "01 · SessionStart",
      titleColor: PALETTE.ink,
      badge: `${s1Ms} ms`,
      badgeTone: toneMap.brand,
      lines: s1Lines,
      border: t < 3.6 ? PALETTE.brandBorder : PALETTE.border,
    },
    {
      visible: t >= 3.6,
      title: "02 · PreToolUse",
      titleColor: PALETTE.brandBright,
      badge: t >= 3.6 ? `${s2Ms} ms · ${HOOK_TOKENS} tok` : "WAITING",
      badgeTone: t >= 3.6 ? toneMap.brand : toneMap.dim,
      lines: s2Lines,
      border: t >= 3.6 && t < 8.0 ? PALETTE.brandBorder : PALETTE.border,
    },
    {
      visible: t >= 8.0,
      title: isFixing ? "03 · PostToolUse (Auto-Fixed)" : "03 · PostToolUse",
      titleColor: isFixing ? PALETTE.green : PALETTE.red,
      badge: t < 8.0 ? "WAITING" : isFixing ? "FIXED" : `${s3Ms} ms · CAUGHT`,
      badgeTone: t < 8.0 ? toneMap.dim : isFixing ? toneMap.green : toneMap.red,
      lines: s3Lines,
      border: t < 8.0 ? PALETTE.borderSoft : isFixing ? PALETTE.greenBorder : PALETTE.redBorder,
    },
  ];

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
                  pill(st.badge, { ...st.badgeTone, fontSize: 21 }),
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
                            text(`${COUNT.format(edgesDone)} import edges · ${msDone} ms`, {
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
      [
        `${TOKEN_CUT_MIN}%–${TOKEN_CUT_MAX}% fewer tokens`,
        `up to ${SPEEDUP_MAX}× faster`,
        ...(GRADED_RECALL_MIN === undefined
          ? []
          : [`${PERCENT.format(GRADED_RECALL_MIN)} oracle recall`]),
      ].join(" · "),
    );
  }

  /* Each default run ends a little later than the one before, so the tiles finish in turn. */
  const quad = (a: AgentFigures, index: number) => {
    const defFinishAt = 11.0 + index * 0.15;
    const cmFinishAt = defFinishAt / a.speedRatio;
    const defP = easeOut(t / defFinishAt);
    const cmP = easeOut(t / cmFinishAt);
    const cmDone = t >= cmFinishAt;
    const defDone = t >= defFinishAt;
    const curDef = Math.round(a.defaultTokens * defP);
    const curCm = Math.round(a.codemapTokens * cmP);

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
                    text(`-${a.cutPct}%`, {
                      color: PALETTE.brandBright,
                      fontFamily: DISPLAY,
                      fontSize: 44,
                      fontWeight: 700,
                    }),
                    pill(`${a.speedup}× faster`, {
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
                    text(`${TOKEN_COUNT.format(curDef)} tok`, {
                      color: PALETTE.muted,
                      fontFamily: MONO,
                      fontSize: 23,
                      fontWeight: 700,
                    }),
                  ],
                }),
                bar((curDef / a.defaultTokens) * 100, defDone ? PALETTE.barDef : PALETTE.amber, 18),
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
                    text(`${TOKEN_COUNT.format(curCm)} tok`, {
                      color: PALETTE.ink,
                      fontFamily: MONO,
                      fontSize: 23,
                      fontWeight: 700,
                    }),
                  ],
                }),
                bar((curCm / a.defaultTokens) * 100, cmDone ? PALETTE.green : PALETTE.brand, 18),
              ],
            }),
          ],
        }),
        text(a.proof, {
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
        children: AGENT_FIGS.filter((_, index) => index % 2 === 0).map((_, rowIndex) =>
          container({
            style: { display: "flex", gap: 28, flex: 1 },
            children: AGENT_FIGS.slice(rowIndex * 2, rowIndex * 2 + 2).map((fig, column) =>
              quad(fig, rowIndex * 2 + column),
            ),
          }),
        ),
      }),
      cardFooter(null, "jmclaughlin724.github.io/ast-codemap/benchmarks", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 5: Git Co-Change Pairs (1920×1080, ~17s)                            */
/* -------------------------------------------------------------------------- */

function renderCoChangeFrame(t: number): ContainerNode {
  if (t >= 14.0) {
    return buildLandscapeCta(
      "Catch the files that change together.",
      `${COUPLING.found_pairs}/${COUPLING.pairs} co-changed pairs · ${OWNERSHIP_MS_TEXT} ms · grep ${COUPLING_GREP_PCT}%`,
    );
  }

  const edges = [
    { at: 5.5, tag: "[pair]", color: PALETTE.green, file: STRONGEST_PAIR_TEXT },
    { at: 6.8, tag: "[degree]", color: PALETTE.blue, file: STRONGEST_DEGREE_TEXT },
    {
      at: 8.1,
      tag: "[found]",
      color: PALETTE.green,
      file: `${COUPLING.found_pairs} / ${COUPLING.pairs} pairs`,
    },
    {
      at: 10.7,
      tag: "[false]",
      color: PALETTE.brandBright,
      file: `${COUPLING.false_pairs} false pairs`,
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
      cardHeader(`${COUPLING.pairs} co-changed pairs in ${COUPLING.commits} commits`, {
        titleSize: 50,
      }),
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
                  windowDots(
                    "git history",
                    pill(`${COUPLING.commits} commits`, { fontSize: 19 }),
                    22,
                  ),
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
                      text(COUPLING.strongest_pair.a, {
                        color: t >= 0.8 ? PALETTE.ink : PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 23,
                        fontWeight: 700,
                      }),
                      text(COUPLING.strongest_pair.b, {
                        color: t >= 0.8 ? PALETTE.ink : PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 23,
                        fontWeight: 700,
                      }),
                      ...(t >= 1.5
                        ? [
                            text(STRONGEST_DEGREE_TEXT, {
                              color: PALETTE.green,
                              fontFamily: MONO,
                              fontSize: 23,
                              fontWeight: 700,
                            }),
                          ]
                        : []),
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
                      text("DEFAULT GIT GREP", {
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
                  text(`${COUPLING_GREP_PCT}% recall`, {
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
                "codemap owners",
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
        `${COUPLING.found_pairs}/${COUPLING.pairs} co-changed pairs caught in ${OWNERSHIP_MS_TEXT} ms`,
        "github.com/jmclaughlin724/ast-codemap",
        22,
      ),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 6: PageRank Context Crush (1080×1080 Square, ~16s)                   */
/* -------------------------------------------------------------------------- */

function renderContextCrushFrame(t: number): ContainerNode {
  if (t >= 13.0) {
    return buildSquareCta(
      `${MAP_TOKEN_RATIO}× smaller context. ${HUBS_FOUND} top hubs.`,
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
                  pill(t >= 3.6 ? `${HUB_SEARCH_FOUND} HUBS BY NAME` : "READING...", {
                    color: PALETTE.red,
                    bg: PALETTE.redTint,
                    border: PALETTE.redBorder,
                    fontSize: 21,
                  }),
                ],
              }),
              text(`${COUNT.format(rawTok)} tokens`, {
                color: PALETTE.red,
                fontFamily: DISPLAY,
                fontSize: 64,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
              bar(rawP * 100, PALETTE.red, 24),
              text(`${MAP_DEFAULT_MB} MB raw source · misses ${HUB_SEARCH_MISSED} top hubs`, {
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
                      ? `${MAP_TOKEN_RATIO}× SMALLER · ${HUBS_FOUND}`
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
              text(`${COUNT.format(cmTok)} tokens`, {
                color: PALETTE.green,
                fontFamily: DISPLAY,
                fontSize: 64,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
              bar(Math.max(3, (cmTok / MAP_PAYLOAD.default_tokens_o200k) * 100), PALETTE.green, 24),
              text(`${MAP_CODEMAP_KB} KB signatures · ${HUBS_FOUND} top hubs vs TS graph`, {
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
        text(`${SHARE.format(DEPENDENTS_RECALL)} recall in ${PRE_EDIT_MS_TEXT} ms.`, {
          color: PALETTE.ink,
          fontFamily: DISPLAY,
          fontSize: 52,
          fontWeight: 700,
          letterSpacing: "-0.03em",
          lineHeight: 1.05,
        }),
        text(`${DEPENDENTS_FOUND} dependents vs TypeScript ${ORACLE.typescript_version} graph`, {
          color: PALETTE.brandBright,
          fontFamily: MONO,
          fontSize: 28,
          fontWeight: 700,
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
        agentLogoRow(LOGO_ICONS, LOGO_MD),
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
  const foundGrep = Math.round(DEPENDENTS_GREP.true_positives * grepP);
  const foundCm = Math.round(DEPENDENTS.true_positives * cmP);
  const testsCm = Math.round(TESTS.true_positives * cmP);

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
                  text(`${foundGrep} / ${DEPENDENTS_GREP.oracle_count} deps`, {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 68,
                    fontWeight: 700,
                  }),
                  text(SHARE.format(DEPENDENTS_GREP_RECALL * grepP), {
                    color: PALETTE.red,
                    fontFamily: MONO,
                    fontSize: 44,
                    fontWeight: 700,
                  }),
                ],
              }),
              bar(DEPENDENTS_GREP_RECALL * grepP * 100, PALETTE.red, 24),
              text(`Tests found: ${TESTS_SEARCH_FOUND} (Jest lists)`, {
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
                  text(`${foundCm} / ${DEPENDENTS.oracle_count} deps`, {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 68,
                    fontWeight: 700,
                  }),
                  text(SHARE.format(DEPENDENTS_RECALL * cmP), {
                    color: PALETTE.green,
                    fontFamily: MONO,
                    fontSize: 44,
                    fontWeight: 700,
                  }),
                ],
              }),
              bar(DEPENDENTS_RECALL * cmP * 100, PALETTE.brand, 24),
              text(`Covering tests: ${testsCm} / ${TESTS.oracle_count} (Jest lists)`, {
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
                          [
                            `Opus: ${RACE_SPEEDUP}× faster`,
                            `-${CLAUDE_COST_CUT}% cost`,
                            ...(RACE_CODEMAP_RECALL === undefined
                              ? []
                              : [`${PERCENT.format(RACE_CODEMAP_RECALL)} recall`]),
                          ].join(" · "),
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
      cardFooter(`vs TypeScript ${ORACLE.typescript_version} graph`, "ast-codemap", 26),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 8: Vertical 9:16 Short #2 — Context Compression (1080×1920, ~17s)    */
/* -------------------------------------------------------------------------- */

function renderVerticalShortContext(t: number): ContainerNode {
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
        agentLogoRow(LOGO_ICONS, LOGO_MD),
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
  /* Each agent's row appears 0.9 s after the one before it. */
  const agents = AGENT_FIGS.filter((_, index) => t >= 8.5 + index * 0.9);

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
              text(`${COUNT.format(curTok)} tokens`, {
                color: crushP > 0.9 ? PALETTE.green : PALETTE.brandBright,
                fontFamily: DISPLAY,
                fontSize: 82,
                fontWeight: 700,
                letterSpacing: "-0.04em",
              }),
              bar(barPct, crushP > 0.9 ? PALETTE.green : PALETTE.brand, 26),
              text(
                `${MAP_DEFAULT_MB} MB -> ${MAP_CODEMAP_KB} KB · ${HUBS_FOUND} top hubs vs TS graph`,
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
                        pill(`-${a.cutPct}% · ${a.speedup}×`, { fontSize: 22, padX: 16, padY: 6 }),
                      ],
                    }),
                    bar(a.codemapPct, PALETTE.brand, 14),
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
  const fonts = await googleFonts(FONT_FAMILIES);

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
        ...sampleTimeline(12.0, 0.35, 1.8, renderCoChangeFrame),
        { node: renderCoChangeFrame(14.5), duration: 3.2 },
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
      file: "vertical-short-context-9x16.mp4",
      gif: null,
      publicMedia: false,
      width: 1080,
      height: 1920,
      duration_s: 17.0,
      frames: [
        ...sampleTimeline(12.4, 0.35, 1.4, renderVerticalShortContext),
        { node: renderVerticalShortContext(14.5), duration: 3.2 },
      ],
    },
  ];

  const videoManifest: MarketingVideo[] = [];
  const gifManifest: MarketingGif[] = [];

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
