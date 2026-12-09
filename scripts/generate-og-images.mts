#!/usr/bin/env oxnode
/**
 * Generate rich, billboard-legible Open Graph & Social Preview cards from live benchmark data:
 *   - public/og/social-card.png (1200x630 — default docs site OG / X / Reddit / Discord card)
 *   - public/og/benchmarks-card.png (1200x630 — dedicated /benchmarks OG card)
 *   - public/og/github-social-preview.png (1280x640 — GitHub Settings > Social preview 2:1 card)
 *
 * Uses takumi-js + Hanken Grotesk & IBM Plex Mono fonts.
 */

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { render } from "takumi-js";
import { container, googleFonts, image, text } from "takumi-js/helpers";
import { z } from "zod";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`OG script must execute from a .mts module, got ${import.meta.filename}`);
}

const REPO_ROOT = resolve(import.meta.dirname, "..");
const OUT_DIR = join(REPO_ROOT, "public", "og");

const OgManifestSchema = z
  .object({
    version: z.string(),
    benchmarks_sha256: z.string(),
    cards: z.array(
      z.object({
        file: z.string(),
        width: z.number(),
        height: z.number(),
      }),
    ),
  })
  .strict();

const CargoMetadataSchema = z.object({
  packages: z.array(
    z.object({
      name: z.string(),
      version: z.string(),
    }),
  ),
});

const TaskRunSchema = z.object({
  total_tokens: z.number(),
  duration_ms: z.number(),
});

const BlastRadiusTaskSchema = z.object({
  default: TaskRunSchema.optional(),
  codemap: TaskRunSchema.optional(),
  total_reduction_pct: z.number(),
});

const AgentEntrySchema = z.object({
  aggregate: z.object({
    total_reduction_pct: z.number(),
  }),
  tasks: z.object({
    blast_radius: BlastRadiusTaskSchema.optional(),
  }),
});

const BenchmarksSchema = z.object({
  payloads: z.object({
    blast_radius: z.object({
      default_tokens_o200k: z.number(),
      codemap_tokens_o200k: z.number(),
    }),
    package_map: z.object({
      default_tokens_o200k: z.number(),
      codemap_tokens_o200k: z.number(),
    }),
  }),
  agents: z.object({
    claude: AgentEntrySchema,
    codex: AgentEntrySchema,
    antigravity: AgentEntrySchema,
    hermes: AgentEntrySchema,
  }),
});

function readCrateVersion(): string {
  const raw = execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], {
    cwd: REPO_ROOT,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });
  const meta = CargoMetadataSchema.parse(JSON.parse(raw));
  const pkg = meta.packages.find((entry) => entry.name === "ast-codemap");
  if (!pkg) {
    throw new Error("cargo metadata returned no ast-codemap package");
  }
  return pkg.version;
}

const CRATE_VERSION = readCrateVersion();
const BENCH_RAW = readFileSync(
  join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json"),
  "utf8",
);
const BENCH = BenchmarksSchema.parse(JSON.parse(BENCH_RAW));
const BENCH_SHA256 = createHash("sha256").update(BENCH_RAW, "utf8").digest("hex");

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
  card: "#151513",
  cardInset: "#1B1B18",
  border: "#2A2925",
  borderSoft: "#22211E",
  ink: "#F2F1EC",
  muted: "#B4B2AA",
  dim: "#828078",
  barTrack: "#242320",
  barDef: "#6E6C65",
  brand: "#F26A1B",
  brandBright: "#FF8A47",
  brandTint: "rgba(242, 106, 27, 0.18)",
  brandBorder: "rgba(242, 106, 27, 0.42)",
};

const DISPLAY = '"Hanken Grotesk"';
const MONO = '"IBM Plex Mono"';

type AgentId = "antigravity" | "codex" | "hermes" | "claude";

interface BlastRadiusRow {
  id: AgentId;
  name: string;
  icon: string;
  defTok: number;
  cmTok: number;
  pct: number;
  speed: string;
}

function getBlastRadiusRows(): BlastRadiusRow[] {
  const entries: { id: AgentId; name: string; icon: string }[] = [
    { id: "antigravity", name: "Antigravity", icon: ICONS.antigravity },
    { id: "codex", name: "Codex", icon: ICONS.codex },
    { id: "hermes", name: "Hermes", icon: ICONS.hermes },
    { id: "claude", name: "Claude Code", icon: ICONS.claude },
  ];
  const rows: BlastRadiusRow[] = [];
  for (const entry of entries) {
    const br = BENCH.agents[entry.id].tasks.blast_radius;
    if (!br?.default || !br.codemap) continue;
    rows.push({
      id: entry.id,
      name: entry.name,
      icon: entry.icon,
      defTok: br.default.total_tokens,
      cmTok: br.codemap.total_tokens,
      pct: br.total_reduction_pct,
      speed: (br.default.duration_ms / Math.max(1, br.codemap.duration_ms)).toFixed(1),
    });
  }
  return rows.toSorted((a, b) => b.pct - a.pct);
}

interface AgentBarOptions {
  nameSize?: number;
  badgeSize?: number;
  iconSize?: number;
  barHeight?: number;
  isLast?: boolean;
}

function agentBarRow(row: BlastRadiusRow, opts: AgentBarOptions = {}) {
  const nameSize = opts.nameSize ?? 21;
  const badgeSize = opts.badgeSize ?? 17;
  const iconSize = opts.iconSize ?? 22;
  const barHeight = opts.barHeight ?? 10;
  const maxTok = Math.max(row.defTok, row.cmTok, 1);
  const defPct = Math.round((row.defTok / maxTok) * 100);
  const cmPct = Math.max(8, Math.round((row.cmTok / maxTok) * 100));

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
              text(`−${String(Math.round(row.pct))}% · ${row.speed}×`, {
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
        children: [
          container({
            style: {
              display: "flex",
              width: "100%",
              height: barHeight,
              borderRadius: 999,
              backgroundColor: PALETTE.barTrack,
              overflow: "hidden",
            },
            children: [
              container({
                style: {
                  width: `${String(defPct)}%`,
                  height: barHeight,
                  borderRadius: 999,
                  backgroundColor: PALETTE.barDef,
                },
              }),
            ],
          }),
          container({
            style: {
              display: "flex",
              width: "100%",
              height: barHeight,
              borderRadius: 999,
              backgroundColor: PALETTE.barTrack,
              overflow: "hidden",
            },
            children: [
              container({
                style: {
                  width: `${String(cmPct)}%`,
                  height: barHeight,
                  borderRadius: 999,
                  backgroundColor: PALETTE.brand,
                },
              }),
            ],
          }),
        ],
      }),
    ],
  });
}

function agentLogoRow(opts: { tileSize?: number; iconSize?: number; gap?: number } = {}) {
  const tileSize = opts.tileSize ?? 44;
  const iconSize = opts.iconSize ?? 24;
  const gap = opts.gap ?? 10;
  const icons = [ICONS.claude, ICONS.codex, ICONS.antigravity, ICONS.hermes, ICONS.mcp];
  return container({
    style: {
      display: "flex",
      flexDirection: "row",
      flexWrap: "nowrap",
      alignItems: "center",
      gap,
    },
    children: icons.map((src) =>
      container({
        style: {
          width: tileSize,
          height: tileSize,
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          backgroundColor: PALETTE.card,
          border: `1.5px solid ${PALETTE.border}`,
          borderRadius: 11,
        },
        children: [image({ src, width: iconSize, height: iconSize })],
      }),
    ),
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
  const brRatio = Math.round(brTokDef / Math.max(1, brTokCm));

  const kpis = [
    { value: "148 / 148", label: "Blast radius + 21 tests" },
    { value: `${String(brRatio)}× smaller`, label: `Pre-edit context (${String(brTokCm)} tok)` },
    { value: "36 ms", label: "Incremental graph sync" },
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
          container({
            style: { display: "flex", alignItems: "center", gap: 12 },
            children: [
              image({ src: ICONS.logo, width: 38, height: 38 }),
              text("ast-codemap", {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: 30,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
            ],
          }),
          agentLogoRow({ tileSize: 42, iconSize: 24, gap: 10 }),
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
                  container({
                    style: { display: "flex", alignItems: "center", gap: 12 },
                    children: [
                      container({
                        style: { display: "flex", alignItems: "center", gap: 6 },
                        children: [
                          container({
                            style: {
                              width: 10,
                              height: 10,
                              borderRadius: 3,
                              backgroundColor: PALETTE.barDef,
                            },
                          }),
                          text("Default", {
                            color: PALETTE.muted,
                            fontFamily: MONO,
                            fontSize: 14,
                          }),
                        ],
                      }),
                      container({
                        style: { display: "flex", alignItems: "center", gap: 6 },
                        children: [
                          container({
                            style: {
                              width: 10,
                              height: 10,
                              borderRadius: 3,
                              backgroundColor: PALETTE.brand,
                            },
                          }),
                          text("Codemap", {
                            color: PALETTE.brandBright,
                            fontFamily: MONO,
                            fontSize: 14,
                            fontWeight: 600,
                          }),
                        ],
                      }),
                    ],
                  }),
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

      container({
        style: {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          marginTop: 14,
          paddingTop: 12,
          borderTop: `1px solid ${PALETTE.border}`,
        },
        children: [
          text("github.com/jmclaughlin724/ast-codemap", {
            color: PALETTE.muted,
            fontFamily: MONO,
            fontSize: 16.5,
            fontWeight: 500,
          }),
          text("jmclaughlin724.github.io/ast-codemap", {
            color: PALETTE.brandBright,
            fontFamily: MONO,
            fontSize: 16.5,
            fontWeight: 600,
          }),
        ],
      }),
    ],
  });
}

function buildBenchmarksCard() {
  const rows = getBlastRadiusRows();
  const maxAggPct = Math.round(
    Math.max(
      BENCH.agents.hermes.aggregate.total_reduction_pct,
      BENCH.agents.claude.aggregate.total_reduction_pct,
      BENCH.agents.codex.aggregate.total_reduction_pct,
      BENCH.agents.antigravity.aggregate.total_reduction_pct,
    ),
  );
  const mapPayloadRatio = Math.round(
    BENCH.payloads.package_map.default_tokens_o200k /
      Math.max(1, BENCH.payloads.package_map.codemap_tokens_o200k),
  );

  const accuracyTasks = [
    { label: "Blast Radius", defPct: 8.1, badge: "12 -> 148" },
    { label: "Covering Tests", defPct: 14.3, badge: "3 -> 21" },
    { label: "Core Hubs", defPct: 20.0, badge: "2 -> 10" },
    { label: "Symbol Defs", defPct: 3.2, badge: "3% -> 100%" },
    { label: "Git Co-Changes", defPct: 0.0, badge: "0 -> 6" },
  ];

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
          container({
            style: { display: "flex", alignItems: "center", gap: 14 },
            children: [
              image({ src: ICONS.logo, width: 38, height: 38 }),
              text("ast-codemap Benchmarks", {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: 32,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
            ],
          }),
          container({
            style: { display: "flex", alignItems: "center", gap: 16 },
            children: [
              container({
                style: { display: "flex", alignItems: "center", gap: 7 },
                children: [
                  container({
                    style: {
                      width: 12,
                      height: 12,
                      borderRadius: 3,
                      backgroundColor: PALETTE.barDef,
                    },
                  }),
                  text("Default", {
                    color: PALETTE.muted,
                    fontFamily: MONO,
                    fontSize: 16,
                    fontWeight: 600,
                  }),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 7 },
                children: [
                  container({
                    style: {
                      width: 12,
                      height: 12,
                      borderRadius: 3,
                      backgroundColor: PALETTE.brand,
                    },
                  }),
                  text("ast-codemap", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 16,
                    fontWeight: 600,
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
                  text(`4-task aggregate: up to −${String(maxAggPct)}% tokens`, {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 16,
                    fontWeight: 600,
                  }),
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
                  text("FINDING ACCURACY", {
                    color: PALETTE.ink,
                    fontFamily: MONO,
                    fontSize: 15,
                    fontWeight: 600,
                    letterSpacing: "0.05em",
                  }),
                  text("100% vs 0–20%", {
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
                          container({
                            style: {
                              display: "flex",
                              width: "100%",
                              height: 10,
                              borderRadius: 999,
                              backgroundColor: PALETTE.barTrack,
                              overflow: "hidden",
                            },
                            children: [
                              container({
                                style: {
                                  width: `${String(Math.max(3, t.defPct))}%`,
                                  height: 10,
                                  borderRadius: 999,
                                  backgroundColor: PALETTE.barDef,
                                },
                              }),
                            ],
                          }),
                          container({
                            style: {
                              display: "flex",
                              width: "100%",
                              height: 10,
                              borderRadius: 999,
                              backgroundColor: PALETTE.brand,
                            },
                          }),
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
                  text(`Up to ${String(mapPayloadRatio)}× smaller MCP payloads`, {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 16,
                    fontWeight: 600,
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
          marginTop: 16,
          paddingTop: 12,
          borderTop: `1px solid ${PALETTE.border}`,
        },
        children: [
          text("github.com/jmclaughlin724/ast-codemap", {
            color: PALETTE.muted,
            fontFamily: MONO,
            fontSize: 17,
            fontWeight: 500,
          }),
          text("jmclaughlin724.github.io/ast-codemap/benchmarks", {
            color: PALETTE.dim,
            fontFamily: MONO,
            fontSize: 17,
            fontWeight: 500,
          }),
        ],
      }),
    ],
  });
}

async function main(): Promise<void> {
  mkdirSync(OUT_DIR, { recursive: true });
  console.log("Loading Hanken Grotesk & IBM Plex Mono fonts via takumi-js...");
  const fonts = await googleFonts([
    { name: "Hanken Grotesk", weight: [400, 500, 600, 700] },
    { name: "IBM Plex Mono", weight: [400, 500, 600] },
  ]);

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
        `✓ Generated ${outPath} (${String(spec.width)}×${String(spec.height)}, ${(buf.length / 1024).toFixed(1)} KB)`,
      );
    }),
  );

  const manifest = OgManifestSchema.parse({
    version: CRATE_VERSION,
    benchmarks_sha256: BENCH_SHA256,
    cards: specs.map(({ file, width, height }) => ({ file, width, height })),
  });
  const manifestPath = join(OUT_DIR, "manifest.json");
  writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
  console.log(
    `✓ Wrote ${manifestPath} (v${manifest.version}, sha256=${BENCH_SHA256.slice(0, 12)}…)`,
  );
}

main().catch((err: unknown) => {
  console.error("Failed to generate OG images:", err);
  process.exit(1);
});
