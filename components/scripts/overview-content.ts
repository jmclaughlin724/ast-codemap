/**
 * The text `VisualOverview.astro` renders: the sample terminal queries and the four agent
 * lifecycle stages. The copy lives here; each figure in it comes from the data files, and every
 * accuracy figure from `oracle-measurements.json`.
 */

import { posix } from "node:path";
import {
  bestBaseline,
  hubName,
  measured,
  measuredAgents,
  microMedianMs,
} from "../../scripts/measurement-lookups.ts";
import { BYTES, COUNT, MILLISECONDS, SHARE, quotient } from "./format.ts";
import { oracle, report, widgets } from "./measurements.ts";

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

const dependents = oracle.transitive_dependents;
const dependentsBaseline = bestBaseline(dependents.baselines, "transitive dependents");
const tests = oracle.covering_tests;
const testsBaseline = bestBaseline(tests.baselines, "covering tests");
const hubs = oracle.hubs;
const hubsBaseline = bestBaseline(hubs.baselines, "hubs");
const coupling = widgets.coupling;
const blastPayload = report.payloads.blast_radius;
const mapPayload = report.payloads.package_map;
const tsc = `TypeScript ${oracle.typescript_version}`;

const dependentCount = COUNT.format(dependents.codemap.oracle_count);
const dependentsFound = `${COUNT.format(dependents.codemap.true_positives)} / ${dependentCount}`;
const grepFound = `${COUNT.format(dependentsBaseline.true_positives)} / ${dependentCount}`;
const testCount = COUNT.format(tests.codemap.oracle_count);
const testsFound = `${COUNT.format(tests.codemap.true_positives)} / ${testCount}`;
const hubLimit = COUNT.format(hubs.limit);
const hubsFound = `${COUNT.format(hubs.codemap.true_positives)} / ${hubLimit}`;
const globFound = `${COUNT.format(hubsBaseline.true_positives)} / ${hubLimit}`;
const pairCount = String(coupling.pairs);
const hookSize = BYTES.format(blastPayload.codemap_bytes);
const outlineSize = BYTES.format(mapPayload.codemap_bytes);
const rawPackageSize = BYTES.format(mapPayload.default_bytes);
const outlineByteRatio = COUNT.format(
  quotient(mapPayload.default_bytes, mapPayload.codemap_bytes, "package_map byte ratio"),
);

const sessionStart = MILLISECONDS.format(microMedianMs(widgets, "hooks/session_start"));
const preEdit = MILLISECONDS.format(microMedianMs(widgets, "hooks/pre_edit_first"));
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
  const suites = tests.oracle_items
    .filter((path) => !tests.codemap.false_negative_items.includes(path))
    .map((path) => posix.basename(path));
  const [firstSuite] = suites;
  if (firstSuite === undefined) {
    throw new Error("oracle-measurements.json: codemap found no covering test");
  }
  const rankedHubs = hubs.rows.map(
    (hub, index) => `${String(index + 1)}. ${hubName(hubs, hub.path)}`,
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
          text: `# AST + workspace reverse walk · graded against the ${tsc} import graph`,
        },
        {
          tone: "ok",
          text: `${dependentsFound} transitive dependents found (${COUNT.format(dependents.codemap.false_positives)} false positives)`,
        },
        { tone: "ok", text: `${testsFound} covering test files that Jest lists` },
        {
          tone: "brand",
          text: `PreToolUse payload: ${hookSize} / ${String(blastPayload.codemap_tokens_o200k)} tok (${hookTokenRatio}x fewer tok than Grep)`,
        },
        {
          tone: "done",
          text: `${dependentsFound} dependents & ${testsFound} tests vs ${grepFound} Grep`,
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
          text: `Best default search: ${COUNT.format(testsBaseline.true_positives)}/${testCount} (${testsBaseline.candidate})`,
        },
        {
          tone: "done",
          text: `${testsFound} test files surfaced before first edit · exit 0`,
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
        { tone: "ok", text: rankedHubs.slice(3, 5).join(" · ") },
        {
          tone: "brand",
          text: `${outlineSize} public outlines vs ${rawPackageSize} raw source (${outlineByteRatio}x smaller)`,
        },
        {
          tone: "done",
          text: `${hubsFound} in the ${tsc} top ${hubLimit} by direct importers vs ${globFound} by file name · exit 0`,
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
          text: `git log, one call per .ts file: ${COUNT.format(coupling.git_log_pairs)} / ${pairCount} pairs in ${COUNT.format(coupling.git_log_calls)} calls`,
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
  const hubsRecall = measured(hubsBaseline.recall, "hubs baseline recall");
  const grepRecall = measured(dependentsBaseline.recall, "dependents baseline recall");
  return [
    {
      id: "orient",
      label: "01 Session",
      kicker: "01 · SESSIONSTART",
      latency: sessionStart,
      defaultTitle: `BLIND GLOB · ${rawPackageSize} · ${globFound} HUBS`,
      codemapTitle: `FOCUSED MAP · ${outlineSize} · ${hubsFound} HUBS`,
      defaultSearch: `${COUNT.format(hubsBaseline.candidate_count)} filename guesses`,
      defaultFalsePositives: `${COUNT.format(hubsBaseline.false_positives)} non-hub files`,
      defaultFalseNegatives: `${COUNT.format(hubsBaseline.false_negatives)}/${hubLimit} hubs missed`,
      defaultOutcome: "Wrong entrypoints",
      defaultOutcomeDetail: `${globFound} hubs hit`,
      codemapOutcome: "Ranked Outlines",
      codemapOutcomeDetail: `${outlineSize} · ${pagerank}`,
      headline: `${hubsFound} Hubs`,
      codemapNote: `Weighted PageRank puts ${COUNT.format(hubs.codemap.true_positives)} of the ${hubLimit} files with the most direct importers in the ${tsc} graph in its top ${hubLimit}, as outlines ${outlineByteRatio}x smaller than the raw package.`,
      defaultMeasure: {
        value: `${globFound} (${SHARE.format(hubsRecall)})`,
        barWidth: SHARE.format(hubsRecall),
      },
      defaultNote: `The file-name match misses ${hubsBaseline.false_negative_items
        .slice(0, 3)
        .map((path) => posix.basename(path))
        .join(", ")}.`,
      hotNode: "cm-vo-n-db",
    },
    {
      id: "pre",
      label: "02 Pre-Edit",
      kicker: "02 · PRETOOLUSE",
      latency: `${preEdit} first edit`,
      defaultTitle: `${blastRadiusTurnRange()} TURNS · ${BYTES.format(blastPayload.default_bytes)} · ${grepFound} FOUND`,
      codemapTitle: `1 HOOK · ${hookSize} · ${dependentsFound} FOUND`,
      defaultSearch: `${COUNT.format(dependentsBaseline.candidate_count)} text matches`,
      defaultFalsePositives: `${COUNT.format(dependentsBaseline.false_positives)} false alarms`,
      defaultFalseNegatives: `${COUNT.format(dependentsBaseline.false_negatives)} missed callers`,
      defaultOutcome: "Partial view",
      defaultOutcomeDetail: `${COUNT.format(testsBaseline.false_negatives)}/${testCount} tests missed`,
      codemapOutcome: "Pre-Edit Note",
      codemapOutcomeDetail: hookSize,
      headline: dependentsFound,
      codemapNote: `Before the first edit of a file, PreToolUse adds ${hookSize} (${String(blastPayload.codemap_tokens_o200k)} tokens): how many files depend on it, its covering tests, CODEOWNERS and the files that change with it. codemap's dependents are ${COUNT.format(dependents.codemap.true_positives)} of the ${dependentCount} the ${tsc} import graph holds (${COUNT.format(dependents.codemap.false_positives)} false). ${preEdit} is the Criterion median for that first edit, the sync included.`,
      defaultMeasure: {
        value: `${grepFound} (${SHARE.format(grepRecall)})`,
        barWidth: SHARE.format(grepRecall),
      },
      defaultNote: `Grep returns ${COUNT.format(dependentsBaseline.false_positives)} files that do not depend on Pipeline.ts and misses ${COUNT.format(dependentsBaseline.false_negatives)} that do.`,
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
      defaultFalsePositives: "Unresolved imports",
      defaultFalseNegatives: "Layer leaks",
      defaultOutcome: "CI failure",
      defaultOutcomeDetail: "Found after the push",
      codemapOutcome: "Import Guard",
      codemapOutcomeDetail: "unresolved · boundaries",
      headline: postEdit,
      codemapNote: `After each edit the hook re-indexes the file and reports the imports it added that resolve to no file and the .codemap.toml boundary rules they break; ${postEdit} is the Criterion median for an edit that changed nothing.`,
      defaultNote:
        "Default agents do not check unresolved imports or architectural layer rules after an edit.",
      hotNode: "cm-vo-n-work",
    },
  ];
}
