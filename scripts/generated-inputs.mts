/**
 * The inputs the image generators and the release script share: the repository root, the
 * generated data files validated against their schemas, and the Google Fonts families the cards
 * render with. Each script holds no copy of a file shape or a font list.
 */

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
  OracleReport,
} from "./report-types.ts";
import {
  ajv2020,
  pluginIdentity,
  validateBenchReport,
  validateCodemapConfig,
  validateOracleReport,
  validateVisualWidgets,
} from "./validators.mts";

export const REPO_ROOT = resolve(import.meta.dirname, "..");
/** The pinned facebook/react checkout `examples/agent_vs_codemap.rs` clones. */
export const REACT_CORPUS = join(REPO_ROOT, "target", "bench", "react");
/** Child-process output limit: execFile's 1 MiB default is too small for corpus listings and agent streams. */
export const MAX_OUTPUT_BYTES = 256 * 1024 * 1024;
const BENCH_PATH = join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json");
const WIDGETS_PATH = join(REPO_ROOT, "docs", "_generated", "visual-widgets.json");
const ORACLE_PATH = join(REPO_ROOT, "docs", "_generated", "oracle-measurements.json");
const CONFIG_PATH = join(REPO_ROOT, ".codemap.toml");

/** The families `googleFonts` loads for every card, as `DISPLAY` and `MONO` name them. */
export const FONT_FAMILIES: GoogleFontFamily[] = [
  { name: "Hanken Grotesk", weight: [400, 500, 600, 700] },
  { name: "IBM Plex Mono", weight: [400, 500, 600, 700] },
];
export const DISPLAY = '"Hanken Grotesk"';
export const MONO = '"IBM Plex Mono"';

/** The version every manifest carries. */
export function readPluginVersion(): string {
  return pluginIdentity(JSON.parse(readFileSync(join(REPO_ROOT, "plugin.json"), "utf8"))).version;
}

/** The product name, links and commands every generated image prints. */
export interface ProductLinks {
  /** `plugin.json` `name`. */
  name: string;
  /** `plugin.json` `homepage` without its scheme. */
  site: string;
  /** `plugin.json` `repository` without its scheme. */
  repository: string;
  /** The Homebrew install: the `<owner>/homebrew-tap` repository's formula of the same name. */
  brewInstall: string;
  /** The crates.io install of the crate, which carries the plugin's name. */
  cargoInstall: string;
  /** The first commands in a repository, from `docs/quickstart.mdx`. */
  quickstart: string;
}

/** A URL without its scheme or a trailing slash: `github.com/owner/repo`. */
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

/** The product logo and the MCP logo, as the generators draw them. */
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

/** An agent's logo, from the `public/` path its benchmark summary names. */
export function readAgentIcon(agent: AgentBenchSummary): Uint8Array {
  return readFileSync(join(REPO_ROOT, "public", agent.logo));
}

/** `.codemap.toml`, parsed and validated against the schema `codemap` derives from `Config`. */
export function readCodemapConfig(): Config {
  const config: unknown = parse(readFileSync(CONFIG_PATH, "utf8"));
  if (!validateCodemapConfig(config)) {
    throw new Error(
      `${CONFIG_PATH} fails its schema: ${ajv2020.errorsText(validateCodemapConfig.errors)}`,
    );
  }
  return config;
}

/** This repository on GitHub, from `plugin.json`'s `repository` URL. */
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

/** The headless-agent benchmark report, validated against its schema. */
export function readBenchReport(): BenchReport {
  const report: unknown = JSON.parse(readFileSync(BENCH_PATH, "utf8"));
  if (!validateBenchReport(report)) {
    throw new Error(
      `${BENCH_PATH} fails its schema: ${ajv2020.errorsText(validateBenchReport.errors)}`,
    );
  }
  return report;
}

function fileSha256(path: string): string {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

/** The SHA-256 of the bytes of each data file the image generators read. */
export function readInputHashes(): InputHashes {
  return {
    benchmarks_sha256: fileSha256(BENCH_PATH),
    visual_widgets_sha256: fileSha256(WIDGETS_PATH),
    oracle_sha256: fileSha256(ORACLE_PATH),
  };
}

/** `readInputHashes` and the configuration file only the marketing generator reads. */
export function readMarketingInputHashes(): MarketingInputHashes {
  return { ...readInputHashes(), config_sha256: fileSha256(CONFIG_PATH) };
}

/** What `examples/agent_vs_codemap.rs` measured, validated against the schema it derives. */
export function readVisualWidgets(): VisualWidgets {
  const widgets: unknown = JSON.parse(readFileSync(WIDGETS_PATH, "utf8"));
  if (!validateVisualWidgets(widgets)) {
    throw new Error(
      `${WIDGETS_PATH} fails its schema: ${ajv2020.errorsText(validateVisualWidgets.errors)}`,
    );
  }
  return widgets;
}

/**
 * What `scripts/measure-oracle.mts` measured against the TypeScript-compiler and Jest oracle, the
 * owner of every accuracy figure, validated against its schema.
 */
export function readOracleReport(): OracleReport {
  const oracle: unknown = JSON.parse(readFileSync(ORACLE_PATH, "utf8"));
  if (!validateOracleReport(oracle)) {
    throw new Error(
      `${ORACLE_PATH} fails its schema: ${ajv2020.errorsText(validateOracleReport.errors)}`,
    );
  }
  return oracle;
}
