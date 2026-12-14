#!/usr/bin/env oxnode

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import { join } from "node:path";
import { performance } from "node:perf_hooks";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StdioClientTransport } from "@modelcontextprotocol/sdk/client/stdio.js";
import { CallToolResultSchema } from "@modelcontextprotocol/sdk/types.js";
import type { ValidateFunction } from "ajv";
import { format } from "oxfmt";
import type { HyperfineExport } from "../docs/_generated/types/hyperfine-export.schema.ts";
import { codemapVersion } from "./codemap-queries.mts";
import { BENCH_ROOT, CODEMAP_BIN, corpusByName, corpusDir, ensureCorpus } from "./corpora.mts";
import {
  GRAFANA_CORPUS,
  MAX_OUTPUT_BYTES,
  REPO_ROOT,
  VSCODE_COMMIT,
  VSCODE_CORPUS,
  VSCODE_REPO,
  readVisualWidgets,
} from "./generated-inputs.mts";
import { indexFile } from "./index-snapshot.mts";
import { mapPooled } from "./oracle-graph.mts";
import type { McpLatency, ResourceRuns, ResourceTier, ResourcesReport } from "./report-types.ts";
import {
  ajv2020,
  validateDiagnostics,
  validateFileContext,
  validateHyperfineExport,
  validateImpact,
  validateOwnership,
  validateProjectInfo,
  validateRepoMap,
  validateResourcesReport,
  validateSymbolSearch,
} from "./validators.mts";

const OUT_FILE = join(REPO_ROOT, "docs", "_generated", "resources-measurements.json");
const WORK_DIR = join(BENCH_ROOT, "resources");
const MCP_CALLS = 20;
const SESSION = "resources";
const AGENT_ENV_KEYS = new Set(["CLAUDE_PROJECT_DIR", "CODEMAP_PROJECT_DIR", "PLUGIN_ROOT"]);

interface TierCorpus {
  name: string;
  repo: string;
  commit: string;
  root: string;
}

interface Tier extends TierCorpus {
  edited: string;
  appended: string;
  symbol: string;
}

function pinned(name: string): TierCorpus {
  const corpus = corpusByName(name);
  ensureCorpus(corpus);
  return { name, repo: corpus.repo, commit: corpus.commit, root: corpusDir(corpus) };
}

function ensureShallowCorpus(dir: string, repo: string, commit: string): void {
  if (!existsSync(join(dir, ".git"))) {
    mkdirSync(dir, { recursive: true });
    execFileSync("git", ["init", "-q", dir]);
    execFileSync("git", [
      "-C",
      dir,
      "fetch",
      "-q",
      "--depth",
      "1",
      `https://github.com/${repo}`,
      commit,
    ]);
    execFileSync("git", [
      "-C",
      dir,
      "-c",
      "advice.detachedHead=false",
      "-c",
      "filter.lfs.smudge=",
      "-c",
      "filter.lfs.process=",
      "-c",
      "filter.lfs.required=false",
      "checkout",
      "-q",
      "FETCH_HEAD",
    ]);
  }
  const head = execFileSync("git", ["-C", dir, "rev-parse", "HEAD"], { encoding: "utf8" }).trim();
  if (head !== commit) {
    throw new Error(
      `${dir} is at ${head}, not ${commit}; remove it so the pinned commit is fetched`,
    );
  }
  if (!existsSync(join(dir, ".codemap.toml"))) {
    execFileSync(CODEMAP_BIN, ["init", "--root", dir], { stdio: ["ignore", "ignore", "inherit"] });
  }
}

function tiers(): Tier[] {
  const widgets = readVisualWidgets();
  const grafana = widgets.corpus;
  if (!existsSync(join(GRAFANA_CORPUS, ".git"))) {
    throw new Error(`${GRAFANA_CORPUS} is missing; cargo bench --bench codemap fetches it`);
  }
  ensureShallowCorpus(VSCODE_CORPUS, VSCODE_REPO, VSCODE_COMMIT);
  const primarySymbol = widgets.symbols[0]?.query;
  if (primarySymbol === undefined) {
    throw new Error("visual-widgets.json records no symbol query");
  }
  return [
    {
      ...pinned("requests"),
      edited: "src/requests/api.py",
      appended: "RESOURCE_BENCH_%s = 1",
      symbol: "Session",
    },
    {
      ...pinned("ripgrep"),
      edited: "crates/core/main.rs",
      appended: "const RESOURCE_BENCH_%s: u8 = 1;",
      symbol: "search",
    },
    {
      name: "vscode",
      repo: VSCODE_REPO,
      commit: VSCODE_COMMIT,
      root: VSCODE_CORPUS,
      edited: "src/vs/workbench/contrib/terminal/common/terminalEnvironment.ts",
      appended: "export const resourceBench%s = 1;",
      symbol: "DisposableStore",
    },
    {
      name: "grafana",
      repo: grafana.repo,
      commit: grafana.commit,
      root: GRAFANA_CORPUS,
      edited: widgets.blast_radius.path,
      appended: "export const resourceBench%s = 1;",
      symbol: primarySymbol,
    },
  ];
}

function quote(value: string): string {
  return `'${value.replaceAll("'", "'\\''")}'`;
}

function cleanEnv(): NodeJS.ProcessEnv {
  return Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !AGENT_ENV_KEYS.has(key)),
  );
}

function codemap(root: string, args: string[]): string {
  return execFileSync(CODEMAP_BIN, [...args, "--root", root], {
    encoding: "utf8",
    env: cleanEnv(),
    maxBuffer: MAX_OUTPUT_BYTES,
  });
}

function hyperfine(
  tier: Tier,
  name: string,
  command: string,
  options: { warmup: number; runs: number; prepare?: string; conclude?: string; input?: string },
): ResourceRuns {
  const exported = join(WORK_DIR, `${tier.name}-${name}.json`);
  execFileSync(
    "hyperfine",
    [
      "--style",
      "none",
      "--warmup",
      String(options.warmup),
      "--runs",
      String(options.runs),
      "--metrics",
      "time_wall_clock,memory_peak_resident",
      "--export-json",
      exported,
      ...(options.prepare === undefined ? [] : ["--prepare", options.prepare]),
      ...(options.conclude === undefined ? [] : ["--conclude", options.conclude]),
      ...(options.input === undefined ? [] : ["--input", options.input]),
      command,
    ],
    { stdio: ["ignore", "ignore", "inherit"], env: cleanEnv() },
  );
  const parsed: unknown = JSON.parse(readFileSync(exported, "utf8"));
  if (!validateHyperfineExport(parsed)) {
    throw new Error(
      `${exported} fails its schema: ${ajv2020.errorsText(validateHyperfineExport.errors)}`,
    );
  }
  const [result] = parsed.results;
  if (result === undefined) {
    throw new Error(`${exported} holds no result`);
  }
  const wall = result.summary["time_wall_clock"];
  const rss = result.summary["memory_peak_resident"];
  if (wall === undefined || rss === undefined) {
    throw new Error(`${exported} omitted time_wall_clock or memory_peak_resident summary`);
  }
  return {
    command: command.replaceAll(`${REPO_ROOT}/`, "./").replaceAll(REPO_ROOT, "."),
    runs: wall.count,
    wall_ms_median: wall.median * 1000,
    wall_ms_min: wall.min * 1000,
    wall_ms_max: wall.max * 1000,
    peak_rss_bytes_max: rss.max,
  };
}

function hyperfineVersion(exported: string): string {
  const parsed: unknown = JSON.parse(readFileSync(exported, "utf8"));
  if (!validateHyperfineExport(parsed)) {
    throw new Error(`${exported} fails its schema`);
  }
  const typed: HyperfineExport = parsed;
  return typed.metadata.hyperfine_version;
}

function indexBytes(root: string): number {
  const db = indexFile(root);
  return [db, `${db}-wal`]
    .filter((path) => existsSync(path))
    .reduce((total, path) => total + statSync(path).size, 0);
}

function fileCounts(root: string): { source: number; tracked: number } {
  const project: unknown = JSON.parse(codemap(root, ["--json", "project"]));
  if (!validateProjectInfo(project)) {
    throw new Error(
      `codemap project for ${root} fails its schema: ${ajv2020.errorsText(validateProjectInfo.errors)}`,
    );
  }
  const source = Object.values(project.languages).reduce((total, files) => total + files, 0);
  return { source, tracked: source + project.other_files };
}

function percentile(sorted: number[], fraction: number): number {
  const value = sorted[Math.max(0, Math.ceil(fraction * sorted.length) - 1)];
  if (value === undefined) {
    throw new Error("no samples");
  }
  return value;
}

async function mcpLatency(tier: Tier): Promise<McpLatency[]> {
  const calls: { tool: string; args: object; validate: ValidateFunction }[] = [
    { tool: "project_info", args: {}, validate: validateProjectInfo },
    { tool: "repo_map", args: { limit: 20 }, validate: validateRepoMap },
    { tool: "file_context", args: { path: tier.edited }, validate: validateFileContext },
    { tool: "impact", args: { paths: [tier.edited] }, validate: validateImpact },
    { tool: "symbol_search", args: { query: tier.symbol }, validate: validateSymbolSearch },
    { tool: "ownership", args: {}, validate: validateOwnership },
    { tool: "diagnostics", args: {}, validate: validateDiagnostics },
  ];
  const client = new Client({ name: "measure-resources", version: "1" });
  await client.connect(
    new StdioClientTransport({
      command: CODEMAP_BIN,
      args: ["mcp"],
      cwd: tier.root,
      env: Object.fromEntries(
        Object.entries(cleanEnv()).flatMap(([key, value]) =>
          value === undefined ? [] : [[key, value]],
        ),
      ),
      stderr: "inherit",
    }),
  );
  try {
    return await mapPooled(calls, 1, async ({ tool, args, validate }): Promise<McpLatency> => {
      const call = async (): Promise<number> => {
        const start = performance.now();
        const reply = await client.callTool({
          name: tool,
          arguments: { ...args, repo: tier.root },
        });
        const elapsed = performance.now() - start;
        const result = CallToolResultSchema.safeParse(reply);
        if (!result.success || result.data.isError === true) {
          throw new Error(`${tier.name} ${tool} returned an error or no tool result`);
        }
        if (!validate(result.data.structuredContent)) {
          throw new Error(
            `${tier.name} ${tool} fails its output schema: ${ajv2020.errorsText(validate.errors)}`,
          );
        }
        return elapsed;
      };
      await call();
      const samples = await mapPooled(
        Array.from({ length: MCP_CALLS }, (_, index) => index),
        1,
        call,
      );
      const sorted = samples.toSorted((a, b) => a - b);
      return {
        tool,
        calls: samples.length,
        ms_p50: percentile(sorted, 0.5),
        ms_p95: percentile(sorted, 0.95),
        ms_max: percentile(sorted, 1),
      };
    });
  } finally {
    await client.close();
  }
}

async function measure(tier: Tier): Promise<ResourceTier> {
  const bin = quote(CODEMAP_BIN);
  const root = quote(tier.root);
  const edited = join(tier.root, tier.edited);
  const append = `printf ${quote(`\n${tier.appended}\n`)} "$$" >> ${quote(edited)}`;
  const revert = `git -C ${root} checkout -- ${quote(tier.edited)}`;
  const hookInput = join(WORK_DIR, `${tier.name}-post-edit.json`);
  const input = {
    session_id: SESSION,
    transcript_path: "/t",
    cwd: tier.root,
    hook_event_name: "PostToolUse",
    tool_name: "Edit",
    tool_input: { file_path: edited, old_string: "a", new_string: "b" },
    tool_response: {},
    tool_use_id: "u",
  } satisfies PostToolUseHookInput;
  writeFileSync(hookInput, JSON.stringify(input));
  try {
    const full = hyperfine(tier, "full-index", `${bin} index --full --root ${root}`, {
      warmup: 1,
      runs: 3,
    });
    const counts = fileCounts(tier.root);
    const unchanged = hyperfine(tier, "resync-unchanged", `${bin} index --root ${root}`, {
      warmup: 2,
      runs: 10,
    });
    const changed = hyperfine(tier, "resync-one-changed-file", `${bin} index --root ${root}`, {
      warmup: 1,
      runs: 10,
      prepare: append,
      conclude: revert,
    });
    codemap(tier.root, ["index"]);
    const postEdit = hyperfine(tier, "post-edit-hook", `${bin} hook post-edit`, {
      warmup: 1,
      runs: 10,
      prepare: append,
      conclude: revert,
      input: hookInput,
    });
    codemap(tier.root, ["index"]);
    return {
      name: tier.name,
      repo: tier.repo,
      commit: tier.commit,
      tracked_files: counts.tracked,
      source_files: counts.source,
      index_bytes: indexBytes(tier.root),
      full_index: full,
      resync_unchanged: unchanged,
      resync_one_changed_file: changed,
      post_edit_hook: postEdit,
      mcp: await mcpLatency(tier),
    };
  } finally {
    execFileSync("git", ["-C", tier.root, "checkout", "--", tier.edited]);
  }
}

mkdirSync(WORK_DIR, { recursive: true });
const loadBefore = os.loadavg();
const selected = tiers();
const measured: ResourceTier[] = await mapPooled(selected, 1, measure);
const [firstTier] = selected;
if (firstTier === undefined) {
  throw new Error("no tiers to measure");
}
const [cpu] = os.cpus();
const report: ResourcesReport = {
  generated_at: new Date().toISOString(),
  codemap_version: codemapVersion(),
  hyperfine_version: hyperfineVersion(join(WORK_DIR, `${firstTier.name}-full-index.json`)),
  machine: {
    platform: os.platform(),
    arch: os.arch(),
    cpu_model: cpu?.model ?? "unknown",
    cpus: os.cpus().length,
    total_memory_bytes: os.totalmem(),
    load_average_before: loadBefore,
    load_average_after: os.loadavg(),
  },
  tiers: measured,
};
if (!validateResourcesReport(report)) {
  throw new Error(
    `the resources report fails its schema: ${ajv2020.errorsText(validateResourcesReport.errors)}`,
  );
}
const formatted = await format(OUT_FILE, JSON.stringify(report));
if (formatted.errors.length > 0) {
  throw new Error(`oxfmt could not format ${OUT_FILE}: ${JSON.stringify(formatted.errors)}`);
}
writeFileSync(OUT_FILE, formatted.code);
console.log(`wrote ${OUT_FILE}`);
