#!/usr/bin/env oxnode

import { execFileSync, spawn, spawnSync } from "node:child_process";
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
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { setTimeout } from "node:timers/promises";
import { isDeepStrictEqual } from "node:util";
import type { ValidateFunction } from "ajv";
import { Octokit } from "@octokit/rest";
import { parse } from "yaml";
import packageJson from "../package.json" with { type: "json" };
import schemasPackageJson from "../schemas/package.json" with { type: "json" };
import type { VisualWidgets } from "../docs/_generated/types/visual-widgets.schema.ts";
import {
  REPO_ROOT,
  SOURCE_BIN,
  VERIFICATION_BIN,
  VERIFICATION_TARGET,
  fileSha256,
  readBenchReport,
  readDocVariables,
  readGitHubRepository,
  readMarketingInputHashes,
  readPluginVersion,
  readVisualWidgets,
} from "./generated-inputs.mts";
import { runModes } from "./report-types.ts";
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
  pluginIdentity,
  validateAgentPlugin,
  validateAgentPluginsMcp,
  validateAgyPluginList,
  validateAntigravityHooksManifest,
  validateAntigravityPlugin,
  validateCargoMetadata,
  validateClaudeCodeMarketplace,
  validateClaudeCodePlugin,
  validateClaudePluginHooks,
  validateClaudePluginList,
  validateCodexMarketplaceList,
  validateCodexPluginHooks,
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

function parseSemver(value: string): readonly [number, number, number] | null {
  if (!isStrictSemver(value)) {
    return null;
  }
  const parts = value.split(".");
  const major = parts[0];
  const minor = parts[1];
  const patch = parts[2];
  if (major === undefined || minor === undefined || patch === undefined) {
    return null;
  }
  return [Number(major), Number(minor), Number(patch)];
}

function compareSemver(
  left: readonly [number, number, number],
  right: readonly [number, number, number],
): number {
  if (left[0] !== right[0]) return left[0] - right[0];
  if (left[1] !== right[1]) return left[1] - right[1];
  return left[2] - right[2];
}

function parseCodemapSemver(value: string | undefined): readonly [number, number, number] | null {
  const prefix = "codemap ";
  if (value === undefined || !value.startsWith(prefix)) {
    return null;
  }
  return parseSemver(value.slice(prefix.length));
}

function runAsync(command: string, args: readonly string[], env = process.env): Promise<void> {
  return new Promise((resolvePromise, rejectPromise) => {
    const child = spawn(command, args, { cwd: REPO_ROOT, stdio: "inherit", env });
    child.on("error", rejectPromise);
    child.on("close", (code, signal) => {
      if (code === 0) {
        resolvePromise();
      } else {
        rejectPromise(
          new Error(
            `${command} ${args.join(" ")} exited with ${signal !== null ? `signal ${signal}` : `code ${String(code)}`}`,
          ),
        );
      }
    });
  });
}

async function pollHttp200(request: Request, label: string, attempt: number): Promise<boolean> {
  if (attempt > 6) return false;
  const check = await fetch(request);
  if (check.status === 200) {
    return true;
  }
  console.log(
    `… Waiting for ${label} (HTTP ${String(check.status)}, attempt ${String(attempt)}/6)`,
  );
  await setTimeout(5_000);
  return pollHttp200(request, label, attempt + 1);
}

export function mcpRegistryVersionUrl(serverName: string, version: string): string {
  return `https://registry.modelcontextprotocol.io/v0.1/servers/${encodeURIComponent(serverName)}/versions/${encodeURIComponent(version)}`;
}

function readServerRegistryName(): string {
  const raw: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "server.json"), "utf8"));
  if (!validateServerRegistry(raw)) {
    throw new Error(
      `server.json fails its upstream schema: ${ajvDraft07.errorsText(validateServerRegistry.errors)}`,
    );
  }
  return raw.name;
}

export function syncMarketingDocsVersion(previousVersion: string, version: string): void {
  if (previousVersion === version) {
    return;
  }
  const marketingRoot = join(REPO_ROOT, "marketing");
  const markdownFiles = globSync("**/*.md", { cwd: marketingRoot })
    .map((rel) => rel.replaceAll("\\", "/"))
    .filter((rel) => !rel.startsWith("assets/"))
    .toSorted();
  for (const rel of markdownFiles) {
    replaceVersionInFile(`marketing/${rel}`, (raw) =>
      raw
        .replaceAll(`v${previousVersion}`, `v${version}`)
        .replaceAll(`version "${previousVersion}"`, `version "${version}"`),
    );
  }
}

export function verifyMarketingDocs(version: string): void {
  const requiredChecks: readonly (readonly [relPath: string, needle: string])[] = [
    ["marketing/README.md", `v${version}`],
    ["marketing/tier-1-registries/mcp-registries.md", `/v${version}/assets/icon.png`],
    [
      "marketing/tier-1-registries/rust-and-package-ecosystems.md",
      `/releases/download/v${version}/SHA256SUMS`,
    ],
    ["marketing/tier-1-registries/rust-and-package-ecosystems.md", `version "${version}"`],
    ["marketing/tier-1-registries/agent-ecosystems.md", `v${version}`],
    ["marketing/tier-2-launch/flagship-benchmark-article.md", `v${version}`],
  ];
  const missing = requiredChecks
    .filter(([relPath, needle]) => !readFileSync(join(REPO_ROOT, relPath), "utf8").includes(needle))
    .map(([relPath, needle]) => `${relPath} missing "${needle}"`);
  if (missing.length > 0) {
    throw new Error(
      `Marketing docs have stale version references (run \`npm run release:prepare -- ${version}\`):\n${missing.join("\n")}`,
    );
  }
  console.log(`✓ Verified marketing launch-kit release references (v${version})`);
}

const HERMES_DESKTOP_PLUGIN_ENTRY = "hermes/ast-codemap/desktop/plugin.js";

function verifyNoJavaScriptFiles(): void {
  const found = execFileSync(
    "git",
    ["ls-files", "-co", "--exclude-standard", "--", "*.mjs", "*.cjs", "*.js", "*.jsx"],
    CAPTURE,
  )
    .trim()
    .split("\n")
    .filter((rel) => rel.length > 0 && rel !== HERMES_DESKTOP_PLUGIN_ENTRY);
  if (found.length > 0) {
    throw new Error(`Scripts are .mts; found JavaScript files: ${found.join(", ")}`);
  }
  console.log(
    `✓ Verified zero JavaScript files outside loader-mandated ${HERMES_DESKTOP_PLUGIN_ENTRY}`,
  );
}

interface ChangelogFrontmatter {
  version: string;
  description: string;
  draft: boolean;
}

function parseChangelogFilenameVersion(relPath: string): string | null {
  const prefix = "docs/changelog/v";
  const suffix = ".mdx";
  if (!relPath.startsWith(prefix) || !relPath.endsWith(suffix)) {
    return null;
  }
  const stem = relPath.slice(prefix.length, -suffix.length);
  const candidate = stem.replaceAll("-", ".");
  return isStrictSemver(candidate) ? candidate : null;
}

function parseChangelogFrontmatter(relPath: string, raw: string): ChangelogFrontmatter {
  const normalized = raw.replaceAll("\r\n", "\n");
  if (!normalized.startsWith("---\n")) {
    throw new Error(`${relPath} must begin with YAML frontmatter (---)`);
  }
  const closingIndex = normalized.indexOf("\n---\n", 4);
  const closingEnd = closingIndex >= 0 ? closingIndex : normalized.indexOf("\n---", 4);
  if (closingEnd < 0) {
    throw new Error(`${relPath} frontmatter is missing closing ---`);
  }
  const headerRaw = normalized.slice(4, closingEnd);
  const parsed: unknown = parse(headerRaw);
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new Error(`${relPath} frontmatter must parse as a YAML mapping`);
  }
  const fields = new Map<string, unknown>(Object.entries(parsed));
  if (fields.get("type") !== "changelog") {
    throw new Error(`${relPath} frontmatter must declare \`type: changelog\``);
  }
  const rawDate = fields.get("date");
  if (!((typeof rawDate === "string" && rawDate.trim().length > 0) || rawDate instanceof Date)) {
    throw new Error(`${relPath} frontmatter must declare a valid \`date\``);
  }
  const rawDesc = fields.get("description");
  if (typeof rawDesc !== "string") {
    throw new Error(`${relPath} frontmatter missing \`description\``);
  }
  const descLen = Array.from(rawDesc.trim()).length;
  if (descLen < 70 || descLen > 155) {
    throw new Error(
      `${relPath} description must be 70..155 chars for blume audit (got ${String(descLen)}): ${rawDesc}`,
    );
  }
  const rawChangelog = fields.get("changelog");
  if (typeof rawChangelog !== "object" || rawChangelog === null || Array.isArray(rawChangelog)) {
    throw new Error(`${relPath} frontmatter must declare \`changelog:\` mapping`);
  }
  const changelogFields = new Map<string, unknown>(Object.entries(rawChangelog));
  const declaredVersion = changelogFields.get("version");
  if (typeof declaredVersion !== "string" || !isStrictSemver(declaredVersion)) {
    throw new Error(
      `${relPath} frontmatter \`changelog.version\` must be strict semver, got ${String(declaredVersion)}`,
    );
  }
  const rawDraft = fields.get("draft");
  if (rawDraft !== undefined && typeof rawDraft !== "boolean") {
    throw new Error(`${relPath} frontmatter \`draft\` must be a boolean`);
  }
  return {
    version: declaredVersion,
    description: rawDesc.trim(),
    draft: rawDraft === true,
  };
}

export function validateChangelogFile(
  relPath: string,
  expectedVersion: string,
  opts: { requireDraft?: boolean; forbidDraft?: boolean; repoRoot?: string } = {},
): ChangelogFrontmatter {
  const root = opts.repoRoot ?? REPO_ROOT;
  const full = join(root, relPath);
  if (!existsSync(full)) {
    const draftLine = opts.requireDraft === true ? "draft: true\n" : "";
    throw new Error(
      `Missing changelog file ${relPath}.\nCreate it first with frontmatter:\n` +
        `---\ntitle: ${expectedVersion}\ndescription: <70..155 char summary>\ntype: changelog\n` +
        draftLine +
        `date: "${new Date().toISOString()}"\nchangelog:\n  version: ${expectedVersion}\n  category: Features\n---`,
    );
  }
  const meta = parseChangelogFrontmatter(relPath, readFileSync(full, "utf8"));
  if (meta.version !== expectedVersion) {
    throw new Error(
      `${relPath} frontmatter declares version ${meta.version}, expected ${expectedVersion}`,
    );
  }
  if (opts.forbidDraft === true && meta.draft) {
    throw new Error(
      `${relPath} must not set \`draft: true\` once v${expectedVersion} is active for release`,
    );
  }
  if (opts.requireDraft === true && !meta.draft) {
    throw new Error(
      `${relPath} is ahead of the current published version and must set \`draft: true\` until \`npm run release:prepare -- ${expectedVersion}\``,
    );
  }
  return meta;
}

export function promoteDraftChangelog(raw: string): string {
  const normalized = raw.replaceAll("\r\n", "\n");
  if (!normalized.startsWith("---\n")) {
    return raw;
  }
  const closingIndex = normalized.indexOf("\n---\n", 4);
  if (closingIndex < 0) {
    return raw;
  }
  const headerLines = normalized
    .slice(4, closingIndex)
    .split("\n")
    .filter((line) => line.trim() !== "draft: true");
  return `---\n${headerLines.join("\n")}${normalized.slice(closingIndex)}`;
}

function validateChangelog(version: string): void {
  const rel = `docs/changelog/v${version.replaceAll(".", "-")}.mdx`;
  validateChangelogFile(rel, version, { forbidDraft: true });
  console.log(`✓ Validated ${rel} frontmatter (v${version}, published)`);
}

const CHANGELOG_REQUIRED_PREFIXES: readonly string[] = [
  "src/",
  "claude/",
  "codex/",
  "antigravity/",
  "hermes/",
  "skills/",
  "schemas/",
  ".githooks/",
  ".github/workflows/",
];

const CHANGELOG_REQUIRED_FILES: ReadonlySet<string> = new Set([
  "plugin.json",
  "mcp.json",
  "server.json",
  "Cargo.toml",
  ".codemap.toml",
]);

const SUBSYSTEM_DOC_REMINDERS: readonly (readonly [prefix: string, docPath: string])[] = [
  ["src/hooks/", "docs/hooks.mdx"],
  ["claude/ast-codemap/hooks/", "docs/hooks.mdx"],
  ["codex/ast-codemap/hooks/", "docs/hooks.mdx"],
  ["antigravity/ast-codemap/hooks.json", "docs/hooks.mdx"],
  ["scripts/generate-plugin-hooks.mts", "docs/hooks.mdx"],
  ["src/mcp.rs", "docs/mcp-tools.mdx"],
  ["src/cli.rs", "docs/cli.mdx"],
  ["src/lsp.rs", "docs/lsp.mdx"],
  ["src/schema.sql", "docs/how-it-works.mdx"],
  ["hermes/ast-codemap/", "docs/integrations.mdx"],
  ["claude/ast-codemap/.claude-plugin/", "docs/integrations.mdx"],
  ["codex/ast-codemap/plugin.json", "docs/integrations.mdx"],
  ["antigravity/ast-codemap/plugin.json", "docs/integrations.mdx"],
];

function pathRequiresChangelog(relPath: string): boolean {
  return (
    CHANGELOG_REQUIRED_FILES.has(relPath) ||
    CHANGELOG_REQUIRED_PREFIXES.some((prefix) => relPath.startsWith(prefix))
  );
}

function nextPatchVersion(version: string): string {
  const parsed = parseSemver(version);
  if (parsed === null) {
    throw new Error(`Invalid plugin.json version: ${version}`);
  }
  return `${String(parsed[0])}.${String(parsed[1])}.${String(parsed[2] + 1)}`;
}

export interface StagedDocsCheckOptions {
  stagedFiles: readonly string[];
  deletedFiles?: readonly string[];
  version?: string;
  currentTagExists?: boolean;
  repoRoot?: string;
}

export function verifyStagedDocsAndChangelog(opts: StagedDocsCheckOptions): string[] {
  const repoRoot = opts.repoRoot ?? REPO_ROOT;
  const stagedFiles = opts.stagedFiles.filter((file) => file.length > 0);
  if (stagedFiles.length === 0) {
    return [];
  }
  const deletedFiles = opts.deletedFiles ?? [];
  const deletedSet = new Set(deletedFiles);
  const version =
    opts.version ??
    pluginIdentity(JSON.parse(readFileSync(join(repoRoot, "plugin.json"), "utf8"))).version;
  const currentSemver = parseSemver(version);
  if (currentSemver === null) {
    throw new Error(`Invalid current version "${version}"`);
  }
  const currentTagExists =
    opts.currentTagExists ??
    spawnSync("git", ["rev-parse", "-q", "--verify", `refs/tags/v${version}`], {
      cwd: repoRoot,
      stdio: "ignore",
    }).status === 0;

  const stagedChangelogEntries: {
    relPath: string;
    version: string;
    semver: readonly [number, number, number];
  }[] = [];
  for (const relPath of stagedFiles) {
    if (deletedSet.has(relPath)) {
      continue;
    }
    if (!relPath.startsWith("docs/changelog/v") || !relPath.endsWith(".mdx")) {
      continue;
    }
    const parsedVer = parseChangelogFilenameVersion(relPath);
    if (parsedVer === null) {
      throw new Error(
        `Invalid changelog filename "${relPath}": expected docs/changelog/v<major>-<minor>-<patch>.mdx`,
      );
    }
    const semver = parseSemver(parsedVer);
    if (semver === null) {
      throw new Error(`Invalid changelog semver in ${relPath}`);
    }
    const cmp = compareSemver(semver, currentSemver);
    validateChangelogFile(relPath, parsedVer, {
      requireDraft: cmp > 0,
      forbidDraft: cmp <= 0,
      repoRoot,
    });
    stagedChangelogEntries.push({ relPath, version: parsedVer, semver });
  }

  const triggeringFiles = stagedFiles.filter(pathRequiresChangelog);
  if (triggeringFiles.length > 0) {
    const qualifying = stagedChangelogEntries.filter(({ semver }) => {
      const cmp = compareSemver(semver, currentSemver);
      return currentTagExists ? cmp > 0 : cmp >= 0;
    });
    if (qualifying.length === 0) {
      const targetVersion = currentTagExists ? nextPatchVersion(version) : version;
      const targetFile = `docs/changelog/v${targetVersion.replaceAll(".", "-")}.mdx`;
      const draftHint = currentTagExists
        ? " (with `draft: true` in frontmatter so Blume keeps it unpublished until release)"
        : "";
      const sample = triggeringFiles.slice(0, 6).join(", ");
      const more =
        triggeringFiles.length > 6 ? ` (+${String(triggeringFiles.length - 6)} more)` : "";
      throw new Error(
        `Pre-commit changelog gate: staged changes in [${sample}${more}] require updating the Blume changelog.\n` +
          `Stage an update in ${targetFile}${draftHint} alongside any applicable docs/*.mdx updates before committing.`,
      );
    }
  }

  if (deletedFiles.length > 0) {
    const activeDocFiles = [
      "README.md",
      "blume.config.ts",
      "skills/ast-codemap/SKILL.md",
      ...globSync("docs/*.mdx", { cwd: repoRoot }),
      ...globSync("docs/changelog/v*.mdx", { cwd: repoRoot }).filter((rel) => {
        const ver = parseChangelogFilenameVersion(rel);
        const parsed = ver === null ? null : parseSemver(ver);
        return parsed !== null && compareSemver(parsed, currentSemver) >= 0;
      }),
    ].filter((rel) => existsSync(join(repoRoot, rel)));
    const staleRefs: string[] = [];
    for (const docRel of activeDocFiles) {
      const text = readFileSync(join(repoRoot, docRel), "utf8");
      for (const deleted of deletedFiles) {
        if (text.includes(`\`${deleted}\``)) {
          staleRefs.push(`${docRel} still references deleted \`${deleted}\``);
        }
      }
    }
    if (staleRefs.length > 0) {
      throw new Error(
        `Pre-commit docs gate: active Blume docs/changelog still reference deleted files:\n${staleRefs.join("\n")}`,
      );
    }
  }

  const stagedSet = new Set(stagedFiles);
  const reminders = new Set<string>();
  for (const [prefix, docPath] of SUBSYSTEM_DOC_REMINDERS) {
    if (
      stagedFiles.some((file) => file === prefix || file.startsWith(prefix)) &&
      !stagedSet.has(docPath)
    ) {
      reminders.add(`${prefix} -> ${docPath}`);
    }
  }

  if (
    repoRoot === REPO_ROOT &&
    stagedFiles.some(
      (file) =>
        file.startsWith("docs/") ||
        file === "package.json" ||
        file === "schemas/package.json" ||
        file === "Cargo.lock" ||
        file === "plugin.json",
    )
  ) {
    verifyDocsBenchParity();
  }

  const reminderList = [...reminders].toSorted();
  if (reminderList.length > 0) {
    console.log(
      `ℹ Blume docs reminder: confirm applicable docs stay current for staged subsystem edits (${reminderList.join("; ")})`,
    );
  }
  console.log(
    `✓ Staged Blume docs & changelog gate passed (${String(stagedChangelogEntries.length)} changelog file(s) checked)`,
  );
  return reminderList;
}

function cmdCheckStagedDocs(): void {
  const stagedRaw = execFileSync(
    "git",
    ["diff", "--cached", "--name-only", "--diff-filter=ACMRD"],
    CAPTURE,
  );
  const deletedRaw = execFileSync(
    "git",
    ["diff", "--cached", "--name-only", "--diff-filter=D"],
    CAPTURE,
  );
  const stagedFiles = stagedRaw
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  const deletedFiles = deletedRaw
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  verifyStagedDocsAndChangelog({ stagedFiles, deletedFiles });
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
export const EXPECTED_BENCH_AGENTS: readonly AgentId[] = ["claude", "antigravity", "hermes"];
export const EXPECTED_BENCH_TASKS: readonly TaskId[] = [
  "blast_radius",
  "package_map",
  "symbol_lookup",
];

const VERIFY_TYPED_SCRIPTS = ["lint", "typecheck", "check:deps", "check:oxcgen"];

const VERIFY_PARALLEL_TS_SCRIPTS: readonly string[] = [
  "format:check",
  "check:schemas",
  "check:scripts",
  "check:evals",
  "check:ruff",
  "check:pyright",
];

const VERIFY_DOCS_COMMANDS: readonly (readonly [script: string, args: readonly string[]])[] = [
  ["doctor", ["blume", "doctor"]],
  ["check", ["blume", "check"]],
  ["validate", ["blume", "validate"]],
  ["build", ["blume", "build"]],
  ["audit", ["blume", "audit"]],
  ["check:html", ["npm", "run", "check:html"]],
  ["check:docs-a11y", ["npm", "run", "check:docs-a11y"]],
];

export const VERIFY_NPM_SCRIPTS: readonly string[] = [
  "types",
  "setup:pyright",
  ...VERIFY_TYPED_SCRIPTS,
  ...VERIFY_PARALLEL_TS_SCRIPTS,
  "check:policy",
  "check:comments",
  "check:restricted-syntax",
  "check:hooks",
  "check:oracles",
  "check:mcp-inspector",
  "check:repository",
  "check:diagnostics",
  ...VERIFY_DOCS_COMMANDS.map(([script]) => script),
];

function verifyStampedManifest<T extends OgManifest | MarketingManifest>(
  relPath: string,
  npmScript: string,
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
  const stale = hashChecks(manifest).filter(([, recorded, current]) => recorded !== current);
  if (stale.length > 0) {
    throw new Error(
      `${relPath} was built from other data (${stale.map(([field, recorded, current]) => `${field} ${recorded} != ${current}`).join("; ")}) — run \`npm run ${npmScript}\`.`,
    );
  }
  console.log(`✓ Verified ${relPath} (input hashes match)`);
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
  const checks: {
    relPath: string;
    validate: ValidateFunction;
    ajv: typeof ajv2020 | typeof ajvDraft07;
  }[] = [
    { relPath: "plugin.json", validate: validateAgentPlugin, ajv: ajv2020 },
    { relPath: "mcp.json", validate: validateAgentPluginsMcp, ajv: ajv2020 },
    { relPath: "codex/ast-codemap/plugin.json", validate: validateAgentPlugin, ajv: ajv2020 },
    {
      relPath: "antigravity/ast-codemap/plugin.json",
      validate: validateAntigravityPlugin,
      ajv: ajv2020,
    },
    { relPath: "server.json", validate: validateServerRegistry, ajv: ajvDraft07 },
    { relPath: "glama.json", validate: validateGlamaServer, ajv: ajvDraft07 },
    {
      relPath: "claude/ast-codemap/.claude-plugin/plugin.json",
      validate: validateClaudeCodePlugin,
      ajv: ajvDraft07,
    },
    {
      relPath: "claude/ast-codemap/hooks/hooks.json",
      validate: validateClaudePluginHooks,
      ajv: ajvDraft07,
    },
    {
      relPath: "codex/ast-codemap/hooks/hooks.json",
      validate: validateCodexPluginHooks,
      ajv: ajvDraft07,
    },
    {
      relPath: "antigravity/ast-codemap/hooks.json",
      validate: validateAntigravityHooksManifest,
      ajv: ajvDraft07,
    },
    {
      relPath: ".agents/hooks.json",
      validate: validateAntigravityHooksManifest,
      ajv: ajvDraft07,
    },
    {
      relPath: ".claude-plugin/marketplace.json",
      validate: validateClaudeCodeMarketplace,
      ajv: ajvDraft07,
    },
  ];
  for (const check of checks) {
    const manifest: unknown = JSON.parse(readFileSync(join(REPO_ROOT, check.relPath), "utf8"));
    if (!check.validate(manifest)) {
      throw new Error(
        `${check.relPath} fails its upstream schema: ${check.ajv.errorsText(check.validate.errors)}`,
      );
    }
    console.log(`✓ ${check.relPath} matches its upstream schema`);
  }
  for (const relPath of [".agents/plugins/marketplace.json"]) {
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
  const hermesRaw: unknown = parse(
    readFileSync(join(REPO_ROOT, "hermes", "ast-codemap", "plugin.yaml"), "utf8"),
  );
  if (typeof hermesRaw !== "object" || hermesRaw === null || Array.isArray(hermesRaw)) {
    throw new Error("hermes/ast-codemap/plugin.yaml must parse as a YAML mapping");
  }
  const hermesFields = new Map<string, unknown>(Object.entries(hermesRaw));
  if (hermesFields.get("manifest_version") !== 2 || hermesFields.get("api_version") !== 1) {
    throw new Error(
      "hermes/ast-codemap/plugin.yaml must declare manifest_version: 2 and api_version: 1",
    );
  }
  if (
    hermesFields.get("name") !== "ast-codemap" ||
    typeof hermesFields.get("version") !== "string"
  ) {
    throw new Error(
      "hermes/ast-codemap/plugin.yaml must declare name: ast-codemap and a string version",
    );
  }
  for (const key of ["provides_tools", "provides_hooks", "provides_middleware"]) {
    const value = hermesFields.get(key);
    if (!Array.isArray(value) || value.length === 0) {
      throw new Error(`hermes/ast-codemap/plugin.yaml must declare non-empty ${key}`);
    }
  }
  if (
    existsSync(join(REPO_ROOT, "hermes", "ast-codemap", "plugin.json")) ||
    existsSync(join(REPO_ROOT, "hermes", "ast-codemap", "mcp.json"))
  ) {
    throw new Error(
      "hermes/ast-codemap must use native plugin.yaml only (remove superseded plugin.json/mcp.json)",
    );
  }
  console.log("✓ hermes/ast-codemap/plugin.yaml matches native Hermes v2 plugin contract");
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
    "hermes/ast-codemap/plugin.yaml",
    ".claude-plugin/marketplace.json",
  ];
  for (const relPath of manifestsToCheck) {
    const content = readFileSync(join(REPO_ROOT, relPath), "utf8");
    if (hasWord(content, "instant")) {
      throw new Error(`${relPath} contains unmeasured "instant" claim`);
    }
  }
  const hermesParsed: unknown = parse(
    readFileSync(join(REPO_ROOT, "hermes", "ast-codemap", "plugin.yaml"), "utf8"),
  );
  const hermesVersion =
    typeof hermesParsed === "object" &&
    hermesParsed !== null &&
    !Array.isArray(hermesParsed) &&
    "version" in hermesParsed
      ? hermesParsed.version
      : undefined;
  if (hermesVersion !== version) {
    throw new Error(
      `hermes/ast-codemap/plugin.yaml version is ${String(hermesVersion)}, expected ${version}`,
    );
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
  const integrationsDoc = [
    readFileSync(join(REPO_ROOT, "docs", "integrations.mdx"), "utf8"),
    readFileSync(join(REPO_ROOT, "docs", "upstream-compatibility.mdx"), "utf8"),
  ].join("\n");
  const claudeSdkRoot = packageJson.devDependencies["@anthropic-ai/claude-agent-sdk"];
  const claudeSdkSchemas = schemasPackageJson.devDependencies["@anthropic-ai/claude-agent-sdk"];
  if (claudeSdkRoot !== claudeSdkSchemas) {
    throw new Error(
      `@anthropic-ai/claude-agent-sdk drift: package.json=${claudeSdkRoot}, schemas/package.json=${claudeSdkSchemas}`,
    );
  }
  const docVars = readDocVariables();
  const claudeSdk = claudeSdkRoot.replace("^", "");
  const codexSdk = packageJson.devDependencies["@openai/codex-sdk"].replace("^", "");
  if (docVars.claude_sdk_version !== claudeSdk) {
    throw new Error(
      `readDocVariables().claude_sdk_version=${docVars.claude_sdk_version} does not match package.json ${claudeSdk}`,
    );
  }
  if (docVars.codex_sdk_version !== codexSdk) {
    throw new Error(
      `readDocVariables().codex_sdk_version=${docVars.codex_sdk_version} does not match package.json ${codexSdk}`,
    );
  }
  if (
    !integrationsDoc.includes("{{claude_sdk_version}}") ||
    !integrationsDoc.includes("{{codex_sdk_version}}") ||
    !integrationsDoc.includes("{{ts_json_schema_generator_version}}")
  ) {
    throw new Error(
      "docs/integrations.mdx must derive pinned SDK/generator versions via Blume {{...}} variables",
    );
  }
  const forbiddenLiterals: readonly (readonly [string, string])[] = [
    ["Claude SDK", `@anthropic-ai/claude-agent-sdk@${claudeSdk}`],
    ["Codex SDK", `@openai/codex-sdk@${codexSdk}`],
    [
      "ts-json-schema-generator",
      `ts-json-schema-generator@${docVars.ts_json_schema_generator_version}`,
    ],
  ];
  for (const [label, literal] of forbiddenLiterals) {
    if (integrationsDoc.includes(literal)) {
      throw new Error(
        `docs/integrations.mdx hand-rolls ${label} (${literal}); use Blume {{...}} variables instead`,
      );
    }
  }
  console.log("✓ Verified docs/benchmarks.mdx and docs/integrations.mdx command/version parity");
}

const PLUGIN_COPIES: readonly (readonly [original: string, copy: string])[] = [
  ["scripts/codemap", "claude/ast-codemap/scripts/codemap"],
  ["skills/ast-codemap/SKILL.md", "claude/ast-codemap/skills/ast-codemap/SKILL.md"],
  ["assets/icon.png", "claude/ast-codemap/.claude-plugin/icon.png"],
  ["scripts/codemap", "codex/ast-codemap/scripts/codemap"],
  ["skills/ast-codemap/SKILL.md", "codex/ast-codemap/skills/ast-codemap/SKILL.md"],
  ["mcp.json", "codex/ast-codemap/mcp.json"],
  ["assets/icon.png", "codex/ast-codemap/assets/icon.png"],
  ["scripts/codemap", "antigravity/ast-codemap/scripts/codemap"],
  ["skills/ast-codemap/SKILL.md", "antigravity/ast-codemap/skills/ast-codemap/SKILL.md"],
  ["assets/logo.svg", "antigravity/ast-codemap/assets/logo.svg"],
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
  execFileSync(join(REPO_ROOT, "node_modules/.bin/oxfmt"), [ANTIGRAVITY_MCP_CONFIG], INHERIT);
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
      `Plugin copies differ from their originals (run \`npm run write:plugin-copies\`): ${differ.join(", ")}`,
    );
  }
  console.log(`✓ ${String(PLUGIN_COPIES.length + 1)} plugin-folder copies match their originals`);
}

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

export function expectedMarketplaces(): { file: string; manifest: object }[] {
  const rawPlugin: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "plugin.json"), "utf8"));
  if (!validateAgentPlugin(rawPlugin) || rawPlugin.description === undefined) {
    throw new Error(
      `plugin.json fails its upstream schema or has no description: ${ajv2020.errorsText(validateAgentPlugin.errors)}`,
    );
  }
  const { description } = rawPlugin;
  return [
    {
      file: ".claude-plugin/marketplace.json",
      manifest: {
        name: GITHUB.repo,
        description,
        owner: { name: GITHUB.owner },
        plugins: [{ name: GITHUB.repo, description, source: "./claude/ast-codemap" }],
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
            source: {
              source: "local",
              path: "./codex/ast-codemap",
            },
            policy: { installation: "AVAILABLE", authentication: "ON_INSTALL" },
            category: "Developer Tools",
          },
        ],
      },
    },
  ];
}

function verifyMarketplaces(): void {
  const differ = expectedMarketplaces().filter(
    ({ file, manifest }) =>
      !isDeepStrictEqual(JSON.parse(readFileSync(join(REPO_ROOT, file), "utf8")), manifest),
  );
  if (differ.length > 0) {
    throw new Error(
      `${differ.map(({ file }) => file).join(", ")} must use unpinned local plugin paths (./claude/ast-codemap and ./codex/ast-codemap) tracking the default branch`,
    );
  }
  console.log("✓ Both marketplaces track unpinned local plugin paths");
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

function prepareReleaseFiles(version: string): void {
  const changelogRel = `docs/changelog/v${version.replaceAll(".", "-")}.mdx`;
  if (existsSync(join(REPO_ROOT, changelogRel))) {
    replaceVersionInFile(changelogRel, promoteDraftChangelog);
  }
  validateChangelog(version);
  const currentPluginVersion = readPluginVersion();
  const latestTag = latestReleaseTag();
  const latestVersion = latestTag.startsWith("v") ? latestTag.slice(1) : latestTag;
  const previousVersion = currentPluginVersion === version ? latestVersion : currentPluginVersion;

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
  replaceVersionInFile("hermes/ast-codemap/plugin.yaml", (raw) => {
    let replaced = false;
    const lines = raw.split("\n").map((line) => {
      if (!replaced && line.startsWith('version: "') && line.endsWith('"')) {
        replaced = true;
        return `version: "${version}"`;
      }
      return line;
    });
    if (!replaced) {
      throw new Error("hermes/ast-codemap/plugin.yaml missing top-level version line");
    }
    return lines.join("\n");
  });

  writePluginCopies();
  syncMarketingDocsVersion(previousVersion, version);

  execFileSync("cargo", ["update", "--workspace"], INHERIT);
  execFileSync("cargo", ["update", "--manifest-path", "fuzz/Cargo.toml", "--workspace"], INHERIT);
  execFileSync("cargo", ["test", "--lib", "--locked", "--", "docs_"], {
    ...INHERIT,
    env: { ...process.env, CODEMAP_UPDATE_DOCS: "1" },
  });
  execFileSync("cargo", ["test", "-p", "xtask", "--locked", "--", "docs_reference_is_current"], {
    ...INHERIT,
    env: { ...process.env, CODEMAP_UPDATE_DOCS: "1" },
  });
  execFileSync("npm", ["run", "types"], INHERIT);
  execFileSync("npm", ["run", "og"], INHERIT);
  execFileSync("npm", ["run", "marketing:assets"], INHERIT);
  execFileSync("npx", ["oxfmt"], INHERIT);
}

async function cmdPrepare(
  version: string | undefined,
  opts: { verify?: boolean } = {},
): Promise<void> {
  if (!version || !isStrictSemver(version)) {
    throw new Error(
      "Usage: npm run release:prepare -- <X.Y.Z> [--verify] (strict semver, e.g. 0.4.0)",
    );
  }
  prepareReleaseFiles(version);

  if (opts.verify === true) {
    await cmdVerify({ allowDirty: true });
    console.log(
      `✓ Release v${version} prepared and verified locally. Review \`git status\` and commit before running \`npm run release:verify\` or \`npm run release:cut\`.`,
    );
    return;
  }
  console.log(
    `✓ Release v${version} prepared. Review \`git status\`, commit, then run \`npm run release:verify\` (or \`npm run release:cut\`).`,
  );
}

async function cmdShip(
  version: string | undefined,
  opts: { retagUnpublished?: boolean } = {},
): Promise<void> {
  if (!version || !isStrictSemver(version)) {
    throw new Error(
      "Usage: npm run release:ship -- <X.Y.Z> [--retag-unpublished] (strict semver, e.g. 0.5.0)",
    );
  }
  const branch = execFileSync("git", ["rev-parse", "--abbrev-ref", "HEAD"], CAPTURE).trim();
  if (branch !== "master") {
    throw new Error(`Releases must be shipped from master (currently on ${branch}).`);
  }
  const changelogRel = `docs/changelog/v${version.replaceAll(".", "-")}.mdx`;
  const preStatus = execFileSync("git", ["status", "--porcelain"], CAPTURE)
    .split("\n")
    .filter((line) => line.length > 0);
  const unrelatedDirty = preStatus.filter((line) => line.slice(3).trim() !== changelogRel);
  if (unrelatedDirty.length > 0) {
    throw new Error(
      `Working tree has uncommitted changes outside ${changelogRel}. Commit or stash them before running release:ship:\n${unrelatedDirty.join("\n")}`,
    );
  }

  prepareReleaseFiles(version);

  const postStatus = execFileSync("git", ["status", "--porcelain"], CAPTURE).trim();
  if (postStatus.length > 0) {
    execFileSync("git", ["add", "-A"], INHERIT);
    execFileSync("git", ["commit", "-m", `chore(release): prepare v${version}`], INHERIT);
  }

  await cmdCut(opts);
}

function verifySelfDiagnostics(
  env = { ...process.env, CODEMAP_BIN: process.env["CODEMAP_BIN"] || VERIFICATION_BIN },
): void {
  const diag: unknown = JSON.parse(
    execFileSync(join(REPO_ROOT, "scripts", "codemap"), ["diagnostics", "--json"], {
      ...CAPTURE,
      env,
    }),
  );
  if (!validateDiagnostics(diag)) {
    throw new Error(
      `./scripts/codemap diagnostics --json fails its output schema: ${ajv2020.errorsText(validateDiagnostics.errors)}`,
    );
  }
  if (diag.truncated || !diag.coverage_complete) {
    throw new Error(`Incomplete self-diagnostics: ${JSON.stringify(diag)}`);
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
  const releaseSemver = parseSemver(version);
  if (releaseSemver === null) {
    problems.push(`release version "${version}" is not strict semver`);
  }
  const benchSemver = parseCodemapSemver(report.codemap?.version);
  if (benchSemver === null) {
    problems.push(
      `codemap.version is "${report.codemap?.version ?? "missing"}", expected "codemap <X.Y.Z>"`,
    );
  } else if (releaseSemver !== null && compareSemver(benchSemver, releaseSemver) > 0) {
    problems.push(
      `codemap.version "${report.codemap?.version ?? ""}" is newer than release v${version}`,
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
    let completedTasks = 0;
    for (const task of EXPECTED_BENCH_TASKS) {
      const comparison = agent.tasks[task];
      const where = `agents.${agentId}.tasks.${task}`;
      if (comparison === undefined) {
        problems.push(`${where} is missing`);
        continue;
      }
      if (comparison.quota_limited === true) {
        if (comparison.default === null) {
          problems.push(`${where} is marked quota_limited but lacks its default baseline run`);
        }
        if (agent.note === undefined || agent.note.trim().length === 0) {
          problems.push(`agents.${agentId} has a quota_limited task without a disclosure note`);
        }
      } else if (comparison.default === null || comparison.codemap === null) {
        problems.push(`${where} lacks a default or codemap run`);
      } else {
        completedTasks += 1;
      }
      for (const run of [comparison.default, comparison.codemap]) {
        if (run === null) {
          continue;
        }
        checked += 1;
        const at = `${where}.${run.mode}`;
        if (run.total_tokens <= 0 || run.fresh_tokens <= 0) {
          problems.push(`${at}: token totals must be positive`);
        }
        if (run.total_tokens < run.fresh_tokens) {
          problems.push(
            `${at}: total_tokens ${String(run.total_tokens)} < fresh_tokens ${String(run.fresh_tokens)}`,
          );
        }
        const breakdownCount = [
          run.fresh_input_tokens,
          run.cached_input_tokens,
          run.output_tokens,
        ].filter((field) => field !== undefined).length;
        if (breakdownCount !== 0 && breakdownCount !== 3) {
          problems.push(`${at} has partial token breakdown fields`);
        } else if (
          run.fresh_input_tokens !== undefined &&
          run.cached_input_tokens !== undefined &&
          run.output_tokens !== undefined
        ) {
          if (run.fresh_tokens !== run.fresh_input_tokens + run.output_tokens) {
            problems.push(`${at}: fresh_tokens != fresh_input_tokens + output_tokens`);
          }
          if (run.total_tokens !== run.fresh_tokens + run.cached_input_tokens) {
            problems.push(`${at}: total_tokens != fresh_tokens + cached_input_tokens`);
          }
        }
        if (run.graded_against !== undefined) {
          if (run.graded_against.length === 0) {
            problems.push(`${at}: graded_against must not be empty`);
          }
          if (typeof run.recall_pct !== "number") {
            problems.push(`${at} sets graded_against without numeric recall_pct`);
          }
        }
        if (typeof run.recall_pct === "number" && (run.recall_pct < 0 || run.recall_pct > 100)) {
          problems.push(`${at}: recall_pct ${String(run.recall_pct)} out of [0, 100]`);
        }
        if (run.codemap !== undefined) {
          const runSemver = parseCodemapSemver(run.codemap.version);
          if (runSemver === null) {
            problems.push(`${at}: invalid codemap.version "${run.codemap.version}"`);
          } else if (releaseSemver !== null && compareSemver(runSemver, releaseSemver) > 0) {
            problems.push(`${at}: codemap.version "${run.codemap.version}" exceeds v${version}`);
          }
        }
      }
    }
    if (agent.completed_task_count !== completedTasks) {
      problems.push(
        `agents.${agentId}.completed_task_count is ${String(agent.completed_task_count)}, expected ${String(completedTasks)}`,
      );
    }
  }
  if (problems.length > 0) {
    throw new Error(`headless-agent-benchmarks.json verification failed:\n${problems.join("\n")}`);
  }
  console.log(
    `✓ Benchmarks verified for ${String(checked)} runs across ${String(EXPECTED_BENCH_AGENTS.length)} agents (recorded on ${report.codemap?.version ?? "unknown"}, release v${version})`,
  );
}

export function verifyFreshBenchmarks(
  version: string,
  executableSha256: string,
  report: BenchReport = readBenchReport(),
  widgets: VisualWidgets = readVisualWidgets(),
): void {
  verifyBenchmarks(version, report, widgets);
  const problems: string[] = [];
  if (report.codemap?.version !== `codemap ${version}`) {
    problems.push(
      `codemap.version is "${report.codemap?.version ?? "missing"}", expected "codemap ${version}"`,
    );
  }
  const digest = report.codemap?.sha256;
  if (digest !== executableSha256) {
    problems.push("codemap.sha256 differs from the requested executable SHA-256");
  }
  const generated = Date.parse(report.generated_at);
  if (!Number.isFinite(generated) || generated > Date.now()) {
    problems.push("Invalid benchmark generation timestamp");
  }
  if (
    digest === undefined ||
    digest.length !== 64 ||
    Buffer.from(digest, "hex").toString("hex") !== digest
  ) {
    problems.push("codemap.sha256 must be a lowercase SHA-256 digest");
  }
  for (const agentId of EXPECTED_BENCH_AGENTS) {
    const agent = report.agents[agentId];
    if (agent === undefined) {
      continue;
    }
    for (const task of EXPECTED_BENCH_TASKS) {
      const comparison = agent.tasks[task];
      const where = `agents.${agentId}.tasks.${task}`;
      if (comparison === undefined) {
        continue;
      }
      if (comparison.quota_limited === true) {
        problems.push(`${where} is marked quota_limited`);
      }
      if (comparison.default === null || comparison.codemap === null) {
        problems.push(`${where} lacks a default or codemap run`);
      }
      for (const mode of runModes) {
        const run = comparison[mode];
        if (run === null) {
          continue;
        }
        const at = `${where}.${mode}`;
        if (
          agent.id !== agentId ||
          run.agent !== agentId ||
          run.task !== task ||
          run.mode !== mode
        ) {
          problems.push(`${at}: run identity conflicts with its slot`);
        }
        if (
          mode === "codemap" &&
          (run.codemap?.version !== `codemap ${version}` || run.codemap.sha256 !== digest)
        ) {
          problems.push(`${at}: executable version or SHA-256 differs from the requested capture`);
        }
        if (mode === "default" && run.codemap !== undefined) {
          problems.push(`${at}: baseline names a codemap executable`);
        }
        if (run.cli_version !== agent.cli_version || run.cli_version.trim().length === 0) {
          problems.push(`${at}: missing or conflicting CLI version`);
        }
        const start = Date.parse(run.started_at ?? "");
        const end = Date.parse(run.completed_at ?? "");
        if (!Number.isFinite(start) || !Number.isFinite(end) || end < start || end > generated) {
          problems.push(`${at}: missing or inconsistent capture timestamps`);
        }
        if (
          agentId === "claude" &&
          (run.result_is_error !== false ||
            run.result_ms === undefined ||
            run.stream_closed_ms === undefined ||
            run.result_ms < 0 ||
            run.result_ms > run.stream_closed_ms ||
            run.stream_closed_ms > run.duration_ms)
        ) {
          problems.push(`${at}: missing or inconsistent SDK result and stream closure timings`);
        }
        if (
          run.fresh_input_tokens === undefined ||
          run.cached_input_tokens === undefined ||
          run.output_tokens === undefined
        ) {
          problems.push(`${at} is missing complete token breakdown fields`);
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
    throw new Error(
      `headless-agent-benchmarks.json fresh-capture verification failed:\n${problems.join("\n")}`,
    );
  }
  console.log(
    `✓ Fresh release benchmarks verified for all ${String(EXPECTED_BENCH_AGENTS.length)} agents on codemap ${version}`,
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

function verifyRepositoryFiles(version: string, opts: { requireHermes?: boolean } = {}): void {
  verifyNoJavaScriptFiles();
  validateChangelog(version);
  const hashes = readMarketingInputHashes();
  verifyStampedManifest("public/og/manifest.json", "og", validateOgManifest, (og) =>
    sharedHashChecks(og, hashes),
  );
  const marketingManifest = verifyStampedManifest(
    "marketing/assets/manifest.json",
    "marketing:assets",
    validateMarketingManifest,
    (marketing) => [
      ...sharedHashChecks(marketing, hashes),
      ["config_sha256", marketing.config_sha256, hashes.config_sha256],
    ],
  );
  verifyMarketingAssetsComplete(marketingManifest);
  verifyMarketingDocs(version);
  verifyUpstreamManifests();
  execFileSync("npm", ["run", "check:plugin-hooks:manifests"], INHERIT);
  verifyManifestMetadata(version);
  verifyPluginCopies();
  verifyMarketplaces();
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
  if (hasCommand("hermes")) {
    execFileSync("hermes", ["plugins", "validate", "hermes/ast-codemap"], INHERIT);
    execFileSync("hermes", ["plugins", "doctor", "hermes/ast-codemap", "--ci"], INHERIT);
  } else if (opts.requireHermes === true) {
    throw new Error("hermes CLI not found on PATH; install hermes before release verification.");
  }
  verifyBenchmarks(version);
}

async function cmdVerify(opts: { allowDirty?: boolean } = {}): Promise<void> {
  const allowDirty = opts.allowDirty ?? false;
  const version = readPluginVersion();
  const dirty = execFileSync("git", ["status", "--porcelain"], CAPTURE).trim().length > 0;
  console.log(
    `Verifying ast-codemap v${version} (dirty=${String(dirty)}, allowDirty=${String(allowDirty)})`,
  );

  verifyRepositoryFiles(version, { requireHermes: true });

  execFileSync("npm", ["run", "types"], INHERIT);
  execFileSync("npm", ["run", "setup:pyright"], INHERIT);
  const generatedDrift = execFileSync(
    "git",
    ["status", "--porcelain", "--", "docs/_generated"],
    CAPTURE,
  ).trim();
  if (!allowDirty && generatedDrift.length > 0) {
    throw new Error(`docs/_generated differs from its generators:\n${generatedDrift}`);
  }

  const msrv = readPackageMsrv();
  const publishArgs = ["publish", "--dry-run", "--locked", "--target-dir", "target/publish-verify"];
  if (allowDirty) publishArgs.push("--allow-dirty");

  const jobs = process.env["CARGO_BUILD_JOBS"] ?? "2";
  if (jobs !== "1" && jobs !== "2") throw new Error("Use one or two Cargo jobs.");
  const verifiedEnv = { ...process.env, CODEMAP_BIN: VERIFICATION_BIN };
  const rustTrack = (async (): Promise<void> => {
    await runAsync("cargo", ["fmt", "--all", "--", "--check"]);
    await runAsync("cargo", [
      "clippy",
      "--workspace",
      "--all-targets",
      "--locked",
      "--",
      "-D",
      "warnings",
    ]);
    await runAsync("cargo", ["test", "--workspace", "--locked"]);
    await runAsync("cargo", [`+${msrv}`, "check", "--workspace", "--all-targets", "--locked"]);
    await runAsync("cargo", ["machete"]);
    await runAsync("cargo", ["deny", "check", "bans", "advisories", "licenses", "sources"]);
    await runAsync("cargo", [
      "build",
      "--release",
      "--locked",
      "--jobs",
      jobs,
      "--target-dir",
      VERIFICATION_TARGET,
    ]);

    const digest = fileSha256(VERIFICATION_BIN);
    const verOut = execFileSync(join(REPO_ROOT, "scripts", "codemap"), ["--version"], {
      ...CAPTURE,
      env: verifiedEnv,
    }).trim();
    if (verOut !== `codemap ${version}`) {
      throw new Error(
        `./scripts/codemap --version returned "${verOut}", expected "codemap ${version}"`,
      );
    }
    console.log(`✓ ./scripts/codemap --version -> ${verOut}`);

    await runAsync("npm", ["run", "check:hooks"], verifiedEnv);
    await runAsync("oxnode", ["./scripts/check-plugin-hooks.mts", "--offline"], verifiedEnv);
    await runAsync("npm", ["run", "check:oracles"], verifiedEnv);
    await runAsync("npm", ["run", "check:mcp-inspector"], verifiedEnv);
    verifySelfDiagnostics(verifiedEnv);
    if (fileSha256(VERIFICATION_BIN) !== digest)
      throw new Error("Codemap changed during verification");
    console.log(`✓ Verified ${VERIFICATION_BIN} sha256 ${digest}`);
  })();

  const isolatedCargoTrack = Promise.all([
    runAsync("cargo", [
      "clippy",
      "--manifest-path",
      "fuzz/Cargo.toml",
      "--all-targets",
      "--locked",
      "--",
      "-D",
      "warnings",
    ]),
    runAsync("cargo", publishArgs),
  ]);

  const tsAndDocsTrack = (async (): Promise<void> => {
    await Promise.all([
      (async () => {
        const failures: unknown[] = [];
        await VERIFY_TYPED_SCRIPTS.reduce(async (previous, script) => {
          await previous;
          try {
            await runAsync("npm", ["run", script]);
          } catch (error) {
            failures.push(error);
          }
        }, Promise.resolve());
        if (failures.length > 0) throw new AggregateError(failures, "Typed verification failed");
      })(),
      ...VERIFY_PARALLEL_TS_SCRIPTS.map((script) => runAsync("npm", ["run", script])),
      runAsync("agy", ["plugin", "validate", "antigravity/ast-codemap", "--strict"]),
      runAsync("mcp-publisher", ["validate"]),
      runAsync("actionlint", []),
      runAsync("zizmor", ["--persona", "pedantic", ".github/workflows"]),
      runAsync("shellcheck", [
        "--severity=warning",
        "scripts/codemap",
        "scripts/install.sh",
        ".githooks/pre-commit",
        ".githooks/pre-push",
      ]),
    ]);
    await VERIFY_DOCS_COMMANDS.reduce(
      (chain, [, [cmd, ...args]]) =>
        chain.then(() => {
          if (cmd === undefined) {
            return Promise.resolve();
          }
          return cmd === "blume"
            ? runAsync("npx", ["--no-install", "blume", ...args])
            : runAsync(cmd, args);
        }),
      Promise.resolve(),
    );
  })();

  await Promise.all([rustTrack, isolatedCargoTrack, tsAndDocsTrack]);

  mkdirSync(join(REPO_ROOT, ".blume"), { recursive: true });
  const stamp: ReleaseStamp = {
    version,
    head_sha: execFileSync("git", ["rev-parse", "HEAD"], CAPTURE).trim(),
    tree_sha: execFileSync("git", ["rev-parse", "HEAD^{tree}"], CAPTURE).trim(),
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
  requiredJobName?: string;
  timeoutMs?: number;
  pollIntervalMs?: number;
  dispatchDelayMs?: number;
}

const RELEASE_PUBLISH_JOB_NAME = "Publish GitHub Release";

export async function waitForWorkflowRun({
  octokit,
  workflowFile,
  sha,
  dispatchRef,
  dispatchInputs,
  minCreatedAtMs,
  requiredJobName,
  timeoutMs = 25 * 60_000,
  pollIntervalMs = 10_000,
  dispatchDelayMs = 30_000,
}: WaitWorkflowArgs) {
  const start = Date.now();
  let dispatched = false;
  let activeSha = sha;
  let activeRunId: number | null = null;
  let queuedSinceMs: number | null = null;
  const skippedRunIds = new Set<number>();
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
      head_sha: activeSha,
      per_page: 30,
    });
    const runs = listed.data.workflow_runs.filter(
      (r) =>
        Date.parse(r.created_at) >= minCreatedAtMs - 10_000 &&
        r.conclusion !== "cancelled" &&
        !skippedRunIds.has(r.id),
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
      if (!dispatched && Date.now() - start >= dispatchDelayMs) {
        console.log(`Dispatching ${workflowFile} on ${dispatchRef}…`);
        const refCommit = await octokit.rest.repos.getCommit({ ...GITHUB, ref: dispatchRef });
        await octokit.rest.actions.createWorkflowDispatch(dispatchRequest);
        activeSha = refCommit.data.sha;
        dispatched = true;
        queuedSinceMs = Date.now();
      }
      await setTimeout(pollIntervalMs);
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
        if (requiredJobName !== undefined) {
          const requiredJob = jobs.find((j) => j.name === requiredJobName);
          if (requiredJob === undefined || requiredJob.conclusion === "skipped") {
            skippedRunIds.add(activeRunId);
            activeRunId = null;
            if (runs.length > 1) {
              return poll();
            }
            await setTimeout(pollIntervalMs);
            return poll();
          }
        }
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

export async function findExistingReleaseRun({
  octokit,
  head,
  tag,
  remoteHasTag,
}: {
  octokit: Octokit;
  head: string;
  tag: string;
  remoteHasTag: boolean;
}) {
  const listed = await octokit.rest.actions.listWorkflowRuns({
    ...GITHUB,
    workflow_id: "release.yml",
    head_sha: head,
    per_page: 30,
  });
  const eligible = listed.data.workflow_runs.filter(
    (r) => r.conclusion !== "cancelled" && r.conclusion !== "startup_failure",
  );
  const completedSuccessRuns = eligible.filter(
    (r) => r.status === "completed" && r.conclusion === "success",
  );
  const completedChecks = await Promise.all(
    completedSuccessRuns.map(async (run) => {
      const jobs = (
        await octokit.rest.actions.listJobsForWorkflowRun({
          ...GITHUB,
          run_id: run.id,
          per_page: 50,
        })
      ).data.jobs;
      const publishJob = jobs.find((j) => j.name === RELEASE_PUBLISH_JOB_NAME);
      return publishJob !== undefined && publishJob.conclusion === "success" ? run : null;
    }),
  );
  const completedPublishingRun = completedChecks.find((run) => run !== null);
  if (completedPublishingRun !== undefined) {
    return completedPublishingRun;
  }
  return (
    eligible.find((r) => {
      if (r.status !== "in_progress" && r.status !== "queued") {
        return false;
      }
      if (remoteHasTag && r.event === "push" && r.head_branch === "master") {
        return false;
      }
      return r.head_branch === "master" || r.head_branch === tag || r.event === "workflow_dispatch";
    }) ?? null
  );
}

export interface CutWorkflowInputs {
  head: string;
  cutStartMs: number;
  publishedAtMs: number;
  retagUnpublished?: boolean;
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
  return {
    release: {
      sha: inputs.head,
      minCreatedAtMs: inputs.retagUnpublished === true ? inputs.cutStartMs : 0,
    },
    docs: {
      sha: inputs.head,
      minCreatedAtMs: inputs.publishedAtMs,
    },
    ci: { sha: inputs.head, minCreatedAtMs: 0 },
  };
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
  const headTree = execFileSync("git", ["rev-parse", "HEAD^{tree}"], CAPTURE).trim();

  const serverName = readServerRegistryName();
  const crateRelease = new Request(`https://crates.io/api/v1/crates/ast-codemap/${version}`, {
    headers: { "User-Agent": "ast-codemap-release-script" },
  });
  const mcpRegistryRelease = new Request(mcpRegistryVersionUrl(serverName, version), {
    headers: { "User-Agent": "ast-codemap-release-script" },
  });
  const octokit = new Octokit({ auth: execFileSync("gh", ["auth", "token"], CAPTURE).trim() });
  const [crateCheck, mcpRegistryCheck, releases] = await Promise.all([
    fetch(crateRelease),
    fetch(mcpRegistryRelease),
    octokit.paginate(octokit.rest.repos.listReleases, {
      ...GITHUB,
      per_page: 100,
    }),
  ]);
  const ghReleaseExists = releases.some((release) => release.tag_name === tag);

  if (crateCheck.status === 200 && ghReleaseExists && mcpRegistryCheck.status === 200) {
    console.log(
      `✓ ${tag} is already live on GitHub Releases, crates.io, and the Official MCP Registry.`,
    );
    await syncDogfoodTools({ astCodemapVersion: version });
    return;
  }

  const localTagExists =
    spawnSync("git", ["rev-parse", "-q", "--verify", `refs/tags/${tag}`], QUIET).status === 0;
  let remoteHasTag =
    execFileSync("git", ["ls-remote", "--tags", "origin", `refs/tags/${tag}`], CAPTURE).trim()
      .length > 0;

  let existingReleaseRun = retagUnpublished
    ? null
    : await findExistingReleaseRun({ octokit, head, tag, remoteHasTag });

  if (!retagUnpublished && existingReleaseRun === null && !remoteHasTag) {
    const remoteMaster = await octokit.rest.repos.getCommit({ ...GITHUB, ref: "master" });
    if (remoteMaster.data.sha === head) {
      const pollAutoRelease = async (attempt: number): Promise<typeof existingReleaseRun> => {
        console.log(
          `… HEAD ${head.slice(0, 7)} is already on origin/master; checking for auto-triggered release.yml run (${String(attempt)}/2)…`,
        );
        await setTimeout(5_000);
        const found = await findExistingReleaseRun({ octokit, head, tag, remoteHasTag });
        if (found !== null || attempt >= 2) {
          return found;
        }
        return pollAutoRelease(attempt + 1);
      };
      existingReleaseRun = await pollAutoRelease(1);
    }
  }

  if (retagUnpublished) {
    if (crateCheck.status === 200 || ghReleaseExists || mcpRegistryCheck.status === 200) {
      throw new Error(
        `Refusing --retag-unpublished because ${tag} is already partially published (crates.io=${String(crateCheck.status)}, ghRelease=${String(ghReleaseExists)}, mcpRegistry=${String(mcpRegistryCheck.status)}).`,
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
      (r) =>
        r.status !== "completed" &&
        (r.head_branch === tag || (r.head_branch === "master" && r.head_sha === head)),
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
    if (remoteHasTag) {
      execFileSync("git", ["push", "origin", `:refs/tags/${tag}`], INHERIT);
      remoteHasTag = false;
    }
    if (localTagExists) {
      execFileSync("git", ["tag", "-d", tag], INHERIT);
    }
  }

  if (existingReleaseRun === null) {
    let alreadyVerified = false;
    if (existsSync(STAMP_PATH)) {
      const stamp: unknown = JSON.parse(readFileSync(STAMP_PATH, "utf8"));
      if (!validateReleaseStamp(stamp)) {
        throw new Error(
          `${STAMP_PATH} fails its schema: ${ajv2020.errorsText(validateReleaseStamp.errors)} — delete it and run \`npm run release:verify\`.`,
        );
      }
      if (
        stamp.head_sha === head &&
        stamp.tree_sha === headTree &&
        stamp.version === version &&
        !stamp.dirty
      ) {
        alreadyVerified = true;
        console.log(
          `✓ Reusing fresh verification stamp for ${tag} @ ${head.slice(0, 7)} (${stamp.verified_at})`,
        );
      }
    }
    if (!alreadyVerified) {
      await cmdVerify({ allowDirty: false });
    }
    if (!retagUnpublished) {
      existingReleaseRun = await findExistingReleaseRun({ octokit, head, tag, remoteHasTag });
    }
  }

  const cutStartMs = Date.now();
  const reusingExistingRelease = existingReleaseRun !== null;

  if (existingReleaseRun !== null) {
    console.log(
      `✓ Attaching to existing release.yml run ${String(existingReleaseRun.id)} (${existingReleaseRun.event} on ${existingReleaseRun.head_branch ?? "unknown"}) for ${tag} @ ${head.slice(0, 7)}`,
    );
  } else {
    if (retagUnpublished || !localTagExists) {
      execFileSync("git", ["tag", "-a", tag, "-m", `Release ast-codemap ${tag}`], INHERIT);
    }
    const tagTarget = execFileSync("git", ["rev-list", "-n", "1", tag], CAPTURE).trim();
    if (tagTarget !== head) {
      throw new Error(
        `Local tag ${tag} points to ${tagTarget}, not HEAD ${head}. Pass --retag-unpublished if unpublished.`,
      );
    }
    execFileSync("git", ["push", "--atomic", "origin", "master", `refs/tags/${tag}`], INHERIT);
  }

  const initialPlan = cutWorkflowPlan({
    head,
    cutStartMs,
    publishedAtMs: cutStartMs,
    retagUnpublished: retagUnpublished || !reusingExistingRelease,
  });

  const releaseRun = await waitForWorkflowRun({
    octokit,
    workflowFile: "release.yml",
    sha: initialPlan.release.sha,
    dispatchRef: "master",
    dispatchInputs: { tag },
    minCreatedAtMs: initialPlan.release.minCreatedAtMs,
    requiredJobName: RELEASE_PUBLISH_JOB_NAME,
    timeoutMs: 30 * 60_000,
  });

  if (reusingExistingRelease) {
    execFileSync("git", ["fetch", "--tags", "origin"], INHERIT);
  }

  const ghRelease = await octokit.rest.repos.getReleaseByTag({
    ...GITHUB,
    tag,
  });
  const ghRel = ghRelease.data;
  const assetNames = ghRel.assets.map((a) => a.name).toSorted();
  const required = [
    "SHA256SUMS",
    "codemap-aarch64-apple-darwin.tar.gz",
    "codemap-x86_64-apple-darwin.tar.gz",
  ];
  if (!isDeepStrictEqual(assetNames, required)) {
    throw new Error(`Unexpected macOS release assets for ${tag}: ${assetNames.join(", ")}`);
  }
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
  const sums = await sumsResponse.text();
  if (sumsAsset.digest !== `sha256:${createHash("sha256").update(sums).digest("hex")}`) {
    throw new Error(`GitHub Release ${tag} SHA256SUMS does not match its published digest`);
  }
  const checksums = ghRel.assets
    .filter((asset) => asset.name !== "SHA256SUMS")
    .map((asset) => {
      if (!asset.digest?.startsWith("sha256:") || asset.digest.length !== 71 || asset.size === 0) {
        throw new Error(`Invalid release archive or digest for ${asset.name}`);
      }
      return `${asset.digest.slice(7)}  ${asset.name}`;
    });
  if (!isDeepStrictEqual(sums.trimEnd().split("\n").toSorted(), checksums.toSorted())) {
    throw new Error(`GitHub Release ${tag} archive digests differ from SHA256SUMS`);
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
  const workflowPlan = cutWorkflowPlan({
    head,
    cutStartMs,
    publishedAtMs: Date.parse(publishedAt),
  });

  const [crateLive, mcpLive] = await Promise.all([
    pollHttp200(crateRelease, `crates.io index for ast-codemap ${version}`, 1),
    pollHttp200(mcpRegistryRelease, `Official MCP Registry for ${serverName} ${version}`, 1),
    waitForWorkflowRun({
      octokit,
      workflowFile: "docs.yml",
      sha: workflowPlan.docs.sha,
      dispatchRef: "master",
      minCreatedAtMs: workflowPlan.docs.minCreatedAtMs,
      timeoutMs: 10 * 60_000,
    }),
    waitForWorkflowRun({
      octokit,
      workflowFile: "ci.yml",
      sha: workflowPlan.ci.sha,
      dispatchRef: "master",
      minCreatedAtMs: workflowPlan.ci.minCreatedAtMs,
      timeoutMs: 15 * 60_000,
    }),
  ]);
  if (!crateLive) {
    throw new Error(
      `ast-codemap ${version} did not appear on crates.io after release.yml run ${String(releaseRun.id)}`,
    );
  }
  console.log(`✓ crates.io verified: https://crates.io/crates/ast-codemap/${version}`);
  if (!mcpLive) {
    throw new Error(
      `${serverName} ${version} did not appear on Official MCP Registry after release.yml run ${String(releaseRun.id)}`,
    );
  }
  console.log(`✓ Official MCP Registry verified: ${mcpRegistryRelease.url}`);

  console.log(
    `✓ RELEASE ${tag} COMPLETE — GitHub Release assets, crates.io, Official MCP Registry, CI, and GitHub Pages are all verified green.`,
  );
  await syncDogfoodTools({ astCodemapVersion: version });
}

function hasCommand(binary: string): boolean {
  return spawnSync("which", [binary], QUIET).status === 0;
}

function resolveCodemapInstallDir(): string {
  const located = spawnSync("which", ["codemap"], CAPTURE);
  if (located.status === 0) {
    const resolvedPath = located.stdout.trim();
    if (resolvedPath.length > 0 && !resolvedPath.startsWith(REPO_ROOT)) {
      return dirname(resolvedPath);
    }
  }
  return join(homedir(), ".local", "bin");
}

function syncPublishedCodemapBinary(version: string): void {
  const installDir = resolveCodemapInstallDir();
  execFileSync("sh", [join(REPO_ROOT, "scripts", "install.sh")], {
    cwd: REPO_ROOT,
    stdio: "inherit",
    env: {
      ...process.env,
      CODEMAP_VERSION: `v${version}`,
      CODEMAP_INSTALL_DIR: installDir,
    },
  });
  const installedBin = join(installDir, "codemap");
  const got = execFileSync(installedBin, ["--version"], CAPTURE).trim();
  const expected = `codemap ${version}`;
  if (got !== expected) {
    throw new Error(`Installed ${installedBin} reported "${got}", expected "${expected}"`);
  }
  console.log(`✓ Global codemap binary updated: ${installedBin} -> ${got}`);
}

export function assertInstalledAgyVersions(
  rawPlugins: unknown,
  expected: readonly { name: string; version: string }[],
): void {
  if (!validateAgyPluginList(rawPlugins)) {
    throw new Error(
      `agy plugin list --json failed schema validation: ${ajvDraft07.errorsText(validateAgyPluginList.errors)}`,
    );
  }
  for (const target of expected) {
    const found = rawPlugins.find((plugin) => plugin.name === target.name);
    if (found === undefined) {
      throw new Error(`Antigravity plugin "${target.name}" is not installed after sync`);
    }
    if (!found.enabled) {
      throw new Error(`Antigravity plugin "${target.name}" is disabled after sync`);
    }
    if (found.version !== target.version) {
      throw new Error(
        `Antigravity plugin "${target.name}" installed version is ${String(found.version)}, expected ${target.version}`,
      );
    }
  }
}

export function assertClaudePluginVersions(
  listedRaw: unknown,
  expected: readonly { id: string; version: string }[],
): void {
  if (!validateClaudePluginList(listedRaw)) {
    throw new Error(
      `claude plugin list --json fails schema: ${ajvDraft07.errorsText(validateClaudePluginList.errors)}`,
    );
  }
  for (const target of expected) {
    const matches = listedRaw.filter((entry) => entry.id === target.id);
    if (matches.length === 0) {
      throw new Error(`Claude Code plugin "${target.id}" is not listed after sync`);
    }
    for (const plugin of matches) {
      if (plugin.version !== target.version) {
        throw new Error(
          `Claude Code plugin "${target.id}" installed version is ${String(plugin.version)}, expected ${target.version}`,
        );
      }
      if (!plugin.enabled) {
        throw new Error(`Claude Code plugin "${target.id}" is not enabled after sync`);
      }
    }
  }
}

async function syncAntigravityPlugins(
  octokit: Octokit,
  astTag: string,
  astVersion: string,
  oxcgenTag: string,
  oxcgenVersion: string,
): Promise<void> {
  if (!hasCommand("agy")) {
    return;
  }
  const tmpDir = mkdtempSync(join(tmpdir(), "ast-codemap-agy-"));
  try {
    const astArchivePath = join(tmpDir, "ast-codemap.tar");
    execFileSync(
      "git",
      ["archive", "--format=tar", "--output", astArchivePath, astTag, "antigravity/ast-codemap"],
      INHERIT,
    );
    execFileSync("tar", ["-xf", astArchivePath, "-C", tmpDir], INHERIT);
    const astAgyDir = join(tmpDir, "antigravity", "ast-codemap");
    execFileSync("agy", ["plugin", "validate", astAgyDir, "--strict"], INHERIT);
    execFileSync("agy", ["plugin", "install", astAgyDir], INHERIT);
    execFileSync("agy", ["plugin", "enable", "ast-codemap"], INHERIT);

    const oxcgenTarball = await octokit.rest.repos.downloadTarballArchive({
      owner: GITHUB.owner,
      repo: "oxcgen",
      ref: oxcgenTag,
    });
    if (!(oxcgenTarball.data instanceof ArrayBuffer)) {
      throw new Error(`Expected ArrayBuffer for oxcgen ${oxcgenTag} tarball archive`);
    }
    const oxcgenArchivePath = join(tmpDir, "oxcgen.tar.gz");
    writeFileSync(oxcgenArchivePath, Buffer.from(oxcgenTarball.data));
    const oxcgenExtractDir = join(tmpDir, "oxcgen-src");
    mkdirSync(oxcgenExtractDir, { recursive: true });
    execFileSync(
      "tar",
      ["-xzf", oxcgenArchivePath, "-C", oxcgenExtractDir, "--strip-components=1"],
      INHERIT,
    );
    const oxcgenAgyDir = join(oxcgenExtractDir, "antigravity", "oxcgen");
    execFileSync("agy", ["plugin", "validate", oxcgenAgyDir, "--strict"], INHERIT);
    execFileSync("agy", ["plugin", "install", oxcgenAgyDir], INHERIT);
    execFileSync("agy", ["plugin", "enable", "oxcgen"], INHERIT);
  } finally {
    rmSync(tmpDir, { recursive: true, force: true });
  }
  const listed: unknown = JSON.parse(execFileSync("agy", ["plugin", "list", "--json"], CAPTURE));
  assertInstalledAgyVersions(listed, [
    { name: "ast-codemap", version: astVersion },
    { name: "oxcgen", version: oxcgenVersion },
  ]);
  console.log(
    `✓ Antigravity plugins synced & verified (ast-codemap ${astVersion}, oxcgen ${oxcgenVersion})`,
  );
}

function lineListHasToken(output: string, token: string): boolean {
  return output.split("\n").some((line) =>
    line
      .trim()
      .split(" ")
      .filter((part) => part.length > 0)
      .some((part) => part === token),
  );
}

function syncClaudePlugins(astVersion: string, oxcgenVersion: string): void {
  if (!hasCommand("claude")) {
    return;
  }
  const marketplaces = execFileSync("claude", ["plugin", "marketplace", "list"], CAPTURE);
  const claudeMarketplaces: readonly { name: string; repoRef: string }[] = [
    { name: "ast-codemap", repoRef: `${GITHUB.owner}/${GITHUB.repo}` },
    { name: "oxcgen", repoRef: `${GITHUB.owner}/oxcgen` },
  ];
  for (const { name, repoRef } of claudeMarketplaces) {
    if (lineListHasToken(marketplaces, name)) {
      execFileSync("claude", ["plugin", "marketplace", "update", name], INHERIT);
    } else {
      execFileSync("claude", ["plugin", "marketplace", "add", repoRef], INHERIT);
    }
  }
  const installedRaw: unknown = JSON.parse(
    execFileSync("claude", ["plugin", "list", "--json"], CAPTURE),
  );
  if (!validateClaudePluginList(installedRaw)) {
    throw new Error(
      `claude plugin list --json fails schema: ${ajvDraft07.errorsText(validateClaudePluginList.errors)}`,
    );
  }
  for (const pluginId of ["ast-codemap@ast-codemap", "oxcgen@oxcgen"]) {
    if (installedRaw.some((entry) => entry.id === pluginId)) {
      execFileSync("claude", ["plugin", "update", pluginId, "--yes"], INHERIT);
    } else {
      execFileSync("claude", ["plugin", "install", pluginId], INHERIT);
    }
  }
  const verifiedList: unknown = JSON.parse(
    execFileSync("claude", ["plugin", "list", "--json"], CAPTURE),
  );
  assertClaudePluginVersions(verifiedList, [
    { id: "ast-codemap@ast-codemap", version: astVersion },
    { id: "oxcgen@oxcgen", version: oxcgenVersion },
  ]);
  console.log(
    `✓ Claude Code plugins synced & verified (ast-codemap ${astVersion}, oxcgen ${oxcgenVersion})`,
  );
}

export function codexMarketplaceAction(
  listedRaw: unknown,
  name: string,
): "upgrade" | "add" | "skip" {
  if (!validateCodexMarketplaceList(listedRaw)) {
    throw new Error(
      `codex plugin marketplace list --json fails schema: ${ajvDraft07.errorsText(validateCodexMarketplaceList.errors)}`,
    );
  }
  const entry = listedRaw.marketplaces.find((marketplace) => marketplace.name === name);
  if (entry === undefined) {
    return "add";
  }
  return entry.marketplaceSource?.sourceType === "git" ? "upgrade" : "skip";
}

function syncCodexPlugins(astVersion: string, oxcgenVersion: string): void {
  if (!hasCommand("codex")) {
    return;
  }
  const marketplacesRaw: unknown = JSON.parse(
    execFileSync("codex", ["plugin", "marketplace", "list", "--json"], CAPTURE),
  );
  const codexMarketplaces: readonly {
    name: string;
    gitUrl: string;
    pluginId: string;
    expectedVersion: string;
  }[] = [
    {
      name: "ast-codemap",
      gitUrl: `https://github.com/${GITHUB.owner}/${GITHUB.repo}.git`,
      pluginId: "ast-codemap@ast-codemap",
      expectedVersion: astVersion,
    },
    {
      name: "oxcgen",
      gitUrl: `https://github.com/${GITHUB.owner}/oxcgen.git`,
      pluginId: "oxcgen@oxcgen",
      expectedVersion: oxcgenVersion,
    },
  ];
  for (const { name, gitUrl, pluginId, expectedVersion } of codexMarketplaces) {
    const action = codexMarketplaceAction(marketplacesRaw, name);
    if (action === "upgrade") {
      execFileSync("codex", ["plugin", "marketplace", "upgrade", name], INHERIT);
    } else if (action === "add") {
      execFileSync("codex", ["plugin", "marketplace", "add", gitUrl], INHERIT);
    }
    execFileSync("codex", ["plugin", "add", pluginId], INHERIT);
    const listed = execFileSync(
      "codex",
      ["plugin", "list", "--marketplace", name, "--json"],
      CAPTURE,
    );
    execFileSync(
      "jq",
      [
        "-e",
        "--arg",
        "id",
        pluginId,
        "--arg",
        "version",
        expectedVersion,
        "[.installed[] | select(.pluginId == $id)] | length == 1 and .[0].installed == true and .[0].enabled == true and .[0].version == $version",
      ],
      { input: listed },
    );
  }
  console.log(
    `✓ Codex plugins synced & verified (ast-codemap ${astVersion}, oxcgen ${oxcgenVersion})`,
  );
}

async function syncHermesPlugins(
  octokit: Octokit,
  astVersion: string,
  oxcgenVersion: string,
): Promise<void> {
  if (!hasCommand("hermes")) {
    return;
  }
  const plugins = new Map([
    [GITHUB.repo, astVersion],
    ["oxcgen", oxcgenVersion],
  ]);
  const revisions = await Promise.all(
    Array.from(plugins, async ([repo, version]) => {
      const commit = await octokit.rest.repos.getCommit({
        owner: GITHUB.owner,
        repo,
        ref: `v${version}`,
      });
      return { repo, sha: commit.data.sha };
    }),
  );
  for (const { repo, sha } of revisions) {
    execFileSync(
      "hermes",
      [
        "plugins",
        "install",
        `${GITHUB.owner}/${repo}/hermes/${repo}`,
        "--ref",
        sha,
        "--force",
        "--enable",
        "--yes-deps",
      ],
      INHERIT,
    );
  }
  const rows = execFileSync("hermes", ["plugins", "list", "--plain", "--no-bundled"], CAPTURE)
    .split("\n")
    .map((line) => line.trim().split(" ").filter(Boolean));
  for (const [name, version] of plugins) {
    const matches = rows.filter((row) => row.at(-1) === name);
    if (matches.length !== 1 || matches[0]?.join(" ") !== `enabled user ${version} ${name}`) {
      throw new Error(`Hermes did not activate ${name} ${version}`);
    }
  }
  console.log("✓ Hermes plugins synced (ast-codemap, oxcgen)");
}

async function syncDogfoodTools(opts: { astCodemapVersion?: string } = {}): Promise<void> {
  const octokit = new Octokit({ auth: execFileSync("gh", ["auth", "token"], CAPTURE).trim() });
  const astVersion =
    opts.astCodemapVersion ??
    (await octokit.rest.repos.getLatestRelease({ ...GITHUB })).data.tag_name.replace("v", "");
  const astTag = `v${astVersion}`;
  const oxcgenVersion = packageJson.devDependencies.oxcgen;
  const oxcgenTag = `v${oxcgenVersion}`;
  const release = await octokit.rest.repos.getLatestRelease({
    owner: GITHUB.owner,
    repo: "oxcgen",
  });
  if (release.data.tag_name !== oxcgenTag) {
    throw new Error(
      `The marketplace release differs from the pinned ${oxcgenTag}. Refusing to update installed plugins.`,
    );
  }
  execFileSync("git", ["fetch", "--tags", "origin"], INHERIT);

  syncPublishedCodemapBinary(astVersion);
  await syncAntigravityPlugins(octokit, astTag, astVersion, oxcgenTag, oxcgenVersion);
  syncClaudePlugins(astVersion, oxcgenVersion);
  syncCodexPlugins(astVersion, oxcgenVersion);
  await syncHermesPlugins(octokit, astVersion, oxcgenVersion);
  console.log(`✓ Dogfood sync complete (ast-codemap ${astTag}, oxcgen ${oxcgenTag})`);
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === import.meta.filename) {
  const [sub, ...rest] = process.argv.slice(2);
  if (sub === "prepare") {
    await cmdPrepare(rest[0], { verify: rest.includes("--verify") });
  } else if (sub === "verify") {
    await cmdVerify({ allowDirty: rest.includes("--allow-dirty") });
  } else if (sub === "check-javascript") {
    verifyNoJavaScriptFiles();
  } else if (sub === "check-plugin-copies") {
    verifyPluginCopies();
  } else if (sub === "write-plugin-copies") {
    writePluginCopies();
  } else if (sub === "diagnostics") {
    verifySelfDiagnostics();
  } else if (sub === "check-repository") {
    verifyRepositoryFiles(readPluginVersion());
  } else if (sub === "check-staged-docs") {
    cmdCheckStagedDocs();
  } else if (sub === "check-benchmarks-fresh") {
    verifyFreshBenchmarks(readPluginVersion(), fileSha256(SOURCE_BIN));
  } else if (sub === "cut") {
    await cmdCut({ retagUnpublished: rest.includes("--retag-unpublished") });
  } else if (sub === "ship") {
    await cmdShip(rest[0], { retagUnpublished: rest.includes("--retag-unpublished") });
  } else if (sub === "dogfood-sync") {
    if (rest.length > 0) throw new Error("dogfood-sync accepts no arguments");
    await syncDogfoodTools();
  } else {
    throw new Error(
      "Usage: oxnode ./scripts/release.mts <prepare <X.Y.Z> | verify [--allow-dirty] | check-javascript | check-plugin-copies | write-plugin-copies | diagnostics | check-repository | check-staged-docs | check-benchmarks-fresh | cut [--retag-unpublished] | ship <X.Y.Z> [--retag-unpublished] | dogfood-sync>",
    );
  }
}
