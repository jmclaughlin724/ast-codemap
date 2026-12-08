#!/usr/bin/env node
/**
 * Generate the full Tier 2 shareable visual & video suite directly from live Cargo.toml version
 * benchmark data using takumi-js (Hanken Grotesk + IBM Plex Mono) + ffmpeg:
 *
 *   12 PNG Cards (marketing/assets/images/):
 *     01..04 (1600×900)           Core launch thread & blog diagrams
 *     05..08 (1600×900)           Bookmark-worthy terminal/code shots & team ROI table
 *     linkedin-slide-01..04       (1080×1350) 4:5 portrait LinkedIn/Reddit carousel
 *
 *   8 Fluid H.264 MP4 Videos (marketing/assets/videos/, 24fps yuv420p +faststart):
 *     agent-race-react-1080p.mp4               (1920×1080, ~23.8s)
 *     lifecycle-guardrails-square.mp4          (1080×1080, ~18.0s, upgraded fluid animation)
 *     zero-touch-install-1080p.mp4             (1920×1080, ~15.5s)
 *     four-agent-battle-royale-1080p.mp4       (1920×1080, ~18.5s)
 *     polyglot-sql-cochange-1080p.mp4          (1920×1080, ~17.0s)
 *     pagerank-context-crush-square.mp4        (1080×1080, ~16.0s)
 *     vertical-short-grep-lie-9x16.mp4         (1080×1920, ~19.0s, Shorts/Reels/TikTok)
 *     vertical-short-155x-context-9x16.mp4     (1080×1920, ~17.0s, Shorts/Reels/TikTok)
 *
 *   6 Looping Diff-Palette GIFs (marketing/assets/gifs/) for GitHub/Discord/Slack/Blogs.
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
  brandTint: "rgba(242, 106, 27, 0.15)",
  brandBorder: "rgba(242, 106, 27, 0.40)",
  green: "#34B374",
  greenTint: "rgba(52, 179, 116, 0.14)",
  greenBorder: "rgba(52, 179, 116, 0.42)",
  amber: "#D99B26",
  amberTint: "rgba(217, 155, 38, 0.14)",
  amberBorder: "rgba(217, 155, 38, 0.42)",
  red: "#E05A47",
  redTint: "rgba(224, 90, 71, 0.14)",
  redBorder: "rgba(224, 90, 71, 0.42)",
  blue: "#6BA8FF",
  blueTint: "rgba(107, 168, 255, 0.14)",
  blueBorder: "rgba(107, 168, 255, 0.42)",
};

const DISPLAY = '"Hanken Grotesk"';
const MONO = '"IBM Plex Mono"';

function fmtTok(n) {
  if (n < 1000) return `${Math.round(n)}`;
  return `${(n / 1000).toFixed(1)}k`;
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

function pill(label, { color = PALETTE.brandBright, bg = PALETTE.brandTint, border = PALETTE.brandBorder, fontSize = 13 } = {}) {
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      backgroundColor: bg,
      border: `1px solid ${border}`,
      borderRadius: 999,
      paddingLeft: 12,
      paddingRight: 12,
      paddingTop: 5,
      paddingBottom: 5,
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

function cardHeader(kicker, title, badgeText) {
  return container({
    style: {
      display: "flex",
      alignItems: "flex-start",
      justifyContent: "space-between",
      gap: 24,
    },
    children: [
      container({
        style: { display: "flex", flexDirection: "column", gap: 10, flex: 1 },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 10 },
            children: [
              container({
                style: { width: 9, height: 9, borderRadius: 2, backgroundColor: PALETTE.brand },
              }),
              text(kicker, {
                color: PALETTE.brandBright,
                fontFamily: MONO,
                fontSize: 13,
                fontWeight: 600,
                letterSpacing: "0.08em",
              }),
            ],
          }),
          text(title, {
            color: PALETTE.ink,
            fontFamily: DISPLAY,
            fontSize: 40,
            fontWeight: 700,
            letterSpacing: "-0.035em",
            lineHeight: 1.08,
          }),
        ],
      }),
      container({
        style: { display: "flex", alignItems: "center", gap: 12 },
        children: [
          badgeText
            ? pill(badgeText, {
                color: PALETTE.muted,
                bg: PALETTE.card,
                border: PALETTE.border,
                fontSize: 13,
              })
            : null,
          container({
            style: { display: "flex", alignItems: "center", gap: 10 },
            children: [
              image({ src: ICONS.logo, width: 32, height: 32 }),
              text("ast-codemap", {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: 22,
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

function cardFooter(leftText, rightText) {
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      justifyContent: "space-between",
      paddingTop: 16,
      borderTop: `1px solid ${PALETTE.border}`,
    },
    children: [
      text(leftText, {
        color: PALETTE.muted,
        fontFamily: MONO,
        fontSize: 15,
        fontWeight: 500,
      }),
      text(rightText, {
        color: PALETTE.dim,
        fontFamily: MONO,
        fontSize: 15,
        fontWeight: 500,
      }),
    ],
  });
}

function bar(pct, color, height = 10) {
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
          width: `${Math.max(2, Math.min(100, pct))}%`,
          height,
          borderRadius: 999,
          backgroundColor: color,
        },
      }),
    ],
  });
}

function windowDots(title, rightBadge = null) {
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      justifyContent: "space-between",
      paddingLeft: 20,
      paddingRight: 20,
      paddingTop: 14,
      paddingBottom: 14,
      backgroundColor: PALETTE.card,
      borderBottom: `1px solid ${PALETTE.border}`,
    },
    children: [
      container({
        style: { display: "flex", alignItems: "center", gap: 14 },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 8 },
            children: [
              container({ style: { width: 12, height: 12, borderRadius: 999, backgroundColor: "#E05A47" } }),
              container({ style: { width: 12, height: 12, borderRadius: 999, backgroundColor: "#D99B26" } }),
              container({ style: { width: 12, height: 12, borderRadius: 999, backgroundColor: "#34B374" } }),
            ],
          }),
          text(title, { color: PALETTE.muted, fontFamily: MONO, fontSize: 13.5, fontWeight: 500 }),
        ],
      }),
      rightBadge,
    ].filter(Boolean),
  });
}

function agentPillStrip(size = "md") {
  const isLg = size === "lg";
  return container({
    style: { display: "flex", flexWrap: "wrap", gap: isLg ? 16 : 12, justifyContent: "center" },
    children: [
      { l: "Claude Code", i: ICONS.claude },
      { l: "OpenAI Codex", i: ICONS.codex },
      { l: "Antigravity", i: ICONS.antigravity },
      { l: "Hermes Agent", i: ICONS.hermes },
      { l: "Any MCP Client", i: ICONS.mcp },
    ].map((a) =>
      container({
        style: {
          display: "flex",
          alignItems: "center",
          gap: 10,
          backgroundColor: PALETTE.card,
          border: `1px solid ${PALETTE.border}`,
          borderRadius: 12,
          paddingLeft: isLg ? 18 : 14,
          paddingRight: isLg ? 20 : 16,
          paddingTop: isLg ? 12 : 9,
          paddingBottom: isLg ? 12 : 9,
        },
        children: [
          image({ src: a.i, width: isLg ? 22 : 18, height: isLg ? 22 : 18 }),
          text(a.l, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: isLg ? 18 : 15, fontWeight: 600 }),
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
        gap: 6,
        backgroundColor: bg,
        border: `1.5px solid ${border}`,
        borderRadius: 12,
        paddingLeft: 18,
        paddingRight: 18,
        paddingTop: 14,
        paddingBottom: 14,
        flex: 1,
      },
      children: [
        text(label, { color: accent, fontFamily: DISPLAY, fontSize: 19, fontWeight: 700 }),
        text(sub, { color: PALETTE.muted, fontFamily: MONO, fontSize: 13 }),
      ],
    });

  const arrow = (color = PALETTE.dim) =>
    text("->", { color, fontFamily: MONO, fontSize: 22, fontWeight: 700 });

  return container({
    style: {
      width: 1600,
      height: 900,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 64,
      paddingRight: 64,
      paddingTop: 52,
      paddingBottom: 42,
    },
    children: [
      cardHeader(
        "WHY TEXT SEARCH FAILS ON REAL REPOSITORIES",
        "Why Grep misses 92% of blast radius on facebook/react",
        "Entrypoint/Pipeline.ts · 4,584 files"
      ),
      container({
        style: { display: "flex", flexDirection: "column", gap: 24, marginTop: 20, marginBottom: 14 },
        children: [
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              gap: 18,
              backgroundColor: PALETTE.card,
              border: `1.5px solid ${PALETTE.border}`,
              borderRadius: 18,
              padding: 28,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("DEFAULT AI AGENT · GLOB + GREP + READ", {
                    color: PALETTE.muted,
                    fontFamily: MONO,
                    fontSize: 14,
                    fontWeight: 600,
                    letterSpacing: "0.06em",
                  }),
                  pill("12 / 148 dependents (8.1%) · 0 / 21 Glob tests · 81.6 KB", {
                    color: PALETTE.amber,
                    bg: PALETTE.amberTint,
                    border: PALETTE.amberBorder,
                    fontSize: 14,
                  }),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 16 },
                children: [
                  stepBox('Grep "Pipeline"', "40 text matches repo-wide"),
                  arrow(PALETTE.amber),
                  stepBox("27 False Alarms", "Docs, comments & unrelated pkgs", {
                    border: PALETTE.amberBorder,
                    bg: PALETTE.amberTint,
                    accent: PALETTE.amber,
                  }),
                  arrow(PALETTE.dim),
                  stepBox("136 Invisible Callers", "Imported via Entrypoint/index.ts & pkg exports", {
                    border: PALETTE.redBorder,
                    bg: PALETTE.redTint,
                    accent: PALETTE.red,
                  }),
                  arrow(PALETTE.dim),
                  stepBox("18–21 Missed Tests", 'Glob "*pipeline*test*" hits 0/21 real suites', {
                    border: PALETTE.redBorder,
                    bg: PALETTE.redTint,
                    accent: PALETTE.red,
                  }),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 24 },
                children: [
                  container({
                    style: { flex: 1, display: "flex", flexDirection: "column", gap: 6 },
                    children: [
                      text("DEPENDENTS FOUND: 8.1% (12 / 148)", {
                        color: PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 13,
                        fontWeight: 600,
                      }),
                      bar(8.1, PALETTE.barDef, 10),
                    ],
                  }),
                  container({
                    style: { flex: 1, display: "flex", flexDirection: "column", gap: 6 },
                    children: [
                      text("CONTEXT BURNED: 81.6 KB (19,899 o200k tokens)", {
                        color: PALETTE.amber,
                        fontFamily: MONO,
                        fontSize: 13,
                        fontWeight: 600,
                      }),
                      bar(100, PALETTE.amber, 10),
                    ],
                  }),
                ],
              }),
            ],
          }),
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              gap: 18,
              backgroundColor: PALETTE.card,
              border: `1.5px solid ${PALETTE.brandBorder}`,
              borderRadius: 18,
              padding: 28,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("WITH AST-CODEMAP · LOCAL RUST AST + SQLITE v3 GRAPH", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 14,
                    fontWeight: 600,
                    letterSpacing: "0.06em",
                  }),
                  pill("148 / 148 dependents (100%) · 21 / 21 tests · 455 tok (43.7× smaller)", {
                    color: PALETTE.green,
                    bg: PALETTE.greenTint,
                    border: PALETTE.greenBorder,
                    fontSize: 14,
                  }),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 16 },
                children: [
                  stepBox("Edit Pipeline.ts", "PreToolUse fires in 4.1 ms", {
                    border: PALETTE.brandBorder,
                    accent: PALETTE.ink,
                  }),
                  arrow(PALETTE.brand),
                  stepBox("oxc + oxc_resolver", "8,380 AST edges · barrel symbol filter", {
                    border: PALETTE.brandBorder,
                    bg: PALETTE.brandTint,
                    accent: PALETTE.brandBright,
                  }),
                  arrow(PALETTE.brand),
                  stepBox("148 / 148 Callers", "Direct, barrel & cross-pkg · 0 false alarms", {
                    border: PALETTE.brandBorder,
                    bg: PALETTE.brandTint,
                    accent: PALETTE.brandBright,
                  }),
                  arrow(PALETTE.green),
                  stepBox("21 / 21 Test Suites", "+ CODEOWNERS + git co-changes (2.1 KB)", {
                    border: PALETTE.greenBorder,
                    bg: PALETTE.greenTint,
                    accent: PALETTE.green,
                  }),
                ],
              }),
              container({
                style: { display: "flex", alignItems: "center", gap: 24 },
                children: [
                  container({
                    style: { flex: 1, display: "flex", flexDirection: "column", gap: 6 },
                    children: [
                      text("DEPENDENTS FOUND: 100% (148 / 148 · 0 NOISE)", {
                        color: PALETTE.brandBright,
                        fontFamily: MONO,
                        fontSize: 13,
                        fontWeight: 600,
                      }),
                      bar(100, PALETTE.brand, 10),
                    ],
                  }),
                  container({
                    style: { flex: 1, display: "flex", flexDirection: "column", gap: 6 },
                    children: [
                      text("CONTEXT SENT: 2.1 KB (455 tokens · 43.7× FEWER TOKENS)", {
                        color: PALETTE.green,
                        fontFamily: MONO,
                        fontSize: 13,
                        fontWeight: 600,
                      }),
                      bar(2.5, PALETTE.green, 10),
                    ],
                  }),
                ],
              }),
            ],
          }),
        ],
      }),
      cardFooter(
        "Reproduce locally: cargo run --release --example agent_vs_codemap",
        "github.com/jmclaughlin724/ast-codemap"
      ),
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
      name: "Nous Hermes Agent",
      sub: "v0.22.4 · glm-5.3 · 3/3 tasks",
      icon: ICONS.hermes,
      delta: `-${hermes.aggregate.total_reduction_pct}% tokens`,
      speed: `${(hermes.aggregate.default_duration_ms / hermes.aggregate.codemap_duration_ms).toFixed(1)}× faster`,
      tokLine: `${fmtTok(hermes.aggregate.default_total_tokens)} -> ${fmtTok(hermes.aggregate.codemap_total_tokens)} total tok`,
      extra: `Fresh+out: -${hermes.aggregate.fresh_reduction_pct}% · Symbol Lookup 4.7× faster`,
      pctLeft: (hermes.aggregate.codemap_total_tokens / hermes.aggregate.default_total_tokens) * 100,
    },
    {
      name: "Claude Code",
      sub: "2.1.339 · claude-opus-5-5 · 3/3 tasks",
      icon: ICONS.claude,
      delta: `-${claude.aggregate.total_reduction_pct}% tokens`,
      speed: `${(claude.aggregate.default_duration_ms / claude.aggregate.codemap_duration_ms).toFixed(1)}× faster`,
      tokLine: `${fmtTok(claude.aggregate.default_total_tokens)} -> ${fmtTok(claude.aggregate.codemap_total_tokens)} total tok`,
      extra: `Turns: 27 -> 7 · Cost: $0.56 -> $0.30 (-47%) · Recall: 54% -> 100%`,
      pctLeft: (claude.aggregate.codemap_total_tokens / claude.aggregate.default_total_tokens) * 100,
    },
    {
      name: "OpenAI Codex",
      sub: "0.172.0 · codex exec · 2/3 tasks",
      icon: ICONS.codex,
      delta: `-${codex.aggregate.total_reduction_pct}% tokens`,
      speed: `${(codex.aggregate.default_duration_ms / codex.aggregate.codemap_duration_ms).toFixed(1)}× faster`,
      tokLine: `${fmtTok(codex.aggregate.default_total_tokens)} -> ${fmtTok(codex.aggregate.codemap_total_tokens)} total tok`,
      extra: `Blast Radius: -57.3% tokens (161.3k -> 68.9k) · 3.1× faster`,
      pctLeft: (codex.aggregate.codemap_total_tokens / codex.aggregate.default_total_tokens) * 100,
    },
    {
      name: "Google Antigravity",
      sub: "1.5.25 · gemini-4-neon-high · 3/3 tasks",
      icon: ICONS.antigravity,
      delta: `-${agy.aggregate.total_reduction_pct}% tokens`,
      speed: `${(agy.aggregate.default_duration_ms / agy.aggregate.codemap_duration_ms).toFixed(1)}× faster`,
      tokLine: `${fmtTok(agy.aggregate.default_total_tokens)} -> ${fmtTok(agy.aggregate.codemap_total_tokens)} total tok`,
      extra: `Blast Radius: -71.6% (4.0× faster) · 3 -> 0 spills · Recall: 60% -> 100%`,
      pctLeft: (agy.aggregate.codemap_total_tokens / agy.aggregate.default_total_tokens) * 100,
    },
  ];

  const agentTile = (c) =>
    container({
      style: {
        display: "flex",
        flexDirection: "column",
        justifyContent: "space-between",
        gap: 16,
        backgroundColor: PALETTE.card,
        border: `1.5px solid ${PALETTE.border}`,
        borderRadius: 16,
        padding: 26,
        width: 722,
      },
      children: [
        container({
          style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
          children: [
            container({
              style: { display: "flex", alignItems: "center", gap: 12 },
              children: [
                image({ src: c.icon, width: 28, height: 28 }),
                container({
                  style: { display: "flex", flexDirection: "column", gap: 2 },
                  children: [
                    text(c.name, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 22, fontWeight: 700 }),
                    text(c.sub, { color: PALETTE.dim, fontFamily: MONO, fontSize: 12 }),
                  ],
                }),
              ],
            }),
            container({
              style: { display: "flex", gap: 8 },
              children: [
                pill(c.delta, { fontSize: 13 }),
                pill(c.speed, {
                  color: PALETTE.green,
                  bg: PALETTE.greenTint,
                  border: PALETTE.greenBorder,
                  fontSize: 13,
                }),
              ],
            }),
          ],
        }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 8 },
          children: [
            container({
              style: { display: "flex", justifyContent: "space-between" },
              children: [
                text("Default Glob/Grep/Read vs. ast-codemap MCP", {
                  color: PALETTE.dim,
                  fontFamily: MONO,
                  fontSize: 12.5,
                }),
                text(c.tokLine, { color: PALETTE.ink, fontFamily: MONO, fontSize: 13, fontWeight: 600 }),
              ],
            }),
            bar(100, PALETTE.barDef, 9),
            bar(c.pctLeft, PALETTE.brand, 9),
          ],
        }),
        container({
          style: {
            display: "flex",
            backgroundColor: PALETTE.cardInset,
            border: `1px solid ${PALETTE.borderSoft}`,
            borderRadius: 10,
            paddingLeft: 14,
            paddingRight: 14,
            paddingTop: 10,
            paddingBottom: 10,
          },
          children: [text(c.extra, { color: PALETTE.muted, fontFamily: MONO, fontSize: 13 })],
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
      paddingLeft: 64,
      paddingRight: 64,
      paddingTop: 52,
      paddingBottom: 42,
    },
    children: [
      cardHeader(
        "HEADLESS MULTI-AGENT A/B TELEMETRY",
        "4 AI coding agents benchmarked on facebook/react",
        `4,584 files · ${VERSION}`
      ),
      container({
        style: { display: "flex", flexDirection: "column", gap: 24, marginTop: 20, marginBottom: 14 },
        children: [
          container({ style: { display: "flex", gap: 28 }, children: [agentTile(cards[0]), agentTile(cards[1])] }),
          container({ style: { display: "flex", gap: 28 }, children: [agentTile(cards[2]), agentTile(cards[3])] }),
        ],
      }),
      cardFooter(
        "Every harness cut total tokens 42.5%–65.4% & ran 1.8×–2.7× faster · 100% recall",
        "jmclaughlin724.github.io/ast-codemap/benchmarks"
      ),
    ],
  });
}

function buildCard03DecisionMatrix() {
  const rows = [
    {
      q: "Transitive blast radius & covering tests",
      cm: "100% exact (4.1 ms hook)",
      lsp: "Single-symbol refs only",
      grep: "Misses 86–92% (barrels)",
      rag: "Probabilistic top-K chunks",
    },
    {
      q: "Repo architecture hubs & public outlines",
      cm: "Weighted PageRank (7.6 ms)",
      lsp: "Not supported",
      grep: "Filename heuristics (20%)",
      rag: "No import graph authority",
    },
    {
      q: "Non-code co-changes (.sql, .proto, config)",
      cm: "Rename-aware gix history",
      lsp: "Blind to git history",
      grep: "0% (no shared tokens)",
      rag: "Misses commit coupling",
    },
    {
      q: "Load-time import cycles & [[boundaries]]",
      cm: "9.9 ms · ignores import type",
      lsp: "No layer boundary gates",
      grep: "Cannot resolve modules",
      rag: "Cannot enforce rules",
    },
    {
      q: "Type errors & semantic go-to-definition",
      cm: "Complements editor LSP",
      lsp: "Best tool (compiler AST)",
      grep: "No type checking",
      rag: "No type checking",
    },
    {
      q: "Data privacy & runtime footprint",
      cm: "100% local · 0 cloud bytes",
      lsp: "Local language daemon",
      grep: "Local raw text scan",
      rag: "Often cloud-indexed",
    },
  ];
  const colW = [380, 290, 250, 270, 282];
  const cell = (val, width, { color = PALETTE.muted, bg = "transparent", bold = false, borderRight = true } = {}) =>
    container({
      style: {
        display: "flex",
        alignItems: "center",
        width,
        backgroundColor: bg,
        paddingLeft: 18,
        paddingRight: 16,
        paddingTop: 15,
        paddingBottom: 15,
        borderRight: borderRight ? `1px solid ${PALETTE.borderSoft}` : "none",
      },
      children: [
        text(val, {
          color,
          fontFamily: bold ? DISPLAY : MONO,
          fontSize: bold ? 16 : 13.5,
          fontWeight: bold ? 700 : 500,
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
      paddingLeft: 64,
      paddingRight: 64,
      paddingTop: 52,
      paddingBottom: 42,
    },
    children: [
      cardHeader(
        "PICK THE RIGHT LAYER FOR THE QUESTION",
        "ast-codemap vs. LSP vs. Grep vs. Cloud Vector RAG",
        "Complements LSP & Grep"
      ),
      container({
        style: {
          display: "flex",
          flexDirection: "column",
          backgroundColor: PALETTE.card,
          border: `1.5px solid ${PALETTE.border}`,
          borderRadius: 18,
          overflow: "hidden",
          marginTop: 20,
          marginBottom: 14,
        },
        children: [
          container({
            style: { display: "flex", backgroundColor: PALETTE.terminal, borderBottom: `1.5px solid ${PALETTE.border}` },
            children: [
              cell("ENGINEERING QUESTION", colW[0], { color: PALETTE.dim, bold: true }),
              cell("AST-CODEMAP (LOCAL AST + GIT)", colW[1], { color: PALETTE.brandBright, bg: PALETTE.brandTint, bold: true }),
              cell("EDITOR LSP", colW[2], { color: PALETTE.ink, bold: true }),
              cell("GLOB / GREP", colW[3], { color: PALETTE.muted, bold: true }),
              cell("CLOUD VECTOR RAG", colW[4], { color: PALETTE.muted, bold: true, borderRight: false }),
            ],
          }),
          ...rows.map((r, i) =>
            container({
              style: { display: "flex", borderBottom: i < rows.length - 1 ? `1px solid ${PALETTE.borderSoft}` : "none" },
              children: [
                cell(r.q, colW[0], { color: PALETTE.ink, bold: true }),
                cell(r.cm, colW[1], {
                  color: i === 4 ? PALETTE.muted : PALETTE.brandBright,
                  bg: i === 4 ? PALETTE.cardInset : "rgba(242, 106, 27, 0.06)",
                }),
                cell(r.lsp, colW[2], { color: i === 4 ? PALETTE.green : PALETTE.muted }),
                cell(r.grep, colW[3], { color: PALETTE.dim }),
                cell(r.rag, colW[4], { color: PALETTE.dim, borderRight: false }),
              ],
            })
          ),
        ],
      }),
      cardFooter(
        "Use ast-codemap for repo structure, blast radius, tests & history · Use LSP for types & symbol refs",
        "jmclaughlin724.github.io/ast-codemap"
      ),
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
        border: `1.5px solid ${highlight ? PALETTE.brandBorder : PALETTE.border}`,
        borderRadius: 16,
        padding: 24,
        gap: 16,
      },
      children: [
        container({
          style: { display: "flex", flexDirection: "column", gap: 6 },
          children: [
            text(num, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 12.5, fontWeight: 600, letterSpacing: "0.08em" }),
            text(title, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 23, fontWeight: 700, letterSpacing: "-0.02em" }),
          ],
        }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 10 },
          children: items.map((it) =>
            container({
              style: {
                display: "flex",
                flexDirection: "column",
                gap: 3,
                backgroundColor: PALETTE.cardInset,
                border: `1px solid ${PALETTE.borderSoft}`,
                borderRadius: 10,
                paddingLeft: 14,
                paddingRight: 14,
                paddingTop: 11,
                paddingBottom: 11,
              },
              children: [
                text(it.t, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 16, fontWeight: 600 }),
                text(it.s, { color: PALETTE.muted, fontFamily: MONO, fontSize: 12 }),
              ],
            })
          ),
        }),
        text(footerText, { color: highlight ? PALETTE.brandBright : PALETTE.dim, fontFamily: MONO, fontSize: 12.5, fontWeight: 600 }),
      ],
    });

  const hosts = [
    { name: "Claude Code", icon: ICONS.claude, detail: "Marketplace plugin + 6 hooks" },
    { name: "OpenAI Codex", icon: ICONS.codex, detail: "Codex plugin + --agent codex" },
    { name: "Antigravity", icon: ICONS.antigravity, detail: "Native plugin + MCP + hooks" },
    { name: "Hermes Agent", icon: ICONS.hermes, detail: "Agent Plugins v1 portable pkg" },
    { name: "Cursor · Windsurf · Zed", icon: ICONS.mcp, detail: "7 read-only stdio MCP tools" },
  ];

  return container({
    style: {
      width: 1600,
      height: 900,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 64,
      paddingRight: 64,
      paddingTop: 52,
      paddingBottom: 42,
    },
    children: [
      cardHeader(
        "SINGLE RUST BINARY · ZERO DAEMONS · ZERO TELEMETRY",
        "One local repo graph across every AI coding agent",
        "macOS · Linux · Windows"
      ),
      container({
        style: { display: "flex", flexDirection: "column", gap: 22, marginTop: 18, marginBottom: 12 },
        children: [
          container({
            style: { display: "flex", gap: 20 },
            children: [
              stageCard(
                "01 · PARSE & RESOLVE",
                "6 Languages + Git",
                [
                  { t: "TS / JS (oxc + oxc_resolver)", s: "tsconfig paths, barrels, #imports, no node_modules" },
                  { t: "Rust · Python · Go (tree-sitter)", s: "Cargo workspaces, pyproject, go.work, //go:embed" },
                  { t: "SQL (sqlparser) + .git (gix)", s: "9 dialects, sqlx::query_file!, CODEOWNERS, renames" },
                ],
                "Cold: 868 ms · Stat sync: 36.4 ms"
              ),
              stageCard(
                "02 · LOCAL SQLITE v3 GRAPH",
                ".codemap/index-v3.sqlite3",
                [
                  { t: "Weighted PageRank Authority", s: "Ranks core architectural hubs in 7.6 ms" },
                  { t: "Barrel-Filtered Blast Radius", s: "Exact multi-hop callers & covering tests" },
                  { t: "Tarjan Load-Time SCC + Rules", s: "Ignores 1,321 import type edges; enforces [[boundaries]]" },
                ],
                "12.0 MiB on React · 0 cloud bytes",
                true
              ),
              stageCard(
                "03 · PUSH + PULL DELIVERY",
                "Hooks, MCP & CI Gates",
                [
                  { t: "Automatic Lifecycle Hooks", s: "SessionStart · PreToolUse (4.1 ms) · PostToolUse (9.9 ms)" },
                  { t: "7 Read-Only stdio MCP Tools", s: "repo_map, file_context, impact, symbol_search, ..." },
                  { t: "CLI + GitHub Actions CI", s: "codemap diagnostics --json fails PRs on cycles/layers" },
                ],
                "cargo install ast-codemap · MIT"
              ),
            ],
          }),
          container({
            style: {
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 14,
              backgroundColor: PALETTE.terminal,
              border: `1px solid ${PALETTE.border}`,
              borderRadius: 14,
              padding: 16,
            },
            children: hosts.map((h) =>
              container({
                style: {
                  display: "flex",
                  alignItems: "center",
                  gap: 10,
                  backgroundColor: PALETTE.card,
                  border: `1px solid ${PALETTE.borderSoft}`,
                  borderRadius: 10,
                  paddingLeft: 12,
                  paddingRight: 14,
                  paddingTop: 10,
                  paddingBottom: 10,
                  flex: 1,
                },
                children: [
                  image({ src: h.icon, width: 22, height: 22 }),
                  container({
                    style: { display: "flex", flexDirection: "column", gap: 2 },
                    children: [
                      text(h.name, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 14.5, fontWeight: 700 }),
                      text(h.detail, { color: PALETTE.dim, fontFamily: MONO, fontSize: 10.5 }),
                    ],
                  }),
                ],
              })
            ),
          }),
        ],
      }),
      cardFooter("Install once at user scope · Opt-in per repo via codemap init --local", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* NEW 16:9 Bookmark-Worthy Terminal & Code Shot Cards 05–08 (1600×900)       */
/* -------------------------------------------------------------------------- */

function buildCard05PreToolUseShot() {
  const termLine = (prefix, content, color = PALETTE.ink, prefixColor = PALETTE.dim) =>
    container({
      style: { display: "flex", gap: 12 },
      children: [
        prefix ? text(prefix, { color: prefixColor, fontFamily: MONO, fontSize: 15, fontWeight: 600 }) : null,
        text(content, { color, fontFamily: MONO, fontSize: 15 }),
      ].filter(Boolean),
    });

  return container({
    style: {
      width: 1600,
      height: 900,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 64,
      paddingRight: 64,
      paddingTop: 48,
      paddingBottom: 40,
    },
    children: [
      cardHeader(
        "WHAT YOUR AGENT SEES AUTOMATICALLY BEFORE AN EDIT",
        "455 tokens injected in 4.1 ms via PreToolUse",
        "Zero manual tool calls"
      ),
      container({
        style: {
          display: "flex",
          flexDirection: "column",
          backgroundColor: PALETTE.terminal,
          border: `1.5px solid ${PALETTE.brandBorder}`,
          borderRadius: 18,
          overflow: "hidden",
          marginTop: 18,
          marginBottom: 14,
          flex: 1,
        },
        children: [
          windowDots(
            "codemap hook pre-edit · compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts",
            pill("4.1 ms · 2.1 KB · 455 tok (43.7× smaller than Grep)", {
              color: PALETTE.green,
              bg: PALETTE.greenTint,
              border: PALETTE.greenBorder,
              fontSize: 12.5,
            })
          ),
          container({
            style: { display: "flex", flexDirection: "column", gap: 11, padding: 28, flex: 1, justifyContent: "center" },
            children: [
              termLine("[codemap PreToolUse]", "File: Entrypoint/Pipeline.ts  (PageRank #12 · 148 total dependents)", PALETTE.brandBright, PALETTE.brand),
              termLine("Direct importers (4):", "Entrypoint/index.ts · BabelPlugin.ts · Program.ts · Playground/compile.ts", PALETTE.ink, PALETTE.muted),
              termLine("Transitive depth 2–5:", "144 indirect callers across workspace packages (resolved via barrel filter)", PALETTE.ink, PALETTE.muted),
              termLine("Covering tests (21):", "DisjointSet-test.ts · CodegenReactiveFunction-test.ts · Logger-test.ts", PALETTE.green, PALETTE.green),
              termLine("                    ", "parseConfigPragma-test.ts · BabelPluginReactCompiler-test.ts (+16 more)", PALETTE.green, PALETTE.green),
              termLine("CODEOWNERS:", "@facebook/react-compiler  (main dev: 41% commits · 3.0 ms lookup)", PALETTE.blue, PALETTE.blue),
              termLine("Git co-changes:", "Entrypoint/Options.ts (78% · 14 commits) · Program.ts (64% · 11 commits)", PALETTE.amber, PALETTE.amber),
              container({
                style: {
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  backgroundColor: PALETTE.brandTint,
                  border: `1px solid ${PALETTE.brandBorder}`,
                  borderRadius: 10,
                  paddingLeft: 18,
                  paddingRight: 18,
                  paddingTop: 12,
                  paddingBottom: 12,
                  marginTop: 8,
                },
                children: [
                  text("-> Agent skips 9 blind Grep/Glob turns & runs the exact 21 covering test suites.", {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 17,
                    fontWeight: 600,
                  }),
                  text("100% recall", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 14, fontWeight: 700 }),
                ],
              }),
            ],
          }),
        ],
      }),
      cardFooter("Works automatically in Claude Code, OpenAI Codex, Antigravity & Hermes", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

function buildCard06SqlCrossLangShot() {
  const codeLine = (ln, txt, color = PALETTE.ink) =>
    container({
      style: { display: "flex", gap: 14 },
      children: [
        text(String(ln).padStart(2, " "), { color: PALETTE.dim, fontFamily: MONO, fontSize: 13.5 }),
        text(txt, { color, fontFamily: MONO, fontSize: 13.5 }),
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
      paddingLeft: 64,
      paddingRight: 64,
      paddingTop: 48,
      paddingBottom: 40,
    },
    children: [
      cardHeader(
        `${VERSION} · NATIVE SQL AST + EMBEDDED QUERY EDGES`,
        "Edit a .sql schema — see every Rust, Go & TS caller",
        "9 SQL dialects + gix history"
      ),
      container({
        style: { display: "flex", gap: 24, flex: 1, marginTop: 18, marginBottom: 14 },
        children: [
          // Left: Polyglot source files
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              backgroundColor: PALETTE.terminal,
              border: `1.5px solid ${PALETTE.border}`,
              borderRadius: 16,
              overflow: "hidden",
            },
            children: [
              windowDots("Cross-language SQL references", pill("Rust · Go · SQL", { fontSize: 12 })),
              container({
                style: { display: "flex", flexDirection: "column", gap: 18, padding: 24, flex: 1 },
                children: [
                  container({
                    style: { display: "flex", flexDirection: "column", gap: 6, backgroundColor: PALETTE.card, borderRadius: 10, padding: 16 },
                    children: [
                      text("db/002_active_users.sql  (PostgreSQL DDL)", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 12.5, fontWeight: 600 }),
                      codeLine(1, "CREATE VIEW active_users AS", PALETTE.ink),
                      codeLine(2, "  SELECT id, email, plan_tier FROM users", PALETTE.ink),
                      codeLine(3, "  WHERE deleted_at IS NULL;", PALETTE.muted),
                    ],
                  }),
                  container({
                    style: { display: "flex", flexDirection: "column", gap: 6, backgroundColor: PALETTE.card, borderRadius: 10, padding: 16 },
                    children: [
                      text("src/db/users.rs  (sqlx::query_file! + include_str!)", { color: PALETTE.green, fontFamily: MONO, fontSize: 12.5, fontWeight: 600 }),
                      codeLine(12, 'const SCHEMA: &str = include_str!("../../db/002_active_users.sql");', PALETTE.ink),
                      codeLine(18, 'sqlx::query_file!("db/002_active_users.sql")', PALETTE.green),
                    ],
                  }),
                  container({
                    style: { display: "flex", flexDirection: "column", gap: 6, backgroundColor: PALETTE.card, borderRadius: 10, padding: 16 },
                    children: [
                      text("internal/store/embed.go  (//go:embed)", { color: PALETTE.blue, fontFamily: MONO, fontSize: 12.5, fontWeight: 600 }),
                      codeLine(7, "//go:embed ../../db/*.sql", PALETTE.blue),
                      codeLine(8, "var Migrations embed.FS", PALETTE.ink),
                    ],
                  }),
                ],
              }),
            ],
          }),

          // Right: codemap impact output
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              backgroundColor: PALETTE.terminal,
              border: `1.5px solid ${PALETTE.brandBorder}`,
              borderRadius: 16,
              overflow: "hidden",
            },
            children: [
              windowDots(
                "codemap impact db/002_active_users.sql",
                pill("0.7 ms · 100% caught", { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder, fontSize: 12 })
              ),
              container({
                style: { display: "flex", flexDirection: "column", gap: 14, padding: 24, flex: 1, justifyContent: "space-between" },
                children: [
                  container({
                    style: { display: "flex", flexDirection: "column", gap: 10 },
                    children: [
                      text("AST + EMBEDDED CALLERS (3 files):", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 13.5, fontWeight: 700 }),
                      text("  [sqlx]     src/db/users.rs:18 -> active_users", { color: PALETTE.ink, fontFamily: MONO, fontSize: 14 }),
                      text("  [embed]    internal/store/embed.go:7 -> db/*.sql", { color: PALETTE.ink, fontFamily: MONO, fontSize: 14 }),
                      text("  [sql_ref]  db/005_billing_report.sql -> active_users", { color: PALETTE.ink, fontFamily: MONO, fontSize: 14 }),
                      text("RENAME-AWARE GIT CO-CHANGES (gix):", { color: PALETTE.amber, fontFamily: MONO, fontSize: 13.5, fontWeight: 700, marginTop: 8 }),
                      text("  [88% · 14 commits]  src/billing/tier.ts  (tracked across git mv)", { color: PALETTE.ink, fontFamily: MONO, fontSize: 14 }),
                      text("COVERING TESTS (2 suites):", { color: PALETTE.green, fontFamily: MONO, fontSize: 13.5, fontWeight: 700, marginTop: 8 }),
                      text("  tests/users_integration.rs · internal/store/store_test.go", { color: PALETTE.green, fontFamily: MONO, fontSize: 14 }),
                    ],
                  }),
                  container({
                    style: {
                      display: "flex",
                      backgroundColor: PALETTE.card,
                      border: `1px solid ${PALETTE.border}`,
                      borderRadius: 10,
                      padding: 14,
                    },
                    children: [
                      text("Grep across .ts/.rs files finds 0/6 coupled .sql pairs. ast-codemap finds 6/6 in 0.7 ms.", {
                        color: PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 13,
                      }),
                    ],
                  }),
                ],
              }),
            ],
          }),
        ],
      }),
      cardFooter("Pure Rust sqlparser + tree-sitter + gix · 0 database connection required", "jmclaughlin724.github.io/ast-codemap"),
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
      paddingLeft: 64,
      paddingRight: 64,
      paddingTop: 48,
      paddingBottom: 40,
    },
    children: [
      cardHeader(
        "ARCHITECTURAL GUARDRAILS IN POSTTOOLUSE & GITHUB ACTIONS",
        "Enforce layer boundaries in 9.9 ms — zero false cycles",
        "Ignores 1,321 import type edges"
      ),
      container({
        style: { display: "flex", gap: 24, flex: 1, marginTop: 18, marginBottom: 14 },
        children: [
          container({
            style: {
              flex: 0.9,
              display: "flex",
              flexDirection: "column",
              backgroundColor: PALETTE.terminal,
              border: `1.5px solid ${PALETTE.border}`,
              borderRadius: 16,
              overflow: "hidden",
            },
            children: [
              windowDots(".codemap.toml", pill("Team-committed config", { color: PALETTE.muted, bg: PALETTE.cardInset, border: PALETTE.border, fontSize: 12 })),
              container({
                style: { display: "flex", flexDirection: "column", gap: 9, padding: 26, flex: 1, justifyContent: "center" },
                children: [
                  text("[[boundaries]]", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 16, fontWeight: 700 }),
                  text('name = "core-no-interfaces"', { color: PALETTE.ink, fontFamily: MONO, fontSize: 15 }),
                  text('from = ["src/lang/**", "src/resolve/**",', { color: PALETTE.green, fontFamily: MONO, fontSize: 15 }),
                  text('        "src/store.rs", "src/graph.rs"]', { color: PALETTE.green, fontFamily: MONO, fontSize: 15 }),
                  text('deny = ["src/cli.rs", "src/mcp.rs",', { color: PALETTE.red, fontFamily: MONO, fontSize: 15 }),
                  text('        "src/hooks.rs", "src/main.rs"]', { color: PALETTE.red, fontFamily: MONO, fontSize: 15 }),
                  text("", { fontSize: 8 }),
                  text("[sql]", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 16, fontWeight: 700 }),
                  text('dialect = "auto"  # or postgres/sqlite/mysql/...', { color: PALETTE.muted, fontFamily: MONO, fontSize: 14 }),
                ],
              }),
            ],
          }),
          container({
            style: {
              flex: 1.1,
              display: "flex",
              flexDirection: "column",
              backgroundColor: PALETTE.terminal,
              border: `1.5px solid ${PALETTE.brandBorder}`,
              borderRadius: 16,
              overflow: "hidden",
            },
            children: [
              windowDots(
                "codemap diagnostics --json  (PostToolUse + CI PR Gate)",
                pill("9.9 ms incremental", { fontSize: 12 })
              ),
              container({
                style: { display: "flex", flexDirection: "column", gap: 14, padding: 26, flex: 1, justifyContent: "space-between" },
                children: [
                  container({
                    style: {
                      display: "flex",
                      flexDirection: "column",
                      gap: 8,
                      backgroundColor: PALETTE.redTint,
                      border: `1.5px solid ${PALETTE.redBorder}`,
                      borderRadius: 12,
                      padding: 18,
                    },
                    children: [
                      text("BOUNDARY VIOLATION CAUGHT LIVE (PostToolUse · 9.9 ms)", {
                        color: PALETTE.red,
                        fontFamily: MONO,
                        fontSize: 13.5,
                        fontWeight: 700,
                      }),
                      text("rule: core-no-interfaces", { color: PALETTE.ink, fontFamily: MONO, fontSize: 14.5 }),
                      text("src/graph.rs:14 -> src/cli.rs  (denied interface import)", { color: PALETTE.ink, fontFamily: MONO, fontSize: 14.5 }),
                    ],
                  }),
                  container({
                    style: {
                      display: "flex",
                      flexDirection: "column",
                      gap: 8,
                      backgroundColor: PALETTE.greenTint,
                      border: `1.5px solid ${PALETTE.greenBorder}`,
                      borderRadius: 12,
                      padding: 18,
                    },
                    children: [
                      text("ZERO FALSE CYCLES ON TYPE-ONLY IMPORTS", {
                        color: PALETTE.green,
                        fontFamily: MONO,
                        fontSize: 13.5,
                        fontWeight: 700,
                      }),
                      text("Load-time import cycles: 0  (1,321 `import type` edges skipped on React)", {
                        color: PALETTE.ink,
                        fontFamily: MONO,
                        fontSize: 14,
                      }),
                      text("Python `if TYPE_CHECKING:` blocks also excluded from Tarjan SCC.", {
                        color: PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 13.5,
                      }),
                    ],
                  }),
                  text("CI one-liner: codemap diagnostics --json | jq -e '(.boundary_violations|length)==0'", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 13.5,
                    fontWeight: 600,
                  }),
                ],
              }),
            ],
          }),
        ],
      }),
      cardFooter("Agents self-fix architecture violations before your PR review even starts", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

function buildCard08TeamRoi() {
  // Derived linearly from measured Claude Code Opus 5.5 3-task React telemetry:
  // Per task avg: Default 58,235 tok ($0.186, 34.7s) -> codemap 32,992 tok ($0.099, 13.4s)
  // Savings per task: 25,243 tok, $0.087, 21.3s wall time, +45.7% recall
  const rows = [
    {
      tier: "Solo Senior Dev",
      vol: "20 research tasks/day · 22 workdays",
      tokSaved: "11.1M tok / mo",
      timeSaved: "2.6 hrs / mo",
      costSaved: "$38 / mo",
      recall: "54% -> 100%",
    },
    {
      tier: "10-Engineer Team",
      vol: "200 research tasks/day · 22 workdays",
      tokSaved: "111M tok / mo",
      timeSaved: "26.1 hrs / mo",
      costSaved: "$383 / mo",
      recall: "54% -> 100%",
    },
    {
      tier: "50-Engineer Org",
      vol: "1,000 research tasks/day · 22 workdays",
      tokSaved: "555M tok / mo",
      timeSaved: "130.4 hrs / mo",
      costSaved: "$1,914 / mo",
      recall: "54% -> 100%",
    },
  ];

  const colW = [350, 290, 240, 240, 232];
  const cell = (v, sub, width, { color = PALETTE.ink, bg = "transparent", bold = false, borderRight = true } = {}) =>
    container({
      style: {
        display: "flex",
        flexDirection: "column",
        justifyContent: "center",
        gap: 4,
        width,
        backgroundColor: bg,
        paddingLeft: 20,
        paddingRight: 16,
        paddingTop: 22,
        paddingBottom: 22,
        borderRight: borderRight ? `1px solid ${PALETTE.borderSoft}` : "none",
      },
      children: [
        text(v, {
          color,
          fontFamily: bold ? DISPLAY : MONO,
          fontSize: bold ? 22 : 20,
          fontWeight: 700,
        }),
        sub ? text(sub, { color: PALETTE.dim, fontFamily: MONO, fontSize: 12 }) : null,
      ].filter(Boolean),
    });

  return container({
    style: {
      width: 1600,
      height: 900,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 64,
      paddingRight: 64,
      paddingTop: 52,
      paddingBottom: 42,
    },
    children: [
      cardHeader(
        "MEASURED CLAUDE CODE OPUS 5.5 SAVINGS SCALED TO TEAMS",
        "What blind Glob/Grep costs an engineering team",
        "-43.3% tok · -47% API cost"
      ),
      container({
        style: {
          display: "flex",
          flexDirection: "column",
          backgroundColor: PALETTE.card,
          border: `1.5px solid ${PALETTE.border}`,
          borderRadius: 18,
          overflow: "hidden",
          marginTop: 22,
          marginBottom: 14,
        },
        children: [
          container({
            style: { display: "flex", backgroundColor: PALETTE.terminal, borderBottom: `1.5px solid ${PALETTE.border}` },
            children: [
              cell("TEAM SCALE", null, colW[0], { color: PALETTE.dim, bold: true }),
              cell("TOKENS SAVED", null, colW[1], { color: PALETTE.brandBright, bg: PALETTE.brandTint, bold: true }),
              cell("DEV WAIT SAVED", null, colW[2], { color: PALETTE.green, bold: true }),
              cell("API COST SAVED", null, colW[3], { color: PALETTE.ink, bold: true }),
              cell("RECALL JUMP", null, colW[4], { color: PALETTE.brandBright, bold: true, borderRight: false }),
            ],
          }),
          ...rows.map((r, i) =>
            container({
              style: { display: "flex", borderBottom: i < rows.length - 1 ? `1px solid ${PALETTE.borderSoft}` : "none" },
              children: [
                cell(r.tier, r.vol, colW[0], { color: PALETTE.ink, bold: true }),
                cell(r.tokSaved, "43.3% Claude · 65.4% Hermes", colW[1], { color: PALETTE.brandBright, bg: "rgba(242, 106, 27, 0.06)" }),
                cell(r.timeSaved, "2.6× faster per research loop", colW[2], { color: PALETTE.green }),
                cell(r.costSaved, "$0.56 -> $0.30 per 3-task loop", colW[3], { color: PALETTE.ink }),
                cell(r.recall, "0 missed barrel tests", colW[4], { color: PALETTE.brandBright, borderRight: false }),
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
          backgroundColor: PALETTE.terminal,
          border: `1px solid ${PALETTE.border}`,
          borderRadius: 12,
          paddingLeft: 22,
          paddingRight: 22,
          paddingTop: 14,
          paddingBottom: 14,
          marginBottom: 10,
        },
        children: [
          text("Cost of ast-codemap: $0 (MIT Open Source) · 0 cloud bytes · 0 seats · 0 vendor lock-in", {
            color: PALETTE.green,
            fontFamily: MONO,
            fontSize: 15,
            fontWeight: 600,
          }),
          text("Based on facebook/react telemetry", { color: PALETTE.dim, fontFamily: MONO, fontSize: 13 }),
        ],
      }),
      cardFooter("Interactive ROI calculator: marketing/assets/interactive/codemap-interactive-demo.html", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* 4:5 Portrait Carousel Slides (1080×1350) for LinkedIn & Reddit             */
/* -------------------------------------------------------------------------- */

function portraitShell(slideNum, totalSlides, kicker, headline, subline, bodyNodes, footerLeft) {
  return container({
    style: {
      width: 1080,
      height: 1350,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 64,
      paddingRight: 64,
      paddingTop: 58,
      paddingBottom: 52,
    },
    children: [
      container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 12 },
            children: [
              image({ src: ICONS.logo, width: 34, height: 34 }),
              text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 24, fontWeight: 700, letterSpacing: "-0.03em" }),
              pill(VERSION, { color: PALETTE.muted, bg: PALETTE.card, border: PALETTE.border, fontSize: 12 }),
            ],
          }),
          pill(`SLIDE 0${slideNum} / 0${totalSlides}`, { fontSize: 13 }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 16, marginTop: 28 },
        children: [
          text(kicker, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 14, fontWeight: 600, letterSpacing: "0.08em" }),
          text(headline, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 52, fontWeight: 700, letterSpacing: "-0.04em", lineHeight: 1.06 }),
          text(subline, { color: PALETTE.muted, fontFamily: DISPLAY, fontSize: 22, fontWeight: 400, lineHeight: 1.4 }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 20, flex: 1, justifyContent: "center" },
        children: bodyNodes,
      }),
      cardFooter(footerLeft, "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

function buildLinkedInSlide01() {
  const statBlock = (big, title, desc, color) =>
    container({
      style: {
        display: "flex",
        alignItems: "center",
        gap: 24,
        backgroundColor: PALETTE.card,
        border: `1.5px solid ${PALETTE.border}`,
        borderRadius: 16,
        padding: 26,
      },
      children: [
        container({
          style: {
            width: 170,
            display: "flex",
            justifyContent: "center",
            alignItems: "center",
            backgroundColor: PALETTE.cardInset,
            borderRadius: 12,
            paddingTop: 18,
            paddingBottom: 18,
          },
          children: [text(big, { color, fontFamily: DISPLAY, fontSize: 40, fontWeight: 700, letterSpacing: "-0.03em" })],
        }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 6, flex: 1 },
          children: [
            text(title, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 22, fontWeight: 700 }),
            text(desc, { color: PALETTE.muted, fontFamily: MONO, fontSize: 14, lineHeight: 1.4 }),
          ],
        }),
      ],
    });

  return portraitShell(
    1,
    4,
    "THE HIDDEN TAX ON AI CODING AGENTS",
    "Your coding agent isn't dumb. Grep is lying to it.",
    "We tested default Glob/Grep search on facebook/react (4,584 source files). Real codebases hide dependencies behind barrels, workspace aliases, and git history.",
    [
      statBlock("92%", "Of blast radius missed by Grep", 'Grep "Pipeline" found 12 / 148 real dependents (+ 27 false alarms in docs & comments).', PALETTE.amber),
      statBlock("0 / 21", "Covering tests found by Glob", 'Glob "*pipeline*test*" matched 2 error fixtures and zero real compiler test suites.', PALETTE.red),
      statBlock("100%", "Found by ast-codemap in 4.1 ms", "148 / 148 dependents + 21 / 21 test suites in a 455-token pre-edit hook (43.7× smaller).", PALETTE.brandBright),
    ],
    "Swipe for 4-agent headless benchmark results ->"
  );
}

function buildLinkedInSlide02() {
  const rows = [
    { icon: ICONS.hermes, name: "Nous Hermes (glm-5.3)", stat: "-65.4% tokens · 2.4× faster", detail: "396.8k -> 137.3k total tokens · 860s -> 358s", pct: 34.6 },
    { icon: ICONS.claude, name: "Claude Code (Opus 5.5)", stat: "-43.3% tokens · -47% cost", detail: "27 -> 7 turns · $0.56 -> $0.30 · 54% -> 100% recall", pct: 56.7 },
    { icon: ICONS.codex, name: "OpenAI Codex (codex exec)", stat: "-43.2% tokens · 2.7× faster", detail: "Blast Radius: -57.3% tokens (161.3k -> 68.9k) · 3.1× faster", pct: 56.8 },
    { icon: ICONS.antigravity, name: "Google Antigravity", stat: "-42.5% tokens · 0 spills", detail: "Blast Radius: -71.6% (4.0× faster) · 60% -> 100% recall", pct: 57.5 },
  ];

  return portraitShell(
    2,
    4,
    "HEADLESS A/B BENCHMARKS · FACEBOOK/REACT",
    "42.5%–65.4% fewer tokens across 4 agent harnesses",
    "Identical prompts, pinned React commit (edae846a9a), native API telemetry, reproducible with one command.",
    [
      container({
        style: { display: "flex", flexDirection: "column", gap: 18, backgroundColor: PALETTE.card, border: `1.5px solid ${PALETTE.border}`, borderRadius: 18, padding: 28 },
        children: rows.map((r) =>
          container({
            style: { display: "flex", flexDirection: "column", gap: 9 },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  container({
                    style: { display: "flex", alignItems: "center", gap: 10 },
                    children: [
                      image({ src: r.icon, width: 24, height: 24 }),
                      text(r.name, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 20, fontWeight: 700 }),
                    ],
                  }),
                  pill(r.stat, { fontSize: 13 }),
                ],
              }),
              bar(100, PALETTE.barDef, 8),
              bar(r.pct, PALETTE.brand, 8),
              text(r.detail, { color: PALETTE.muted, fontFamily: MONO, fontSize: 13 }),
            ],
          })
        ),
      }),
    ],
    "Swipe for automatic pre/post-edit guardrails ->"
  );
}

function buildLinkedInSlide03() {
  const hookCard = (stage, timing, title, body, color) =>
    container({
      style: {
        display: "flex",
        flexDirection: "column",
        gap: 10,
        backgroundColor: PALETTE.card,
        border: `1.5px solid ${color === PALETTE.brand ? PALETTE.brandBorder : PALETTE.border}`,
        borderRadius: 16,
        padding: 26,
      },
      children: [
        container({
          style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
          children: [
            text(stage, { color, fontFamily: MONO, fontSize: 15, fontWeight: 700 }),
            pill(timing, { color: PALETTE.ink, bg: PALETTE.cardInset, border: PALETTE.border, fontSize: 13 }),
          ],
        }),
        text(title, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 24, fontWeight: 700 }),
        text(body, { color: PALETTE.muted, fontFamily: MONO, fontSize: 14, lineHeight: 1.45 }),
      ],
    });

  return portraitShell(
    3,
    4,
    "PUSH + PULL ARCHITECTURE",
    "Automatic guardrails around every edit",
    "Pure MCP servers wait for the model to remember to call a tool. ast-codemap combines 7 read-only MCP tools with zero-friction lifecycle hooks.",
    [
      hookCard("01 · SessionStart", "175.6 ms · 2.4 KB", "Briefs the agent before turn 1", "Injects PageRank architectural hubs, workspace scripts, and CODEOWNERS automatically.", PALETTE.ink),
      hookCard("02 · PreToolUse", "4.1 ms · 455 tokens", "Surfaces blast radius before editing", "Lists direct + transitive dependents, covering test suites, reviewers, and coupled .sql / config files.", PALETTE.brand),
      hookCard("03 · PostToolUse", "9.9 ms · 0 false cycles", "Catches cycles & layer violations live", "Enforces .codemap.toml [[boundaries]] and load-time cycles (ignoring 1,321 import type edges) so agents self-fix.", PALETTE.green),
    ],
    "Swipe for zero-cloud enterprise rollout ->"
  );
}

function buildLinkedInSlide04() {
  const pillRow = (label, value) =>
    container({
      style: {
        display: "flex",
        justifyContent: "space-between",
        alignItems: "center",
        backgroundColor: PALETTE.card,
        border: `1.5px solid ${PALETTE.border}`,
        borderRadius: 14,
        paddingLeft: 24,
        paddingRight: 24,
        paddingTop: 18,
        paddingBottom: 18,
      },
      children: [
        text(label, { color: PALETTE.muted, fontFamily: DISPLAY, fontSize: 20, fontWeight: 600 }),
        text(value, { color: PALETTE.ink, fontFamily: MONO, fontSize: 16, fontWeight: 600 }),
      ],
    });

  return portraitShell(
    4,
    4,
    "BUILT FOR REAL ENGINEERING TEAMS",
    "100% local. Zero cloud bytes. One Rust binary.",
    "No SaaS indexing, no source code leaving developer laptops, and no background daemon. MIT licensed.",
    [
      pillRow("Languages", "TS · JS · Rust · Python · Go · SQL"),
      pillRow("Storage", "Local .codemap/index-v3.sqlite3"),
      pillRow("Security", "#![forbid(unsafe_code)] · SHA-256 releases"),
      pillRow("CI Enforcement", "codemap diagnostics --json on PRs"),
      container({
        style: {
          display: "flex",
          flexDirection: "column",
          gap: 10,
          backgroundColor: PALETTE.terminal,
          border: `1.5px solid ${PALETTE.brandBorder}`,
          borderRadius: 16,
          padding: 24,
          marginTop: 6,
        },
        children: [
          text("GET STARTED IN 30 SECONDS", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 13, fontWeight: 600 }),
          text("> brew install jmclaughlin724/tap/ast-codemap   # or cargo install ast-codemap", { color: PALETTE.ink, fontFamily: MONO, fontSize: 16, fontWeight: 600 }),
          text("> codemap init --local && codemap map", { color: PALETTE.green, fontFamily: MONO, fontSize: 16, fontWeight: 600 }),
        ],
      }),
    ],
    "Docs & full benchmarks: jmclaughlin724.github.io/ast-codemap"
  );
}

/* -------------------------------------------------------------------------- */
/* Shared CTA End-Card Builders                                               */
/* -------------------------------------------------------------------------- */

function buildLandscapeCta(headline, metricsLine, commandLine = "$ brew install jmclaughlin724/tap/ast-codemap   # or cargo install ast-codemap") {
  return container({
    style: {
      width: 1920,
      height: 1080,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "center",
      alignItems: "center",
      gap: 32,
      padding: 80,
    },
    children: [
      container({
        style: { display: "flex", alignItems: "center", gap: 18 },
        children: [
          image({ src: ICONS.logo, width: 64, height: 64 }),
          text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 58, fontWeight: 700, letterSpacing: "-0.04em" }),
          pill(`${VERSION} · MIT`, { fontSize: 18 }),
        ],
      }),
      text(headline, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 46, fontWeight: 700, letterSpacing: "-0.03em" }),
      text(metricsLine, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 22, fontWeight: 600 }),
      container({
        style: {
          display: "flex",
          backgroundColor: PALETTE.terminal,
          border: `1.5px solid ${PALETTE.brandBorder}`,
          borderRadius: 16,
          paddingLeft: 32,
          paddingRight: 32,
          paddingTop: 20,
          paddingBottom: 20,
          marginTop: 8,
        },
        children: [text(commandLine, { color: PALETTE.ink, fontFamily: MONO, fontSize: 24, fontWeight: 600 })],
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
      gap: 28,
      padding: 72,
    },
    children: [
      container({
        style: { display: "flex", alignItems: "center", gap: 16 },
        children: [
          image({ src: ICONS.logo, width: 56, height: 56 }),
          text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 52, fontWeight: 700 }),
          pill(`${VERSION} · MIT`, { fontSize: 15 }),
        ],
      }),
      text(headline, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 44, fontWeight: 700, letterSpacing: "-0.03em" }),
      text(subline, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 20, fontWeight: 600 }),
      container({
        style: {
          display: "flex",
          flexDirection: "column",
          gap: 10,
          backgroundColor: PALETTE.terminal,
          border: `1.5px solid ${PALETTE.brandBorder}`,
          borderRadius: 16,
          padding: 26,
          width: "100%",
        },
        children: [
          text(cmd1, { color: PALETTE.ink, fontFamily: MONO, fontSize: 18, fontWeight: 600 }),
          text(cmd2, { color: PALETTE.green, fontFamily: MONO, fontSize: 18, fontWeight: 600 }),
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
      "100% accurate repo context in 1 local Rust binary.",
      "43% -> 100% recall · 2.1× faster · -43.8% tokens · 0 cloud bytes"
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
    { at: 1.0, cmd: '> Grep "Pipeline" compiler/', out: "39 matches (26 docs/comments/noise)" },
    { at: 5.0, cmd: '> Glob "*pipeline*test*"', out: "2 error fixtures · 0 real test suites" },
    { at: 9.5, cmd: "> Read Entrypoint/index.ts", out: "Re-exports compile() via barrel..." },
    { at: 14.0, cmd: '> Grep "Entrypoint" compiler/', out: "48 text hits · scanning workspace imports" },
    { at: 19.0, cmd: '> Grep "babel-plugin-react-compiler"', out: "Cross-package consumers (partial)" },
    { at: 24.0, cmd: "> Read BabelPlugin.ts + Program.ts", out: "Tracing depth-2 callers manually..." },
    { at: 29.0, cmd: '> Grep "compileProgram" __tests__/', out: "Found 13/19 suites (missing indirect)" },
    { at: 33.5, cmd: "> Hit 6-round tool limit (9 calls)", out: "Stopping with partial estimate..." },
  ].filter((s) => leftTime >= s.at);

  const rightSteps = [
    { at: 0.8, cmd: "[SessionStart hook · 175.6 ms]", out: "Indexed facebook/react (4,584 files · 8,380 edges)" },
    { at: 3.5, cmd: "> codemap.impact(Entrypoint/Pipeline.ts)", out: "38.1 ms · 148 dependents (depths 1–5) · 4 direct" },
    { at: 9.0, cmd: "> codemap.file_context(Pipeline.ts)", out: "4.1 ms · 21 covering test suites · CODEOWNERS" },
    { at: 14.0, cmd: "> Synthesizing verified answer (2 calls)", out: "0 false alarms · 0 missed barrel callers" },
  ].filter((s) => rightTime >= s.at);

  const pane = ({ title, badge, borderColor, timeSec, tok, cost, calls, done, doneBanner, steps, accent }) =>
    container({
      style: {
        display: "flex",
        flexDirection: "column",
        justifyContent: "space-between",
        flex: 1,
        backgroundColor: PALETTE.card,
        border: `2px solid ${borderColor}`,
        borderRadius: 20,
        padding: 28,
        gap: 18,
      },
      children: [
        container({
          style: { display: "flex", justifyContent: "space-between", alignItems: "center", paddingBottom: 14, borderBottom: `1px solid ${PALETTE.border}` },
          children: [
            text(title, { color: accent, fontFamily: MONO, fontSize: 16, fontWeight: 700, letterSpacing: "0.05em" }),
            badge,
          ],
        }),
        container({
          style: { display: "flex", gap: 14 },
          children: [
            { l: "ELAPSED", v: `${timeSec.toFixed(1)} s` },
            { l: "TOKENS", v: `${fmtTok(tok)}` },
            { l: "API COST", v: `$${cost}` },
            { l: "TOOL CALLS", v: `${calls}` },
          ].map((k) =>
            container({
              style: {
                flex: 1,
                display: "flex",
                flexDirection: "column",
                gap: 4,
                backgroundColor: PALETTE.terminal,
                border: `1px solid ${PALETTE.borderSoft}`,
                borderRadius: 12,
                paddingLeft: 14,
                paddingRight: 14,
                paddingTop: 10,
                paddingBottom: 10,
              },
              children: [
                text(k.l, { color: PALETTE.dim, fontFamily: MONO, fontSize: 11, fontWeight: 600 }),
                text(k.v, { color: PALETTE.ink, fontFamily: MONO, fontSize: 22, fontWeight: 700 }),
              ],
            })
          ),
        }),
        bar((tok / 85320) * 100, done && accent === PALETTE.brandBright ? PALETTE.green : accent === PALETTE.brandBright ? PALETTE.brand : PALETTE.amber, 10),
        container({
          style: { display: "flex", flexDirection: "column", gap: 10, flex: 1, backgroundColor: PALETTE.terminal, border: `1px solid ${PALETTE.borderSoft}`, borderRadius: 14, padding: 20 },
          children: steps.slice(-6).map((s) =>
            container({
              style: { display: "flex", flexDirection: "column", gap: 2 },
              children: [
                text(s.cmd, { color: PALETTE.ink, fontFamily: MONO, fontSize: 15, fontWeight: 600 }),
                text(`  ${s.out}`, { color: PALETTE.muted, fontFamily: MONO, fontSize: 13.5 }),
              ],
            })
          ),
        }),
        doneBanner,
      ],
    });

  const leftBanner = leftDone
    ? container({
        style: { display: "flex", flexDirection: "column", gap: 6, backgroundColor: PALETTE.redTint, border: `1.5px solid ${PALETTE.redBorder}`, borderRadius: 14, padding: 18 },
        children: [
          text("FINISHED IN 35.7s · 43% GROUND-TRUTH RECALL", { color: PALETTE.red, fontFamily: MONO, fontSize: 15, fontWeight: 700 }),
          text('"Within the 6-round limit, the transitive graph is too big to count exactly." (Missed 136/148)', { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 16 }),
        ],
      })
    : container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center", backgroundColor: PALETTE.cardInset, border: `1px solid ${PALETTE.border}`, borderRadius: 14, padding: 18 },
        children: [
          text("Still grepping indirect imports across workspace packages...", { color: PALETTE.amber, fontFamily: MONO, fontSize: 15 }),
          text("RUNNING", { color: PALETTE.amber, fontFamily: MONO, fontSize: 14, fontWeight: 700 }),
        ],
      });

  const rightBanner = rightDone
    ? container({
        style: { display: "flex", flexDirection: "column", gap: 6, backgroundColor: PALETTE.greenTint, border: `1.5px solid ${PALETTE.greenBorder}`, borderRadius: 14, padding: 18 },
        children: [
          text("DONE IN 16.9s (2.1× FASTER) · 100% RECALL · -43.8% TOKENS", { color: PALETTE.green, fontFamily: MONO, fontSize: 15, fontWeight: 700 }),
          text('"Editing Pipeline.ts reaches 148 files, 4 direct importers, and 21 covering test suites."', { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 16 }),
        ],
      })
    : container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center", backgroundColor: PALETTE.brandTint, border: `1px solid ${PALETTE.brandBorder}`, borderRadius: 14, padding: 18 },
        children: [
          text("Querying local SQLite v3 AST import graph...", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 15 }),
          text("RUNNING", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 14, fontWeight: 700 }),
        ],
      });

  return container({
    style: { width: 1920, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 56, paddingRight: 56, paddingTop: 42, paddingBottom: 38 },
    children: [
      container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
        children: [
          container({
            style: { display: "flex", flexDirection: "column", gap: 6 },
            children: [
              text("HEAD-TO-HEAD BENCHMARK · CLAUDE CODE (OPUS 5.5) ON FACEBOOK/REACT", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 14, fontWeight: 600, letterSpacing: "0.07em" }),
              text('Prompt: "Find the blast radius & covering tests for Entrypoint/Pipeline.ts"', { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 32, fontWeight: 700, letterSpacing: "-0.03em" }),
            ],
          }),
          container({
            style: { display: "flex", alignItems: "center", gap: 14 },
            children: [
              pill("2× PLAYBACK · REAL TELEMETRY", { color: PALETTE.muted, bg: PALETTE.card, border: PALETTE.border, fontSize: 14 }),
              container({
                style: { display: "flex", alignItems: "center", gap: 10 },
                children: [
                  image({ src: ICONS.logo, width: 34, height: 34 }),
                  text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 24, fontWeight: 700 }),
                ],
              }),
            ],
          }),
        ],
      }),
      container({
        style: { display: "flex", gap: 28, flex: 1, marginTop: 24, marginBottom: 20 },
        children: [
          pane({
            title: "WITHOUT AST-CODEMAP · GLOB / GREP / READ",
            badge: pill(leftDone ? "43% RECALL" : "GREPPING...", {
              color: leftDone ? PALETTE.red : PALETTE.amber,
              bg: leftDone ? PALETTE.redTint : PALETTE.amberTint,
              border: leftDone ? PALETTE.redBorder : PALETTE.amberBorder,
              fontSize: 13,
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
            title: "WITH AST-CODEMAP · LOCAL RUST AST + SQLITE v3",
            badge: pill(rightDone ? "100% RECALL" : "INDEX READY", {
              color: rightDone ? PALETTE.green : PALETTE.brandBright,
              bg: rightDone ? PALETTE.greenTint : PALETTE.brandTint,
              border: rightDone ? PALETTE.greenBorder : PALETTE.brandBorder,
              fontSize: 13,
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
      cardFooter("Pinned facebook/react edae846a9a (4,584 files) · scripts/bench-headless-agents.mjs", "jmclaughlin724.github.io/ast-codemap/benchmarks"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 2: Fluid Lifecycle Guardrails (1080×1080 Square, ~18s, ~46 frames)   */
/* -------------------------------------------------------------------------- */

function renderGuardrailFluidFrame(t) {
  // Timeline 0..18.0s:
  // 0.0..3.6s: Stage 1 SessionStart progressive lines + timer counter 0->175.6ms
  // 3.6..8.0s: Stage 2 PreToolUse fires + progressive lines + 0->4.1ms / 455 tok
  // 8.0..11.8s: Stage 3 PostToolUse catches red BOUNDARY VIOLATION (0->9.9ms)
  // 11.8..14.8s: Stage 3 animated diff auto-fixes -> green FIXED · 0 VIOLATIONS
  // 14.8..18.0s: CTA end-card
  if (t >= 14.8) {
    return buildSquareCta(
      "Automatic guardrails on every edit.",
      "SessionStart · PreToolUse (4.1 ms) · PostToolUse (9.9 ms)",
      "$ claude plugin marketplace add jmclaughlin724/ast-codemap",
      "$ claude plugin install --scope user ast-codemap@ast-codemap"
    );
  }

  const s1Lines = [
    { at: 0.3, text: "[codemap] Indexed 4,584 AST files (8,380 edges · SQLite v3)", color: PALETTE.ink },
    { at: 1.1, text: "Top PageRank hubs: HIR.ts · CompilerError.ts · Environment.ts", color: PALETTE.brandBright },
    { at: 1.9, text: "Commands: yarn test · cargo test · CODEOWNERS loaded (3.0 ms)", color: PALETTE.muted },
  ].filter((l) => t >= l.at);

  const s2Lines = [
    { at: 3.9, text: "Agent requests Edit(Entrypoint/Pipeline.ts) ...", color: PALETTE.muted },
    { at: 4.7, text: "-> Blast radius: 148 dependents (4 direct, 144 via index.ts)", color: PALETTE.brandBright },
    { at: 5.5, text: "-> Covering tests: 21 suites (DisjointSet-test.ts, Logger-test.ts...)", color: PALETTE.green },
    { at: 6.3, text: "-> Owners: @react-compiler · Co-changes: 003_compiler_cache.sql (83%)", color: PALETTE.amber },
  ].filter((l) => t >= l.at);

  const isFixing = t >= 11.8;
  const s3Lines = isFixing
    ? [
        { at: 11.8, text: "- use crate::cli::Args;        // denied by [core-no-interfaces]", color: PALETTE.red },
        { at: 12.4, text: "+ use crate::repo::Config;     // clean core dependency", color: PALETTE.green },
        { at: 13.0, text: "[PostToolUse · 9.9 ms] 0 boundary violations · 0 load-time cycles", color: PALETTE.green },
        { at: 13.6, text: "(Ignored 1,321 `import type` edges · ready to run 21 tests)", color: PALETTE.muted },
      ].filter((l) => t >= l.at)
    : [
        { at: 8.3, text: "Agent writes src/graph.rs -> PostToolUse incremental check...", color: PALETTE.muted },
        { at: 9.1, text: "BOUNDARY VIOLATION [core-no-interfaces]: src/graph.rs -> src/cli.rs", color: PALETTE.red },
        { at: 9.9, text: "0 load-time import cycles (1,321 `import type` statements ignored)", color: PALETTE.ink },
        { at: 10.7, text: "-> Injecting fix note into current agent turn (auto-remediating...)", color: PALETTE.amber },
      ].filter((l) => t >= l.at);

  const s1Ms = (175.6 * easeOut(t / 2.2)).toFixed(1);
  const s2Ms = (4.1 * easeOut((t - 3.6) / 1.8)).toFixed(1);
  const s2Tok = Math.round(455 * easeOut((t - 3.6) / 2.2));
  const s3Ms = (9.9 * easeOut((t - 8.0) / 1.5)).toFixed(1);

  const stageCards = [
    {
      visible: true,
      active: t < 3.6,
      title: "01 · SessionStart",
      titleColor: PALETTE.ink,
      badge: `${s1Ms} ms`,
      badgeTone: "brand",
      lines: s1Lines,
      border: t < 3.6 ? PALETTE.brandBorder : PALETTE.border,
    },
    {
      visible: t >= 3.6,
      active: t >= 3.6 && t < 8.0,
      title: "02 · PreToolUse (before editing Pipeline.ts)",
      titleColor: PALETTE.brandBright,
      badge: t >= 3.6 ? `${s2Ms} ms · ${s2Tok} tok` : "WAITING",
      badgeTone: t >= 3.6 ? "brand" : "dim",
      lines: s2Lines,
      border: t >= 3.6 && t < 8.0 ? PALETTE.brandBorder : PALETTE.border,
    },
    {
      visible: t >= 8.0,
      active: t >= 8.0,
      title: isFixing ? "03 · PostToolUse (auto-fixed in same turn)" : "03 · PostToolUse (after file write)",
      titleColor: isFixing ? PALETTE.green : PALETTE.red,
      badge: t < 8.0 ? "WAITING" : isFixing ? "FIXED · 0 ERRORS" : `${s3Ms} ms · VIOLATION`,
      badgeTone: t < 8.0 ? "dim" : isFixing ? "green" : "red",
      lines: s3Lines,
      border: t < 8.0 ? PALETTE.borderSoft : isFixing ? PALETTE.greenBorder : PALETTE.redBorder,
    },
  ];

  const toneMap = {
    brand: { color: PALETTE.brandBright, bg: PALETTE.brandTint, border: PALETTE.brandBorder },
    green: { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder },
    red: { color: PALETTE.red, bg: PALETTE.redTint, border: PALETTE.redBorder },
    dim: { color: PALETTE.dim, bg: PALETTE.cardInset, border: PALETTE.border },
  };

  return container({
    style: { width: 1080, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", padding: 50 },
    children: [
      container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
        children: [
          container({
            style: { display: "flex", flexDirection: "column", gap: 6 },
            children: [
              text("INVISIBLE LIFECYCLE GUARDRAILS · ZERO MANUAL TOOL CALLS", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 13, fontWeight: 600, letterSpacing: "0.07em" }),
              text("What happens automatically on every edit", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 36, fontWeight: 700, letterSpacing: "-0.03em" }),
            ],
          }),
          container({
            style: { display: "flex", alignItems: "center", gap: 10 },
            children: [
              pill(`${t.toFixed(1)} s`, { color: PALETTE.muted, bg: PALETTE.card, border: PALETTE.border, fontSize: 13 }),
              image({ src: ICONS.logo, width: 36, height: 36 }),
            ],
          }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 18, flex: 1, justifyContent: "center" },
        children: stageCards.map((st) =>
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              gap: 12,
              backgroundColor: st.visible ? PALETTE.card : PALETTE.terminal,
              border: `2px solid ${st.border}`,
              borderRadius: 16,
              padding: 22,
              opacity: st.visible ? 1 : 0.38,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text(st.title, { color: st.visible ? st.titleColor : PALETTE.dim, fontFamily: MONO, fontSize: 15.5, fontWeight: 700 }),
                  pill(st.badge, { ...toneMap[st.badgeTone], fontSize: 12.5 }),
                ],
              }),
              st.visible
                ? container({
                    style: { display: "flex", flexDirection: "column", gap: 6, backgroundColor: PALETTE.terminal, borderRadius: 10, padding: 15, minHeight: 112 },
                    children: st.lines.map((l) => text(l.text, { color: l.color, fontFamily: MONO, fontSize: 13.5 })),
                  })
                : text("Triggers automatically on next agent lifecycle event...", { color: PALETTE.dim, fontFamily: MONO, fontSize: 13.5 }),
            ],
          })
        ),
      }),
      cardFooter("100% local Rust + SQLite v3 · 0 cloud bytes", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 3: Zero-Touch 15s Agent Self-Install (1920×1080, ~15.5s)             */
/* -------------------------------------------------------------------------- */

function renderZeroTouchFrame(t) {
  if (t >= 12.5) {
    return buildLandscapeCta(
      "From zero to a mapped 4,584-file monorepo in 868 ms.",
      "Prebuilt SHA-256 binaries · No Rust toolchain required · 100% local",
      "$ curl -fsSL https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.sh | sh"
    );
  }

  const installCmd = "$ curl -fsSL .../jmclaughlin724/ast-codemap/master/scripts/install.sh | sh";
  const typedLen = Math.min(installCmd.length, Math.round(installCmd.length * clamp(t / 1.8, 0, 1)));
  const idxProg = easeOut((t - 3.6) / 3.2);
  const filesDone = Math.round(4584 * idxProg);
  const edgesDone = Math.round(8380 * idxProg);
  const msDone = Math.round(868 * idxProg);

  const hubs = [
    { at: 8.2, rank: "#1", file: "HIR/HIR.ts", deps: "112 callers", sig: "export type HIRFunction, BasicBlock, Instruction..." },
    { at: 8.8, rank: "#2", file: "CompilerError.ts", deps: "94 callers", sig: "export class CompilerError · invariant() · bailout()" },
    { at: 9.4, rank: "#3", file: "Utils/Result.ts", deps: "71 callers", sig: "export type Result<T, E> · Ok() · Err()" },
    { at: 10.0, rank: "#4", file: "HIR/SourceLocation.ts", deps: "68 callers", sig: "export type SourceLocation · GeneratedSource" },
    { at: 10.6, rank: "#5", file: "HIR/Environment.ts", deps: "63 callers", sig: "export class Environment · EnvironmentConfig" },
  ].filter((h) => t >= h.at);

  return container({
    style: { width: 1920, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 64, paddingRight: 64, paddingTop: 48, paddingBottom: 40 },
    children: [
      cardHeader(
        "ZERO-TOUCH SETUP · NO DAEMON · NO RUST TOOLCHAIN NEEDED",
        "Install & map 4,584 files in under 1 second",
        t < 3.6 ? "STEP 1/3 · INSTALL" : t < 7.8 ? "STEP 2/3 · PARALLEL AST INDEX" : "STEP 3/3 · PAGERANK MAP"
      ),
      container({
        style: { display: "flex", flexDirection: "column", backgroundColor: PALETTE.terminal, border: `1.5px solid ${PALETTE.brandBorder}`, borderRadius: 18, overflow: "hidden", flex: 1, marginTop: 22, marginBottom: 18 },
        children: [
          windowDots(
            "~/src/facebook/react  (macOS arm64 · 4,584 AST files)",
            pill(t >= 7.2 ? "INDEX READY · 868 ms" : "LIVE TERMINAL", {
              color: t >= 7.2 ? PALETTE.green : PALETTE.brandBright,
              bg: t >= 7.2 ? PALETTE.greenTint : PALETTE.brandTint,
              border: t >= 7.2 ? PALETTE.greenBorder : PALETTE.brandBorder,
              fontSize: 13,
            })
          ),
          container({
            style: { display: "flex", flexDirection: "column", gap: 18, padding: 34, flex: 1 },
            children: [
              // Step 1: Install
              container({
                style: { display: "flex", flexDirection: "column", gap: 6 },
                children: [
                  text(installCmd.slice(0, typedLen) + (t < 1.9 ? "_" : ""), { color: PALETTE.ink, fontFamily: MONO, fontSize: 19, fontWeight: 600 }),
                  t >= 2.1
                    ? text(`[ok] Verified SHA-256 -> Installed codemap ${cargoPkg.version} (~/.local/bin/codemap)`, { color: PALETTE.green, fontFamily: MONO, fontSize: 16 })
                    : null,
                ].filter(Boolean),
              }),

              // Step 2: Init & Index progress
              t >= 3.4
                ? container({
                    style: { display: "flex", flexDirection: "column", gap: 12, backgroundColor: PALETTE.card, border: `1px solid ${PALETTE.border}`, borderRadius: 14, padding: 22 },
                    children: [
                      container({
                        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                        children: [
                          text("$ codemap init --local && codemap index --full", { color: PALETTE.ink, fontFamily: MONO, fontSize: 18, fontWeight: 600 }),
                          text(`${fmtComma(filesDone)} / 4,584 files · ${fmtComma(edgesDone)} edges · ${msDone} ms`, {
                            color: idxProg >= 0.99 ? PALETTE.green : PALETTE.brandBright,
                            fontFamily: MONO,
                            fontSize: 16,
                            fontWeight: 700,
                          }),
                        ],
                      }),
                      bar(idxProg * 100, idxProg >= 0.99 ? PALETTE.green : PALETTE.brand, 14),
                      t >= 6.9
                        ? text("[ok] Built .codemap/index-v3.sqlite3 (12.0 MiB · ~5,280 files/s · warm stat sync: 36.4 ms)", {
                            color: PALETTE.muted,
                            fontFamily: MONO,
                            fontSize: 15,
                          })
                        : null,
                    ].filter(Boolean),
                  })
                : null,

              // Step 3: PageRank Hub Output
              t >= 7.8
                ? container({
                    style: { display: "flex", flexDirection: "column", gap: 10, backgroundColor: PALETTE.card, border: `1.5px solid ${PALETTE.brandBorder}`, borderRadius: 14, padding: 22, flex: 1 },
                    children: [
                      container({
                        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                        children: [
                          text("$ codemap map --focus babel-plugin-react-compiler/src --limit 5", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 17, fontWeight: 700 }),
                          pill("7.6 ms PageRank · 2,436 tok (155× smaller)", { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder, fontSize: 13 }),
                        ],
                      }),
                      ...hubs.map((h) =>
                        container({
                          style: { display: "flex", alignItems: "center", gap: 16, paddingTop: 4 },
                          children: [
                            text(h.rank, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 15, fontWeight: 700, width: 32 }),
                            text(h.file, { color: PALETTE.ink, fontFamily: MONO, fontSize: 15.5, fontWeight: 700, width: 260 }),
                            text(h.deps, { color: PALETTE.green, fontFamily: MONO, fontSize: 14, width: 130 }),
                            text(h.sig, { color: PALETTE.muted, fontFamily: MONO, fontSize: 14 }),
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
      cardFooter("Zero repo footprint with --local · Or commit .codemap.toml for team CI gates", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 4: 4-Agent Battle Royale 2×2 Race (1920×1080, ~18.5s)                */
/* -------------------------------------------------------------------------- */

function renderBattleRoyaleFrame(t) {
  // Normalized race over t = 0..13.0s (finish times proportional to real codemap speedup),
  // hold 13.0..15.5s, CTA 15.5..18.5s
  if (t >= 15.5) {
    return buildLandscapeCta(
      "Every coding agent saves 42.5%–65.4% tokens with ast-codemap.",
      "Hermes -65.4% · Claude -43.3% (-47% cost) · Codex -43.2% · Antigravity -42.5%"
    );
  }

  const agents = [
    {
      name: "Nous Hermes Agent",
      model: "v0.22.4 · glm-5.3",
      icon: ICONS.hermes,
      defTok: 396788,
      cmTok: 137345,
      redPct: 65.4,
      speed: "2.4× faster",
      cmFinishAt: 4.5,
      defFinishAt: 11.2,
      extra: "Symbol Lookup 4.7× faster (-78.8%)",
    },
    {
      name: "Claude Code",
      model: "2.1.339 · claude-opus-5-5",
      icon: ICONS.claude,
      defTok: 174705,
      cmTok: 98975,
      redPct: 43.3,
      speed: "2.6× faster",
      cmFinishAt: 4.2,
      defFinishAt: 11.0,
      extra: "27 -> 7 turns · $0.56 -> $0.30 (-47%) · 100% recall",
    },
    {
      name: "OpenAI Codex",
      model: "0.172.0 · codex exec",
      icon: ICONS.codex,
      defTok: 324163,
      cmTok: 184139,
      redPct: 43.2,
      speed: "2.7× faster",
      cmFinishAt: 4.1,
      defFinishAt: 11.1,
      extra: "Blast Radius: 161.3k -> 68.9k (-57.3%, 3.1×)",
    },
    {
      name: "Google Antigravity",
      model: "1.5.25 · gemini-4-neon-high",
      icon: ICONS.antigravity,
      defTok: 888384,
      cmTok: 510378,
      redPct: 42.5,
      speed: "1.8× faster",
      cmFinishAt: 6.1,
      defFinishAt: 11.4,
      extra: "Blast Radius -71.6% (4.0×) · 3 -> 0 spills · 100% recall",
    },
  ];

  const quad = (a) => {
    const defP = easeOut(t / a.defFinishAt);
    const cmP = easeOut(t / a.cmFinishAt);
    const cmDone = t >= a.cmFinishAt;
    const defDone = t >= a.defFinishAt;
    const curDef = Math.round(a.defTok * defP);
    const curCm = Math.round(a.cmTok * cmP);
    const cmBarPct = (curCm / a.defTok) * 100;
    const defBarPct = (curDef / a.defTok) * 100;

    return container({
      style: {
        width: 884,
        display: "flex",
        flexDirection: "column",
        justifyContent: "space-between",
        gap: 16,
        backgroundColor: PALETTE.card,
        border: `2px solid ${cmDone ? PALETTE.brandBorder : PALETTE.border}`,
        borderRadius: 18,
        padding: 28,
      },
      children: [
        container({
          style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
          children: [
            container({
              style: { display: "flex", alignItems: "center", gap: 14 },
              children: [
                image({ src: a.icon, width: 32, height: 32 }),
                container({
                  style: { display: "flex", flexDirection: "column", gap: 2 },
                  children: [
                    text(a.name, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 25, fontWeight: 700 }),
                    text(a.model, { color: PALETTE.dim, fontFamily: MONO, fontSize: 13 }),
                  ],
                }),
              ],
            }),
            cmDone
              ? container({
                  style: { display: "flex", gap: 8 },
                  children: [
                    pill(`-${a.redPct}% tok`, { fontSize: 14 }),
                    pill(a.speed, { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder, fontSize: 14 }),
                  ],
                })
              : pill("RACING...", { color: PALETTE.amber, bg: PALETTE.amberTint, border: PALETTE.amberBorder, fontSize: 13 }),
          ],
        }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 12 },
          children: [
            container({
              style: { display: "flex", flexDirection: "column", gap: 6 },
              children: [
                container({
                  style: { display: "flex", justifyContent: "space-between" },
                  children: [
                    text(defDone ? "WITHOUT AST-CODEMAP (FINISHED)" : "WITHOUT AST-CODEMAP (GREPPING...)", {
                      color: defDone ? PALETTE.muted : PALETTE.amber,
                      fontFamily: MONO,
                      fontSize: 13,
                      fontWeight: 600,
                    }),
                    text(`${fmtTok(curDef)} tok`, { color: PALETTE.muted, fontFamily: MONO, fontSize: 15, fontWeight: 700 }),
                  ],
                }),
                bar(defBarPct, defDone ? PALETTE.barDef : PALETTE.amber, 13),
              ],
            }),
            container({
              style: { display: "flex", flexDirection: "column", gap: 6 },
              children: [
                container({
                  style: { display: "flex", justifyContent: "space-between" },
                  children: [
                    text(cmDone ? "WITH AST-CODEMAP (DONE · EXACT GRAPH)" : "WITH AST-CODEMAP (QUERYING AST...)", {
                      color: cmDone ? PALETTE.green : PALETTE.brandBright,
                      fontFamily: MONO,
                      fontSize: 13,
                      fontWeight: 700,
                    }),
                    text(`${fmtTok(curCm)} tok`, { color: PALETTE.ink, fontFamily: MONO, fontSize: 15, fontWeight: 700 }),
                  ],
                }),
                bar(cmBarPct, cmDone ? PALETTE.green : PALETTE.brand, 13),
              ],
            }),
          ],
        }),
        container({
          style: { display: "flex", backgroundColor: PALETTE.terminal, border: `1px solid ${PALETTE.borderSoft}`, borderRadius: 10, paddingLeft: 16, paddingRight: 16, paddingTop: 10, paddingBottom: 10 },
          children: [text(a.extra, { color: cmDone ? PALETTE.ink : PALETTE.dim, fontFamily: MONO, fontSize: 13.5 })],
        }),
      ],
    });
  };

  return container({
    style: { width: 1920, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 60, paddingRight: 60, paddingTop: 46, paddingBottom: 38 },
    children: [
      cardHeader(
        "4-HARNESS HEADLESS BENCHMARK · FACEBOOK/REACT (4,584 FILES)",
        "4 AI coding agents racing with vs. without ast-codemap",
        t >= 11.4 ? "ALL 4 COMPLETE" : "LIVE TOKEN RACE"
      ),
      container({
        style: { display: "flex", flexDirection: "column", gap: 26, flex: 1, justifyContent: "center" },
        children: [
          container({ style: { display: "flex", gap: 32 }, children: [quad(agents[0]), quad(agents[1])] }),
          container({ style: { display: "flex", gap: 32 }, children: [quad(agents[2]), quad(agents[3])] }),
        ],
      }),
      cardFooter("Native API token telemetry · scripts/bench-headless-agents.mjs", "jmclaughlin724.github.io/ast-codemap/benchmarks"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 5: Polyglot .sql + sqlx + go:embed Co-Change (1920×1080, ~17s)       */
/* -------------------------------------------------------------------------- */

function renderPolyglotSqlFrame(t) {
  if (t >= 14.0) {
    return buildLandscapeCta(
      "Catch hidden cross-language & .sql blast radius before merge.",
      "Native SQL AST (9 dialects) · sqlx::query_file! · //go:embed · gix git co-changes"
    );
  }

  const edges = [
    { at: 5.5, tag: "[sqlx]", color: PALETTE.green, file: "src/db/users.rs:18", note: 'sqlx::query_file!("db/002_active_users.sql")' },
    { at: 6.7, tag: "[include]", color: PALETTE.green, file: "src/migrations.rs:4", note: 'include_str!("../db/002_active_users.sql")' },
    { at: 7.9, tag: "[go:embed]", color: PALETTE.blue, file: "internal/store/embed.go:7", note: "//go:embed ../../db/*.sql" },
    { at: 9.1, tag: "[gix 88%]", color: PALETTE.amber, file: "src/billing/tier.ts", note: "14 shared commits · preserved across git mv" },
    { at: 10.3, tag: "[tests]", color: PALETTE.brandBright, file: "tests/users_integration.rs + store_test.go", note: "2 covering suites surfaced automatically" },
  ].filter((e) => t >= e.at);

  return container({
    style: { width: 1920, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 64, paddingRight: 64, paddingTop: 46, paddingBottom: 38 },
    children: [
      cardHeader(
        "THE HIDDEN .SQL MIGRATION BUG GREP COULD NEVER CATCH",
        "Cross-language SQL & rename-aware git co-changes",
        `${VERSION} · Rust · Go · TS · SQL`
      ),
      container({
        style: { display: "flex", gap: 28, flex: 1, marginTop: 22, marginBottom: 18 },
        children: [
          // Left: SQL migration edit + Grep failure
          container({
            style: { flex: 0.92, display: "flex", flexDirection: "column", gap: 20 },
            children: [
              container({
                style: { flex: 1, display: "flex", flexDirection: "column", backgroundColor: PALETTE.terminal, border: `1.5px solid ${PALETTE.border}`, borderRadius: 16, overflow: "hidden" },
                children: [
                  windowDots("db/002_active_users.sql  (editing schema)", pill("PostgreSQL", { fontSize: 12 })),
                  container({
                    style: { display: "flex", flexDirection: "column", gap: 10, padding: 26, flex: 1, justifyContent: "center" },
                    children: [
                      text("  CREATE OR REPLACE VIEW active_users AS", { color: PALETTE.ink, fontFamily: MONO, fontSize: 16 }),
                      text("-   SELECT id, email, legacy_tier FROM users", { color: t >= 0.8 ? PALETTE.red : PALETTE.muted, fontFamily: MONO, fontSize: 16, fontWeight: 600 }),
                      t >= 1.5
                        ? text("+   SELECT id, email, plan_tier FROM users", { color: PALETTE.green, fontFamily: MONO, fontSize: 16, fontWeight: 600 })
                        : null,
                      text("    WHERE deleted_at IS NULL;", { color: PALETTE.muted, fontFamily: MONO, fontSize: 16 }),
                    ].filter(Boolean),
                  }),
                ],
              }),
              container({
                style: {
                  display: "flex",
                  flexDirection: "column",
                  gap: 10,
                  backgroundColor: t >= 2.6 ? PALETTE.redTint : PALETTE.card,
                  border: `1.5px solid ${t >= 2.6 ? PALETTE.redBorder : PALETTE.border}`,
                  borderRadius: 16,
                  padding: 24,
                },
                children: [
                  container({
                    style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                    children: [
                      text("WITHOUT AST-CODEMAP · DEFAULT GREP", { color: PALETTE.red, fontFamily: MONO, fontSize: 14, fontWeight: 700 }),
                      pill(t >= 2.6 ? "0 / 6 PAIRS FOUND" : "SCANNING...", { color: PALETTE.red, bg: PALETTE.redTint, border: PALETTE.redBorder, fontSize: 12.5 }),
                    ],
                  }),
                  text('> Grep "active_users" src/billing/', { color: PALETTE.ink, fontFamily: MONO, fontSize: 15 }),
                  t >= 2.6
                    ? text("0 matches. SQL migrations & TS/Rust/Go callers rarely share raw tokens -> broken prod deploy.", {
                        color: PALETTE.muted,
                        fontFamily: DISPLAY,
                        fontSize: 17,
                      })
                    : null,
                ].filter(Boolean),
              }),
            ],
          }),

          // Right: codemap impact resolution
          container({
            style: { flex: 1.08, display: "flex", flexDirection: "column", backgroundColor: PALETTE.terminal, border: `2px solid ${t >= 4.5 ? PALETTE.brandBorder : PALETTE.border}`, borderRadius: 18, overflow: "hidden" },
            children: [
              windowDots(
                "codemap impact db/002_active_users.sql",
                pill(t >= 10.3 ? "5 CALLERS & TESTS · 0.7 ms" : "RESOLVING GRAPH...", {
                  color: t >= 10.3 ? PALETTE.green : PALETTE.brandBright,
                  bg: t >= 10.3 ? PALETTE.greenTint : PALETTE.brandTint,
                  border: t >= 10.3 ? PALETTE.greenBorder : PALETTE.brandBorder,
                  fontSize: 13,
                })
              ),
              container({
                style: { display: "flex", flexDirection: "column", gap: 14, padding: 28, flex: 1 },
                children: [
                  text("$ codemap impact db/002_active_users.sql", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 17, fontWeight: 700 }),
                  ...edges.map((e) =>
                    container({
                      style: {
                        display: "flex",
                        flexDirection: "column",
                        gap: 4,
                        backgroundColor: PALETTE.card,
                        border: `1px solid ${PALETTE.border}`,
                        borderRadius: 12,
                        paddingLeft: 18,
                        paddingRight: 18,
                        paddingTop: 12,
                        paddingBottom: 12,
                      },
                      children: [
                        container({
                          style: { display: "flex", gap: 12, alignItems: "center" },
                          children: [
                            text(e.tag, { color: e.color, fontFamily: MONO, fontSize: 14, fontWeight: 700, width: 105 }),
                            text(e.file, { color: PALETTE.ink, fontFamily: MONO, fontSize: 15, fontWeight: 700 }),
                          ],
                        }),
                        text(`  ${e.note}`, { color: PALETTE.muted, fontFamily: MONO, fontSize: 13.5 }),
                      ],
                    })
                  ),
                ],
              }),
            ],
          }),
        ],
      }),
      cardFooter("Tracks every non-ignored work-tree file in SQLite v3 · 6/6 .ts <-> .sql pairs in 0.7 ms", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 6: 155× PageRank Context Crush (1080×1080 Square, ~16s)              */
/* -------------------------------------------------------------------------- */

function renderContextCrushFrame(t) {
  if (t >= 13.0) {
    return buildSquareCta(
      "155× smaller context. 10/10 core hubs.",
      "378,667 tokens -> 2,436 tokens in 7.6 ms via PageRank",
      "$ brew install jmclaughlin724/tap/ast-codemap   # or cargo install ast-codemap",
      "$ codemap init --local && codemap map --focus src/"
    );
  }

  const rawP = easeOut(t / 4.2);
  const rawTok = Math.round(378667 * rawP);
  const rawMb = (1.68 * rawP).toFixed(2);
  const cmP = easeOut((t - 5.2) / 3.0);
  const cmTok = Math.round(2436 * cmP);
  const cmKb = (9.4 * cmP).toFixed(1);

  return container({
    style: { width: 1080, height: 1080, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", padding: 52 },
    children: [
      container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "flex-start" },
        children: [
          container({
            style: { display: "flex", flexDirection: "column", gap: 8 },
            children: [
              text("PAGERANK CONTEXT COMPRESSION · FACEBOOK/REACT", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 13, fontWeight: 600, letterSpacing: "0.08em" }),
              text("131 compiler files: 378k -> 2.4k tokens", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 40, fontWeight: 700, letterSpacing: "-0.035em" }),
            ],
          }),
          image({ src: ICONS.logo, width: 38, height: 38 }),
        ],
      }),

      container({
        style: { display: "flex", flexDirection: "column", gap: 24, flex: 1, justifyContent: "center" },
        children: [
          // Top box: Raw context blowup
          container({
            style: { display: "flex", flexDirection: "column", gap: 14, backgroundColor: PALETTE.card, border: `2px solid ${t >= 3.6 ? PALETTE.redBorder : PALETTE.border}`, borderRadius: 18, padding: 28 },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("DEFAULT · READ PACKAGE + GLOB *INDEX*", { color: PALETTE.muted, fontFamily: MONO, fontSize: 14, fontWeight: 700 }),
                  pill(t >= 3.6 ? "CONTEXT OVERFLOW · 2/10 HUBS" : "READING 131 FILES...", {
                    color: PALETTE.red,
                    bg: PALETTE.redTint,
                    border: PALETTE.redBorder,
                    fontSize: 13,
                  }),
                ],
              }),
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "baseline" },
                children: [
                  text(`${fmtComma(rawTok)} tokens`, { color: PALETTE.red, fontFamily: DISPLAY, fontSize: 48, fontWeight: 700, letterSpacing: "-0.03em" }),
                  text(`${rawMb} MB raw source`, { color: PALETTE.muted, fontFamily: MONO, fontSize: 18 }),
                ],
              }),
              bar(rawP * 100, PALETTE.red, 18),
              text("Filename heuristics hit only 2 / 10 real hubs — missing HIR.ts, CompilerError.ts, Environment.ts...", {
                color: PALETTE.muted,
                fontFamily: MONO,
                fontSize: 13.5,
              }),
            ],
          }),

          // Bottom box: codemap PageRank
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              gap: 14,
              backgroundColor: PALETTE.card,
              border: `2px solid ${t >= 5.2 ? PALETTE.brandBorder : PALETTE.borderSoft}`,
              borderRadius: 18,
              padding: 28,
              opacity: t >= 5.0 ? 1 : 0.35,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("AST-CODEMAP · WEIGHTED PAGERANK OUTLINES", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 14, fontWeight: 700 }),
                  pill(t >= 8.2 ? "155.4× FEWER TOKENS · 10/10 HUBS" : "7.6 ms PAGERANK...", {
                    color: PALETTE.green,
                    bg: PALETTE.greenTint,
                    border: PALETTE.greenBorder,
                    fontSize: 13,
                  }),
                ],
              }),
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "baseline" },
                children: [
                  text(`${fmtComma(cmTok)} tokens`, { color: PALETTE.green, fontFamily: DISPLAY, fontSize: 48, fontWeight: 700, letterSpacing: "-0.03em" }),
                  text(`${cmKb} KB stripped signatures (179× bytes)`, { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 18 }),
                ],
              }),
              bar(Math.max(2, (cmTok / 378667) * 100), PALETTE.green, 18),
              t >= 8.5
                ? container({
                    style: { display: "flex", justifyContent: "space-between", backgroundColor: PALETTE.terminal, borderRadius: 10, padding: 14 },
                    children: [
                      text("Claude Code Package Map: 13 -> 2 turns · 3.5× faster · 100% top-5 hubs", {
                        color: PALETTE.ink,
                        fontFamily: MONO,
                        fontSize: 13.5,
                        fontWeight: 600,
                      }),
                    ],
                  })
                : text("Stripping function bodies -> keeping public exports & PageRank authority...", {
                    color: PALETTE.muted,
                    fontFamily: MONO,
                    fontSize: 13.5,
                  }),
            ],
          }),
        ],
      }),
      cardFooter("Exact tiktoken o200k_base counts on babel-plugin-react-compiler/src", "github.com/jmclaughlin724/ast-codemap"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 7: Vertical 9:16 Short #1 — "Grep Is Lying" (1080×1920, ~19s)        */
/* -------------------------------------------------------------------------- */

function renderVerticalShortGrepLie(t) {
  if (t >= 15.6) {
    return container({
      style: { width: 1080, height: 1920, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "center", alignItems: "center", gap: 40, padding: 80 },
      children: [
        container({
          style: { display: "flex", alignItems: "center", gap: 20 },
          children: [
            image({ src: ICONS.logo, width: 76, height: 76 }),
            text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 68, fontWeight: 700, letterSpacing: "-0.04em" }),
          ],
        }),
        text("100% local Rust + SQLite repo graph for AI agents.", {
          color: PALETTE.ink,
          fontFamily: DISPLAY,
          fontSize: 52,
          fontWeight: 700,
          lineHeight: 1.1,
        }),
        pill(`0 CLOUD BYTES · MIT OPEN SOURCE · ${VERSION}`, { fontSize: 20 }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 14, width: "100%", backgroundColor: PALETTE.terminal, border: `2px solid ${PALETTE.brandBorder}`, borderRadius: 20, padding: 34 },
          children: [
            text("$ cargo install ast-codemap", { color: PALETTE.ink, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
            text("$ codemap init --local", { color: PALETTE.green, fontFamily: MONO, fontSize: 26, fontWeight: 700 }),
          ],
        }),
        agentPillStrip("md"),
        text("github.com/jmclaughlin724/ast-codemap", { color: PALETTE.muted, fontFamily: MONO, fontSize: 24 }),
      ],
    });
  }

  const grepP = easeOut((t - 2.2) / 3.0);
  const cmP = easeOut((t - 8.6) / 3.0);
  const foundGrep = Math.round(12 * grepP);
  const foundCm = Math.round(148 * cmP);
  const testsCm = Math.round(21 * cmP);

  return container({
    style: { width: 1080, height: 1920, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 64, paddingRight: 64, paddingTop: 110, paddingBottom: 110 },
    children: [
      // Top hook
      container({
        style: { display: "flex", flexDirection: "column", gap: 22 },
        children: [
          container({
            style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
            children: [
              pill("FACEBOOK/REACT · 4,584 FILES", { fontSize: 18 }),
              container({
                style: { display: "flex", alignItems: "center", gap: 10 },
                children: [
                  image({ src: ICONS.logo, width: 38, height: 38 }),
                  text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 28, fontWeight: 700 }),
                ],
              }),
            ],
          }),
          text("Your AI coding agent isn't dumb.", {
            color: PALETTE.muted,
            fontFamily: DISPLAY,
            fontSize: 56,
            fontWeight: 700,
            letterSpacing: "-0.035em",
            lineHeight: 1.08,
          }),
          text("Grep is lying to it.", {
            color: PALETTE.ink,
            fontFamily: DISPLAY,
            fontSize: 76,
            fontWeight: 700,
            letterSpacing: "-0.04em",
            lineHeight: 1.04,
          }),
        ],
      }),

      // Middle animated comparison stack
      container({
        style: { display: "flex", flexDirection: "column", gap: 30 },
        children: [
          // Grep card
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              gap: 18,
              backgroundColor: PALETTE.card,
              border: `2px solid ${t >= 2.2 ? PALETTE.redBorder : PALETTE.border}`,
              borderRadius: 24,
              padding: 36,
              opacity: t >= 1.8 ? 1 : 0.3,
            },
            children: [
              text('DEFAULT AGENT · GREP "Pipeline"', { color: PALETTE.red, fontFamily: MONO, fontSize: 19, fontWeight: 700 }),
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "baseline" },
                children: [
                  text(`${foundGrep} / 148 callers`, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 56, fontWeight: 700 }),
                  text("8.1%", { color: PALETTE.red, fontFamily: MONO, fontSize: 34, fontWeight: 700 }),
                ],
              }),
              bar((foundGrep / 148) * 100, PALETTE.red, 18),
              text('Glob "*pipeline*test*" -> 0 / 21 real test suites', { color: PALETTE.amber, fontFamily: MONO, fontSize: 20, fontWeight: 600 }),
              text("136 callers hide behind index.ts barrels & workspace exports.", { color: PALETTE.muted, fontFamily: DISPLAY, fontSize: 24 }),
            ],
          }),

          // codemap card
          container({
            style: {
              display: "flex",
              flexDirection: "column",
              gap: 18,
              backgroundColor: PALETTE.card,
              border: `2px solid ${t >= 8.5 ? PALETTE.brandBorder : PALETTE.borderSoft}`,
              borderRadius: 24,
              padding: 36,
              opacity: t >= 8.2 ? 1 : 0.25,
            },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("WITH AST-CODEMAP · RUST AST GRAPH", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 19, fontWeight: 700 }),
                  pill("4.1 ms · 455 tok", { color: PALETTE.green, bg: PALETTE.greenTint, border: PALETTE.greenBorder, fontSize: 17 }),
                ],
              }),
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "baseline" },
                children: [
                  text(`${foundCm} / 148 callers`, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 56, fontWeight: 700 }),
                  text(`${Math.round((foundCm / 148) * 100)}%`, { color: PALETTE.green, fontFamily: MONO, fontSize: 34, fontWeight: 700 }),
                ],
              }),
              bar((foundCm / 148) * 100, PALETTE.brand, 18),
              text(`Covering tests: ${testsCm} / 21 suites · 0 false alarms`, { color: PALETTE.green, fontFamily: MONO, fontSize: 21, fontWeight: 700 }),
              t >= 12.2
                ? container({
                    style: { display: "flex", backgroundColor: PALETTE.greenTint, border: `1.5px solid ${PALETTE.greenBorder}`, borderRadius: 14, padding: 20, marginTop: 6 },
                    children: [
                      text("Claude Code Opus: 35.7s -> 16.9s · -47% cost · 100% recall", {
                        color: PALETTE.ink,
                        fontFamily: MONO,
                        fontSize: 20,
                        fontWeight: 700,
                      }),
                    ],
                  })
                : null,
            ].filter(Boolean),
          }),
        ],
      }),

      cardFooter("Reproducible: cargo run --release --example agent_vs_codemap", "MIT · 0 cloud bytes"),
    ],
  });
}

/* -------------------------------------------------------------------------- */
/* VIDEO 8: Vertical 9:16 Short #2 — "155× Compression" (1080×1920, ~17s)     */
/* -------------------------------------------------------------------------- */

function renderVerticalShort155x(t) {
  if (t >= 14.0) {
    return container({
      style: { width: 1080, height: 1920, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "center", alignItems: "center", gap: 40, padding: 80 },
      children: [
        container({
          style: { display: "flex", alignItems: "center", gap: 20 },
          children: [
            image({ src: ICONS.logo, width: 76, height: 76 }),
            text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 68, fontWeight: 700 }),
          ],
        }),
        text("155× smaller repo maps. 43%–65% fewer agent tokens.", {
          color: PALETTE.ink,
          fontFamily: DISPLAY,
          fontSize: 50,
          fontWeight: 700,
          lineHeight: 1.12,
        }),
        container({
          style: { display: "flex", flexDirection: "column", gap: 14, width: "100%", backgroundColor: PALETTE.terminal, border: `2px solid ${PALETTE.brandBorder}`, borderRadius: 20, padding: 34 },
          children: [
            text("$ brew install jmclaughlin724/tap/ast-codemap", { color: PALETTE.ink, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
            text("$ codemap init --local && codemap map", { color: PALETTE.green, fontFamily: MONO, fontSize: 24, fontWeight: 700 }),
          ],
        }),
        agentPillStrip("md"),
        text("jmclaughlin724.github.io/ast-codemap", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 24 }),
      ],
    });
  }

  const crushP = easeOut((t - 2.0) / 4.0);
  const curTok = Math.round(378667 - (378667 - 2436) * crushP);
  const barPct = Math.max(2, (curTok / 378667) * 100);
  const agents = [
    { at: 8.5, icon: ICONS.hermes, name: "Nous Hermes (glm-5.3)", delta: "-65.4% tokens · 2.4×", pct: 34.6 },
    { at: 9.4, icon: ICONS.claude, name: "Claude Code (Opus 5.5)", delta: "-43.3% · 27->7 turns", pct: 56.7 },
    { at: 10.3, icon: ICONS.codex, name: "OpenAI Codex", delta: "-43.2% · 2.7× faster", pct: 56.8 },
    { at: 11.2, icon: ICONS.antigravity, name: "Google Antigravity", delta: "-42.5% · 0 spills", pct: 57.5 },
  ].filter((a) => t >= a.at);

  return container({
    style: { width: 1080, height: 1920, backgroundColor: PALETTE.bg, display: "flex", flexDirection: "column", justifyContent: "space-between", paddingLeft: 64, paddingRight: 64, paddingTop: 110, paddingBottom: 110 },
    children: [
      container({
        style: { display: "flex", flexDirection: "column", gap: 22 },
        children: [
          container({
            style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
            children: [
              pill("STOP BURNING CONTEXT WINDOWS", { fontSize: 18 }),
              container({
                style: { display: "flex", alignItems: "center", gap: 10 },
                children: [
                  image({ src: ICONS.logo, width: 38, height: 38 }),
                  text("ast-codemap", { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 28, fontWeight: 700 }),
                ],
              }),
            ],
          }),
          text("Fit a 131-file compiler into 2,436 tokens.", {
            color: PALETTE.ink,
            fontFamily: DISPLAY,
            fontSize: 66,
            fontWeight: 700,
            letterSpacing: "-0.04em",
            lineHeight: 1.06,
          }),
          text("Weighted PageRank + AST body stripping in 7.6 ms — 100% locally in Rust.", {
            color: PALETTE.muted,
            fontFamily: DISPLAY,
            fontSize: 28,
            lineHeight: 1.35,
          }),
        ],
      }),

      container({
        style: { display: "flex", flexDirection: "column", gap: 26 },
        children: [
          container({
            style: { display: "flex", flexDirection: "column", gap: 18, backgroundColor: PALETTE.card, border: `2px solid ${crushP > 0.9 ? PALETTE.greenBorder : PALETTE.brandBorder}`, borderRadius: 24, padding: 36 },
            children: [
              container({
                style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                children: [
                  text("CONTEXT FOOTPRINT (o200k)", { color: PALETTE.muted, fontFamily: MONO, fontSize: 18, fontWeight: 700 }),
                  pill(crushP > 0.9 ? "155.4× SMALLER" : "COMPRESSING...", {
                    color: crushP > 0.9 ? PALETTE.green : PALETTE.brandBright,
                    bg: crushP > 0.9 ? PALETTE.greenTint : PALETTE.brandTint,
                    border: crushP > 0.9 ? PALETTE.greenBorder : PALETTE.brandBorder,
                    fontSize: 17,
                  }),
                ],
              }),
              text(`${fmtComma(curTok)} tokens`, {
                color: crushP > 0.9 ? PALETTE.green : PALETTE.brandBright,
                fontFamily: DISPLAY,
                fontSize: 72,
                fontWeight: 700,
                letterSpacing: "-0.04em",
              }),
              bar(barPct, crushP > 0.9 ? PALETTE.green : PALETTE.brand, 22),
              text("1.68 MB raw source -> 9.4 KB public outlines · 10 / 10 core hubs", {
                color: PALETTE.muted,
                fontFamily: MONO,
                fontSize: 19,
              }),
            ],
          }),

          container({
            style: { display: "flex", flexDirection: "column", gap: 16, backgroundColor: PALETTE.card, border: `1.5px solid ${PALETTE.border}`, borderRadius: 24, padding: 32, minHeight: 410 },
            children: [
              text("END-TO-END HEADLESS AGENT SAVINGS", { color: PALETTE.brandBright, fontFamily: MONO, fontSize: 17, fontWeight: 700 }),
              ...agents.map((a) =>
                container({
                  style: { display: "flex", flexDirection: "column", gap: 8 },
                  children: [
                    container({
                      style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
                      children: [
                        container({
                          style: { display: "flex", alignItems: "center", gap: 12 },
                          children: [
                            image({ src: a.icon, width: 26, height: 26 }),
                            text(a.name, { color: PALETTE.ink, fontFamily: DISPLAY, fontSize: 23, fontWeight: 700 }),
                          ],
                        }),
                        pill(a.delta, { fontSize: 15 }),
                      ],
                    }),
                    bar(a.pct, PALETTE.brand, 10),
                  ],
                })
              ),
            ],
          }),
        ],
      }),

      cardFooter("facebook/react · 4,584 files · 0 cloud bytes", "github.com/jmclaughlin724/ast-codemap"),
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
    { name: "IBM Plex Mono", weight: [400, 500, 600] },
  ]);

  // 1. Render 12 static PNG cards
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

  // 2. Render 8 H.264 MP4 videos + 6 looping GIFs
  const raceFrames = [];
  for (let i = 0; i <= 72; i++) {
    raceFrames.push({ node: renderRaceFrame(Math.min(36.0, i * 0.5), "race"), duration: i === 72 ? 2.2 : 0.25 });
  }
  raceFrames.push({ node: renderRaceFrame(36.0, "cta"), duration: 3.6 });

  const videoSpecs = [
    {
      file: "agent-race-react-1080p.mp4",
      gif: { file: "agent-race-react.gif", width: 1040 },
      width: 1920,
      height: 1080,
      duration_s: 23.8,
      frames: raceFrames,
    },
    {
      file: "lifecycle-guardrails-square.mp4",
      gif: { file: "lifecycle-guardrails-square.gif", width: 760 },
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
      width: 1080,
      height: 1920,
      duration_s: 17.0,
      frames: [
        ...sampleTimeline(12.4, 0.35, 1.4, renderVerticalShort155x),
        { node: renderVerticalShort155x(14.5), duration: 3.2 },
      ],
    },
  ];

  const videoManifest = [];
  const gifManifest = [];

  for (const spec of videoSpecs) {
    const outPath = join(VID_DIR, spec.file);
    console.log(`Rendering ${spec.frames.length} keyframes -> ${spec.file}...`);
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
    console.log(`✓ MP4 ${spec.file} (${spec.width}×${spec.height}, ${(bytes / 1024).toFixed(1)} KB)`);

    if (spec.gif) {
      const gifPath = join(GIF_DIR, spec.gif.file);
      encodeMp4ToGif(outPath, gifPath, spec.gif.width);
      const gifBytes = statSync(gifPath).size;
      gifManifest.push({
        file: `gifs/${spec.gif.file}`,
        width: spec.gif.width,
        bytes: gifBytes,
      });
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
