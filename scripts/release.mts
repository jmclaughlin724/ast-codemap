#!/usr/bin/env oxnode
/**
 * Unified release automation for ast-codemap:
 *
 *   npm run release:prepare -- <X.Y.Z>      Sync all versions/manifests/schemas/OG cards + verify
 *   npm run release:verify                  Run all local Rust, Oxc/tsrs, packaging, and Blume audit gates
 *   npm run release:cut [--retag-unpublished]
 *                                           Push master + tag separately, auto-heal dropped/orphaned CI/release
 *                                           runs, and verify the GitHub Release assets against its SHA256SUMS, crates.io, and Pages.
 */

import { execFileSync, spawnSync } from "node:child_process";
import type {
  ExecFileSyncOptions,
  ExecFileSyncOptionsWithStringEncoding,
  SpawnSyncOptions,
} from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { setTimeout } from "node:timers/promises";
import type { ValidateFunction } from "ajv";
import { Octokit } from "@octokit/rest";
import { REPO_ROOT, readBenchReport, readPluginVersion } from "./generated-inputs.mts";
import type { MarketingManifest, OgManifest, ReleaseStamp } from "./report-types.ts";
import {
  ajv2020,
  validateAgentPlugin,
  validateAgentPluginsMcp,
  validateAntigravityPlugin,
  validateClaudeCodeMarketplace,
  validateClaudeCodePlugin,
  validateDiagnostics,
  validateMarketingManifest,
  validateOgManifest,
  validateReleaseStamp,
  validateServerRegistry,
} from "./validators.mts";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`Release script must execute from a .mts module, got ${import.meta.filename}`);
}

const REPO_OWNER = "jmclaughlin724";
const REPO_NAME = "ast-codemap";
const STAMP_PATH = join(REPO_ROOT, ".blume", "release-verified.json");

/** A gate's output goes to this terminal; `execFileSync` throws on a non-zero exit. */
const INHERIT: ExecFileSyncOptions = { cwd: REPO_ROOT, stdio: "inherit" };
/** `execFileSync` returns stdout; on a non-zero exit it throws with the captured stderr. */
const CAPTURE: ExecFileSyncOptionsWithStringEncoding = {
  cwd: REPO_ROOT,
  encoding: "utf8",
  stdio: ["ignore", "pipe", "pipe"],
};
/** For a command whose failure is an answer, read through `spawnSync(...).status`. */
const QUIET: SpawnSyncOptions = { cwd: REPO_ROOT, stdio: "ignore" };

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

function verifyNoJavaScriptFiles(): void {
  const found = execFileSync(
    "git",
    ["ls-files", "-co", "--exclude-standard", "--", "*.mjs", "*.cjs", "*.js", "*.jsx"],
    CAPTURE,
  ).trim();
  if (found.length > 0) {
    throw new Error(`Scripts are .mts; found JavaScript files: ${found.split("\n").join(", ")}`);
  }
  console.log("✓ Verified zero JavaScript files in repository");
}

function validateChangelog(version: string): void {
  const rel = `docs/changelog/v${version.replaceAll(".", "-")}.mdx`;
  const full = join(REPO_ROOT, rel);
  if (!existsSync(full)) {
    throw new Error(
      `Missing changelog file ${rel}.\nCreate it first with frontmatter:\n` +
        `---\ntitle: ${version}\ndescription: <70..155 char summary>\ntype: changelog\n` +
        `date: "${new Date().toISOString()}"\nchangelog:\n  version: ${version}\n  category: Features\n---`,
    );
  }
  console.log(`✓ Found ${rel}; \`cargo test\` and \`blume audit\` validate its frontmatter`);
}

function verifyBenchStampedManifest(
  relPath: string,
  npmScript: string,
  version: string,
  benchSha256: string,
  validate: ValidateFunction<OgManifest | MarketingManifest>,
): void {
  const manifestPath = join(REPO_ROOT, relPath);
  if (!existsSync(manifestPath)) {
    throw new Error(`Missing ${relPath} — run \`npm run ${npmScript}\`.`);
  }
  const manifest: unknown = JSON.parse(readFileSync(manifestPath, "utf8"));
  if (!validate(manifest)) {
    throw new Error(
      `${relPath} fails its schema: ${ajv2020.errorsText(validate.errors)} — run \`npm run ${npmScript}\`.`,
    );
  }
  if (manifest.version !== version) {
    throw new Error(
      `${relPath} version is ${manifest.version}, expected ${version} — run \`npm run ${npmScript}\`.`,
    );
  }
  if (manifest.benchmarks_sha256 !== benchSha256) {
    throw new Error(
      `${relPath} benchmarks_sha256 (${manifest.benchmarks_sha256}) does not match docs/_generated/headless-agent-benchmarks.json (${benchSha256}) — run \`npm run ${npmScript}\`.`,
    );
  }
  console.log(`✓ Verified ${relPath} (v${version}, benchmarks sha256 match)`);
}

function verifyUpstreamManifests(): void {
  const checks: { relPath: string; validate: ValidateFunction }[] = [
    { relPath: "plugin.json", validate: validateAgentPlugin },
    { relPath: "mcp.json", validate: validateAgentPluginsMcp },
    { relPath: "codex/ast-codemap/plugin.json", validate: validateAgentPlugin },
    { relPath: "antigravity/ast-codemap/plugin.json", validate: validateAntigravityPlugin },
    { relPath: "server.json", validate: validateServerRegistry },
    {
      relPath: "claude/ast-codemap/.claude-plugin/plugin.json",
      validate: validateClaudeCodePlugin,
    },
    { relPath: ".claude-plugin/marketplace.json", validate: validateClaudeCodeMarketplace },
  ];
  for (const check of checks) {
    const manifest: unknown = JSON.parse(readFileSync(join(REPO_ROOT, check.relPath), "utf8"));
    if (!check.validate(manifest)) {
      throw new Error(
        `${check.relPath} fails its upstream schema: ${ajv2020.errorsText(check.validate.errors)}`,
      );
    }
    console.log(`✓ ${check.relPath} matches its upstream schema`);
  }
}

function replaceVersionInFile(relPath: string, replacer: (before: string) => string): void {
  const full = join(REPO_ROOT, relPath);
  const before = readFileSync(full, "utf8");
  const after = replacer(before);
  if (after === before) {
    console.log(`  (unchanged) ${relPath}`);
    return;
  }
  writeFileSync(full, after, "utf8");
  console.log(`✓ Updated ${relPath}`);
}

/** Sets a JSON manifest's `version` after checking the manifest against its upstream schema. */
function replaceManifestVersion<T extends object>(
  relPath: string,
  validate: ValidateFunction<T>,
  version: string,
): void {
  replaceVersionInFile(relPath, (raw) => {
    const manifest: unknown = JSON.parse(raw);
    if (!validate(manifest)) {
      throw new Error(
        `${relPath} fails its upstream schema: ${ajv2020.errorsText(validate.errors)}`,
      );
    }
    return `${JSON.stringify({ ...manifest, version }, null, 2)}\n`;
  });
}

function cmdPrepare(version: string | undefined): void {
  if (!version || !isStrictSemver(version)) {
    throw new Error("Usage: npm run release:prepare -- <X.Y.Z> (strict semver, e.g. 0.4.0)");
  }
  validateChangelog(version);

  replaceVersionInFile("Cargo.toml", (raw) => {
    let inPackage = false;
    let replaced = false;
    const lines = raw.split("\n").map((line) => {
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
      throw new Error("Cargo.toml missing [package] version line");
    }
    return lines.join("\n");
  });

  replaceManifestVersion("plugin.json", validateAgentPlugin, version);
  replaceManifestVersion("codex/ast-codemap/plugin.json", validateAgentPlugin, version);
  replaceManifestVersion("server.json", validateServerRegistry, version);
  replaceManifestVersion("antigravity/ast-codemap/plugin.json", validateAntigravityPlugin, version);

  // Claude Code reads the manifest's version before the marketplace entry's
  // (code.claude.com/docs/en/plugins/loading.md, "How Claude Code computes the version"), so
  // the Claude Code manifest holds the plugin's only version.
  for (const relPath of ["claude/ast-codemap/.claude-plugin/plugin.json"]) {
    replaceVersionInFile(relPath, (raw) => {
      let replaced = false;
      const lines = raw.split("\n").map((line) => {
        const trimmed = line.trim();
        if (!replaced && trimmed.startsWith('"version": "') && trimmed.endsWith('",')) {
          replaced = true;
          return `${line.slice(0, line.indexOf('"version"'))}"version": "${version}",`;
        }
        return line;
      });
      if (!replaced) {
        throw new Error(`${relPath} missing a \`"version": "…",\` line`);
      }
      return lines.join("\n");
    });
  }

  // Each agent's plugin folder holds copies, because Claude Code rejects a component path or
  // symlink that leads outside the plugin (code.claude.com/docs/en/plugins/loading.md, "Paths
  // that escape the plugin directory") and each agent caches only its plugin folder.
  const pluginSyncedFiles: [string, string][] = [
    ["scripts/codemap", "claude/ast-codemap/scripts/codemap"],
    ["skills/ast-codemap/SKILL.md", "claude/ast-codemap/skills/ast-codemap/SKILL.md"],
    ["scripts/codemap", "codex/ast-codemap/scripts/codemap"],
    ["scripts/codemap.ps1", "codex/ast-codemap/scripts/codemap.ps1"],
    ["skills/ast-codemap/SKILL.md", "codex/ast-codemap/skills/ast-codemap/SKILL.md"],
    ["mcp.json", "codex/ast-codemap/mcp.json"],
    ["assets/icon.png", "codex/ast-codemap/assets/icon.png"],
    ["scripts/codemap", "antigravity/ast-codemap/scripts/codemap"],
    ["scripts/codemap.ps1", "antigravity/ast-codemap/scripts/codemap.ps1"],
    ["skills/ast-codemap/SKILL.md", "antigravity/ast-codemap/skills/ast-codemap/SKILL.md"],
    ["assets/logo.svg", "antigravity/ast-codemap/assets/logo.svg"],
    // Hermes installs a repository subdirectory and scans only that folder (`hermes plugins
    // install owner/repo/path`; Hermes `hermes_cli/plugins_cmd.py`, `_resolve_git_url`).
    ["plugin.json", "hermes/ast-codemap/plugin.json"],
    ["mcp.json", "hermes/ast-codemap/mcp.json"],
    ["scripts/codemap", "hermes/ast-codemap/scripts/codemap"],
    ["skills/ast-codemap/SKILL.md", "hermes/ast-codemap/skills/ast-codemap/SKILL.md"],
  ];
  for (const [src, dst] of pluginSyncedFiles) {
    mkdirSync(dirname(join(REPO_ROOT, dst)), { recursive: true });
    copyFileSync(join(REPO_ROOT, src), join(REPO_ROOT, dst));
  }

  execFileSync("cargo", ["test", "--test", "cli", "docs_reference_is_current"], {
    ...INHERIT,
    env: { ...process.env, CODEMAP_UPDATE_DOCS: "1" },
  });
  execFileSync("cargo", ["run", "--release", "--example", "agent_vs_codemap"], {
    ...INHERIT,
    env: { ...process.env, CODEMAP_WRITE_VISUAL_WIDGETS: "1" },
  });
  execFileSync("npm", ["run", "og"], INHERIT);
  execFileSync("npm", ["run", "marketing:assets"], INHERIT);
  execFileSync("npx", ["oxfmt"], INHERIT);

  cmdVerify({ allowDirty: true });
  console.log(
    `✓ Release v${version} prepared and verified locally. Review \`git status\` and commit before running \`npm run release:cut\`.`,
  );
}

function cmdVerify(opts: { allowDirty?: boolean } = {}): void {
  const allowDirty = opts.allowDirty ?? false;
  const version = readPluginVersion();
  const dirty = execFileSync("git", ["status", "--porcelain"], CAPTURE).trim().length > 0;
  console.log(
    `Verifying ast-codemap v${version} (dirty=${String(dirty)}, allowDirty=${String(allowDirty)})`,
  );

  verifyNoJavaScriptFiles();
  validateChangelog(version);
  const benchSha256 = readBenchReport().sha256;
  verifyBenchStampedManifest(
    "public/og/manifest.json",
    "og",
    version,
    benchSha256,
    validateOgManifest,
  );
  verifyBenchStampedManifest(
    "marketing/assets/manifest.json",
    "marketing:assets",
    version,
    benchSha256,
    validateMarketingManifest,
  );
  verifyUpstreamManifests();

  execFileSync("cargo", ["fmt", "--all", "--", "--check"], INHERIT);
  execFileSync("cargo", ["clippy", "--all-targets", "--", "-D", "warnings"], INHERIT);
  execFileSync("cargo", ["test"], INHERIT);
  execFileSync("cargo", ["build", "--release", "--locked"], INHERIT);

  const verOut = execFileSync("./scripts/codemap", ["--version"], CAPTURE).trim();
  if (verOut !== `codemap ${version}`) {
    throw new Error(
      `./scripts/codemap --version returned "${verOut}", expected "codemap ${version}"`,
    );
  }
  console.log(`✓ ./scripts/codemap --version -> ${verOut}`);

  const diagRaw = execFileSync("./scripts/codemap", ["diagnostics", "--json"], CAPTURE).trim();
  const diag: unknown = JSON.parse(diagRaw);
  if (!validateDiagnostics(diag)) {
    throw new Error(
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
    throw new Error(`Self-diagnostics failed (non-empty findings): ${diagRaw}`);
  }
  console.log("✓ ./scripts/codemap diagnostics --json -> 0 findings");

  execFileSync("cargo", ["run", "--release", "--example", "agent_vs_codemap"], INHERIT);

  // The dry-run builds the packaged copy. In the shared target directory that build takes the
  // work tree's own units, and cargo then calls them fresh after a source edit.
  const publishArgs = ["publish", "--dry-run", "--locked", "--target-dir", "target/publish-verify"];
  if (allowDirty) publishArgs.push("--allow-dirty");
  execFileSync("cargo", publishArgs, INHERIT);

  execFileSync("npm", ["run", "format:check"], INHERIT);
  execFileSync("npm", ["run", "lint"], INHERIT);
  execFileSync(
    "claude",
    ["plugin", "validate", "--strict", "--profile", "directory", "claude/ast-codemap"],
    INHERIT,
  );
  execFileSync(
    "claude",
    ["plugin", "validate", "--strict", ".claude-plugin/marketplace.json"],
    INHERIT,
  );
  execFileSync("agy", ["plugin", "validate", "antigravity/ast-codemap", "--strict"], INHERIT);

  execFileSync("npm", ["run", "doctor"], INHERIT);
  execFileSync("npm", ["run", "check"], INHERIT);
  execFileSync("npm", ["run", "validate"], INHERIT);
  execFileSync("npm", ["run", "build"], INHERIT);
  execFileSync("npm", ["run", "audit"], INHERIT);
  execFileSync("npm", ["run", "typecheck"], INHERIT);

  mkdirSync(join(REPO_ROOT, ".blume"), { recursive: true });
  const stamp: ReleaseStamp = {
    version,
    head_sha: execFileSync("git", ["rev-parse", "HEAD"], CAPTURE).trim(),
    dirty,
    verified_at: new Date().toISOString(),
  };
  writeFileSync(STAMP_PATH, `${JSON.stringify(stamp, null, 2)}\n`, "utf8");
  console.log(`✓ All verification gates passed for v${version} (${stamp.head_sha.slice(0, 7)})`);
}

interface WaitWorkflowArgs {
  octokit: Octokit;
  workflowFile: string;
  workflowName: string;
  sha: string;
  dispatchArgs: string[];
  minCreatedAtMs: number;
  timeoutMs?: number;
}

async function waitForWorkflowRun({
  octokit,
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
      throw new Error(
        `Timed out waiting for ${workflowName} (last run: ${activeRunId === null ? "none" : String(activeRunId)})`,
      );
    }

    const listed = await octokit.rest.actions.listWorkflowRunsForRepo({
      owner: REPO_OWNER,
      repo: REPO_NAME,
      head_sha: sha,
      per_page: 30,
    });
    const runs = listed.data.workflow_runs.filter(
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
      console.log(
        `⚠ ${workflowName} run ${String(candidate.id)} hit startup_failure; dispatching cleanly…`,
      );
      candidate = undefined;
    }

    if (!candidate) {
      if (!dispatched && Date.now() - start > 30_000) {
        console.log(`Dispatching ${workflowFile} (${dispatchArgs.join(" ")})…`);
        execFileSync("gh", ["workflow", "run", workflowFile, ...dispatchArgs], INHERIT);
        dispatched = true;
        queuedSinceMs = Date.now();
      }
      await setTimeout(10_000);
      return poll();
    }

    activeRunId = candidate.id;
    const runObj = (
      await octokit.rest.actions.getWorkflowRun({
        owner: REPO_OWNER,
        repo: REPO_NAME,
        run_id: activeRunId,
      })
    ).data;
    const jobs = (
      await octokit.rest.actions.listJobsForWorkflowRun({
        owner: REPO_OWNER,
        repo: REPO_NAME,
        run_id: activeRunId,
        per_page: 50,
      })
    ).data.jobs;

    if (runObj.status === "completed") {
      if (runObj.conclusion === "success") {
        console.log(
          `✓ ${workflowName} run ${String(activeRunId)} completed with success (${runObj.html_url})`,
        );
        return runObj;
      }
      const failedJobs = jobs
        .filter((j) => j.conclusion && j.conclusion !== "success" && j.conclusion !== "skipped")
        .map((j) => `${j.name}=${j.conclusion ?? "unknown"}`)
        .join(", ");
      throw new Error(
        `${workflowName} run ${String(activeRunId)} finished with conclusion=${runObj.conclusion ?? "unknown"} (${failedJobs || "see URL"}): ${runObj.html_url}`,
      );
    }

    if (runObj.status === "queued" && jobs.length === 0) {
      queuedSinceMs ??= Date.now();
      const stuckSec = Math.round((Date.now() - queuedSinceMs) / 1000);
      console.log(
        `… ${workflowName} run ${String(activeRunId)} queued (0 jobs initialized, ${String(stuckSec)}s)`,
      );
      if (stuckSec >= 120 && !dispatched) {
        console.log(
          `⚠ ${workflowName} run ${String(activeRunId)} appears orphaned (0 jobs after ${String(stuckSec)}s); cancelling and re-dispatching…`,
        );
        spawnSync("gh", ["run", "cancel", String(activeRunId)], QUIET);
        execFileSync("gh", ["workflow", "run", workflowFile, ...dispatchArgs], INHERIT);
        dispatched = true;
        queuedSinceMs = Date.now();
      }
    } else {
      queuedSinceMs = null;
      const summary = jobs.map((j) => `${j.name}:${j.conclusion || j.status}`).join(" | ");
      console.log(`… ${workflowName} run ${String(activeRunId)} [${runObj.status}] ${summary}`);
    }

    await setTimeout(15_000);
    return poll();
  }

  return poll();
}

async function cmdCut(opts: { retagUnpublished?: boolean } = {}): Promise<void> {
  const retagUnpublished = opts.retagUnpublished ?? false;
  const version = readPluginVersion();
  const tag = `v${version}`;

  const branch = execFileSync("git", ["rev-parse", "--abbrev-ref", "HEAD"], CAPTURE).trim();
  if (branch !== "master") {
    throw new Error(`Releases must be cut from master (currently on ${branch}).`);
  }
  const porcelain = execFileSync("git", ["status", "--porcelain"], CAPTURE).trim();
  if (porcelain.length > 0) {
    throw new Error(
      `Working tree is not clean. Commit or stash all changes before cutting ${tag}:\n${porcelain}`,
    );
  }

  const head = execFileSync("git", ["rev-parse", "HEAD"], CAPTURE).trim();
  let alreadyVerified = false;
  if (existsSync(STAMP_PATH)) {
    const stamp: unknown = JSON.parse(readFileSync(STAMP_PATH, "utf8"));
    if (!validateReleaseStamp(stamp)) {
      throw new Error(
        `${STAMP_PATH} fails its schema: ${ajv2020.errorsText(validateReleaseStamp.errors)} — delete it and run \`npm run release:verify\`.`,
      );
    }
    if (stamp.head_sha === head && stamp.version === version && !stamp.dirty) {
      alreadyVerified = true;
      console.log(
        `✓ Reusing fresh verification stamp for ${tag} @ ${head.slice(0, 7)} (${stamp.verified_at})`,
      );
    }
  }
  if (!alreadyVerified) {
    cmdVerify({ allowDirty: false });
  }

  const crateRelease = new Request(`https://crates.io/api/v1/crates/ast-codemap/${version}`, {
    headers: { "User-Agent": "ast-codemap-release-script" },
  });
  const crateCheck = await fetch(crateRelease);
  const octokit = new Octokit({ auth: execFileSync("gh", ["auth", "token"], CAPTURE).trim() });
  const releases = await octokit.rest.repos.listReleases({
    owner: REPO_OWNER,
    repo: REPO_NAME,
    per_page: 100,
  });
  const ghReleaseExists = releases.data.some((release) => release.tag_name === tag);

  if (crateCheck.status === 200 && ghReleaseExists) {
    console.log(`✓ ${tag} is already live on both GitHub Releases and crates.io.`);
    return;
  }

  const localTagExists =
    spawnSync("git", ["rev-parse", "-q", "--verify", `refs/tags/${tag}`], QUIET).status === 0;

  if (retagUnpublished) {
    if (crateCheck.status === 200 || ghReleaseExists) {
      throw new Error(
        `Refusing --retag-unpublished because ${tag} is already partially published (crates.io=${String(crateCheck.status)}, ghRelease=${String(ghReleaseExists)}).`,
      );
    }
    console.log(
      `Cleaning up unpublished tag ${tag} and any stuck runs before re-tagging ${head.slice(0, 7)}…`,
    );
    const existing = await octokit.rest.actions.listWorkflowRuns({
      owner: REPO_OWNER,
      repo: REPO_NAME,
      workflow_id: "release.yml",
      per_page: 10,
    });
    const existingRuns = existing.data.workflow_runs;
    for (const r of existingRuns) {
      if (r.head_branch === tag && r.status !== "completed") {
        console.log(`  Cancelling stale Release binaries run ${String(r.id)} (${r.status})…`);
        spawnSync("gh", ["run", "cancel", String(r.id)], QUIET);
      }
    }
    const remoteHasTag =
      execFileSync("git", ["ls-remote", "--tags", "origin", `refs/tags/${tag}`], CAPTURE).trim()
        .length > 0;
    if (remoteHasTag) {
      execFileSync("git", ["push", "origin", `:refs/tags/${tag}`], INHERIT);
    }
    if (localTagExists) {
      execFileSync("git", ["tag", "-d", tag], INHERIT);
    }
  }

  const cutStartMs = Date.now();

  execFileSync("git", ["push", "origin", "master"], INHERIT);

  if (retagUnpublished || !localTagExists) {
    execFileSync("git", ["tag", "-a", tag, "-m", `Release ast-codemap ${tag}`], INHERIT);
  }
  const tagTarget = execFileSync("git", ["rev-list", "-n", "1", tag], CAPTURE).trim();
  if (tagTarget !== head) {
    throw new Error(
      `Local tag ${tag} points to ${tagTarget}, not HEAD ${head}. Pass --retag-unpublished if unpublished.`,
    );
  }
  execFileSync("git", ["push", "origin", tag], INHERIT);

  const releaseRun = await waitForWorkflowRun({
    octokit,
    workflowFile: "release.yml",
    workflowName: "Release binaries",
    sha: head,
    dispatchArgs: ["--ref", "master", "-f", `tag=${tag}`, "-f", "publish_crate=true"],
    minCreatedAtMs: cutStartMs,
    timeoutMs: 30 * 60_000,
  });

  const ghRelease = await octokit.rest.repos.getReleaseByTag({
    owner: REPO_OWNER,
    repo: REPO_NAME,
    tag,
  });
  const ghRel = ghRelease.data;
  const assetNames = ghRel.assets.map((a) => a.name).toSorted();
  // release.yml writes SHA256SUMS from every archive it uploads, so it names the expected assets.
  const sumsAsset = ghRel.assets.find((asset) => asset.name === "SHA256SUMS");
  if (sumsAsset === undefined) {
    throw new Error(`GitHub Release ${tag} has no SHA256SUMS asset: ${assetNames.join(", ")}`);
  }
  const sumsResponse = await fetch(sumsAsset.browser_download_url);
  if (!sumsResponse.ok) {
    throw new Error(
      `Could not download SHA256SUMS of ${tag} (HTTP ${String(sumsResponse.status)})`,
    );
  }
  const archiveNames = (await sumsResponse.text())
    .split("\n")
    .filter((line) => line.length > 0)
    .map((line) => line.slice(line.indexOf(" ") + 1).trimStart())
    .map((name) => (name.startsWith("*") ? name.slice(1) : name));
  const expectedNames = [...archiveNames, "SHA256SUMS"].toSorted();
  if (expectedNames.join("\n") !== assetNames.join("\n")) {
    throw new Error(
      `GitHub Release ${tag} assets differ from its SHA256SUMS: expected ${expectedNames.join(", ")}, found ${assetNames.join(", ")}`,
    );
  }
  console.log(
    `✓ GitHub Release ${tag} verified (${String(assetNames.length)} assets): ${ghRel.html_url}`,
  );
  const publishedAt = ghRel.published_at;
  if (publishedAt === null) {
    throw new Error(
      `GitHub Release ${tag} has no published_at; it is still a draft: ${ghRel.html_url}`,
    );
  }

  async function pollCratesIo(attempt: number): Promise<boolean> {
    if (attempt > 6) return false;
    const check = await fetch(crateRelease);
    if (check.status === 200) {
      return true;
    }
    console.log(
      `… Waiting for crates.io index for ast-codemap ${version} (HTTP ${String(check.status)}, attempt ${String(attempt)}/6)`,
    );
    await setTimeout(5_000);
    return pollCratesIo(attempt + 1);
  }
  const crateLive = await pollCratesIo(1);
  if (!crateLive) {
    throw new Error(
      `ast-codemap ${version} did not appear on crates.io after Release binaries run ${String(releaseRun.id)}`,
    );
  }
  console.log(`✓ crates.io verified: https://crates.io/crates/ast-codemap/${version}`);

  await waitForWorkflowRun({
    octokit,
    workflowFile: "docs.yml",
    workflowName: "Deploy docs to Pages",
    sha: head,
    dispatchArgs: ["--ref", "master"],
    minCreatedAtMs: Date.parse(publishedAt),
    timeoutMs: 10 * 60_000,
  });

  await waitForWorkflowRun({
    octokit,
    workflowFile: "ci.yml",
    workflowName: "CI",
    sha: head,
    dispatchArgs: ["--ref", "master"],
    minCreatedAtMs: cutStartMs,
    timeoutMs: 15 * 60_000,
  });

  console.log(
    `✓ RELEASE ${tag} COMPLETE — GitHub Release assets, crates.io, CI, and GitHub Pages are all verified green.`,
  );
}

const [sub, ...rest] = process.argv.slice(2);
if (sub === "prepare") {
  cmdPrepare(rest[0]);
} else if (sub === "verify") {
  cmdVerify({ allowDirty: rest.includes("--allow-dirty") });
} else if (sub === "check-javascript") {
  verifyNoJavaScriptFiles();
} else if (sub === "cut") {
  await cmdCut({ retagUnpublished: rest.includes("--retag-unpublished") });
} else {
  throw new Error(
    "Usage: oxnode ./scripts/release.mts <prepare <X.Y.Z> | verify [--allow-dirty] | check-javascript | cut [--retag-unpublished]>",
  );
}
