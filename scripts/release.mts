#!/usr/bin/env oxnode
/**
 * Unified release automation for ast-codemap:
 *
 *   npm run release:prepare -- <X.Y.Z>      Sync all versions/manifests/schemas/OG cards + verify
 *   npm run release:verify                  Run all local Rust, Oxc/tsrs, packaging, and Blume audit gates
 *   npm run release:cut [--retag-unpublished]
 *                                           Push master + tag separately, auto-heal dropped/orphaned CI/release
 *                                           runs, and verify GitHub Release (7 assets), crates.io, and Pages.
 */

import { execFileSync, spawnSync } from "node:child_process";
import type { SpawnSyncReturns } from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { Ajv } from "ajv";
import type { ValidateFunction } from "ajv";
import { Ajv2020 } from "ajv/dist/2020.js";
import { z } from "zod";
import diagnosticsOutputSchema from "../docs/_generated/tools/diagnostics.output.schema.json" with { type: "json" };
import type { AgentPluginsManifest } from "../docs/_generated/types/agent-plugin.schema.d.ts";
import type { AgentPluginsMCPConfiguration } from "../docs/_generated/types/agent-plugins-mcp.schema.d.ts";
import type { AntigravityPluginManifest } from "../docs/_generated/types/antigravity-plugin.schema.d.ts";
import type { DiagnosticsOutputSchema } from "../docs/_generated/types/diagnostics.output.schema.d.ts";
import type { ServerJsonDefiningAModelContextProtocolMCPServer } from "../docs/_generated/types/mcp-registry-server.schema.d.ts";
import agentPluginSchema from "../schemas/manifests/agent-plugin.schema.json" with { type: "json" };
import agentPluginsMcpSchema from "../schemas/manifests/agent-plugins-mcp.schema.json" with { type: "json" };
import antigravityPluginSchema from "../schemas/manifests/antigravity-plugin.schema.json" with { type: "json" };
import mcpRegistryServerSchema from "../schemas/manifests/mcp-registry-server.schema.json" with { type: "json" };

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`Release script must execute from a .mts module, got ${import.meta.filename}`);
}

const REPO_ROOT = resolve(import.meta.dirname, "..");
const REPO_SLUG = "jmclaughlin724/ast-codemap";
const STAMP_PATH = join(REPO_ROOT, ".blume", "release-verified.json");

const CargoMetadataSchema = z.object({
  packages: z.array(
    z.object({
      name: z.string(),
      version: z.string(),
    }),
  ),
});

const BenchStampedManifestSchema = z.object({
  version: z.string(),
  benchmarks_sha256: z.string(),
});

const ReleaseStampSchema = z.object({
  version: z.string(),
  head_sha: z.string(),
  dirty: z.boolean(),
  verified_at: z.string(),
});

const WorkflowRunSchema = z.object({
  id: z.number(),
  name: z.string(),
  status: z.string(),
  conclusion: z.string().nullable().optional(),
  created_at: z.string(),
  html_url: z.string(),
  head_branch: z.string().nullable().optional(),
});

const WorkflowRunsResponseSchema = z.object({
  workflow_runs: z.array(WorkflowRunSchema).default([]),
});

const WorkflowJobSchema = z.object({
  name: z.string(),
  status: z.string(),
  conclusion: z.string().nullable().optional(),
});

const WorkflowJobsResponseSchema = z.object({
  jobs: z.array(WorkflowJobSchema).default([]),
});

const GhReleaseSchema = z.object({
  html_url: z.string(),
  published_at: z.string().nullable().optional(),
  assets: z
    .array(
      z.object({
        name: z.string(),
      }),
    )
    .default([]),
});

const ajv2020 = new Ajv2020({ strict: false, allErrors: true });
const ajvDraft07 = new Ajv({ strict: false, allErrors: true });
const validateAgentPlugin = ajv2020.compile<AgentPluginsManifest>(agentPluginSchema);
const validateAgentPluginsMcp =
  ajv2020.compile<AgentPluginsMCPConfiguration>(agentPluginsMcpSchema);
const validateAntigravityPlugin =
  ajv2020.compile<AntigravityPluginManifest>(antigravityPluginSchema);
const validateServerRegistry =
  ajvDraft07.compile<ServerJsonDefiningAModelContextProtocolMCPServer>(mcpRegistryServerSchema);
const validateDiagnostics = ajv2020.compile<DiagnosticsOutputSchema>(diagnosticsOutputSchema);

interface RunOptions {
  capture?: boolean;
  allowFailure?: boolean;
  env?: Record<string, string>;
}

interface CaptureOptions {
  quietStderr?: boolean;
}

function log(msg: string): void {
  const ts = new Date().toISOString().slice(11, 19);
  console.log(`[release ${ts}] ${msg}`);
}

function fail(msg: string): never {
  console.error(`\n[release ERROR] ${msg}`);
  process.exit(1);
}

function isStrictSemver(value: string): boolean {
  const parts = value.split(".");
  if (parts.length !== 3) return false;
  for (const part of parts) {
    if (part.length === 0) return false;
    for (let i = 0; i < part.length; i += 1) {
      const code = part.charCodeAt(i);
      if (code < 48 || code > 57) return false;
    }
  }
  return true;
}

function splitLines(text: string): string[] {
  return text.split("\n").map((line) => (line.endsWith("\r") ? line.slice(0, -1) : line));
}

function stripOuterQuotes(value: string): string {
  const trimmed = value.trim();
  if (
    trimmed.length >= 2 &&
    ((trimmed.startsWith('"') && trimmed.endsWith('"')) ||
      (trimmed.startsWith("'") && trimmed.endsWith("'")))
  ) {
    return trimmed.slice(1, -1);
  }
  return trimmed;
}

function run(cmd: string, args: string[], opts: RunOptions = {}): SpawnSyncReturns<string> {
  log(`$ ${cmd} ${args.join(" ")}`);
  const res = spawnSync(cmd, args, {
    cwd: REPO_ROOT,
    stdio: opts.capture ? ["ignore", "pipe", "pipe"] : "inherit",
    encoding: "utf8",
    env: opts.env ? { ...process.env, ...opts.env } : process.env,
  });
  if (res.error) {
    fail(`Failed to spawn ${cmd}: ${res.error.message}`);
  }
  if (res.status !== 0 && !opts.allowFailure) {
    if (opts.capture) {
      if (res.stdout) console.error(res.stdout);
      if (res.stderr) console.error(res.stderr);
    }
    fail(`Command exited with code ${String(res.status)}: ${cmd} ${args.join(" ")}`);
  }
  return res;
}

function capture(cmd: string, args: string[], opts: CaptureOptions = {}): string {
  return execFileSync(cmd, args, {
    cwd: REPO_ROOT,
    encoding: "utf8",
    stdio: ["ignore", "pipe", opts.quietStderr ? "ignore" : "pipe"],
  }).trim();
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolvePromise) => {
    setTimeout(resolvePromise, ms);
  });
}

function readCrateVersion(): string {
  const raw = capture("cargo", ["metadata", "--format-version", "1", "--no-deps"]);
  const meta = CargoMetadataSchema.parse(JSON.parse(raw));
  const pkg = meta.packages.find((entry) => entry.name === "ast-codemap");
  if (!pkg) {
    fail("cargo metadata returned no ast-codemap package");
  }
  return pkg.version;
}

function gitHeadSha(): string {
  return capture("git", ["rev-parse", "HEAD"]);
}

function gitBranch(): string {
  return capture("git", ["rev-parse", "--abbrev-ref", "HEAD"]);
}

function gitStatusPorcelain(): string {
  return capture("git", ["status", "--porcelain"]);
}

function findForbiddenMjsFiles(dir: string, relPrefix: string, found: string[]): void {
  const skipDirs = new Set([".git", "node_modules", ".blume", "target", "dist"]);
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const rel = relPrefix.length === 0 ? entry.name : `${relPrefix}/${entry.name}`;
    if (entry.isDirectory()) {
      if (skipDirs.has(entry.name)) continue;
      findForbiddenMjsFiles(join(dir, entry.name), rel, found);
    } else if (entry.isFile() && entry.name.endsWith(".mjs")) {
      found.push(rel);
    }
  }
}

function verifyNoMjsScripts(): void {
  const found: string[] = [];
  findForbiddenMjsFiles(REPO_ROOT, "", found);
  if (found.length > 0) {
    fail(`Scripts must emit .mts, not .mjs; found forbidden .mjs files: ${found.join(", ")}`);
  }
  log("✓ Verified zero .mjs files in repository");
}

function validateChangelog(version: string): void {
  const rel = `docs/changelog/v${version.replaceAll(".", "-")}.mdx`;
  const full = join(REPO_ROOT, rel);
  if (!existsSync(full)) {
    fail(
      `Missing changelog file ${rel}.\nCreate it first with frontmatter:\n` +
        `---\ntitle: ${version}\ndescription: <70..155 char summary>\ntype: changelog\n` +
        `date: "${new Date().toISOString()}"\nchangelog:\n  version: ${version}\n  category: Features\n---`,
    );
  }
  const raw = readFileSync(full, "utf8");
  if (!raw.includes(`version: ${version}`)) {
    fail(`${rel} frontmatter must include \`version: ${version}\``);
  }
  const descLine = splitLines(raw).find((line) => line.startsWith("description:"));
  if (!descLine) {
    fail(`${rel} frontmatter is missing \`description:\``);
  }
  const desc = stripOuterQuotes(descLine.slice("description:".length));
  if (desc.length < 70 || desc.length > 155) {
    fail(`${rel} description must be 70..155 chars for blume audit (got ${desc.length}): ${desc}`);
  }
  log(`✓ Validated ${rel} (description: ${desc.length} chars)`);
}

function verifyBenchStampedManifest(relPath: string, npmScript: string, version: string): void {
  const manifestPath = join(REPO_ROOT, relPath);
  if (!existsSync(manifestPath)) {
    fail(`Missing ${relPath} — run \`npm run ${npmScript}\`.`);
  }
  const manifest = BenchStampedManifestSchema.parse(JSON.parse(readFileSync(manifestPath, "utf8")));
  if (manifest.version !== version) {
    fail(
      `${relPath} version is ${manifest.version}, expected ${version} — run \`npm run ${npmScript}\`.`,
    );
  }
  const benchRaw = readFileSync(
    join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json"),
    "utf8",
  );
  const benchSha = createHash("sha256").update(benchRaw, "utf8").digest("hex");
  if (manifest.benchmarks_sha256 !== benchSha) {
    fail(
      `${relPath} benchmarks_sha256 (${manifest.benchmarks_sha256}) does not match docs/_generated/headless-agent-benchmarks.json (${benchSha}) — run \`npm run ${npmScript}\`.`,
    );
  }
  log(`✓ Verified ${relPath} (v${version}, benchmarks sha256 match)`);
}

function verifyUpstreamManifests(): void {
  const checks: { relPath: string; validate: ValidateFunction; errorsText: () => string }[] = [
    {
      relPath: "plugin.json",
      validate: validateAgentPlugin,
      errorsText: () => ajv2020.errorsText(validateAgentPlugin.errors),
    },
    {
      relPath: "mcp.json",
      validate: validateAgentPluginsMcp,
      errorsText: () => ajv2020.errorsText(validateAgentPluginsMcp.errors),
    },
    {
      relPath: "antigravity/ast-codemap/plugin.json",
      validate: validateAntigravityPlugin,
      errorsText: () => ajv2020.errorsText(validateAntigravityPlugin.errors),
    },
    {
      relPath: "server.json",
      validate: validateServerRegistry,
      errorsText: () => ajvDraft07.errorsText(validateServerRegistry.errors),
    },
  ];
  for (const check of checks) {
    const manifest: unknown = JSON.parse(readFileSync(join(REPO_ROOT, check.relPath), "utf8"));
    if (!check.validate(manifest)) {
      fail(`${check.relPath} fails its upstream schema: ${check.errorsText()}`);
    }
    log(`✓ ${check.relPath} matches its upstream schema`);
  }
}

function replaceVersionInFile(relPath: string, replacer: (before: string) => string): void {
  const full = join(REPO_ROOT, relPath);
  const before = readFileSync(full, "utf8");
  const after = replacer(before);
  if (after === before) {
    log(`  (unchanged) ${relPath}`);
    return;
  }
  writeFileSync(full, after, "utf8");
  log(`✓ Updated ${relPath}`);
}

function cmdPrepare(version: string | undefined): void {
  if (!version || !isStrictSemver(version)) {
    fail("Usage: npm run release:prepare -- <X.Y.Z> (strict semver, e.g. 0.4.0)");
  }
  validateChangelog(version);

  replaceVersionInFile("Cargo.toml", (raw) => {
    let inPackage = false;
    let replaced = false;
    const lines = splitLines(raw).map((line) => {
      const trimmed = line.trim();
      if (trimmed.startsWith("[")) {
        inPackage = trimmed === "[package]";
      } else if (
        inPackage &&
        !replaced &&
        trimmed.startsWith('version = "') &&
        trimmed.endsWith('"')
      ) {
        replaced = true;
        return `version = "${version}"`;
      }
      return line;
    });
    if (!replaced) {
      fail("Cargo.toml missing [package] version line");
    }
    return lines.join("\n");
  });

  replaceVersionInFile("plugin.json", (raw) => {
    const manifest: unknown = JSON.parse(raw);
    if (!validateAgentPlugin(manifest)) {
      fail(
        `plugin.json fails its upstream schema: ${ajv2020.errorsText(validateAgentPlugin.errors)}`,
      );
    }
    return `${JSON.stringify({ ...manifest, version }, null, 2)}\n`;
  });
  replaceVersionInFile("server.json", (raw) => {
    const manifest: unknown = JSON.parse(raw);
    if (!validateServerRegistry(manifest)) {
      fail(
        `server.json fails its upstream schema: ${ajvDraft07.errorsText(validateServerRegistry.errors)}`,
      );
    }
    return `${JSON.stringify({ ...manifest, version }, null, 2)}\n`;
  });
  replaceVersionInFile("antigravity/ast-codemap/plugin.json", (raw) => {
    const manifest: unknown = JSON.parse(raw);
    if (!validateAntigravityPlugin(manifest)) {
      fail(
        `antigravity/ast-codemap/plugin.json fails its upstream schema: ${ajv2020.errorsText(validateAntigravityPlugin.errors)}`,
      );
    }
    return `${JSON.stringify({ ...manifest, version }, null, 2)}\n`;
  });

  for (const relPath of [".claude-plugin/plugin.json", ".claude-plugin/marketplace.json"]) {
    replaceVersionInFile(relPath, (raw) => {
      let replaced = false;
      const lines = splitLines(raw).map((line) => {
        const trimmed = line.trim();
        if (!replaced && trimmed.startsWith('"version": "') && trimmed.endsWith('",')) {
          replaced = true;
          return `${line.slice(0, line.indexOf('"version"'))}"version": "${version}",`;
        }
        return line;
      });
      if (!replaced) {
        fail(`${relPath} missing a \`"version": "…",\` line`);
      }
      return lines.join("\n");
    });
  }

  const antigravitySyncedFiles: [string, string][] = [
    ["scripts/codemap", "antigravity/ast-codemap/scripts/codemap"],
    ["scripts/codemap.ps1", "antigravity/ast-codemap/scripts/codemap.ps1"],
    ["skills/ast-codemap/SKILL.md", "antigravity/ast-codemap/skills/ast-codemap/SKILL.md"],
    ["assets/logo.svg", "antigravity/ast-codemap/assets/logo.svg"],
  ];
  for (const [src, dst] of antigravitySyncedFiles) {
    copyFileSync(join(REPO_ROOT, src), join(REPO_ROOT, dst));
  }

  run("cargo", ["test", "--test", "cli", "docs_reference_is_current"], {
    env: { CODEMAP_UPDATE_DOCS: "1" },
  });
  run("cargo", ["run", "--release", "--example", "agent_vs_codemap"], {
    env: { CODEMAP_WRITE_VISUAL_WIDGETS: "1" },
  });
  run("npm", ["run", "og"]);
  run("npm", ["run", "marketing:assets"]);
  run("npx", ["oxfmt"]);

  cmdVerify({ allowDirty: true });
  log(
    `✓ Release v${version} prepared and verified locally. Review \`git status\` and commit before running \`npm run release:cut\`.`,
  );
}

function cmdVerify(opts: { allowDirty?: boolean } = {}): void {
  const allowDirty = opts.allowDirty ?? false;
  const version = readCrateVersion();
  const dirty = gitStatusPorcelain().length > 0;
  log(
    `Verifying ast-codemap v${version} (dirty=${String(dirty)}, allowDirty=${String(allowDirty)})`,
  );

  verifyNoMjsScripts();
  validateChangelog(version);
  verifyBenchStampedManifest("public/og/manifest.json", "og", version);
  verifyBenchStampedManifest("marketing/assets/manifest.json", "marketing:assets", version);
  verifyUpstreamManifests();

  run("cargo", ["fmt", "--all", "--", "--check"]);
  run("cargo", ["clippy", "--all-targets", "--", "-D", "warnings"]);
  run("cargo", ["test"]);
  run("cargo", ["build", "--release", "--locked"]);

  const verOut = capture("./scripts/codemap", ["--version"]);
  if (verOut !== `codemap ${version}`) {
    fail(`./scripts/codemap --version returned "${verOut}", expected "codemap ${version}"`);
  }
  log(`✓ ./scripts/codemap --version -> ${verOut}`);

  const diagRaw = capture("./scripts/codemap", ["diagnostics", "--json"]);
  const diag: unknown = JSON.parse(diagRaw);
  if (!validateDiagnostics(diag)) {
    fail(
      `./scripts/codemap diagnostics --json fails its output schema: ${ajv2020.errorsText(validateDiagnostics.errors)}`,
    );
  }
  if (
    diag.import_cycles.length !== 0 ||
    diag.boundary_violations.length !== 0 ||
    diag.unresolved_imports.length !== 0 ||
    diag.unparsed_files.length !== 0 ||
    diag.codeowners_errors.length !== 0
  ) {
    fail(`Self-diagnostics failed (non-empty findings): ${diagRaw}`);
  }
  log("✓ ./scripts/codemap diagnostics --json -> 0 findings");

  run("cargo", ["run", "--release", "--example", "agent_vs_codemap"]);

  const publishArgs = ["publish", "--dry-run", "--locked"];
  if (allowDirty) publishArgs.push("--allow-dirty");
  run("cargo", publishArgs);

  run("npx", ["oxfmt", "--check"]);
  run("npx", [
    "oxlint",
    "--type-aware",
    "--type-check",
    "--deny-warnings",
    "--disable-nested-config",
    "--no-ignore",
    "--report-unused-disable-directives-severity",
    "error",
    "--format=agent",
  ]);
  run("claude", ["plugin", "validate", "--strict", "--profile", "directory", "."]);
  run("claude", ["plugin", "validate", "--strict", ".claude-plugin/marketplace.json"]);
  run("agy", ["plugin", "validate", "antigravity/ast-codemap", "--strict"]);

  run("npm", ["run", "doctor"]);
  run("npm", ["run", "check"]);
  run("npm", ["run", "validate"]);
  run("npm", ["run", "build"]);
  run("npm", ["run", "audit"]);
  run("npx", ["tsrs", "-p", ".", "--noEmit"]);

  mkdirSync(join(REPO_ROOT, ".blume"), { recursive: true });
  const stamp = ReleaseStampSchema.parse({
    version,
    head_sha: gitHeadSha(),
    dirty,
    verified_at: new Date().toISOString(),
  });
  writeFileSync(STAMP_PATH, `${JSON.stringify(stamp, null, 2)}\n`, "utf8");
  log(`✓ All verification gates passed for v${version} (${stamp.head_sha.slice(0, 7)})`);
}

async function fetchHttpStatus(
  url: string,
  headers: Record<string, string> = {},
): Promise<{ status: number }> {
  const res = await fetch(url, { headers });
  return { status: res.status };
}

function listRunsForSha(sha: string) {
  const raw = capture("gh", ["api", `repos/${REPO_SLUG}/actions/runs?head_sha=${sha}&per_page=30`]);
  return WorkflowRunsResponseSchema.parse(JSON.parse(raw)).workflow_runs;
}

function getRunJobs(runId: number) {
  const raw = capture("gh", [
    "api",
    `repos/${REPO_SLUG}/actions/runs/${String(runId)}/jobs?per_page=50`,
  ]);
  return WorkflowJobsResponseSchema.parse(JSON.parse(raw)).jobs;
}

function getRun(runId: number) {
  const raw = capture("gh", ["api", `repos/${REPO_SLUG}/actions/runs/${String(runId)}`]);
  return WorkflowRunSchema.parse(JSON.parse(raw));
}

interface WaitWorkflowArgs {
  workflowFile: string;
  workflowName: string;
  sha: string;
  dispatchArgs: string[];
  minCreatedAtMs: number;
  timeoutMs?: number;
}

async function waitForWorkflowRun({
  workflowFile,
  workflowName,
  sha,
  dispatchArgs,
  minCreatedAtMs,
  timeoutMs = 25 * 60_000,
}: WaitWorkflowArgs) {
  const start = Date.now();
  let dispatched = false;
  let activeRunId: number | null = null;
  let queuedSinceMs: number | null = null;

  async function poll() {
    if (Date.now() - start >= timeoutMs) {
      fail(
        `Timed out waiting for ${workflowName} (last run: ${activeRunId === null ? "none" : String(activeRunId)})`,
      );
    }

    const runs = listRunsForSha(sha).filter(
      (r) =>
        r.name === workflowName &&
        Date.parse(r.created_at) >= minCreatedAtMs - 10_000 &&
        r.conclusion !== "cancelled",
    );

    let candidate =
      runs.find((r) => r.status === "completed" && r.conclusion === "success") ??
      runs.find((r) => r.status === "in_progress") ??
      runs.find((r) => r.status === "queued") ??
      runs[0];

    if (candidate && candidate.conclusion === "startup_failure") {
      log(
        `⚠ ${workflowName} run ${String(candidate.id)} hit startup_failure; dispatching cleanly…`,
      );
      candidate = undefined;
    }

    if (!candidate) {
      if (!dispatched && Date.now() - start > 30_000) {
        log(`Dispatching ${workflowFile} (${dispatchArgs.join(" ")})…`);
        run("gh", ["workflow", "run", workflowFile, ...dispatchArgs]);
        dispatched = true;
        queuedSinceMs = Date.now();
      }
      await sleep(10_000);
      return poll();
    }

    activeRunId = candidate.id;
    const runObj = getRun(activeRunId);
    const jobs = getRunJobs(activeRunId);

    if (runObj.status === "completed") {
      if (runObj.conclusion === "success") {
        log(
          `✓ ${workflowName} run ${String(activeRunId)} completed with success (${runObj.html_url})`,
        );
        return runObj;
      }
      const failedJobs = jobs
        .filter((j) => j.conclusion && j.conclusion !== "success" && j.conclusion !== "skipped")
        .map((j) => `${j.name}=${j.conclusion ?? "unknown"}`)
        .join(", ");
      fail(
        `${workflowName} run ${String(activeRunId)} finished with conclusion=${runObj.conclusion ?? "unknown"} (${failedJobs || "see URL"}): ${runObj.html_url}`,
      );
    }

    if (runObj.status === "queued" && jobs.length === 0) {
      queuedSinceMs ??= Date.now();
      const stuckSec = Math.round((Date.now() - queuedSinceMs) / 1000);
      log(
        `… ${workflowName} run ${String(activeRunId)} queued (0 jobs initialized, ${String(stuckSec)}s)`,
      );
      if (stuckSec >= 120 && !dispatched) {
        log(
          `⚠ ${workflowName} run ${String(activeRunId)} appears orphaned (0 jobs after ${String(stuckSec)}s); cancelling and re-dispatching…`,
        );
        run("gh", ["run", "cancel", String(activeRunId)], { allowFailure: true, capture: true });
        run("gh", ["workflow", "run", workflowFile, ...dispatchArgs]);
        dispatched = true;
        queuedSinceMs = Date.now();
      }
    } else {
      queuedSinceMs = null;
      const summary = jobs.map((j) => `${j.name}:${j.conclusion || j.status}`).join(" | ");
      log(`… ${workflowName} run ${String(activeRunId)} [${runObj.status}] ${summary}`);
    }

    await sleep(15_000);
    return poll();
  }

  return poll();
}

async function cmdCut(opts: { retagUnpublished?: boolean } = {}): Promise<void> {
  const retagUnpublished = opts.retagUnpublished ?? false;
  const version = readCrateVersion();
  const tag = `v${version}`;

  if (gitBranch() !== "master") {
    fail(`Releases must be cut from master (currently on ${gitBranch()}).`);
  }
  const porcelain = gitStatusPorcelain();
  if (porcelain.length > 0) {
    fail(
      `Working tree is not clean. Commit or stash all changes before cutting ${tag}:\n${porcelain}`,
    );
  }

  const head = gitHeadSha();
  let alreadyVerified = false;
  if (existsSync(STAMP_PATH)) {
    try {
      const stamp = ReleaseStampSchema.parse(JSON.parse(readFileSync(STAMP_PATH, "utf8")));
      if (stamp.head_sha === head && stamp.version === version && !stamp.dirty) {
        alreadyVerified = true;
        log(
          `✓ Reusing fresh verification stamp for ${tag} @ ${head.slice(0, 7)} (${stamp.verified_at})`,
        );
      }
    } catch {
      // ignore corrupted stamp
    }
  }
  if (!alreadyVerified) {
    cmdVerify({ allowDirty: false });
  }

  const crateCheck = await fetchHttpStatus(
    `https://crates.io/api/v1/crates/ast-codemap/${version}`,
    {
      "User-Agent": "ast-codemap-release-script",
    },
  );
  const ghReleaseExists =
    run("gh", ["api", `repos/${REPO_SLUG}/releases/tags/${tag}`], {
      capture: true,
      allowFailure: true,
    }).status === 0;

  if (crateCheck.status === 200 && ghReleaseExists) {
    log(`✓ ${tag} is already live on both GitHub Releases and crates.io.`);
    return;
  }

  if (retagUnpublished) {
    if (crateCheck.status === 200 || ghReleaseExists) {
      fail(
        `Refusing --retag-unpublished because ${tag} is already partially published (crates.io=${String(crateCheck.status)}, ghRelease=${String(ghReleaseExists)}).`,
      );
    }
    log(
      `Cleaning up unpublished tag ${tag} and any stuck runs before re-tagging ${head.slice(0, 7)}…`,
    );
    const existingRaw = capture("gh", [
      "api",
      `repos/${REPO_SLUG}/actions/workflows/release.yml/runs?per_page=10`,
    ]);
    const existingRuns = WorkflowRunsResponseSchema.parse(JSON.parse(existingRaw)).workflow_runs;
    for (const r of existingRuns) {
      if (r.head_branch === tag && r.status !== "completed") {
        log(`  Cancelling stale Release binaries run ${String(r.id)} (${r.status})…`);
        run("gh", ["run", "cancel", String(r.id)], { allowFailure: true, capture: true });
      }
    }
    const remoteHasTag =
      capture("git", ["ls-remote", "--tags", "origin", `refs/tags/${tag}`]).length > 0;
    if (remoteHasTag) {
      run("git", ["push", "origin", `:refs/tags/${tag}`]);
    }
    const localHasTag =
      run("git", ["rev-parse", "-q", "--verify", `refs/tags/${tag}`], {
        capture: true,
        allowFailure: true,
      }).status === 0;
    if (localHasTag) {
      run("git", ["tag", "-d", tag]);
    }
  }

  const cutStartMs = Date.now();

  run("git", ["push", "origin", "master"]);

  const localTagExists =
    run("git", ["rev-parse", "-q", "--verify", `refs/tags/${tag}`], {
      capture: true,
      allowFailure: true,
    }).status === 0;
  if (!localTagExists) {
    run("git", ["tag", "-a", tag, "-m", `Release ast-codemap ${tag}`]);
  }
  const tagTarget = capture("git", ["rev-list", "-n", "1", tag]);
  if (tagTarget !== head) {
    fail(
      `Local tag ${tag} points to ${tagTarget}, not HEAD ${head}. Pass --retag-unpublished if unpublished.`,
    );
  }
  run("git", ["push", "origin", tag]);

  const releaseRun = await waitForWorkflowRun({
    workflowFile: "release.yml",
    workflowName: "Release binaries",
    sha: head,
    dispatchArgs: ["--ref", "master", "-f", `tag=${tag}`, "-f", "publish_crate=true"],
    minCreatedAtMs: cutStartMs,
    timeoutMs: 30 * 60_000,
  });

  const ghRel = GhReleaseSchema.parse(
    JSON.parse(capture("gh", ["api", `repos/${REPO_SLUG}/releases/tags/${tag}`])),
  );
  const assetNames = ghRel.assets.map((a) => a.name).toSorted();
  if (assetNames.length !== 7 || !assetNames.includes("SHA256SUMS")) {
    fail(
      `Expected 7 assets (6 archives + SHA256SUMS) on GitHub Release ${tag}, found ${String(assetNames.length)}: ${assetNames.join(", ")}`,
    );
  }
  log(`✓ GitHub Release ${tag} verified (${String(assetNames.length)} assets): ${ghRel.html_url}`);

  async function pollCratesIo(attempt: number): Promise<boolean> {
    if (attempt > 6) return false;
    const check = await fetchHttpStatus(`https://crates.io/api/v1/crates/ast-codemap/${version}`, {
      "User-Agent": "ast-codemap-release-script",
    });
    if (check.status === 200) {
      return true;
    }
    log(
      `… Waiting for crates.io index for ast-codemap ${version} (HTTP ${String(check.status)}, attempt ${String(attempt)}/6)`,
    );
    await sleep(5_000);
    return pollCratesIo(attempt + 1);
  }
  const crateLive = await pollCratesIo(1);
  if (!crateLive) {
    fail(
      `ast-codemap ${version} did not appear on crates.io after Release binaries run ${String(releaseRun.id)}`,
    );
  }
  log(`✓ crates.io verified: https://crates.io/crates/ast-codemap/${version}`);

  await waitForWorkflowRun({
    workflowFile: "docs.yml",
    workflowName: "Deploy docs to Pages",
    sha: head,
    dispatchArgs: ["--ref", "master"],
    minCreatedAtMs: Date.parse(ghRel.published_at || releaseRun.created_at),
    timeoutMs: 10 * 60_000,
  });

  await waitForWorkflowRun({
    workflowFile: "ci.yml",
    workflowName: "CI",
    sha: head,
    dispatchArgs: ["--ref", "master"],
    minCreatedAtMs: cutStartMs,
    timeoutMs: 15 * 60_000,
  });

  log(
    `✓ RELEASE ${tag} COMPLETE — GitHub Release (7 assets), crates.io, CI, and GitHub Pages are all verified green.`,
  );
}

async function main(): Promise<void> {
  const [sub, ...rest] = process.argv.slice(2);
  if (sub === "prepare") {
    cmdPrepare(rest[0]);
  } else if (sub === "verify") {
    cmdVerify({ allowDirty: rest.includes("--allow-dirty") });
  } else if (sub === "cut") {
    await cmdCut({ retagUnpublished: rest.includes("--retag-unpublished") });
  } else {
    fail(
      "Usage: oxnode ./scripts/release.mts <prepare <X.Y.Z> | verify [--allow-dirty] | cut [--retag-unpublished]>",
    );
  }
}

main().catch((err: unknown) => {
  fail(err instanceof Error ? (err.stack ?? err.message) : String(err));
});
