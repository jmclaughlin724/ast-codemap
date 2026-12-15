import { container, text } from "takumi-js/helpers";
import { COUNT, PERCENT, SHARE } from "../../components/scripts/format.ts";
import { DISPLAY, MONO } from "../generated-inputs.mts";
import { PALETTE, agentLogoRow, bar } from "../image-theme.ts";
import {
  AGENT_FIGS,
  BLAST_TOKEN_RATIO,
  BOUNDARY,
  COUPLING,
  COUPLING_FOUND,
  CUT_SCOPE,
  DEPENDENTS,
  DEPENDENTS_FOUND,
  DEPENDENTS_GREP,
  DEPENDENTS_GREP_FOUND,
  DEPENDENTS_GREP_PRECISION,
  DEPENDENTS_GREP_RECALL,
  DEPENDENTS_PRECISION,
  DEPENDENTS_RECALL,
  DIRECT,
  FIRST_SYNC,
  GIT_LOG_CALLS,
  GIT_LOG_FOUND,
  HOOK_TOKENS,
  HUBS_AGREEMENT,
  HUBS_FOUND,
  HUB_SEARCH_FOUND,
  HUB_SEARCH_RECALL,
  IMPORT_EDGES,
  INDEXED_FILES,
  INDEX_SIZE,
  LANGUAGES,
  LINKS,
  LOGO_ICONS,
  LOGO_LG,
  LOGO_MD,
  LOGO_SM,
  ORACLE,
  ORACLE_NAME,
  OWNERSHIP_MS,
  PAGERANK,
  PLANTED,
  POST_EDIT_DOES,
  POST_EDIT_UNCHANGED,
  PRE_EDIT_DOES,
  PRE_EDIT_FIRST,
  SESSION_START,
  SESSION_START_DOES,
  STRONGEST_DEGREE_TEXT,
  STRONGEST_PAIR_TEXT,
  TARGET_NAME,
  TARGET_STEM,
  TESTS,
  TESTS_FOUND,
  TESTS_RECALL,
  TESTS_SEARCH,
  TESTS_SEARCH_FOUND,
  TESTS_SEARCH_METHOD,
  TESTS_SEARCH_RECALL,
  TOKEN_CUT_HEADLINE,
  WIDGETS,
} from "./data.ts";
import {
  agentTile,
  cardFooter,
  cardHeader,
  flow,
  pill,
  portraitShell,
  statCard,
  stepBox,
  windowDots,
} from "./primitives.ts";

export function buildCard01Anatomy() {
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
                    `${COUNT.format(DEPENDENTS_GREP.candidate_count)} files name ${TARGET_STEM}`,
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
        `Dependents of ${TARGET_NAME} vs TypeScript ${ORACLE.typescript_version} graph`,
        LINKS.repository,
        18,
      ),
    ],
  });
}

export function buildCard02Scorecard() {
  const stacked = AGENT_FIGS.length <= 3;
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
      paddingTop: stacked ? 38 : 44,
      paddingBottom: stacked ? 34 : 38,
      gap: stacked ? 18 : 22,
    },
    children: [
      cardHeader(`${TOKEN_CUT_HEADLINE} · ${CUT_SCOPE}`, { titleSize: stacked ? 40 : 46 }),
      container({
        style: { display: "flex", flexDirection: "column", gap: stacked ? 16 : 22, flex: 1 },
        children: stacked
          ? AGENT_FIGS.map((fig) =>
              agentTile(fig, { icon: 38, cut: 42, pill: 20, bar: 18, padX: 28, padY: 18 }),
            )
          : AGENT_FIGS.filter((_, index) => index % 2 === 0).map((_, rowIndex) =>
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

export function buildCard03DecisionMatrix() {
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
        text: `${TESTS_SEARCH_FOUND} · ${SHARE.format(TESTS_SEARCH_RECALL)} (${TESTS_SEARCH_METHOD})`,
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

export function buildCard04Ecosystem() {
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

export function buildCard05PreToolUseShot() {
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

export function buildCard06SqlCrossLangShot() {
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

export function buildCard07BoundariesShot() {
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

export function buildLinkedInSlide01() {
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
        `Tests found by ${TESTS_SEARCH_METHOD}`,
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

export function buildLinkedInSlide02() {
  return portraitShell(
    2,
    4,
    `${TOKEN_CUT_HEADLINE}: ${CUT_SCOPE}.`,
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

export function buildLinkedInSlide03() {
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

export function buildLinkedInSlide04() {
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
