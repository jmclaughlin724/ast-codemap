#!/usr/bin/env oxnode

import { execFileSync, spawnSync } from "node:child_process";
import type {
  ExecFileSyncOptions,
  ExecFileSyncOptionsWithStringEncoding,
  SpawnSyncOptions,
} from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  globSync,
  mkdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { setTimeout } from "node:timers/promises";
import { isDeepStrictEqual } from "node:util";
import type { ValidateFunction } from "ajv";
import { Octokit } from "@octokit/rest";
import { format } from "oxfmt";
import packageJson from "../package.json" with { type: "json" };
import schemasPackageJson from "../schemas/package.json" with { type: "json" };
import type { VisualWidgets } from "../docs/_generated/types/visual-widgets.schema.ts";
import {
  REPO_ROOT,
  readBenchReport,
  readGitHubRepository,
  readMarketingInputHashes,
  readPluginVersion,
  readVisualWidgets,
} from "./generated-inputs.mts";
import type {
  AgentId,
  BenchReport,
  InputHashes,
  MarketingManifest,
  OgManifest,
  ReleaseStamp,
  TaskId,
} from "./report-types.ts";
import {
  ajv2020,
  ajvDraft07,
  validateAgentPlugin,
  validateAgentPluginsMcp,
  validateAntigravityPlugin,
  validateCargoMetadata,
  validateClaudeCodeMarketplace,
  validateClaudeCodePlugin,
  validateDiagnostics,
  validateGlamaServer,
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

const INHERIT: ExecFileSyncOptions = { cwd: REPO_ROOT, stdio: "inherit" };
const CAPTURE: ExecFileSyncOptionsWithStringEncoding = {
  cwd: REPO_ROOT,
  encoding: "utf8",
  stdio: ["ignore", "pipe", "pipe"],
};
const QUIET: SpawnSyncOptions = { cwd: REPO_ROOT, stdio: "ignore" };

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

type HashCheck = [string, string, string];

function sharedHashChecks(recorded: InputHashes, current: InputHashes): HashCheck[] {
  return [
    ["benchmarks_sha256", recorded.benchmarks_sha256, current.benchmarks_sha256],
    ["visual_widgets_sha256", recorded.visual_widgets_sha256, current.visual_widgets_sha256],
    ["oracle_sha256", recorded.oracle_sha256, current.oracle_sha256],
  ];
}

const WORD_SEGMENTER = new Intl.Segmenter("en", { granularity: "word" });
const EXPECTED_BENCH_AGENTS: readonly AgentId[] = ["claude", "codex", "antigravity", "hermes"];
const EXPECTED_BENCH_TASKS: readonly TaskId[] = ["blast_radius", "package_map", "symbol_lookup"];

export const VERIFY_NPM_SCRIPTS: readonly string[] = [
  "types",
  "format:check",
  "lint",
  "typecheck",
  "check:deps",
  "check:comments",
  "check:restricted-syntax",
  "check:schemas",
  "check:hooks",
  "check:oracles",
  "check:scripts",
  "check:evals",
  "check:mcp-inspector",
  "check:repository",
  "check:diagnostics",
  "doctor",
  "check",
  "validate",
  "build",
  "audit",
  "check:html",
  "check:docs-a11y",
];

function verifyStampedManifest<T extends OgManifest | MarketingManifest>(
  relPath: string,
  npmScript: string,
  version: string,
  validate: ValidateFunction<T>,
  hashChecks: (manifest: T) => HashCheck[],
): T {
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
  return manifest;
}

function verifyMarketingAssetsComplete(manifest: MarketingManifest): void {
  const assetsRoot = join(REPO_ROOT, "marketing", "assets");
  const diskFiles = new Set(
    globSync("**/*", { cwd: assetsRoot })
      .map((rel) => rel.replaceAll("\\", "/"))
      .filter((rel) => rel !== "manifest.json" && statSync(join(assetsRoot, rel)).isFile()),
  );
  const declaredFiles = new Set<string>([
    ...manifest.images.map((entry) => entry.file),
    ...manifest.videos.map((entry) => entry.file),
    ...manifest.gifs.map((entry) => entry.file),
    ...manifest.documents.map((entry) => entry.file),
  ]);
  const untracked = [...diskFiles].filter((file) => !declaredFiles.has(file)).toSorted();
  const missing = [...declaredFiles].filter((file) => !diskFiles.has(file)).toSorted();
  const problems: string[] = [];
  if (untracked.length > 0) {
    problems.push(`untracked files under marketing/assets/: ${untracked.join(", ")}`);
  }
  if (missing.length > 0) {
    problems.push(`manifest entries missing on disk: ${missing.join(", ")}`);
  }
  for (const doc of manifest.documents) {
    const fullPath = join(assetsRoot, doc.file);
    if (!existsSync(fullPath)) {
      continue;
    }
    const bytes = readFileSync(fullPath);
    if (bytes.byteLength !== doc.bytes) {
      problems.push(
        `marketing/assets/${doc.file}: bytes ${String(bytes.byteLength)} != manifest ${String(doc.bytes)}`,
      );
    }
    const sha = createHash("sha256").update(bytes).digest("hex");
    if (sha !== doc.sha256) {
      problems.push(`marketing/assets/${doc.file}: sha256 ${sha} != manifest ${doc.sha256}`);
    }
  }
  if (problems.length > 0) {
    throw new Error(
      `marketing/assets/manifest.json completeness check failed:\n${problems.join("\n")}`,
    );
  }
  console.log(
    `✓ marketing/assets/manifest.json accounts for all ${String(diskFiles.size)} asset files`,
  );
}

function verifyUpstreamManifests(): void {
  const checks: { relPath: string; validate: ValidateFunction }[] = [
    { relPath: "plugin.json", validate: validateAgentPlugin },
    { relPath: "mcp.json", validate: validateAgentPluginsMcp },
    { relPath: "codex/ast-codemap/plugin.json", validate: validateAgentPlugin },
    { relPath: "hermes/ast-codemap/plugin.json", validate: validateAgentPlugin },
    { relPath: "antigravity/ast-codemap/plugin.json", validate: validateAntigravityPlugin },
    { relPath: "server.json", validate: validateServerRegistry },
    { relPath: "glama.json", validate: validateGlamaServer },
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
  for (const relPath of [
    ".agents/plugins/marketplace.json",
    "claude/ast-codemap/hooks/hooks.json",
    "codex/ast-codemap/hooks/hooks.json",
    "antigravity/ast-codemap/hooks.json",
  ]) {
    const parsed: unknown = JSON.parse(readFileSync(join(REPO_ROOT, relPath), "utf8"));
    if (
      typeof parsed !== "object" ||
      parsed === null ||
      Array.isArray(parsed) ||
      Object.keys(parsed).length === 0
    ) {
      throw new Error(`${relPath} must parse as a non-empty JSON object`);
    }
    console.log(`✓ ${relPath} parsed as non-empty JSON manifest`);
  }
}

function hasWord(text: string, word: string): boolean {
  const target = word.toLowerCase();
  for (const segment of WORD_SEGMENTER.segment(text)) {
    if (segment.isWordLike === true && segment.segment.toLowerCase() === target) {
      return true;
    }
  }
  return false;
}

export function verifyServerRegistryCargoOwnership(
  version: string,
  serverRaw: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "server.json"), "utf8")),
  readmeText: string = readFileSync(join(REPO_ROOT, "README.md"), "utf8"),
): void {
  if (!validateServerRegistry(serverRaw)) {
    throw new Error(
      `server.json fails its upstream schema: ${ajvDraft07.errorsText(validateServerRegistry.errors)}`,
    );
  }
  for (const icon of serverRaw.icons ?? []) {
    if (icon.src.includes("/master/") || icon.src.includes("/main/")) {
      throw new Error(`server.json icon src must pin a release tag, not a branch: ${icon.src}`);
    }
    if (!icon.src.includes(`/v${version}/`)) {
      throw new Error(`server.json icon src must reference /v${version}/, got: ${icon.src}`);
    }
  }
  const packages = serverRaw.packages ?? [];
  const cargoPackage = packages.find(
    (pkg) => pkg.registryType === "cargo" && pkg.identifier === GITHUB.repo,
  );
  if (cargoPackage === undefined) {
    throw new Error(
      `server.json must declare a cargo package for ${GITHUB.repo} (https://crates.io)`,
    );
  }
  if (
    cargoPackage.registryBaseUrl !== undefined &&
    cargoPackage.registryBaseUrl !== "https://crates.io"
  ) {
    throw new Error(
      `server.json cargo package registryBaseUrl must be https://crates.io, got: ${cargoPackage.registryBaseUrl}`,
    );
  }
  for (const pkg of packages) {
    if (pkg.version !== version) {
      throw new Error(
        `server.json package ${pkg.registryType}:${pkg.identifier} version is ${pkg.version ?? "missing"}, expected ${version}`,
      );
    }
  }
  const expectedToken = `mcp-name: ${serverRaw.name}`;
  const hasVisibleLine = readmeText.split("\n").some((line) => line.trim() === expectedToken);
  if (!hasVisibleLine) {
    throw new Error(
      `README.md must contain a visible standalone line "${expectedToken}" for crates.io MCP Registry ValidateCargo`,
    );
  }
}

function verifyManifestMetadata(version: string): void {
  verifyServerRegistryCargoOwnership(version);
  const manifestsToCheck = [
    "plugin.json",
    "codex/ast-codemap/plugin.json",
    "antigravity/ast-codemap/plugin.json",
    "claude/ast-codemap/.claude-plugin/plugin.json",
    "hermes/ast-codemap/plugin.json",
    ".claude-plugin/marketplace.json",
  ];
  for (const relPath of manifestsToCheck) {
    const content = readFileSync(join(REPO_ROOT, relPath), "utf8");
    if (hasWord(content, "instant")) {
      throw new Error(`${relPath} contains unmeasured "instant" claim`);
    }
  }
  console.log(
    `✓ Verified release-pinned server.json icon, cargo package, README ownership token, and manifest wording (v${version})`,
  );
}

function verifyDocsBenchParity(): void {
  const benchDoc = readFileSync(join(REPO_ROOT, "docs", "benchmarks.mdx"), "utf8");
  for (const scriptName of Object.keys(packageJson.scripts)) {
    if (scriptName.startsWith("bench:") && !benchDoc.includes(scriptName)) {
      throw new Error(`docs/benchmarks.mdx does not document npm script "${scriptName}"`);
    }
  }
  if (!benchDoc.includes("--output-format stream-json")) {
    throw new Error('docs/benchmarks.mdx must reference "--output-format stream-json"');
  }
  const integrationsDoc = readFileSync(join(REPO_ROOT, "docs", "integrations.mdx"), "utf8");
  const claudeSdkRoot = packageJson.devDependencies["@anthropic-ai/claude-agent-sdk"];
  const claudeSdkSchemas = schemasPackageJson.devDependencies["@anthropic-ai/claude-agent-sdk"];
  if (claudeSdkRoot !== claudeSdkSchemas) {
    throw new Error(
      `@anthropic-ai/claude-agent-sdk drift: package.json=${claudeSdkRoot}, schemas/package.json=${claudeSdkSchemas}`,
    );
  }
  const codexSdk = packageJson.devDependencies["@openai/codex-sdk"].replace("^", "");
  if (!integrationsDoc.includes(claudeSdkRoot)) {
    throw new Error(`docs/integrations.mdx does not match pinned Claude SDK ${claudeSdkRoot}`);
  }
  if (!integrationsDoc.includes(codexSdk)) {
    throw new Error(`docs/integrations.mdx does not match pinned Codex SDK ${codexSdk}`);
  }
  console.log("✓ Verified docs/benchmarks.mdx and docs/integrations.mdx command/version parity");
}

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

function latestReleaseTag(rev: "HEAD" | "HEAD^"): string {
  const tag = spawnSync("git", ["describe", "--tags", "--abbrev=0", "--match", "v[0-9]*", rev], {
    cwd: REPO_ROOT,
    encoding: "utf8",
  });
  if (tag.status !== 0) {
    throw new Error(
      `git describe found no release tag in ${rev}'s history (fetch the tags): ${tag.stderr.trim()}`,
    );
  }
  return tag.stdout.trim();
}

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
    "Give AI coding agents AST-resolved repo context instead of blind Glob/Grep — AST import graphs, blast radius, covering tests, CODEOWNERS, and git co-changes.";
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

function verifyMarketplacePins(): void {
  const tag = latestReleaseTag("HEAD^");
  const differ = pinnedMarketplaces(tag).filter(
    ({ file, manifest }) =>
      !isDeepStrictEqual(JSON.parse(readFileSync(join(REPO_ROOT, file), "utf8")), manifest),
  );
  if (differ.length > 0) {
    throw new Error(
      `${differ.map(({ file }) => file).join(", ")} must pin ${tag}, the newest release before HEAD (run \`npm run release:pin-marketplaces\`)`,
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

function replaceManifestVersion(
  relPath: string,
  validate: ValidateFunction,
  version: string,
): void {
  replaceVersionInFile(relPath, (raw) => {
    const manifest: unknown = JSON.parse(raw);
    if (
      !validate(manifest) ||
      typeof manifest !== "object" ||
      manifest === null ||
      Array.isArray(manifest)
    ) {
      throw new Error(
        `${relPath} fails its upstream schema: ${ajv2020.errorsText(validate.errors)}`,
      );
    }
    return `${JSON.stringify({ ...manifest, version }, null, 2)}\n`;
  });
}

export function stampServerRegistryJson(
  raw: string,
  version: string,
  relPath = "server.json",
): string {
  const rawPrefix = `https://raw.githubusercontent.com/${GITHUB.owner}/${GITHUB.repo}/`;
  const manifest: unknown = JSON.parse(raw);
  if (!validateServerRegistry(manifest)) {
    throw new Error(
      `${relPath} fails its upstream schema: ${ajvDraft07.errorsText(validateServerRegistry.errors)}`,
    );
  }
  const icons = manifest.icons?.map((icon) => {
    if (!icon.src.startsWith(rawPrefix)) {
      return icon;
    }
    const nextSlash = icon.src.indexOf("/", rawPrefix.length);
    if (nextSlash < 0) {
      return icon;
    }
    return {
      ...icon,
      src: `${rawPrefix}v${version}${icon.src.slice(nextSlash)}`,
    };
  });
  const packages = manifest.packages?.map((pkg) =>
    pkg.version === undefined ? pkg : { ...pkg, version },
  );
  const updated = {
    ...manifest,
    version,
    ...(icons === undefined ? {} : { icons }),
    ...(packages === undefined ? {} : { packages }),
  };
  if (!validateServerRegistry(updated)) {
    throw new Error(
      `${relPath} fails its upstream schema after version update: ${ajvDraft07.errorsText(validateServerRegistry.errors)}`,
    );
  }
  return `${JSON.stringify(updated, null, 2)}\n`;
}

function replaceServerRegistryVersion(relPath: string, version: string): void {
  replaceVersionInFile(relPath, (raw) => stampServerRegistryJson(raw, version, relPath));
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
  replaceServerRegistryVersion("server.json", version);
  replaceManifestVersion("antigravity/ast-codemap/plugin.json", validateAntigravityPlugin, version);
  replaceManifestVersion(
    "claude/ast-codemap/.claude-plugin/plugin.json",
    validateClaudeCodePlugin,
    version,
  );

  writePluginCopies();

  execFileSync("cargo", ["update", "--manifest-path", "fuzz/Cargo.toml", "--workspace"], INHERIT);
  execFileSync("cargo", ["test", "--test", "cli", "docs_reference_is_current"], {
    ...INHERIT,
    env: { ...process.env, CODEMAP_UPDATE_DOCS: "1" },
  });
  execFileSync("npm", ["run", "types"], INHERIT);
  execFileSync("npm", ["run", "og"], INHERIT);
  execFileSync("npm", ["run", "marketing:assets"], INHERIT);
  execFileSync("npx", ["oxfmt"], INHERIT);

  cmdVerify({ allowDirty: true });
  console.log(
    `✓ Release v${version} prepared and verified locally. Review \`git status\` and commit before running \`npm run release:cut\`.`,
  );
}

function verifySelfDiagnostics(): void {
  const diag: unknown = JSON.parse(
    execFileSync(join(REPO_ROOT, "scripts", "codemap"), ["diagnostics", "--json"], CAPTURE),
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

export function verifyBenchmarks(
  version: string,
  report: BenchReport = readBenchReport(),
  widgets: VisualWidgets = readVisualWidgets(),
): void {
  const problems: string[] = [];
  if (report.codemap?.version !== `codemap ${version}`) {
    problems.push(
      `codemap.version is "${report.codemap?.version ?? "missing"}", expected "codemap ${version}"`,
    );
  }
  if (
    report.corpus.repo !== widgets.corpus.repo ||
    report.corpus.commit !== widgets.corpus.commit ||
    report.corpus.indexed_files !== widgets.corpus.indexed_files
  ) {
    problems.push(
      `corpus (${report.corpus.repo}@${report.corpus.commit}, ${String(report.corpus.indexed_files)} files) differs from visual-widgets.json (${widgets.corpus.repo}@${widgets.corpus.commit}, ${String(widgets.corpus.indexed_files)} files)`,
    );
  }
  let checked = 0;
  for (const agentId of EXPECTED_BENCH_AGENTS) {
    const agent = report.agents[agentId];
    if (agent === undefined) {
      problems.push(`agents.${agentId} is missing`);
      continue;
    }
    for (const task of EXPECTED_BENCH_TASKS) {
      const comparison = agent.tasks[task];
      const where = `agents.${agentId}.tasks.${task}`;
      if (comparison === undefined) {
        problems.push(`${where} is missing`);
        continue;
      }
      if (comparison.quota_limited === true) {
        problems.push(`${where} is marked quota_limited`);
      }
      if (comparison.default === null || comparison.codemap === null) {
        problems.push(`${where} lacks a default or codemap run`);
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
          run.fresh_input_tokens === undefined ||
          run.cached_input_tokens === undefined ||
          run.output_tokens === undefined
        ) {
          problems.push(`${at} is missing complete token breakdown fields`);
        } else {
          if (run.fresh_tokens !== run.fresh_input_tokens + run.output_tokens) {
            problems.push(`${at}: fresh_tokens != fresh_input_tokens + output_tokens`);
          }
          if (run.total_tokens !== run.fresh_tokens + run.cached_input_tokens) {
            problems.push(`${at}: total_tokens != fresh_tokens + cached_input_tokens`);
          }
        }
        if (run.graded_against === undefined || run.graded_against.length === 0) {
          problems.push(`${at} is missing graded_against`);
        }
        if (typeof run.recall_pct !== "number") {
          problems.push(`${at} is missing numeric recall_pct`);
        }
      }
    }
  }
  if (problems.length > 0) {
    throw new Error(`headless-agent-benchmarks.json verification failed:\n${problems.join("\n")}`);
  }
  console.log(
    `✓ Benchmarks verified for ${String(checked)} runs across ${String(EXPECTED_BENCH_AGENTS.length)} agents (v${version})`,
  );
}

function readPackageMsrv(): string {
  const raw: unknown = JSON.parse(
    execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], CAPTURE),
  );
  if (!validateCargoMetadata(raw)) {
    throw new Error(
      `cargo metadata fails its schema: ${ajvDraft07.errorsText(validateCargoMetadata.errors)}`,
    );
  }
  const pkg = raw.packages.find((entry) => entry.name === "ast-codemap");
  const msrv = pkg?.rust_version;
  if (typeof msrv !== "string" || msrv.length === 0) {
    throw new Error("Cargo.toml declares no rust-version for ast-codemap");
  }
  return msrv;
}

function verifyRepositoryFiles(version: string): void {
  verifyNoJavaScriptFiles();
  validateChangelog(version);
  const hashes = readMarketingInputHashes();
  verifyStampedManifest("public/og/manifest.json", "og", version, validateOgManifest, (og) =>
    sharedHashChecks(og, hashes),
  );
  const marketingManifest = verifyStampedManifest(
    "marketing/assets/manifest.json",
    "marketing:assets",
    version,
    validateMarketingManifest,
    (marketing) => [
      ...sharedHashChecks(marketing, hashes),
      ["config_sha256", marketing.config_sha256, hashes.config_sha256],
    ],
  );
  verifyMarketingAssetsComplete(marketingManifest);
  verifyUpstreamManifests();
  verifyManifestMetadata(version);
  verifyPluginCopies();
  verifyMarketplacePins();
  verifyDocsBenchParity();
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
  verifyBenchmarks(version);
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
  execFileSync(
    "cargo",
    ["clippy", "--manifest-path", "fuzz/Cargo.toml", "--all-targets", "--", "-D", "warnings"],
    INHERIT,
  );
  execFileSync("cargo", ["test", "--locked"], INHERIT);
  const msrv = readPackageMsrv();
  execFileSync("cargo", [`+${msrv}`, "check", "--all-targets", "--locked"], INHERIT);
  execFileSync("cargo", ["machete"], INHERIT);
  execFileSync("cargo", ["deny", "check", "bans", "advisories", "licenses", "sources"], INHERIT);
  execFileSync("cargo", ["build", "--release", "--locked"], INHERIT);

  const verOut = execFileSync(join(REPO_ROOT, "scripts", "codemap"), ["--version"], CAPTURE).trim();
  if (verOut !== `codemap ${version}`) {
    throw new Error(
      `./scripts/codemap --version returned "${verOut}", expected "codemap ${version}"`,
    );
  }
  console.log(`✓ ./scripts/codemap --version -> ${verOut}`);

  const publishArgs = ["publish", "--dry-run", "--locked", "--target-dir", "target/publish-verify"];
  if (allowDirty) publishArgs.push("--allow-dirty");
  execFileSync("cargo", publishArgs, INHERIT);

  execFileSync("npm", ["run", "types"], INHERIT);
  const generatedDrift = execFileSync(
    "git",
    ["status", "--porcelain", "--", "docs/_generated"],
    CAPTURE,
  ).trim();
  if (!allowDirty && generatedDrift.length > 0) {
    throw new Error(`docs/_generated differs from its generators:\n${generatedDrift}`);
  }

  for (const script of [
    "format:check",
    "lint",
    "typecheck",
    "check:deps",
    "check:comments",
    "check:restricted-syntax",
    "check:schemas",
    "check:hooks",
    "check:oracles",
    "check:scripts",
    "check:evals",
    "check:mcp-inspector",
  ]) {
    execFileSync("npm", ["run", script], INHERIT);
  }
  execFileSync("agy", ["plugin", "validate", "antigravity/ast-codemap", "--strict"], INHERIT);
  execFileSync("actionlint", [], INHERIT);
  execFileSync("zizmor", ["--persona", "pedantic", ".github/workflows"], INHERIT);

  for (const script of [
    "doctor",
    "check",
    "validate",
    "build",
    "audit",
    "check:html",
    "check:docs-a11y",
  ]) {
    execFileSync("npm", ["run", script], INHERIT);
  }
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

export interface CutWorkflowInputs {
  prePinHead: string;
  pinnedHead: string;
  cutStartMs: number;
  pinPushMs: number;
  publishedAtMs: number;
}

export interface CutWorkflowTarget {
  sha: string;
  minCreatedAtMs: number;
}

export interface CutWorkflowTargets {
  release: CutWorkflowTarget;
  docs: CutWorkflowTarget;
  ci: CutWorkflowTarget;
}

export function cutWorkflowPlan(inputs: CutWorkflowInputs): CutWorkflowTargets {
  if (inputs.pinnedHead === inputs.prePinHead) {
    throw new Error(
      `Marketplace pin commit did not advance HEAD (${inputs.pinnedHead}); refusing to wait on pre-pin SHA`,
    );
  }
  return {
    release: { sha: inputs.prePinHead, minCreatedAtMs: inputs.cutStartMs },
    docs: {
      sha: inputs.pinnedHead,
      minCreatedAtMs: Math.max(inputs.publishedAtMs, inputs.pinPushMs),
    },
    ci: { sha: inputs.pinnedHead, minCreatedAtMs: inputs.pinPushMs },
  };
}

export function marketplacePinCommitMessage(tag: string): string {
  return `chore(release): pin the marketplaces to ${tag}`;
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

  await writeMarketplacePins(tag);
  const pinned = pinnedMarketplaces(tag).map(({ file }) => file);
  execFileSync(
    "git",
    ["commit", "--only", "-m", marketplacePinCommitMessage(tag), "--", ...pinned],
    INHERIT,
  );
  execFileSync("git", ["push", "origin", "master"], INHERIT);
  const pinnedHead = execFileSync("git", ["rev-parse", "HEAD"], CAPTURE).trim();
  const pinPushMs = Date.now();
  const publishedAt = ghRel.published_at;
  if (publishedAt === null) {
    throw new Error(
      `GitHub Release ${tag} has no published_at; it is still a draft: ${ghRel.html_url}`,
    );
  }
  const workflowPlan = cutWorkflowPlan({
    prePinHead: head,
    pinnedHead,
    cutStartMs,
    pinPushMs,
    publishedAtMs: Date.parse(publishedAt),
  });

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
    sha: workflowPlan.docs.sha,
    dispatchRef: "master",
    minCreatedAtMs: workflowPlan.docs.minCreatedAtMs,
    timeoutMs: 10 * 60_000,
  });

  await waitForWorkflowRun({
    octokit,
    workflowFile: "ci.yml",
    sha: workflowPlan.ci.sha,
    dispatchRef: "master",
    minCreatedAtMs: workflowPlan.ci.minCreatedAtMs,
    timeoutMs: 15 * 60_000,
  });

  console.log(
    `✓ RELEASE ${tag} COMPLETE — GitHub Release assets, crates.io, CI, and GitHub Pages are all verified green.`,
  );
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === import.meta.filename) {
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
    await writeMarketplacePins(latestReleaseTag("HEAD"));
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
}
