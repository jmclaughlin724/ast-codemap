#!/usr/bin/env oxnode

import { execFile, execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { basename, delimiter, dirname, extname, join, resolve } from "node:path";
import { parseArgs, promisify } from "node:util";
import { BUILTIN_TOOL_NAMES, query } from "@anthropic-ai/claude-agent-sdk";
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
  GRAFANA_CORPUS,
  MAX_OUTPUT_BYTES,
  REPO_ROOT,
  SOURCE_BIN,
  fileSha256,
  readOracleReport,
  readPluginVersion,
  readVisualWidgets,
} from "./generated-inputs.mts";
import { namesFile } from "./path-grading.mts";
import { EXPECTED_BENCH_AGENTS, EXPECTED_BENCH_TASKS, verifyFreshBenchmarks } from "./release.mts";
import {
  ajv2020,
  validateAgyPluginList,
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
  AgyPluginList,
  AgyPrintResult,
  AgyToolInfo,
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
import { runModes } from "./report-types.ts";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`Benchmark script must execute from a .mts module, got ${import.meta.filename}`);
}

let CODEMAP_BIN = SOURCE_BIN;
const WIDGETS = readVisualWidgets();
const CORPUS_REPO = WIDGETS.corpus.repo;
const CORPUS_COMMIT = WIDGETS.corpus.commit;
const HUB_FOCUS = WIDGETS.hubs.focus;
const TARGET_PATH = WIDGETS.blast_radius.path;
const TARGET_STEM = basename(TARGET_PATH, extname(TARGET_PATH));
const BENCH_TMP = join(REPO_ROOT, "target", "bench", "worktrees");
const BASELINE_DIR = join(BENCH_TMP, "grafana-baseline");
const benchRoot = process.env["CODEMAP_BENCH_ROOT"];
const CODEMAP_DIR = benchRoot === undefined ? GRAFANA_CORPUS : resolve(benchRoot, "grafana");
const OUT_FILE = join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json");
const firstSymbolQuery = WIDGETS.symbols[0]?.query;
if (firstSymbolQuery === undefined) {
  throw new Error("visual-widgets.json records no symbol query");
}
const SYMBOL_QUERY = firstSymbolQuery;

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
    prompt: `Determine the blast radius of editing \`${TARGET_PATH}\`: (1) total count of files that depend on it directly or transitively, (2) its direct importer file paths, and (3) all test suite files covering it directly or indirectly. ${TOOL_GUIDANCE} Reply concisely with the counts and file paths.`,
  },
  {
    id: "package_map",
    label: "Package Map",
    short: "02 Package Map",
    prompt: `Identify the top 5 most central architectural hub modules (highest import authority / most depended upon by other files) inside \`${HUB_FOCUS}\` and list 2–3 key exported symbols for each. ${TOOL_GUIDANCE} Reply concisely with repo-relative file paths.`,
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
const HERMES_BENCH_PROFILES: { [mode in RunMode]: string } = {
  default: "codemap-bench-default",
  codemap: "codemap-bench-codemap",
};
export const ANTIGRAVITY_ISOLATION_SETTINGS: string = JSON.stringify({
  permissions: {
    deny: [
      "mcp(ast-grep/*)",
      "mcp(oxcgen/*)",
      "mcp(oxcgen_oxcgen/*)",
      "mcp(zod/*)",
      "mcp(context7_context7/*)",
      "mcp(supabase_mcp/*)",
      "mcp(gemini-api_gemini-api-docs/*)",
      "mcp(google-developer-knowledge_knowledge/*)",
    ],
  },
});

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

interface GroundTruth {
  totalDependents: number;
  directImporters: string[];
  tests: string[];
  top5Hubs: string[];
  envDecls: number;
  envFiles: string[];
}

const oracle = readOracleReport();
if (
  oracle.corpus_commit !== CORPUS_COMMIT ||
  oracle.target !== TARGET_PATH ||
  oracle.hubs.focus !== HUB_FOCUS
) {
  throw new Error(
    `oracle-measurements.json measured ${oracle.target} and ${oracle.hubs.focus} at ${oracle.corpus_commit}, not ${TARGET_PATH} and ${HUB_FOCUS} at ${CORPUS_COMMIT}; run npm run bench:oracle`,
  );
}
const symbolOracle = oracle.symbols.find((lookup) => lookup.query === SYMBOL_QUERY);
if (symbolOracle === undefined) {
  throw new Error(`oracle-measurements.json measured no "${SYMBOL_QUERY}" symbol query`);
}
const GRADED_AGAINST = `file-path recall against the typescript ${oracle.typescript_version} oracle at ${oracle.corpus_commit}`;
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
      "timeout-sec": { type: "string", default: "720" },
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

export function codemapBinary(path: string, expected?: CodemapBinary): CodemapBinary {
  const sha256 = fileSha256(path);
  if (expected !== undefined && expected.sha256 !== sha256) {
    throw new Error("Benchmark executable digest changed");
  }
  const result = spawnSync(path, ["--version"], { encoding: "utf8" });
  if (result.error) throw result.error;
  const changed = fileSha256(path) !== sha256;
  if (changed || result.status !== 0) {
    const reason = changed ? "digest changed during version check" : "version check failed";
    throw new Error(
      `Benchmark executable ${reason} at ${path} (exit ${String(result.status)}, signal ${String(result.signal)}): ${result.stderr}`,
    );
  }
  const version = result.stdout.trim();
  if (
    version !== `codemap ${readPluginVersion()}` ||
    (expected !== undefined && expected.version !== version)
  ) {
    throw new Error(`Unexpected benchmark executable version at ${path}: ${version}`);
  }
  return {
    version,
    sha256,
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
    execFileSync(CODEMAP_BIN, ["project", "--json"], { cwd: CODEMAP_DIR, encoding: "utf8" }),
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
    `\n[1/4] Measuring exact BPE token counts on deterministic ${CORPUS_REPO} payloads...`,
  );
  const encO200k = getEncoding("o200k_base");
  const encCl100k = getEncoding("cl100k_base");

  const measure = (text: string) => ({
    bytes: Buffer.byteLength(text, "utf8"),
    tokensO200k: encO200k.encode(text, []).length,
    tokensCl100k: encCl100k.encode(text, []).length,
  });

  const grepTargetLines = execFileSync("git", ["-C", CODEMAP_DIR, "grep", "-n", TARGET_STEM], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  });

  const editToolInput: FileEditInput = {
    file_path: join(CODEMAP_DIR, TARGET_PATH),
    old_string: "a",
    new_string: "b",
  };
  const preToolPayload: PreToolUseHookInput = {
    hook_event_name: "PreToolUse",
    session_id: `bench-bpe-${String(process.pid)}`,
    transcript_path: "/tmp/bench-bpe-transcript",
    cwd: CODEMAP_DIR,
    tool_name: "Edit",
    tool_use_id: "u1",
    tool_input: editToolInput,
  };
  const hookInput = JSON.stringify(preToolPayload);

  const hookOut = execFileSync(CODEMAP_BIN, ["hook", "pre-edit"], {
    cwd: CODEMAP_DIR,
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

  const brGrep = measure(grepTargetLines);
  const brHook = measure(hookCtx);

  const tracked = execFileSync("git", ["-C", CODEMAP_DIR, "ls-files"], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  }).split("\n");
  const pkgFiles = tracked.filter((p) => {
    const folded = p.toLowerCase();
    return (
      p.startsWith(`${HUB_FOCUS}/`) &&
      !p.includes("/__tests__/") &&
      !folded.includes(".test.") &&
      !folded.includes(".spec.") &&
      (p.endsWith(".ts") || p.endsWith(".tsx") || p.endsWith(".js") || p.endsWith(".jsx"))
    );
  });
  const pkgRawParts: string[] = [];
  for (const rel of pkgFiles) {
    pkgRawParts.push(readFileSync(join(CODEMAP_DIR, rel), "utf8"));
  }
  const pmRaw = measure(pkgRawParts.join("\n"));

  const impactOut = execFileSync(CODEMAP_BIN, ["impact", TARGET_PATH], {
    cwd: CODEMAP_DIR,
    encoding: "utf8",
  });
  const brImpact = measure(impactOut);

  const mapOut = execFileSync(
    CODEMAP_BIN,
    ["map", "--focus", HUB_FOCUS, "--limit", String(WIDGETS.hubs.limit), "--max-chars", "10000"],
    { cwd: CODEMAP_DIR, encoding: "utf8" },
  );
  const pmCm = measure(mapOut);

  const grepSymbol = execFileSync("git", ["-C", CODEMAP_DIR, "grep", "-n", SYMBOL_QUERY], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  });
  const slGrep = measure(grepSymbol);

  const symText = execFileSync(CODEMAP_BIN, ["symbols", SYMBOL_QUERY], {
    cwd: CODEMAP_DIR,
    encoding: "utf8",
  });
  const symJson: unknown = JSON.parse(
    execFileSync(CODEMAP_BIN, ["symbols", SYMBOL_QUERY, "--json"], {
      cwd: CODEMAP_DIR,
      encoding: "utf8",
    }),
  );
  if (!validateSymbolSearch(symJson)) {
    throw new Error(
      `codemap symbols --json fails its output schema: ${ajv2020.errorsText(validateSymbolSearch.errors)}`,
    );
  }
  if (!symJson.coverage_complete) {
    throw new Error(`Incomplete symbol index: ${symJson.index_notes.join(", ")}`);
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
      default_lines: grepSymbol.split("\n").filter((l) => l.length > 0).length,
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

function trackedFiles(): string[] {
  trackedCache ??= execFileSync("git", ["-C", CODEMAP_DIR, "ls-files", "-z"], {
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

export const EXTRA_GIT_EXCLUDES: readonly string[] = [".codex/", ".agents/"];

export function antigravityPluginDir(repoDir: string): string {
  return join(repoDir, ".agents", "plugins", "ast-codemap");
}

export function stageAntigravityPlugin(
  targetRepoDir: string,
  pluginSrcDir: string,
  codemapBin: string,
): string {
  const agyPluginDir = antigravityPluginDir(targetRepoDir);
  mkdirSync(agyPluginDir, { recursive: true });
  cpSync(pluginSrcDir, agyPluginDir, { recursive: true });
  const stagedBin = join(agyPluginDir, "scripts", "codemap-bin");
  cpSync(codemapBin, stagedBin);
  const binStat = statSync(codemapBin);
  utimesSync(stagedBin, binStat.atime, binStat.mtime);
  return agyPluginDir;
}

export const CLAUDE_READONLY_ALLOWED_TOOLS: readonly string[] = [
  "Read",
  "Glob",
  "Grep",
  "ToolSearch",
];

export const CLAUDE_BENCH_DISALLOWED_TOOLS: readonly string[] = BUILTIN_TOOL_NAMES.filter(
  (tool) => !CLAUDE_READONLY_ALLOWED_TOOLS.includes(tool),
);

export function stageCodexPluginHome(
  codexHome: string,
  pluginSrcDir: string,
  codemapBin: string,
): string {
  const pluginDir = join(codexHome, "plugins", "ast-codemap");
  rmSync(pluginDir, { recursive: true, force: true });
  mkdirSync(pluginDir, { recursive: true });
  cpSync(pluginSrcDir, pluginDir, { recursive: true });
  const stagedBin = join(pluginDir, "scripts", "codemap-bin");
  cpSync(codemapBin, stagedBin);
  const binStat = statSync(codemapBin);
  utimesSync(stagedBin, binStat.atime, binStat.mtime);
  copyFileSync(join(pluginDir, "hooks", "hooks.json"), join(codexHome, "hooks.json"));
  return pluginDir;
}

export function stageHermesPlugin(
  profileDir: string,
  pluginSrcDir: string,
  codemapBin: string,
): string {
  const pluginDir = join(profileDir, "plugins", "ast-codemap");
  rmSync(pluginDir, { recursive: true, force: true });
  mkdirSync(pluginDir, { recursive: true });
  cpSync(pluginSrcDir, pluginDir, { recursive: true });
  const stagedBin = join(pluginDir, "scripts", "codemap-bin");
  cpSync(codemapBin, stagedBin);
  const binStat = statSync(codemapBin);
  utimesSync(stagedBin, binStat.atime, binStat.mtime);
  return pluginDir;
}

export function buildHermesProfileConfig(model: HermesModel, mode: RunMode): string {
  const enabledBlock = mode === "codemap" ? "  enabled:\n    - ast-codemap\n" : "  enabled: []\n";
  return [
    "model:",
    `  provider: ${JSON.stringify(model.provider)}`,
    `  default: ${JSON.stringify(model.model)}`,
    "mcp_servers: {}",
    "plugins:",
    `${enabledBlock}  disabled:`,
    "    - google",
    "",
  ].join("\n");
}

export function cleanupBenchPluginDirs(repoDir: string): void {
  rmSync(join(repoDir, ".codex"), { recursive: true, force: true });
  rmSync(join(repoDir, ".agents"), { recursive: true, force: true });
}

export function assertAntigravityPluginState(plugins: AgyPluginList, mode: RunMode): void {
  const globalCodemap = plugins.find((entry) => entry.name === "ast-codemap");
  if (mode === "default" && globalCodemap?.enabled === true) {
    throw new Error(
      `Antigravity default baseline is contaminated: user-global ast-codemap plugin is enabled (${globalCodemap.path ?? "global"}). Disable it before running default baseline because agy CLI exposes no --no-user-plugins isolation flag.`,
    );
  }
  if (mode === "codemap" && globalCodemap?.enabled === false) {
    throw new Error(
      `Antigravity codemap run cannot proceed while ast-codemap is explicitly disabled (${globalCodemap.path ?? "global"}). Re-enable or remove the conflicting global override first.`,
    );
  }
}

export function isAntigravityCodemapToolCall(toolInfo: AgyToolInfo): boolean {
  if (toolInfo.name.toLowerCase().includes("codemap")) {
    return true;
  }
  if (toolInfo.name === "call_mcp_tool") {
    const serverName = toolInfo.parameters["ServerName"];
    if (typeof serverName === "string" && serverName.toLowerCase().includes("codemap")) {
      return true;
    }
  }
  return false;
}

export function assertAntigravityInitTools(tools: readonly string[], mode: RunMode): void {
  const codemapTools = tools.filter((tool) => tool.toLowerCase().includes("codemap"));
  if (mode === "default" && codemapTools.length > 0) {
    throw new Error(
      `Antigravity default baseline exposed codemap tools in init.tools: ${codemapTools.join(", ")}`,
    );
  }
  const hasLazyMcpDispatcher = tools.includes("call_mcp_tool");
  if (mode === "codemap" && codemapTools.length === 0 && !hasLazyMcpDispatcher) {
    throw new Error(
      "Antigravity codemap run exposed neither codemap tools nor call_mcp_tool in init.tools; staged .agents/plugins/ast-codemap plugin did not load.",
    );
  }
}

export function sanitizeHostPaths(
  text: string,
  roots: readonly { prefix: string; replacement: string }[] = [
    { prefix: `file://${BASELINE_DIR}/`, replacement: "" },
    { prefix: `file://${CODEMAP_DIR}/`, replacement: "" },
    { prefix: `file://${REPO_ROOT}/`, replacement: "" },
    { prefix: `${BASELINE_DIR}/`, replacement: "" },
    { prefix: `${CODEMAP_DIR}/`, replacement: "" },
    { prefix: `${REPO_ROOT}/`, replacement: "" },
    { prefix: BASELINE_DIR, replacement: "." },
    { prefix: CODEMAP_DIR, replacement: "." },
    { prefix: REPO_ROOT, replacement: "." },
    { prefix: homedir(), replacement: "~" },
  ],
): string {
  let clean = text;
  for (const { prefix, replacement } of roots) {
    if (prefix.length > 0) {
      clean = clean.replaceAll(prefix, replacement);
    }
  }
  return clean;
}

function setupWorktrees(): void {
  console.log("\n[2/4] Setting up isolated baseline worktree...");
  cleanupWorktrees();
  mkdirSync(BENCH_TMP, { recursive: true });

  execFileSync(
    "git",
    [
      "-C",
      CODEMAP_DIR,
      "-c",
      "filter.lfs.smudge=",
      "-c",
      "filter.lfs.process=",
      "-c",
      "filter.lfs.required=false",
      "worktree",
      "add",
      "--detach",
      BASELINE_DIR,
      CORPUS_COMMIT,
    ],
    { stdio: "pipe" },
  );

  rmSync(join(BASELINE_DIR, ".codemap.toml"), { force: true });
  rmSync(join(BASELINE_DIR, ".codemap"), { recursive: true, force: true });

  const excludePath = join(CODEMAP_DIR, ".git", "info", "exclude");
  savedGitExclude = existsSync(excludePath) ? readFileSync(excludePath, "utf8") : "";
  const extraExcludes = EXTRA_GIT_EXCLUDES.filter((entry) => !savedGitExclude?.includes(entry));
  if (extraExcludes.length > 0) {
    writeFileSync(excludePath, `${savedGitExclude.trimEnd()}\n${extraExcludes.join("\n")}\n`);
  }

  console.log(
    `   ✓ Grading by ${GRADED_AGAINST}: ${String(groundTruth.totalDependents)} dependents, ${String(groundTruth.tests.length)} tests, top-5 hubs (${groundTruth.top5Hubs.join(", ")}), ${String(groundTruth.envDecls)} ${SYMBOL_QUERY} decls`,
  );

  const codexSkillDir = join(CODEMAP_DIR, ".codex", "skills", "ast-codemap");
  mkdirSync(codexSkillDir, { recursive: true });
  cpSync(join(REPO_ROOT, "skills", "ast-codemap", "SKILL.md"), join(codexSkillDir, "SKILL.md"));

  stageAntigravityPlugin(CODEMAP_DIR, join(REPO_ROOT, "antigravity", "ast-codemap"), CODEMAP_BIN);
  execFileSync(CODEMAP_BIN, ["index"], { cwd: CODEMAP_DIR, stdio: "pipe" });

  console.log(`   Baseline worktree: ${BASELINE_DIR}`);
  console.log(`   Codemap corpus:    ${CODEMAP_DIR}`);
}

function cleanupWorktrees(): void {
  if (existsSync(BASELINE_DIR)) {
    execFileSync("git", ["-C", CODEMAP_DIR, "worktree", "remove", "--force", BASELINE_DIR], {
      stdio: "pipe",
    });
  }
  execFileSync("git", ["-C", CODEMAP_DIR, "worktree", "prune"], { stdio: "pipe" });
  rmSync(BENCH_TMP, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  cleanupBenchPluginDirs(CODEMAP_DIR);
  if (savedGitExclude !== null) {
    writeFileSync(join(CODEMAP_DIR, ".git", "info", "exclude"), savedGitExclude);
    savedGitExclude = null;
  }
}

async function runClaude(task: BenchTask, mode: RunMode, timeoutMs: number): Promise<RunMetrics> {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  const env: NodeJS.ProcessEnv = { ...process.env, ENABLE_CLAUDEAI_MCP_SERVERS: "false" };
  delete env["ENABLE_TOOL_SEARCH"];
  if (mode === "codemap") {
    env["CODEMAP_BIN"] = CODEMAP_BIN;
    env["CODEMAP_PROJECT_DIR"] = CODEMAP_DIR;
    env["PATH"] = `${dirname(CODEMAP_BIN)}${delimiter}${process.env["PATH"] ?? ""}`;
  }

  const abortController = new AbortController();
  const timer = setTimeout(() => {
    abortController.abort();
  }, timeoutMs);
  let result: SDKResultMessage | null = null;
  let resultMs: number | undefined;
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
        systemPrompt: { type: "preset", preset: "claude_code" },
        settings: { disableClaudeAiConnectors: true },
        settingSources: [],
        persistSession: false,
        permissionMode: "plan",
        disallowedTools: [...CLAUDE_BENCH_DISALLOWED_TOOLS],
        ...(mode === "codemap"
          ? { plugins: [{ type: "local", path: join(REPO_ROOT, "claude", "ast-codemap") }] }
          : { strictMcpConfig: true }),
      },
    })) {
      if (message.type === "result") {
        if (result !== null) throw new Error("Claude emitted multiple SDK results");
        result = message;
        resultMs = Math.round(performance.now() - startedAt);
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
  const streamClosedMs = Math.round(performance.now() - startedAt);
  if (!result || resultMs === undefined) {
    throw new Error(`claude [${mode}/${task.id}] produced no result message`);
  }
  if (result.subtype !== "success") {
    throw new Error(
      `claude [${mode}/${task.id}] ended ${result.subtype}: ${result.errors.join("; ")}`,
    );
  }
  if (mainModel === undefined) {
    throw new Error(`claude [${mode}/${task.id}] sent no init message naming its model`);
  }

  if (result.is_error) {
    throw new Error(
      `claude [${mode}/${task.id}] reported an SDK error despite its success subtype`,
    );
  }
  const usages: ModelUsage[] = Object.values(result.modelUsage);
  const sum = (pick: (usage: ModelUsage) => number): number =>
    usages.reduce((total, usage) => total + pick(usage), 0);
  const freshInput =
    sum((usage) => usage.inputTokens) + sum((usage) => usage.cacheCreationInputTokens);
  const cacheRead = sum((usage) => usage.cacheReadInputTokens);
  const outputTokens = sum((usage) => usage.outputTokens);
  const totalTokens = freshInput + cacheRead + outputTokens;
  const freshTokens = freshInput + outputTokens;
  const fullAnswer = sanitizeHostPaths(result.result);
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
    result_is_error: result.is_error,
    result_ms: resultMs,
    stream_closed_ms: streamClosedMs,
    duration_ms: Math.round(performance.now() - startedAt),
    cost_usd: Number(result.total_cost_usd.toFixed(4)),
    ...grade,
    answer: fullAnswer,
    answer_preview: fullAnswer.slice(0, 260),
  };
}

function stringProcessEnv(extra: [string, string][]): { [key: string]: string } {
  const entries: [string, string][] = [];
  for (const [key, value] of Object.entries(process.env)) {
    if (value !== undefined) {
      entries.push([key, value]);
    }
  }
  entries.push(...extra);
  return Object.fromEntries(entries);
}

async function runCodex(task: BenchTask, mode: RunMode, timeoutMs: number): Promise<RunMetrics> {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  const codexHome = join(BENCH_TMP, `codex-home-${mode}-${task.id}-${String(Date.now())}`);
  mkdirSync(codexHome, { recursive: true });
  const sourceCodexHome = process.env["CODEX_HOME"] ?? join(homedir(), ".codex");
  const sourceAuth = join(sourceCodexHome, "auth.json");
  if (existsSync(sourceAuth)) {
    copyFileSync(sourceAuth, join(codexHome, "auth.json"));
  }
  const extraEnv: [string, string][] = [["CODEX_HOME", codexHome]];
  if (mode === "codemap") {
    const stagedPluginDir = stageCodexPluginHome(
      codexHome,
      join(REPO_ROOT, "codex", "ast-codemap"),
      CODEMAP_BIN,
    );
    extraEnv.push(["PLUGIN_ROOT", stagedPluginDir]);
    extraEnv.push(["CODEMAP_BIN", CODEMAP_BIN]);
    extraEnv.push(["CODEMAP_PROJECT_DIR", CODEMAP_DIR]);
    extraEnv.push(["PATH", `${dirname(CODEMAP_BIN)}${delimiter}${process.env["PATH"] ?? ""}`]);
  }
  const env = stringProcessEnv(extraEnv);
  try {
    const codex = new Codex(
      mode === "codemap"
        ? {
            env,
            config: {
              mcp_servers: {
                "ast-codemap": {
                  command: CODEMAP_BIN,
                  args: ["mcp"],
                  env: { CODEMAP_PROJECT_DIR: CODEMAP_DIR },
                },
              },
            },
          }
        : { env },
    );
    const thread = codex.startThread({
      sandboxMode: "read-only",
      workingDirectory: cwd,
      approvalPolicy: "never",
      webSearchMode: "disabled",
      networkAccessEnabled: false,
      threadSource: "bench",
    });

    let totalInputAll = 0;
    let cachedInput = 0;
    let cacheWriteInput = 0;
    let outputTokens = 0;
    let reasoningOutput = 0;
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
        cacheWriteInput += ev.usage.cache_write_input_tokens;
        outputTokens += ev.usage.output_tokens;
        reasoningOutput += ev.usage.reasoning_output_tokens;
      } else if (ev.type === "turn.failed") {
        throw new Error(`codex [${mode}/${task.id}] turn failed: ${ev.error.message}`);
      } else if (ev.type === "error") {
        throw new Error(`codex [${mode}/${task.id}] stream error: ${ev.message}`);
      } else if (ev.type === "item.completed") {
        const item = ev.item;
        if (item.type === "command_execution" || item.type === "web_search") {
          toolCalls += 1;
        } else if (item.type === "file_change") {
          throw new Error(
            `codex [${mode}/${task.id}] unexpectedly mutated files in read-only benchmark: ${item.changes.map((c) => c.path).join(", ")}`,
          );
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

    if (mode === "default" && codemapCalls > 0) {
      throw new Error(
        `codex [default/${task.id}] unexpectedly invoked ${String(codemapCalls)} codemap tool calls`,
      );
    }
    if (cachedInput > totalInputAll) {
      throw new Error(
        `codex [${mode}/${task.id}] reported ${String(cachedInput)} cached of ${String(totalInputAll)} input tokens`,
      );
    }
    if (cacheWriteInput < 0 || reasoningOutput < 0) {
      throw new Error(
        `codex [${mode}/${task.id}] reported negative cache_write (${String(cacheWriteInput)}) or reasoning (${String(reasoningOutput)}) tokens`,
      );
    }
    if (lastMessage.length === 0) {
      throw new Error(`codex [${mode}/${task.id}] completed without an agent message`);
    }
    const freshInput = totalInputAll - cachedInput;
    const totalTokens = totalInputAll + outputTokens;
    const freshTokens = freshInput + outputTokens;
    const cleanAnswer = sanitizeHostPaths(lastMessage);
    const grade = gradeAnswer(task.id, cleanAnswer);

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
      answer: cleanAnswer,
      answer_preview: cleanAnswer.slice(0, 260),
    };
  } finally {
    rmSync(codexHome, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}

function listAntigravityPlugins(cwd: string, env: NodeJS.ProcessEnv): AgyPluginList {
  const pluginListRaw = execFileSync("agy", ["plugin", "list", "--json"], {
    cwd,
    env,
    encoding: "utf8",
    timeout: 15_000,
  });
  const pluginList: unknown = JSON.parse(pluginListRaw);
  if (!validateAgyPluginList(pluginList)) {
    throw new Error(
      `agy plugin list --json fails its schema: ${ajv2020.errorsText(validateAgyPluginList.errors)}`,
    );
  }
  return pluginList;
}

async function runAntigravity(
  task: BenchTask,
  mode: RunMode,
  timeoutMs: number,
): Promise<RunMetrics> {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;

  const env: NodeJS.ProcessEnv = { ...process.env };
  let pluginList = listAntigravityPlugins(cwd, env);
  const existingCodemap = pluginList.find((entry) => entry.name === "ast-codemap");
  if (mode === "default" && existingCodemap?.enabled === true) {
    execFileSync("agy", ["plugin", "disable", "ast-codemap"], {
      cwd,
      env,
      stdio: "pipe",
      timeout: 15_000,
    });
    pluginList = listAntigravityPlugins(cwd, env);
  } else if (mode === "codemap" && existingCodemap?.enabled === false) {
    execFileSync("agy", ["plugin", "enable", "ast-codemap"], {
      cwd,
      env,
      stdio: "pipe",
      timeout: 15_000,
    });
    pluginList = listAntigravityPlugins(cwd, env);
  }
  assertAntigravityPluginState(pluginList, mode);

  if (mode === "codemap") {
    env["CODEMAP_BIN"] = CODEMAP_BIN;
    execFileSync("agy", ["plugin", "validate", antigravityPluginDir(cwd), "--strict"], {
      cwd,
      env,
      encoding: "utf8",
      timeout: 15_000,
    });
    env["CODEMAP_PROJECT_DIR"] = CODEMAP_DIR;
  }
  const startedAt = performance.now();
  const { stdout } = await promisify(execFile)(
    "agy",
    [
      "-p",
      task.prompt,
      "--sandbox",
      "--settings",
      ANTIGRAVITY_ISOLATION_SETTINGS,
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
  let initTools: string[] | undefined;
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
        initTools = event.init.tools;
      }
      const step = event.step_update;
      if (step !== undefined && step.state === "DONE") {
        if (step.step_type === "agent_response") {
          turns += 1;
        }
        if (step.step_type === "tool" && step.tool_info !== undefined) {
          toolCalls += 1;
          if (isAntigravityCodemapToolCall(step.tool_info)) {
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
  if (initTools === undefined) {
    throw new Error(`agy [${mode}/${task.id}] stream emitted no init event`);
  }
  assertAntigravityInitTools(initTools, mode);
  if (mode === "default" && codemapCalls > 0) {
    throw new Error(
      `agy [default/${task.id}] unexpectedly invoked ${String(codemapCalls)} codemap tool calls`,
    );
  }
  if (mode === "codemap" && codemapCalls === 0) {
    throw new Error(
      `agy [codemap/${task.id}] invoked zero codemap MCP tools (neither direct nor via call_mcp_tool)`,
    );
  }
  if (result === undefined) {
    throw new Error(`agy [${mode}/${task.id}] stream ended without a result event`);
  }
  if (result.status !== "SUCCESS") {
    throw new Error(`agy [${mode}/${task.id}] ended ${result.status}: ${result.error ?? ""}`);
  }
  const convId = result.conversation_id;
  const fullAnswer = sanitizeHostPaths(result.response);
  const usage = result.usage;
  if (usage.total_tokens !== usage.input_tokens + usage.output_tokens) {
    throw new Error(
      `agy [${mode}/${task.id}] usage ${JSON.stringify(usage)} breaks total = input + output`,
    );
  }
  const cachedInput = usage.cache_read_tokens;
  const outputTokens = usage.output_tokens;
  const freshInput = usage.input_tokens;
  const freshTokens = freshInput + outputTokens;
  const totalTokens = freshTokens + cachedInput;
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

export interface HermesModel {
  provider: string;
  model: string;
}

function readStringField(obj: unknown, key: string): string | undefined {
  if (typeof obj !== "object" || obj === null || Array.isArray(obj)) {
    return undefined;
  }
  const entry = Object.entries(obj).find(([k]) => k === key);
  return typeof entry?.[1] === "string" && entry[1].length > 0 ? entry[1] : undefined;
}

function resolveHermesBenchModel(): HermesModel {
  const envProvider = process.env["HERMES_BENCH_PROVIDER"];
  const envModel = process.env["HERMES_BENCH_MODEL"];
  if (
    envProvider !== undefined &&
    envProvider.length > 0 &&
    envModel !== undefined &&
    envModel.length > 0
  ) {
    return { provider: envProvider, model: envModel };
  }
  const modelRaw: unknown = JSON.parse(
    execFileSync("hermes", ["config", "get", "model", "--json"], {
      encoding: "utf8",
      timeout: 15_000,
    }),
  );
  const primaryProvider = readStringField(modelRaw, "provider");
  const primaryModel = readStringField(modelRaw, "default") ?? readStringField(modelRaw, "model");
  if (
    primaryProvider !== undefined &&
    primaryModel !== undefined &&
    primaryProvider !== "openai-codex"
  ) {
    return { provider: primaryProvider, model: primaryModel };
  }
  const fallbacksRaw: unknown = JSON.parse(
    execFileSync("hermes", ["config", "get", "fallback_providers", "--json"], {
      encoding: "utf8",
      timeout: 15_000,
    }),
  );
  if (Array.isArray(fallbacksRaw)) {
    for (const item of fallbacksRaw) {
      const provider = readStringField(item, "provider");
      const model = readStringField(item, "model");
      if (provider !== undefined && model !== undefined && provider !== "openai-codex") {
        return { provider, model };
      }
    }
  }
  if (primaryProvider !== undefined && primaryModel !== undefined) {
    return { provider: primaryProvider, model: primaryModel };
  }
  throw new Error(
    "Could not resolve a Hermes provider and model from `hermes config get model/fallback_providers --json`",
  );
}

function hermesProfileDir(profileName: string): string {
  const baseHome = process.env["HERMES_HOME"] ?? join(homedir(), ".hermes");
  return join(baseHome, "profiles", profileName);
}

function setupHermesBenchProfiles(model: HermesModel): void {
  for (const mode of runModes) {
    const profileName = HERMES_BENCH_PROFILES[mode];
    try {
      execFileSync("hermes", ["profile", "delete", "-y", profileName], {
        stdio: "ignore",
        timeout: 30_000,
      });
    } catch {
      rmSync(hermesProfileDir(profileName), { recursive: true, force: true });
    }
    execFileSync("hermes", ["profile", "create", "--no-skills", "--no-alias", profileName], {
      stdio: "pipe",
      timeout: 30_000,
    });
    const profileDir = hermesProfileDir(profileName);
    if (mode === "codemap") {
      stageHermesPlugin(profileDir, join(REPO_ROOT, "hermes", "ast-codemap"), CODEMAP_BIN);
    }
    writeFileSync(join(profileDir, "config.yaml"), buildHermesProfileConfig(model, mode), "utf8");
    const listed = execFileSync(
      "hermes",
      ["-p", profileName, "plugins", "list", "--plain", "--no-bundled"],
      { encoding: "utf8", timeout: 30_000 },
    );
    const enabledNames = listed
      .split("\n")
      .map((line) => line.trim())
      .filter((line) => line.startsWith("enabled "))
      .map((line) => line.split(" ").findLast((part) => part.length > 0) ?? "");
    const expected = mode === "codemap" ? ["ast-codemap"] : [];
    if (
      enabledNames.length !== expected.length ||
      expected.some((name) => !enabledNames.includes(name))
    ) {
      throw new Error(
        `Hermes profile ${profileName} has unexpected enabled plugins [${enabledNames.join(", ")}], expected [${expected.join(", ")}]`,
      );
    }
  }
}

function cleanupHermesBenchProfiles(): void {
  for (const profileName of Object.values(HERMES_BENCH_PROFILES)) {
    try {
      execFileSync("hermes", ["-p", profileName, "gateway", "stop"], {
        stdio: "ignore",
        timeout: 15_000,
      });
    } catch {
      continue;
    }
  }
  for (const profileName of Object.values(HERMES_BENCH_PROFILES)) {
    try {
      execFileSync("hermes", ["profile", "delete", "-y", profileName], {
        stdio: "ignore",
        timeout: 30_000,
      });
    } catch {
      continue;
    }
  }
}

async function runHermes(
  task: BenchTask,
  mode: RunMode,
  timeoutMs: number,
  pinned: HermesModel | null,
): Promise<RunMetrics> {
  if (pinned === null) {
    throw new Error(`hermes [${mode}/${task.id}] requires a resolved provider and model`);
  }
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  const profileName = HERMES_BENCH_PROFILES[mode];
  const usageFile = join(BENCH_TMP, `hermes-${mode}-${task.id}-${String(Date.now())}.json`);
  const env: NodeJS.ProcessEnv = { ...process.env };
  if (mode === "codemap") {
    env["CODEMAP_BIN"] = CODEMAP_BIN;
    env["CODEMAP_PROJECT_DIR"] = CODEMAP_DIR;
    env["PATH"] = `${dirname(CODEMAP_BIN)}${delimiter}${process.env["PATH"] ?? ""}`;
  } else {
    env["CODEMAP_PROJECT_DIR"] = "";
  }

  const args = [
    "-p",
    profileName,
    "-z",
    task.prompt,
    "--provider",
    pinned.provider,
    "--model",
    pinned.model,
    "--usage-file",
    usageFile,
    "--in",
    cwd,
  ];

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
  const fullAnswer = sanitizeHostPaths(stdout.trim());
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
    cost_usd: costUsd === null ? null : Number(costUsd.toFixed(4)),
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
    const modelNote = r.model === undefined ? "" : ` (${r.model})`;
    console.log(
      `   ✓ ${label}: total=${r.total_tokens.toLocaleString()} tok, fresh=${r.fresh_tokens.toLocaleString()} tok, turns=${String(r.turns)}${cmNote}${spillNote}, ${(r.duration_ms / 1000).toFixed(1)}s${recNote}${modelNote}`,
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

async function recordRun(
  agent: AgentId,
  task: BenchTask,
  mode: RunMode,
  timeoutMs: number,
  pinned: HermesModel | null,
  progress: BenchProgress,
): Promise<RunMetrics> {
  const run = await runWithRetry(async () => {
    const identity = mode === "codemap" ? codemapBinary(CODEMAP_BIN, progress.codemap) : undefined;
    const started = new Date().toISOString();
    const metrics = await runOnce(agent, task, mode, timeoutMs, pinned);
    metrics.completed_at = new Date().toISOString();
    metrics.started_at = started;
    metrics.cli_version = progress.versions.get(agent);
    if (identity !== undefined) {
      metrics.codemap = codemapBinary(CODEMAP_BIN, identity);
    }
    return metrics;
  }, `${agent} / ${mode} / ${task.id}`);
  agentRuns(progress.results, agent)[mode].set(task.id, run);
  await persistCheckpoint(progress);
  return run;
}

async function runAntigravityMode(
  mode: RunMode,
  tasks: BenchTask[],
  timeoutMs: number,
  progress: BenchProgress,
): Promise<void> {
  const targetCwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  let pluginList = listAntigravityPlugins(targetCwd, process.env);
  const existing = pluginList.find((entry) => entry.name === "ast-codemap");
  if (mode === "default" && existing?.enabled === true) {
    execFileSync("agy", ["plugin", "disable", "ast-codemap"], {
      cwd: targetCwd,
      stdio: "pipe",
      timeout: 15_000,
    });
    pluginList = listAntigravityPlugins(targetCwd, process.env);
  } else if (mode === "codemap" && existing?.enabled === false) {
    execFileSync("agy", ["plugin", "enable", "ast-codemap"], {
      cwd: targetCwd,
      stdio: "pipe",
      timeout: 15_000,
    });
    pluginList = listAntigravityPlugins(targetCwd, process.env);
  }
  assertAntigravityPluginState(pluginList, mode);
  await tasks.reduce<Promise<unknown>>(
    (chain, task) =>
      chain.then(() => recordRun("antigravity", task, mode, timeoutMs, null, progress)),
    Promise.resolve(),
  );
}

async function runAgentTasks(
  agent: AgentId,
  tasks: BenchTask[],
  timeoutMs: number,
  progress: BenchProgress,
  hermesModel: HermesModel | null,
): Promise<void> {
  if (agent === "antigravity") {
    await runAntigravityMode("default", tasks, timeoutMs, progress);
    await runAntigravityMode("codemap", tasks, timeoutMs, progress);
    return;
  }
  const pinned = agent === "hermes" ? hermesModel : null;
  await tasks.reduce<Promise<unknown>>(
    (chain, task) =>
      chain
        .then(() => recordRun(agent, task, "default", timeoutMs, pinned, progress))
        .then(() => recordRun(agent, task, "codemap", timeoutMs, pinned, progress)),
    Promise.resolve(),
  );
}

function safeReductionPct(baseline: number, candidate: number): number {
  if (baseline === 0) {
    return 0;
  }
  return Number((((baseline - candidate) / baseline) * 100).toFixed(1));
}

function safeRatio(baseline: number, candidate: number): number {
  if (candidate === 0) {
    return 0;
  }
  return Number((baseline / candidate).toFixed(2));
}

export function summarizeAgent(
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
    note: completedTaskCount === TASKS.length ? undefined : stored?.note,
    aggregate: {
      default_total_tokens: defTotal,
      codemap_total_tokens: cmTotal,
      total_reduction_pct: safeReductionPct(defTotal, cmTotal),
      total_ratio: safeRatio(defTotal, cmTotal),
      default_fresh_tokens: defFresh,
      codemap_fresh_tokens: cmFresh,
      fresh_reduction_pct: safeReductionPct(defFresh, cmFresh),
      fresh_ratio: safeRatio(defFresh, cmFresh),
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

interface BenchProgress {
  existingAgents: BenchAgents;
  payloads: PayloadMetrics;
  indexedFiles: number;
  codemap: CodemapBinary;
  versions: Map<AgentId, string>;
  results: Map<AgentId, AgentTaskRuns>;
  selectedAgents: AgentId[];
}

let checkpointChain: Promise<void> = Promise.resolve();

function persistCheckpoint(progress: BenchProgress): Promise<BenchReport> {
  const next = checkpointChain.then(() => writeCheckpoint(progress));
  checkpointChain = next.then(
    () => undefined,
    () => undefined,
  );
  return next;
}

async function writeCheckpoint({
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
      repo: CORPUS_REPO,
      commit: CORPUS_COMMIT,
      indexed_files: indexedFiles,
    },
    codemap,
    tasks: TASKS.map(({ id, label, short }) => ({ id, label, short })),
    payloads,
    agents: orderedAgents,
  };
  mkdirSync(join(REPO_ROOT, "docs", "_generated"), { recursive: true });
  if (!validateBenchReport(output)) {
    throw new Error(
      `Benchmark output fails its schema: ${ajv2020.errorsText(validateBenchReport.errors)}`,
    );
  }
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
  if (!existsSync(join(CODEMAP_DIR, ".git"))) {
    throw new Error(
      `Missing ${CORPUS_REPO} corpus at ${CODEMAP_DIR}. Run: cargo run --release --example agent_vs_codemap`,
    );
  }
  const corpusHead = execFileSync("git", ["-C", CODEMAP_DIR, "rev-parse", "HEAD"], {
    encoding: "utf8",
  }).trim();
  if (corpusHead !== CORPUS_COMMIT) {
    throw new Error(
      `${CODEMAP_DIR} is at ${corpusHead}, not the measured corpus commit ${CORPUS_COMMIT}`,
    );
  }
  if (benchRoot !== undefined && !opts.payloadsOnly) {
    throw new Error("An isolated benchmark root requires --payloads-only");
  }
  const codemap = codemapBinary(CODEMAP_BIN);
  console.log("Executable", codemap.version, codemap.sha256);

  let existingAgents: BenchAgents = {};
  if (opts.merge && existsSync(OUT_FILE)) {
    const existing: unknown = JSON.parse(readFileSync(OUT_FILE, "utf8"));
    if (!validateBenchReport(existing)) {
      throw new Error(
        `${OUT_FILE} fails its schema: ${ajv2020.errorsText(validateBenchReport.errors)}`,
      );
    }
    if (
      existing.codemap?.sha256 !== codemap.sha256 ||
      existing.codemap.version !== codemap.version ||
      existing.corpus.repo !== CORPUS_REPO ||
      existing.corpus.commit !== CORPUS_COMMIT
    ) {
      throw new Error("Cannot merge agent measurements from a different executable or corpus");
    }
    existingAgents = existing.agents;
  }

  const payloads = measurePayloadBpe();
  const indexedFiles = measureIndexedFiles();
  codemapBinary(CODEMAP_BIN, codemap);
  console.log("Measured corpus", corpusHead, indexedFiles, JSON.stringify(payloads));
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

  const selectedAgents = opts.only ?? [...EXPECTED_BENCH_AGENTS];
  if (
    TASKS.length !== EXPECTED_BENCH_TASKS.length ||
    EXPECTED_BENCH_TASKS.some((id) => !TASKS.some((task) => task.id === id))
  ) {
    throw new Error("Benchmark tasks differ from the release requirements");
  }
  const selectedTasks = opts.tasks ? TASKS.filter((t) => opts.tasks?.includes(t.id)) : TASKS;

  const versions = new Map<AgentId, string>(
    selectedAgents.map((agent) => [agent, agentVersion(agent)]),
  );

  const results = new Map<AgentId, AgentTaskRuns>(
    ALL_AGENTS.map((agent) => [agent, { default: new Map(), codemap: new Map() }]),
  );
  for (const agent of selectedAgents) {
    const stored = existingAgents[agent];
    if (stored !== undefined) {
      if (stored.id !== agent || stored.cli_version !== versions.get(agent)) {
        throw new Error(`Cannot merge ${agent} measurements from a different agent or CLI`);
      }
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

  const progress: BenchProgress = {
    existingAgents,
    payloads,
    indexedFiles,
    codemap,
    versions,
    results,
    selectedAgents,
  };

  let hermesProfilesCreated = false;
  let initialAgyCodemapEnabled: boolean | null = null;
  if (selectedAgents.includes("antigravity")) {
    const initialPlugins = listAntigravityPlugins(REPO_ROOT, process.env);
    const entry = initialPlugins.find((plugin) => plugin.name === "ast-codemap");
    if (entry !== undefined) {
      initialAgyCodemapEnabled = entry.enabled;
    }
  }
  let hostStateRestored = false;
  const restoreHostState = (): void => {
    if (hostStateRestored) {
      return;
    }
    hostStateRestored = true;
    try {
      if (initialAgyCodemapEnabled !== null) {
        execFileSync(
          "agy",
          ["plugin", initialAgyCodemapEnabled ? "enable" : "disable", "ast-codemap"],
          { stdio: "pipe", timeout: 15_000 },
        );
      }
    } finally {
      try {
        if (hermesProfilesCreated) {
          cleanupHermesBenchProfiles();
        }
      } finally {
        cleanupWorktrees();
      }
    }
  };
  const onSignal = (signal: NodeJS.Signals): void => {
    try {
      restoreHostState();
    } finally {
      process.exit(signal === "SIGINT" ? 130 : 143);
    }
  };
  process.once("SIGINT", onSignal);
  process.once("SIGTERM", onSignal);
  setupWorktrees();
  const failures: { agent: AgentId; error: string }[] = [];
  try {
    console.log(
      `\n[3/4] Running headless benchmarks across [${selectedAgents.join(", ")}] on ${String(selectedTasks.length)} tasks...`,
    );

    await selectedAgents.reduce<Promise<void>>(
      (chain, agent) =>
        chain.then(async () => {
          try {
            let hermesModel: HermesModel | null = null;
            if (agent === "hermes") {
              hermesModel = resolveHermesBenchModel();
              setupHermesBenchProfiles(hermesModel);
              hermesProfilesCreated = true;
            }
            await runAgentTasks(agent, selectedTasks, opts.timeoutMs, progress, hermesModel);
          } catch (err: unknown) {
            failures.push({ agent, error: err instanceof Error ? err.message : String(err) });
          }
          return undefined;
        }),
      Promise.resolve(),
    );
  } finally {
    process.off("SIGINT", onSignal);
    process.off("SIGTERM", onSignal);
    restoreHostState();
  }

  console.log("\n[4/4] Finalizing docs/_generated/headless-agent-benchmarks.json...");
  const finalReport = await persistCheckpoint(progress);
  console.log(`Saved ${OUT_FILE}`);
  if (failures.length > 0) {
    console.error("\nSome agent pipelines had failures:");
    for (const f of failures) console.error(`  - ${f.agent}: ${f.error}`);
    process.exit(1);
  }
  if (opts.only === null && opts.tasks === null) {
    verifyFreshBenchmarks(readPluginVersion(), codemap.sha256, finalReport, WIDGETS);
  }
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === import.meta.filename) {
  const directory = mkdtempSync(join(tmpdir(), "codemap-binary-"));
  try {
    const identity = codemapBinary(SOURCE_BIN);
    CODEMAP_BIN = join(directory, "codemap");
    copyFileSync(SOURCE_BIN, CODEMAP_BIN);
    chmodSync(CODEMAP_BIN, 0o500);
    codemapBinary(CODEMAP_BIN, identity);
    await main();
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}
