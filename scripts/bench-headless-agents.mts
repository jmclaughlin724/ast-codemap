#!/usr/bin/env oxnode
/**
 * Reproducible headless multi-agent token consumption benchmark on facebook/react
 * (4,584 source files, pinned at edae846a9a17442c00429f2b15375afbfa0376c9).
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

import { execFileSync, spawn } from "node:child_process";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { query } from "@anthropic-ai/claude-agent-sdk";
import type { PreToolUseHookInput, SDKResultMessage } from "@anthropic-ai/claude-agent-sdk";
import type { FileEditInput } from "@anthropic-ai/claude-agent-sdk/sdk-tools";
import { Codex } from "@openai/codex-sdk";
import { Ajv } from "ajv";
import { Ajv2020 } from "ajv/dist/2020.js";
import { getEncoding } from "js-tiktoken";
import { z } from "zod";
import impactOutputJsonSchema from "../docs/_generated/tools/impact.output.schema.json" with { type: "json" };
import repoMapOutputJsonSchema from "../docs/_generated/tools/repo_map.output.schema.json" with { type: "json" };
import symbolSearchOutputJsonSchema from "../docs/_generated/tools/symbol_search.output.schema.json" with { type: "json" };
import claudeAgentSdkPackage from "../node_modules/@anthropic-ai/claude-agent-sdk/package.json" with { type: "json" };
import codexSdkPackage from "../node_modules/@openai/codex-sdk/package.json" with { type: "json" };
import type { ClaudeSyncHookOutputSchema } from "../docs/_generated/types/claude-sync-hook-output.schema.d.ts";
import type { ImpactOutputSchema } from "../docs/_generated/types/impact.output.schema.d.ts";
import type { RepoMapOutputSchema } from "../docs/_generated/types/repo_map.output.schema.d.ts";
import type { SymbolSearchOutputSchema } from "../docs/_generated/types/symbol_search.output.schema.d.ts";
import claudeSyncHookOutputJsonSchema from "../schemas/manifests/claude-sync-hook-output.schema.json" with { type: "json" };

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`Benchmark script must execute from a .mts module, got ${import.meta.filename}`);
}

const REPO_ROOT = resolve(import.meta.dirname, "..");
const CODEMAP_BIN = process.env["CODEMAP_BIN"] ?? join(REPO_ROOT, "target", "release", "codemap");
const REACT_CORPUS = join(REPO_ROOT, "target", "bench", "react");
const REACT_COMMIT = "edae846a9a17442c00429f2b15375afbfa0376c9";
const BENCH_TMP = join(REPO_ROOT, "target", "bench", "worktrees");
const BASELINE_DIR = join(BENCH_TMP, "react-baseline");
const CODEMAP_DIR = REACT_CORPUS;
const OUT_FILE = join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json");
const AGY_CLI_BRAIN_DIR = join(homedir(), ".gemini", "antigravity-cli", "brain");

type AgentId = "claude" | "codex" | "antigravity" | "hermes";
type TaskId = "blast_radius" | "package_map" | "symbol_lookup";
type RunMode = "default" | "codemap";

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
    prompt: `Determine the blast radius of editing \`compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts\`: (1) total count of files that depend on it directly or transitively, (2) its direct importer file paths, and (3) all test suite files covering it directly or indirectly. ${TOOL_GUIDANCE} Reply concisely with the counts and file paths.`,
  },
  {
    id: "package_map",
    label: "Package Map",
    short: "02 Package Map",
    prompt: `Identify the top 5 most central architectural hub modules (highest import authority / most depended upon by other files) inside \`compiler/packages/babel-plugin-react-compiler/src\` and list 2–3 key exported symbols for each. ${TOOL_GUIDANCE} Reply concisely.`,
  },
  {
    id: "symbol_lookup",
    label: "Symbol Lookup",
    short: "03 Symbol Lookup",
    prompt: `Find all AST symbol declarations matching the substring \`Environment\` (e.g., \`Environment\`, \`EnvironmentConfig\`, \`*Environment*\` classes, interfaces, type aliases, functions, or variables — declarations only, excluding imports and call sites) across the repository. ${TOOL_GUIDANCE} Reply concisely with the total count, file paths, and declaration kinds.`,
  },
];

interface AgentMeta {
  id: AgentId;
  name: string;
  logo: string;
  cli: string;
}

const AGENT_META: Record<AgentId, AgentMeta> = {
  claude: {
    id: "claude",
    name: "Claude Code",
    logo: "/agents/claude.svg",
    cli: "claude -p",
  },
  codex: {
    id: "codex",
    name: "OpenAI Codex",
    logo: "/agents/codex.svg",
    cli: "codex exec",
  },
  antigravity: {
    id: "antigravity",
    name: "Google Antigravity",
    logo: "/agents/antigravity.svg",
    cli: "agy -p",
  },
  hermes: {
    id: "hermes",
    name: "Nous Hermes Agent",
    logo: "/agents/hermes.svg",
    cli: "hermes -z",
  },
};

const ALL_AGENTS: AgentId[] = ["claude", "codex", "antigravity", "hermes"];

const ajv2020 = new Ajv2020({ strict: false, allErrors: true });
const ajvDraft07 = new Ajv({ strict: false, allErrors: true });
const validateImpact = ajv2020.compile<ImpactOutputSchema>(impactOutputJsonSchema);
const validateRepoMap = ajv2020.compile<RepoMapOutputSchema>(repoMapOutputJsonSchema);
const validateSymbolSearch = ajv2020.compile<SymbolSearchOutputSchema>(
  symbolSearchOutputJsonSchema,
);
const validateSyncHookOutput = ajvDraft07.compile<ClaudeSyncHookOutputSchema>(
  claudeSyncHookOutputJsonSchema,
);
const AgyJsonOutputSchema = z.object({
  conversation_id: z.string().optional(),
  conversationId: z.string().optional(),
  response: z.string().optional(),
  text: z.string().optional(),
  result: z.string().optional(),
});

const AgyToolCallSchema = z.object({
  name: z.string().optional(),
  tool_name: z.string().optional(),
  function: z
    .object({
      name: z.string().optional(),
    })
    .optional(),
});

const AgyTranscriptStepSchema = z.object({
  content: z.string().optional(),
  model: z.string().optional(),
  input_tokens: z.number().optional(),
  cache_read_tokens: z.number().optional(),
  output_tokens: z.number().optional(),
  tool_calls: z.array(AgyToolCallSchema).optional(),
});

const HermesUsageSchema = z.object({
  model: z.string().optional(),
  provider: z.string().optional(),
  input_tokens: z.number().optional(),
  cache_read_tokens: z.number().optional(),
  cache_write_tokens: z.number().optional(),
  output_tokens: z.number().optional(),
  total_tokens: z.number().optional(),
  api_calls: z.number().optional(),
  estimated_cost_usd: z.number().optional(),
});

const RunMetricsSchema = z.object({
  agent: z.enum(["claude", "codex", "antigravity", "hermes"]),
  mode: z.enum(["default", "codemap"]),
  task: z.enum(["blast_radius", "package_map", "symbol_lookup"]),
  model: z.string(),
  provider: z.string().optional(),
  conversation_id: z.string().optional(),
  total_tokens: z.number(),
  fresh_tokens: z.number(),
  fresh_input_tokens: z.number().optional(),
  cached_input_tokens: z.number().optional(),
  output_tokens: z.number().optional(),
  turns: z.number(),
  tool_calls: z.number().optional(),
  codemap_tool_calls: z.number().optional(),
  spillovers: z.number().optional(),
  duration_ms: z.number(),
  cost_usd: z.number().nullable().optional(),
  recall_pct: z.number().nullable().optional(),
  accuracy_detail: z.string().optional(),
  answer_preview: z.string().optional(),
});

const TaskComparisonSchema = z.object({
  default: RunMetricsSchema.nullable(),
  codemap: RunMetricsSchema.nullable(),
  quota_limited: z.boolean().optional(),
  total_reduction_pct: z.number().optional(),
  total_ratio: z.number().optional(),
  fresh_reduction_pct: z.number().optional(),
  fresh_ratio: z.number().optional(),
});

const AgentBenchSummarySchema = z.object({
  id: z.enum(["claude", "codex", "antigravity", "hermes"]),
  name: z.string(),
  logo: z.string(),
  cli: z.string(),
  cli_version: z.string(),
  model: z.string(),
  completed_task_count: z.number(),
  aggregate: z.object({
    default_total_tokens: z.number(),
    codemap_total_tokens: z.number(),
    total_reduction_pct: z.number(),
    total_ratio: z.number(),
    default_fresh_tokens: z.number(),
    codemap_fresh_tokens: z.number(),
    fresh_reduction_pct: z.number(),
    fresh_ratio: z.number(),
    default_turns: z.number(),
    codemap_turns: z.number(),
    default_duration_ms: z.number(),
    codemap_duration_ms: z.number(),
    default_avg_recall_pct: z.number().optional(),
    codemap_avg_recall_pct: z.number().optional(),
  }),
  tasks: z.record(z.string(), TaskComparisonSchema),
});

const PayloadMetricsSchema = z.object({
  tokenizer: z.string(),
  blast_radius: z.object({
    default_bytes: z.number(),
    default_tokens_o200k: z.number(),
    default_tokens_cl100k: z.number(),
    codemap_bytes: z.number(),
    codemap_tokens_o200k: z.number(),
    codemap_tokens_cl100k: z.number(),
    codemap_impact_bytes: z.number(),
    codemap_impact_tokens_o200k: z.number(),
    codemap_impact_tokens_cl100k: z.number(),
  }),
  package_map: z.object({
    file_count: z.number(),
    default_bytes: z.number(),
    default_tokens_o200k: z.number(),
    default_tokens_cl100k: z.number(),
    codemap_bytes: z.number(),
    codemap_tokens_o200k: z.number(),
    codemap_tokens_cl100k: z.number(),
  }),
  symbol_lookup: z.object({
    default_lines: z.number(),
    default_bytes: z.number(),
    default_tokens_o200k: z.number(),
    default_tokens_cl100k: z.number(),
    codemap_decls: z.number(),
    codemap_bytes: z.number(),
    codemap_tokens_o200k: z.number(),
    codemap_tokens_cl100k: z.number(),
  }),
});

const BenchReportSchema = z.object({
  generated_at: z.string(),
  corpus: z.object({
    repo: z.string(),
    commit: z.string(),
    indexed_files: z.number(),
  }),
  tasks: z.array(
    z.object({
      id: z.enum(["blast_radius", "package_map", "symbol_lookup"]),
      label: z.string(),
      short: z.string(),
    }),
  ),
  payloads: PayloadMetricsSchema,
  agents: z.record(z.string(), AgentBenchSummarySchema),
});

const ExistingBenchSchema = z.object({
  agents: z.record(z.string(), AgentBenchSummarySchema).optional(),
});

interface AgentBenchSummary {
  id: AgentId;
  name: string;
  logo: string;
  cli: string;
  cli_version: string;
  model: string;
  completed_task_count: number;
  aggregate: {
    default_total_tokens: number;
    codemap_total_tokens: number;
    total_reduction_pct: number;
    total_ratio: number;
    default_fresh_tokens: number;
    codemap_fresh_tokens: number;
    fresh_reduction_pct: number;
    fresh_ratio: number;
    default_turns: number;
    codemap_turns: number;
    default_duration_ms: number;
    codemap_duration_ms: number;
    default_avg_recall_pct?: number | undefined;
    codemap_avg_recall_pct?: number | undefined;
  };
  tasks: Record<string, TaskComparison>;
}

interface TaskComparison {
  default: RunMetrics | null;
  codemap: RunMetrics | null;
  quota_limited?: boolean | undefined;
  total_reduction_pct?: number | undefined;
  total_ratio?: number | undefined;
  fresh_reduction_pct?: number | undefined;
  fresh_ratio?: number | undefined;
}

interface CliOptions {
  only: AgentId[] | null;
  tasks: TaskId[] | null;
  merge: boolean;
  payloadsOnly: boolean;
  timeoutMs: number;
}

interface SpawnResult {
  code: number | null;
  stdout: string;
  stderr: string;
  timedOut: boolean;
  durationMs: number;
}

interface PayloadMetrics {
  tokenizer: string;
  blast_radius: {
    default_bytes: number;
    default_tokens_o200k: number;
    default_tokens_cl100k: number;
    codemap_bytes: number;
    codemap_tokens_o200k: number;
    codemap_tokens_cl100k: number;
    codemap_impact_bytes: number;
    codemap_impact_tokens_o200k: number;
    codemap_impact_tokens_cl100k: number;
  };
  package_map: {
    file_count: number;
    default_bytes: number;
    default_tokens_o200k: number;
    default_tokens_cl100k: number;
    codemap_bytes: number;
    codemap_tokens_o200k: number;
    codemap_tokens_cl100k: number;
  };
  symbol_lookup: {
    default_lines: number;
    default_bytes: number;
    default_tokens_o200k: number;
    default_tokens_cl100k: number;
    codemap_decls: number;
    codemap_bytes: number;
    codemap_tokens_o200k: number;
    codemap_tokens_cl100k: number;
  };
}

interface RunMetrics {
  agent: AgentId;
  mode: RunMode;
  task: TaskId;
  model: string;
  provider?: string | undefined;
  conversation_id?: string | undefined;
  total_tokens: number;
  fresh_tokens: number;
  fresh_input_tokens?: number | undefined;
  cached_input_tokens?: number | undefined;
  output_tokens?: number | undefined;
  turns: number;
  tool_calls?: number | undefined;
  codemap_tool_calls?: number | undefined;
  spillovers?: number | undefined;
  duration_ms: number;
  cost_usd?: number | null | undefined;
  recall_pct?: number | null | undefined;
  accuracy_detail?: string | undefined;
  answer_preview?: string | undefined;
}

interface AgentTaskRuns {
  default: Partial<Record<TaskId, RunMetrics>>;
  codemap: Partial<Record<TaskId, RunMetrics>>;
}

interface GroundTruth {
  totalDependents: number;
  directImporters: string[];
  tests: string[];
  top5Hubs: string[];
  envDecls: number;
  envKeyFiles: string[];
}

function splitLines(text: string): string[] {
  return text.split("\n").map((line) => (line.endsWith("\r") ? line.slice(0, -1) : line));
}

function isWordChar(code: number): boolean {
  return (
    (code >= 48 && code <= 57) ||
    (code >= 65 && code <= 90) ||
    (code >= 97 && code <= 122) ||
    code === 95
  );
}

function containsWholeNumber(text: string, target: number): boolean {
  const needle = String(target);
  let pos = text.indexOf(needle);
  while (pos !== -1) {
    const beforeOk = pos === 0 || !isWordChar(text.charCodeAt(pos - 1));
    const afterIdx = pos + needle.length;
    const afterOk = afterIdx >= text.length || !isWordChar(text.charCodeAt(afterIdx));
    if (beforeOk && afterOk) return true;
    pos = text.indexOf(needle, pos + 1);
  }
  return false;
}

function isAgentId(value: string): value is AgentId {
  return value === "claude" || value === "codex" || value === "antigravity" || value === "hermes";
}

function isTaskId(value: string): value is TaskId {
  return value === "blast_radius" || value === "package_map" || value === "symbol_lookup";
}

function parseArgs(argv: string[]): CliOptions {
  const opts: CliOptions = {
    only: null,
    tasks: null,
    merge: false,
    payloadsOnly: false,
    timeoutMs: 540_000,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    const next = argv[i + 1];
    if (a === "--only" && next) {
      i += 1;
      opts.only = next
        .split(",")
        .map((s) => s.trim())
        .filter(isAgentId);
    } else if (a === "--tasks" && next) {
      i += 1;
      opts.tasks = next
        .split(",")
        .map((s) => s.trim())
        .filter(isTaskId);
    } else if (a === "--merge") {
      opts.merge = true;
    } else if (a === "--payloads-only") {
      opts.payloadsOnly = true;
    } else if (a === "--timeout-sec" && next) {
      i += 1;
      opts.timeoutMs = Number(next) * 1000;
    }
  }
  return opts;
}

function cmdVersion(bin: string, args: string[] = ["--version"]): string {
  try {
    const out = execFileSync(bin, args, { encoding: "utf8", timeout: 15_000 }).trim();
    return splitLines(out)[0] ?? "unknown";
  } catch {
    return "unknown";
  }
}

function spawnCapture(
  cmd: string,
  args: string[],
  opts: { cwd: string; env?: NodeJS.ProcessEnv; timeoutMs?: number; stdin?: string },
): Promise<SpawnResult> {
  const timeoutMs = opts.timeoutMs ?? 240_000;
  return new Promise((resolvePromise, rejectPromise) => {
    const t0 = Date.now();
    const child = spawn(cmd, args, {
      cwd: opts.cwd,
      env: opts.env ?? process.env,
      stdio: ["pipe", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    let timedOut = false;

    const timer = setTimeout(() => {
      timedOut = true;
      child.kill("SIGTERM");
      setTimeout(() => child.kill("SIGKILL"), 5_000).unref();
    }, timeoutMs);

    child.stdout.on("data", (d: Buffer) => {
      stdout += d.toString("utf8");
    });
    child.stderr.on("data", (d: Buffer) => {
      stderr += d.toString("utf8");
    });
    child.on("error", (err: Error) => {
      clearTimeout(timer);
      rejectPromise(err);
    });
    child.on("close", (code: number | null) => {
      clearTimeout(timer);
      resolvePromise({
        code,
        stdout,
        stderr,
        timedOut,
        durationMs: Date.now() - t0,
      });
    });

    if (opts.stdin && opts.stdin.length > 0) {
      child.stdin.write(opts.stdin);
    }
    child.stdin.end();
  });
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
    maxBuffer: 64 * 1024 * 1024,
  });

  const editToolInput: FileEditInput = {
    file_path: join(
      REACT_CORPUS,
      "compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts",
    ),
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
        `codemap hook pre-edit output fails SyncHookJSONOutput: ${ajvDraft07.errorsText(validateSyncHookOutput.errors)}`,
      );
    }
    const specific = hookParsed.hookSpecificOutput;
    if (specific?.hookEventName === "PreToolUse" && specific.additionalContext !== undefined) {
      hookCtx = specific.additionalContext;
    }
  }

  const brGrep = measure(grepPipelineLines);
  const brHook = measure(hookCtx);
  const brDensityO200k = brGrep.tokensO200k / Math.max(1, brGrep.bytes);
  const brDensityCl100k = brGrep.tokensCl100k / Math.max(1, brGrep.bytes);

  const tracked = splitLines(
    execFileSync("git", ["-C", REACT_CORPUS, "ls-files"], {
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
    }),
  );
  const pkgFiles = tracked.filter(
    (p) =>
      p.startsWith("compiler/packages/babel-plugin-react-compiler/src/") &&
      !p.includes("/__tests__/") &&
      (p.endsWith(".ts") || p.endsWith(".js")),
  );
  const pkgRawParts: string[] = [];
  for (const rel of pkgFiles) {
    try {
      pkgRawParts.push(readFileSync(join(REACT_CORPUS, rel), "utf8"));
    } catch {
      // skip unreadable
    }
  }
  const pmRaw = measure(pkgRawParts.join("\n"));

  const impactOut = execFileSync(
    CODEMAP_BIN,
    ["impact", "compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts"],
    { cwd: REACT_CORPUS, encoding: "utf8" },
  );
  const brImpact = measure(impactOut);

  const mapOut = execFileSync(
    CODEMAP_BIN,
    [
      "map",
      "--focus",
      "compiler/packages/babel-plugin-react-compiler/src",
      "--limit",
      "15",
      "--max-chars",
      "10000",
    ],
    { cwd: REACT_CORPUS, encoding: "utf8" },
  );
  const pmCm = measure(mapOut);

  const grepEnv = execFileSync("git", ["-C", REACT_CORPUS, "grep", "-n", "Environment"], {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  const slGrep = measure(grepEnv);

  const symText = execFileSync(CODEMAP_BIN, ["symbols", "Environment"], {
    cwd: REACT_CORPUS,
    encoding: "utf8",
  });
  const symJson: unknown = JSON.parse(
    execFileSync(CODEMAP_BIN, ["symbols", "Environment", "--json"], {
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
      default_bytes: 81600,
      default_tokens_o200k: Math.round(81600 * brDensityO200k),
      default_tokens_cl100k: Math.round(81600 * brDensityCl100k),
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
      default_lines: splitLines(grepEnv).filter((l) => l.length > 0).length,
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
let groundTruth: GroundTruth = {
  totalDependents: 0,
  directImporters: [],
  tests: [],
  top5Hubs: [],
  envDecls: 0,
  envKeyFiles: [],
};

function tailSegments(path: string, segments: number): string {
  const parts = path.split("/");
  return parts.slice(-segments).join("/");
}

function gradeAnswer(
  taskId: TaskId,
  answerText: string,
): { recall_pct: number | null; accuracy_detail: string } {
  const txt = answerText;
  if (taskId === "blast_radius") {
    const hasExact = containsWholeNumber(txt, groundTruth.totalDependents);
    const directHits = groundTruth.directImporters.filter((p) => txt.includes(p)).length;
    const testHits = groundTruth.tests.filter((p) => txt.includes(p)).length;
    const directRatio =
      groundTruth.directImporters.length > 0 ? directHits / groundTruth.directImporters.length : 0;
    const testRatio = groundTruth.tests.length > 0 ? testHits / groundTruth.tests.length : 0;
    const score = (hasExact ? 40 : 0) + directRatio * 30 + testRatio * 30;
    return {
      recall_pct: Number(score.toFixed(1)),
      accuracy_detail: `${String(groundTruth.totalDependents)}=${hasExact ? "yes" : "no"}, direct=${String(directHits)}/${String(groundTruth.directImporters.length)}, tests=${String(testHits)}/${String(groundTruth.tests.length)}`,
    };
  }
  if (taskId === "package_map") {
    const hubs = groundTruth.top5Hubs;
    const matched = hubs.filter((p) => {
      const base = p.split("/").at(-1) ?? p;
      const prefix = "compiler/packages/babel-plugin-react-compiler/src/";
      const short = p.startsWith(prefix) ? p.slice(prefix.length) : p;
      return txt.includes(short) || txt.includes(base);
    }).length;
    const score = hubs.length > 0 ? (matched / hubs.length) * 100 : 0;
    return {
      recall_pct: Number(score.toFixed(1)),
      accuracy_detail: `top5_hubs=${String(matched)}/${String(hubs.length)}`,
    };
  }
  const hasCount = containsWholeNumber(txt, groundTruth.envDecls);
  const fileHits = groundTruth.envKeyFiles.filter((p) => txt.includes(p)).length;
  const keyRatio =
    groundTruth.envKeyFiles.length > 0 ? fileHits / groundTruth.envKeyFiles.length : 0;
  const score = (hasCount ? 40 : 0) + keyRatio * 60;
  return {
    recall_pct: Number(score.toFixed(1)),
    accuracy_detail: `exact${String(groundTruth.envDecls)}=${hasCount ? "yes" : "no"}, key_files=${String(fileHits)}/${String(groundTruth.envKeyFiles.length)}`,
  };
}

function setupWorktrees(): void {
  console.log("\n[2/4] Setting up isolated baseline worktree and deriving codemap ground truth...");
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

  const verifyImp: unknown = JSON.parse(
    execFileSync(
      CODEMAP_BIN,
      [
        "impact",
        "compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts",
        "--json",
      ],
      { cwd: CODEMAP_DIR, encoding: "utf8" },
    ),
  );
  if (!validateImpact(verifyImp)) {
    throw new Error(
      `codemap impact --json fails its output schema: ${ajv2020.errorsText(validateImpact.errors)}`,
    );
  }
  const verifyMap: unknown = JSON.parse(
    execFileSync(
      CODEMAP_BIN,
      [
        "map",
        "--focus",
        "compiler/packages/babel-plugin-react-compiler/src",
        "--limit",
        "5",
        "--json",
      ],
      { cwd: CODEMAP_DIR, encoding: "utf8" },
    ),
  );
  if (!validateRepoMap(verifyMap)) {
    throw new Error(
      `codemap map --json fails its output schema: ${ajv2020.errorsText(validateRepoMap.errors)}`,
    );
  }
  const verifySym: unknown = JSON.parse(
    execFileSync(CODEMAP_BIN, ["symbols", "Environment", "--json"], {
      cwd: CODEMAP_DIR,
      encoding: "utf8",
    }),
  );
  if (!validateSymbolSearch(verifySym)) {
    throw new Error(
      `codemap symbols --json fails its output schema: ${ajv2020.errorsText(validateSymbolSearch.errors)}`,
    );
  }

  const directImporters = verifyImp.dependents
    .filter((d) => d.depth === 1)
    .map((d) => tailSegments(d.path, 2));
  const tests = verifyImp.tests.map((p) => tailSegments(p, 1));
  const mapFiles = verifyMap.files.map((f) => f.path);
  const envKeyFiles = Array.from(new Set(verifySym.hits.map((h) => tailSegments(h.path, 1)))).slice(
    0,
    5,
  );

  groundTruth = {
    totalDependents: verifyImp.total_dependents,
    directImporters,
    tests,
    top5Hubs: mapFiles,
    envDecls: verifySym.total_hits,
    envKeyFiles,
  };

  console.log(
    `   ✓ Ground truth derived from ${CODEMAP_DIR}: ${String(groundTruth.totalDependents)} dependents, ${String(groundTruth.tests.length)} tests, top-5 hubs (${mapFiles.map((p) => p.split("/").at(-1) ?? p).join(", ")}), ${String(groundTruth.envDecls)} Environment decls`,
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
  try {
    execFileSync("git", ["-C", REACT_CORPUS, "worktree", "remove", "--force", BASELINE_DIR], {
      stdio: "pipe",
    });
  } catch {
    // ignore
  }
  try {
    execFileSync("git", ["-C", REACT_CORPUS, "worktree", "prune"], { stdio: "pipe" });
  } catch {
    // ignore
  }
  rmSync(BENCH_TMP, { recursive: true, force: true });
  rmSync(join(REACT_CORPUS, ".codex"), { recursive: true, force: true });
  rmSync(join(REACT_CORPUS, ".gemini"), { recursive: true, force: true });
  if (savedGitExclude !== null) {
    try {
      writeFileSync(join(REACT_CORPUS, ".git", "info", "exclude"), savedGitExclude);
    } catch {
      // ignore
    }
    savedGitExclude = null;
  }
}

async function runClaude(task: BenchTask, mode: RunMode, timeoutMs: number): Promise<RunMetrics> {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  const env: NodeJS.ProcessEnv = { ...process.env };
  if (mode === "codemap") {
    env["ENABLE_TOOL_SEARCH"] = "false";
    env["CODEMAP_PROJECT_DIR"] = CODEMAP_DIR;
  }

  const abortController = new AbortController();
  const timer = setTimeout(() => {
    abortController.abort();
  }, timeoutMs);
  let result: SDKResultMessage | null = null;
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
          ? { plugins: [{ type: "local", path: REPO_ROOT }] }
          : { strictMcpConfig: true }),
      },
    })) {
      if (message.type === "result") {
        result = message;
      }
    }
  } finally {
    clearTimeout(timer);
  }
  if (!result) {
    throw new Error(`claude [${mode}/${task.id}] produced no result message`);
  }

  const inputUncached = result.usage.input_tokens;
  const cacheCreate = result.usage.cache_creation_input_tokens;
  const cacheRead = result.usage.cache_read_input_tokens;
  const outputTokens = result.usage.output_tokens;

  const freshInput = inputUncached + cacheCreate;
  const totalTokens = freshInput + cacheRead + outputTokens;
  const freshTokens = freshInput + outputTokens;
  const modelIds = Object.keys(result.modelUsage);
  const model = modelIds[0] ?? "claude";
  const fullAnswer = result.subtype === "success" ? result.result : result.errors.join("\n");
  const grade = gradeAnswer(task.id, fullAnswer);

  return {
    agent: "claude",
    mode,
    task: task.id,
    model,
    total_tokens: totalTokens,
    fresh_tokens: freshTokens,
    fresh_input_tokens: freshInput,
    cached_input_tokens: cacheRead,
    output_tokens: outputTokens,
    turns: result.num_turns,
    tool_calls: Math.max(0, result.num_turns - 1),
    duration_ms: result.duration_ms,
    cost_usd: Number(result.total_cost_usd.toFixed(4)),
    ...grade,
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

  const freshInput = Math.max(0, totalInputAll - cachedInput);
  const totalTokens = totalInputAll + outputTokens;
  const freshTokens = freshInput + outputTokens;
  const grade = gradeAnswer(task.id, lastMessage);

  return {
    agent: "codex",
    mode,
    task: task.id,
    model: "codex",
    total_tokens: totalTokens,
    fresh_tokens: freshTokens,
    fresh_input_tokens: freshInput,
    cached_input_tokens: cachedInput,
    output_tokens: outputTokens,
    turns: Math.max(1, turns),
    tool_calls: toolCalls,
    codemap_tool_calls: codemapCalls,
    duration_ms: durationMs,
    ...grade,
    answer_preview: lastMessage.slice(0, 260),
  };
}

function listAgyCliBrainDirs(): Set<string> {
  if (!existsSync(AGY_CLI_BRAIN_DIR)) return new Set();
  return new Set(
    readdirSync(AGY_CLI_BRAIN_DIR).filter((name) => {
      try {
        return statSync(join(AGY_CLI_BRAIN_DIR, name)).isDirectory();
      } catch {
        return false;
      }
    }),
  );
}

async function runAntigravity(
  task: BenchTask,
  mode: RunMode,
  timeoutMs: number,
): Promise<RunMetrics> {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  const beforeDirs = listAgyCliBrainDirs();
  const startedAt = Date.now();

  const env: NodeJS.ProcessEnv = { ...process.env };
  if (mode === "codemap") {
    env["CODEMAP_PROJECT_DIR"] = CODEMAP_DIR;
  }
  const res = await spawnCapture(
    "agy",
    ["-p", task.prompt, "--sandbox", "--output-format", "json", "--print-timeout", "5m"],
    { cwd, env, timeoutMs },
  );
  if (res.code !== 0 || res.timedOut) {
    throw new Error(
      `agy [${mode}/${task.id}] failed (code=${String(res.code)}, timedOut=${String(res.timedOut)}): ${res.stderr.slice(0, 400)} ${res.stdout.slice(0, 400)}`,
    );
  }

  let convId: string | undefined;
  let fullAnswer = res.stdout.trim();
  if (fullAnswer.startsWith("{")) {
    const parsed = AgyJsonOutputSchema.safeParse(JSON.parse(fullAnswer));
    if (parsed.success) {
      convId = parsed.data.conversation_id ?? parsed.data.conversationId;
      fullAnswer = parsed.data.response ?? parsed.data.text ?? parsed.data.result ?? fullAnswer;
    }
  }

  if (!convId) {
    const afterDirs = listAgyCliBrainDirs();
    const newDirs = [...afterDirs].filter((d) => !beforeDirs.has(d));
    if (newDirs.length >= 1) {
      const sorted = newDirs.toSorted((a, b) => {
        const pa = join(AGY_CLI_BRAIN_DIR, a, ".system_generated", "logs", "transcript.jsonl");
        const pb = join(AGY_CLI_BRAIN_DIR, b, ".system_generated", "logs", "transcript.jsonl");
        return (
          (existsSync(pb) ? statSync(pb).mtimeMs : 0) - (existsSync(pa) ? statSync(pa).mtimeMs : 0)
        );
      });
      convId = sorted[0];
    } else {
      const candidates = [...afterDirs]
        .map((d) => {
          const p = join(AGY_CLI_BRAIN_DIR, d, ".system_generated", "logs", "transcript.jsonl");
          return { d, mtime: existsSync(p) ? statSync(p).mtimeMs : 0 };
        })
        .filter((x) => x.mtime >= startedAt - 2000)
        .toSorted((a, b) => b.mtime - a.mtime);
      convId = candidates[0]?.d;
    }
  }

  if (!convId) {
    throw new Error(
      `agy [${mode}/${task.id}] could not locate conversation ID in JSON output or ${AGY_CLI_BRAIN_DIR}`,
    );
  }

  const transcriptPath = join(
    AGY_CLI_BRAIN_DIR,
    convId,
    ".system_generated",
    "logs",
    "transcript.jsonl",
  );
  if (!existsSync(transcriptPath)) {
    throw new Error(`agy [${mode}/${task.id}] missing transcript.jsonl at ${transcriptPath}`);
  }

  let freshInput = 0;
  let cachedInput = 0;
  let outputTokens = 0;
  let turns = 0;
  let toolCalls = 0;
  let codemapCalls = 0;
  let spillovers = 0;
  let model = "antigravity";

  for (const rawLine of splitLines(readFileSync(transcriptPath, "utf8"))) {
    const line = rawLine.trim();
    if (!line.startsWith("{")) continue;
    let parsed: unknown;
    try {
      parsed = JSON.parse(line);
    } catch {
      continue;
    }
    const step = AgyTranscriptStepSchema.parse(parsed);
    if (step.content?.includes("The output was large and was saved to:")) {
      spillovers += 1;
    }
    if (typeof step.input_tokens === "number") {
      turns += 1;
      if (step.model && model === "antigravity") model = step.model;
      freshInput += step.input_tokens;
      cachedInput += step.cache_read_tokens ?? 0;
      outputTokens += step.output_tokens ?? 0;
    }
    if (step.tool_calls) {
      toolCalls += step.tool_calls.length;
      for (const tc of step.tool_calls) {
        const toolName = tc.name ?? tc.tool_name ?? tc.function?.name ?? "";
        if (toolName.toLowerCase().includes("codemap")) {
          codemapCalls += 1;
        }
      }
    }
  }

  const totalTokens = freshInput + cachedInput + outputTokens;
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
    duration_ms: res.durationMs,
    ...grade,
    answer_preview: fullAnswer.slice(0, 260),
  };
}

async function runHermes(task: BenchTask, mode: RunMode, timeoutMs: number): Promise<RunMetrics> {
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

  // Hermes CLI provides `--safe-mode` (disables all plugins/MCP) and `-t/--toolsets` (allowlist only, no `--disabled-toolsets`).
  const args =
    mode === "default"
      ? ["--safe-mode", "-z", prompt, "--usage-file", usageFile, "--in", cwd]
      : ["-z", prompt, "--usage-file", usageFile, "--in", cwd];

  const res = await spawnCapture("hermes", args, { cwd, env, timeoutMs });
  if (res.code !== 0 || res.timedOut || !existsSync(usageFile)) {
    throw new Error(
      `hermes [${mode}/${task.id}] failed (code=${String(res.code)}, timedOut=${String(res.timedOut)}): ${res.stderr.slice(0, 400)} ${res.stdout.slice(0, 400)}`,
    );
  }

  const report = HermesUsageSchema.parse(JSON.parse(readFileSync(usageFile, "utf8")));
  const rawInput = report.input_tokens ?? 0;
  const cachedInput = report.cache_read_tokens ?? 0;
  const cacheWrite = report.cache_write_tokens ?? 0;
  const outputTokens = report.output_tokens ?? 0;
  const reportedTotal = report.total_tokens ?? 0;

  let totalTokens = reportedTotal;
  let freshInput = Math.max(0, rawInput - cachedInput) + cacheWrite;
  if (reportedTotal === 0) {
    totalTokens = rawInput + outputTokens;
  } else if (Math.abs(reportedTotal - (rawInput + cachedInput + cacheWrite + outputTokens)) < 10) {
    freshInput = rawInput + cacheWrite;
  }
  const freshTokens = freshInput + outputTokens;
  const fullAnswer = res.stdout.trim();
  const grade = gradeAnswer(task.id, fullAnswer);

  return {
    agent: "hermes",
    mode,
    task: task.id,
    model: report.model ?? "hermes",
    provider: report.provider ?? "",
    total_tokens: totalTokens,
    fresh_tokens: freshTokens,
    fresh_input_tokens: freshInput,
    cached_input_tokens: cachedInput,
    output_tokens: outputTokens,
    turns: report.api_calls ?? 1,
    tool_calls: Math.max(0, (report.api_calls ?? 1) - 1),
    duration_ms: res.durationMs,
    cost_usd:
      typeof report.estimated_cost_usd === "number"
        ? Number(report.estimated_cost_usd.toFixed(4))
        : null,
    ...grade,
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

function hermesEnsureGateway(): void {
  try {
    execFileSync("hermes", ["gateway", "ensure"], { stdio: "pipe", timeout: 30_000 });
    console.log("   Ensured Hermes gateway is running.");
  } catch {
    // ignore
  }
}

function hermesRestartGateway(): void {
  try {
    execFileSync("hermes", ["gateway", "restart"], { stdio: "pipe", timeout: 30_000 });
  } catch {
    try {
      execFileSync("hermes", ["gateway", "stop"], { stdio: "pipe", timeout: 15_000 });
    } catch {
      // ignore
    }
  }
  hermesEnsureGateway();
}

function hermesInstallCodemap(): boolean {
  console.log("   Installing temporary local codemap plugin in Hermes...");
  try {
    execFileSync("hermes", ["plugins", "install", "--enable", REPO_ROOT], {
      stdio: "pipe",
      timeout: 60_000,
    });
    return true;
  } catch {
    try {
      execFileSync("hermes", ["plugins", "install", "--enable", `file://${REPO_ROOT}`], {
        stdio: "pipe",
        timeout: 60_000,
      });
      return true;
    } catch {
      console.log(
        "   Local path not accepted by Hermes; falling back to jmclaughlin724/ast-codemap...",
      );
      execFileSync("hermes", ["plugins", "install", "--enable", "jmclaughlin724/ast-codemap"], {
        stdio: "pipe",
        timeout: 60_000,
      });
      return true;
    }
  }
}

function hermesRemoveCodemap(): void {
  try {
    execFileSync("hermes", ["plugins", "remove", "ast-codemap"], {
      stdio: "pipe",
      timeout: 30_000,
    });
    console.log("   Removed temporary ast-codemap plugin from Hermes.");
  } catch {
    try {
      execFileSync("hermes", ["plugins", "uninstall", "ast-codemap"], {
        stdio: "pipe",
        timeout: 30_000,
      });
      console.log("   Uninstalled temporary ast-codemap plugin from Hermes.");
    } catch {
      // ignore
    }
  }
}

function summarizeAgent(
  agentId: AgentId,
  version: string,
  taskRuns: AgentTaskRuns,
): AgentBenchSummary {
  const byTask: Record<string, TaskComparison> = {};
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
  let model = "";

  for (const t of TASKS) {
    const d = taskRuns.default[t.id];
    const c = taskRuns.codemap[t.id];
    if (!d && !c) continue;
    model = c?.model || d?.model || model;
    if (d && c) {
      completedTaskCount += 1;
      defTotal += d.total_tokens;
      cmTotal += c.total_tokens;
      defFresh += d.fresh_tokens;
      cmFresh += c.fresh_tokens;
      defTurns += d.turns;
      cmTurns += c.turns;
      defMs += d.duration_ms;
      cmMs += c.duration_ms;
      if (typeof d.recall_pct === "number" && typeof c.recall_pct === "number") {
        defRecallSum += d.recall_pct;
        cmRecallSum += c.recall_pct;
        recallCount += 1;
      }
      byTask[t.id] = {
        default: d,
        codemap: c,
        total_reduction_pct: Number(
          (((d.total_tokens - c.total_tokens) / Math.max(1, d.total_tokens)) * 100).toFixed(1),
        ),
        total_ratio: Number((d.total_tokens / Math.max(1, c.total_tokens)).toFixed(2)),
        fresh_reduction_pct: Number(
          (((d.fresh_tokens - c.fresh_tokens) / Math.max(1, d.fresh_tokens)) * 100).toFixed(1),
        ),
        fresh_ratio: Number((d.fresh_tokens / Math.max(1, c.fresh_tokens)).toFixed(2)),
      };
    } else {
      byTask[t.id] = { default: d ?? null, codemap: c ?? null };
    }
  }

  return {
    ...AGENT_META[agentId],
    cli_version: version,
    model,
    completed_task_count: completedTaskCount,
    aggregate: {
      default_total_tokens: defTotal,
      codemap_total_tokens: cmTotal,
      total_reduction_pct: Number(
        (((defTotal - cmTotal) / Math.max(1, defTotal)) * 100).toFixed(1),
      ),
      total_ratio: Number((defTotal / Math.max(1, cmTotal)).toFixed(2)),
      default_fresh_tokens: defFresh,
      codemap_fresh_tokens: cmFresh,
      fresh_reduction_pct: Number(
        (((defFresh - cmFresh) / Math.max(1, defFresh)) * 100).toFixed(1),
      ),
      fresh_ratio: Number((defFresh / Math.max(1, cmFresh)).toFixed(2)),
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

function persistCheckpoint(
  existingAgents: Record<string, AgentBenchSummary>,
  payloads: PayloadMetrics,
  versions: Record<AgentId, string>,
  results: Record<AgentId, AgentTaskRuns>,
  selectedAgents: AgentId[],
) {
  const agentsMap: Record<string, AgentBenchSummary> = { ...existingAgents };
  for (const a of selectedAgents) {
    const r = results[a];
    if (Object.keys(r.default).length > 0 || Object.keys(r.codemap).length > 0) {
      agentsMap[a] = summarizeAgent(a, versions[a], r);
    }
  }
  const orderedAgents: Record<string, AgentBenchSummary> = {};
  for (const id of ALL_AGENTS) {
    const entry = agentsMap[id];
    if (entry !== undefined) {
      orderedAgents[id] = entry;
    }
  }

  const output = BenchReportSchema.parse({
    generated_at: new Date().toISOString(),
    corpus: {
      repo: "facebook/react",
      commit: REACT_COMMIT,
      indexed_files: 4584,
    },
    tasks: TASKS.map(({ id, label, short }) => ({ id, label, short })),
    payloads,
    agents: orderedAgents,
  });
  mkdirSync(join(REPO_ROOT, "docs", "_generated"), { recursive: true });
  writeFileSync(OUT_FILE, `${JSON.stringify(output, null, 2)}\n`);
  return output;
}

async function main(): Promise<void> {
  const opts = parseArgs(process.argv.slice(2));
  if (!existsSync(CODEMAP_BIN)) {
    throw new Error(`Missing release binary at ${CODEMAP_BIN}. Run: cargo build --release`);
  }
  if (!existsSync(join(REACT_CORPUS, ".git"))) {
    throw new Error(
      `Missing React corpus at ${REACT_CORPUS}. Run: cargo run --release --example agent_vs_codemap`,
    );
  }

  let existingAgents: Record<string, AgentBenchSummary> = {};
  if (opts.merge && existsSync(OUT_FILE)) {
    const parsed = ExistingBenchSchema.parse(JSON.parse(readFileSync(OUT_FILE, "utf8")));
    existingAgents = parsed.agents ?? {};
  }

  const payloads = measurePayloadBpe();
  if (opts.payloadsOnly) {
    console.log("\nPayloads-only mode complete.");
    return;
  }

  const selectedAgents = opts.only ?? ALL_AGENTS;
  const selectedTasks = opts.tasks ? TASKS.filter((t) => opts.tasks?.includes(t.id)) : TASKS;

  const versions: Record<AgentId, string> = {
    claude: `@anthropic-ai/claude-agent-sdk ${claudeAgentSdkPackage.version}`,
    codex: `@openai/codex-sdk ${codexSdkPackage.version}`,
    antigravity: cmdVersion("agy"),
    hermes: cmdVersion("hermes"),
  };

  const results: Record<AgentId, AgentTaskRuns> = {
    claude: { default: {}, codemap: {} },
    codex: { default: {}, codemap: {} },
    antigravity: { default: {}, codemap: {} },
    hermes: { default: {}, codemap: {} },
  };

  const checkpoint = () =>
    persistCheckpoint(existingAgents, payloads, versions, results, selectedAgents);

  let hermesInstalled = false;
  setupWorktrees();
  const failures: { agent: AgentId; error: string }[] = [];
  try {
    console.log(
      `\n[3/4] Running headless benchmarks across [${selectedAgents.join(", ")}] on ${String(selectedTasks.length)} tasks...`,
    );

    const pipelines: (() => Promise<void>)[] = [];

    if (selectedAgents.includes("claude")) {
      pipelines.push(async () => {
        try {
          await runSequential(selectedTasks, async (task) => {
            results.claude.default[task.id] = await runWithRetry(
              () => runClaude(task, "default", opts.timeoutMs),
              `claude / default / ${task.id}`,
            );
            checkpoint();
            results.claude.codemap[task.id] = await runWithRetry(
              () => runClaude(task, "codemap", opts.timeoutMs),
              `claude / codemap / ${task.id}`,
            );
            checkpoint();
          });
        } catch (err: unknown) {
          failures.push({
            agent: "claude",
            error: err instanceof Error ? err.message : String(err),
          });
        }
      });
    }

    if (selectedAgents.includes("codex")) {
      pipelines.push(async () => {
        try {
          await runSequential(selectedTasks, async (task) => {
            results.codex.default[task.id] = await runWithRetry(
              () => runCodex(task, "default", opts.timeoutMs),
              `codex / default / ${task.id}`,
            );
            checkpoint();
            results.codex.codemap[task.id] = await runWithRetry(
              () => runCodex(task, "codemap", opts.timeoutMs),
              `codex / codemap / ${task.id}`,
            );
            checkpoint();
          });
        } catch (err: unknown) {
          failures.push({
            agent: "codex",
            error: err instanceof Error ? err.message : String(err),
          });
        }
      });
    }

    if (selectedAgents.includes("antigravity")) {
      pipelines.push(async () => {
        try {
          await runSequential(selectedTasks, async (task) => {
            results.antigravity.default[task.id] = await runWithRetry(
              () => runAntigravity(task, "default", opts.timeoutMs),
              `antigravity / default / ${task.id}`,
            );
            checkpoint();
            results.antigravity.codemap[task.id] = await runWithRetry(
              () => runAntigravity(task, "codemap", opts.timeoutMs),
              `antigravity / codemap / ${task.id}`,
            );
            checkpoint();
          });
        } catch (err: unknown) {
          failures.push({
            agent: "antigravity",
            error: err instanceof Error ? err.message : String(err),
          });
        }
      });
    }

    if (selectedAgents.includes("hermes")) {
      pipelines.push(async () => {
        try {
          hermesEnsureGateway();
          await runSequential(selectedTasks, async (task) => {
            results.hermes.default[task.id] = await runWithRetry(
              () => runHermes(task, "default", opts.timeoutMs),
              `hermes / default / ${task.id}`,
            );
            checkpoint();
          });
          hermesInstalled = hermesInstallCodemap();
          hermesRestartGateway();
          await runSequential(selectedTasks, async (task) => {
            results.hermes.codemap[task.id] = await runWithRetry(
              () => runHermes(task, "codemap", opts.timeoutMs),
              `hermes / codemap / ${task.id}`,
            );
            checkpoint();
          });
        } catch (err: unknown) {
          failures.push({
            agent: "hermes",
            error: err instanceof Error ? err.message : String(err),
          });
        }
      });
    }

    await runSequential(pipelines, (runPipeline) => runPipeline());
  } finally {
    if (hermesInstalled) {
      hermesRemoveCodemap();
      hermesRestartGateway();
    }
    cleanupWorktrees();
  }

  console.log("\n[4/4] Finalizing docs/_generated/headless-agent-benchmarks.json...");
  checkpoint();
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
