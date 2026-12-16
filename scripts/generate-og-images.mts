#!/usr/bin/env oxnode

import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { render } from "takumi-js";
import type { ContainerNode } from "takumi-js";
import { container, googleFonts, image, text } from "takumi-js/helpers";
import {
  BYTES,
  COUNT,
  MILLISECONDS,
  MULTIPLE,
  SHARE,
  change,
  quotient,
} from "../components/scripts/format.ts";
import { PALETTE, agentLogoRow, bar, brandMark } from "./image-theme.ts";
import {
  DISPLAY,
  FONT_FAMILIES,
  MONO,
  REPO_ROOT,
  readAgentIcon,
  readBenchReport,
  readBrandIcons,
  readInputHashes,
  readOracleReport,
  readProductLinks,
  readVisualWidgets,
} from "./generated-inputs.mts";
import {
  benchComparison,
  bestBaseline,
  measured,
  measuredAgents,
  microMedianMs,
  oracleSymbols,
} from "./measurement-lookups.ts";
import type { OgManifest, OracleComparison } from "./report-types.ts";
import { validateOgManifest } from "./validators.mts";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`OG script must execute from a .mts module, got ${import.meta.filename}`);
}

const OUT_DIR = join(REPO_ROOT, "public", "og");

const BENCH = readBenchReport();
const INPUT_HASHES = readInputHashes();
const WIDGETS = readVisualWidgets();
const ORACLE = readOracleReport();
const LINKS = readProductLinks();
const ICONS = readBrandIcons();

const AGENTS = measuredAgents(BENCH);

interface BlastRadiusRow {
  name: string;
  icon: Uint8Array;
  defTok: number;
  cmTok: number;
  pct: number;
  speed: string;
}

function getBlastRadiusRows(): BlastRadiusRow[] {
  return AGENTS.map((agent) => {
    const br = benchComparison(agent, "blast_radius");
    if (!br.default || !br.codemap || br.total_reduction_pct === undefined) {
      throw new Error(`headless-agent-benchmarks.json: ${agent.id} has no blast_radius comparison`);
    }
    return {
      name: agent.name,
      icon: readAgentIcon(agent),
      defTok: br.default.total_tokens,
      cmTok: br.codemap.total_tokens,
      pct: br.total_reduction_pct,
      speed:
        br.default.duration_ms >= br.codemap.duration_ms
          ? `${MULTIPLE.format(quotient(br.default.duration_ms, br.codemap.duration_ms, `${agent.id} blast_radius speed`))}× faster`
          : `${MULTIPLE.format(quotient(br.codemap.duration_ms, br.default.duration_ms, `${agent.id} blast_radius slowdown`))}× slower`,
    };
  }).toSorted((a, b) => b.pct - a.pct);
}

function legend(size: number, swatch: number): ContainerNode {
  return container({
    style: { display: "flex", alignItems: "center", gap: 14 },
    children: [
      { label: "Default", color: PALETTE.barDef, ink: PALETTE.muted },
      { label: LINKS.name, color: PALETTE.brand, ink: PALETTE.brandBright },
    ].map((item) =>
      container({
        style: { display: "flex", alignItems: "center", gap: 6 },
        children: [
          container({
            style: { width: swatch, height: swatch, borderRadius: 3, backgroundColor: item.color },
          }),
          text(item.label, { color: item.ink, fontFamily: MONO, fontSize: size, fontWeight: 600 }),
        ],
      }),
    ),
  });
}

function linkFooter(sitePath: string, size: number): ContainerNode {
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      justifyContent: "space-between",
      marginTop: 14,
      paddingTop: 12,
      borderTop: `1px solid ${PALETTE.border}`,
    },
    children: [
      text(LINKS.repository, {
        color: PALETTE.muted,
        fontFamily: MONO,
        fontSize: size,
        fontWeight: 500,
      }),
      text(`${LINKS.site}${sitePath}`, {
        color: PALETTE.brandBright,
        fontFamily: MONO,
        fontSize: size,
        fontWeight: 600,
      }),
    ],
  });
}

interface AgentBarOptions {
  nameSize: number;
  badgeSize: number;
  iconSize: number;
  barHeight: number;
  isLast: boolean;
}

function agentBarRow(row: BlastRadiusRow, opts: AgentBarOptions) {
  const { nameSize, badgeSize, iconSize, barHeight } = opts;
  const maxTok = Math.max(row.defTok, row.cmTok);
  const defPct = quotient(row.defTok, maxTok, `${row.name} default tokens`) * 100;
  const cmPct = quotient(row.cmTok, maxTok, `${row.name} codemap tokens`) * 100;

  return container({
    style: {
      flex: 1,
      display: "flex",
      flexDirection: "column",
      justifyContent: "center",
      gap: 8,
      borderBottom: opts.isLast ? "none" : `1px solid ${PALETTE.borderSoft}`,
    },
    children: [
      container({
        style: {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
        },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 10 },
            children: [
              image({ src: row.icon, width: iconSize, height: iconSize }),
              text(row.name, {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: nameSize,
                fontWeight: 700,
              }),
            ],
          }),
          container({
            style: {
              display: "flex",
              alignItems: "center",
              backgroundColor: PALETTE.brandTint,
              border: `1px solid ${PALETTE.brandBorder}`,
              borderRadius: 8,
              paddingLeft: 10,
              paddingRight: 10,
              paddingTop: 3,
              paddingBottom: 3,
            },
            children: [
              text(`${change(row.pct)} · ${row.speed}`, {
                color: PALETTE.brandBright,
                fontFamily: MONO,
                fontSize: badgeSize,
                fontWeight: 600,
              }),
            ],
          }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 5 },
        children: [bar(defPct, PALETTE.barDef, barHeight), bar(cmPct, PALETTE.brand, barHeight)],
      }),
    ],
  });
}

function buildMainSocialCard({
  width,
  height,
  padX,
  padY,
}: {
  width: number;
  height: number;
  padX: number;
  padY: number;
}) {
  const rows = getBlastRadiusRows();
  const brTokDef = BENCH.payloads.blast_radius.default_tokens_o200k;
  const brTokCm = BENCH.payloads.blast_radius.codemap_tokens_o200k;
  const dependents = ORACLE.transitive_dependents.codemap;

  const kpis = [
    {
      value: `${COUNT.format(dependents.true_positives)} / ${COUNT.format(dependents.oracle_count)}`,
      label: `Dependents found, ${COUNT.format(dependents.false_positives)} false (vs tsc)`,
    },
    {
      value: `${COUNT.format(quotient(brTokDef, brTokCm, "blast-radius payload"))}× fewer tokens`,
      label: `Pre-edit context: ${COUNT.format(brTokCm)} tok vs grep output`,
    },
    {
      value: MILLISECONDS.format(microMedianMs(WIDGETS, "index/resync_unchanged")),
      label: "Re-sync with no file changed",
    },
  ];

  return container({
    style: {
      width,
      height,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: padX,
      paddingRight: padX,
      paddingTop: padY - 4,
      paddingBottom: padY - 10,
    },
    children: [
      container({
        style: {
          display: "flex",
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
        },
        children: [
          brandMark(ICONS.logo, LINKS.name, { logo: 38, font: 30, gap: 12 }),
          agentLogoRow([...AGENTS.map((agent) => readAgentIcon(agent)), ICONS.mcp], {
            tile: 42,
            icon: 24,
            gap: 10,
            radius: 11,
          }),
        ],
      }),

      container({
        style: { display: "flex", marginTop: 14 },
        children: [
          text("Instant AST repo map for AI coding agents", {
            color: PALETTE.ink,
            fontFamily: DISPLAY,
            fontSize: width === 1280 ? 50 : 47,
            fontWeight: 700,
            letterSpacing: "-0.035em",
            lineHeight: 1.05,
          }),
        ],
      }),

      container({
        style: {
          display: "flex",
          flexDirection: "row",
          gap: 22,
          flex: 1,
          marginTop: 18,
          alignItems: "stretch",
        },
        children: [
          container({
            style: {
              flex: 0.8,
              display: "flex",
              flexDirection: "column",
              gap: 12,
            },
            children: kpis.map((k) =>
              container({
                style: {
                  flex: 1,
                  display: "flex",
                  flexDirection: "column",
                  justifyContent: "center",
                  gap: 4,
                  backgroundColor: PALETTE.card,
                  border: `1px solid ${PALETTE.border}`,
                  borderRadius: 14,
                  paddingLeft: 22,
                  paddingRight: 20,
                },
                children: [
                  text(k.value, {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 36,
                    fontWeight: 700,
                    letterSpacing: "-0.03em",
                  }),
                  text(k.label, {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 17,
                    fontWeight: 600,
                  }),
                ],
              }),
            ),
          }),

          container({
            style: {
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              flex: 1.2,
              backgroundColor: PALETTE.card,
              border: `1px solid ${PALETTE.border}`,
              borderRadius: 16,
              paddingLeft: 22,
              paddingRight: 22,
              paddingTop: 16,
              paddingBottom: 14,
            },
            children: [
              container({
                style: {
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  paddingBottom: 10,
                  borderBottom: `1px solid ${PALETTE.border}`,
                },
                children: [
                  container({
                    style: { display: "flex", alignItems: "center", gap: 8 },
                    children: [
                      container({
                        style: {
                          width: 10,
                          height: 10,
                          borderRadius: 999,
                          backgroundColor: PALETTE.brand,
                        },
                      }),
                      text("BLAST RADIUS · TOKENS", {
                        color: PALETTE.ink,
                        fontFamily: MONO,
                        fontSize: 15,
                        fontWeight: 600,
                        letterSpacing: "0.05em",
                      }),
                    ],
                  }),
                  legend(14, 10),
                ],
              }),

              container({
                style: { flex: 1, display: "flex", flexDirection: "column" },
                children: rows.map((r, idx) =>
                  agentBarRow(r, {
                    nameSize: 20,
                    badgeSize: 16,
                    iconSize: 21,
                    barHeight: 11,
                    isLast: idx === rows.length - 1,
                  }),
                ),
              }),
            ],
          }),
        ],
      }),

      linkFooter("", 16.5),
    ],
  });
}

interface AccuracyRow {
  label: string;
  baselineRecall: number;
  codemapRecall: number;
  badge: string;
}

function oracleRow(
  label: string,
  task: OracleComparison,
  baselines: OracleComparison[],
): AccuracyRow {
  const baseline = bestBaseline(baselines, label);
  return {
    label,
    baselineRecall: measured(baseline.recall, `${label} baseline recall`),
    codemapRecall: measured(task.recall, `${label} codemap recall`),
    badge: `${COUNT.format(task.true_positives)} vs ${COUNT.format(baseline.true_positives)} of ${COUNT.format(task.oracle_count)}`,
  };
}

function buildBenchmarksCard() {
  const rows = getBlastRadiusRows();
  const largestCut = AGENTS.reduce((best, agent) =>
    agent.aggregate.total_reduction_pct > best.aggregate.total_reduction_pct ? agent : best,
  );
  const packageMap = BENCH.payloads.package_map;
  const mapPayloadRatio = quotient(
    packageMap.default_tokens_o200k,
    packageMap.codemap_tokens_o200k,
    "package_map payload",
  );

  const primarySymbolQuery = WIDGETS.symbols[0]?.query;
  if (primarySymbolQuery === undefined) {
    throw new Error("visual-widgets.json records no symbol query");
  }
  const primarySymbol = oracleSymbols(ORACLE, primarySymbolQuery).declarations;
  const accuracyTasks = [
    oracleRow(
      "Blast Radius",
      ORACLE.transitive_dependents.codemap,
      ORACLE.transitive_dependents.baselines,
    ),
    oracleRow("Covering Tests", ORACLE.covering_tests.codemap, ORACLE.covering_tests.baselines),
    oracleRow("Core Hubs", ORACLE.hubs.codemap, ORACLE.hubs.baselines),
    oracleRow("Symbol Defs", primarySymbol.codemap, primarySymbol.baselines),
  ];
  const recalls = accuracyTasks.map((task) => task.codemapRecall);
  const accuracyRange = `${SHARE.format(Math.min(...recalls))}–${SHARE.format(Math.max(...recalls))} found`;

  return container({
    style: {
      width: 1200,
      height: 630,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 44,
      paddingRight: 44,
      paddingTop: 32,
      paddingBottom: 26,
    },
    children: [
      container({
        style: {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
        },
        children: [
          brandMark(ICONS.logo, `${LINKS.name} Benchmarks`, { logo: 38, font: 32, gap: 14 }),
          legend(16, 12),
        ],
      }),

      container({
        style: {
          display: "flex",
          flexDirection: "row",
          gap: 22,
          flex: 1,
          marginTop: 20,
        },
        children: [
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              flex: 1.05,
              backgroundColor: PALETTE.card,
              border: `1px solid ${PALETTE.border}`,
              borderRadius: 16,
              paddingLeft: 22,
              paddingRight: 22,
              paddingTop: 18,
              paddingBottom: 16,
            },
            children: [
              container({
                style: {
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  paddingBottom: 10,
                  borderBottom: `1px solid ${PALETTE.border}`,
                },
                children: [
                  text("AGENT TOKENS · BLAST RADIUS", {
                    color: PALETTE.ink,
                    fontFamily: MONO,
                    fontSize: 15,
                    fontWeight: 600,
                    letterSpacing: "0.05em",
                  }),
                  text("Default vs MCP", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 15,
                    fontWeight: 600,
                  }),
                ],
              }),

              container({
                style: { flex: 1, display: "flex", flexDirection: "column" },
                children: rows.map((r, idx) =>
                  agentBarRow(r, {
                    nameSize: 19,
                    badgeSize: 17,
                    iconSize: 20,
                    barHeight: 11,
                    isLast: idx === rows.length - 1,
                  }),
                ),
              }),

              container({
                style: {
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                  backgroundColor: PALETTE.cardInset,
                  border: `1px solid ${PALETTE.borderSoft}`,
                  borderRadius: 10,
                  paddingLeft: 14,
                  paddingRight: 14,
                  paddingTop: 9,
                  paddingBottom: 9,
                  marginTop: 8,
                },
                children: [
                  text(
                    `${largestCut.name}, ${COUNT.format(BENCH.tasks.length)} tasks: ${change(largestCut.aggregate.total_reduction_pct)} tokens`,
                    {
                      color: PALETTE.brandBright,
                      fontFamily: MONO,
                      fontSize: 16,
                      fontWeight: 600,
                    },
                  ),
                ],
              }),
            ],
          }),

          container({
            style: {
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              flex: 0.95,
              backgroundColor: PALETTE.card,
              border: `1px solid ${PALETTE.border}`,
              borderRadius: 16,
              paddingLeft: 22,
              paddingRight: 22,
              paddingTop: 18,
              paddingBottom: 16,
            },
            children: [
              container({
                style: {
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  paddingBottom: 10,
                  borderBottom: `1px solid ${PALETTE.border}`,
                },
                children: [
                  text("RECALL VS TSC + JEST", {
                    color: PALETTE.ink,
                    fontFamily: MONO,
                    fontSize: 15,
                    fontWeight: 600,
                    letterSpacing: "0.05em",
                  }),
                  text(accuracyRange, {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 15,
                    fontWeight: 600,
                  }),
                ],
              }),

              container({
                style: { flex: 1, display: "flex", flexDirection: "column", marginTop: 6 },
                children: accuracyTasks.map((t) =>
                  container({
                    style: {
                      flex: 1,
                      display: "flex",
                      flexDirection: "column",
                      justifyContent: "center",
                      gap: 6,
                    },
                    children: [
                      container({
                        style: {
                          display: "flex",
                          justifyContent: "space-between",
                          alignItems: "center",
                        },
                        children: [
                          text(t.label, {
                            color: PALETTE.ink,
                            fontFamily: DISPLAY,
                            fontSize: 19,
                            fontWeight: 700,
                          }),
                          text(t.badge, {
                            color: PALETTE.brandBright,
                            fontFamily: MONO,
                            fontSize: 17,
                            fontWeight: 600,
                          }),
                        ],
                      }),
                      container({
                        style: { display: "flex", flexDirection: "column", gap: 4 },
                        children: [
                          bar(t.baselineRecall * 100, PALETTE.barDef, 10),
                          bar(t.codemapRecall * 100, PALETTE.brand, 10),
                        ],
                      }),
                    ],
                  }),
                ),
              }),

              container({
                style: {
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                  backgroundColor: PALETTE.cardInset,
                  border: `1px solid ${PALETTE.borderSoft}`,
                  borderRadius: 10,
                  paddingLeft: 14,
                  paddingRight: 14,
                  paddingTop: 9,
                  paddingBottom: 9,
                  marginTop: 8,
                },
                children: [
                  text(
                    `Package map: ${COUNT.format(mapPayloadRatio)}× fewer tokens than its ${COUNT.format(packageMap.file_count)} files`,
                    {
                      color: PALETTE.brandBright,
                      fontFamily: MONO,
                      fontSize: 16,
                      fontWeight: 600,
                    },
                  ),
                ],
              }),
            ],
          }),
        ],
      }),

      linkFooter("/benchmarks", 17),
    ],
  });
}

async function main(): Promise<void> {
  const manifestPath = join(OUT_DIR, "manifest.json");
  if (!process.argv.includes("--force") && existsSync(manifestPath)) {
    const existing: unknown = JSON.parse(readFileSync(manifestPath, "utf8"));
    if (
      validateOgManifest(existing) &&
      existing.benchmarks_sha256 === INPUT_HASHES.benchmarks_sha256 &&
      existing.visual_widgets_sha256 === INPUT_HASHES.visual_widgets_sha256 &&
      existing.oracle_sha256 === INPUT_HASHES.oracle_sha256 &&
      existing.cards.length === 3 &&
      existing.cards.every((card) => existsSync(join(OUT_DIR, card.file)))
    ) {
      console.log(`✓ ${manifestPath} up to date (input hashes match; pass --force to re-render)`);
      return;
    }
  }
  mkdirSync(OUT_DIR, { recursive: true });
  console.log("Loading Hanken Grotesk & IBM Plex Mono fonts via takumi-js...");
  const fonts = await googleFonts(FONT_FAMILIES);

  const specs = [
    {
      file: "social-card.png",
      width: 1200,
      height: 630,
      node: buildMainSocialCard({ width: 1200, height: 630, padX: 44, padY: 36 }),
    },
    {
      file: "benchmarks-card.png",
      width: 1200,
      height: 630,
      node: buildBenchmarksCard(),
    },
    {
      file: "github-social-preview.png",
      width: 1280,
      height: 640,
      node: buildMainSocialCard({ width: 1280, height: 640, padX: 52, padY: 42 }),
    },
  ];

  await Promise.all(
    specs.map(async (spec) => {
      const buf = await render(spec.node, {
        fonts,
        format: "png",
        width: spec.width,
        height: spec.height,
      });
      const outPath = join(OUT_DIR, spec.file);
      writeFileSync(outPath, buf);
      console.log(
        `✓ Generated ${outPath} (${String(spec.width)}×${String(spec.height)}, ${BYTES.format(buf.length)})`,
      );
    }),
  );

  const manifest: OgManifest = {
    ...INPUT_HASHES,
    cards: specs.map(({ file, width, height }) => ({ file, width, height })),
  };
  writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
  console.log(
    `✓ Wrote ${manifestPath} (benchmarks sha256=${INPUT_HASHES.benchmarks_sha256.slice(0, 12)}…)`,
  );
}

await main();
