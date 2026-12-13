#!/usr/bin/env oxnode

import { execFileSync, spawn } from "node:child_process";
import { writeFileSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { join, posix } from "node:path";
import { format } from "oxfmt";
import type { FileContextOutput } from "../docs/_generated/types/file_context.output.schema.ts";
import { codemapVersion, contextOf, indexFull } from "./codemap-queries.mts";
import { corpusByName, ensureCorpus } from "./corpora.mts";
import { MAX_OUTPUT_BYTES, REPO_ROOT } from "./generated-inputs.mts";
import { LANGUAGE_FLOORS } from "./oracle-floors.mts";
import { compare, gateMetrics, mapPooled, scoreMetrics } from "./oracle-graph.mts";
import type {
  GoListPackage,
  CorpusOracleComparison,
  CorpusOracleCorpus,
  CorpusOracleReport,
} from "./report-types.ts";
import {
  ajv2020,
  validateGoListPackage,
  validateCorpusOracleReport,
  validateRuffGraph,
} from "./validators.mts";

const OUT_FILE = join(REPO_ROOT, "docs", "_generated", "language-oracle-measurements.json");
const CONTEXT_CONCURRENCY = 8;
const RUST_DEFINITION_KINDS = [
  "Function",
  "Method",
  "Struct",
  "Enum",
  "Union",
  "TypeAlias",
  "Trait",
  "Module",
  "Macro",
];

function trackedWithSuffix(dir: string, suffix: string): string[] {
  return execFileSync("git", ["-C", dir, "ls-files", "-z"], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  })
    .split("\0")
    .filter((path) => path.endsWith(suffix))
    .toSorted();
}

async function contextsOf(dir: string, files: string[]): Promise<FileContextOutput[]> {
  return mapPooled(files, CONTEXT_CONCURRENCY, (path) => contextOf(dir, path));
}

function toolVersion(command: string, args: string[]): string {
  return execFileSync(command, args, { encoding: "utf8" }).trim().split("\n")[0] ?? command;
}

function ruffEdges(dir: string, typeChecking: boolean, files: Set<string>): Set<string> {
  const graph: unknown = JSON.parse(
    execFileSync(
      "ruff",
      [
        "analyze",
        "graph",
        "--direction",
        "dependencies",
        typeChecking ? "--type-checking-imports" : "--no-type-checking-imports",
      ],
      { cwd: dir, encoding: "utf8", maxBuffer: MAX_OUTPUT_BYTES },
    ),
  );
  if (!validateRuffGraph(graph)) {
    throw new Error(
      `ruff analyze graph printed output that fails its schema: ${ajv2020.errorsText(validateRuffGraph.errors)}`,
    );
  }
  return new Set(
    Object.entries(graph).flatMap(([importer, targets]) =>
      files.has(importer)
        ? targets
            .filter((target) => files.has(target) && target !== importer)
            .map((target) => `${importer} -> ${target}`)
        : [],
    ),
  );
}

function codemapEdges(
  contexts: FileContextOutput[],
  kinds: string[],
  files: Set<string>,
): Set<string> {
  return new Set(
    contexts.flatMap((context) =>
      context.imports
        .filter(
          (dependency) =>
            kinds.includes(dependency.kind) &&
            files.has(dependency.path) &&
            dependency.path !== context.path,
        )
        .map((dependency) => `${context.path} -> ${dependency.path}`),
    ),
  );
}

async function pythonCorpus(dir: string): Promise<CorpusOracleComparison[]> {
  const files = trackedWithSuffix(dir, ".py");
  const fileSet = new Set(files);
  const contexts = await contextsOf(dir, files);
  const ruff = toolVersion("ruff", ["--version"]);
  return [
    {
      metric: "python.edges",
      oracle: `${ruff} analyze graph --type-checking-imports`,
      comparison: compare(
        "codemap context <file> --json: python and python_type imports",
        ruffEdges(dir, true, fileSet),
        codemapEdges(contexts, ["python", "python_type"], fileSet),
      ),
    },
    {
      metric: "python.load_time_edges",
      oracle: `${ruff} analyze graph --no-type-checking-imports`,
      comparison: compare(
        "codemap context <file> --json: python imports",
        ruffEdges(dir, false, fileSet),
        codemapEdges(contexts, ["python"], fileSet),
      ),
    },
  ];
}

function jsonStream(text: string): string[] {
  const values: string[] = [];
  let depth = 0;
  let start = -1;
  let inString = false;
  for (let index = 0; index < text.length; index += 1) {
    const char = text[index];
    if (inString) {
      if (char === "\\") {
        index += 1;
      } else if (char === '"') {
        inString = false;
      }
    } else if (char === '"') {
      inString = true;
    } else if (char === "{") {
      if (depth === 0) {
        start = index;
      }
      depth += 1;
    } else if (char === "}") {
      depth -= 1;
      if (depth === 0) {
        values.push(text.slice(start, index + 1));
      }
    }
  }
  if (depth !== 0 || inString) {
    throw new Error("go list -json printed an unterminated object");
  }
  return values;
}

function packageDir(path: string): string {
  return path === "" ? "." : path;
}

async function goCorpus(dir: string): Promise<CorpusOracleComparison[]> {
  const packages: GoListPackage[] = jsonStream(
    execFileSync(
      "go",
      [
        "list",
        "-e",
        "-test",
        "-json=ImportPath,Dir,ForTest,Module,Imports,TestImports,XTestImports",
        "./...",
      ],
      {
        cwd: dir,
        encoding: "utf8",
        maxBuffer: MAX_OUTPUT_BYTES,
        env: { ...process.env, GOTOOLCHAIN: "local", GOFLAGS: "-mod=mod" },
      },
    ),
  )
    .map((value) => {
      const entry: unknown = JSON.parse(value);
      if (!validateGoListPackage(entry)) {
        throw new Error(
          `go list printed a package that fails its schema: ${ajv2020.errorsText(validateGoListPackage.errors)}`,
        );
      }
      return entry;
    })
    .filter(
      (entry) =>
        (entry.ForTest ?? "") === "" &&
        !entry.ImportPath.includes(" ") &&
        !entry.ImportPath.endsWith(".test"),
    );
  const dirOf = new Map(
    packages.map((entry) => [
      entry.ImportPath,
      packageDir(posix.relative(dir.split("\\").join("/"), entry.Dir.split("\\").join("/"))),
    ]),
  );
  const oracle = new Set(
    packages.flatMap((entry) => {
      const from = dirOf.get(entry.ImportPath);
      return [...(entry.Imports ?? []), ...(entry.TestImports ?? []), ...(entry.XTestImports ?? [])]
        .map((imported) => dirOf.get(imported))
        .filter((to) => to !== undefined && from !== undefined && to !== from)
        .map((to) => `${String(from)} -> ${String(to)}`);
    }),
  );
  const files = trackedWithSuffix(dir, ".go");
  const contexts = await contextsOf(dir, files);
  const found = new Set(
    contexts.flatMap((context) =>
      context.imports
        .filter((dependency) => dependency.kind === "go")
        .map((dependency) => [
          packageDir(posix.dirname(context.path) === "." ? "" : posix.dirname(context.path)),
          packageDir(posix.dirname(dependency.path) === "." ? "" : posix.dirname(dependency.path)),
        ])
        .filter(([from, to]) => from !== to)
        .map(([from, to]) => `${String(from)} -> ${String(to)}`),
    ),
  );
  return [
    {
      metric: "go.package_edges",
      oracle: `${toolVersion("go", ["version"])} list -e -test -json: Imports, TestImports and XTestImports inside the module`,
      comparison: compare(
        "codemap context <file> --json: go imports, as package directories",
        oracle,
        found,
      ),
    },
  ];
}

interface StructureSymbol {
  name: string;
  kind: string;
  offset: number;
}

function fieldAfter(line: string, marker: string, end: string): string | undefined {
  const start = line.indexOf(marker);
  if (start < 0) {
    return undefined;
  }
  const from = start + marker.length;
  const stop = line.indexOf(end, from);
  return stop < 0 ? undefined : line.slice(from, stop);
}

function quotedLabel(line: string): string {
  const marker = 'label: "';
  const start = line.indexOf(marker);
  if (start < 0) {
    throw new Error(`rust-analyzer symbols printed a node without a label: ${line}`);
  }
  let label = "";
  for (let index = start + marker.length; index < line.length; index += 1) {
    const char = line[index];
    if (char === "\\") {
      label += line[index + 1] ?? "";
      index += 1;
    } else if (char === '"') {
      return label;
    } else {
      label += char;
    }
  }
  throw new Error(`rust-analyzer symbols printed an unterminated label: ${line}`);
}

const RUST_ANALYZER_CONCURRENCY = 4;

async function structureSymbols(text: string): Promise<StructureSymbol[]> {
  const output = await new Promise<string>((resolvePromise, rejectPromise) => {
    const child = spawn("rust-analyzer", ["symbols"], {
      stdio: ["pipe", "pipe", "pipe"],
    });
    const stdoutChunks: Buffer[] = [];
    const stderrChunks: Buffer[] = [];
    let totalStdoutBytes = 0;
    let settled = false;
    const fail = (err: Error): void => {
      if (!settled) {
        settled = true;
        rejectPromise(err);
      }
    };
    child.stdout.on("data", (chunk: Buffer) => {
      totalStdoutBytes += chunk.length;
      if (totalStdoutBytes > MAX_OUTPUT_BYTES) {
        child.kill();
        fail(new Error(`rust-analyzer symbols exceeded ${String(MAX_OUTPUT_BYTES)} bytes`));
        return;
      }
      stdoutChunks.push(chunk);
    });
    child.stderr.on("data", (chunk: Buffer) => {
      stderrChunks.push(chunk);
    });
    child.on("error", fail);
    child.on("close", (code, signal) => {
      if (settled) {
        return;
      }
      settled = true;
      if (code === 0) {
        resolvePromise(Buffer.concat(stdoutChunks).toString("utf8"));
      } else {
        const stderr = Buffer.concat(stderrChunks).toString("utf8").trim();
        rejectPromise(
          new Error(
            `rust-analyzer symbols exited ${String(code ?? signal ?? "unknown")}${stderr.length > 0 ? `: ${stderr}` : ""}`,
          ),
        );
      }
    });
    child.stdin.end(text);
  });
  return output
    .split("\n")
    .filter((line) => line.startsWith("StructureNode {"))
    .flatMap((line) => {
      const kind = fieldAfter(line, "kind: SymbolKind(", ")");
      const offset = Number(fieldAfter(line, "navigation_range: ", ".."));
      if (kind === undefined || !RUST_DEFINITION_KINDS.includes(kind)) {
        return [];
      }
      if (!Number.isInteger(offset)) {
        throw new Error(`rust-analyzer symbols printed a node without a navigation range: ${line}`);
      }
      return [{ name: quotedLabel(line), kind, offset }];
    });
}

function lineOfByte(bytes: Buffer, offset: number): number {
  let line = 1;
  for (let index = 0; index < offset && index < bytes.length; index += 1) {
    if (bytes[index] === 0x0a) {
      line += 1;
    }
  }
  return line;
}

async function rustCorpus(dir: string): Promise<CorpusOracleComparison[]> {
  const files = trackedWithSuffix(dir, ".rs");
  const oracleEntries = await mapPooled(files, RUST_ANALYZER_CONCURRENCY, async (path) => {
    const bytes = await readFile(join(dir, path));
    const symbols = await structureSymbols(bytes.toString("utf8"));
    return symbols.map(
      (symbol) => `${path}:${String(lineOfByte(bytes, symbol.offset))}:${symbol.name}`,
    );
  });
  const oracle = new Set(oracleEntries.flat());
  const contexts = await contextsOf(dir, files);
  const found = new Set(
    contexts.flatMap((context) =>
      context.symbols.map((symbol) => `${context.path}:${String(symbol.line)}:${symbol.name}`),
    ),
  );
  return [
    {
      metric: "rust.definitions",
      oracle: `${toolVersion("rust-analyzer", ["--version"])} symbols: ${RUST_DEFINITION_KINDS.join(", ")}`,
      comparison: compare("codemap context <file> --json: symbols", oracle, found),
    },
  ];
}

const runners = new Map([
  ["requests", pythonCorpus],
  ["fzf", goCorpus],
  ["ripgrep", rustCorpus],
]);

const corpora: CorpusOracleCorpus[] = await Promise.all(
  [...runners].map(async ([name, runner]) => {
    const corpus = corpusByName(name);
    const dir = ensureCorpus(corpus);
    indexFull(dir);
    return {
      name: corpus.name,
      repo: corpus.repo,
      commit: corpus.commit,
      language: corpus.language,
      tracked_files: trackedWithSuffix(dir, "").length,
      comparisons: await runner(dir),
    };
  }),
);

const report: CorpusOracleReport = {
  generated_at: new Date().toISOString(),
  codemap_version: codemapVersion(),
  corpora,
  gates: [],
};
report.gates = gateMetrics(
  LANGUAGE_FLOORS,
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
    `language oracle report fails its schema: ${ajv2020.errorsText(validateCorpusOracleReport.errors)}`,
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
    `language oracle gate ${gate.metric}: measured ${String(gate.measured)}, floor ${gate.floor === null ? "none recorded in scripts/oracle-floors.mts" : String(gate.floor)}`,
  );
}
if (failed.length > 0) {
  process.exitCode = 1;
}
