#!/usr/bin/env node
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
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parse as parseToml } from "smol-toml";
import { render } from "takumi-js";
import { container, googleFonts, image, text } from "takumi-js/helpers";

const REPO_ROOT = resolve(import.meta.dirname, "..");
const IMG_DIR = join(REPO_ROOT, "marketing", "assets", "images");
const VID_DIR = join(REPO_ROOT, "marketing", "assets", "videos");
const GIF_DIR = join(REPO_ROOT, "marketing", "assets", "gifs");
const MANIFEST_PATH = join(REPO_ROOT, "marketing", "assets", "manifest.json");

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

function fmtTok(n) {
  if (n < 1000) return `${Math.round(n)}`;
  return `${Math.round(n / 1000)}k`;
}

function fmtComma(n) {
  return Math.round(n).toLocaleString("en-US");
}

function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

function easeOut(t) {
  const x = clamp(t, 0, 1);
  return 1 - Math.pow(1 - x, 3);
}

function pill(
  label,
  {
    color = PALETTE.brandBright,
    bg = PALETTE.brandTint,
    border = PALETTE.brandBorder,
    fontSize = 20,
    padX = 16,
    padY = 7,
  } = {}
) {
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

function cardHeader(kicker, title, badgeText, { titleSize = 54, kickerSize = 20, badgeSize = 20 } = {}) {
  return container({
    style: {
      display: "flex",
      alignItems: "flex-start",
      justifyContent: "space-between",
      gap: 24,
    },
    children: [
      container({
        style: { display: "flex", flexDirection: "column", gap: 8, flex: 1 },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 10 },
            children: [
              container({
                style: { width: 11, height: 11, borderRadius: 3, backgroundColor: PALETTE.brand },
              }),
              text(kicker, {
                color: PALETTE.brandBright,
                fontFamily: MONO,
                fontSize: kickerSize,
                fontWeight: 600,
                letterSpacing: "0.06em",
              }),
            ],
          }),
          text(title, {
            color: PALETTE.ink,
            fontFamily: DISPLAY,
            fontSize: titleSize,
            fontWeight: 700,
            letterSpacing: "-0.035em",
            lineHeight: 1.05,
          }),
        ],
      }),
      container({
        style: { display: "flex", alignItems: "center", gap: 14, paddingTop: 4 },
        children: [
          badgeText
            ? pill(badgeText, {
                color: PALETTE.muted,
                bg: PALETTE.card,
                border: PALETTE.border,
                fontSize: badgeSize,
              })
            : null,
          container({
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
        ].filter(Boolean),
      }),
    ],
  });
}

function cardFooter(leftText, rightText, fontSize = 20) {
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      justifyContent: "space-between",
      paddingTop: 16,
      borderTop: `1.5px solid ${PALETTE.border}`,
    },
    children: [
      text(leftText, {
        color: PALETTE.muted,
        fontFamily: MONO,
        fontSize,
        fontWeight: 500,
      }),
      text(rightText, {
        color: PALETTE.brandBright,
        fontFamily: MONO,
        fontSize,
        fontWeight: 600,
      }),
    ],
  });
}

function bar(pct, color, height = 16) {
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

function windowDots(title, rightBadge = null, titleSize = 20) {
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
    children: [
      container({
        style: { display: "flex", alignItems: "center", gap: 16 },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 9 },
            children: [
              container({ style: { width: 14, height: 14, borderRadius: 999, backgroundColor: "#E56350" } }),
              container({ style: { width: 14, height: 14, borderRadius: 999, backgroundColor: "#E2A632" } }),
              container({ style: { width: 14, height: 14, borderRadius: 999, backgroundColor: "#34B374" } }),
            ],
          }),
          text(title, { color: PALETTE.ink, fontFamily: MONO, fontSize: titleSize, fontWeight: 600 }),
        ],
      }),
      rightBadge,
    ].filter(Boolean),
  });
}

function agentPillStrip(size = "md") {
  const isLg = size === "lg";
  return container({
    style: { display: "flex", flexWrap: "wrap", gap: isLg ? 18 : 12, justifyContent: "center" },
    children: [
      { l: "Claude Code", i: ICONS.claude },
      { l: "Codex", i: ICONS.codex },
      { l: "Antigravity", i: ICONS.antigravity },
      { l: "Hermes", i: ICONS.hermes },
      { l: "Any MCP", i: ICONS.mcp },
    ].map((a) =>
      container({
        style: {
          display: "flex",
          alignItems: "center",
          gap: 10,
          backgroundColor: PALETTE.card,
          border: `1.5px solid ${PALETTE.border}`,
          borderRadius: 14,
          paddingLeft: isLg ? 20 : 16,
          paddingRight: isLg ? 22 : 18,
          paddingTop: isLg ? 13 : 10,
          paddingBottom: isLg ? 13 : 10,
        },
        children: [
          image({ src: a.i, width: isLg ? 28 : 24, height: isLg ? 28 : 24 }),
          text(a.l, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: isLg ? 24 : 21, fontWeight: 700 }),
        ],
      })
    ),
  });
}

/* -------------------------------------------------------------------------- */
/* 16:9 Social Graphics 01–04 (1600×900)                                      */
/* -------------------------------------------------------------------------- */

function buildCard01Anatomy() {
  const stepBox = (label, sub, { border = PALETTE.border, bg = PALETTE.cardInset, accent = PALETTE.ink } = {}) =>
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
        text(label, { color: accent, fontFamily: DISPLAY, fontSize: 32, fontWeight: 700, letterSpacing: "-0.025em" }),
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
      cardHeader("FACEBOOK/REACT · PIPELINE.TS", "Why Grep misses 92% of blast radius", "4,584 files"),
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
                  text("DEFAULT GREP + GLOB", { color: PALETTE.muted, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
                  pill("8.1% RECALL · 19,899 TOK BURNED", {
                    color: PALETTE.amber,
                    bg: PALETTE.amberTint,
                    border: PALETTE.amberBorder,
                    fontSize: 20,
                  }),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 18, flex: 1 },
                children: [
                  stepBox('Grep "Pipeline"', "40 raw text hits"),
                  arrow(PALETTE.amber),
                  stepBox("27 False Hits", "Docs & comments", {
                    border: PALETTE.amberBorder,
                    bg: PALETTE.amberTint,
                    accent: PALETTE.amber,
                  }),
                  arrow(PALETTE.red),
                  stepBox("12 / 148 Callers", "0 / 21 Glob tests", {
                    border: PALETTE.redBorder,
                    bg: PALETTE.redTint,
                    accent: PALETTE.red,
                  }),
                ],
              }),
              bar(8.1, PALETTE.red, 16),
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
                  text("AST-CODEMAP · RUST AST GRAPH", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
                  pill("100% RECALL · 455 TOK (44× SMALLER)", {
                    color: PALETTE.green,
                    bg: PALETTE.greenTint,
                    border: PALETTE.greenBorder,
                    fontSize: 20,
                  }),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 18, flex: 1 },
                children: [
                  stepBox("PreToolUse Hook", "Fires in 4.1 ms", { border: PALETTE.brandBorder }),
                  arrow(PALETTE.brand),
                  stepBox("Barrel AST Filter", "8,380 exact edges", {
                    border: PALETTE.brandBorder,
                    bg: PALETTE.brandTint,
                    accent: PALETTE.brandBright,
                  }),
                  arrow(PALETTE.green),
                  stepBox("148 / 148 Callers", "21 / 21 test suites", {
                    border: PALETTE.greenBorder,
                    bg: PALETTE.greenTint,
                    accent: PALETTE.green,
                  }),
                ],
              }),
              bar(100, PALETTE.green, 16),
            ],
          }),
        ],
      }),
      cardFooter("cargo run --release --example agent_vs_codemap", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

function buildCard02Scorecard() {
  const claude = BENCH.agents.claude;
  const agy = BENCH.agents.antigravity;
  const hermes = BENCH.agents.hermes;
  const codex = BENCH.agents.codex;

  const cards = [
    {
      name: "Nous Hermes",
      icon: ICONS.hermes,
      delta: `-${hermes.aggregate.total_reduction_pct}%`,
      speed: `${(hermes.aggregate.default_duration_ms / hermes.aggregate.codemap_duration_ms).toFixed(1)}× faster`,
      proof: `397k -> 137k tok · Symbol 4.7× faster`,
      pctLeft: (hermes.aggregate.codemap_total_tokens / hermes.aggregate.default_total_tokens) * 100,
    },
    {
      name: "Claude Code",
      icon: ICONS.claude,
      delta: `-${claude.aggregate.total_reduction_pct}%`,
      speed: `${(claude.aggregate.default_duration_ms / claude.aggregate.codemap_duration_ms).toFixed(1)}× faster`,
      proof: `27 -> 7 turns · -47% cost · 100% recall`,
      pctLeft: (claude.aggregate.codemap_total_tokens / claude.aggregate.default_total_tokens) * 100,
    },
    {
      name: "OpenAI Codex",
      icon: ICONS.codex,
      delta: `-${codex.aggregate.total_reduction_pct}%`,
      speed: `${(codex.aggregate.default_duration_ms / codex.aggregate.codemap_duration_ms).toFixed(1)}× faster`,
      proof: `Blast Radius -57% · 3.1× faster`,
      pctLeft: (codex.aggregate.codemap_total_tokens / codex.aggregate.default_total_tokens) * 100,
    },
    {
      name: "Antigravity",
      icon: ICONS.antigravity,
      delta: `-${agy.aggregate.total_reduction_pct}%`,
      speed: `${(agy.aggregate.default_duration_ms / agy.aggregate.codemap_duration_ms).toFixed(1)}× faster`,
      proof: `Blast -72% (4.0×) · 0 spills · 100% recall`,
      pctLeft: (agy.aggregate.codemap_total_tokens / agy.aggregate.default_total_tokens) * 100,
    },
  ];

  const agentTile = (c) =>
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
                text(c.name, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 34, fontWeight: 700 }),
              ],
            }),
            container({
              style: { display: "flex", alignItems: "center", gap: 12 },
              children: [
                text(c.delta, { color: PALETTE.brandBright, fontFamily: DISPLAY, fontSize: 44, fontWeight: 700, letterSpacing: "-0.03em" }),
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
          style: { display: "flex", flexDirection: "column", gap: 10 },
          children: [bar(100, PALETTE.barDef, 15), bar(c.pctLeft, PALETTE.brand, 15)],
        }),
        text(c.proof, { color: PALETTE.muted, fontFamily: MONO, fontSize: 22, fontWeight: 600 }),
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
      cardHeader("HEADLESS A/B BENCHMARK · FACEBOOK/REACT", "43%–65% fewer tokens across 4 agents", `4,584 files · ${VERSION}`),
      container({
        style: { display: "flex", flexDirection: "column", gap: 22, flex: 1 },
        children: [
          container({ style: { display: "flex", gap: 24, flex: 1 }, children: [agentTile(cards[0]), agentTile(cards[1])] }),
          container({ style: { display: "flex", gap: 24, flex: 1 }, children: [agentTile(cards[2]), agentTile(cards[3])] }),
        ],
      }),
      cardFooter("Default Glob/Grep (gray) vs. ast-codemap (orange) · 100% recall", "jmclaughlin724.github.io/ast-codemap/benchmarks"),
    ],
  });
}

function buildCard03DecisionMatrix() {
  const rows = [
    { q: "Blast radius & tests", cm: { dot: PALETTE.brandBright, text: "100% (4.1 ms)" }, lsp: { dot: PALETTE.amber, text: "Single-symbol" }, grep: { dot: PALETTE.red, text: "Misses 92%" }, rag: { dot: PALETTE.amber, text: "Top-K guess" } },
    { q: "Architecture hubs", cm: { dot: PALETTE.brandBright, text: "PageRank (8 ms)" }, lsp: { dot: PALETTE.red, text: "None" }, grep: { dot: PALETTE.red, text: "20% by name" }, rag: { dot: PALETTE.red, text: "No graph" } },
    { q: ".sql & git co-changes", cm: { dot: PALETTE.brandBright, text: "gix + SQL AST" }, lsp: { dot: PALETTE.red, text: "No git" }, grep: { dot: PALETTE.red, text: "0% match" }, rag: { dot: PALETTE.red, text: "No commits" } },
    { q: "Layer & cycle gates", cm: { dot: PALETTE.brandBright, text: "9.9 ms live" }, lsp: { dot: PALETTE.red, text: "No rules" }, grep: { dot: PALETTE.red, text: "Unresolved" }, rag: { dot: PALETTE.red, text: "Cannot gate" } },
    { q: "Types & go-to-def", cm: { dot: PALETTE.muted, text: "Pairs with LSP" }, lsp: { dot: PALETTE.green, text: "Compiler AST" }, grep: { dot: PALETTE.red, text: "Text only" }, rag: { dot: PALETTE.red, text: "Text only" } },
  ];
  const colW = [368, 300, 270, 275, 275];
  const cell = (val, width, { color = PALETTE.muted, bg = "transparent", bold = false, size = 22, borderRight = true } = {}) => {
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
          ? [container({ style: { width: 10, height: 10, borderRadius: 999, backgroundColor: dotColor, flexShrink: 0 } })]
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
      cardHeader("PICK THE RIGHT TOOL LAYER", "ast-codemap vs. LSP vs. Grep vs. RAG", "Complements LSP"),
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
            style: { display: "flex", height: 78, backgroundColor: PALETTE.terminal, borderBottom: `2px solid ${PALETTE.border}` },
            children: [
              cell("CAPABILITY", colW[0], { color: PALETTE.dim, bold: true, size: 21 }),
              cell("AST-CODEMAP", colW[1], { color: PALETTE.brandBright, bg: PALETTE.brandTint, bold: true, size: 22 }),
              cell("EDITOR LSP", colW[2], { color: PALETTE.ink, bold: true, size: 21 }),
              cell("GLOB / GREP", colW[3], { color: PALETTE.muted, bold: true, size: 21 }),
              cell("VECTOR RAG", colW[4], { color: PALETTE.muted, bold: true, size: 21, borderRight: false }),
            ],
          }),
          ...rows.map((r, i) =>
            container({
              style: { flex: 1, display: "flex", borderBottom: i < rows.length - 1 ? `1.5px solid ${PALETTE.borderSoft}` : "none" },
              children: [
                cell(r.q, colW[0], { color: PALETTE.ink, bold: true, size: 25 }),
                cell(r.cm, colW[1], {
                  color: i === 4 ? PALETTE.muted : PALETTE.brandBright,
                  bg: i === 4 ? PALETTE.cardInset : "rgba(242, 106, 27, 0.08)",
                  size: 22,
                }),
                cell(r.lsp, colW[2], { color: i === 4 ? PALETTE.green : PALETTE.muted, size: 21 }),
                cell(r.grep, colW[3], { color: PALETTE.dim, size: 21 }),
                cell(r.rag, colW[4], { color: PALETTE.dim, size: 21, borderRight: false }),
              ],
            })
          ),
        ],
      }),
      cardFooter("100% local · 0 cloud bytes · MIT Open Source", "jmclaughlin724.github.io/ast-codemap"),
    ],
  });
}

function buildCard04Ecosystem() {
  const stageCard = (num, title, items, footerText, highlight = false) =>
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
            text(num, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 20, fontWeight: 700, letterSpacing: "0.06em" }),
            text(title, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 36, fontWeight: 700, letterSpacing: "-0.025em" }),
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
              children: [text(it, { color: PALETTE.ink, fontFamily: MONO, fontSize: 22, fontWeight: 600 })],
            })
          ),
        }),
        text(footerText, { color: highlight ? PALETTE.brandBright : PALETTE.green, fontFamily: MONO, fontSize: 20, fontWeight: 700 }),
      ],
    });

  const hosts = [
    { name: "Claude Code", icon: ICONS.claude },
    { name: "OpenAI Codex", icon: ICONS.codex },
    { name: "Antigravity", icon: ICONS.antigravity },
    { name: "Nous Hermes", icon: ICONS.hermes },
    { name: "Cursor · Zed", icon: ICONS.mcp },
  ];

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
      cardHeader("SINGLE RUST BINARY · ZERO DAEMONS", "One local repo graph for every AI agent", "0 cloud bytes"),
      container({
        style: { display: "flex", flexDirection: "column", gap: 20, flex: 1 },
        children: [
          container({
            style: { display: "flex", gap: 22, flex: 1 },
            children: [
              stageCard("01 · PARSE", "6 Languages + Git", ["TS / JS (oxc)", "Rust · Python · Go", "SQL + gix history"], "868 ms cold · 36 ms sync"),
              stageCard(
                "02 · GRAPH",
                "Local SQLite v3",
                ["PageRank hubs (7.6 ms)", "Barrel blast radius", "Cycles & [[boundaries]]"],
                "12 MiB on React · 0 cloud",
                true
              ),
              stageCard("03 · DELIVER", "Hooks + MCP + CI", ["4.1 ms PreToolUse", "7 read-only MCP tools", "GitHub Actions PR gate"], "MIT · Single binary"),
            ],
          }),
          container({
            style: { display: "flex", gap: 16 },
            children: hosts.map((h) =>
              container({
                style: {
                  flex: 1,
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                  gap: 12,
                  backgroundColor: PALETTE.card,
                  border: `1.5px solid ${PALETTE.border}`,
                  borderRadius: 14,
                  paddingTop: 16,
                  paddingBottom: 16,
                },
                children: [
                  image({ src: h.icon, width: 28, height: 28 }),
                  text(h.name, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 22, fontWeight: 700 }),
                ],
              })
            ),
          }),
        ],
      }),
      cardFooter("brew install jmclaughlin724/tap/ast-codemap", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* 16:9 Bookmark-Worthy Terminal & Code Shot Cards 05–08 (1600×900)           */
/* -------------------------------------------------------------------------- */

function buildCard05PreToolUseShot() {
  const row = (label, val, color = PALETTE.ink, labelColor = PALETTE.muted) =>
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
        text(label, { color: labelColor, fontFamily: MONO, fontSize: 23, fontWeight: 700, width: 240 }),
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
      cardHeader("AUTOMATIC PRETOOLUSE HOOK · ZERO TOOL CALLS", "455 tokens injected in 4.1 ms before edit", "44× smaller"),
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
            pill("4.1 ms · 455 tok", { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder, fontSize: 20 })
          ),
          container({
            style: { flex: 1, display: "flex", flexDirection: "column", gap: 14, padding: 26 },
            children: [
              row("Blast radius", "148 dependents (4 direct, 144 via barrels)", PALETTE.brandBright, PALETTE.brandBright),
              row("Test suites", "21 suites (DisjointSet-test, Logger-test, +19)", PALETTE.green, PALETTE.green),
              row("CODEOWNERS", "@facebook/react-compiler (3.0 ms lookup)", PALETTE.blue, PALETTE.blue),
              row("Co-changes", "Entrypoint/Options.ts (78% · 14 commits)", PALETTE.amber, PALETTE.amber),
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
                  text("Skips 9 blind Grep turns & runs all 21 covering tests", {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 26,
                    fontWeight: 700,
                  }),
                  text("100% recall", { color: PALETTE.green, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
                ],
              }),
            ],
          }),
        ],
      }),
      cardFooter("Works in Claude Code, Codex, Antigravity & Hermes", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

function buildCard06SqlCrossLangShot() {
  const codeBlock = (title, lines, color) =>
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
        ...lines.map((l) => text(l, { color: PALETTE.ink, fontFamily: MONO, fontSize: 21, fontWeight: 500 })),
      ],
    });

  const impactRow = (tag, file, color) =>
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
      cardHeader(`${VERSION} · NATIVE SQL AST + EMBEDDED EDGES`, "Edit .sql — catch every Rust, Go & TS caller", "9 SQL dialects"),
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
                  codeBlock("db/002_active_users.sql", ["CREATE VIEW active_users AS", "  SELECT id, plan_tier FROM users;"], PALETTE.brandBright),
                  codeBlock("src/db/users.rs", ['sqlx::query_file!("db/002_active_users.sql")'], PALETTE.green),
                  codeBlock("internal/store/embed.go", ["//go:embed ../../db/*.sql", "var Migrations embed.FS"], PALETTE.blue),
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
                pill("0.7 ms · 6/6", { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder, fontSize: 19 })
              ),
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", gap: 14, padding: 22 },
                children: [
                  impactRow("[sqlx]", "src/db/users.rs:18", PALETTE.green),
                  impactRow("[go:embed]", "internal/store/embed.go:7", PALETTE.blue),
                  impactRow("[gix 88%]", "src/billing/tier.ts", PALETTE.amber),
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
                      text("Grep finds 0 / 6 SQL pairs · ast-codemap finds 6 / 6", {
                        color: PALETTE.ink,
                        fontFamily: DISPLAY,
                        fontSize: 24,
                        fontWeight: 700,
                      }),
                    ],
                  }),
                ],
              }),
            ],
          }),
        ],
      }),
      cardFooter("Pure Rust sqlparser + tree-sitter + gix · 0 DB needed", "jmclaughlin724.github.io/ast-codemap"),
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
      cardHeader("POSTTOOLUSE + GITHUB ACTIONS CI GATE", "Enforce layer rules in 9.9 ms", "Skips import type"),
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
              windowDots(".codemap.toml", pill("Team rules", { color: PALETTE.muted, bg: PALETTE.cardInset, border: PALETTE.border, fontSize: 19 })),
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", justifyContent: "center", gap: 16, padding: 34 },
                children: [
                  text("[[boundaries]]", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
                  text('name = "core-no-interfaces"', { color: PALETTE.ink, fontFamily: MONO, fontSize: 24, fontWeight: 600 }),
                  text('from = ["src/lang/**", "src/graph.rs"]', { color: PALETTE.green, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
                  text('deny = ["src/cli.rs", "src/mcp.rs"]', { color: PALETTE.red, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
                  text("[sql]", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 26, fontWeight: 700, marginTop: 12 }),
                  text('dialect = "auto"  # 9 dialects', { color: PALETTE.muted, fontFamily: MONO, fontSize: 23, fontWeight: 500 }),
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
              windowDots("codemap diagnostics --json", pill("9.9 ms", { fontSize: 19 })),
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
                      text("VIOLATION CAUGHT LIVE (9.9 ms)", { color: PALETTE.red, fontFamily: MONO, fontSize: 22, fontWeight: 700 }),
                      text("src/graph.rs -> src/cli.rs", { color: PALETTE.ink, fontFamily: MONO, fontSize: 28, fontWeight: 700 }),
                      text("rule: core-no-interfaces", { color: PALETTE.muted, fontFamily: MONO, fontSize: 22 }),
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
                      text("ZERO FALSE CYCLES", { color: PALETTE.green, fontFamily: MONO, fontSize: 22, fontWeight: 700 }),
                      text("1,321 import type edges skipped", { color: PALETTE.ink, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
                      text("Python TYPE_CHECKING also ignored", { color: PALETTE.muted, fontFamily: MONO, fontSize: 21 }),
                    ],
                  }),
                ],
              }),
            ],
          }),
        ],
      }),
      cardFooter("Agents self-fix layer violations before PR review", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

function buildCard08TeamRoi() {
  const rows = [
    { tier: "Solo Dev", tok: "11M / mo", time: "2.6 hrs", cost: "$38 / mo", recall: "100%" },
    { tier: "10 Devs", tok: "111M / mo", time: "26 hrs", cost: "$383 / mo", recall: "100%" },
    { tier: "50 Devs", tok: "555M / mo", time: "130 hrs", cost: "$1,914 / mo", recall: "100%" },
  ];

  const colW = [310, 320, 290, 310, 258];
  const cell = (v, width, { color = PALETTE.ink, bg = "transparent", size = 34, display = false, borderRight = true } = {}) =>
    container({
      style: {
        display: "flex",
        alignItems: "center",
        width,
        backgroundColor: bg,
        paddingLeft: 28,
        paddingRight: 18,
        borderRight: borderRight ? `1.5px solid ${PALETTE.borderSoft}` : "none",
      },
      children: [
        text(v, {
          color,
          fontFamily: display ? DISPLAY : MONO,
          fontSize: size,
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
      cardHeader("CLAUDE OPUS 5.5 TELEMETRY · 20 TASKS/DEV/DAY", "Monthly team savings with ast-codemap", "-43% tok · -47% cost"),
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
            style: { display: "flex", height: 80, backgroundColor: PALETTE.terminal, borderBottom: `2px solid ${PALETTE.border}` },
            children: [
              cell("TEAM", colW[0], { color: PALETTE.dim, size: 21, display: true }),
              cell("TOKENS SAVED", colW[1], { color: PALETTE.brandBright, bg: PALETTE.brandTint, size: 21, display: true }),
              cell("WAIT SAVED", colW[2], { color: PALETTE.green, size: 21, display: true }),
              cell("OPUS SAVED", colW[3], { color: PALETTE.ink, size: 21, display: true }),
              cell("RECALL", colW[4], { color: PALETTE.brandBright, size: 21, display: true, borderRight: false }),
            ],
          }),
          ...rows.map((r, i) =>
            container({
              style: { flex: 1, display: "flex", borderBottom: i < rows.length - 1 ? `1.5px solid ${PALETTE.borderSoft}` : "none" },
              children: [
                cell(r.tier, colW[0], { color: PALETTE.ink, size: 34, display: true }),
                cell(r.tok, colW[1], { color: PALETTE.brandBright, bg: "rgba(242, 106, 27, 0.08)", size: 36 }),
                cell(r.time, colW[2], { color: PALETTE.green, size: 36 }),
                cell(r.cost, colW[3], { color: PALETTE.ink, size: 36 }),
                cell(r.recall, colW[4], { color: PALETTE.brandBright, size: 36, borderRight: false }),
              ],
            })
          ),
        ],
      }),
      container({
        style: {
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          backgroundColor: PALETTE.greenTint,
          border: `1.5px solid ${PALETTE.greenBorder}`,
          borderRadius: 14,
          paddingLeft: 28,
          paddingRight: 28,
          paddingTop: 18,
          paddingBottom: 18,
        },
        children: [
          text("Cost of ast-codemap: $0 (MIT Open Source) · 0 cloud bytes · 0 seats", {
            color: PALETTE.ink,
            fontFamily: DISPLAY,
            fontSize: 26,
            fontWeight: 700,
          }),
          text("facebook/react A/B", { color: PALETTE.green, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
        ],
      }),
      cardFooter("brew install jmclaughlin724/tap/ast-codemap", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* 4:5 Portrait Carousel Slides (1080×1350) for LinkedIn & Reddit             */
/* -------------------------------------------------------------------------- */

function portraitShell(slideNum, totalSlides, kicker, headline, bodyNodes, footerLeft) {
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
              text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 32, fontWeight: 700, letterSpacing: "-0.03em" }),
              pill(VERSION, { color: PALETTE.muted, bg: PALETTE.card, border: PALETTE.border, fontSize: 20, padX: 14, padY: 5 }),
            ],
          }),
          pill(`0${slideNum} / 0${totalSlides}`, { fontSize: 21, padX: 16, padY: 6 }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 12 },
        children: [
          text(kicker, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 22, fontWeight: 700, letterSpacing: "0.06em" }),
          text(headline, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 70, fontWeight: 700, letterSpacing: "-0.04em", lineHeight: 1.03 }),
        ],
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
  const statCard = (big, title, sub, color, borderColor, bgTint) =>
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
        paddingTop: 22,
        paddingBottom: 22,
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
          children: [text(big, { color, fontFamily: DISPLAY, fontSize: 70, fontWeight: 700, letterSpacing: "-0.04em" })],
        }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 10, flex: 1 },
          children: [
            text(title, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 38, fontWeight: 700, letterSpacing: "-0.025em" }),
            text(sub, { color: PALETTE.muted, fontFamily: MONO, fontSize: 24, fontWeight: 500 }),
          ],
        }),
      ],
    });

  return portraitShell(
    1,
    4,
    "FACEBOOK/REACT · 4,584 FILES",
    "Grep is lying to your coding agent.",
    [
      statCard("92%", "Blast radius missed", "Grep found 12 of 148 callers", PALETTE.amber, PALETTE.amberBorder, PALETTE.amberTint),
      statCard("0/21", "Tests missed by Glob", "0 real suites · 2 error fixtures", PALETTE.red, PALETTE.redBorder, PALETTE.redTint),
      statCard("100%", "Found in 4.1 ms", "148 callers + 21 tests · 455 tok", PALETTE.green, PALETTE.greenBorder, PALETTE.greenTint),
    ],
    "Swipe: 4-agent benchmark ->"
  );
}

function buildLinkedInSlide02() {
  const rows = [
    { icon: ICONS.hermes, name: "Nous Hermes", cut: "-65%", speed: "2.4× faster", proof: "397k -> 137k total tokens", pct: 34.6 },
    { icon: ICONS.claude, name: "Claude Code", cut: "-43%", speed: "-47% cost", proof: "27 -> 7 turns · 100% recall", pct: 56.7 },
    { icon: ICONS.codex, name: "OpenAI Codex", cut: "-43%", speed: "2.7× faster", proof: "-57% tokens on Blast Radius", pct: 56.8 },
    { icon: ICONS.antigravity, name: "Antigravity", cut: "-43%", speed: "4.0× Blast", proof: "0 disk spills · 100% recall", pct: 57.5 },
  ];

  return portraitShell(
    2,
    4,
    "HEADLESS A/B BENCHMARKS",
    "43%–65% fewer tokens across 4 agents.",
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
                  text(r.name, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 34, fontWeight: 700 }),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 12 },
                children: [
                  text(r.cut, { color: PALETTE.brandBright, fontFamily: DISPLAY, fontSize: 42, fontWeight: 700, letterSpacing: "-0.03em" }),
                  pill(r.speed, { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder, fontSize: 21, padX: 14, padY: 6 }),
                ],
              }),
            ],
          }),
          container({
            style: { display: "flex", flexDirection: "column", gap: 8 },
            children: [bar(100, PALETTE.barDef, 14), bar(r.pct, PALETTE.brand, 14)],
          }),
          text(r.proof, { color: PALETTE.muted, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
        ],
      })
    ),
    "Swipe: automatic edit hooks ->"
  );
}

function buildLinkedInSlide03() {
  const hookCard = (stage, timing, title, sub, color, borderColor) =>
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
            pill(timing, { color: PALETTE.ink, bg: PALETTE.cardInset, border: PALETTE.border, fontSize: 22, padX: 16, padY: 6 }),
          ],
        }),
        text(title, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 40, fontWeight: 700, letterSpacing: "-0.025em" }),
        text(sub, { color: PALETTE.muted, fontFamily: MONO, fontSize: 24, fontWeight: 500 }),
      ],
    });

  return portraitShell(
    3,
    4,
    "PUSH > PULL · ZERO TOOL CALLS",
    "Automatic guardrails on every edit.",
    [
      hookCard("01 · SessionStart", "176 ms", "PageRank repo map", "Top hubs, scripts & CODEOWNERS", PALETTE.ink, PALETTE.border),
      hookCard("02 · PreToolUse", "4.1 ms · 455 tok", "Pre-edit blast radius", "Callers, tests & .sql co-changes", PALETTE.brandBright, PALETTE.brandBorder),
      hookCard("03 · PostToolUse", "9.9 ms", "Live architecture gate", "Cycles & rules · 0 false hits", PALETTE.green, PALETTE.greenBorder),
    ],
    "Swipe: 30-second local setup ->"
  );
}

function buildLinkedInSlide04() {
  const tile = (label, value, accent = PALETTE.ink) =>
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
        text(label, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
        text(value, { color: accent, fontFamily: DISPLAY, fontSize: 32, fontWeight: 700, letterSpacing: "-0.02em" }),
      ],
    });

  return portraitShell(
    4,
    4,
    "100% LOCAL · MIT OPEN SOURCE",
    "Zero cloud bytes. One Rust binary.",
    [
      container({
        style: { flex: 1, display: "flex", flexDirection: "column", gap: 20 },
        children: [
          container({
            style: { flex: 1, display: "flex", gap: 20 },
            children: [
              tile("6 LANGUAGES", "TS · JS · Rust · Py · Go · SQL"),
              tile("LOCAL SQLITE v3", "868 ms cold · 36 ms sync"),
            ],
          }),
          container({
            style: { flex: 1, display: "flex", gap: 20 },
            children: [
              tile("MEMORY SAFE", "#![forbid(unsafe_code)]", PALETTE.green),
              tile("PR CI GATE", "codemap diagnostics"),
            ],
          }),
        ],
      }),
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
          text("INSTALL IN 30 SECONDS", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 22, fontWeight: 700 }),
          text("$ brew install jmclaughlin724/tap/ast-codemap", { color: PALETTE.ink, fontFamily: MONO, fontSize: 25, fontWeight: 700 }),
          text("$ cargo install ast-codemap", { color: PALETTE.muted, fontFamily: MONO, fontSize: 25, fontWeight: 600 }),
          text("$ codemap init --local && codemap map", { color: PALETTE.green, fontFamily: MONO, fontSize: 25, fontWeight: 700 }),
        ],
      }),
    ],
    "jmclaughlin724.github.io/ast-codemap"
  );
}

/* -------------------------------------------------------------------------- */
/* Shared CTA End-Card Builders                                               */
/* -------------------------------------------------------------------------- */

function buildLandscapeCta(headline, metricsLine, commandLine = "$ brew install jmclaughlin724/tap/ast-codemap") {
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
          text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 70, fontWeight: 700, letterSpacing: "-0.04em" }),
          pill(`${VERSION} · MIT`, { fontSize: 24, padX: 18, padY: 8 }),
        ],
      }),
      text(headline, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 56, fontWeight: 700, letterSpacing: "-0.03em" }),
      text(metricsLine, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 28, fontWeight: 700 }),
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
          text(commandLine, { color: PALETTE.ink, fontFamily: MONO, fontSize: 30, fontWeight: 700 }),
          text("$ codemap init --local && codemap map", { color: PALETTE.green, fontFamily: MONO, fontSize: 30, fontWeight: 700 }),
        ],
      }),
      agentPillStrip("lg"),
    ],
  });
}

function buildSquareCta(headline, subline, cmd1, cmd2) {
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
          text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 58, fontWeight: 700 }),
          pill(`${VERSION} · MIT`, { fontSize: 21 }),
        ],
      }),
      text(headline, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 48, fontWeight: 700, letterSpacing: "-0.03em" }),
      text(subline, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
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
      agentPillStrip("md"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 1: Split-Screen Agent Race (1920×1080, ~23.8s)                       */
/* -------------------------------------------------------------------------- */

function renderRaceFrame(tSim, phase) {
  if (phase === "cta") {
    return buildLandscapeCta(
      "100% accurate repo context. 1 local Rust binary.",
      "43% -> 100% recall · 2.1× faster · -44% tokens · 0 cloud bytes"
    );
  }
  const leftDone = tSim >= 35.7;
  const rightDone = tSim >= 16.9;
  const leftTime = Math.min(tSim, 35.7);
  const rightTime = Math.min(tSim, 16.9);
  const leftProg = leftTime / 35.7;
  const rightProg = rightTime / 16.9;
  const leftTok = Math.round(85320 * leftProg);
  const rightTok = Math.round(47960 * rightProg);
  const leftCost = (0.2175 * leftProg).toFixed(2);
  const rightCost = (0.1296 * rightProg).toFixed(2);

  const leftSteps = [
    { at: 1.0, line: '> Grep "Pipeline" -> 27 false hits', color: PALETTE.amber },
    { at: 6.0, line: '> Glob "*pipeline*test*" -> 0 / 21 tests', color: PALETTE.red },
    { at: 12.0, line: "> Read index.ts -> barrel hides 136 callers", color: PALETTE.muted },
    { at: 20.0, line: "> Grep workspace packages -> partial hits", color: PALETTE.muted },
    { at: 30.0, line: "> Hit 6-round cap (9 calls) -> gave up", color: PALETTE.red },
  ].filter((s) => leftTime >= s.at);

  const rightSteps = [
    { at: 0.8, line: "[SessionStart 176 ms] 4,584 files indexed", color: PALETTE.muted },
    { at: 3.5, line: "> impact(Pipeline.ts) -> 148 callers (38 ms)", color: PALETTE.brandBright },
    { at: 9.0, line: "> file_context -> 21 test suites (4.1 ms)", color: PALETTE.green },
    { at: 14.0, line: "> Verified answer in 2 calls · 0 false hits", color: PALETTE.green },
  ].filter((s) => rightTime >= s.at);

  const pane = ({ title, badge, borderColor, timeSec, tok, cost, calls, done, doneBanner, steps, accent }) =>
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
          style: { display: "flex", justifyContent: "space-between", alignItems: "center", paddingBottom: 14, borderBottom: `1.5px solid ${PALETTE.border}` },
          children: [
            text(title, { color: accent, fontFamily: MONO, fontSize: 23, fontWeight: 700 }),
            badge,
          ],
        }),
        container({
          style: { display: "flex", gap: 14 },
          children: [
            { l: "TIME", v: `${timeSec.toFixed(1)}s` },
            { l: "TOKENS", v: `${fmtTok(tok)}` },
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
            })
          ),
        }),
        bar((tok / 85320) * 100, done && accent === PALETTE.brandBright ? PALETTE.green : accent === PALETTE.brandBright ? PALETTE.brand : PALETTE.amber, 16),
        container({
          style: { display: "flex", flexDirection: "column", gap: 16, flex: 1, backgroundColor: PALETTE.terminal, border: `1.5px solid ${PALETTE.borderSoft}`, borderRadius: 16, padding: 26 },
          children: steps.slice(-5).map((s) =>
            text(s.line, { color: s.color, fontFamily: MONO, fontSize: 24, fontWeight: 600 })
          ),
        }),
        doneBanner,
      ],
    });

  const leftBanner = leftDone
    ? container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center", backgroundColor: PALETTE.redTint, border: `2px solid ${PALETTE.redBorder}`, borderRadius: 16, padding: 22 },
        children: [
          text("35.7s · Missed 136 / 148 callers", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 28, fontWeight: 700 }),
          text("43% RECALL", { color: PALETTE.red, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
        ],
      })
    : container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center", backgroundColor: PALETTE.cardInset, border: `1.5px solid ${PALETTE.border}`, borderRadius: 16, padding: 22 },
        children: [
          text("Grepping workspace imports...", { color: PALETTE.amber, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
          text("RUNNING", { color: PALETTE.amber, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
        ],
      });

  const rightBanner = rightDone
    ? container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center", backgroundColor: PALETTE.greenTint, border: `2px solid ${PALETTE.greenBorder}`, borderRadius: 16, padding: 22 },
        children: [
          text("16.9s (2.1× faster) · 148 callers + 21 tests", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 28, fontWeight: 700 }),
          text("100% RECALL", { color: PALETTE.green, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
        ],
      })
    : container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center", backgroundColor: PALETTE.brandTint, border: `1.5px solid ${PALETTE.brandBorder}`, borderRadius: 16, padding: 22 },
        children: [
          text("Querying local SQLite AST graph...", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
          text("RUNNING", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
        ],
      });

  return container({
    style: { width: 1920, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 56, paddingRight: 56, paddingTop: 42, paddingBottom: 38, gap: 22 },
    children: [
      cardHeader("CLAUDE CODE (OPUS 5.5) · FACEBOOK/REACT", "Blast radius & tests for Pipeline.ts", "2× REAL TELEMETRY", { titleSize: 48, kickerSize: 21, badgeSize: 21 }),
      container({
        style: { display: "flex", gap: 28, flex: 1 },
        children: [
          pane({
            title: "WITHOUT AST-CODEMAP",
            badge: pill(leftDone ? "43% RECALL" : "GREPPING", {
              color: leftDone ? PALETTE.red : PALETTE.amber,
              bg: leftDone ? PALETTE.redTint : PALETTE.amberTint,
              border: leftDone ? PALETTE.redBorder : PALETTE.amberBorder,
              fontSize: 20,
            }),
            borderColor: leftDone ? PALETTE.redBorder : PALETTE.border,
            timeSec: leftTime,
            tok: leftTok,
            cost: leftCost,
            calls: Math.min(9, Math.max(1, Math.ceil(leftProg * 9))),
            done: leftDone,
            doneBanner: leftBanner,
            steps: leftSteps,
            accent: PALETTE.muted,
          }),
          pane({
            title: "WITH AST-CODEMAP",
            badge: pill(rightDone ? "100% RECALL" : "INDEX READY", {
              color: rightDone ? PALETTE.green : PALETTE.brandBright,
              bg: rightDone ? PALETTE.greenTint : PALETTE.brandTint,
              border: rightDone ? PALETTE.greenBorder : PALETTE.brandBorder,
              fontSize: 20,
            }),
            borderColor: rightDone ? PALETTE.greenBorder : PALETTE.brandBorder,
            timeSec: rightTime,
            tok: rightTok,
            cost: rightCost,
            calls: rightTime < 3.5 ? 0 : rightTime < 9.0 ? 1 : 2,
            done: rightDone,
            doneBanner: rightBanner,
            steps: rightSteps,
            accent: PALETTE.brandBright,
          }),
        ],
      }),
      cardFooter("facebook/react · 4,584 files · 0 cloud bytes", "jmclaughlin724.github.io/ast-codemap", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 2: Fluid Lifecycle Guardrails (1080×1080 Square, ~18s)               */
/* -------------------------------------------------------------------------- */

function renderGuardrailFluidFrame(t) {
  if (t >= 14.8) {
    return buildSquareCta(
      "Automatic guardrails on every edit.",
      "PreToolUse 4.1 ms · PostToolUse 9.9 ms",
      "$ brew install jmclaughlin724/tap/ast-codemap",
      "$ codemap init --local && codemap map"
    );
  }

  const s1Lines = [
    { at: 0.3, text: "Indexed 4,584 files · 8,380 AST edges", color: PALETTE.ink },
    { at: 1.4, text: "Hubs: HIR.ts · CompilerError.ts · CODEOWNERS", color: PALETTE.brandBright },
  ].filter((l) => t >= l.at);

  const s2Lines = [
    { at: 3.9, text: "Blast radius: 148 callers (144 via barrels)", color: PALETTE.brandBright },
    { at: 5.1, text: "Tests: 21 suites · Co-change: Options.ts (78%)", color: PALETTE.green },
  ].filter((l) => t >= l.at);

  const isFixing = t >= 11.8;
  const s3Lines = isFixing
    ? [
        { at: 11.8, text: "- use crate::cli::Args;  // denied", color: PALETTE.red },
        { at: 12.6, text: "+ use crate::repo::Config;  // 0 violations", color: PALETTE.green },
      ].filter((l) => t >= l.at)
    : [
        { at: 8.3, text: "VIOLATION: src/graph.rs -> src/cli.rs", color: PALETTE.red },
        { at: 9.6, text: "0 cycles (1,321 import type skipped) -> fixing", color: PALETTE.amber },
      ].filter((l) => t >= l.at);

  const s1Ms = (175.6 * easeOut(t / 2.2)).toFixed(0);
  const s2Ms = (4.1 * easeOut((t - 3.6) / 1.8)).toFixed(1);
  const s3Ms = (9.9 * easeOut((t - 8.0) / 1.5)).toFixed(1);

  const stageCards = [
    { visible: true, title: "01 · SessionStart", titleColor: PALETTE.ink, badge: `${s1Ms} ms`, badgeTone: "brand", lines: s1Lines, border: t < 3.6 ? PALETTE.brandBorder : PALETTE.border },
    { visible: t >= 3.6, title: "02 · PreToolUse", titleColor: PALETTE.brandBright, badge: t >= 3.6 ? `${s2Ms} ms · 455 tok` : "WAITING", badgeTone: t >= 3.6 ? "brand" : "dim", lines: s2Lines, border: t >= 3.6 && t < 8.0 ? PALETTE.brandBorder : PALETTE.border },
    { visible: t >= 8.0, title: isFixing ? "03 · PostToolUse (Auto-Fixed)" : "03 · PostToolUse", titleColor: isFixing ? PALETTE.green : PALETTE.red, badge: t < 8.0 ? "WAITING" : isFixing ? "0 ERRORS" : `${s3Ms} ms · CAUGHT`, badgeTone: t < 8.0 ? "dim" : isFixing ? "green" : "red", lines: s3Lines, border: t < 8.0 ? PALETTE.borderSoft : isFixing ? PALETTE.greenBorder : PALETTE.redBorder },
  ];

  const toneMap = {
    brand: { color: PALETTE.brandBright, bg: PALETTE.brandTint, border: PALETTE.brandBorder },
    green: { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder },
    red: { color: PALETTE.red, bg: PALETTE.redTint, border: PALETTE.redBorder },
    dim: { color: PALETTE.dim, bg: PALETTE.cardInset, border: PALETTE.border },
  };

  return container({
    style: { width: 1080, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", padding: 48, gap: 22 },
    children: [
      container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
        children: [
          container({
            style: { display: "flex", flexDirection: "column", gap: 6 },
            children: [
              text("AUTOMATIC LIFECYCLE HOOKS", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
              text("Guardrails on every edit", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 48, fontWeight: 700, letterSpacing: "-0.03em" }),
            ],
          }),
          image({ src: ICONS.logo, width: 46, height: 46 }),
        ],
      }),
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
                  text(st.title, { color: st.visible ? st.titleColor : PALETTE.dim, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
                  pill(st.badge, { ...toneMap[st.badgeTone], fontSize: 21 }),
                ],
              }),
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", justifyContent: "center", gap: 10, backgroundColor: PALETTE.terminal, borderRadius: 12, paddingLeft: 20, paddingRight: 20 },
                children: st.visible
                  ? st.lines.map((l) => text(l.text, { color: l.color, fontFamily: MONO, fontSize: 22, fontWeight: 600 }))
                  : [text("Waiting for next agent hook...", { color: PALETTE.dim, fontFamily: MONO, fontSize: 22 })],
              }),
            ],
          })
        ),
      }),
      cardFooter("100% local · 0 cloud bytes", "ast-codemap", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 3: Zero-Touch 15s Agent Self-Install (1920×1080, ~15.5s)             */
/* -------------------------------------------------------------------------- */

function renderZeroTouchFrame(t) {
  if (t >= 12.5) {
    return buildLandscapeCta(
      "From zero to 4,584 mapped files in 868 ms.",
      "Homebrew · Cargo · SHA-256 binaries · 0 cloud bytes"
    );
  }

  const installCmd = "$ brew install jmclaughlin724/tap/ast-codemap";
  const typedLen = Math.min(installCmd.length, Math.round(installCmd.length * clamp(t / 1.8, 0, 1)));
  const idxProg = easeOut((t - 3.6) / 3.2);
  const filesDone = Math.round(4584 * idxProg);
  const edgesDone = Math.round(8380 * idxProg);
  const msDone = Math.round(868 * idxProg);

  const hubs = [
    { at: 8.2, rank: "#1", file: "HIR/HIR.ts", deps: "112 callers" },
    { at: 8.9, rank: "#2", file: "CompilerError.ts", deps: "94 callers" },
    { at: 9.6, rank: "#3", file: "Utils/Result.ts", deps: "71 callers" },
    { at: 10.3, rank: "#4", file: "HIR/SourceLocation.ts", deps: "68 callers" },
  ].filter((h) => t >= h.at);

  return container({
    style: { width: 1920, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 56, paddingRight: 56, paddingTop: 42, paddingBottom: 38, gap: 22 },
    children: [
      cardHeader(
        "ZERO DAEMONS · NO CLOUD · SINGLE BINARY",
        "Install & map 4,584 files in 868 ms",
        t < 3.6 ? "1/3 INSTALL" : t < 7.8 ? "2/3 AST INDEX" : "3/3 PAGERANK MAP",
        { titleSize: 52, kickerSize: 21, badgeSize: 21 }
      ),
      container({
        style: { flex: 1, display: "flex", flexDirection: "column", backgroundColor: PALETTE.terminal, border: `2px solid ${PALETTE.brandBorder}`, borderRadius: 22, overflow: "hidden" },
        children: [
          windowDots(
            "~/src/facebook/react  (4,584 AST files)",
            pill(t >= 7.2 ? "READY · 868 ms" : "LIVE TERMINAL", {
              color: t >= 7.2 ? PALETTE.green : PALETTE.brandBright,
              bg: t >= 7.2 ? PALETTE.greenTint : PALETTE.brandTint,
              border: t >= 7.2 ? PALETTE.greenBorder : PALETTE.brandBorder,
              fontSize: 20,
            }),
            22
          ),
          container({
            style: { flex: 1, display: "flex", flexDirection: "column", gap: 22, padding: 34 },
            children: [
              container({
                style: { display: "flex", flexDirection: "column", gap: 10 },
                children: [
                  text(installCmd.slice(0, typedLen) + (t < 1.9 ? "_" : ""), { color: PALETTE.ink, fontFamily: MONO, fontSize: 30, fontWeight: 700 }),
                  t >= 2.1
                    ? text(`[ok] Installed codemap ${cargoPkg.version} (SHA-256 verified)`, { color: PALETTE.green, fontFamily: MONO, fontSize: 24, fontWeight: 600 })
                    : null,
                ].filter(Boolean),
              }),
              t >= 3.4
                ? container({
                    style: { display: "flex", flexDirection: "column", gap: 16, backgroundColor: PALETTE.card, border: `1.5px solid ${PALETTE.border}`, borderRadius: 16, padding: 26 },
                    children: [
                      container({
                        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                        children: [
                          text("$ codemap init --local && codemap index --full", { color: PALETTE.ink, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
                          text(`${fmtComma(filesDone)} files · ${fmtComma(edgesDone)} edges · ${msDone} ms`, {
                            color: idxProg >= 0.99 ? PALETTE.green : PALETTE.brandBright,
                            fontFamily: MONO,
                            fontSize: 24,
                            fontWeight: 700,
                          }),
                        ],
                      }),
                      bar(idxProg * 100, idxProg >= 0.99 ? PALETTE.green : PALETTE.brand, 18),
                    ],
                  })
                : null,
              t >= 7.8
                ? container({
                    style: { flex: 1, display: "flex", flexDirection: "column", gap: 14, backgroundColor: PALETTE.card, border: `2px solid ${PALETTE.brandBorder}`, borderRadius: 16, padding: 26 },
                    children: [
                      container({
                        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                        children: [
                          text("$ codemap map --focus react-compiler/src", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
                          pill("7.6 ms · 155× smaller", { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder, fontSize: 21 }),
                        ],
                      }),
                      ...hubs.map((h) =>
                        container({
                          style: { display: "flex", alignItems: "center", gap: 22 },
                          children: [
                            text(h.rank, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 24, fontWeight: 700, width: 52 }),
                            text(h.file, { color: PALETTE.ink, fontFamily: MONO, fontSize: 25, fontWeight: 700, flex: 1 }),
                            text(h.deps, { color: PALETTE.green, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
                          ],
                        })
                      ),
                    ],
                  })
                : null,
            ].filter(Boolean),
          }),
        ],
      }),
      cardFooter("Zero repo footprint with --local", "github.com/jmclaughlin724/ast-codemap", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 4: 4-Agent Battle Royale 2×2 Race (1920×1080, ~18.5s)                */
/* -------------------------------------------------------------------------- */

function renderBattleRoyaleFrame(t) {
  if (t >= 15.5) {
    return buildLandscapeCta(
      "Every coding agent saves 43%–65% tokens.",
      "Hermes -65% · Claude -43% (-47% cost) · Codex -43% · Antigravity -43%"
    );
  }

  const agents = [
    { name: "Nous Hermes", icon: ICONS.hermes, defTok: 396788, cmTok: 137345, redPct: 65, speed: "2.4× faster", cmFinishAt: 4.5, defFinishAt: 11.2, extra: "397k -> 137k tok · Symbol 4.7× faster" },
    { name: "Claude Code", icon: ICONS.claude, defTok: 174705, cmTok: 98975, redPct: 43, speed: "2.6× faster", cmFinishAt: 4.2, defFinishAt: 11.0, extra: "27 -> 7 turns · -47% cost · 100% recall" },
    { name: "OpenAI Codex", icon: ICONS.codex, defTok: 324163, cmTok: 184139, redPct: 43, speed: "2.7× faster", cmFinishAt: 4.1, defFinishAt: 11.1, extra: "Blast Radius: 161k -> 69k (-57% · 3.1×)" },
    { name: "Antigravity", icon: ICONS.antigravity, defTok: 888384, cmTok: 510378, redPct: 43, speed: "1.8× faster", cmFinishAt: 6.1, defFinishAt: 11.4, extra: "Blast -72% (4.0×) · 0 spills · 100% recall" },
  ];

  const quad = (a) => {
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
                text(a.name, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 36, fontWeight: 700 }),
              ],
            }),
            cmDone
              ? container({
                  style: { display: "flex", alignItems: "center", gap: 12 },
                  children: [
                    text(`-${a.redPct}%`, { color: PALETTE.brandBright, fontFamily: DISPLAY, fontSize: 44, fontWeight: 700 }),
                    pill(a.speed, { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder, fontSize: 21 }),
                  ],
                })
              : pill("RACING...", { color: PALETTE.amber, bg: PALETTE.amberTint, border: PALETTE.amberBorder, fontSize: 21 }),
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
                    text(defDone ? "WITHOUT (DONE)" : "WITHOUT (GREPPING...)", { color: defDone ? PALETTE.muted : PALETTE.amber, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
                    text(`${fmtTok(curDef)} tok`, { color: PALETTE.muted, fontFamily: MONO, fontSize: 23, fontWeight: 700 }),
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
                    text(cmDone ? "WITH AST-CODEMAP (DONE)" : "WITH AST-CODEMAP", { color: cmDone ? PALETTE.green : PALETTE.brandBright, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
                    text(`${fmtTok(curCm)} tok`, { color: PALETTE.ink, fontFamily: MONO, fontSize: 23, fontWeight: 700 }),
                  ],
                }),
                bar((curCm / a.defTok) * 100, cmDone ? PALETTE.green : PALETTE.brand, 18),
              ],
            }),
          ],
        }),
        text(a.extra, { color: cmDone ? PALETTE.ink : PALETTE.dim, fontFamily: MONO, fontSize: 22, fontWeight: 600 }),
      ],
    });
  };

  return container({
    style: { width: 1920, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 56, paddingRight: 56, paddingTop: 42, paddingBottom: 38, gap: 22 },
    children: [
      cardHeader("4-AGENT HEADLESS BENCHMARK · FACEBOOK/REACT", "4 coding agents: Default vs. ast-codemap", t >= 11.4 ? "ALL 4 COMPLETE" : "LIVE TOKEN RACE", { titleSize: 50, kickerSize: 21, badgeSize: 21 }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 24, flex: 1 },
        children: [
          container({ style: { display: "flex", gap: 28, flex: 1 }, children: [quad(agents[0]), quad(agents[1])] }),
          container({ style: { display: "flex", gap: 28, flex: 1 }, children: [quad(agents[2]), quad(agents[3])] }),
        ],
      }),
      cardFooter("Native API telemetry · 4,584 files · 0 cloud bytes", "jmclaughlin724.github.io/ast-codemap/benchmarks", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 5: Polyglot .sql + sqlx + go:embed Co-Change (1920×1080, ~17s)       */
/* -------------------------------------------------------------------------- */

function renderPolyglotSqlFrame(t) {
  if (t >= 14.0) {
    return buildLandscapeCta(
      "Catch cross-language & .sql blast radius live.",
      "SQL AST (9 dialects) · sqlx · //go:embed · gix git co-changes"
    );
  }

  const edges = [
    { at: 5.5, tag: "[sqlx]", color: PALETTE.green, file: "src/db/users.rs:18" },
    { at: 6.8, tag: "[include]", color: PALETTE.green, file: "src/migrations.rs:4" },
    { at: 8.1, tag: "[go:embed]", color: PALETTE.blue, file: "internal/store/embed.go:7" },
    { at: 9.4, tag: "[gix 88%]", color: PALETTE.amber, file: "src/billing/tier.ts" },
    { at: 10.7, tag: "[tests]", color: PALETTE.brandBright, file: "users_integration.rs · store_test.go" },
  ].filter((e) => t >= e.at);

  return container({
    style: { width: 1920, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 56, paddingRight: 56, paddingTop: 42, paddingBottom: 38, gap: 22 },
    children: [
      cardHeader("THE HIDDEN .SQL MIGRATION BUG", "Cross-language SQL & git co-changes", `${VERSION} · Rust · Go · TS · SQL`, { titleSize: 50, kickerSize: 21, badgeSize: 21 }),
      container({
        style: { display: "flex", gap: 28, flex: 1 },
        children: [
          container({
            style: { flex: 0.92, display: "flex", flexDirection: "column", gap: 22 },
            children: [
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", backgroundColor: PALETTE.terminal, border: `2px solid ${PALETTE.border}`, borderRadius: 20, overflow: "hidden" },
                children: [
                  windowDots("db/002_active_users.sql", pill("PostgreSQL", { fontSize: 19 }), 22),
                  container({
                    style: { flex: 1, display: "flex", flexDirection: "column", justifyContent: "center", gap: 14, padding: 30 },
                    children: [
                      text("CREATE OR REPLACE VIEW active_users AS", { color: PALETTE.ink, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
                      text("- SELECT id, legacy_tier FROM users", { color: t >= 0.8 ? PALETTE.red : PALETTE.muted, fontFamily: MONO, fontSize: 23, fontWeight: 700 }),
                      t >= 1.5 ? text("+ SELECT id, plan_tier FROM users", { color: PALETTE.green, fontFamily: MONO, fontSize: 23, fontWeight: 700 }) : null,
                      text("  WHERE deleted_at IS NULL;", { color: PALETTE.muted, fontFamily: MONO, fontSize: 23 }),
                    ].filter(Boolean),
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
                    style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                    children: [
                      text("DEFAULT GREP", { color: PALETTE.red, fontFamily: MONO, fontSize: 23, fontWeight: 700 }),
                      pill(t >= 2.6 ? "0 / 6 PAIRS FOUND" : "SCANNING...", { color: PALETTE.red, bg: PALETTE.redTint, border: PALETTE.redBorder, fontSize: 21 }),
                    ],
                  }),
                  text('> Grep "active_users" src/ -> 0 hits', { color: PALETTE.ink, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
                ],
              }),
            ],
          }),
          container({
            style: { flex: 1.08, display: "flex", flexDirection: "column", backgroundColor: PALETTE.terminal, border: `2.5px solid ${t >= 4.5 ? PALETTE.brandBorder : PALETTE.border}`, borderRadius: 20, overflow: "hidden" },
            children: [
              windowDots(
                "codemap impact 002_active_users.sql",
                pill(t >= 10.7 ? "5 CALLERS · 0.7 ms" : "RESOLVING...", {
                  color: t >= 10.7 ? PALETTE.green : PALETTE.brandBright,
                  bg: t >= 10.7 ? PALETTE.greenTint : PALETTE.brandTint,
                  border: t >= 10.7 ? PALETTE.greenBorder : PALETTE.brandBorder,
                  fontSize: 20,
                }),
                22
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
                      text(e.tag, { color: e.color, fontFamily: MONO, fontSize: 23, fontWeight: 700, width: 170 }),
                      text(e.file, { color: PALETTE.ink, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
                    ],
                  })
                ),
              }),
            ],
          }),
        ],
      }),
      cardFooter("6/6 .ts <-> .sql pairs caught in 0.7 ms", "github.com/jmclaughlin724/ast-codemap", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 6: 155× PageRank Context Crush (1080×1080 Square, ~16s)              */
/* -------------------------------------------------------------------------- */

function renderContextCrushFrame(t) {
  if (t >= 13.0) {
    return buildSquareCta(
      "155× smaller context. 10/10 hubs.",
      "378k -> 2.4k tokens in 7.6 ms via PageRank",
      "$ brew install jmclaughlin724/tap/ast-codemap",
      "$ codemap init --local && codemap map"
    );
  }

  const rawP = easeOut(t / 4.2);
  const rawTok = Math.round(378667 * rawP);
  const cmP = easeOut((t - 5.2) / 3.0);
  const cmTok = Math.round(2436 * cmP);

  return container({
    style: { width: 1080, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", padding: 50, gap: 24 },
    children: [
      container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "flex-start" },
        children: [
          container({
            style: { display: "flex", flexDirection: "column", gap: 8 },
            children: [
              text("PAGERANK COMPRESSION · REACT", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
              text("131 files: 378k -> 2.4k tokens", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 48, fontWeight: 700, letterSpacing: "-0.035em" }),
            ],
          }),
          image({ src: ICONS.logo, width: 46, height: 46 }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 24, flex: 1 },
        children: [
          container({
            style: { flex: 1, display: "flex", flexDirection: "column", justifyContent: "space-between", gap: 16, backgroundColor: PALETTE.card, border: `2.5px solid ${t >= 3.6 ? PALETTE.redBorder : PALETTE.border}`, borderRadius: 22, padding: 32 },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("DEFAULT · READ + GLOB", { color: PALETTE.muted, fontFamily: MONO, fontSize: 22, fontWeight: 700 }),
                  pill(t >= 3.6 ? "2 / 10 HUBS" : "READING...", { color: PALETTE.red, bg: PALETTE.redTint, border: PALETTE.redBorder, fontSize: 21 }),
                ],
              }),
              text(`${fmtComma(rawTok)} tokens`, { color: PALETTE.red, fontFamily: DISPLAY, fontSize: 64, fontWeight: 700, letterSpacing: "-0.03em" }),
              bar(rawP * 100, PALETTE.red, 24),
              text("1.68 MB raw source · misses 8 core hubs", { color: PALETTE.muted, fontFamily: MONO, fontSize: 22, fontWeight: 600 }),
            ],
          }),
          container({
            style: { flex: 1, display: "flex", flexDirection: "column", justifyContent: "space-between", gap: 16, backgroundColor: PALETTE.card, border: `2.5px solid ${t >= 5.2 ? PALETTE.brandBorder : PALETTE.borderSoft}`, borderRadius: 22, padding: 32, opacity: t >= 5.0 ? 1 : 0.35 },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("AST-CODEMAP · PAGERANK", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 22, fontWeight: 700 }),
                  pill(t >= 8.2 ? "155× SMALLER · 10/10" : "7.6 ms...", { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder, fontSize: 21 }),
                ],
              }),
              text(`${fmtComma(cmTok)} tokens`, { color: PALETTE.green, fontFamily: DISPLAY, fontSize: 64, fontWeight: 700, letterSpacing: "-0.03em" }),
              bar(Math.max(3, (cmTok / 378667) * 100), PALETTE.green, 24),
              text("9.4 KB stripped signatures · 10 / 10 hubs", { color: PALETTE.ink, fontFamily: MONO, fontSize: 22, fontWeight: 600 }),
            ],
          }),
        ],
      }),
      cardFooter("tiktoken o200k_base · React Compiler", "ast-codemap", 22),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 7: Vertical 9:16 Short #1 — "Grep Is Lying" (1080×1920, ~19s)        */
/* -------------------------------------------------------------------------- */

function renderVerticalShortGrepLie(t) {
  if (t >= 15.6) {
    return container({
      style: { width: 1080, height: 1920, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "center", alignItems: "center", gap: 44, padding: 72 },
      children: [
        container({
          style: { display: "flex", alignItems: "center", gap: 22 },
          children: [
            image({ src: ICONS.logo, width: 84, height: 84 }),
            text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 74, fontWeight: 700, letterSpacing: "-0.04em" }),
          ],
        }),
        text("100% local Rust repo graph for AI agents.", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 58, fontWeight: 700, lineHeight: 1.08 }),
        pill(`0 CLOUD BYTES · MIT · ${VERSION}`, { fontSize: 26, padX: 22, padY: 10 }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 18, width: "100%", backgroundColor: PALETTE.terminal, border: `2.5px solid ${PALETTE.brandBorder}`, borderRadius: 24, padding: 38 },
          children: [
            text("$ brew install jmclaughlin724/tap/ast-codemap", { color: PALETTE.ink, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
            text("$ codemap init --local && codemap map", { color: PALETTE.green, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
          ],
        }),
        agentPillStrip("md"),
        text("github.com/jmclaughlin724/ast-codemap", { color: PALETTE.muted, fontFamily: MONO, fontSize: 28, fontWeight: 600 }),
      ],
    });
  }

  const grepP = easeOut((t - 2.2) / 3.0);
  const cmP = easeOut((t - 8.6) / 3.0);
  const foundGrep = Math.round(12 * grepP);
  const foundCm = Math.round(148 * cmP);
  const testsCm = Math.round(21 * cmP);

  return container({
    style: { width: 1080, height: 1920, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 60, paddingRight: 60, paddingTop: 100, paddingBottom: 100, gap: 36 },
    children: [
      container({
        style: { display: "flex", flexDirection: "column", gap: 22 },
        children: [
          container({
            style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
            children: [
              pill("FACEBOOK/REACT · 4,584 FILES", { fontSize: 22, padX: 18, padY: 8 }),
              container({
                style: { display: "flex", alignItems: "center", gap: 12 },
                children: [
                  image({ src: ICONS.logo, width: 44, height: 44 }),
                  text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 32, fontWeight: 700 }),
                ],
              }),
            ],
          }),
          text("Your AI agent isn't dumb.", { color: PALETTE.muted, fontFamily: DISPLAY, fontSize: 60, fontWeight: 700, letterSpacing: "-0.035em", lineHeight: 1.06 }),
          text("Grep is lying to it.", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 84, fontWeight: 700, letterSpacing: "-0.04em", lineHeight: 1.02 }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 32, flex: 1 },
        children: [
          container({
            style: { flex: 1, display: "flex", flexDirection: "column", justifyContent: "space-between", gap: 18, backgroundColor: PALETTE.card, border: `2.5px solid ${t >= 2.2 ? PALETTE.redBorder : PALETTE.border}`, borderRadius: 26, padding: 40, opacity: t >= 1.8 ? 1 : 0.3 },
            children: [
              text('DEFAULT · GREP "Pipeline"', { color: PALETTE.red, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "baseline" },
                children: [
                  text(`${foundGrep} / 148 callers`, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 68, fontWeight: 700 }),
                  text("8.1%", { color: PALETTE.red, fontFamily: MONO, fontSize: 44, fontWeight: 700 }),
                ],
              }),
              bar((foundGrep / 148) * 100, PALETTE.red, 24),
              text("Glob tests: 0 / 21 real suites", { color: PALETTE.amber, fontFamily: MONO, fontSize: 28, fontWeight: 700 }),
            ],
          }),
          container({
            style: { flex: 1, display: "flex", flexDirection: "column", justifyContent: "space-between", gap: 18, backgroundColor: PALETTE.card, border: `2.5px solid ${t >= 8.5 ? PALETTE.brandBorder : PALETTE.borderSoft}`, borderRadius: 26, padding: 40, opacity: t >= 8.2 ? 1 : 0.25 },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("AST-CODEMAP · RUST AST", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
                  pill("4.1 ms · 455 tok", { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder, fontSize: 23 }),
                ],
              }),
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "baseline" },
                children: [
                  text(`${foundCm} / 148 callers`, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 68, fontWeight: 700 }),
                  text(`${Math.round((foundCm / 148) * 100)}%`, { color: PALETTE.green, fontFamily: MONO, fontSize: 44, fontWeight: 700 }),
                ],
              }),
              bar((foundCm / 148) * 100, PALETTE.brand, 24),
              text(`Covering tests: ${testsCm} / 21 suites`, { color: PALETTE.green, fontFamily: MONO, fontSize: 28, fontWeight: 700 }),
              t >= 12.2
                ? container({
                    style: { display: "flex", justifyContent: "center", backgroundColor: PALETTE.greenTint, border: `2px solid ${PALETTE.greenBorder}`, borderRadius: 16, padding: 22 },
                    children: [text("Opus: 2.1× faster · -47% cost · 100% recall", { color: PALETTE.ink, fontFamily: MONO, fontSize: 25, fontWeight: 700 })],
                  })
                : null,
            ].filter(Boolean),
          }),
        ],
      }),
      cardFooter("MIT · 0 cloud bytes", "ast-codemap", 26),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 8: Vertical 9:16 Short #2 — "155× Compression" (1080×1920, ~17s)     */
/* -------------------------------------------------------------------------- */

function renderVerticalShort155x(t) {
  if (t >= 14.0) {
    return container({
      style: { width: 1080, height: 1920, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "center", alignItems: "center", gap: 44, padding: 72 },
      children: [
        container({
          style: { display: "flex", alignItems: "center", gap: 22 },
          children: [
            image({ src: ICONS.logo, width: 84, height: 84 }),
            text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 74, fontWeight: 700 }),
          ],
        }),
        text("155× smaller maps. 43%–65% fewer tokens.", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 56, fontWeight: 700, lineHeight: 1.08 }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 18, width: "100%", backgroundColor: PALETTE.terminal, border: `2.5px solid ${PALETTE.brandBorder}`, borderRadius: 24, padding: 38 },
          children: [
            text("$ brew install jmclaughlin724/tap/ast-codemap", { color: PALETTE.ink, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
            text("$ codemap init --local && codemap map", { color: PALETTE.green, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
          ],
        }),
        agentPillStrip("md"),
        text("jmclaughlin724.github.io/ast-codemap", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 28, fontWeight: 600 }),
      ],
    });
  }

  const crushP = easeOut((t - 2.0) / 4.0);
  const curTok = Math.round(378667 - (378667 - 2436) * crushP);
  const barPct = Math.max(3, (curTok / 378667) * 100);
  const agents = [
    { at: 8.5, icon: ICONS.hermes, name: "Nous Hermes", delta: "-65% · 2.4×", pct: 34.6 },
    { at: 9.4, icon: ICONS.claude, name: "Claude Code", delta: "-43% · -47% $", pct: 56.7 },
    { at: 10.3, icon: ICONS.codex, name: "OpenAI Codex", delta: "-43% · 2.7×", pct: 56.8 },
    { at: 11.2, icon: ICONS.antigravity, name: "Antigravity", delta: "-43% · 0 spills", pct: 57.5 },
  ].filter((a) => t >= a.at);

  return container({
    style: { width: 1080, height: 1920, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 60, paddingRight: 60, paddingTop: 100, paddingBottom: 100, gap: 34 },
    children: [
      container({
        style: { display: "flex", flexDirection: "column", gap: 22 },
        children: [
          container({
            style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
            children: [
              pill("STOP BURNING CONTEXT", { fontSize: 22, padX: 18, padY: 8 }),
              container({
                style: { display: "flex", alignItems: "center", gap: 12 },
                children: [
                  image({ src: ICONS.logo, width: 44, height: 44 }),
                  text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 32, fontWeight: 700 }),
                ],
              }),
            ],
          }),
          text("131 files -> 2,436 tokens.", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 78, fontWeight: 700, letterSpacing: "-0.04em", lineHeight: 1.04 }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 28, flex: 1 },
        children: [
          container({
            style: { display: "flex", flexDirection: "column", gap: 22, backgroundColor: PALETTE.card, border: `2.5px solid ${crushP > 0.9 ? PALETTE.greenBorder : PALETTE.brandBorder}`, borderRadius: 26, padding: 40 },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("PAGERANK MAP (7.6 ms)", { color: PALETTE.muted, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
                  pill(crushP > 0.9 ? "155× SMALLER" : "COMPRESSING", {
                    color: crushP > 0.9 ? PALETTE.green : PALETTE.brandBright,
                    bg: crushP > 0.9 ? PALETTE.greenTint : PALETTE.brandTint,
                    border: crushP > 0.9 ? PALETTE.greenBorder : PALETTE.brandBorder,
                    fontSize: 23,
                  }),
                ],
              }),
              text(`${fmtComma(curTok)} tokens`, { color: crushP > 0.9 ? PALETTE.green : PALETTE.brandBright, fontFamily: DISPLAY, fontSize: 82, fontWeight: 700, letterSpacing: "-0.04em" }),
              bar(barPct, crushP > 0.9 ? PALETTE.green : PALETTE.brand, 26),
              text("1.68 MB -> 9.4 KB · 10 / 10 core hubs", { color: PALETTE.ink, fontFamily: MONO, fontSize: 25, fontWeight: 600 }),
            ],
          }),
          container({
            style: { flex: 1, display: "flex", flexDirection: "column", gap: 22, backgroundColor: PALETTE.card, border: `2px solid ${PALETTE.border}`, borderRadius: 26, padding: 38 },
            children: [
              text("HEADLESS AGENT SAVINGS", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
              ...agents.map((a) =>
                container({
                  style: { display: "flex", flexDirection: "column", gap: 10 },
                  children: [
                    container({
                      style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                      children: [
                        container({
                          style: { display: "flex", alignItems: "center", gap: 14 },
                          children: [
                            image({ src: a.icon, width: 34, height: 34 }),
                            text(a.name, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 32, fontWeight: 700 }),
                          ],
                        }),
                        pill(a.delta, { fontSize: 22, padX: 16, padY: 6 }),
                      ],
                    }),
                    bar(a.pct, PALETTE.brand, 14),
                  ],
                })
              ),
            ],
          }),
        ],
      }),
      cardFooter("facebook/react · 4,584 files", "ast-codemap", 26),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* Video & GIF Encoding Pipelines                                             */
/* -------------------------------------------------------------------------- */

async function encodeSlidesToMp4({ fonts, width, height, frames, outPath }) {
  const workDir = mkdtempSync(join(tmpdir(), "codemap-vid-"));
  try {
    const concatLines = ["ffconcat version 1.0"];
    for (let i = 0; i < frames.length; i++) {
      const f = frames[i];
      const pngPath = join(workDir, `frame_${String(i).padStart(4, "0")}.png`);
      const buf = await render(f.node, { fonts, format: "png", width, height });
      writeFileSync(pngPath, buf);
      concatLines.push(`file '${pngPath}'`);
      concatLines.push(`duration ${f.duration}`);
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
      { stdio: ["ignore", "ignore", "pipe"] }
    );
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
}

function encodeMp4ToGif(mp4Path, gifPath, width) {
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
    { stdio: ["ignore", "ignore", "pipe"] }
  );
}

function sampleTimeline(totalSec, stepSec, holdLastSec, buildFn) {
  const frames = [];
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
    { file: "01-anatomy-missed-blast-radius.png", width: 1600, height: 900, node: buildCard01Anatomy() },
    { file: "02-headless-4-agent-scorecard.png", width: 1600, height: 900, node: buildCard02Scorecard() },
    { file: "03-codemap-vs-lsp-grep-rag.png", width: 1600, height: 900, node: buildCard03DecisionMatrix() },
    { file: "04-ecosystem-architecture.png", width: 1600, height: 900, node: buildCard04Ecosystem() },
    { file: "05-terminal-shot-pretooluse-hook.png", width: 1600, height: 900, node: buildCard05PreToolUseShot() },
    { file: "06-terminal-shot-sql-cross-lang.png", width: 1600, height: 900, node: buildCard06SqlCrossLangShot() },
    { file: "07-terminal-shot-boundaries-toml.png", width: 1600, height: 900, node: buildCard07BoundariesShot() },
    { file: "08-team-token-roi-calculator.png", width: 1600, height: 900, node: buildCard08TeamRoi() },
    { file: "linkedin-slide-01-hook.png", width: 1080, height: 1350, node: buildLinkedInSlide01() },
    { file: "linkedin-slide-02-react-proof.png", width: 1080, height: 1350, node: buildLinkedInSlide02() },
    { file: "linkedin-slide-03-guardrails.png", width: 1080, height: 1350, node: buildLinkedInSlide03() },
    { file: "linkedin-slide-04-local-rollout.png", width: 1080, height: 1350, node: buildLinkedInSlide04() },
  ];

  const imageManifest = [];
  for (const spec of imageSpecs) {
    const buf = await render(spec.node, { fonts, format: "png", width: spec.width, height: spec.height });
    const outPath = join(IMG_DIR, spec.file);
    writeFileSync(outPath, buf);
    imageManifest.push({ file: `images/${spec.file}`, width: spec.width, height: spec.height, bytes: buf.length });
    console.log(`✓ PNG ${spec.file} (${spec.width}×${spec.height}, ${(buf.length / 1024).toFixed(1)} KB)`);
  }

  const raceFrames = [];
  for (let i = 0; i <= 72; i++) {
    raceFrames.push({ node: renderRaceFrame(Math.min(36.0, i * 0.5), "race"), duration: i === 72 ? 2.2 : 0.25 });
  }
  raceFrames.push({ node: renderRaceFrame(36.0, "cta"), duration: 3.6 });

  const videoSpecs = [
    { file: "agent-race-react-1080p.mp4", gif: { file: "agent-race-react.gif", width: 1040 }, width: 1920, height: 1080, duration_s: 23.8, frames: raceFrames },
    { file: "lifecycle-guardrails-square.mp4", gif: { file: "lifecycle-guardrails-square.gif", width: 760 }, width: 1080, height: 1080, duration_s: 18.0, frames: [...sampleTimeline(14.5, 0.35, 0.35, renderGuardrailFluidFrame), { node: renderGuardrailFluidFrame(15.0), duration: 3.2 }] },
    { file: "zero-touch-install-1080p.mp4", gif: { file: "zero-touch-install.gif", width: 1040 }, width: 1920, height: 1080, duration_s: 15.5, frames: [...sampleTimeline(12.2, 0.3, 0.3, renderZeroTouchFrame), { node: renderZeroTouchFrame(13.0), duration: 3.0 }] },
    { file: "four-agent-battle-royale-1080p.mp4", gif: { file: "four-agent-battle-royale.gif", width: 1040 }, width: 1920, height: 1080, duration_s: 18.5, frames: [...sampleTimeline(12.6, 0.3, 2.7, renderBattleRoyaleFrame), { node: renderBattleRoyaleFrame(16.0), duration: 3.2 }] },
    { file: "polyglot-sql-cochange-1080p.mp4", gif: { file: "polyglot-sql-cochange.gif", width: 1040 }, width: 1920, height: 1080, duration_s: 17.0, frames: [...sampleTimeline(12.0, 0.35, 1.8, renderPolyglotSqlFrame), { node: renderPolyglotSqlFrame(14.5), duration: 3.2 }] },
    { file: "pagerank-context-crush-square.mp4", gif: { file: "pagerank-context-crush-square.gif", width: 760 }, width: 1080, height: 1080, duration_s: 16.0, frames: [...sampleTimeline(11.0, 0.3, 1.8, renderContextCrushFrame), { node: renderContextCrushFrame(13.5), duration: 3.2 }] },
    { file: "vertical-short-grep-lie-9x16.mp4", gif: null, width: 1080, height: 1920, duration_s: 19.0, frames: [...sampleTimeline(14.0, 0.35, 1.6, renderVerticalShortGrepLie), { node: renderVerticalShortGrepLie(16.0), duration: 3.4 }] },
    { file: "vertical-short-155x-context-9x16.mp4", gif: null, width: 1080, height: 1920, duration_s: 17.0, frames: [...sampleTimeline(12.4, 0.35, 1.4, renderVerticalShort155x), { node: renderVerticalShort155x(14.5), duration: 3.2 }] },
  ];

  const videoManifest = [];
  const gifManifest = [];

  for (const spec of videoSpecs) {
    const outPath = join(VID_DIR, spec.file);
    console.log(`Rendering ${spec.frames.length} keyframes -> ${spec.file}...`);
    await encodeSlidesToMp4({ fonts, width: spec.width, height: spec.height, frames: spec.frames, outPath });
    const bytes = statSync(outPath).size;
    videoManifest.push({ file: `videos/${spec.file}`, width: spec.width, height: spec.height, fps: 24, duration_s: spec.duration_s, bytes });
    console.log(`✓ MP4 ${spec.file} (${spec.width}×${spec.height}, ${(bytes / 1024).toFixed(1)} KB)`);

    if (spec.gif) {
      const gifPath = join(GIF_DIR, spec.gif.file);
      encodeMp4ToGif(outPath, gifPath, spec.gif.width);
      const gifBytes = statSync(gifPath).size;
      gifManifest.push({ file: `gifs/${spec.gif.file}`, width: spec.gif.width, bytes: gifBytes });
      console.log(`✓ GIF ${spec.gif.file} (${spec.gif.width}px wide, ${(gifBytes / 1024).toFixed(1)} KB)`);
    }
  }

  const manifest = {
    version: cargoPkg.version,
    benchmarks_sha256: BENCH_SHA256,
    images: imageManifest,
    videos: videoManifest,
    gifs: gifManifest,
  };
  writeFileSync(MANIFEST_PATH, JSON.stringify(manifest, null, 2) + "\n", "utf8");
  console.log(`✓ Wrote ${MANIFEST_PATH}`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
