#!/usr/bin/env node
/**
 * Generate rich, data-driven Open Graph & Social Preview cards from live benchmark data:
 *   - public/og/social-card.png (1200x630 — default docs site OG / X / Reddit / Discord card)
 *   - public/og/benchmarks-card.png (1200x630 — dedicated /benchmarks OG card)
 *   - public/og/github-social-preview.png (1280x640 — GitHub Settings > Social preview 2:1 card)
 *
 * Uses takumi-js (already installed by Blume) + Hanken Grotesk & IBM Plex Mono fonts.
 */

import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parse as parseToml } from "smol-toml";
import { render } from "takumi-js";
import { container, googleFonts, image, text } from "takumi-js/helpers";

const REPO_ROOT = resolve(import.meta.dirname, "..");
const OUT_DIR = join(REPO_ROOT, "public", "og");

const cargoPkg = parseToml(readFileSync(join(REPO_ROOT, "Cargo.toml"), "utf8")).package;
const VERSION = `v${cargoPkg.version}`;
const BENCH_RAW = readFileSync(
  join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json"),
  "utf8"
);
const BENCH = JSON.parse(BENCH_RAW);
const BENCH_SHA256 = createHash("sha256").update(BENCH_RAW, "utf8").digest("hex");

function svgDataUri(relPath) {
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
  muted: "#A4A29A",
  dim: "#76746D",
  barTrack: "#242320",
  barDef: "#6E6C65",
  brand: "#F26A1B",
  brandBright: "#FF8A47",
  brandTint: "rgba(242, 106, 27, 0.16)",
  brandBorder: "rgba(242, 106, 27, 0.35)",
};

const DISPLAY = '"Hanken Grotesk"';
const MONO = '"IBM Plex Mono"';

function fmtTok(n) {
  if (n < 1000) return `${Math.round(n)}`;
  return `${(n / 1000).toFixed(1)}k`;
}

function getBlastRadiusRows() {
  const order = ["antigravity", "codex", "hermes", "claude"];
  const shortNames = {
    codex: "Codex",
    hermes: "Hermes",
    claude: "Claude Code",
    antigravity: "Antigravity",
  };
  return order
    .map((id) => {
      const ag = BENCH.agents?.[id];
      const br = ag?.tasks?.blast_radius;
      if (!ag || !br?.default || !br?.codemap) return null;
      const defTok = br.default.total_tokens;
      const cmTok = br.codemap.total_tokens;
      const pct = br.total_reduction_pct;
      const speed = (br.default.duration_ms / Math.max(1, br.codemap.duration_ms)).toFixed(1);
      return {
        id,
        name: shortNames[id],
        icon: ICONS[id],
        defTok,
        cmTok,
        pct,
        speed,
      };
    })
    .filter(Boolean)
    .sort((a, b) => b.pct - a.pct);
}

function agentBarRow(row, compact = false) {
  const maxTok = Math.max(row.defTok, row.cmTok, 1);
  const defPct = Math.round((row.defTok / maxTok) * 100);
  const cmPct = Math.max(8, Math.round((row.cmTok / maxTok) * 100));
  return container({
    style: {
      display: "flex",
      flexDirection: "column",
      gap: compact ? 6 : 7,
      paddingTop: compact ? 8 : 10,
      paddingBottom: compact ? 8 : 10,
      borderBottom: `1px solid ${PALETTE.borderSoft}`,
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
            style: { display: "flex", alignItems: "center", gap: 9 },
            children: [
              image({ src: row.icon, width: 18, height: 18 }),
              text(row.name, {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: compact ? 15 : 16,
                fontWeight: 600,
              }),
            ],
          }),
          container({
            style: { display: "flex", alignItems: "center", gap: 8 },
            children: [
              text(`${fmtTok(row.defTok)} -> ${fmtTok(row.cmTok)} tok`, {
                color: PALETTE.muted,
                fontFamily: MONO,
                fontSize: compact ? 12 : 12.5,
                fontWeight: 500,
              }),
              container({
                style: {
                  display: "flex",
                  alignItems: "center",
                  backgroundColor: PALETTE.brandTint,
                  border: `1px solid ${PALETTE.brandBorder}`,
                  borderRadius: 6,
                  paddingLeft: 7,
                  paddingRight: 7,
                  paddingTop: 2,
                  paddingBottom: 2,
                },
                children: [
                  text(`−${Math.round(row.pct)}% · ${row.speed}× faster`, {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: compact ? 11 : 11.5,
                    fontWeight: 600,
                  }),
                ],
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
              height: 6,
              borderRadius: 999,
              backgroundColor: PALETTE.barTrack,
              overflow: "hidden",
            },
            children: [
              container({
                style: {
                  width: `${defPct}%`,
                  height: 6,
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
              height: 6,
              borderRadius: 999,
              backgroundColor: PALETTE.barTrack,
              overflow: "hidden",
            },
            children: [
              container({
                style: {
                  width: `${cmPct}%`,
                  height: 6,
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

function buildMainSocialCard({ width, height, padX, padY }) {
  const rows = getBlastRadiusRows();
  const brTokDef = BENCH.payloads?.blast_radius?.default_tokens_o200k ?? 19899;
  const brTokCm = BENCH.payloads?.blast_radius?.codemap_tokens_o200k ?? 455;
  const brBytesCm = ((BENCH.payloads?.blast_radius?.codemap_bytes ?? 2070) / 1000).toFixed(1);
  const brRatio = Math.round(brTokDef / Math.max(1, brTokCm));

  const agentPills = [
    { label: "Claude", icon: ICONS.claude },
    { label: "Codex", icon: ICONS.codex },
    { label: "Antigravity", icon: ICONS.antigravity },
    { label: "Hermes", icon: ICONS.hermes },
    { label: "MCP", icon: ICONS.mcp },
  ];

  const kpis = [
    { value: "148 / 148", label: "Blast radius", sub: "vs 12/148 Grep" },
    { value: `${brRatio}×`, label: "Fewer hook tok", sub: `${brTokCm} tok · ${brBytesCm} KB` },
    { value: "36.4 ms", label: "Stat sync", sub: "4,584 files" },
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
      paddingTop: padY,
      paddingBottom: padY - 6,
    },
    children: [
      // Top orange accent rule
      container({
        style: {
          display: "flex",
          flexDirection: "row",
          gap: 36,
          flex: 1,
          alignItems: "stretch",
        },
        children: [
          // Left Column: Brand + Value Prop + Agent Strip
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              width: width === 1280 ? 500 : 480,
              paddingTop: 4,
              paddingBottom: 4,
            },
            children: [
              // Brand lockup
              container({
                style: { display: "flex", alignItems: "center", gap: 12 },
                children: [
                  image({ src: ICONS.logo, width: 38, height: 38 }),
                  text("ast-codemap", {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 28,
                    fontWeight: 700,
                    letterSpacing: "-0.03em",
                  }),
                  container({
                    style: {
                      display: "flex",
                      alignItems: "center",
                      backgroundColor: PALETTE.cardInset,
                      border: `1px solid ${PALETTE.border}`,
                      borderRadius: 999,
                      paddingLeft: 10,
                      paddingRight: 10,
                      paddingTop: 4,
                      paddingBottom: 4,
                      marginLeft: 4,
                    },
                    children: [
                      text(`${VERSION} · Rust + SQLite`, {
                        color: PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 12,
                        fontWeight: 500,
                      }),
                    ],
                  }),
                ],
              }),

              // Headline + Subtitle
              container({
                style: { display: "flex", flexDirection: "column", gap: 16 },
                children: [
                  text("Instant AST repo map for AI coding agents", {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 44,
                    fontWeight: 700,
                    letterSpacing: "-0.04em",
                    lineHeight: 1.06,
                  }),
                  text(
                    "Stop burning tokens on blind Glob/Grep turns. Exact blast radius, covering tests, PageRank hubs & git co-changes — 100% local.",
                    {
                      color: PALETTE.muted,
                      fontFamily: DISPLAY,
                      fontSize: 18,
                      fontWeight: 400,
                      lineHeight: 1.45,
                    }
                  ),
                ],
              }),

              // Supported Agent Logo Strip
              container({
                style: { display: "flex", flexDirection: "column", gap: 10 },
                children: [
                  text("NATIVE PLUGINS, MCP & HOOKS", {
                    color: PALETTE.dim,
                    fontFamily: MONO,
                    fontSize: 11,
                    fontWeight: 600,
                    letterSpacing: "0.08em",
                  }),
                  container({
                    style: { display: "flex", flexWrap: "wrap", gap: 8 },
                    children: agentPills.map((ap) =>
                      container({
                        style: {
                          display: "flex",
                          alignItems: "center",
                          gap: 6,
                          backgroundColor: PALETTE.card,
                          border: `1px solid ${PALETTE.border}`,
                          borderRadius: 8,
                          paddingLeft: 9,
                          paddingRight: 10,
                          paddingTop: 6,
                          paddingBottom: 6,
                        },
                        children: [
                          image({ src: ap.icon, width: 15, height: 15 }),
                          text(ap.label, {
                            color: PALETTE.ink,
                            fontFamily: DISPLAY,
                            fontSize: 13,
                            fontWeight: 500,
                          }),
                        ],
                      })
                    ),
                  }),
                ],
              }),
            ],
          }),

          // Right Column: Measured Benchmark Panel
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              flex: 1,
              backgroundColor: PALETTE.card,
              border: `1px solid ${PALETTE.border}`,
              borderRadius: 16,
              paddingLeft: 24,
              paddingRight: 24,
              paddingTop: 20,
              paddingBottom: 18,
            },
            children: [
              // Panel header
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
                          width: 8,
                          height: 8,
                          borderRadius: 999,
                          backgroundColor: PALETTE.brand,
                        },
                      }),
                      text("HEADLESS TOKEN BENCHMARK · FACEBOOK/REACT", {
                        color: PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 11,
                        fontWeight: 600,
                        letterSpacing: "0.06em",
                      }),
                    ],
                  }),
                  container({
                    style: { display: "flex", alignItems: "center", gap: 10 },
                    children: [
                      container({
                        style: { display: "flex", alignItems: "center", gap: 5 },
                        children: [
                          container({
                            style: { width: 8, height: 8, borderRadius: 2, backgroundColor: PALETTE.barDef },
                          }),
                          text("Default", { color: PALETTE.dim, fontFamily: MONO, fontSize: 10.5 }),
                        ],
                      }),
                      container({
                        style: { display: "flex", alignItems: "center", gap: 5 },
                        children: [
                          container({
                            style: { width: 8, height: 8, borderRadius: 2, backgroundColor: PALETTE.brand },
                          }),
                          text("ast-codemap", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 10.5 }),
                        ],
                      }),
                    ],
                  }),
                ],
              }),

              // 4-Agent Blast Radius Token Rows
              container({
                style: { display: "flex", flexDirection: "column" },
                children: rows.map((r) => agentBarRow(r, true)),
              }),

              // Bottom 3-KPI strip
              container({
                style: {
                  display: "flex",
                  flexDirection: "row",
                  justifyContent: "space-between",
                  gap: 12,
                  paddingTop: 12,
                },
                children: kpis.map((k) =>
                  container({
                    style: {
                      display: "flex",
                      flexDirection: "column",
                      flex: 1,
                      backgroundColor: PALETTE.cardInset,
                      border: `1px solid ${PALETTE.borderSoft}`,
                      borderRadius: 10,
                      paddingLeft: 12,
                      paddingRight: 12,
                      paddingTop: 10,
                      paddingBottom: 10,
                    },
                    children: [
                      text(k.value, {
                        color: PALETTE.ink,
                        fontFamily: DISPLAY,
                        fontSize: 22,
                        fontWeight: 700,
                        letterSpacing: "-0.03em",
                      }),
                      text(k.label, {
                        color: PALETTE.brandBright,
                        fontFamily: MONO,
                        fontSize: 10.5,
                        fontWeight: 600,
                        marginTop: 2,
                      }),
                      text(k.sub, {
                        color: PALETTE.dim,
                        fontFamily: MONO,
                        fontSize: 10,
                        marginTop: 2,
                      }),
                    ],
                  })
                ),
              }),
            ],
          }),
        ],
      }),

      // Bottom Footer Rule
      container({
        style: {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          marginTop: 20,
          paddingTop: 14,
          borderTop: `1px solid ${PALETTE.border}`,
        },
        children: [
          text("github.com/jmclaughlin724/ast-codemap", {
            color: PALETTE.muted,
            fontFamily: MONO,
            fontSize: 14,
            fontWeight: 500,
          }),
          text("jmclaughlin724.github.io/ast-codemap", {
            color: PALETTE.dim,
            fontFamily: MONO,
            fontSize: 14,
            fontWeight: 500,
          }),
        ],
      }),
    ],
  });
}

function buildBenchmarksCard() {
  const rows = getBlastRadiusRows();
  const hermesAgg = BENCH.agents.hermes.aggregate;
  const claudeAgg = BENCH.agents.claude.aggregate;
  const codexAgg = BENCH.agents.codex.aggregate;
  const agyAgg = BENCH.agents.antigravity.aggregate;

  const brPayloadRatio = (
    (BENCH.payloads?.blast_radius?.default_tokens_o200k ?? 19899) /
    Math.max(1, BENCH.payloads?.blast_radius?.codemap_tokens_o200k ?? 455)
  ).toFixed(1);
  const mapPayloadRatio = Math.round(
    (BENCH.payloads?.package_map?.default_tokens_o200k ?? 378667) /
      Math.max(1, BENCH.payloads?.package_map?.codemap_tokens_o200k ?? 2436)
  );
  const symPayloadRatio = (
    (BENCH.payloads?.symbol_lookup?.default_tokens_o200k ?? 33258) /
    Math.max(1, BENCH.payloads?.symbol_lookup?.codemap_tokens_o200k ?? 1161)
  ).toFixed(1);

  const accuracyTasks = [
    { label: "Blast Radius", defPct: 8.1, defTxt: "12/148", cmTxt: "148/148" },
    { label: "Covering Tests", defPct: 14.3, defTxt: "3/21", cmTxt: "21/21" },
    { label: "Core Hubs", defPct: 20.0, defTxt: "2/10", cmTxt: "10/10" },
    { label: "Symbol Defs", defPct: 3.2, defTxt: "3.2%", cmTxt: "34/34" },
    { label: "Git Co-Changes", defPct: 0.0, defTxt: "0/6", cmTxt: "6/6" },
  ];

  return container({
    style: {
      width: 1200,
      height: 630,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 48,
      paddingRight: 48,
      paddingTop: 38,
      paddingBottom: 32,
    },
    children: [
      // Top header
      container({
        style: {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
        },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 12 },
            children: [
              image({ src: ICONS.logo, width: 34, height: 34 }),
              text("ast-codemap Benchmarks", {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: 28,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
            ],
          }),
          container({
            style: {
              display: "flex",
              alignItems: "center",
              gap: 8,
              backgroundColor: PALETTE.card,
              border: `1px solid ${PALETTE.border}`,
              borderRadius: 999,
              paddingLeft: 14,
              paddingRight: 14,
              paddingTop: 6,
              paddingBottom: 6,
            },
            children: [
              container({
                style: { width: 7, height: 7, borderRadius: 999, backgroundColor: PALETTE.brand },
              }),
              text(`facebook/react · 4,584 files · ${VERSION}`, {
                color: PALETTE.muted,
                fontFamily: MONO,
                fontSize: 12.5,
                fontWeight: 500,
              }),
            ],
          }),
        ],
      }),

      // Two-panel benchmark dashboard
      container({
        style: {
          display: "flex",
          flexDirection: "row",
          gap: 24,
          flex: 1,
          marginTop: 22,
        },
        children: [
          // Left Panel: Headless Agent Token Consumption
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              flex: 1.15,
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
                  text("HEADLESS AI AGENT TOKENS · BLAST RADIUS", {
                    color: PALETTE.ink,
                    fontFamily: MONO,
                    fontSize: 11.5,
                    fontWeight: 600,
                    letterSpacing: "0.05em",
                  }),
                  text("Default vs. ast-codemap MCP", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 11,
                    fontWeight: 500,
                  }),
                ],
              }),

              container({
                style: { display: "flex", flexDirection: "column" },
                children: rows.map((r) => agentBarRow(r, true)),
              }),

              container({
                style: {
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  backgroundColor: PALETTE.cardInset,
                  border: `1px solid ${PALETTE.borderSoft}`,
                  borderRadius: 10,
                  paddingLeft: 12,
                  paddingRight: 12,
                  paddingTop: 9,
                  paddingBottom: 9,
                  marginTop: 8,
                },
                children: [
                  text(
                    `Multi-task: Hermes -${hermesAgg.total_reduction_pct}% · Claude -${claudeAgg.total_reduction_pct}% · Codex -${codexAgg.total_reduction_pct}% · Agy -${agyAgg.total_reduction_pct}%`,
                    {
                      color: PALETTE.muted,
                      fontFamily: MONO,
                      fontSize: 10.5,
                      fontWeight: 500,
                    }
                  ),
                ],
              }),
            ],
          }),

          // Right Panel: 5-Task Finding Accuracy & Payload Compression
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              justifyContent: "space-between",
              flex: 0.85,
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
                  text("FINDING ACCURACY · 5 TASKS", {
                    color: PALETTE.ink,
                    fontFamily: MONO,
                    fontSize: 11.5,
                    fontWeight: 600,
                    letterSpacing: "0.05em",
                  }),
                  text("100% vs. 0–20%", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 11,
                    fontWeight: 600,
                  }),
                ],
              }),

              container({
                style: { display: "flex", flexDirection: "column", gap: 11, marginTop: 6 },
                children: accuracyTasks.map((t) =>
                  container({
                    style: { display: "flex", flexDirection: "column", gap: 5 },
                    children: [
                      container({
                        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                        children: [
                          text(t.label, {
                            color: PALETTE.ink,
                            fontFamily: DISPLAY,
                            fontSize: 14.5,
                            fontWeight: 600,
                          }),
                          text(`${t.defTxt} -> ${t.cmTxt}`, {
                            color: PALETTE.brandBright,
                            fontFamily: MONO,
                            fontSize: 12,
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
                              height: 6,
                              borderRadius: 999,
                              backgroundColor: PALETTE.barTrack,
                              overflow: "hidden",
                            },
                            children: [
                              container({
                                style: {
                                  width: `${Math.max(2, t.defPct)}%`,
                                  height: 6,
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
                              height: 6,
                              borderRadius: 999,
                              backgroundColor: PALETTE.brand,
                            },
                          }),
                        ],
                      }),
                    ],
                  })
                ),
              }),

              container({
                style: {
                  display: "flex",
                  justifyContent: "space-between",
                  backgroundColor: PALETTE.cardInset,
                  border: `1px solid ${PALETTE.borderSoft}`,
                  borderRadius: 10,
                  paddingLeft: 12,
                  paddingRight: 12,
                  paddingTop: 9,
                  paddingBottom: 9,
                  marginTop: 8,
                },
                children: [
                  text(`Payload tokens: ${brPayloadRatio}× Blast · ${mapPayloadRatio}× Map · ${symPayloadRatio}× Symbols`, {
                    color: PALETTE.muted,
                    fontFamily: MONO,
                    fontSize: 10.5,
                    fontWeight: 500,
                  }),
                ],
              }),
            ],
          }),
        ],
      }),

      // Footer
      container({
        style: {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          marginTop: 18,
          paddingTop: 12,
          borderTop: `1px solid ${PALETTE.border}`,
        },
        children: [
          text("github.com/jmclaughlin724/ast-codemap", {
            color: PALETTE.muted,
            fontFamily: MONO,
            fontSize: 13.5,
            fontWeight: 500,
          }),
          text("jmclaughlin724.github.io/ast-codemap/benchmarks", {
            color: PALETTE.dim,
            fontFamily: MONO,
            fontSize: 13.5,
            fontWeight: 500,
          }),
        ],
      }),
    ],
  });
}

async function main() {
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
      node: buildMainSocialCard({ width: 1200, height: 630, padX: 48, padY: 40 }),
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
      node: buildMainSocialCard({ width: 1280, height: 640, padX: 60, padY: 48 }),
    },
  ];

  for (const spec of specs) {
    const buf = await render(spec.node, {
      fonts,
      format: "png",
      width: spec.width,
      height: spec.height,
    });
    const outPath = join(OUT_DIR, spec.file);
    writeFileSync(outPath, buf);
    console.log(`✓ Generated ${outPath} (${spec.width}×${spec.height}, ${(buf.length / 1024).toFixed(1)} KB)`);
  }

  const manifest = {
    version: cargoPkg.version,
    benchmarks_sha256: BENCH_SHA256,
    cards: specs.map(({ file, width, height }) => ({ file, width, height })),
  };
  const manifestPath = join(OUT_DIR, "manifest.json");
  writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n", "utf8");
  console.log(`✓ Wrote ${manifestPath} (v${manifest.version}, sha256=${BENCH_SHA256.slice(0, 12)}…)`);
}

main().catch((err) => {
  console.error("Failed to generate OG images:", err);
  process.exit(1);
});
