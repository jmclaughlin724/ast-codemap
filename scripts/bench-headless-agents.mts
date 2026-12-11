#!/usr/bin/env oxnode
/**
 * Reproducible headless multi-agent token consumption benchmark on facebook/react, pinned at
 * REACT_COMMIT; the report records the indexed file count it measures.
 *
 * Compares "Without codemap" (each harness's native file-search/read tools) vs.
 * "With codemap" (codemap MCP server) in isolated temporary git worktrees across
 * Claude Code, OpenAI Codex, Google Antigravity, and Nous Hermes Agent.
 *
 * Usage:
 *   oxnode ./scripts/bench-headless-agents.mts
 *   oxnode ./scripts/bench-headless-agents.mts --only claude,antigravity,hermes --merge
 *   oxnode ./scripts/bench-headless-agents.mts --payloads-only
 */

import { execFile, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { parseArgs, promisify } from "node:util";
import { query } from "@anthropic-ai/claude-agent-sdk";
import type {
  ModelUsage,
  PreToolUseHookInput,
  SDKResultMessage,
} from "@anthropic-ai/claude-agent-sdk";
import type { FileEditInput } from "@anthropic-ai/claude-agent-sdk/sdk-tools";
import { Codex } from "@openai/codex-sdk";
import { getEncoding } from "js-tiktoken";
import { format } from "oxfmt";
import packageLock from "../package-lock.json" with { type: "json" };
import {
  MAX_OUTPUT_BYTES,
  REACT_CORPUS,
  REPO_ROOT,
  readOracleReport,
  readVisualWidgets,
} from "./generated-inputs.mts";
import { namesFile } from "./path-grading.mts";
import {
  ajv2020,
  validateAgyStreamEvent,
  validateBenchReport,
  validateHermesUsage,
  validateProjectInfo,
  validateSymbolSearch,
  validateSyncHookOutput,
} from "./validators.mts";
import type {
  AgentBenchSummary,
  AgentId,
  AgyPrintResult,
  AgentTasks,
  BenchAgents,
  BenchReport,
  CodemapBinary,
  PayloadMetrics,
  RunMetrics,
  RunMode,
  RunStep,
  TaskId,
} from "./report-types.ts";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`Benchmark script must execute from a .mts module, got ${import.meta.filename}`);
}

const CODEMAP_BIN = process.env["CODEMAP_BIN"] ?? join(REPO_ROOT, "target", "release", "codemap");
// The corpus, and the paths in it, that examples/agent_vs_codemap.rs measured.
const WIDGETS = readVisualWidgets();
const REACT_REPO = WIDGETS.corpus.repo;
const REACT_COMMIT = WIDGETS.corpus.commit;
const COMPILER_SRC = WIDGETS.hubs.focus;
const PIPELINE_PATH = WIDGETS.blast_radius.path;
const BENCH_TMP = join(REPO_ROOT, "target", "bench", "worktrees");
const BASELINE_DIR = join(BENCH_TMP, "react-baseline");
const CODEMAP_DIR = REACT_CORPUS;
const OUT_FILE = join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json");
const SYMBOL_QUERY = "Environment";

interface BenchTask {
  id: TaskId;
  label: string;
  short: string;
  prompt: string;
}

const TOOL_GUIDANCE =
  "Provide the complete, verified answer (keep exploration bounded to at most 6 tool-call rounds; do not write custom crawler scripts or background timers, and do not modify any files).";

const TASKS: BenchTask[] = [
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

interface AgentMeta {
  id: AgentId;
  name: string;
  logo: string;
  cli: string;
  turns_unit: string;
}

const AGENT_META: AgentMeta[] = [
  {
    id: "claude",
    name: "Claude Code",
    logo: "/agents/claude.svg",
    cli: "@anthropic-ai/claude-agent-sdk query()",
    turns_unit: "model round-trips of the main loop (SDK result num_turns)",
  },
  {
    id: "codex",
    name: "OpenAI Codex",
    logo: "/agents/codex.svg",
    cli: "@openai/codex-sdk runStreamed()",
    turns_unit: "turns (Codex SDK turn.completed events)",
  },
  {
    id: "antigravity",
    name: "Google Antigravity",
    logo: "/agents/antigravity.svg",
    cli: "agy -p",
    turns_unit: "agent_response steps (agy stream-json step_update events)",
  },
  {
    id: "hermes",
    name: "Nous Hermes Agent",
    logo: "/agents/hermes.svg",
    cli: "hermes -z",
    turns_unit: "main-loop API calls (usage file api_calls)",
  },
];

const ALL_AGENTS: AgentId[] = AGENT_META.map((meta) => meta.id);

interface CliOptions {
  only: AgentId[] | null;
  tasks: TaskId[] | null;
  merge: boolean;
  payloadsOnly: boolean;
  timeoutMs: number;
}

interface AgentTaskRuns {
  default: Map<TaskId, RunMetrics>;
  codemap: Map<TaskId, RunMetrics>;
}

function agentRuns(results: Map<AgentId, AgentTaskRuns>, agent: AgentId): AgentTaskRuns {
  const runs = results.get(agent);
  if (runs === undefined) {
    throw new Error(`No run results for ${agent}`);
  }
  return runs;
}

/** The oracle's answers, as repository-relative paths. */
interface GroundTruth {
  totalDependents: number;
  directImporters: string[];
  tests: string[];
  top5Hubs: string[];
  envDecls: number;
  envFiles: string[];
}

// Answers are graded against the TypeScript oracle `scripts/measure-oracle.mts` measured on the
// same corpus commit, never against codemap's own output.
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
const GRADED_AGAINST = `file-path recall against the typescript ${oracle.typescript_version} oracle at ${oracle.corpus_commit}`;
// Symbol items are `path:line` (OracleSymbolQuery.declarations).
const groundTruth: GroundTruth = {
  totalDependents: oracle.transitive_dependents.oracle_items.length,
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

function readOptions(argv: string[]): CliOptions {
  const { values } = parseArgs({
    args: argv,
    strict: true,
    allowPositionals: false,
    options: {
      only: { type: "string" },
      tasks: { type: "string" },
      merge: { type: "boolean", default: false },
      "payloads-only": { type: "boolean", default: false },
      "timeout-sec": { type: "string", default: "540" },
    },
  });
  const seconds = Number(values["timeout-sec"]);
  if (!Number.isInteger(seconds) || seconds <= 0) {
    throw new Error(
      `--timeout-sec must be a whole number of seconds, got "${values["timeout-sec"]}"`,
    );
  }
  return {
    only:
      values.only === undefined
        ? null
        : values.only.split(",").map((value) => {
            const id = ALL_AGENTS.find((agent) => agent === value.trim());
            if (id === undefined) {
              throw new Error(`Unknown agent "${value}"; expected one of ${ALL_AGENTS.join(", ")}`);
            }
            return id;
          }),
    tasks:
      values.tasks === undefined
        ? null
        : values.tasks.split(",").map((value) => {
            const task = TASKS.find((entry) => entry.id === value.trim());
            if (task === undefined) {
              throw new Error(
                `Unknown task "${value}"; expected one of ${TASKS.map((entry) => entry.id).join(", ")}`,
              );
            }
            return task.id;
          }),
    merge: values.merge,
    payloadsOnly: values["payloads-only"],
    timeoutMs: seconds * 1000,
  };
}

/** The binary `CODEMAP_BIN` names: what `--version` prints and the SHA-256 of its bytes. */
function codemapBinary(): CodemapBinary {
  return {
    version: execFileSync(CODEMAP_BIN, ["--version"], { encoding: "utf8" }).trim(),
    sha256: createHash("sha256").update(readFileSync(CODEMAP_BIN)).digest("hex"),
  };
}

function agentVersion(agent: AgentId): string {
  if (agent === "claude") {
    return `@anthropic-ai/claude-agent-sdk ${packageLock.packages["node_modules/@anthropic-ai/claude-agent-sdk"].version}`;
  }
  if (agent === "codex") {
    return `@openai/codex-sdk ${packageLock.packages["node_modules/@openai/codex-sdk"].version}`;
  }
  const bin = agent === "antigravity" ? "agy" : "hermes";
  const out = execFileSync(bin, ["--version"], { encoding: "utf8", timeout: 15_000 }).trim();
  const firstLine = out.split("\n")[0];
  if (firstLine === undefined || firstLine.length === 0) {
    throw new Error(`${bin} --version printed nothing`);
  }
  return firstLine;
}

function measureIndexedFiles(): number {
  const project: unknown = JSON.parse(
    execFileSync(CODEMAP_BIN, ["project", "--json"], { cwd: REACT_CORPUS, encoding: "utf8" }),
  );
  if (!validateProjectInfo(project)) {
    throw new Error(
      `codemap project --json fails its output schema: ${ajv2020.errorsText(validateProjectInfo.errors)}`,
    );
  }
  return Object.values(project.languages).reduce((sum, count) => sum + count, 0);
}

function measurePayloadBpe(): PayloadMetrics {
  console.log(
    "\n[1/4] Measuring exact BPE token counts on deterministic facebook/react payloads...",
  );
  const encO200k = getEncoding("o200k_base");
  const encCl100k = getEncoding("cl100k_base");

  const measure = (text: string) => ({
    bytes: Buffer.byteLength(text, "utf8"),
    tokensO200k: encO200k.encode(text, []).length,
    tokensCl100k: encCl100k.encode(text, []).length,
  });

  const grepPipelineLines = execFileSync("git", ["-C", REACT_CORPUS, "grep", "-n", "Pipeline"], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  });

  const editToolInput: FileEditInput = {
    file_path: join(REACT_CORPUS, PIPELINE_PATH),
    old_string: "a",
    new_string: "b",
  };
  const preToolPayload: PreToolUseHookInput = {
    hook_event_name: "PreToolUse",
    session_id: `bench-bpe-${String(process.pid)}`,
    transcript_path: "/tmp/bench-bpe-transcript",
    cwd: REACT_CORPUS,
    tool_name: "Edit",
    tool_use_id: "u1",
    tool_input: editToolInput,
  };
  const hookInput = JSON.stringify(preToolPayload);

  const hookOut = execFileSync(CODEMAP_BIN, ["hook", "pre-edit"], {
    cwd: REACT_CORPUS,
    input: hookInput,
    encoding: "utf8",
  });
  let hookCtx = hookOut;
  if (hookOut.trim().length > 0) {
    const hookParsed: unknown = JSON.parse(hookOut);
    if (!validateSyncHookOutput(hookParsed)) {
      throw new Error(
        `codemap hook pre-edit output fails SyncHookJSONOutput: ${ajv2020.errorsText(validateSyncHookOutput.errors)}`,
      );
    }
    const specific = hookParsed.hookSpecificOutput;
    if (specific?.hookEventName === "PreToolUse" && specific.additionalContext !== undefined) {
      hookCtx = specific.additionalContext;
    }
  }

  const brGrep = measure(grepPipelineLines);
  const brHook = measure(hookCtx);

  const tracked = execFileSync("git", ["-C", REACT_CORPUS, "ls-files"], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  }).split("\n");
  const pkgFiles = tracked.filter(
    (p) =>
      p.startsWith(`${COMPILER_SRC}/`) &&
      !p.includes("/__tests__/") &&
      (p.endsWith(".ts") || p.endsWith(".js")),
  );
  const pkgRawParts: string[] = [];
  for (const rel of pkgFiles) {
    pkgRawParts.push(readFileSync(join(REACT_CORPUS, rel), "utf8"));
  }
  const pmRaw = measure(pkgRawParts.join("\n"));

  const impactOut = execFileSync(CODEMAP_BIN, ["impact", PIPELINE_PATH], {
    cwd: REACT_CORPUS,
    encoding: "utf8",
  });
  const brImpact = measure(impactOut);

  const mapOut = execFileSync(
    CODEMAP_BIN,
    ["map", "--focus", COMPILER_SRC, "--limit", String(WIDGETS.hubs.limit), "--max-chars", "10000"],
    { cwd: REACT_CORPUS, encoding: "utf8" },
  );
  const pmCm = measure(mapOut);

  const grepEnv = execFileSync("git", ["-C", REACT_CORPUS, "grep", "-n", SYMBOL_QUERY], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  });
  const slGrep = measure(grepEnv);

  const symText = execFileSync(CODEMAP_BIN, ["symbols", SYMBOL_QUERY], {
    cwd: REACT_CORPUS,
    encoding: "utf8",
  });
  const symJson: unknown = JSON.parse(
    execFileSync(CODEMAP_BIN, ["symbols", SYMBOL_QUERY, "--json"], {
      cwd: REACT_CORPUS,
      encoding: "utf8",
    }),
  );
  if (!validateSymbolSearch(symJson)) {
    throw new Error(
      `codemap symbols --json fails its output schema: ${ajv2020.errorsText(validateSymbolSearch.errors)}`,
    );
  }
  const slCm = measure(symText);

  const parsed: PayloadMetrics = {
    tokenizer: "tiktoken o200k_base (and cl100k_base)",
    blast_radius: {
      default_bytes: brGrep.bytes,
      default_tokens_o200k: brGrep.tokensO200k,
      default_tokens_cl100k: brGrep.tokensCl100k,
      codemap_bytes: brHook.bytes,
      codemap_tokens_o200k: brHook.tokensO200k,
      codemap_tokens_cl100k: brHook.tokensCl100k,
      codemap_impact_bytes: brImpact.bytes,
      codemap_impact_tokens_o200k: brImpact.tokensO200k,
      codemap_impact_tokens_cl100k: brImpact.tokensCl100k,
    },
    package_map: {
      file_count: pkgFiles.length,
      default_bytes: pmRaw.bytes,
      default_tokens_o200k: pmRaw.tokensO200k,
      default_tokens_cl100k: pmRaw.tokensCl100k,
      codemap_bytes: pmCm.bytes,
      codemap_tokens_o200k: pmCm.tokensO200k,
      codemap_tokens_cl100k: pmCm.tokensCl100k,
    },
    symbol_lookup: {
      default_lines: grepEnv.split("\n").filter((l) => l.length > 0).length,
      default_bytes: slGrep.bytes,
      default_tokens_o200k: slGrep.tokensO200k,
      default_tokens_cl100k: slGrep.tokensCl100k,
      codemap_decls: symJson.total_hits,
      codemap_bytes: slCm.bytes,
      codemap_tokens_o200k: slCm.tokensO200k,
      codemap_tokens_cl100k: slCm.tokensCl100k,
    },
  };

  console.log(
    "   Blast Radius:",
    `${String(parsed.blast_radius.default_tokens_o200k)} tok (${String(parsed.blast_radius.default_bytes)} B) vs ${String(parsed.blast_radius.codemap_tokens_o200k)} tok (${String(parsed.blast_radius.codemap_bytes)} B)`,
  );
  console.log(
    "   Package Map: ",
    `${String(parsed.package_map.default_tokens_o200k)} tok (${String(parsed.package_map.default_bytes)} B) vs ${String(parsed.package_map.codemap_tokens_o200k)} tok (${String(parsed.package_map.codemap_bytes)} B)`,
  );
  console.log(
    "   Symbol Lookup:",
    `${String(parsed.symbol_lookup.default_tokens_o200k)} tok (${String(parsed.symbol_lookup.default_bytes)} B) vs ${String(parsed.symbol_lookup.codemap_tokens_o200k)} tok (${String(parsed.symbol_lookup.codemap_bytes)} B)`,
  );
  return parsed;
}

let savedGitExclude: string | null = null;

let trackedCache: string[] | null = null;

/** The corpus's tracked files, which decide whether a partial path names one file. */
function trackedFiles(): string[] {
  trackedCache ??= execFileSync("git", ["-C", REACT_CORPUS, "ls-files", "-z"], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  })
    .split("\0")
    .filter((p) => p.length > 0);
  return trackedCache;
}

/** A graded list: how many of its files the answer names, out of how many. */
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

/** The share of every listed file that the answer names, in percent. */
function recallPct(...lists: Found[]): number {
  const hits = lists.reduce((sum, list) => sum + list.hits, 0);
  const of = lists.reduce((sum, list) => sum + list.of, 0);
  return Number(((hits / of) * 100).toFixed(1));
}

/**
 * Grades an answer by file-path recall: the share of the oracle's files for the task that the
 * answer names unambiguously. A count the task asks for is reported in `accuracy_detail` and does
 * not enter the recall.
 */
function gradeAnswer(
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

function setupWorktrees(): void {
  console.log("\n[2/4] Setting up isolated baseline worktree...");
  cleanupWorktrees();
  mkdirSync(BENCH_TMP, { recursive: true });

  execFileSync(
    "git",
    ["-C", REACT_CORPUS, "worktree", "add", "--detach", BASELINE_DIR, REACT_COMMIT],
    { stdio: "pipe" },
  );

  rmSync(join(BASELINE_DIR, ".codemap.toml"), { force: true });
  rmSync(join(BASELINE_DIR, ".codemap"), { recursive: true, force: true });

  const excludePath = join(REACT_CORPUS, ".git", "info", "exclude");
  savedGitExclude = existsSync(excludePath) ? readFileSync(excludePath, "utf8") : "";
  const extraExcludes = [".codex/", ".gemini/"].filter(
    (entry) => !savedGitExclude?.includes(entry),
  );
  if (extraExcludes.length > 0) {
    writeFileSync(excludePath, `${savedGitExclude.trimEnd()}\n${extraExcludes.join("\n")}\n`);
  }

  console.log(
    `   ✓ Grading by ${GRADED_AGAINST}: ${String(groundTruth.totalDependents)} dependents, ${String(groundTruth.tests.length)} tests, top-5 hubs (${groundTruth.top5Hubs.join(", ")}), ${String(groundTruth.envDecls)} ${SYMBOL_QUERY} decls`,
  );

  // Stage canonical Codex workspace skill and canonical Antigravity workspace plugin (zero .agents/, zero hooks.json)
  const codexSkillDir = join(CODEMAP_DIR, ".codex", "skills", "ast-codemap");
  mkdirSync(codexSkillDir, { recursive: true });
  cpSync(join(REPO_ROOT, "skills", "ast-codemap", "SKILL.md"), join(codexSkillDir, "SKILL.md"));

  const agyPluginDir = join(CODEMAP_DIR, ".gemini", "plugins", "ast-codemap");
  mkdirSync(agyPluginDir, { recursive: true });
  cpSync(join(REPO_ROOT, "antigravity", "ast-codemap"), agyPluginDir, { recursive: true });
  cpSync(CODEMAP_BIN, join(agyPluginDir, "scripts", "codemap-bin"));

  console.log(`   Baseline worktree: ${BASELINE_DIR}`);
  console.log(`   Codemap corpus:    ${CODEMAP_DIR}`);
}

function cleanupWorktrees(): void {
  if (existsSync(BASELINE_DIR)) {
    execFileSync("git", ["-C", REACT_CORPUS, "worktree", "remove", "--force", BASELINE_DIR], {
      stdio: "pipe",
    });
  }
  execFileSync("git", ["-C", REACT_CORPUS, "worktree", "prune"], { stdio: "pipe" });
  rmSync(BENCH_TMP, { recursive: true, force: true });
  rmSync(join(REACT_CORPUS, ".codex"), { recursive: true, force: true });
  rmSync(join(REACT_CORPUS, ".gemini"), { recursive: true, force: true });
  if (savedGitExclude !== null) {
    writeFileSync(join(REACT_CORPUS, ".git", "info", "exclude"), savedGitExclude);
    savedGitExclude = null;
  }
}

async function runClaude(task: BenchTask, mode: RunMode, timeoutMs: number): Promise<RunMetrics> {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  // Without this, the account's claude.ai connectors connect after the first model call and,
  // with tool search off, put every connector tool definition into the next request.
  const env: NodeJS.ProcessEnv = { ...process.env, ENABLE_CLAUDEAI_MCP_SERVERS: "false" };
  if (mode === "codemap") {
    env["ENABLE_TOOL_SEARCH"] = "false";
    env["CODEMAP_PROJECT_DIR"] = CODEMAP_DIR;
    // The plugin folder holds no Cargo.toml, so its launcher runs the version-matched `codemap`
    // on PATH: the binary this run measures.
    env["PATH"] = `${dirname(CODEMAP_BIN)}:${process.env["PATH"] ?? ""}`;
  }

  const abortController = new AbortController();
  const timer = setTimeout(() => {
    abortController.abort();
  }, timeoutMs);
  let result: SDKResultMessage | null = null;
  let mainModel: string | undefined;
  let toolCalls = 0;
  let codemapCalls = 0;
  const steps = new Map<string, RunStep>();
  const startedAt = performance.now();
  try {
    for await (const message of query({
      prompt: task.prompt,
      options: {
        abortController,
        cwd,
        env,
        settingSources: [],
        persistSession: false,
        permissionMode: "plan",
        disallowedTools: [
          "Bash",
          "Write",
          "Edit",
          "NotebookEdit",
          "WebFetch",
          "WebSearch",
          "Agent",
          "Task",
        ],
        extraArgs: { "disable-slash-commands": null },
        ...(mode === "codemap"
          ? { plugins: [{ type: "local", path: join(REPO_ROOT, "claude", "ast-codemap") }] }
          : { strictMcpConfig: true }),
      },
    })) {
      if (message.type === "result") {
        result = message;
      } else if (message.type === "system" && message.subtype === "init") {
        mainModel = message.model;
      } else if (message.type === "assistant") {
        const usage = message.message.usage;
        if (usage.cache_creation_input_tokens === null || usage.cache_read_input_tokens === null) {
          throw new Error(
            `claude [${mode}/${task.id}] message ${message.message.id} reports no cache usage`,
          );
        }
        let step = steps.get(message.message.id);
        if (step === undefined) {
          step = {
            elapsed_ms: Math.round(performance.now() - startedAt),
            tools: [],
            input_tokens: usage.input_tokens,
            cache_creation_input_tokens: usage.cache_creation_input_tokens,
            cache_read_input_tokens: usage.cache_read_input_tokens,
          };
          steps.set(message.message.id, step);
        }
        for (const block of message.message.content) {
          if (block.type === "tool_use") {
            step.tools.push(block.name);
            toolCalls += 1;
            if (block.name.includes("codemap")) {
              codemapCalls += 1;
            }
          }
        }
      }
    }
  } finally {
    clearTimeout(timer);
  }
  if (!result) {
    throw new Error(`claude [${mode}/${task.id}] produced no result message`);
  }
  // A run that did not answer is a failure, not a graded answer.
  if (result.subtype !== "success") {
    throw new Error(
      `claude [${mode}/${task.id}] ended ${result.subtype}: ${result.errors.join("; ")}`,
    );
  }
  if (mainModel === undefined) {
    throw new Error(`claude [${mode}/${task.id}] sent no init message naming its model`);
  }

  // `result.usage` covers the main loop only; `modelUsage` covers every model call the run made
  // (`sdk.d.ts`: "Prefer modelUsage for token/cost accounting").
  const usages: ModelUsage[] = Object.values(result.modelUsage);
  const sum = (pick: (usage: ModelUsage) => number): number =>
    usages.reduce((total, usage) => total + pick(usage), 0);
  const freshInput =
    sum((usage) => usage.inputTokens) + sum((usage) => usage.cacheCreationInputTokens);
  const cacheRead = sum((usage) => usage.cacheReadInputTokens);
  const outputTokens = sum((usage) => usage.outputTokens);
  const totalTokens = freshInput + cacheRead + outputTokens;
  const freshTokens = freshInput + outputTokens;
  const fullAnswer = result.result;
  const grade = gradeAnswer(task.id, fullAnswer);

  return {
    agent: "claude",
    mode,
    task: task.id,
    model: mainModel,
    models: Object.keys(result.modelUsage).toSorted(),
    total_tokens: totalTokens,
    fresh_tokens: freshTokens,
    fresh_input_tokens: freshInput,
    cached_input_tokens: cacheRead,
    output_tokens: outputTokens,
    turns: result.num_turns,
    tool_calls: toolCalls,
    codemap_tool_calls: codemapCalls,
    steps: [...steps.values()],
    // Wall time on the same clock as the steps and the other runners.
    duration_ms: Math.round(performance.now() - startedAt),
    cost_usd: Number(result.total_cost_usd.toFixed(4)),
    ...grade,
    answer: fullAnswer,
    answer_preview: fullAnswer.slice(0, 260),
  };
}

async function runCodex(task: BenchTask, mode: RunMode, timeoutMs: number): Promise<RunMetrics> {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  const codex = new Codex(
    mode === "codemap"
      ? {
          config: {
            mcp_servers: {
              codemap: {
                command: CODEMAP_BIN,
                args: ["mcp"],
                env: { CODEMAP_PROJECT_DIR: CODEMAP_DIR },
              },
            },
          },
        }
      : {},
  );
  const thread = codex.startThread({ sandboxMode: "read-only", workingDirectory: cwd });

  let totalInputAll = 0;
  let cachedInput = 0;
  let outputTokens = 0;
  let turns = 0;
  let toolCalls = 0;
  let codemapCalls = 0;
  let lastMessage = "";

  const startedAt = performance.now();
  const streamed = await thread.runStreamed(task.prompt, {
    signal: AbortSignal.timeout(timeoutMs),
  });
  for await (const ev of streamed.events) {
    if (ev.type === "turn.completed") {
      turns += 1;
      totalInputAll += ev.usage.input_tokens;
      cachedInput += ev.usage.cached_input_tokens;
      outputTokens += ev.usage.output_tokens;
    } else if (ev.type === "turn.failed") {
      throw new Error(`codex [${mode}/${task.id}] turn failed: ${ev.error.message}`);
    } else if (ev.type === "error") {
      throw new Error(`codex [${mode}/${task.id}] stream error: ${ev.message}`);
    } else if (ev.type === "item.completed") {
      const item = ev.item;
      if (item.type === "command_execution") {
        toolCalls += 1;
      } else if (item.type === "mcp_tool_call") {
        toolCalls += 1;
        if (item.server.includes("codemap") || item.tool.includes("codemap")) {
          codemapCalls += 1;
        }
      } else if (item.type === "agent_message") {
        lastMessage = item.text;
      }
    }
  }
  const durationMs = Math.round(performance.now() - startedAt);

  if (cachedInput > totalInputAll) {
    throw new Error(
      `codex [${mode}/${task.id}] reported ${String(cachedInput)} cached of ${String(totalInputAll)} input tokens`,
    );
  }
  if (lastMessage.length === 0) {
    throw new Error(`codex [${mode}/${task.id}] completed without an agent message`);
  }
  const freshInput = totalInputAll - cachedInput;
  const totalTokens = totalInputAll + outputTokens;
  const freshTokens = freshInput + outputTokens;
  const grade = gradeAnswer(task.id, lastMessage);

  return {
    agent: "codex",
    mode,
    task: task.id,
    total_tokens: totalTokens,
    fresh_tokens: freshTokens,
    fresh_input_tokens: freshInput,
    cached_input_tokens: cachedInput,
    output_tokens: outputTokens,
    turns,
    tool_calls: toolCalls,
    codemap_tool_calls: codemapCalls,
    duration_ms: durationMs,
    ...grade,
    answer: lastMessage,
    answer_preview: lastMessage.slice(0, 260),
  };
}

async function runAntigravity(
  task: BenchTask,
  mode: RunMode,
  timeoutMs: number,
): Promise<RunMetrics> {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;

  const env: NodeJS.ProcessEnv = { ...process.env };
  if (mode === "codemap") {
    env["CODEMAP_PROJECT_DIR"] = CODEMAP_DIR;
  }
  // execFile rejects on a non-zero exit or on the timeout, with stdout and stderr on the error.
  const startedAt = performance.now();
  const { stdout } = await promisify(execFile)(
    "agy",
    [
      "-p",
      task.prompt,
      "--sandbox",
      "--output-format",
      "stream-json",
      "--print-timeout",
      `${String(Math.ceil(timeoutMs / 1000))}s`,
    ],
    { cwd, env, timeout: timeoutMs, maxBuffer: MAX_OUTPUT_BYTES },
  );
  const durationMs = Math.round(performance.now() - startedAt);

  let result: AgyPrintResult | undefined;
  let model: string | undefined;
  let turns = 0;
  let toolCalls = 0;
  let codemapCalls = 0;
  let spillovers = 0;
  for (const line of stdout.split("\n")) {
    if (line.length > 0) {
      const event: unknown = JSON.parse(line);
      if (!validateAgyStreamEvent(event)) {
        throw new Error(
          `agy [${mode}/${task.id}] stream event differs from headless.md: ${ajv2020.errorsText(validateAgyStreamEvent.errors)}`,
        );
      }
      if (event.init !== undefined) {
        model = event.init.model;
      }
      const step = event.step_update;
      if (step !== undefined && step.state === "DONE") {
        if (step.step_type === "agent_response") {
          turns += 1;
        }
        if (step.step_type === "tool" && step.tool_info !== undefined) {
          toolCalls += 1;
          if (step.tool_info.name.toLowerCase().includes("codemap")) {
            codemapCalls += 1;
          }
          if (step.tool_info.output?.includes("The output was large and was saved to:") === true) {
            spillovers += 1;
          }
        }
      }
      if (event.result !== undefined) {
        result = event.result;
      }
    }
  }
  if (result === undefined) {
    throw new Error(`agy [${mode}/${task.id}] stream ended without a result event`);
  }
  if (result.status !== "SUCCESS") {
    throw new Error(`agy [${mode}/${task.id}] ended ${result.status}: ${result.error ?? ""}`);
  }
  const convId = result.conversation_id;
  const fullAnswer = result.response;
  // In every envelope of headless.md, `total_tokens` is `input_tokens + output_tokens`: the cache
  // reads are part of `input_tokens`, and the thinking tokens part of `output_tokens`.
  const usage = result.usage;
  if (
    usage.total_tokens !== usage.input_tokens + usage.output_tokens ||
    usage.cache_read_tokens > usage.input_tokens
  ) {
    throw new Error(
      `agy [${mode}/${task.id}] usage ${JSON.stringify(usage)} breaks headless.md's total = input + output with cache reads inside input`,
    );
  }
  const cachedInput = usage.cache_read_tokens;
  const outputTokens = usage.output_tokens;
  const freshInput = usage.input_tokens - cachedInput;
  const totalTokens = usage.total_tokens;
  const freshTokens = freshInput + outputTokens;
  const grade = gradeAnswer(task.id, fullAnswer);

  return {
    agent: "antigravity",
    mode,
    task: task.id,
    model,
    conversation_id: convId,
    total_tokens: totalTokens,
    fresh_tokens: freshTokens,
    fresh_input_tokens: freshInput,
    cached_input_tokens: cachedInput,
    output_tokens: outputTokens,
    turns,
    tool_calls: toolCalls,
    codemap_tool_calls: codemapCalls,
    spillovers,
    duration_ms: durationMs,
    ...grade,
    answer: fullAnswer,
    answer_preview: fullAnswer.slice(0, 260),
  };
}

interface HermesModel {
  provider: string;
  model: string;
}

/**
 * `--safe-mode` implies `--ignore-user-config`, so no profile model applies; Hermes then exits with
 * "read no profile default: pass --model explicitly". The default run therefore passes the
 * provider and model the codemap run of the same task reported.
 */
async function runHermes(
  task: BenchTask,
  mode: RunMode,
  timeoutMs: number,
  pinned: HermesModel | null,
): Promise<RunMetrics> {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  const usageFile = join(BENCH_TMP, `hermes-${mode}-${task.id}-${String(Date.now())}.json`);
  const env: NodeJS.ProcessEnv = {
    ...process.env,
    PATH: `${dirname(CODEMAP_BIN)}:${process.env["PATH"] ?? ""}`,
  };
  if (mode === "codemap") {
    env["CODEMAP_PROJECT_DIR"] = CODEMAP_DIR;
  } else {
    env["CODEMAP_PROJECT_DIR"] = "";
  }

  const prompt =
    mode === "codemap"
      ? `${task.prompt} (Target repository path for codemap MCP \`repo\` argument: \`${CODEMAP_DIR}\`.)`
      : task.prompt;

  const args = ["-z", prompt, "--usage-file", usageFile, "--in", cwd];
  if (mode === "default") {
    if (pinned === null) {
      throw new Error(
        `hermes [default/${task.id}] needs the provider and model of the codemap run`,
      );
    }
    // `--safe-mode` disables every plugin and MCP server; Hermes has no flag that subtracts toolsets.
    args.unshift("--safe-mode", "--provider", pinned.provider, "--model", pinned.model);
  }

  const startedAt = performance.now();
  const { stdout } = await promisify(execFile)("hermes", args, {
    cwd,
    env,
    timeout: timeoutMs,
    maxBuffer: MAX_OUTPUT_BYTES,
  });
  const durationMs = Math.round(performance.now() - startedAt);
  if (!existsSync(usageFile)) {
    throw new Error(`hermes [${mode}/${task.id}] wrote no usage file at ${usageFile}`);
  }

  const report: unknown = JSON.parse(readFileSync(usageFile, "utf8"));
  if (!validateHermesUsage(report)) {
    throw new Error(
      `hermes [${mode}/${task.id}] usage file differs from its declared keys: ${ajv2020.errorsText(validateHermesUsage.errors)}`,
    );
  }
  if (report.failed || !report.completed) {
    throw new Error(
      `hermes [${mode}/${task.id}] did not complete: ${report.turn_exit_reason} (failed=${String(report.failed)}, interrupted=${String(report.interrupted)})`,
    );
  }
  // The main-loop keys exclude auxiliary calls (title generation, compression, ...); Hermes adds
  // them in `auxiliary` and bills on `total_including_auxiliary` (`hermes_cli/oneshot.py`).
  const aux = report.auxiliary;
  const cachedInput = report.cache_read_tokens + (aux?.cache_read_tokens ?? 0);
  const outputTokens = report.output_tokens + (aux?.output_tokens ?? 0);
  const freshInput =
    report.input_tokens +
    report.cache_write_tokens +
    (aux?.input_tokens ?? 0) +
    (aux?.cache_write_tokens ?? 0);
  const totalTokens = freshInput + cachedInput + outputTokens;
  const freshTokens = freshInput + outputTokens;
  const costUsd = report.total_including_auxiliary?.estimated_cost_usd ?? report.estimated_cost_usd;
  const fullAnswer = stdout.trim();
  const grade = gradeAnswer(task.id, fullAnswer);

  return {
    agent: "hermes",
    mode,
    task: task.id,
    model: report.model,
    provider: report.provider,
    total_tokens: totalTokens,
    fresh_tokens: freshTokens,
    fresh_input_tokens: freshInput,
    cached_input_tokens: cachedInput,
    output_tokens: outputTokens,
    turns: report.api_calls,
    duration_ms: durationMs,
    cost_usd: Number(costUsd.toFixed(4)),
    ...grade,
    answer: fullAnswer,
    answer_preview: fullAnswer.slice(0, 260),
  };
}

async function runWithRetry(
  fn: () => Promise<RunMetrics>,
  label: string,
  attempt = 1,
): Promise<RunMetrics> {
  try {
    const r = await fn();
    const cmNote =
      typeof r.codemap_tool_calls === "number" ? `, cm_tools=${String(r.codemap_tool_calls)}` : "";
    const spillNote = typeof r.spillovers === "number" ? `, spill=${String(r.spillovers)}` : "";
    const recNote =
      typeof r.recall_pct === "number"
        ? `, recall=${String(r.recall_pct)}% (${r.accuracy_detail})`
        : "";
    console.log(
      `   ✓ ${label}: total=${r.total_tokens.toLocaleString()} tok, fresh=${r.fresh_tokens.toLocaleString()} tok, turns=${String(r.turns)}${cmNote}${spillNote}, ${(r.duration_ms / 1000).toFixed(1)}s${recNote} (${r.model})`,
    );
    return r;
  } catch (err: unknown) {
    const message = err instanceof Error ? err.message : String(err);
    if (attempt >= 2) {
      console.error(`   ✗ ${label} failed on attempt ${String(attempt)}: ${message}`);
      throw err;
    }
    console.warn(`   ! ${label} attempt 1 failed (${message.slice(0, 140)}), retrying once...`);
    return runWithRetry(fn, label, attempt + 1);
  }
}

/**
 * Runs `fn` on each item after the previous one finished. Agent runs are paid and share each
 * account's rate limit, so they never overlap; Oxlint's `no-await-in-loop` (the `perf` category)
 * refuses an `await` in a loop body and offers no form for intended sequencing.
 */
async function runSequential<T>(
  items: T[],
  fn: (item: T) => Promise<void>,
  idx = 0,
): Promise<void> {
  const item = items[idx];
  if (item === undefined) return;
  await fn(item);
  return runSequential(items, fn, idx + 1);
}

/** One run of `task` in `mode` by `agent`. */
function runOnce(
  agent: AgentId,
  task: BenchTask,
  mode: RunMode,
  timeoutMs: number,
  pinned: HermesModel | null,
): Promise<RunMetrics> {
  if (agent === "claude") return runClaude(task, mode, timeoutMs);
  if (agent === "codex") return runCodex(task, mode, timeoutMs);
  if (agent === "antigravity") return runAntigravity(task, mode, timeoutMs);
  if (agent === "hermes") return runHermes(task, mode, timeoutMs, pinned);
  throw new Error(`No runner for agent ${String(agent)}`);
}

/**
 * Runs `task` in both modes for `agent`, storing each run with the binary a codemap run served and
 * writing a checkpoint after it. Hermes runs codemap first, because its default run pins the
 * provider and model the codemap run reported.
 */
async function runAgentTask(
  agent: AgentId,
  task: BenchTask,
  timeoutMs: number,
  progress: BenchProgress,
): Promise<void> {
  const modes: RunMode[] = agent === "hermes" ? ["codemap", "default"] : ["default", "codemap"];
  let pinned: HermesModel | null = null;
  await runSequential(modes, async (mode) => {
    const run = await runWithRetry(
      () => runOnce(agent, task, mode, timeoutMs, pinned),
      `${agent} / ${mode} / ${task.id}`,
    );
    agentRuns(progress.results, agent)[mode].set(
      task.id,
      mode === "codemap" ? { ...run, codemap: progress.codemap } : run,
    );
    await persistCheckpoint(progress);
    if (agent === "hermes" && mode === "codemap") {
      if (run.provider === undefined || run.model === undefined) {
        throw new Error(`hermes / codemap / ${task.id} reported no provider or model`);
      }
      pinned = { provider: run.provider, model: run.model };
    }
  });
}

/**
 * The agent's summary. `stored` is its entry in the report a `--merge` started from: its `note`
 * stays, and so does the `quota_limited` mark of each task whose runs this invocation kept.
 */
function summarizeAgent(
  agentId: AgentId,
  version: string,
  taskRuns: AgentTaskRuns,
  stored: AgentBenchSummary | undefined,
): AgentBenchSummary {
  const byTask: AgentTasks = {};
  let defTotal = 0;
  let cmTotal = 0;
  let defFresh = 0;
  let cmFresh = 0;
  let defTurns = 0;
  let cmTurns = 0;
  let defMs = 0;
  let cmMs = 0;
  let defRecallSum = 0;
  let cmRecallSum = 0;
  let recallCount = 0;
  let completedTaskCount = 0;
  let model: string | undefined;

  for (const t of TASKS) {
    const d = taskRuns.default.get(t.id);
    const c = taskRuns.codemap.get(t.id);
    if (!d && !c) continue;
    model = c?.model ?? d?.model ?? model;
    // The runs this invocation kept are the stored objects themselves.
    const storedComparison = stored?.tasks[t.id];
    const kept =
      storedComparison !== undefined &&
      (d ?? null) === storedComparison.default &&
      (c ?? null) === storedComparison.codemap;
    const quotaLimited = kept ? storedComparison.quota_limited : undefined;
    if (d && c) {
      if (
        d.total_tokens === 0 ||
        c.total_tokens === 0 ||
        d.fresh_tokens === 0 ||
        c.fresh_tokens === 0
      ) {
        throw new Error(`${agentId} / ${t.id}: a run recorded zero tokens`);
      }
      completedTaskCount += 1;
      defTotal += d.total_tokens;
      cmTotal += c.total_tokens;
      defFresh += d.fresh_tokens;
      cmFresh += c.fresh_tokens;
      defTurns += d.turns;
      cmTurns += c.turns;
      defMs += d.duration_ms;
      cmMs += c.duration_ms;
      // Averaged only over runs this grader graded, so no average mixes two definitions.
      if (
        typeof d.recall_pct === "number" &&
        typeof c.recall_pct === "number" &&
        d.graded_against === GRADED_AGAINST &&
        c.graded_against === GRADED_AGAINST
      ) {
        defRecallSum += d.recall_pct;
        cmRecallSum += c.recall_pct;
        recallCount += 1;
      }
      byTask[t.id] = {
        default: d,
        codemap: c,
        quota_limited: quotaLimited,
        total_reduction_pct: Number(
          (((d.total_tokens - c.total_tokens) / d.total_tokens) * 100).toFixed(1),
        ),
        total_ratio: Number((d.total_tokens / c.total_tokens).toFixed(2)),
        fresh_reduction_pct: Number(
          (((d.fresh_tokens - c.fresh_tokens) / d.fresh_tokens) * 100).toFixed(1),
        ),
        fresh_ratio: Number((d.fresh_tokens / c.fresh_tokens).toFixed(2)),
      };
    } else {
      byTask[t.id] = { default: d ?? null, codemap: c ?? null, quota_limited: quotaLimited };
    }
  }

  const meta = AGENT_META.find((candidate) => candidate.id === agentId);
  if (meta === undefined) {
    throw new Error(`No metadata for agent ${agentId}`);
  }
  if (completedTaskCount > 0 && (defTotal === 0 || cmTotal === 0)) {
    throw new Error(`${agentId}: completed tasks recorded zero tokens`);
  }
  return {
    ...meta,
    cli_version: version,
    model,
    completed_task_count: completedTaskCount,
    note: stored?.note,
    aggregate: {
      default_total_tokens: defTotal,
      codemap_total_tokens: cmTotal,
      total_reduction_pct: Number((((defTotal - cmTotal) / defTotal) * 100).toFixed(1)),
      total_ratio: Number((defTotal / cmTotal).toFixed(2)),
      default_fresh_tokens: defFresh,
      codemap_fresh_tokens: cmFresh,
      fresh_reduction_pct: Number((((defFresh - cmFresh) / defFresh) * 100).toFixed(1)),
      fresh_ratio: Number((defFresh / cmFresh).toFixed(2)),
      default_turns: defTurns,
      codemap_turns: cmTurns,
      default_duration_ms: defMs,
      codemap_duration_ms: cmMs,
      ...(recallCount > 0
        ? {
            default_avg_recall_pct: Number((defRecallSum / recallCount).toFixed(1)),
            codemap_avg_recall_pct: Number((cmRecallSum / recallCount).toFixed(1)),
          }
        : {}),
    },
    tasks: byTask,
  };
}

/** What a benchmark run has measured so far; each checkpoint writes it to the report. */
interface BenchProgress {
  existingAgents: BenchAgents;
  payloads: PayloadMetrics;
  indexedFiles: number;
  codemap: CodemapBinary;
  versions: Map<AgentId, string>;
  results: Map<AgentId, AgentTaskRuns>;
  selectedAgents: AgentId[];
}

async function persistCheckpoint({
  existingAgents,
  payloads,
  indexedFiles,
  codemap,
  versions,
  results,
  selectedAgents,
}: BenchProgress): Promise<BenchReport> {
  const agentsMap: BenchAgents = { ...existingAgents };
  for (const a of selectedAgents) {
    const r = agentRuns(results, a);
    if (r.default.size > 0 || r.codemap.size > 0) {
      const version = versions.get(a);
      if (version === undefined) {
        throw new Error(`No version recorded for ${a}`);
      }
      agentsMap[a] = summarizeAgent(a, version, r, existingAgents[a]);
    }
  }
  const orderedAgents: BenchAgents = {};
  for (const id of ALL_AGENTS) {
    const entry = agentsMap[id];
    if (entry !== undefined) {
      orderedAgents[id] = entry;
    }
  }

  const output: BenchReport = {
    generated_at: new Date().toISOString(),
    corpus: {
      repo: REACT_REPO,
      commit: REACT_COMMIT,
      indexed_files: indexedFiles,
    },
    codemap,
    tasks: TASKS.map(({ id, label, short }) => ({ id, label, short })),
    payloads,
    agents: orderedAgents,
  };
  mkdirSync(join(REPO_ROOT, "docs", "_generated"), { recursive: true });
  // Generated files are formatted by oxfmt, the repository's formatter.
  const formatted = await format(OUT_FILE, JSON.stringify(output));
  if (formatted.errors.length > 0) {
    throw new Error(`oxfmt could not format ${OUT_FILE}: ${JSON.stringify(formatted.errors)}`);
  }
  writeFileSync(OUT_FILE, formatted.code);
  return output;
}

async function main(): Promise<void> {
  const opts = readOptions(process.argv.slice(2));
  if (!existsSync(CODEMAP_BIN)) {
    throw new Error(`Missing release binary at ${CODEMAP_BIN}. Run: cargo build --release`);
  }
  if (!existsSync(join(REACT_CORPUS, ".git"))) {
    throw new Error(
      `Missing React corpus at ${REACT_CORPUS}. Run: cargo run --release --example agent_vs_codemap`,
    );
  }
  const corpusHead = execFileSync("git", ["-C", REACT_CORPUS, "rev-parse", "HEAD"], {
    encoding: "utf8",
  }).trim();
  if (corpusHead !== REACT_COMMIT) {
    throw new Error(
      `${REACT_CORPUS} is at ${corpusHead}, not the measured corpus commit ${REACT_COMMIT}`,
    );
  }
  const codemap = codemapBinary();

  let existingAgents: BenchAgents = {};
  if (opts.merge && existsSync(OUT_FILE)) {
    const existing: unknown = JSON.parse(readFileSync(OUT_FILE, "utf8"));
    if (!validateBenchReport(existing)) {
      throw new Error(
        `${OUT_FILE} fails its schema: ${ajv2020.errorsText(validateBenchReport.errors)}`,
      );
    }
    existingAgents = existing.agents;
  }

  const payloads = measurePayloadBpe();
  const indexedFiles = measureIndexedFiles();
  if (opts.payloadsOnly) {
    if (opts.merge) {
      await persistCheckpoint({
        existingAgents,
        payloads,
        indexedFiles,
        codemap,
        versions: new Map(),
        results: new Map(),
        selectedAgents: [],
      });
      console.log(`\nWrote measured payloads to ${OUT_FILE}; agent entries unchanged.`);
    }
    console.log("\nPayloads-only mode complete.");
    return;
  }

  const selectedAgents = opts.only ?? ALL_AGENTS;
  const selectedTasks = opts.tasks ? TASKS.filter((t) => opts.tasks?.includes(t.id)) : TASKS;

  const versions = new Map<AgentId, string>(
    selectedAgents.map((agent) => [agent, agentVersion(agent)]),
  );

  const results = new Map<AgentId, AgentTaskRuns>(
    ALL_AGENTS.map((agent) => [agent, { default: new Map(), codemap: new Map() }]),
  );
  // With --merge, a rerun replaces only the tasks it runs: every stored run seeds the agent's results.
  for (const agent of selectedAgents) {
    const stored = existingAgents[agent];
    if (stored !== undefined) {
      for (const task of TASKS) {
        const comparison = stored.tasks[task.id];
        if (comparison?.default) {
          agentRuns(results, agent).default.set(task.id, comparison.default);
        }
        if (comparison?.codemap) {
          agentRuns(results, agent).codemap.set(task.id, comparison.codemap);
        }
      }
    }
  }

  // `versions` and `results` are filled in place as the runs finish, so each checkpoint writes them.
  const progress: BenchProgress = {
    existingAgents,
    payloads,
    indexedFiles,
    codemap,
    versions,
    results,
    selectedAgents,
  };

  let hermesInstalled = false;
  setupWorktrees();
  const failures: { agent: AgentId; error: string }[] = [];
  try {
    console.log(
      `\n[3/4] Running headless benchmarks across [${selectedAgents.join(", ")}] on ${String(selectedTasks.length)} tasks...`,
    );

    await runSequential(selectedAgents, async (agent) => {
      try {
        if (agent === "hermes") {
          execFileSync("hermes", ["gateway", "ensure"], { stdio: "pipe", timeout: 30_000 });
          // `#<path>` installs, and scans, only that subdirectory (Hermes
          // `hermes_cli/plugins_cmd.py`, `_resolve_git_url`).
          execFileSync(
            "hermes",
            ["plugins", "install", "--enable", `file://${REPO_ROOT}#hermes/ast-codemap`],
            { stdio: "pipe", timeout: 60_000 },
          );
          hermesInstalled = true;
          execFileSync("hermes", ["gateway", "restart"], { stdio: "pipe", timeout: 30_000 });
        }
        await runSequential(selectedTasks, (task) =>
          runAgentTask(agent, task, opts.timeoutMs, progress),
        );
      } catch (err: unknown) {
        failures.push({ agent, error: err instanceof Error ? err.message : String(err) });
      }
    });
  } finally {
    try {
      if (hermesInstalled) {
        execFileSync("hermes", ["plugins", "remove", "ast-codemap"], {
          stdio: "pipe",
          timeout: 30_000,
        });
        execFileSync("hermes", ["gateway", "restart"], { stdio: "pipe", timeout: 30_000 });
      }
    } finally {
      cleanupWorktrees();
    }
  }

  console.log("\n[4/4] Finalizing docs/_generated/headless-agent-benchmarks.json...");
  await persistCheckpoint(progress);
  console.log(`Saved ${OUT_FILE}`);
  if (failures.length > 0) {
    console.error("\nSome agent pipelines had failures:");
    for (const f of failures) console.error(`  - ${f.agent}: ${f.error}`);
    process.exit(1);
  }
}

main().catch((err: unknown) => {
  console.error("\nBenchmark failed:", err);
  process.exit(1);
});
