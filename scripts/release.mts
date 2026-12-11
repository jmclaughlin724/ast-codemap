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
import { isDeepStrictEqual } from "node:util";
import type { ValidateFunction } from "ajv";
import { Octokit } from "@octokit/rest";
import { format } from "oxfmt";
import {
  REPO_ROOT,
  readBenchReport,
  readGitHubRepository,
  readMarketingInputHashes,
  readPluginVersion,
} from "./generated-inputs.mts";
import { measuredAgents } from "./measurement-lookups.ts";
import type { InputHashes, MarketingManifest, OgManifest, ReleaseStamp } from "./report-types.ts";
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

const GITHUB = readGitHubRepository();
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

/** `X.Y.Z` of non-negative integers that "MUST NOT contain leading zeroes" (semver.org, item 2). */
function isStrictSemver(value: string): boolean {
  const parts = value.split(".");
  if (parts.length !== 3) return false;
  for (const part of parts) {
    if (part.length === 0 || (part.length > 1 && part.startsWith("0"))) return false;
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

/** One recorded input hash beside the hash of the input now: `[field, recorded, current]`. */
type HashCheck = [string, string, string];

/** The data-file hashes every generator manifest records, against the files now. */
function sharedHashChecks(recorded: InputHashes, current: InputHashes): HashCheck[] {
  return [
    ["benchmarks_sha256", recorded.benchmarks_sha256, current.benchmarks_sha256],
    ["visual_widgets_sha256", recorded.visual_widgets_sha256, current.visual_widgets_sha256],
    ["oracle_sha256", recorded.oracle_sha256, current.oracle_sha256],
  ];
}

function verifyStampedManifest<T extends OgManifest | MarketingManifest>(
  relPath: string,
  npmScript: string,
  version: string,
  validate: ValidateFunction<T>,
  hashChecks: (manifest: T) => HashCheck[],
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
  const stale = hashChecks(manifest).filter(([, recorded, current]) => recorded !== current);
  if (stale.length > 0) {
    throw new Error(
      `${relPath} was built from other data (${stale.map(([field, recorded, current]) => `${field} ${recorded} != ${current}`).join("; ")}) — run \`npm run ${npmScript}\`.`,
    );
  }
  console.log(`✓ Verified ${relPath} (v${version}, input hashes match)`);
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

/**
 * The files each agent's plugin folder copies from the root original, as `[original, copy]`.
 * Each folder holds copies because Claude Code rejects a component path or symlink that leads
 * outside the plugin (code.claude.com/docs/en/plugins/loading.md, "Paths that escape the plugin
 * directory") and each agent caches only its plugin folder. Hermes installs a repository
 * subdirectory and scans only that folder (`hermes plugins install owner/repo/path`; Hermes
 * `hermes_cli/plugins_cmd.py`, `_resolve_git_url`). `release:prepare` writes the copies, and
 * `check-plugin-copies` fails on a copy that differs.
 */
const PLUGIN_COPIES: readonly (readonly [original: string, copy: string])[] = [
  ["scripts/codemap", "claude/ast-codemap/scripts/codemap"],
  ["skills/ast-codemap/SKILL.md", "claude/ast-codemap/skills/ast-codemap/SKILL.md"],
  ["assets/icon.png", "claude/ast-codemap/.claude-plugin/icon.png"],
  ["scripts/codemap", "codex/ast-codemap/scripts/codemap"],
  ["scripts/codemap.ps1", "codex/ast-codemap/scripts/codemap.ps1"],
  ["skills/ast-codemap/SKILL.md", "codex/ast-codemap/skills/ast-codemap/SKILL.md"],
  ["mcp.json", "codex/ast-codemap/mcp.json"],
  ["assets/icon.png", "codex/ast-codemap/assets/icon.png"],
  ["scripts/codemap", "antigravity/ast-codemap/scripts/codemap"],
  ["skills/ast-codemap/SKILL.md", "antigravity/ast-codemap/skills/ast-codemap/SKILL.md"],
  ["assets/logo.svg", "antigravity/ast-codemap/assets/logo.svg"],
  ["plugin.json", "hermes/ast-codemap/plugin.json"],
  ["mcp.json", "hermes/ast-codemap/mcp.json"],
  ["scripts/codemap", "hermes/ast-codemap/scripts/codemap"],
  ["skills/ast-codemap/SKILL.md", "hermes/ast-codemap/skills/ast-codemap/SKILL.md"],
];

const ANTIGRAVITY_MCP_CONFIG = "antigravity/ast-codemap/mcp_config.json";

/**
 * The Antigravity plugin's MCP config, derived from `mcp.json`: the same `mcpServers` map without
 * each server's Agent Plugins `type`, which `agy plugin validate --strict` refuses ("unknown field
 * \"type\" is ignored: the transport follows from the fields, \"command\" for stdio and \"url\"
 * for HTTP").
 */
function antigravityMcpConfig(): string {
  const mcp: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "mcp.json"), "utf8"));
  if (!validateAgentPluginsMcp(mcp)) {
    throw new Error(
      `mcp.json fails its upstream schema: ${ajv2020.errorsText(validateAgentPluginsMcp.errors)}`,
    );
  }
  const mcpServers = Object.fromEntries(
    Object.entries(mcp.mcpServers).map(([name, { type: _transport, ...server }]) => [name, server]),
  );
  return `${JSON.stringify({ mcpServers }, null, 2)}\n`;
}

/** Writes each plugin-folder copy from its original, and the Antigravity MCP config. */
function writePluginCopies(): void {
  for (const [src, dst] of PLUGIN_COPIES) {
    mkdirSync(dirname(join(REPO_ROOT, dst)), { recursive: true });
    copyFileSync(join(REPO_ROOT, src), join(REPO_ROOT, dst));
  }
  writeFileSync(join(REPO_ROOT, ANTIGRAVITY_MCP_CONFIG), antigravityMcpConfig(), "utf8");
  console.log(`✓ Wrote ${String(PLUGIN_COPIES.length + 1)} plugin-folder copies`);
}

function verifyPluginCopies(): void {
  const differ = PLUGIN_COPIES.filter(
    ([original, copy]) =>
      !existsSync(join(REPO_ROOT, copy)) ||
      !readFileSync(join(REPO_ROOT, original)).equals(readFileSync(join(REPO_ROOT, copy))),
  ).map(([original, copy]) => `${copy} <- ${original}`);
  // Compared as JSON values, because `oxfmt` lays the written file out after `release:prepare`.
  const config: unknown = JSON.parse(readFileSync(join(REPO_ROOT, ANTIGRAVITY_MCP_CONFIG), "utf8"));
  if (!isDeepStrictEqual(config, JSON.parse(antigravityMcpConfig()))) {
    differ.push(`${ANTIGRAVITY_MCP_CONFIG} <- mcp.json`);
  }
  if (differ.length > 0) {
    throw new Error(
      `Plugin copies differ from their originals (run \`npm run release:prepare -- <version>\`): ${differ.join(", ")}`,
    );
  }
  console.log(`✓ ${String(PLUGIN_COPIES.length + 1)} plugin-folder copies match their originals`);
}

/** The newest release tag in HEAD's history, which the marketplaces pin. */
function latestReleaseTag(): string {
  const tag = spawnSync("git", ["describe", "--tags", "--abbrev=0", "--match", "v[0-9]*", "HEAD"], {
    cwd: REPO_ROOT,
    encoding: "utf8",
  });
  if (tag.status !== 0) {
    throw new Error(
      `git describe found no release tag in HEAD's history (fetch the tags): ${tag.stderr.trim()}`,
    );
  }
  return tag.stdout.trim();
}

/**
 * Both marketplace manifests, each entry pinned to the commit release `tag` names, so a
 * marketplace install serves a released version and never `master`. Claude Code and Codex take
 * the same `url` and `git-subdir` sources with `ref` and `sha` (Claude Code
 * `plugins/marketplace-reference.md`; Codex `core-plugins/src/marketplace.rs`,
 * `RawMarketplaceManifestPluginSourceObject`). A release from before the plugin folders keeps the
 * plugin at the repository root.
 */
function pinnedMarketplaces(tag: string): { file: string; manifest: object }[] {
  const sha = execFileSync("git", ["rev-list", "-n", "1", tag], CAPTURE).trim();
  const folders =
    spawnSync(
      "git",
      ["cat-file", "-e", `${tag}:claude/ast-codemap/.claude-plugin/plugin.json`],
      QUIET,
    ).status === 0;
  const url = `https://github.com/${GITHUB.owner}/${GITHUB.repo}.git`;
  const source = (folder: string): object =>
    folders
      ? { source: "git-subdir", url, path: folder, ref: tag, sha }
      : { source: "url", url, ref: tag, sha };
  const description =
    "Give AI coding agents instant, AST-resolved repo context instead of blind Glob/Grep — AST import graphs, blast radius, covering tests, CODEOWNERS, and git co-changes.";
  return [
    {
      file: ".claude-plugin/marketplace.json",
      manifest: {
        name: GITHUB.repo,
        description,
        owner: { name: GITHUB.owner },
        plugins: [{ name: GITHUB.repo, description, source: source("claude/ast-codemap") }],
      },
    },
    {
      file: ".agents/plugins/marketplace.json",
      manifest: {
        name: GITHUB.repo,
        interface: { displayName: GITHUB.repo },
        plugins: [
          {
            name: GITHUB.repo,
            source: source("codex/ast-codemap"),
            policy: { installation: "AVAILABLE", authentication: "ON_INSTALL" },
            category: "Developer Tools",
          },
        ],
      },
    },
  ];
}

/** Writes both marketplaces pinned to `tag`, and checks the Claude Code one against its schema. */
async function writeMarketplacePins(tag: string): Promise<void> {
  const written = await Promise.all(
    pinnedMarketplaces(tag).map(async ({ file, manifest }) => ({
      file,
      formatted: await format(file, JSON.stringify(manifest)),
    })),
  );
  for (const { file, formatted } of written) {
    if (formatted.errors.length > 0) {
      throw new Error(`oxfmt could not format ${file}: ${JSON.stringify(formatted.errors)}`);
    }
    writeFileSync(join(REPO_ROOT, file), formatted.code, "utf8");
  }
  verifyUpstreamManifests();
  console.log(`✓ Pinned both marketplaces to ${tag}`);
}

/** Fails when a marketplace entry pins anything but HEAD's newest release tag. */
function verifyMarketplacePins(): void {
  const tag = latestReleaseTag();
  const differ = pinnedMarketplaces(tag).filter(
    ({ file, manifest }) =>
      !isDeepStrictEqual(JSON.parse(readFileSync(join(REPO_ROOT, file), "utf8")), manifest),
  );
  if (differ.length > 0) {
    throw new Error(
      `${differ.map(({ file }) => file).join(", ")} must pin ${tag}, HEAD's newest release (run \`npm run release:pin-marketplaces\`)`,
    );
  }
  console.log(`✓ Both marketplaces pin ${tag}`);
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

  writePluginCopies();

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

/**
 * codemap's diagnostics of its own repository. Every array in the output is a list of findings,
 * so each non-empty one is printed and fails the gate; the output schema owns the list.
 */
function verifySelfDiagnostics(): void {
  const diag: unknown = JSON.parse(
    execFileSync("./scripts/codemap", ["diagnostics", "--json"], CAPTURE),
  );
  if (!validateDiagnostics(diag)) {
    throw new Error(
      `./scripts/codemap diagnostics --json fails its output schema: ${ajv2020.errorsText(validateDiagnostics.errors)}`,
    );
  }
  const findings = Object.entries(diag).filter(
    ([, value]) => Array.isArray(value) && value.length > 0,
  );
  for (const [list, value] of findings) {
    console.error(`✗ diagnostics ${list}: ${JSON.stringify(value)}`);
  }
  if (findings.length > 0) {
    throw new Error(
      `Self-diagnostics found ${findings.map(([list]) => list).join(", ")} (printed above)`,
    );
  }
  console.log("✓ ./scripts/codemap diagnostics --json -> every finding list is empty");
}

/**
 * The gates on the repository's files that need neither a build nor an agent install beyond the
 * Claude Code binary the Agent SDK pins: CI runs them as `check:repository`, and
 * `release:verify` runs them first.
 */
/**
 * The token sums of every stored agent run in the schema-validated benchmark report. A task that
 * hit no quota holds both runs; every run's `total_tokens` counts its `fresh_tokens`; and a run
 * that records the token breakdown adds up: `fresh_tokens = fresh_input_tokens + output_tokens`
 * and `total_tokens = fresh_tokens + cached_input_tokens`. A run measured before the bench
 * recorded the breakdown is named in the output, so the sums it cannot be checked for are visible.
 */
function verifyBenchTokenSums(): void {
  const problems: string[] = [];
  const withoutBreakdown: string[] = [];
  let checked = 0;
  for (const agent of measuredAgents(readBenchReport())) {
    for (const [task, comparison] of Object.entries({ ...agent.tasks })) {
      if (comparison === undefined) {
        continue;
      }
      const where = `agents.${agent.id}.tasks.${task}`;
      if (
        comparison.quota_limited !== true &&
        (comparison.default === null || comparison.codemap === null)
      ) {
        problems.push(`${where} hit no quota but lacks a run`);
      }
      for (const run of [comparison.default, comparison.codemap]) {
        if (run === null) {
          continue;
        }
        checked += 1;
        const at = `${where}.${run.mode}`;
        if (run.total_tokens < run.fresh_tokens) {
          problems.push(
            `${at}: total_tokens ${String(run.total_tokens)} < fresh_tokens ${String(run.fresh_tokens)}`,
          );
        }
        if (
          run.fresh_input_tokens === undefined &&
          run.cached_input_tokens === undefined &&
          run.output_tokens === undefined
        ) {
          withoutBreakdown.push(at);
          continue;
        }
        if (
          run.fresh_input_tokens === undefined ||
          run.cached_input_tokens === undefined ||
          run.output_tokens === undefined
        ) {
          problems.push(`${at} records only part of the token breakdown`);
          continue;
        }
        if (run.fresh_tokens !== run.fresh_input_tokens + run.output_tokens) {
          problems.push(`${at}: fresh_tokens != fresh_input_tokens + output_tokens`);
        }
        if (run.total_tokens !== run.fresh_tokens + run.cached_input_tokens) {
          problems.push(`${at}: total_tokens != fresh_tokens + cached_input_tokens`);
        }
      }
    }
  }
  if (problems.length > 0) {
    throw new Error(`headless-agent-benchmarks.json token sums:\n${problems.join("\n")}`);
  }
  console.log(`✓ Token sums hold for ${String(checked)} agent runs`);
  if (withoutBreakdown.length > 0) {
    console.log(
      `  ${String(withoutBreakdown.length)} runs record no token breakdown, so only total >= fresh was checked; rerun them to record it: ${withoutBreakdown.join(", ")}`,
    );
  }
}

function verifyRepositoryFiles(version: string): void {
  verifyNoJavaScriptFiles();
  validateChangelog(version);
  verifyBenchTokenSums();
  const hashes = readMarketingInputHashes();
  verifyStampedManifest("public/og/manifest.json", "og", version, validateOgManifest, (og) =>
    sharedHashChecks(og, hashes),
  );
  verifyStampedManifest(
    "marketing/assets/manifest.json",
    "marketing:assets",
    version,
    validateMarketingManifest,
    (marketing) => [
      ...sharedHashChecks(marketing, hashes),
      ["config_sha256", marketing.config_sha256, hashes.config_sha256],
    ],
  );
  verifyUpstreamManifests();
  verifyPluginCopies();
  verifyMarketplacePins();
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
}

function cmdVerify(opts: { allowDirty?: boolean } = {}): void {
  const allowDirty = opts.allowDirty ?? false;
  const version = readPluginVersion();
  const dirty = execFileSync("git", ["status", "--porcelain"], CAPTURE).trim().length > 0;
  console.log(
    `Verifying ast-codemap v${version} (dirty=${String(dirty)}, allowDirty=${String(allowDirty)})`,
  );

  verifyRepositoryFiles(version);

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

  execFileSync("cargo", ["run", "--release", "--example", "agent_vs_codemap"], INHERIT);

  // The dry-run builds the packaged copy. In the shared target directory that build takes the
  // work tree's own units, and cargo then calls them fresh after a source edit.
  const publishArgs = ["publish", "--dry-run", "--locked", "--target-dir", "target/publish-verify"];
  if (allowDirty) publishArgs.push("--allow-dirty");
  execFileSync("cargo", publishArgs, INHERIT);

  execFileSync("npm", ["run", "format:check"], INHERIT);
  execFileSync("npm", ["run", "lint"], INHERIT);
  // Antigravity documents no installer for a CI runner, so only a local release run holds `agy`.
  execFileSync("agy", ["plugin", "validate", "antigravity/ast-codemap", "--strict"], INHERIT);

  execFileSync("npm", ["run", "doctor"], INHERIT);
  execFileSync("npm", ["run", "check"], INHERIT);
  execFileSync("npm", ["run", "validate"], INHERIT);
  execFileSync("npm", ["run", "build"], INHERIT);
  execFileSync("npm", ["run", "audit"], INHERIT);
  execFileSync("npm", ["run", "typecheck"], INHERIT);
  // Last, so a finding here does not hide the result of the gates above.
  verifySelfDiagnostics();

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
  sha: string;
  dispatchRef: string;
  dispatchInputs?: { [input: string]: string };
  minCreatedAtMs: number;
  timeoutMs?: number;
}

async function waitForWorkflowRun({
  octokit,
  workflowFile,
  sha,
  dispatchRef,
  dispatchInputs,
  minCreatedAtMs,
  timeoutMs = 25 * 60_000,
}: WaitWorkflowArgs) {
  const start = Date.now();
  let dispatched = false;
  let activeRunId: number | null = null;
  let queuedSinceMs: number | null = null;
  const dispatchRequest = {
    ...GITHUB,
    workflow_id: workflowFile,
    ref: dispatchRef,
    ...(dispatchInputs === undefined ? {} : { inputs: dispatchInputs }),
  };

  async function poll() {
    if (Date.now() - start >= timeoutMs) {
      throw new Error(
        `Timed out waiting for ${workflowFile} (last run: ${activeRunId === null ? "none" : String(activeRunId)})`,
      );
    }

    const listed = await octokit.rest.actions.listWorkflowRuns({
      ...GITHUB,
      workflow_id: workflowFile,
      head_sha: sha,
      per_page: 30,
    });
    const runs = listed.data.workflow_runs.filter(
      (r) => Date.parse(r.created_at) >= minCreatedAtMs - 10_000 && r.conclusion !== "cancelled",
    );

    let candidate =
      runs.find((r) => r.status === "completed" && r.conclusion === "success") ??
      runs.find((r) => r.status === "in_progress") ??
      runs.find((r) => r.status === "queued") ??
      runs[0];

    if (candidate && candidate.conclusion === "startup_failure") {
      console.log(
        `⚠ ${workflowFile} run ${String(candidate.id)} hit startup_failure; dispatching cleanly…`,
      );
      candidate = undefined;
    }

    if (!candidate) {
      if (!dispatched && Date.now() - start > 30_000) {
        console.log(`Dispatching ${workflowFile} on ${dispatchRef}…`);
        await octokit.rest.actions.createWorkflowDispatch(dispatchRequest);
        dispatched = true;
        queuedSinceMs = Date.now();
      }
      await setTimeout(10_000);
      return poll();
    }

    activeRunId = candidate.id;
    const runObj = (
      await octokit.rest.actions.getWorkflowRun({
        ...GITHUB,
        run_id: activeRunId,
      })
    ).data;
    const jobs = (
      await octokit.rest.actions.listJobsForWorkflowRun({
        ...GITHUB,
        run_id: activeRunId,
        per_page: 50,
      })
    ).data.jobs;

    if (runObj.status === "completed") {
      if (runObj.conclusion === "success") {
        console.log(
          `✓ ${workflowFile} run ${String(activeRunId)} completed with success (${runObj.html_url})`,
        );
        return runObj;
      }
      const failedJobs = jobs
        .filter((j) => j.conclusion && j.conclusion !== "success" && j.conclusion !== "skipped")
        .map((j) => `${j.name}=${j.conclusion ?? "unknown"}`)
        .join(", ");
      throw new Error(
        `${workflowFile} run ${String(activeRunId)} finished with conclusion=${runObj.conclusion ?? "unknown"} (${failedJobs || "see URL"}): ${runObj.html_url}`,
      );
    }

    if (runObj.status === "queued" && jobs.length === 0) {
      queuedSinceMs ??= Date.now();
      const stuckSec = Math.round((Date.now() - queuedSinceMs) / 1000);
      console.log(
        `… ${workflowFile} run ${String(activeRunId)} queued (0 jobs initialized, ${String(stuckSec)}s)`,
      );
      if (stuckSec >= 120 && !dispatched) {
        console.log(
          `⚠ ${workflowFile} run ${String(activeRunId)} appears orphaned (0 jobs after ${String(stuckSec)}s); cancelling and re-dispatching…`,
        );
        await octokit.rest.actions.cancelWorkflowRun({ ...GITHUB, run_id: activeRunId });
        await octokit.rest.actions.createWorkflowDispatch(dispatchRequest);
        dispatched = true;
        queuedSinceMs = Date.now();
      }
    } else {
      queuedSinceMs = null;
      const summary = jobs.map((j) => `${j.name}:${j.conclusion || j.status}`).join(" | ");
      console.log(`… ${workflowFile} run ${String(activeRunId)} [${runObj.status}] ${summary}`);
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
  const releases = await octokit.paginate(octokit.rest.repos.listReleases, {
    ...GITHUB,
    per_page: 100,
  });
  const ghReleaseExists = releases.some((release) => release.tag_name === tag);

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
      ...GITHUB,
      workflow_id: "release.yml",
      per_page: 10,
    });
    const staleRuns = existing.data.workflow_runs.filter(
      (r) => r.head_branch === tag && r.status !== "completed",
    );
    for (const r of staleRuns) {
      console.log(`  Cancelling stale release.yml run ${String(r.id)} (${r.status ?? "unknown"})…`);
    }
    await Promise.all(
      staleRuns.map((r) =>
        octokit.rest.actions.cancelWorkflowRun({
          ...GITHUB,
          run_id: r.id,
        }),
      ),
    );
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
    sha: head,
    dispatchRef: "master",
    dispatchInputs: { tag },
    minCreatedAtMs: cutStartMs,
    timeoutMs: 30 * 60_000,
  });

  const ghRelease = await octokit.rest.repos.getReleaseByTag({
    ...GITHUB,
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

  // The release's binaries exist now, so the marketplaces can serve it.
  await writeMarketplacePins(tag);
  const pinned = pinnedMarketplaces(tag).map(({ file }) => file);
  execFileSync(
    "git",
    [
      "commit",
      "--only",
      "-m",
      `chore(release): pin the marketplaces to ${tag}\n\nAuthored by: John McLaughlin <31931302+jmclaughlin724@users.noreply.github.com>`,
      "--",
      ...pinned,
    ],
    INHERIT,
  );
  execFileSync("git", ["push", "origin", "master"], INHERIT);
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
      `ast-codemap ${version} did not appear on crates.io after release.yml run ${String(releaseRun.id)}`,
    );
  }
  console.log(`✓ crates.io verified: https://crates.io/crates/ast-codemap/${version}`);

  await waitForWorkflowRun({
    octokit,
    workflowFile: "docs.yml",
    sha: head,
    dispatchRef: "master",
    minCreatedAtMs: Date.parse(publishedAt),
    timeoutMs: 10 * 60_000,
  });

  await waitForWorkflowRun({
    octokit,
    workflowFile: "ci.yml",
    sha: head,
    dispatchRef: "master",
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
} else if (sub === "check-plugin-copies") {
  verifyPluginCopies();
} else if (sub === "write-plugin-copies") {
  writePluginCopies();
} else if (sub === "diagnostics") {
  verifySelfDiagnostics();
} else if (sub === "pin-marketplaces") {
  await writeMarketplacePins(latestReleaseTag());
} else if (sub === "check-marketplace-pins") {
  verifyMarketplacePins();
} else if (sub === "check-repository") {
  verifyRepositoryFiles(readPluginVersion());
} else if (sub === "cut") {
  await cmdCut({ retagUnpublished: rest.includes("--retag-unpublished") });
} else {
  throw new Error(
    "Usage: oxnode ./scripts/release.mts <prepare <X.Y.Z> | verify [--allow-dirty] | check-javascript | check-plugin-copies | write-plugin-copies | diagnostics | pin-marketplaces | check-marketplace-pins | check-repository | cut [--retag-unpublished]>",
  );
}
