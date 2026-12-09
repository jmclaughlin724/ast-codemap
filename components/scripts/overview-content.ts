/**
 * The text `VisualOverview.astro` renders: the sample terminal queries and the four agent
 * lifecycle stages. The copy lives here; each figure in it comes from the two data files.
 */

import { posix } from "node:path";
import { hubName, measuredAgents, microMedianMs } from "../../scripts/measurement-lookups.ts";
import { BYTES, COUNT, MILLISECONDS, PERCENT, quotient } from "./format.ts";
import { missedHubNames, report, widgets } from "./measurements.ts";

export interface TerminalLine {
  tone: "muted" | "ok" | "brand" | "done";
  text: string;
}

export interface TerminalQuery {
  id: string;
  chip: string;
  command: string;
  lines: TerminalLine[];
}

/** A measured default-search figure and its bar. */
export interface DefaultMeasure {
  value: string;
  /** CSS width of the default-search bar. */
  barWidth: string;
}

export interface StageView {
  id: string;
  label: string;
  kicker: string;
  latency: string;
  defaultTitle: string;
  codemapTitle: string;
  defaultSearch: string;
  defaultFalsePositives: string;
  defaultFalseNegatives: string;
  defaultOutcome: string;
  defaultOutcomeDetail: string;
  codemapOutcome: string;
  codemapOutcomeDetail: string;
  headline: string;
  codemapNote: string;
  /** Absent for a stage whose default-search side no benchmark measures. */
  defaultMeasure?: DefaultMeasure;
  defaultNote: string;
  /** The `id` of the SVG node this stage highlights in the codemap lane. */
  hotNode: string;
}

const blast = widgets.blast_radius;
const hubs = widgets.hubs;
const coupling = widgets.coupling;
const blastPayload = report.payloads.blast_radius;
const mapPayload = report.payloads.package_map;

const dependents = String(blast.dependents);
const suiteCount = String(widgets.covering_tests.suites.length);
const hubCount = String(hubs.hubs.length);
const pairCount = String(coupling.pairs);
const hookSize = BYTES.format(blastPayload.codemap_bytes);
const outlineSize = BYTES.format(mapPayload.codemap_bytes);
const rawPackageSize = BYTES.format(mapPayload.default_bytes);
const outlineByteRatio = COUNT.format(
  quotient(mapPayload.default_bytes, mapPayload.codemap_bytes, "package_map byte ratio"),
);

const sessionStart = MILLISECONDS.format(microMedianMs(widgets, "hooks/session_start"));
const preEdit = MILLISECONDS.format(microMedianMs(widgets, "hooks/pre_edit_repeat"));
const postEdit = MILLISECONDS.format(microMedianMs(widgets, "hooks/post_edit_unchanged"));
const resync = MILLISECONDS.format(microMedianMs(widgets, "index/resync_unchanged"));
const pagerank = MILLISECONDS.format(microMedianMs(widgets, "graph/load_and_pagerank"));

/** Fewest and most default-mode turns any agent took on the blast-radius task. */
function blastRadiusTurnRange(): string {
  const turns = measuredAgents(report).flatMap((agent) => {
    const run = agent.tasks.blast_radius?.default;
    return run === undefined || run === null ? [] : [run.turns];
  });
  if (turns.length === 0) {
    throw new Error("headless-agent-benchmarks.json: no agent has a default blast_radius run");
  }
  return `${String(Math.min(...turns))}–${String(Math.max(...turns))}`;
}

export function overviewQueries(): TerminalQuery[] {
  const suites = widgets.covering_tests.suites.map((path) => posix.basename(path));
  const [firstSuite] = suites;
  if (firstSuite === undefined) {
    throw new Error("visual-widgets.json: covering_tests.suites is empty");
  }
  const rankedHubs = hubs.hubs.map(
    (hub, index) => `${String(index + 1)}. ${hubName(widgets, hub.path)}`,
  );
  const hookTokenRatio = COUNT.format(
    quotient(
      blastPayload.default_tokens_o200k,
      blastPayload.codemap_tokens_o200k,
      "blast_radius token ratio",
    ),
  );
  return [
    {
      id: "impact",
      chip: "Blast radius",
      command: "codemap impact .../Entrypoint/Pipeline.ts",
      lines: [
        {
          tone: "muted",
          text: "# AST + workspace reverse walk · pure barrel symbol filter enabled",
        },
        {
          tone: "ok",
          text: `${dependents} / ${dependents} transitive dependents found (0 false positives)`,
        },
        { tone: "ok", text: `${suiteCount} / ${suiteCount} AST-detected covering test suites` },
        {
          tone: "brand",
          text: `PreToolUse payload: ${hookSize} / ${String(blastPayload.codemap_tokens_o200k)} tok (${hookTokenRatio}x fewer tok than Grep)`,
        },
        {
          tone: "done",
          text: `All ${dependents} callers & ${suiteCount} test suites vs ${String(blast.grep_true_positives)}/${dependents} Grep · ${preEdit}`,
        },
      ],
    },
    {
      id: "tests",
      chip: "Covering tests",
      command: "codemap context .../Entrypoint/Pipeline.ts",
      lines: [
        { tone: "muted", text: "# Multi-hop & cross-package AST test discovery + CODEOWNERS" },
        { tone: "ok", text: firstSuite },
        { tone: "ok", text: suites.slice(1, 4).join(" · ") },
        {
          tone: "brand",
          text: `Glob '*pipeline*test*' hit ${String(widgets.covering_tests.glob_true_positives)}/${suiteCount} · Grep hit ${String(widgets.covering_tests.grep_true_positives)}/${suiteCount}`,
        },
        {
          tone: "done",
          text: `${suiteCount} / ${suiteCount} suites surfaced before first edit · exit 0`,
        },
      ],
    },
    {
      id: "hubs",
      chip: "Core hubs",
      command: "codemap map --focus babel-plugin-react-compiler/src",
      lines: [
        { tone: "muted", text: `# Weighted PageRank over AST import edges (${pagerank})` },
        { tone: "ok", text: rankedHubs.slice(0, 3).join(" · ") },
        {
          tone: "ok",
          text: `${rankedHubs.slice(3, 5).join(" · ")} (${hubCount}/${hubCount} hubs)`,
        },
        {
          tone: "brand",
          text: `${outlineSize} public outlines vs ${rawPackageSize} raw source (${outlineByteRatio}x smaller)`,
        },
        {
          tone: "done",
          text: `${hubCount} / ${hubCount} core hubs vs ${String(hubs.glob_true_positives)} / ${hubCount} Glob heuristic · exit 0`,
        },
      ],
    },
    {
      id: "coupling",
      chip: ".sql co-changes",
      command: "codemap owners",
      lines: [
        {
          tone: "muted",
          text: `# gix commit walk over the generated ${String(coupling.commits)}-commit .ts + .sql history fixture`,
        },
        {
          tone: "ok",
          text: `${String(coupling.found_pairs)} / ${pairCount} coupled .ts <-> .sql pairs detected · ${String(coupling.false_pairs)} false pairs`,
        },
        {
          tone: "ok",
          text: `Strongest: ${coupling.strongest_pair.a} <-> ${coupling.strongest_pair.b} · ${String(coupling.strongest_pair.degree)}% (${String(coupling.strongest_pair.shared_revisions)} / ${String(coupling.strongest_pair.average_revisions)} revisions)`,
        },
        {
          tone: "brand",
          text: `Text Grep finds ${String(coupling.grep_pairs)} / ${pairCount} non-code co-changes`,
        },
        {
          tone: "done",
          text: `${String(coupling.found_pairs)} / ${pairCount} pairs surfaced in ${MILLISECONDS.format(coupling.ownership_ms)} from SQLite · exit 0`,
        },
      ],
    },
  ];
}

export function overviewStages(): StageView[] {
  const globHubs = String(hubs.glob_true_positives);
  const grepFound = String(blast.grep_true_positives);
  const missedSuites = String(
    widgets.covering_tests.suites.length - widgets.covering_tests.grep_true_positives,
  );
  return [
    {
      id: "orient",
      label: "01 Session",
      kicker: "01 · SESSIONSTART",
      latency: sessionStart,
      defaultTitle: `BLIND GLOB · ${rawPackageSize} · ${globHubs} / ${hubCount} HUBS`,
      codemapTitle: `FOCUSED MAP · ${outlineSize} · ${hubCount} / ${hubCount} HUBS`,
      defaultSearch: `${String(hubs.glob_files)} filename guesses`,
      defaultFalsePositives: `${String(hubs.glob_files - hubs.glob_true_positives)} non-hub files`,
      defaultFalseNegatives: `${String(hubs.hubs.length - hubs.glob_true_positives)}/${hubCount} hubs missed`,
      defaultOutcome: "Wrong entrypoints",
      defaultOutcomeDetail: `${globHubs}/${hubCount} hubs hit`,
      codemapOutcome: "Ranked Outlines",
      codemapOutcomeDetail: `${outlineSize} · ${pagerank}`,
      headline: `${hubCount} / ${hubCount} Hubs`,
      codemapNote: `Weighted PageRank surfaces all ${hubCount}/${hubCount} true architectural hubs in compact outlines (${outlineByteRatio}x smaller than raw package).`,
      defaultMeasure: {
        value: `${globHubs} / ${hubCount} (${COUNT.format(hubs.glob_recall_pct)}%)`,
        barWidth: PERCENT.format(hubs.glob_recall_pct),
      },
      defaultNote: `Heuristic Glob (*index*, *Entrypoint*) misses ${missedHubNames().slice(0, 3).join(", ")}.`,
      hotNode: "cm-vo-n-db",
    },
    {
      id: "pre",
      label: "02 Pre-Edit",
      kicker: "02 · PRETOOLUSE",
      latency: preEdit,
      defaultTitle: `${blastRadiusTurnRange()} TURNS · ${BYTES.format(blastPayload.default_bytes)} · ${grepFound} / ${dependents} FOUND`,
      codemapTitle: `1 HOOK · ${hookSize} · ${dependents} / ${dependents} FOUND`,
      defaultSearch: `${String(blast.grep_files)} text matches`,
      defaultFalsePositives: `${String(blast.grep_false_positives)} false alarms`,
      defaultFalseNegatives: `${String(blast.grep_false_negatives)} missed callers`,
      defaultOutcome: "Partial view",
      defaultOutcomeDetail: `${missedSuites}/${suiteCount} tests missed`,
      codemapOutcome: "Pre-Edit Note",
      codemapOutcomeDetail: `${hookSize} · ${preEdit}`,
      headline: `${dependents} / ${dependents}`,
      codemapNote: `PreToolUse injects all ${dependents} cross-package callers, ${suiteCount}/${suiteCount} covering test suites, CODEOWNERS, and .sql co-changes in ${hookSize} (${String(blastPayload.codemap_tokens_o200k)} tokens).`,
      defaultMeasure: {
        value: `${grepFound} / ${dependents} (${COUNT.format(blast.grep_recall_pct)}%)`,
        barWidth: PERCENT.format(blast.grep_recall_pct),
      },
      defaultNote: `Grep returns ${String(blast.grep_false_positives)} false alarms while missing ${String(blast.grep_false_negatives)} indirect & cross-package callers behind index.ts.`,
      hotNode: "cm-vo-n-out",
    },
    {
      id: "sync",
      label: "03 Sync",
      kicker: "03 · INCREMENTAL SYNC",
      latency: resync,
      defaultTitle: "FULL TREE RE-SCAN EVERY TURN",
      codemapTitle: `STAT SHORT-CIRCUIT · ${resync.toUpperCase()}`,
      defaultSearch: "Re-greps raw files",
      defaultFalsePositives: "Re-reads unchanged",
      defaultFalseNegatives: "No graph cache",
      defaultOutcome: "Repeated burn",
      defaultOutcomeDetail: "Zero persistence",
      codemapOutcome: "Delta Parse",
      codemapOutcomeDetail: `${BYTES.format(widgets.corpus.index_db_bytes)} · ${resync}`,
      headline: resync,
      codemapNote: `Criterion median of the mtime/size stat check of the unchanged ${widgets.corpus.repo} work tree against its ${BYTES.format(widgets.corpus.index_db_bytes)} SQLite index.`,
      defaultNote: "Text search rescans source files on every turn with zero persistent AST graph.",
      hotNode: "cm-vo-n-parse",
    },
    {
      id: "post",
      label: "04 Guard",
      kicker: "04 · POSTTOOLUSE",
      latency: postEdit,
      defaultTitle: "NO AUTOMATIC POST-EDIT CHECKS",
      codemapTitle: `POST-EDIT GUARD · ${postEdit.toUpperCase()}`,
      defaultSearch: "Waits for CI",
      defaultFalsePositives: "import type noise",
      defaultFalseNegatives: "Layer leaks",
      defaultOutcome: "Late CI failure",
      defaultOutcomeDetail: "Found minutes later",
      codemapOutcome: "Cycle Guard",
      codemapOutcomeDetail: "import type ignored",
      headline: postEdit,
      codemapNote:
        "Tarjan SCC checks load-time cycles (ignoring import type edges) and .codemap.toml boundaries right after edit.",
      defaultNote:
        "Default agents cannot verify architectural layer rules or load-time cycles after edits.",
      hotNode: "cm-vo-n-work",
    },
  ];
}
