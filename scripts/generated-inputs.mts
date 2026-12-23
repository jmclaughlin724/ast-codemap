import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parse } from "smol-toml";
import type { GoogleFontFamily } from "takumi-js/helpers";
import type { Config } from "../docs/_generated/types/config.schema.ts";
import type { VisualWidgets } from "../docs/_generated/types/visual-widgets.schema.ts";
import type {
  AgentBenchSummary,
  BenchReport,
  InputHashes,
  MarketingInputHashes,
  NpmPackageManifest,
  OracleReport,
} from "./report-types.ts";
import {
  ajv2020,
  ajvDraft07,
  pluginIdentity,
  validateBenchReport,
  validateCargoLock,
  validateCodemapConfig,
  validateNpmPackageManifest,
  validateOracleReport,
  validateVisualWidgets,
} from "./validators.mts";

export const REPO_ROOT = resolve(import.meta.dirname, "..");
export const SOURCE_BIN =
  process.env["CODEMAP_BIN"] ?? join(REPO_ROOT, "target", "release", "codemap");
export const VERIFICATION_TARGET = join(REPO_ROOT, "target", "release-verify");
export const VERIFICATION_BIN = join(VERIFICATION_TARGET, "release", "codemap");
export const GRAFANA_CORPUS = join(REPO_ROOT, "target", "bench", "grafana");
export const VSCODE_CORPUS = join(REPO_ROOT, "target", "bench", "vscode");
export const VSCODE_REPO = "microsoft/vscode";
export const VSCODE_COMMIT = "2d5ea84cb35cb9b98c2db8ce48f7eb68ef22192f";
export const MAX_OUTPUT_BYTES = 256 * 1024 * 1024;
const BENCH_PATH = join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json");
const WIDGETS_PATH = join(REPO_ROOT, "docs", "_generated", "visual-widgets.json");
const ORACLE_PATH = join(REPO_ROOT, "docs", "_generated", "oracle-measurements.json");
const CONFIG_PATH = join(REPO_ROOT, ".codemap.toml");

export const FONT_FAMILIES: GoogleFontFamily[] = [
  { name: "Hanken Grotesk", weight: [400, 500, 600, 700] },
  { name: "IBM Plex Mono", weight: [400, 500, 600, 700] },
];
export const DISPLAY = '"Hanken Grotesk"';
export const MONO = '"IBM Plex Mono"';

export function asRecord(value: unknown): Map<string, unknown> | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return undefined;
  }
  return new Map(Object.entries(value));
}

export function readPluginVersion(): string {
  return pluginIdentity(JSON.parse(readFileSync(join(REPO_ROOT, "plugin.json"), "utf8"))).version;
}

export interface DocVariables {
  [key: string]: string;
  version: string;
  repository: string;
  claude_code_version: string;
  claude_sdk_version: string;
  codex_sdk_version: string;
  blume_version: string;
  ajv_version: string;
  oxlint_version: string;
  oxcgen_version: string;
  tsrs_version: string;
  ts_json_schema_generator_version: string;
  rmcp_version: string;
  schemars_version: string;
  nodejs_package_json_version: string;
  deno_package_json_version: string;
  criterion_version: string;
  typify_version: string;
}

function stripVersionPrefix(raw: string): string {
  if (raw.startsWith("^") || raw.startsWith("~")) {
    return raw.slice(1);
  }
  return raw;
}

function compareSemverParts(left: string, right: string): number {
  const leftParts = left.split("-")[0]?.split(".").map(Number) ?? [];
  const rightParts = right.split("-")[0]?.split(".").map(Number) ?? [];
  const length = Math.max(leftParts.length, rightParts.length);
  for (let index = 0; index < length; index += 1) {
    const delta = (leftParts[index] ?? 0) - (rightParts[index] ?? 0);
    if (delta !== 0) {
      return delta;
    }
  }
  return left.localeCompare(right);
}

function readValidatedManifest(relPath: string): NpmPackageManifest {
  const fullPath = join(REPO_ROOT, relPath);
  const parsed: unknown = JSON.parse(readFileSync(fullPath, "utf8"));
  if (!validateNpmPackageManifest(parsed)) {
    throw new Error(
      `${relPath} fails NpmPackageManifest schema: ${ajvDraft07.errorsText(validateNpmPackageManifest.errors)}`,
    );
  }
  return parsed;
}

function requireManifestDep(
  manifest: NpmPackageManifest,
  relPath: string,
  section: "dependencies" | "devDependencies",
  depName: string,
): string {
  const raw = manifest[section]?.[depName];
  if (raw === undefined || raw.length === 0) {
    throw new Error(`${relPath} missing ${section}.${depName}`);
  }
  return stripVersionPrefix(raw);
}

export function readDocVariables(): DocVariables {
  const { version, repository } = pluginIdentity(
    JSON.parse(readFileSync(join(REPO_ROOT, "plugin.json"), "utf8")),
  );
  const rootPkg = readValidatedManifest("package.json");
  const schemasPkg = readValidatedManifest("schemas/package.json");
  const claudeSdkPkg = readValidatedManifest(
    "node_modules/@anthropic-ai/claude-agent-sdk/package.json",
  );
  const claudeCodeVersion = claudeSdkPkg.claudeCodeVersion;
  if (claudeCodeVersion === undefined || claudeCodeVersion.length === 0) {
    throw new Error(
      "node_modules/@anthropic-ai/claude-agent-sdk/package.json missing claudeCodeVersion",
    );
  }
  const cargoLockRaw: unknown = parse(readFileSync(join(REPO_ROOT, "Cargo.lock"), "utf8"));
  if (!validateCargoLock(cargoLockRaw)) {
    throw new Error(
      `Cargo.lock fails CargoLock schema: ${ajvDraft07.errorsText(validateCargoLock.errors)}`,
    );
  }
  const crateVersion = (name: string): string => {
    const versions = cargoLockRaw.package
      .filter((pkg) => pkg.name === name)
      .map((pkg) => pkg.version)
      .toSorted(compareSemverParts);
    const highest = versions.at(-1);
    if (highest === undefined) {
      throw new Error(`Cargo.lock missing crate ${name}`);
    }
    return highest;
  };
  return {
    version,
    repository,
    claude_code_version: claudeCodeVersion,
    claude_sdk_version: requireManifestDep(
      rootPkg,
      "package.json",
      "devDependencies",
      "@anthropic-ai/claude-agent-sdk",
    ),
    codex_sdk_version: requireManifestDep(
      rootPkg,
      "package.json",
      "devDependencies",
      "@openai/codex-sdk",
    ),
    blume_version: requireManifestDep(rootPkg, "package.json", "dependencies", "blume"),
    ajv_version: requireManifestDep(rootPkg, "package.json", "devDependencies", "ajv"),
    oxlint_version: requireManifestDep(rootPkg, "package.json", "devDependencies", "oxlint"),
    oxcgen_version: requireManifestDep(rootPkg, "package.json", "devDependencies", "oxcgen"),
    tsrs_version: requireManifestDep(rootPkg, "package.json", "devDependencies", "tsrs"),
    ts_json_schema_generator_version: requireManifestDep(
      schemasPkg,
      "schemas/package.json",
      "devDependencies",
      "ts-json-schema-generator",
    ),
    rmcp_version: crateVersion("rmcp"),
    schemars_version: crateVersion("schemars"),
    nodejs_package_json_version: crateVersion("nodejs_package_json"),
    deno_package_json_version: crateVersion("deno_package_json"),
    criterion_version: crateVersion("criterion"),
    typify_version: crateVersion("typify"),
  };
}

export interface ProductLinks {
  name: string;
  site: string;
  repository: string;
  brewInstall: string;
  cargoInstall: string;
  quickstart: string;
}

function displayUrl(url: string): string {
  const { host, pathname } = new URL(url);
  return `${host}${pathname.endsWith("/") ? pathname.slice(0, -1) : pathname}`;
}

export function readProductLinks(): ProductLinks {
  const plugin = pluginIdentity(JSON.parse(readFileSync(join(REPO_ROOT, "plugin.json"), "utf8")));
  const { owner } = readGitHubRepository();
  return {
    name: plugin.name,
    site: displayUrl(plugin.homepage),
    repository: displayUrl(plugin.repository),
    brewInstall: `brew install ${owner}/tap/${plugin.name}`,
    cargoInstall: `cargo install ${plugin.name}`,
    quickstart: "codemap init --local && codemap map",
  };
}

export interface BrandIcons {
  logo: Uint8Array;
  mcp: Uint8Array;
}

export function readBrandIcons(): BrandIcons {
  return {
    logo: readFileSync(join(REPO_ROOT, "public", "logo.svg")),
    mcp: readFileSync(join(REPO_ROOT, "public", "agents", "mcp.svg")),
  };
}

export function readAgentIcon(agent: AgentBenchSummary): Uint8Array {
  return readFileSync(join(REPO_ROOT, "public", agent.logo));
}

export function readCodemapConfig(path: string = CONFIG_PATH): Config {
  const config: unknown = parse(readFileSync(path, "utf8"));
  if (!validateCodemapConfig(config)) {
    throw new Error(
      `${path} fails its schema: ${ajv2020.errorsText(validateCodemapConfig.errors)}`,
    );
  }
  return config;
}

export interface GitHubRepository {
  owner: string;
  repo: string;
}

export function readGitHubRepository(): GitHubRepository {
  const url = pluginIdentity(
    JSON.parse(readFileSync(join(REPO_ROOT, "plugin.json"), "utf8")),
  ).repository;
  const [owner, repo, ...rest] = new URL(url).pathname
    .split("/")
    .filter((segment) => segment.length > 0);
  if (owner === undefined || repo === undefined || rest.length > 0) {
    throw new Error(`plugin.json repository ${url} is not a https://github.com/<owner>/<repo> URL`);
  }
  return { owner, repo };
}

export function readBenchReport(): BenchReport {
  const report: unknown = JSON.parse(readFileSync(BENCH_PATH, "utf8"));
  if (!validateBenchReport(report)) {
    throw new Error(
      `${BENCH_PATH} fails its schema: ${ajv2020.errorsText(validateBenchReport.errors)}`,
    );
  }
  return report;
}

export function fileSha256(path: string): string {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

export function readInputHashes(): InputHashes {
  return {
    benchmarks_sha256: fileSha256(BENCH_PATH),
    visual_widgets_sha256: fileSha256(WIDGETS_PATH),
    oracle_sha256: fileSha256(ORACLE_PATH),
  };
}

export function readMarketingInputHashes(): MarketingInputHashes {
  return { ...readInputHashes(), config_sha256: fileSha256(CONFIG_PATH) };
}

export function readVisualWidgets(): VisualWidgets {
  const widgets: unknown = JSON.parse(readFileSync(WIDGETS_PATH, "utf8"));
  if (!validateVisualWidgets(widgets)) {
    throw new Error(
      `${WIDGETS_PATH} fails its schema: ${ajv2020.errorsText(validateVisualWidgets.errors)}`,
    );
  }
  return widgets;
}

export function readOracleReport(): OracleReport {
  const oracle: unknown = JSON.parse(readFileSync(ORACLE_PATH, "utf8"));
  if (!validateOracleReport(oracle)) {
    throw new Error(
      `${ORACLE_PATH} fails its schema: ${ajv2020.errorsText(validateOracleReport.errors)}`,
    );
  }
  return oracle;
}
