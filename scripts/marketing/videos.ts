import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { availableParallelism, tmpdir } from "node:os";
import { join } from "node:path";
import { render } from "takumi-js";
import type { ContainerNode, FontLoader, Node } from "takumi-js";
import { container, image, text } from "takumi-js/helpers";
import {
  COUNT,
  DOLLARS,
  PERCENT,
  SECONDS,
  SHARE,
  TOKEN_COUNT,
  quotient,
} from "../../components/scripts/format.ts";
import { DISPLAY, MONO } from "../generated-inputs.mts";
import { PALETTE, bar, brandMark } from "../image-theme.ts";
import { measured } from "../measurement-lookups.ts";
import { mapPooled } from "../oracle-graph.mts";
import type { RunMetrics } from "../report-types.ts";
import {
  AGENT_COUNT,
  AGENT_FIGS,
  CLAUDE,
  COUPLING,
  COUPLING_FOUND,
  CUT_SCOPE,
  DEPENDENTS_FOUND,
  DEPENDENTS_GREP_FOUND,
  DEPENDENTS_GREP_RECALL,
  DEPENDENTS_RECALL,
  DIRECT,
  FIRST_SYNC,
  GIT_LOG_CALLS,
  GIT_LOG_FOUND,
  GRADED_RECALL_MIN,
  HOOK_LINE,
  HOOK_TOKENS,
  HUBS_FOUND,
  HUB_SEARCH_FOUND,
  ICONS,
  IMPORT_EDGES,
  INDEXED_FILES,
  INDEX_SIZE,
  LINKS,
  MAP_CODEMAP_BYTES,
  MAP_CODEMAP_TOK,
  MAP_CODEMAP_TOK_EXACT,
  MAP_COMMAND,
  MAP_DEFAULT_BYTES,
  MAP_DEFAULT_TOK,
  MAP_MS,
  MAP_PAYLOAD,
  MAP_TOKEN_RATIO,
  ORACLE,
  OWNERSHIP_MS,
  PAGERANK,
  PLANTED,
  POST_EDIT_UNCHANGED,
  PRE_EDIT_FIRST,
  RACE_CODEMAP,
  RACE_CODEMAP_CALLS,
  RACE_CODEMAP_RECALL,
  RACE_COST_CUT,
  RACE_DEFAULT,
  RACE_DEFAULT_CALLS,
  RACE_DEFAULT_RECALL,
  RACE_DEFAULT_SEC,
  RACE_SPEEDUP,
  RACE_TOKEN_CUT,
  RACE_TURNS,
  SESSION_START,
  SESSION_START_DOES,
  SPEEDUP_MAX,
  STRONGEST_DEGREE_TEXT,
  STRONGEST_PAIR_TEXT,
  SYNC_LINE,
  TARGET_NAME,
  TARGET_STEM,
  TASK_COUNT,
  TESTS_FOUND,
  TESTS_SEARCH_FOUND,
  TESTS_SEARCH_METHOD,
  TOKEN_CUT_HEADLINE,
  TOP_HUBS,
  WIDGETS,
} from "./data.ts";
import type { AgentFigures } from "./data.ts";
import {
  LANDSCAPE_CTA,
  SQUARE_CTA,
  VERTICAL_CTA,
  cardFooter,
  cardHeader,
  ctaCard,
  pill,
  windowDots,
} from "./primitives.ts";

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

function racePane({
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
}): ContainerNode {
  return container({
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
}

export function renderRaceFrame(tSim: number, phase: "race" | "cta"): ContainerNode {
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
  const pane = racePane;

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

export function renderGuardrailFluidFrame(t: number): ContainerNode {
  if (t >= 14.8) {
    return ctaCard(SQUARE_CTA, "Context and checks around every edit.", HOOK_LINE);
  }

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
      cardFooter(`Each median from benches/codemap.rs on ${WIDGETS.corpus.repo}`, LINKS.name, 20),
    ],
  });
}

export function renderZeroTouchFrame(t: number): ContainerNode {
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

const BATTLE_SCALE =
  11 / Math.max(...AGENT_FIGS.map((fig) => Math.max(fig.defaultDurationMs, fig.codemapDurationMs)));

export function renderBattleRoyaleFrame(t: number): ContainerNode {
  if (t >= 15.5) {
    return ctaCard(
      LANDSCAPE_CTA,
      `${TOKEN_CUT_HEADLINE}.`,
      [
        CUT_SCOPE,
        `up to ${SPEEDUP_MAX}× faster`,
        ...(GRADED_RECALL_MIN === undefined
          ? []
          : [`${PERCENT.format(GRADED_RECALL_MIN)} min oracle recall`]),
      ].join(" · "),
    );
  }

  const stacked = AGENT_FIGS.length <= 3;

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
        gap: stacked ? 12 : 18,
        backgroundColor: PALETTE.card,
        border: `2.5px solid ${cmDone ? PALETTE.brandBorder : PALETTE.border}`,
        borderRadius: 22,
        padding: stacked ? 22 : 30,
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
                    pill(a.speedLabel, {
                      color: a.faster ? PALETTE.green : PALETTE.amber,
                      bg: a.faster ? PALETTE.greenTint : PALETTE.amberTint,
                      border: a.faster ? PALETTE.greenBorder : PALETTE.amberBorder,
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
          style: { display: "flex", flexDirection: "column", gap: stacked ? 10 : 14 },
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
              style: { display: "flex", flexDirection: "column", gap: stacked ? 6 : 8 },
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
                    ? quotient(
                        run.tokens,
                        Math.max(a.defaultTokens, a.codemapTokens),
                        `${a.name} token bar`,
                      ) * 100
                    : 0,
                  run.fill,
                  stacked ? 16 : 18,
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
        style: { display: "flex", flexDirection: "column", gap: 22, flex: 1 },
        children:
          AGENT_FIGS.length <= 3
            ? AGENT_FIGS.map((fig) => quad(fig))
            : AGENT_FIGS.filter((_, index) => index % 2 === 0).map((_, rowIndex) =>
                container({
                  style: { display: "flex", gap: 28, flex: 1 },
                  children: AGENT_FIGS.slice(rowIndex * 2, rowIndex * 2 + 2).map((fig) =>
                    quad(fig),
                  ),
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

export function renderCoChangeFrame(t: number): ContainerNode {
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

export function renderContextCrushFrame(t: number): ContainerNode {
  if (t >= 13.0) {
    return ctaCard(
      SQUARE_CTA,
      `${MAP_TOKEN_RATIO}× fewer tokens. ${HUBS_FOUND} top hubs.`,
      `${MAP_DEFAULT_TOK} -> ${MAP_CODEMAP_TOK} tokens · map in ${MAP_MS}`,
    );
  }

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

export function renderVerticalShortGrepLie(t: number): ContainerNode {
  if (t >= 15.6) {
    return ctaCard(
      VERTICAL_CTA,
      `${SHARE.format(DEPENDENTS_RECALL)} of dependents found.`,
      `${DEPENDENTS_FOUND} vs TypeScript ${ORACLE.typescript_version} graph`,
    );
  }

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
              text(`DEFAULT · GIT GREP ${TARGET_STEM}`, {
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
              text(
                showGrep
                  ? `Tests by ${TESTS_SEARCH_METHOD}: ${TESTS_SEARCH_FOUND} (Jest lists)`
                  : "",
                {
                  color: PALETTE.amber,
                  fontFamily: MONO,
                  fontSize: 28,
                  fontWeight: 700,
                },
              ),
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

export function renderVerticalShortContext(t: number): ContainerNode {
  if (t >= 14.0) {
    return ctaCard(
      VERTICAL_CTA,
      `${MAP_TOKEN_RATIO}× fewer tokens per map.`,
      `${TOKEN_CUT_HEADLINE} · ${CUT_SCOPE}`,
    );
  }

  const mapped = t >= 4.0;
  const shownTok = mapped ? MAP_CODEMAP_TOK_EXACT : COUNT.format(MAP_PAYLOAD.default_tokens_o200k);
  const barPct = mapped
    ? quotient(
        MAP_PAYLOAD.codemap_tokens_o200k,
        MAP_PAYLOAD.default_tokens_o200k,
        "package_map payload",
      ) * 100
    : 100;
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
                        pill(`${a.cut} · ${a.speedLabel}`, { fontSize: 22, padX: 16, padY: 6 }),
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

export interface SlideFrame {
  node: ContainerNode;
  duration: number;
}

export function buildFfconcatManifest(
  frames: readonly { fileName: string; duration: number }[],
): string {
  if (frames.length === 0) {
    throw new Error("ffconcat manifest requires at least one frame");
  }
  const lines = ["ffconcat version 1.0"];
  for (const item of frames) {
    if (
      item.fileName.includes("/") ||
      item.fileName.includes("\\") ||
      item.fileName.includes("'")
    ) {
      throw new Error(`Invalid relative frame filename: ${item.fileName}`);
    }
    lines.push(`file '${item.fileName}'`);
    lines.push(`duration ${String(item.duration)}`);
  }
  const last = frames.at(-1);
  if (last !== undefined) {
    lines.push(`file '${last.fileName}'`);
  }
  return `${lines.join("\n")}\n`;
}

export async function encodeSlidesToMp4({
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
  const concurrency = Math.max(1, Math.min(availableParallelism(), 4));
  try {
    const rendered = await mapPooled(
      frames.map((frame, index) => ({ frame, index })),
      concurrency,
      async ({ frame, index }) => {
        const fileName = `frame_${String(index).padStart(4, "0")}.png`;
        const buf = await render(frame.node, { fonts, format: "png", width, height });
        writeFileSync(join(workDir, fileName), buf);
        return { fileName, duration: frame.duration };
      },
    );
    const concatPath = join(workDir, "list.txt");
    writeFileSync(concatPath, buildFfconcatManifest(rendered), "utf8");

    execFileSync(
      "ffmpeg",
      [
        "-y",
        "-f",
        "concat",
        "-i",
        "list.txt",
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
      { cwd: workDir, stdio: ["ignore", "ignore", "pipe"] },
    );
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
}

interface ProbedVideo {
  duration_s: number;
  fps: number;
}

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

export function probeVideo(path: string): ProbedVideo {
  const duration = Number(ffprobeValue(path, "format=duration"));
  const [num, den] = ffprobeValue(path, "stream=avg_frame_rate").split("/").map(Number);
  if (!Number.isFinite(duration) || num === undefined || den === undefined) {
    throw new Error(`ffprobe read no duration or frame rate from ${path}`);
  }
  return {
    duration_s: Math.round(duration * 100) / 100,
    fps: quotient(num, den, `${path} frame rate`),
  };
}

export function encodeMp4ToGif(mp4Path: string, gifPath: string, width: number): void {
  execFileSync(
    "ffmpeg",
    [
      "-y",
      "-i",
      mp4Path,
      "-vf",
      `fps=10,scale=${String(width)}:-1:flags=lanczos,split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle`,
      "-loop",
      "0",
      gifPath,
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
}

export function sampleTimeline(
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
