import { execFileSync } from "node:child_process";
import {
  MAX_OUTPUT_BYTES,
  REACT_CORPUS,
  readOracleReport,
  readVisualWidgets,
} from "./generated-inputs.mts";
import { namesFile } from "./path-grading.mts";
import type { TaskId } from "./report-types.ts";

const WIDGETS = readVisualWidgets();
const REACT_COMMIT = WIDGETS.corpus.commit;
const COMPILER_SRC = WIDGETS.hubs.focus;
const PIPELINE_PATH = WIDGETS.blast_radius.path;
export const SYMBOL_QUERY = "Environment";

export interface BenchTask {
  id: TaskId;
  label: string;
  short: string;
  prompt: string;
}

const TOOL_GUIDANCE =
  "Provide the complete, verified answer (keep exploration bounded to at most 6 tool-call rounds; do not write custom crawler scripts or background timers, and do not modify any files).";

export const TASKS: BenchTask[] = [
  {
    id: "blast_radius",
    label: "Blast Radius",
    short: "01 Blast Radius",
    prompt: `Determine the blast radius of editing \`${PIPELINE_PATH}\`: (1) total count of files that depend on it directly or transitively, (2) its direct importer file paths, and (3) all test suite files covering it directly or indirectly. ${TOOL_GUIDANCE} Reply concisely with the counts and file paths.`,
  },
  {
    id: "package_map",
    label: "Package Map",
    short: "02 Package Map",
    prompt: `Identify the top 5 most central architectural hub modules (highest import authority / most depended upon by other files) inside \`${COMPILER_SRC}\` and list 2–3 key exported symbols for each. ${TOOL_GUIDANCE} Reply concisely.`,
  },
  {
    id: "symbol_lookup",
    label: "Symbol Lookup",
    short: "03 Symbol Lookup",
    prompt: `Find all TypeScript and JavaScript declarations whose name contains the substring \`${SYMBOL_QUERY}\`, case-insensitive (e.g., \`${SYMBOL_QUERY}\`, \`${SYMBOL_QUERY}Config\`, \`*${SYMBOL_QUERY}*\` top-level classes, interfaces, type aliases, enums, namespaces, functions, or variables, and the methods of top-level classes — declarations only, excluding imports, require bindings and call sites) in the repository's TypeScript and JavaScript files. ${TOOL_GUIDANCE} Reply concisely with the total count, file paths, and declaration kinds.`,
  },
];

interface GroundTruth {
  totalDependents: number;
  dependents: string[];
  directImporters: string[];
  tests: string[];
  top5Hubs: string[];
  envDecls: number;
  envFiles: string[];
}

const oracle = readOracleReport();
if (
  oracle.corpus_commit !== REACT_COMMIT ||
  oracle.target !== PIPELINE_PATH ||
  oracle.hubs.focus !== COMPILER_SRC
) {
  throw new Error(
    `oracle-measurements.json measured ${oracle.target} and ${oracle.hubs.focus} at ${oracle.corpus_commit}, not ${PIPELINE_PATH} and ${COMPILER_SRC} at ${REACT_COMMIT}; run npm run bench:oracle`,
  );
}
const symbolOracle = oracle.symbols.find((lookup) => lookup.query === SYMBOL_QUERY);
if (symbolOracle === undefined) {
  throw new Error(`oracle-measurements.json measured no "${SYMBOL_QUERY}" symbol query`);
}
export const GRADED_AGAINST = `file-path recall against the typescript ${oracle.typescript_version} oracle at ${oracle.corpus_commit}`;
export const groundTruth: GroundTruth = {
  totalDependents: oracle.transitive_dependents.oracle_items.length,
  dependents: oracle.transitive_dependents.oracle_items,
  directImporters: oracle.direct_importers.oracle_items,
  tests: oracle.covering_tests.oracle_items,
  top5Hubs: oracle.hubs.oracle_ranking.slice(0, 5).map((hub) => hub.path),
  envDecls: symbolOracle.declarations.oracle_items.length,
  envFiles: [
    ...new Set(
      symbolOracle.declarations.oracle_items.map((item) => {
        const pathEnd = item.lastIndexOf(":");
        if (pathEnd < 1) {
          throw new Error(`oracle-measurements.json: symbol item "${item}" is not path:line`);
        }
        return item.slice(0, pathEnd);
      }),
    ),
  ],
};
if (
  groundTruth.directImporters.length === 0 ||
  groundTruth.tests.length === 0 ||
  groundTruth.top5Hubs.length === 0 ||
  groundTruth.envFiles.length === 0
) {
  throw new Error(
    "oracle-measurements.json leaves a graded list empty, and its grade would divide by zero",
  );
}

const WORD_SEGMENTER = new Intl.Segmenter("en", { granularity: "word" });

let trackedCache: string[] | null = null;

export function trackedFiles(): string[] {
  trackedCache ??= execFileSync("git", ["-C", REACT_CORPUS, "ls-files", "-z"], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  })
    .split("\0")
    .filter((p) => p.length > 0);
  return trackedCache;
}

interface Found {
  hits: number;
  of: number;
}

function found(text: string, expected: string[]): Found {
  return {
    hits: expected.filter((p) => namesFile(text, p, trackedFiles())).length,
    of: expected.length,
  };
}

function recallPct(...lists: Found[]): number {
  const hits = lists.reduce((sum, list) => sum + list.hits, 0);
  const of = lists.reduce((sum, list) => sum + list.of, 0);
  return Number(((hits / of) * 100).toFixed(1));
}

export function gradeAnswer(
  taskId: TaskId,
  answerText: string,
): { recall_pct: number; accuracy_detail: string; graded_against: string } {
  const answerWords = new Set(
    [...WORD_SEGMENTER.segment(answerText)]
      .filter((segment) => segment.isWordLike === true)
      .map((segment) => segment.segment),
  );
  if (taskId === "blast_radius") {
    const hasCount = answerWords.has(String(groundTruth.totalDependents));
    const direct = found(answerText, groundTruth.directImporters);
    const tests = found(answerText, groundTruth.tests);
    return {
      recall_pct: recallPct(direct, tests),
      accuracy_detail: `count ${String(groundTruth.totalDependents)}=${hasCount ? "yes" : "no"}, direct=${String(direct.hits)}/${String(direct.of)}, tests=${String(tests.hits)}/${String(tests.of)}`,
      graded_against: GRADED_AGAINST,
    };
  }
  if (taskId === "package_map") {
    const hubs = found(answerText, groundTruth.top5Hubs);
    return {
      recall_pct: recallPct(hubs),
      accuracy_detail: `top5_hubs=${String(hubs.hits)}/${String(hubs.of)}`,
      graded_against: GRADED_AGAINST,
    };
  }
  const hasCount = answerWords.has(String(groundTruth.envDecls));
  const files = found(answerText, groundTruth.envFiles);
  return {
    recall_pct: recallPct(files),
    accuracy_detail: `count ${String(groundTruth.envDecls)}=${hasCount ? "yes" : "no"}, files=${String(files.hits)}/${String(files.of)}`,
    graded_against: GRADED_AGAINST,
  };
}

function correctFiles(taskId: TaskId): Set<string> {
  if (taskId === "blast_radius") {
    return new Set([
      ...groundTruth.dependents,
      ...groundTruth.directImporters,
      ...groundTruth.tests,
    ]);
  }
  if (taskId === "package_map") {
    return new Set(groundTruth.top5Hubs);
  }
  return new Set(groundTruth.envFiles);
}

export function answerPrecision(
  taskId: TaskId,
  answerText: string,
): { named: number; correct: number; precision_pct: number } {
  const tracked = trackedFiles();
  const correct = correctFiles(taskId);
  const named = tracked.filter((path) => {
    const base = path.slice(path.lastIndexOf("/") + 1);
    return (
      path !== PIPELINE_PATH && answerText.includes(base) && namesFile(answerText, path, tracked)
    );
  });
  const hits = named.filter((path) => correct.has(path)).length;
  return {
    named: named.length,
    correct: hits,
    precision_pct: named.length === 0 ? 0 : Number(((hits / named.length) * 100).toFixed(1)),
  };
}
