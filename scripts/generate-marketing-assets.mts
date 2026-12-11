#!/usr/bin/env oxnode
/**
 * Generates the marketing images, videos and GIFs from the three generated data files and
 * `.codemap.toml`, with takumi-js (Hanken Grotesk and IBM Plex Mono) and ffmpeg. Every figure is
 * read from those files, and each latency names the benchmark path that measured it.
 *
 * Type sizes: at least 22px on 1080x1350 slides and 1080x1080 videos, 20px on 1600x900 cards,
 * 21px on 1920x1080 videos and 26px on 1080x1920 shorts.
 */

import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { render } from "takumi-js";
import type { ContainerNode, FontLoader, Node } from "takumi-js";
import { container, googleFonts, image, text } from "takumi-js/helpers";
import { PALETTE, agentLogoRow, bar, brandMark } from "./image-theme.ts";
import type { LogoRowDims, MarkDims } from "./image-theme.ts";
import {
  BYTES,
  COUNT,
  DOLLARS,
  MILLISECONDS,
  MULTIPLE,
  PERCENT,
  SECONDS,
  SHARE,
  TOKEN_COUNT,
  change,
  quotient,
} from "../components/scripts/format.ts";
import type { BoundaryRule } from "../docs/_generated/types/config.schema.ts";
import {
  DISPLAY,
  FONT_FAMILIES,
  MONO,
  REPO_ROOT,
  readAgentIcon,
  readBenchReport,
  readBrandIcons,
  readCodemapConfig,
  readMarketingInputHashes,
  readOracleReport,
  readPluginVersion,
  readProductLinks,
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
const BENCH = readBenchReport();
const INPUT_HASHES = readMarketingInputHashes();
const WIDGETS = readVisualWidgets();
const ORACLE = readOracleReport();
const LINKS = readProductLinks();
const ICONS = readBrandIcons();
/* The first boundary rule of `.codemap.toml`, which card 07 shows as the file holds it. */
function firstBoundary(): BoundaryRule {
  const rule = readCodemapConfig().boundaries?.[0];
  if (rule === undefined) {
    throw new Error(".codemap.toml has no [[boundaries]] rule for card 07 to show");
  }
  return rule;
}
const BOUNDARY = firstBoundary();

/* -------------------------------------------------------------------------- */
/* Every figure the visuals show, read or computed once from the input files  */
/* -------------------------------------------------------------------------- */

interface AgentFigures {
  /** The report's display name. */
  name: string;
  icon: Uint8Array;
  defaultTokens: number;
  codemapTokens: number;
  /** `aggregate.total_reduction_pct` as a change: `−53.3%`. */
  cut: string;
  /** Default wall time over codemap wall time. */
  speedRatio: number;
  speedup: string;
  defaultDurationMs: number;
  codemapDurationMs: number;
  /** Codemap total tokens as a percent of default total tokens. */
  codemapPct: number;
  /** Total tokens and turns, default against codemap, in the agent's own turn unit. */
  proof: string;
}

function agentFigures(agent: AgentBenchSummary): AgentFigures {
  const totals = agent.aggregate;
  const speedRatio = quotient(
    totals.default_duration_ms,
    totals.codemap_duration_ms,
    `${agent.id} aggregate duration`,
  );
  return {
    name: agent.name,
    icon: readAgentIcon(agent),
    defaultTokens: totals.default_total_tokens,
    codemapTokens: totals.codemap_total_tokens,
    cut: change(totals.total_reduction_pct),
    speedRatio,
    speedup: MULTIPLE.format(speedRatio),
    defaultDurationMs: totals.default_duration_ms,
    codemapDurationMs: totals.codemap_duration_ms,
    codemapPct:
      quotient(
        totals.codemap_total_tokens,
        totals.default_total_tokens,
        `${agent.id} aggregate tokens`,
      ) * 100,
    proof: `${TOKEN_COUNT.format(totals.default_total_tokens)} -> ${TOKEN_COUNT.format(totals.codemap_total_tokens)} tok · ${COUNT.format(totals.default_turns)} -> ${COUNT.format(totals.codemap_turns)} ${agent.turns_unit ?? "turns"}`,
  };
}

/* Every agent the report holds, the largest token cut first. */
const AGENTS = measuredAgents(BENCH).toSorted(
  (a, b) => b.aggregate.total_reduction_pct - a.aggregate.total_reduction_pct,
);
const AGENT_COUNT = AGENTS.length;
const TASK_COUNT = BENCH.tasks.length;
const AGENT_FIGS = AGENTS.map((agent) => agentFigures(agent));
const CUTS = AGENTS.map((agent) => agent.aggregate.total_reduction_pct);
/* The smallest and largest aggregate token cut: `53.3%–80.1%`. */
const TOKEN_CUT_RANGE = `${PERCENT.format(Math.min(...CUTS))}–${PERCENT.format(Math.max(...CUTS))}`;
/* What the cuts cover: each agent's runs of the report's tasks on the corpus. */
const CUT_SCOPE = `${COUNT.format(AGENT_COUNT)} agents · ${COUNT.format(TASK_COUNT)} tasks on ${WIDGETS.corpus.repo}`;
const SPEEDUP_MAX = MULTIPLE.format(Math.max(...AGENT_FIGS.map((fig) => fig.speedRatio)));
/* The lowest codemap-mode answer recall, shown only when the oracle graded every agent's runs. */
const GRADED_RECALL_MIN = AGENTS.every((agent) => gradedByOracle(agent))
  ? Math.min(
      ...AGENTS.map((agent) =>
        measured(agent.aggregate.codemap_avg_recall_pct, `${agent.id} codemap_avg_recall_pct`),
      ),
    )
  : undefined;

/* Claude Code's blast-radius runs, which the split-screen race replays. */
const CLAUDE = benchAgent(BENCH, "claude");
const RACE_DEFAULT = benchRun(CLAUDE, "blast_radius", "default");
const RACE_CODEMAP = benchRun(CLAUDE, "blast_radius", "codemap");
const RACE_DEFAULT_SEC = RACE_DEFAULT.duration_ms / 1000;
const RACE_TURNS = CLAUDE.turns_unit ?? "turns";
const RACE_DEFAULT_CALLS = measured(RACE_DEFAULT.tool_calls, "claude blast_radius default calls");
const RACE_CODEMAP_CALLS = measured(RACE_CODEMAP.tool_calls, "claude blast_radius codemap calls");
/* Each run's answer recall, shown only when the oracle graded the run. */
const RACE_DEFAULT_RECALL = oracleRecallPct(RACE_DEFAULT);
const RACE_CODEMAP_RECALL = oracleRecallPct(RACE_CODEMAP);
const RACE_SPEEDUP = MULTIPLE.format(
  quotient(RACE_DEFAULT.duration_ms, RACE_CODEMAP.duration_ms, "claude blast_radius duration"),
);
const RACE_TOKEN_CUT = change(
  measured(
    benchComparison(CLAUDE, "blast_radius").total_reduction_pct,
    "claude blast_radius total_reduction_pct",
  ),
);
const RACE_COST_CUT = change(
  (1 -
    quotient(
      measured(RACE_CODEMAP.cost_usd, "claude blast_radius codemap cost"),
      measured(RACE_DEFAULT.cost_usd, "claude blast_radius default cost"),
      "claude blast_radius cost",
    )) *
    100,
);

/* What the pre-edit hook injects on a first edit of the blast-radius file, against grep output. */
const BLAST_PAYLOAD = BENCH.payloads.blast_radius;
const HOOK_TOKENS = COUNT.format(BLAST_PAYLOAD.codemap_tokens_o200k);
const BLAST_TOKEN_RATIO = COUNT.format(
  quotient(
    BLAST_PAYLOAD.default_tokens_o200k,
    BLAST_PAYLOAD.codemap_tokens_o200k,
    "blast_radius payload",
  ),
);

/* The focused package map, against reading the package's source. */
const MAP_PAYLOAD = BENCH.payloads.package_map;
const MAP_DEFAULT_TOK = TOKEN_COUNT.format(MAP_PAYLOAD.default_tokens_o200k);
const MAP_CODEMAP_TOK = TOKEN_COUNT.format(MAP_PAYLOAD.codemap_tokens_o200k);
const MAP_CODEMAP_TOK_EXACT = COUNT.format(MAP_PAYLOAD.codemap_tokens_o200k);
const MAP_TOKEN_RATIO = COUNT.format(
  quotient(
    MAP_PAYLOAD.default_tokens_o200k,
    MAP_PAYLOAD.codemap_tokens_o200k,
    "package_map payload",
  ),
);
const MAP_DEFAULT_BYTES = BYTES.format(MAP_PAYLOAD.default_bytes);
const MAP_CODEMAP_BYTES = BYTES.format(MAP_PAYLOAD.codemap_bytes);

/* codemap's resolved file-to-file import edges over the whole corpus, every language. */
const IMPORT_EDGES = `${COUNT.format(WIDGETS.corpus.import_edges)} file-to-file import edges`;
const INDEXED_FILES = COUNT.format(WIDGETS.corpus.indexed_files);
const INDEX_SIZE = BYTES.format(WIDGETS.corpus.index_db_bytes);
const LANGUAGES = WIDGETS.languages.join(" · ");

/*
 * codemap's answers and the best default search's answers for the blast-radius file, graded
 * against the oracle: TypeScript's import graph decides the dependents and Jest's own test lists
 * decide which dependents are tests.
 */
const ORACLE_NAME = `TypeScript ${ORACLE.typescript_version} import graph + Jest test lists`;
/* The graded file, relative to the hub focus: `Entrypoint/Pipeline.ts`. */
const TARGET_NAME = hubName(ORACLE.hubs, ORACLE.target);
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
const MAP_MS = MILLISECONDS.format(WIDGETS.hubs.map_ms);
/* The command whose ranking the hub rows show, at the focus and limit the oracle graded. */
const MAP_COMMAND = `codemap map --focus ${WIDGETS.hubs.focus} --limit ${COUNT.format(WIDGETS.hubs.limit)}`;
/* The first hubs in the oracle's rows, with codemap's importer count and the compiler's. */
const TOP_HUBS = ORACLE.hubs.rows.slice(0, 4).map((hub, index) => ({
  rank: `#${COUNT.format(index + 1)}`,
  file: hubName(ORACLE.hubs, hub.path),
  deps: `${COUNT.format(hub.codemap_importers)} importers · tsc ${COUNT.format(hub.oracle_importers)}`,
}));

const COUPLING = WIDGETS.coupling;
const OWNERSHIP_MS = MILLISECONDS.format(COUPLING.ownership_ms);
const COUPLING_FOUND = `${COUNT.format(COUPLING.found_pairs)} / ${COUNT.format(COUPLING.pairs)}`;
const GIT_LOG_FOUND = `${COUNT.format(COUPLING.git_log_pairs)} / ${COUNT.format(COUPLING.pairs)}`;
const GIT_LOG_CALLS = `${COUNT.format(COUPLING.git_log_calls)} git log calls`;
const PLANTED = `${COUNT.format(COUPLING.pairs)} planted pairs, ${COUNT.format(COUPLING.commits)}-commit fixture`;
const STRONGEST_PAIR_TEXT = `${COUPLING.strongest_pair.a} <-> ${COUPLING.strongest_pair.b}`;
const STRONGEST_DEGREE_TEXT = `${COUNT.format(COUPLING.strongest_pair.degree)}% · ${COUNT.format(COUPLING.strongest_pair.shared_revisions)} of ${COUNT.format(COUPLING.strongest_pair.average_revisions)} revisions`;

/* Criterion medians, each named by the path its benchmark times (`benches/codemap.rs`). */
const PRE_EDIT_FIRST = MILLISECONDS.format(microMedianMs(WIDGETS, "hooks/pre_edit_first"));
const POST_EDIT_UNCHANGED = MILLISECONDS.format(
  microMedianMs(WIDGETS, "hooks/post_edit_unchanged"),
);
const SESSION_START = MILLISECONDS.format(microMedianMs(WIDGETS, "hooks/session_start"));
const FIRST_SYNC = MILLISECONDS.format(microMedianMs(WIDGETS, "index/first_sync"));
const RESYNC = MILLISECONDS.format(microMedianMs(WIDGETS, "index/resync_unchanged"));
const PAGERANK = MILLISECONDS.format(microMedianMs(WIDGETS, "graph/load_and_pagerank"));
const SYNC_LINE = `${FIRST_SYNC} full index · ${RESYNC} re-sync, nothing changed`;
const HOOK_LINE = `${PRE_EDIT_FIRST} first pre-edit · ${POST_EDIT_UNCHANGED} post-edit, file unchanged`;

/* What each hook does, from `src/hooks.rs`. */
const SESSION_START_DOES = "Indexed files, top hubs, scripts, problem counts";
const PRE_EDIT_DOES = "Importers, tests, owners & co-changes of the file";
const POST_EDIT_DOES = "Re-index the file; unresolved imports & boundary rules";

const LOGO_ICONS = [...AGENT_FIGS.map((fig) => fig.icon), ICONS.mcp];
const LOGO_LG: LogoRowDims = { tile: 68, icon: 38, gap: 20, radius: 16 };
const LOGO_MD: LogoRowDims = { tile: 58, icon: 32, gap: 16, radius: 14 };
const LOGO_SM: LogoRowDims = { tile: 44, icon: 24, gap: 12, radius: 11 };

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
        : brandMark(ICONS.logo, LINKS.name, { logo: 40, font: 30, gap: 10 }),
    ],
  });
}

/** A footer rule with `left` (a caption or a node) and a link in the brand color on the right. */
function cardFooter(left: string | Node | null, rightText: string, fontSize = 20): ContainerNode {
  const children: Node[] = [];
  if (typeof left === "string") {
    children.push(
      text(left, {
        color: PALETTE.muted,
        fontFamily: MONO,
        fontSize,
        fontWeight: 500,
      }),
    );
  } else if (left !== null) {
    children.push(left);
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
      justifyContent: left === null ? "flex-end" : "space-between",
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

/** `steps` in a row with an arrow in `arrowColor` between each two. */
function flow(steps: Node[], arrowColor: string): ContainerNode {
  return container({
    style: { display: "flex", alignItems: "center", gap: 18, flex: 1 },
    children: steps.flatMap((step, index) =>
      index === 0
        ? [step]
        : [
            text("->", { color: arrowColor, fontFamily: MONO, fontSize: 30, fontWeight: 700 }),
            step,
          ],
    ),
  });
}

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
                  text("DEFAULT: GIT GREP", {
                    color: PALETTE.muted,
                    fontFamily: MONO,
                    fontSize: 22,
                    fontWeight: 700,
                  }),
                  pill(
                    `${SHARE.format(DEPENDENTS_GREP_RECALL)} RECALL · ${SHARE.format(DEPENDENTS_GREP_PRECISION)} PRECISION`,
                    {
                      color: PALETTE.amber,
                      bg: PALETTE.amberTint,
                      border: PALETTE.amberBorder,
                      fontSize: 21,
                    },
                  ),
                ],
              }),
              flow(
                [
                  stepBox(
                    "Text search",
                    `${COUNT.format(DEPENDENTS_GREP.candidate_count)} files name Pipeline`,
                  ),
                  stepBox(
                    `${COUNT.format(DEPENDENTS_GREP.false_positives)} False Hits`,
                    "Not dependents",
                    {
                      border: PALETTE.amberBorder,
                      bg: PALETTE.amberTint,
                      accent: PALETTE.amber,
                    },
                  ),
                  stepBox(
                    `${DEPENDENTS_GREP_FOUND} Dependents`,
                    `${COUNT.format(DEPENDENTS_GREP.false_negatives)} missed`,
                    {
                      border: PALETTE.redBorder,
                      bg: PALETTE.redTint,
                      accent: PALETTE.red,
                    },
                  ),
                ],
                PALETTE.amber,
              ),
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
                  text("AST-CODEMAP: CODEMAP IMPACT", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 22,
                    fontWeight: 700,
                  }),
                  pill(
                    `${SHARE.format(DEPENDENTS_RECALL)} RECALL · ${SHARE.format(DEPENDENTS_PRECISION)} PRECISION`,
                    {
                      color: PALETTE.green,
                      bg: PALETTE.greenTint,
                      border: PALETTE.greenBorder,
                      fontSize: 21,
                    },
                  ),
                ],
              }),
              flow(
                [
                  stepBox("Index", `${INDEXED_FILES} files parsed`, {
                    border: PALETTE.brandBorder,
                  }),
                  stepBox("Import graph", IMPORT_EDGES, {
                    border: PALETTE.brandBorder,
                    bg: PALETTE.brandTint,
                    accent: PALETTE.brandBright,
                  }),
                  stepBox(
                    `${DEPENDENTS_FOUND} Dependents`,
                    `${COUNT.format(DEPENDENTS.false_positives)} false`,
                    {
                      border: PALETTE.greenBorder,
                      bg: PALETTE.greenTint,
                      accent: PALETTE.green,
                    },
                  ),
                ],
                PALETTE.green,
              ),
              bar(DEPENDENTS_RECALL * 100, PALETTE.green, 22),
            ],
          }),
        ],
      }),
      cardFooter(
        `Dependents of ${TARGET_NAME} vs the TypeScript ${ORACLE.typescript_version} import graph`,
        LINKS.repository,
      ),
    ],
  });
}

/** Pixel sizes of one agent tile. */
interface TileDims {
  icon: number;
  cut: number;
  pill: number;
  bar: number;
  padX: number;
  padY: number;
}

/** One agent's aggregate: token cut, speedup, both token bars and the totals behind them. */
function agentTile(c: AgentFigures, dims: TileDims): ContainerNode {
  return container({
    style: {
      flex: 1,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      gap: 14,
      backgroundColor: PALETTE.card,
      border: `2px solid ${PALETTE.border}`,
      borderRadius: 20,
      paddingLeft: dims.padX,
      paddingRight: dims.padX,
      paddingTop: dims.padY,
      paddingBottom: dims.padY,
    },
    children: [
      container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 14 },
            children: [
              image({ src: c.icon, width: dims.icon, height: dims.icon }),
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
              text(c.cut, {
                color: PALETTE.brandBright,
                fontFamily: DISPLAY,
                fontSize: dims.cut,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
              pill(`${c.speedup}× faster`, {
                color: PALETTE.green,
                bg: PALETTE.greenTint,
                border: PALETTE.greenBorder,
                fontSize: dims.pill,
                padX: 14,
                padY: 6,
              }),
            ],
          }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 10 },
        children: [bar(100, PALETTE.barDef, dims.bar), bar(c.codemapPct, PALETTE.brand, dims.bar)],
      }),
      text(c.proof, { color: PALETTE.muted, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
    ],
  });
}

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
      cardHeader(`${TOKEN_CUT_RANGE} fewer tokens · ${CUT_SCOPE}`, { titleSize: 46 }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 22, flex: 1 },
        children: AGENT_FIGS.filter((_, index) => index % 2 === 0).map((_, rowIndex) =>
          container({
            style: { display: "flex", gap: 24, flex: 1 },
            children: AGENT_FIGS.slice(rowIndex * 2, rowIndex * 2 + 2).map((fig) =>
              agentTile(fig, { icon: 40, cut: 44, pill: 20, bar: 20, padX: 30, padY: 30 }),
            ),
          }),
        ),
      }),
      cardFooter(`Default (gray) vs. ${LINKS.name} (orange)`, `${LINKS.site}/benchmarks`),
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

/*
 * Each row is a graded measurement: codemap and the strongest default search against the same
 * ground truth. The last row states what codemap leaves to the language server, as its MCP
 * instructions do (`src/mcp.rs`).
 */
function buildCard03DecisionMatrix() {
  const rows = [
    {
      q: "Blast-radius dependents",
      cm: { dot: PALETTE.green, text: `${DEPENDENTS_FOUND} · ${SHARE.format(DEPENDENTS_RECALL)}` },
      grep: {
        dot: PALETTE.red,
        text: `${DEPENDENTS_GREP_FOUND} · ${SHARE.format(DEPENDENTS_GREP_RECALL)} (git grep)`,
      },
    },
    {
      q: "Covering tests",
      cm: { dot: PALETTE.green, text: `${TESTS_FOUND} · ${SHARE.format(TESTS_RECALL)}` },
      grep: {
        dot: PALETTE.red,
        text: `${TESTS_SEARCH_FOUND} · ${SHARE.format(TESTS_SEARCH_RECALL)} (file names)`,
      },
    },
    {
      q: `Top ${COUNT.format(WIDGETS.hubs.limit)} hubs`,
      cm: {
        dot: PALETTE.green,
        text: `${HUBS_FOUND} · ${SHARE.format(HUBS_AGREEMENT)} (PageRank)`,
      },
      grep: {
        dot: PALETTE.red,
        text: `${HUB_SEARCH_FOUND} · ${SHARE.format(HUB_SEARCH_RECALL)} (file names)`,
      },
    },
    {
      q: "Co-changed pairs",
      cm: { dot: PALETTE.green, text: `${COUPLING_FOUND} · 1 call` },
      grep: { dot: PALETTE.amber, text: `${GIT_LOG_FOUND} · ${GIT_LOG_CALLS}` },
    },
    {
      q: "Types & references",
      cm: { dot: PALETTE.muted, text: "Left to the LSP" },
      grep: { dot: PALETTE.green, text: "Editor LSP" },
    },
  ];
  const colW: [number, number, number] = [420, 520, 548];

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
      cardHeader(`${LINKS.name} vs. default search, graded`),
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
              cell(LINKS.name.toUpperCase(), colW[1], {
                color: PALETTE.brandBright,
                bg: PALETTE.brandTint,
                bold: true,
                size: 23,
              }),
              cell("DEFAULT SEARCH", colW[2], {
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
                  color: i === rows.length - 1 ? PALETTE.muted : PALETTE.brandBright,
                  bg: i === rows.length - 1 ? PALETTE.cardInset : "rgba(242, 106, 27, 0.08)",
                  size: 23,
                }),
                cell(r.grep, colW[2], { color: PALETTE.muted, size: 22, borderRight: false }),
              ],
            }),
          ),
        ],
      }),
      cardFooter(
        `Rows 1–3 vs tsc ${ORACLE.typescript_version} + Jest lists · row 4 vs ${PLANTED}`,
        LINKS.site,
        18,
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
                [
                  WIDGETS.languages.slice(0, 2).join(" · "),
                  WIDGETS.languages.slice(2).join(" · "),
                  "Git history (gix)",
                ],
                `${FIRST_SYNC} full index`,
              ),
              stageCard(
                "02 · GRAPH",
                "Local SQLite",
                [`PageRank hubs (${PAGERANK})`, "Blast radius & tests", "Cycles & [[boundaries]]"],
                `${INDEX_SIZE} SQLite index`,
                true,
              ),
              stageCard(
                "03 · DELIVER",
                "Hooks + MCP + CI",
                [
                  `${PRE_EDIT_FIRST} first pre-edit`,
                  "Read-only MCP tools",
                  "codemap diagnostics in CI",
                ],
                `${POST_EDIT_UNCHANGED} post-edit, no change`,
              ),
            ],
          }),
          container({
            style: { display: "flex", justifyContent: "center", alignItems: "center" },
            children: [agentLogoRow(LOGO_ICONS, LOGO_LG)],
          }),
        ],
      }),
      cardFooter(LINKS.brewInstall, LINKS.repository),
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
      cardHeader(`${HOOK_TOKENS} tokens of context in ${PRE_EDIT_FIRST}, before the first edit`, {
        titleSize: 50,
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
            `codemap hook pre-edit · ${TARGET_NAME}`,
            pill(`${PRE_EDIT_FIRST} · ${HOOK_TOKENS} tok`, {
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
                "Importers",
                `${COUNT.format(DIRECT.true_positives)} / ${COUNT.format(DIRECT.oracle_count)} direct · ${DEPENDENTS_FOUND} at any depth`,
                PALETTE.brandBright,
                PALETTE.brandBright,
              ),
              row(
                "Tests",
                `${TESTS_FOUND} tests (${SHARE.format(TESTS_RECALL)}) · ${COUNT.format(TESTS.false_positives)} false`,
                PALETTE.green,
                PALETTE.green,
              ),
              row("Also", "CODEOWNERS · main developer · co-changes", PALETTE.blue, PALETTE.blue),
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
                  text(`${BLAST_TOKEN_RATIO}× fewer tokens than the grep output`, {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 26,
                    fontWeight: 700,
                  }),
                  text(`counts vs ${ORACLE_NAME}`, {
                    color: PALETTE.green,
                    fontFamily: MONO,
                    fontSize: 20,
                    fontWeight: 700,
                  }),
                ],
              }),
            ],
          }),
        ],
      }),
      cardFooter(agentLogoRow(LOGO_ICONS, LOGO_SM), LINKS.repository),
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
      cardHeader(`${COUPLING_FOUND} planted co-change pairs in 1 call`),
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
                "Default: git log, per file",
                pill(`${PERCENT.format(COUPLING.git_log_recall_pct)} recall`, {
                  color: PALETTE.amber,
                  bg: PALETTE.amberTint,
                  border: PALETTE.amberBorder,
                  fontSize: 19,
                }),
              ),
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", gap: 14, padding: 22 },
                children: [
                  impactRow(
                    "[commits]",
                    `${COUNT.format(COUPLING.commits)} in the history`,
                    PALETTE.muted,
                  ),
                  impactRow("[calls]", GIT_LOG_CALLS, PALETTE.amber),
                  impactRow(
                    "[found]",
                    `${GIT_LOG_FOUND} pairs · ${COUNT.format(COUPLING.git_log_false_pairs)} false`,
                    PALETTE.amber,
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
                pill(`${OWNERSHIP_MS} · ${COUPLING_FOUND}`, {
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
                  impactRow(
                    "[false]",
                    `${COUNT.format(COUPLING.false_pairs)} false pairs`,
                    PALETTE.brandBright,
                  ),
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
                        `git log: ${GIT_LOG_FOUND} in ${GIT_LOG_CALLS} · ${LINKS.name}: ${COUPLING_FOUND} in 1`,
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
      cardFooter(`Ground truth: ${PLANTED}`, LINKS.repository),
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
      cardHeader("Import boundaries as config"),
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
                  gap: 6,
                  paddingLeft: 34,
                  paddingRight: 34,
                  paddingTop: 20,
                  paddingBottom: 20,
                },
                children: [
                  text("[[boundaries]]", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 22,
                    fontWeight: 700,
                  }),
                  text(`name = ${JSON.stringify(BOUNDARY.name)}`, {
                    color: PALETTE.ink,
                    fontFamily: MONO,
                    fontSize: 20,
                    fontWeight: 600,
                  }),
                  ...[
                    { key: "from", globs: BOUNDARY.from, color: PALETTE.green },
                    { key: "deny", globs: BOUNDARY.deny, color: PALETTE.red },
                  ].flatMap(({ key, globs, color }) =>
                    [
                      { line: `${key} = [`, indent: 0 },
                      ...globs.map((glob) => ({ line: `${JSON.stringify(glob)},`, indent: 28 })),
                      { line: "]", indent: 0 },
                    ].map(({ line, indent }) =>
                      text(line, {
                        color,
                        fontFamily: MONO,
                        fontSize: 20,
                        fontWeight: 600,
                        paddingLeft: indent,
                      }),
                    ),
                  ),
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
              windowDots("Where the rule is checked"),
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", gap: 20, padding: 28 },
                children: [
                  {
                    title: "codemap diagnostics",
                    body: "Every import against every rule",
                    note: "boundary_violations in --json; run it in CI",
                    color: PALETTE.brandBright,
                    bg: PALETTE.brandTint,
                    border: PALETTE.brandBorder,
                  },
                  {
                    title: `post-edit hook · ${POST_EDIT_UNCHANGED}`,
                    body: "The edited file's imports",
                    note: "Time measured on an unchanged file",
                    color: PALETTE.green,
                    bg: PALETTE.greenTint,
                    border: PALETTE.greenBorder,
                  },
                ].map((check) =>
                  container({
                    style: {
                      flex: 1,
                      display: "flex",
                      flexDirection: "column",
                      justifyContent: "center",
                      gap: 12,
                      backgroundColor: check.bg,
                      border: `2px solid ${check.border}`,
                      borderRadius: 16,
                      padding: 26,
                    },
                    children: [
                      text(check.title, {
                        color: check.color,
                        fontFamily: MONO,
                        fontSize: 22,
                        fontWeight: 700,
                      }),
                      text(check.body, {
                        color: PALETTE.ink,
                        fontFamily: MONO,
                        fontSize: 26,
                        fontWeight: 700,
                      }),
                      text(check.note, { color: PALETTE.muted, fontFamily: MONO, fontSize: 21 }),
                    ],
                  }),
                ),
              }),
            ],
          }),
        ],
      }),
      cardFooter(`Rule text read from this repository's .codemap.toml`, LINKS.repository),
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
          brandMark(ICONS.logo, LINKS.name, { logo: 42, font: 32, gap: 14 }),
          pill(`${String(slideNum).padStart(2, "0")} / ${String(totalSlides).padStart(2, "0")}`, {
            fontSize: 21,
            padX: 16,
            padY: 6,
          }),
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
      cardFooter(footerLeft, LINKS.name, 22),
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
        COUNT.format(DEPENDENTS_GREP.false_negatives),
        "Dependents git grep missed",
        `It found ${DEPENDENTS_GREP_FOUND} (${SHARE.format(DEPENDENTS_GREP_RECALL)})`,
        DEPENDENTS_GREP_RECALL * 100,
        PALETTE.amber,
        PALETTE.amberBorder,
        PALETTE.amberTint,
      ),
      statCard(
        TESTS_SEARCH_FOUND,
        "Tests found by file name",
        `${COUNT.format(TESTS_SEARCH.false_positives)} false hits · vs Jest lists`,
        TESTS_SEARCH_RECALL * 100,
        PALETTE.red,
        PALETTE.redBorder,
        PALETTE.redTint,
      ),
      statCard(
        SHARE.format(DEPENDENTS_RECALL),
        `codemap impact · ${COUNT.format(DEPENDENTS.false_positives)} false`,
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
    `${TOKEN_CUT_RANGE} fewer tokens: ${CUT_SCOPE}.`,
    AGENT_FIGS.map((fig) =>
      agentTile(fig, { icon: 38, cut: 42, pill: 21, bar: 18, padX: 28, padY: 22 }),
    ),
    "Swipe: automatic edit hooks ->",
    { titleSize: 40 },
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
    "Hooks on every session and edit.",
    [
      hookCard(
        "01 · SessionStart",
        SESSION_START,
        "Repository summary",
        SESSION_START_DOES,
        PALETTE.ink,
        PALETTE.border,
      ),
      hookCard(
        "02 · PreToolUse",
        `${PRE_EDIT_FIRST} · ${HOOK_TOKENS} tok`,
        "Context before the first edit",
        PRE_EDIT_DOES,
        PALETTE.brandBright,
        PALETTE.brandBorder,
      ),
      hookCard(
        "03 · PostToolUse",
        `${POST_EDIT_UNCHANGED}, no change`,
        "Import check after the edit",
        POST_EDIT_DOES,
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
              tile("LANGUAGES", LANGUAGES),
              tile("FULL INDEX", `${FIRST_SYNC} · ${INDEXED_FILES} files`),
            ],
          }),
          container({
            style: { flex: 1, display: "flex", gap: 20 },
            children: [
              tile("FIRST PRE-EDIT", `${PRE_EDIT_FIRST} · ${HOOK_TOKENS} tok`, PALETTE.green),
              tile("CI CHECK", "codemap diagnostics"),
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
          ...[
            { command: LINKS.brewInstall, color: PALETTE.ink },
            { command: LINKS.cargoInstall, color: PALETTE.muted },
            { command: LINKS.quickstart, color: PALETTE.green },
          ].map(({ command, color }) =>
            text(`$ ${command}`, { color, fontFamily: MONO, fontSize: 25, fontWeight: 700 }),
          ),
        ],
      }),
    ],
    LINKS.site,
  );
}

/* -------------------------------------------------------------------------- */
/* Shared CTA End-Card Builders                                               */
/* -------------------------------------------------------------------------- */

/** The sizes of one end card, per video shape. */
interface CtaLayout {
  width: number;
  height: number;
  gap: number;
  padding: number;
  mark: MarkDims;
  headline: number;
  subline: number;
  command: number;
  logos: LogoRowDims;
  /** The link printed under the logos, or none. */
  link: string | null;
}

const LANDSCAPE_CTA: CtaLayout = {
  width: 1920,
  height: 1080,
  gap: 34,
  padding: 80,
  mark: { logo: 76, font: 70, gap: 20 },
  headline: 52,
  subline: 28,
  command: 30,
  logos: LOGO_LG,
  link: null,
};
const SQUARE_CTA: CtaLayout = {
  width: 1080,
  height: 1080,
  gap: 30,
  padding: 64,
  mark: { logo: 64, font: 58, gap: 16 },
  headline: 44,
  subline: 24,
  command: 24,
  logos: LOGO_MD,
  link: null,
};
const VERTICAL_CTA: CtaLayout = {
  width: 1080,
  height: 1920,
  gap: 44,
  padding: 72,
  mark: { logo: 84, font: 74, gap: 22 },
  headline: 50,
  subline: 28,
  command: 26,
  logos: LOGO_MD,
  link: LINKS.site,
};

/** The end card of every video: the mark, a measured headline, the install commands and logos. */
function ctaCard(layout: CtaLayout, headline: string, subline: string): ContainerNode {
  return container({
    style: {
      width: layout.width,
      height: layout.height,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "center",
      alignItems: "center",
      gap: layout.gap,
      padding: layout.padding,
    },
    children: [
      brandMark(ICONS.logo, LINKS.name, layout.mark),
      text(headline, {
        color: PALETTE.ink,
        fontFamily: DISPLAY,
        fontSize: layout.headline,
        fontWeight: 700,
        letterSpacing: "-0.03em",
        lineHeight: 1.05,
      }),
      text(subline, {
        color: PALETTE.brandBright,
        fontFamily: MONO,
        fontSize: layout.subline,
        fontWeight: 700,
      }),
      container({
        style: {
          display: "flex",
          flexDirection: "column",
          gap: 14,
          backgroundColor: PALETTE.terminal,
          border: `2px solid ${PALETTE.brandBorder}`,
          borderRadius: 20,
          padding: 32,
        },
        children: [
          { command: LINKS.brewInstall, color: PALETTE.ink },
          { command: LINKS.quickstart, color: PALETTE.green },
        ].map(({ command, color }) =>
          text(`$ ${command}`, {
            color,
            fontFamily: MONO,
            fontSize: layout.command,
            fontWeight: 700,
          }),
        ),
      }),
      agentLogoRow(LOGO_ICONS, layout.logos),
      ...(layout.link === null
        ? []
        : [
            text(layout.link, {
              color: PALETTE.brandBright,
              fontFamily: MONO,
              fontSize: 28,
              fontWeight: 600,
            }),
          ]),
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
    cost: done ? DOLLARS.format(measured(run.cost_usd, `${run.mode} ${run.task} cost`)) : "…",
    lines: shown.map((step) => ({
      at: step.elapsed_ms / 1000,
      line: step.tools.length === 0 ? "> answer" : `> ${step.tools.join(" · ")}`,
      color,
    })),
  };
}

function renderRaceFrame(tSim: number, phase: "race" | "cta"): ContainerNode {
  if (phase === "cta") {
    return ctaCard(
      LANDSCAPE_CTA,
      [
        ...(RACE_CODEMAP_RECALL === undefined
          ? []
          : [`${PERCENT.format(RACE_CODEMAP_RECALL)} oracle recall.`]),
        `${RACE_SPEEDUP}× faster.`,
        `${RACE_TOKEN_CUT} tokens.`,
      ].join(" "),
      `${CLAUDE.name} on ${TARGET_NAME}: ${COUNT.format(RACE_DEFAULT_CALLS)} -> ${COUNT.format(RACE_CODEMAP_CALLS)} tool calls · ${RACE_COST_CUT} cost`,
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
            { l: "TIME", v: SECONDS.format(timeSec) },
            { l: "TOKENS", v: TOKEN_COUNT.format(tok) },
            { l: "COST", v: cost },
            { l: "CALLS", v: COUNT.format(calls) },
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
              text(s.line, { color: s.color, fontFamily: MONO, fontSize: 21, fontWeight: 600 }),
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
            `${SECONDS.format(RACE_DEFAULT_SEC)} · ${COUNT.format(RACE_DEFAULT.turns)} ${RACE_TURNS} · ${COUNT.format(RACE_DEFAULT_CALLS)} calls`,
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
          text("Default tools", {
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
            `${SECONDS.format(RACE_CODEMAP.duration_ms / 1000)} (${RACE_SPEEDUP}× faster) · ${COUNT.format(RACE_CODEMAP.turns)} ${RACE_TURNS} · ${COUNT.format(RACE_CODEMAP_CALLS)} calls`,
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
          text(`${LINKS.name} MCP tools`, {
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
      cardHeader(`${CLAUDE.name}: blast radius & tests for ${TARGET_NAME}`, { titleSize: 44 }),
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
              : pill("RUNNING", {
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
              : pill("RUNNING", {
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
      cardFooter("Replayed from the recorded runs, at their measured times", LINKS.site, 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 2: Fluid Lifecycle Guardrails (1080×1080 Square, ~18s)               */
/* -------------------------------------------------------------------------- */

function renderGuardrailFluidFrame(t: number): ContainerNode {
  if (t >= 14.8) {
    return ctaCard(SQUARE_CTA, "Context and checks around every edit.", HOOK_LINE);
  }

  /* Each stage shows its measured median and what the hook reports, once the stage is reached. */
  const s1Lines = [
    {
      at: 0.3,
      text: `Indexed ${INDEXED_FILES} files of ${WIDGETS.corpus.repo}`,
      color: PALETTE.ink,
    },
    { at: 1.4, text: SESSION_START_DOES, color: PALETTE.brandBright },
  ].filter((l) => t >= l.at);

  const s2Lines = [
    {
      at: 3.9,
      text: `Importers: ${COUNT.format(DIRECT.true_positives)} direct · ${DEPENDENTS_FOUND} at any depth (tsc)`,
      color: PALETTE.brandBright,
    },
    {
      at: 5.1,
      text: `Tests: ${TESTS_FOUND} (Jest lists)`,
      color: PALETTE.green,
    },
  ].filter((l) => t >= l.at);

  const s3Lines = [
    { at: 8.3, text: "Re-indexes the edited file", color: PALETTE.ink },
    { at: 9.6, text: "Reports unresolved imports & boundary rules", color: PALETTE.green },
  ].filter((l) => t >= l.at);

  interface ToneStyle {
    color: string;
    bg: string;
    border: string;
  }
  interface ToneMap {
    brand: ToneStyle;
    green: ToneStyle;
    dim: ToneStyle;
  }
  const toneMap: ToneMap = {
    brand: { color: PALETTE.brandBright, bg: PALETTE.brandTint, border: PALETTE.brandBorder },
    green: { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder },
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
      badge: SESSION_START,
      badgeTone: toneMap.brand,
      lines: s1Lines,
      border: t < 3.6 ? PALETTE.brandBorder : PALETTE.border,
    },
    {
      visible: t >= 3.6,
      title: "02 · PreToolUse, first edit",
      titleColor: PALETTE.brandBright,
      badge: t >= 3.6 ? `${PRE_EDIT_FIRST} · ${HOOK_TOKENS} tok` : "WAITING",
      badgeTone: t >= 3.6 ? toneMap.brand : toneMap.dim,
      lines: s2Lines,
      border: t >= 3.6 && t < 8.0 ? PALETTE.brandBorder : PALETTE.border,
    },
    {
      visible: t >= 8.0,
      title: "03 · PostToolUse",
      titleColor: PALETTE.green,
      badge: t < 8.0 ? "WAITING" : `${POST_EDIT_UNCHANGED}, no change`,
      badgeTone: t < 8.0 ? toneMap.dim : toneMap.green,
      lines: s3Lines,
      border: t < 8.0 ? PALETTE.borderSoft : PALETTE.greenBorder,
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
      cardHeader("Hooks around every edit", { titleSize: 48, compactLogo: true }),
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
      cardFooter("Each median from benches/codemap.rs on facebook/react", LINKS.name, 20),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 3: Index a monorepo (1920×1080)                                      */
/* -------------------------------------------------------------------------- */

/*
 * The commands appear in order; each result appears whole, with the median that measured it.
 * Install time is not measured, so the install command shows no time.
 */
function renderZeroTouchFrame(t: number): ContainerNode {
  if (t >= 12.5) {
    return ctaCard(
      LANDSCAPE_CTA,
      `Index ${WIDGETS.corpus.repo} in ${FIRST_SYNC}.`,
      `${SYNC_LINE} · ${PAGERANK} PageRank`,
    );
  }
  const indexed = t >= 5.2;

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
      cardHeader(`Index ${WIDGETS.corpus.repo} in ${FIRST_SYNC}`, { titleSize: 52 }),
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
            WIDGETS.corpus.repo,
            pill(indexed ? `INDEXED · ${FIRST_SYNC}` : `@ ${WIDGETS.corpus.commit.slice(0, 7)}`, {
              color: indexed ? PALETTE.green : PALETTE.brandBright,
              bg: indexed ? PALETTE.greenTint : PALETTE.brandTint,
              border: indexed ? PALETTE.greenBorder : PALETTE.brandBorder,
              fontSize: 20,
            }),
            22,
          ),
          container({
            style: { flex: 1, display: "flex", flexDirection: "column", gap: 22, padding: 34 },
            children: [
              text(`$ ${LINKS.brewInstall}`, {
                color: PALETTE.ink,
                fontFamily: MONO,
                fontSize: 30,
                fontWeight: 700,
              }),
              ...(t >= 2.4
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
                            ...(indexed
                              ? [
                                  text(`${INDEXED_FILES} files · ${FIRST_SYNC}`, {
                                    color: PALETTE.green,
                                    fontFamily: MONO,
                                    fontSize: 24,
                                    fontWeight: 700,
                                  }),
                                ]
                              : []),
                          ],
                        }),
                        ...(indexed
                          ? [
                              text(`${IMPORT_EDGES} · ${INDEX_SIZE} index`, {
                                color: PALETTE.muted,
                                fontFamily: MONO,
                                fontSize: 22,
                                fontWeight: 600,
                              }),
                            ]
                          : []),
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
                            text(`$ ${MAP_COMMAND}`, {
                              color: PALETTE.brandBright,
                              fontFamily: MONO,
                              fontSize: 22,
                              fontWeight: 700,
                            }),
                            pill(`${MAP_MS} · ${MAP_TOKEN_RATIO}× fewer tokens than the source`, {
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
      cardFooter(
        `Hub importer counts: codemap · tsc ${ORACLE.typescript_version}`,
        LINKS.repository,
        22,
      ),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 4: Every agent, default vs. codemap (1920×1080)                      */
/* -------------------------------------------------------------------------- */

/* The one time scale of the agent video: the longest default run finishes at 11 s. */
const BATTLE_SCALE = 11 / Math.max(...AGENT_FIGS.map((fig) => fig.defaultDurationMs));

function renderBattleRoyaleFrame(t: number): ContainerNode {
  if (t >= 15.5) {
    return ctaCard(
      LANDSCAPE_CTA,
      `${TOKEN_CUT_RANGE} fewer tokens.`,
      [
        CUT_SCOPE,
        `up to ${SPEEDUP_MAX}× faster`,
        ...(GRADED_RECALL_MIN === undefined
          ? []
          : [`${PERCENT.format(GRADED_RECALL_MIN)} oracle recall`]),
      ].join(" · "),
    );
  }

  /* Every run finishes at its measured aggregate wall time, on the one time scale. */
  const quad = (a: AgentFigures) => {
    const defFinishAt = a.defaultDurationMs * BATTLE_SCALE;
    const cmFinishAt = a.codemapDurationMs * BATTLE_SCALE;
    const cmDone = t >= cmFinishAt;
    const defDone = t >= defFinishAt;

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
                    text(a.cut, {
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
              : pill("RUNNING", {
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
            {
              label: "DEFAULT",
              done: defDone,
              tokens: a.defaultTokens,
              ink: PALETTE.muted,
              fill: PALETTE.barDef,
            },
            {
              label: LINKS.name.toUpperCase(),
              done: cmDone,
              tokens: a.codemapTokens,
              ink: PALETTE.green,
              fill: PALETTE.green,
            },
          ].map((run) =>
            container({
              style: { display: "flex", flexDirection: "column", gap: 8 },
              children: [
                container({
                  style: { display: "flex", justifyContent: "space-between" },
                  children: [
                    text(run.done ? `${run.label} (DONE)` : `${run.label} (RUNNING)`, {
                      color: run.done ? run.ink : PALETTE.amber,
                      fontFamily: MONO,
                      fontSize: 21,
                      fontWeight: 700,
                    }),
                    text(run.done ? `${TOKEN_COUNT.format(run.tokens)} tok` : "", {
                      color: PALETTE.ink,
                      fontFamily: MONO,
                      fontSize: 23,
                      fontWeight: 700,
                    }),
                  ],
                }),
                bar(
                  run.done
                    ? quotient(run.tokens, a.defaultTokens, `${a.name} default tokens`) * 100
                    : 0,
                  run.fill,
                  18,
                ),
              ],
            }),
          ),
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
      cardHeader(`${COUNT.format(AGENT_COUNT)} coding agents: default vs. ${LINKS.name}`, {
        titleSize: 50,
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 24, flex: 1 },
        children: AGENT_FIGS.filter((_, index) => index % 2 === 0).map((_, rowIndex) =>
          container({
            style: { display: "flex", gap: 28, flex: 1 },
            children: AGENT_FIGS.slice(rowIndex * 2, rowIndex * 2 + 2).map((fig) => quad(fig)),
          }),
        ),
      }),
      cardFooter(
        `Finish times to scale: 1 s here = ${SECONDS.format(1 / BATTLE_SCALE / 1000)} of run time`,
        `${LINKS.site}/benchmarks`,
        22,
      ),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 5: Co-change pairs (1920×1080)                                       */
/* -------------------------------------------------------------------------- */

function renderCoChangeFrame(t: number): ContainerNode {
  if (t >= 14.0) {
    return ctaCard(
      LANDSCAPE_CTA,
      "Find the files that change together.",
      `${COUPLING_FOUND} planted pairs in 1 call · ${OWNERSHIP_MS} · git log: ${GIT_LOG_FOUND} in ${GIT_LOG_CALLS}`,
    );
  }

  const edges = [
    { at: 5.5, tag: "[pair]", color: PALETTE.green, file: STRONGEST_PAIR_TEXT },
    { at: 6.8, tag: "[degree]", color: PALETTE.blue, file: STRONGEST_DEGREE_TEXT },
    { at: 8.1, tag: "[found]", color: PALETTE.green, file: `${COUPLING_FOUND} pairs` },
    {
      at: 10.7,
      tag: "[false]",
      color: PALETTE.brandBright,
      file: `${COUNT.format(COUPLING.false_pairs)} false pairs`,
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
      cardHeader(`${PLANTED}: co-change, graded`, { titleSize: 46 }),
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
                    pill(`${COUNT.format(COUPLING.commits)} commits`, { fontSize: 19 }),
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
                  backgroundColor: t >= 2.6 ? PALETTE.amberTint : PALETTE.card,
                  border: `2px solid ${t >= 2.6 ? PALETTE.amberBorder : PALETTE.border}`,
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
                      text("DEFAULT: GIT LOG PER FILE", {
                        color: PALETTE.amber,
                        fontFamily: MONO,
                        fontSize: 23,
                        fontWeight: 700,
                      }),
                      ...(t >= 2.6
                        ? [
                            pill(`${GIT_LOG_FOUND} PAIRS`, {
                              color: PALETTE.amber,
                              bg: PALETTE.amberTint,
                              border: PALETTE.amberBorder,
                              fontSize: 21,
                            }),
                          ]
                        : []),
                    ],
                  }),
                  text(`${GIT_LOG_CALLS} · false: ${COUNT.format(COUPLING.git_log_false_pairs)}`, {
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
                pill(t >= 10.7 ? `${COUPLING_FOUND} PAIRS · ${OWNERSHIP_MS}` : "1 CALL", {
                  color: t >= 10.7 ? PALETTE.green : PALETTE.brandBright,
                  bg: t >= 10.7 ? PALETTE.greenTint : PALETTE.brandTint,
                  border: t >= 10.7 ? PALETTE.greenBorder : PALETTE.brandBorder,
                  fontSize: 20,
                }),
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
      cardFooter(`Ground truth: ${PLANTED}`, LINKS.repository, 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 6: Package map against its source (1080×1080 Square)                 */
/* -------------------------------------------------------------------------- */

function renderContextCrushFrame(t: number): ContainerNode {
  if (t >= 13.0) {
    return ctaCard(
      SQUARE_CTA,
      `${MAP_TOKEN_RATIO}× fewer tokens. ${HUBS_FOUND} top hubs.`,
      `${MAP_DEFAULT_TOK} -> ${MAP_CODEMAP_TOK} tokens · map in ${MAP_MS}`,
    );
  }

  /* Each panel shows its measured figures whole once it appears. */
  const showDefault = t >= 1.2;
  const showCodemap = t >= 5.2;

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
        `${COUNT.format(MAP_PAYLOAD.file_count)} files: ${MAP_DEFAULT_TOK} -> ${MAP_CODEMAP_TOK} tokens`,
        { titleSize: 48, compactLogo: true },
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
              border: `2.5px solid ${showDefault ? PALETTE.redBorder : PALETTE.border}`,
              borderRadius: 22,
              padding: 32,
              opacity: showDefault ? 1 : 0.35,
            },
            children: [
              text("DEFAULT · READ THE PACKAGE SOURCE", {
                color: PALETTE.muted,
                fontFamily: MONO,
                fontSize: 22,
                fontWeight: 700,
              }),
              text(showDefault ? `${MAP_DEFAULT_TOK} tokens` : "", {
                color: PALETTE.red,
                fontFamily: DISPLAY,
                fontSize: 64,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
              bar(showDefault ? 100 : 0, PALETTE.red, 24),
              text(
                showDefault
                  ? `${MAP_DEFAULT_BYTES} · hub search by file name: ${HUB_SEARCH_FOUND}`
                  : "",
                { color: PALETTE.muted, fontFamily: MONO, fontSize: 22, fontWeight: 600 },
              ),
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
              border: `2.5px solid ${showCodemap ? PALETTE.brandBorder : PALETTE.borderSoft}`,
              borderRadius: 22,
              padding: 32,
              opacity: showCodemap ? 1 : 0.35,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("CODEMAP MAP · PAGERANK", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 22,
                    fontWeight: 700,
                  }),
                  ...(showCodemap
                    ? [
                        pill(`${MAP_TOKEN_RATIO}× FEWER · ${MAP_MS}`, {
                          color: PALETTE.green,
                          bg: PALETTE.greenTint,
                          border: PALETTE.greenBorder,
                          fontSize: 21,
                        }),
                      ]
                    : []),
                ],
              }),
              text(showCodemap ? `${MAP_CODEMAP_TOK_EXACT} tokens` : "", {
                color: PALETTE.green,
                fontFamily: DISPLAY,
                fontSize: 64,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
              bar(
                showCodemap
                  ? quotient(
                      MAP_PAYLOAD.codemap_tokens_o200k,
                      MAP_PAYLOAD.default_tokens_o200k,
                      "package_map payload",
                    ) * 100
                  : 0,
                PALETTE.green,
                24,
              ),
              text(
                showCodemap ? `${MAP_CODEMAP_BYTES} · ${HUBS_FOUND} top hubs vs tsc graph` : "",
                { color: PALETTE.ink, fontFamily: MONO, fontSize: 22, fontWeight: 600 },
              ),
            ],
          }),
        ],
      }),
      cardFooter(`$ ${MAP_COMMAND}`, LINKS.name, 18),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 7: Vertical 9:16 Short #1 — "Grep Is Lying" (1080×1920)             */
/* -------------------------------------------------------------------------- */

function renderVerticalShortGrepLie(t: number): ContainerNode {
  if (t >= 15.6) {
    return ctaCard(
      VERTICAL_CTA,
      `${SHARE.format(DEPENDENTS_RECALL)} of dependents found.`,
      `${DEPENDENTS_FOUND} vs TypeScript ${ORACLE.typescript_version} graph`,
    );
  }

  /* Each panel shows its graded figures whole once it appears. */
  const showGrep = t >= 2.2;
  const showCodemap = t >= 8.6;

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
          brandMark(ICONS.logo, LINKS.name, { logo: 44, font: 32, gap: 12 }),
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
              border: `2.5px solid ${showGrep ? PALETTE.redBorder : PALETTE.border}`,
              borderRadius: 26,
              padding: 40,
              opacity: showGrep ? 1 : 0.3,
            },
            children: [
              text("DEFAULT · GIT GREP Pipeline", {
                color: PALETTE.red,
                fontFamily: MONO,
                fontSize: 26,
                fontWeight: 700,
              }),
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "baseline" },
                children: [
                  text(showGrep ? `${DEPENDENTS_GREP_FOUND} deps` : "", {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 68,
                    fontWeight: 700,
                  }),
                  text(showGrep ? SHARE.format(DEPENDENTS_GREP_RECALL) : "", {
                    color: PALETTE.red,
                    fontFamily: MONO,
                    fontSize: 44,
                    fontWeight: 700,
                  }),
                ],
              }),
              bar(showGrep ? DEPENDENTS_GREP_RECALL * 100 : 0, PALETTE.red, 24),
              text(showGrep ? `Tests by file name: ${TESTS_SEARCH_FOUND} (Jest lists)` : "", {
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
              border: `2.5px solid ${showCodemap ? PALETTE.brandBorder : PALETTE.borderSoft}`,
              borderRadius: 26,
              padding: 40,
              opacity: showCodemap ? 1 : 0.25,
            },
            children: [
              text("CODEMAP IMPACT", {
                color: PALETTE.brandBright,
                fontFamily: MONO,
                fontSize: 26,
                fontWeight: 700,
              }),
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "baseline" },
                children: [
                  text(showCodemap ? `${DEPENDENTS_FOUND} deps` : "", {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 68,
                    fontWeight: 700,
                  }),
                  text(showCodemap ? SHARE.format(DEPENDENTS_RECALL) : "", {
                    color: PALETTE.green,
                    fontFamily: MONO,
                    fontSize: 44,
                    fontWeight: 700,
                  }),
                ],
              }),
              bar(showCodemap ? DEPENDENTS_RECALL * 100 : 0, PALETTE.brand, 24),
              text(showCodemap ? `Covering tests: ${TESTS_FOUND} (Jest lists)` : "", {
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
                            `${CLAUDE.name}, this task: ${RACE_SPEEDUP}× faster`,
                            `${RACE_COST_CUT} cost`,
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
      cardFooter(`vs TypeScript ${ORACLE.typescript_version} graph`, LINKS.name, 26),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 8: Vertical 9:16 Short #2 — Context Compression (1080×1920)          */
/* -------------------------------------------------------------------------- */

function renderVerticalShortContext(t: number): ContainerNode {
  if (t >= 14.0) {
    return ctaCard(
      VERTICAL_CTA,
      `${MAP_TOKEN_RATIO}× fewer tokens per map.`,
      `${TOKEN_CUT_RANGE} fewer agent tokens · ${CUT_SCOPE}`,
    );
  }

  /* The map's measured size replaces the source's once the map step is reached. */
  const mapped = t >= 4.0;
  const shownTok = mapped ? MAP_CODEMAP_TOK_EXACT : COUNT.format(MAP_PAYLOAD.default_tokens_o200k);
  const barPct = mapped
    ? quotient(
        MAP_PAYLOAD.codemap_tokens_o200k,
        MAP_PAYLOAD.default_tokens_o200k,
        "package_map payload",
      ) * 100
    : 100;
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
          brandMark(ICONS.logo, LINKS.name, { logo: 44, font: 32, gap: 12 }),
          text(
            `${COUNT.format(MAP_PAYLOAD.file_count)} files -> ${MAP_CODEMAP_TOK_EXACT} tokens.`,
            {
              color: PALETTE.ink,
              fontFamily: DISPLAY,
              fontSize: 56,
              fontWeight: 700,
              letterSpacing: "-0.035em",
              lineHeight: 1.04,
            },
          ),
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
              border: `2.5px solid ${mapped ? PALETTE.greenBorder : PALETTE.brandBorder}`,
              borderRadius: 26,
              padding: 40,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text(mapped ? `PAGERANK MAP (${MAP_MS})` : "THE PACKAGE SOURCE", {
                    color: PALETTE.muted,
                    fontFamily: MONO,
                    fontSize: 24,
                    fontWeight: 700,
                  }),
                  ...(mapped
                    ? [
                        pill(`${MAP_TOKEN_RATIO}× FEWER`, {
                          color: PALETTE.green,
                          bg: PALETTE.greenTint,
                          border: PALETTE.greenBorder,
                          fontSize: 23,
                        }),
                      ]
                    : []),
                ],
              }),
              text(`${shownTok} tokens`, {
                color: mapped ? PALETTE.green : PALETTE.brandBright,
                fontFamily: DISPLAY,
                fontSize: 82,
                fontWeight: 700,
                letterSpacing: "-0.04em",
              }),
              bar(barPct, mapped ? PALETTE.green : PALETTE.brand, 26),
              text(
                mapped
                  ? `${MAP_DEFAULT_BYTES} -> ${MAP_CODEMAP_BYTES} · ${HUBS_FOUND} top hubs vs tsc graph`
                  : MAP_DEFAULT_BYTES,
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
              text(`AGENT TOKENS · ${COUNT.format(TASK_COUNT)} TASKS`, {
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
                        pill(`${a.cut} · ${a.speedup}×`, { fontSize: 22, padX: 16, padY: 6 }),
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
      cardFooter(`$ ${MAP_COMMAND}`, LINKS.name, 18),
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

/** The duration and frame rate of the encoded file, as `ffprobe` reads them from its container. */
interface ProbedVideo {
  duration_s: number;
  fps: number;
}

/** One `ffprobe` value: the plain `default` writer without keys prints the value alone. */
function ffprobeValue(path: string, entry: string): string {
  return execFileSync(
    "ffprobe",
    [
      "-v",
      "error",
      "-select_streams",
      "v:0",
      "-show_entries",
      entry,
      "-of",
      "default=noprint_wrappers=1:nokey=1",
      path,
    ],
    { encoding: "utf8" },
  ).trim();
}

function probeVideo(path: string): ProbedVideo {
  const duration = Number(ffprobeValue(path, "format=duration"));
  /* `avg_frame_rate` is a rational, `num/den` (ffprobe documentation, "Stream"). */
  const [num, den] = ffprobeValue(path, "stream=avg_frame_rate").split("/").map(Number);
  if (!Number.isFinite(duration) || num === undefined || den === undefined) {
    throw new Error(`ffprobe read no duration or frame rate from ${path}`);
  }
  return {
    duration_s: Math.round(duration * 100) / 100,
    fps: quotient(num, den, `${path} frame rate`),
  };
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
    const t = Math.min(totalSec, Math.round(i * stepSec * 1000) / 1000);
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
        `✓ PNG ${spec.file} (${String(spec.width)}×${String(spec.height)}, ${BYTES.format(buf.length)})`,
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
      frames: raceFrames,
    },
    {
      file: "lifecycle-guardrails-square.mp4",
      gif: { file: "lifecycle-guardrails-square.gif", width: 760 },
      publicMedia: true,
      width: 1080,
      height: 1080,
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
    const probed = probeVideo(outPath);
    videoManifest.push({
      file: `videos/${spec.file}`,
      width: spec.width,
      height: spec.height,
      fps: probed.fps,
      duration_s: probed.duration_s,
      bytes,
    });
    console.log(
      `✓ MP4 ${spec.file} (${String(spec.width)}×${String(spec.height)}, ${String(probed.duration_s)} s, ${BYTES.format(bytes)})`,
    );

    if (spec.gif) {
      const gifPath = join(GIF_DIR, spec.gif.file);
      encodeMp4ToGif(outPath, gifPath, spec.gif.width);
      const gifBytes = statSync(gifPath).size;
      gifManifest.push({ file: `gifs/${spec.gif.file}`, width: spec.gif.width, bytes: gifBytes });
      console.log(
        `✓ GIF ${spec.gif.file} (${String(spec.gif.width)}px wide, ${BYTES.format(gifBytes)})`,
      );
    }
    return renderVideos(idx + 1);
  }
  await renderVideos(0);

  const manifest: MarketingManifest = {
    version: CRATE_VERSION,
    ...INPUT_HASHES,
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
