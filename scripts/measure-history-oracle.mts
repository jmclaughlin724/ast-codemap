#!/usr/bin/env oxnode

import { execFileSync } from "node:child_process";
import { existsSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { format } from "oxfmt";
import { codemapVersion, indexFull, ownershipOf } from "./codemap-queries.mts";
import { BENCH_ROOT, corpusByName, ensureCorpus } from "./corpora.mts";
import { MAX_OUTPUT_BYTES, REPO_ROOT } from "./generated-inputs.mts";
import { HISTORY_FLOORS } from "./oracle-floors.mts";
import { compare, gateMetrics, scoreMetrics } from "./oracle-graph.mts";
import type {
  CorpusOracleComparison,
  CorpusOracleCorpus,
  CorpusOracleReport,
} from "./report-types.ts";
import { ajv2020, validateCorpusOracleReport } from "./validators.mts";

const OUT_FILE = join(REPO_ROOT, "docs", "_generated", "history-oracle-measurements.json");
const TOOLS = join(BENCH_ROOT, "tools");
const CODE_MAAT_VERSION = "1.0.4";
const CODE_MAAT = join(TOOLS, `code-maat-${CODE_MAAT_VERSION}-standalone.jar`);
const CODEOWNERS_VERSION = "v1.2.1";
const CODEOWNERS_CLI = join(TOOLS, "codeowners");
const CODEOWNERS_BATCH = 500;
const HISTORY_CORPORA = ["requests", "gh-cli"];

function ensureHistoryTools(): void {
  for (const [path, install] of [
    [
      CODE_MAAT,
      `curl -fsSL -o ${CODE_MAAT} https://github.com/adamtornhill/code-maat/releases/download/v${CODE_MAAT_VERSION}/code-maat-${CODE_MAAT_VERSION}-standalone.jar`,
    ],
    [
      CODEOWNERS_CLI,
      `GOBIN=${TOOLS} go install github.com/hmarr/codeowners/cmd/codeowners@${CODEOWNERS_VERSION}`,
    ],
  ]) {
    if (path !== undefined && !existsSync(path)) {
      throw new Error(`${path} is missing; run \`${String(install)}\``);
    }
  }
}

function tracked(dir: string): string[] {
  return execFileSync("git", ["-C", dir, "ls-files", "-z"], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  })
    .split("\0")
    .filter((path) => path !== "")
    .toSorted();
}

export function parseCsvRow(row: string): string[] {
  const fields: string[] = [];
  let current = "";
  let inQuotes = false;
  for (let i = 0; i < row.length; i += 1) {
    const ch = row[i];
    if (inQuotes) {
      if (ch === '"') {
        if (row[i + 1] === '"') {
          current += '"';
          i += 1;
        } else {
          inQuotes = false;
        }
      } else if (ch !== undefined) {
        current += ch;
      }
    } else if (ch === '"') {
      inQuotes = true;
    } else if (ch === ",") {
      fields.push(current);
      current = "";
    } else if (ch !== undefined) {
      current += ch;
    }
  }
  if (inQuotes) {
    throw new Error(`unterminated quoted CSV field: ${row}`);
  }
  fields.push(current);
  return fields;
}

function codeMaat(log: string, analysis: string, columns: number): string[][] {
  const output = execFileSync(
    "java",
    ["-jar", CODE_MAAT, "-l", log, "-c", "git2", "-a", analysis],
    {
      encoding: "utf8",
      maxBuffer: MAX_OUTPUT_BYTES,
    },
  );
  const [header, ...rows] = output.split("\n").filter((line) => line !== "");
  if (header === undefined || parseCsvRow(header).length !== columns) {
    throw new Error(
      `code-maat ${analysis} printed no ${String(columns)}-column header: ${output.slice(0, 200)}`,
    );
  }
  return rows.map((row) => {
    const fields = parseCsvRow(row);
    if (fields.length !== columns) {
      throw new Error(
        `code-maat ${analysis} printed a row that is not ${String(columns)} fields: ${row}`,
      );
    }
    return fields;
  });
}

function pairKey(a: string, b: string): string {
  return a < b ? `${a} <-> ${b}` : `${b} <-> ${a}`;
}

function ownersKey(path: string, owners: string[]): string {
  return `${path}: ${owners.length === 0 ? "(unowned)" : owners.toSorted().join(" ")}`;
}

function codeownersCli(dir: string, files: string[]): Set<string> {
  const keys = new Set<string>();
  for (let start = 0; start < files.length; start += CODEOWNERS_BATCH) {
    const batch = files.slice(start, start + CODEOWNERS_BATCH);
    const lines = execFileSync(CODEOWNERS_CLI, ["--", ...batch], {
      cwd: dir,
      encoding: "utf8",
      maxBuffer: MAX_OUTPUT_BYTES,
    })
      .split("\n")
      .filter((line) => line !== "");
    if (lines.length !== batch.length) {
      throw new Error(
        `codeowners printed ${String(lines.length)} lines for ${String(batch.length)} files`,
      );
    }
    batch.forEach((path, index) => {
      const line = lines[index] ?? "";
      if (!line.startsWith(path)) {
        throw new Error(`codeowners printed "${line}" where it should name ${path}`);
      }
      const owners = line
        .slice(path.length)
        .split(" ")
        .filter((token) => token !== "" && token !== "(unowned)");
      keys.add(ownersKey(path, owners));
    });
  }
  return keys;
}

function historyCorpus(dir: string, name: string): CorpusOracleComparison[] {
  const files = tracked(dir);
  const fileSet = new Set(files);
  const ownership = ownershipOf(dir);
  const log = join(TOOLS, `${name}.git2.log`);
  writeFileSync(
    log,
    execFileSync(
      "git",
      [
        "-C",
        dir,
        "log",
        "HEAD",
        "--numstat",
        "--date=short",
        "--pretty=format:--%h--%ad--%aN",
        "--no-renames",
      ],
      { encoding: "utf8", maxBuffer: MAX_OUTPUT_BYTES },
    ),
  );
  const maatPairs = codeMaat(log, "coupling", 4).filter(
    ([a, b]) => a !== undefined && b !== undefined && fileSet.has(a) && fileSet.has(b),
  );
  const codemapPairs = ownership.couplings.filter(
    (pair) => fileSet.has(pair.a) && fileSet.has(pair.b),
  );
  const maatMainDev = new Map(
    codeMaat(log, "main-dev-by-revs", 5).flatMap(([path, developer]) =>
      path !== undefined && developer !== undefined && fileSet.has(path) ? [[path, developer]] : [],
    ),
  );
  const codemapMainDev = new Map(
    ownership.files.flatMap((file) =>
      file.main_developer === null || file.main_developer === undefined
        ? []
        : [[file.path, file.main_developer.name]],
    ),
  );
  const shared = [...maatMainDev.keys()].filter((path) => codemapMainDev.has(path));
  const maat = `code-maat ${CODE_MAAT_VERSION} on git log HEAD --numstat --no-renames`;
  const comparisons: CorpusOracleComparison[] = [
    {
      metric: "history.coupled_pairs",
      oracle: `${maat} -a coupling`,
      comparison: compare(
        "codemap owners --json: couplings between tracked files",
        new Set(maatPairs.map(([a, b]) => pairKey(String(a), String(b)))),
        new Set(codemapPairs.map((pair) => pairKey(pair.a, pair.b))),
      ),
    },
    {
      metric: "history.coupling_degrees",
      oracle: `${maat} -a coupling: entity, coupled and degree`,
      comparison: compare(
        "codemap owners --json: couplings with their degree",
        new Set(
          maatPairs.map(([a, b, degree]) => `${pairKey(String(a), String(b))} @ ${String(degree)}`),
        ),
        new Set(codemapPairs.map((pair) => `${pairKey(pair.a, pair.b)} @ ${String(pair.degree)}`)),
      ),
    },
    {
      metric: "history.main_developer",
      oracle: `${maat} -a main-dev-by-revs, for files both name a main developer of`,
      comparison: compare(
        "codemap owners --json: main_developer",
        new Set(shared.map((path) => `${path}: ${String(maatMainDev.get(path))}`)),
        new Set(shared.map((path) => `${path}: ${String(codemapMainDev.get(path))}`)),
      ),
    },
  ];
  if (ownership.codeowners_file !== null && ownership.codeowners_file !== undefined) {
    const codemapOwners = new Map(
      ownership.files.map((file) => [file.path, file.codeowners?.owners ?? []]),
    );
    comparisons.push({
      metric: "codeowners.owners",
      oracle: `hmarr/codeowners ${CODEOWNERS_VERSION} on ${ownership.codeowners_file}`,
      comparison: compare(
        "codemap owners --json: codeowners",
        codeownersCli(dir, files),
        new Set(files.map((path) => ownersKey(path, codemapOwners.get(path) ?? []))),
      ),
    });
  }
  return comparisons;
}

async function main(): Promise<void> {
  ensureHistoryTools();
  const corpora: CorpusOracleCorpus[] = HISTORY_CORPORA.map((name) => {
    const corpus = corpusByName(name);
    const dir = ensureCorpus(corpus);
    indexFull(dir);
    return {
      name: corpus.name,
      repo: corpus.repo,
      commit: corpus.commit,
      language: corpus.language,
      tracked_files: tracked(dir).length,
      comparisons: historyCorpus(dir, corpus.name),
    };
  });

  const report: CorpusOracleReport = {
    generated_at: new Date().toISOString(),
    codemap_version: codemapVersion(),
    corpora,
    gates: [],
  };
  report.gates = gateMetrics(
    HISTORY_FLOORS,
    new Map(
      corpora.flatMap((corpus) =>
        corpus.comparisons.flatMap((entry) =>
          scoreMetrics(`${corpus.name}.${entry.metric}`, entry.comparison),
        ),
      ),
    ),
  );
  if (!validateCorpusOracleReport(report)) {
    throw new Error(
      `history oracle report fails its schema: ${ajv2020.errorsText(validateCorpusOracleReport.errors)}`,
    );
  }
  const formatted = await format(OUT_FILE, JSON.stringify(report));
  if (formatted.errors.length > 0) {
    throw new Error(`oxfmt could not format ${OUT_FILE}: ${JSON.stringify(formatted.errors)}`);
  }
  writeFileSync(OUT_FILE, formatted.code);
  console.log(`wrote ${OUT_FILE}`);
  const failed = report.gates.filter((gate) => !gate.passed);
  for (const gate of failed) {
    console.error(
      `history oracle gate ${gate.metric}: measured ${String(gate.measured)}, floor ${gate.floor === null ? "none recorded in scripts/oracle-floors.mts" : String(gate.floor)}`,
    );
  }
  if (failed.length > 0) {
    process.exitCode = 1;
  }
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === import.meta.filename) {
  await main();
}
