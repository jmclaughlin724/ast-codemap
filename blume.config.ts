import { readFileSync } from "node:fs";
import { defineConfig } from "blume";
import { anthropic } from "blume/ai";
import { node } from "blume/deploy";
import { parse } from "smol-toml";
import { pluginRepository, pluginVersion } from "./components/scripts/measurements.ts";
import sdk from "./node_modules/@anthropic-ai/claude-agent-sdk/package.json" with { type: "json" };
import lock from "./package-lock.json" with { type: "json" };
import { ajvDraft07, validateCargoLock, validateNpmPackageManifest } from "./schema-validation.mts";
import schemaLock from "./schemas/package-lock.json" with { type: "json" };
import type { CargoLockSchema } from "./schemas/reports/cargo-lock.schema.ts";

const server = process.env["DOCS_SERVER"] === "1";
const site = "https://jmclaughlin724.github.io";
const base = "/ast-codemap";

if (!validateNpmPackageManifest(sdk)) {
  throw new Error(
    `Invalid agent SDK manifest: ${ajvDraft07.errorsText(validateNpmPackageManifest.errors)}`,
  );
}
if (
  !sdk.claudeCodeVersion?.trim() ||
  sdk.version !== lock.packages["node_modules/@anthropic-ai/claude-agent-sdk"].version
) {
  throw new Error("Expected the locked agent SDK with a Claude Code version");
}
const cargo = parse(readFileSync(new URL("./Cargo.lock", import.meta.url), "utf8"));
if (!validateCargoLock(cargo)) {
  throw new Error(`Invalid Cargo.lock: ${ajvDraft07.errorsText(validateCargoLock.errors)}`);
}
const crates: CargoLockSchema = cargo;
function lockedCrate(name: string, dependencies?: string[]) {
  const [entry, duplicate] = crates.package.filter(
    (pkg) =>
      pkg.name === name &&
      (dependencies === undefined ||
        dependencies.includes(name) ||
        dependencies.includes(`${name} ${pkg.version}`)),
  );
  if (entry === undefined || duplicate !== undefined) {
    throw new Error(`Expected one resolved ${name} version in Cargo.lock`);
  }
  return entry;
}
const rmcp = lockedCrate("rmcp");
const dependencies = rmcp["dependencies"];
if (
  !Array.isArray(dependencies) ||
  !dependencies.every((dependency) => typeof dependency === "string")
) {
  throw new Error("Cargo.lock must identify the runtime dependencies of rmcp");
}
const variables = {
  repository: pluginRepository,
  version: pluginVersion,
  claude_code_version: sdk.claudeCodeVersion,
  claude_sdk_version: sdk.version,
  codex_sdk_version: lock.packages["node_modules/@openai/codex-sdk"].version,
  ts_json_schema_generator_version:
    schemaLock.packages["node_modules/ts-json-schema-generator"].version,
  oxcgen_version: lock.packages["node_modules/oxcgen"].version,
  oxlint_version: lock.packages["node_modules/oxlint"].version,
  tsrs_version: lock.packages["node_modules/tsrs"].version,
  blume_version: lock.packages["node_modules/blume"].version,
  ajv_version: lock.packages["node_modules/ajv"].version,
  rmcp_version: rmcp.version,
  schemars_version: lockedCrate("schemars", dependencies).version,
  typify_version: lockedCrate("typify").version,
  deno_package_json_version: lockedCrate("deno_package_json").version,
  nodejs_package_json_version: lockedCrate("nodejs_package_json").version,
  criterion_version: lockedCrate("criterion").version,
};
const { repository } = variables;

export default defineConfig({
  title: "ast-codemap",
  description:
    "Local Rust + SQLite context engine that indexes AST imports, symbols, tests, manifests, CODEOWNERS, and git history to cut agent waste and context rot.",
  logo: {
    image: "/logo.svg",
    text: "ast-codemap",
    href: "/",
  },
  github: { owner: "jmclaughlin724", repo: "ast-codemap", branch: "master" },
  lastModified: "git",
  variables,
  theme: {
    mode: "dark",
    toggle: true,
    radius: "md",
    accent: { light: "#B44708", dark: "#F26A1B" },
    background: { light: "#F2F1EC", dark: "#0E0E0D" },
    fonts: {
      display: { name: "Hanken Grotesk", weights: ["400..700"] },
      body: { name: "Hanken Grotesk", weights: ["400..700"] },
      mono: "ibm-plex-mono",
    },
  },
  navigation: {
    sidebar: [
      "/",
      {
        label: "Getting Started",
        items: ["/quickstart", "/how-it-works", "/integrations"],
      },
      {
        label: "Guides",
        items: ["/usage-guide"],
      },
      {
        label: "Reference",
        items: [
          "/configuration",
          "/mcp-tools",
          "/hooks",
          "/lsp",
          "/cli",
          "/upstream-compatibility",
        ],
      },
      {
        label: "Performance",
        items: ["/benchmarks"],
      },
    ],
    actions: [
      { href: "/benchmarks", label: "Benchmarks" },
      { href: "/changelog", label: "Changelog" },
    ],
    cta: { href: "/quickstart", label: "Install in your agent" },
  },
  markdown: {
    imageZoom: true,
    code: {
      icons: true,
      theme: {
        light: "github-light-default",
        dark: "github-dark-default",
      },
    },
  },
  search: {
    popular: [
      { href: "/quickstart", icon: "rocket", label: "Quickstart" },
      { href: "/integrations", icon: "plug", label: "Integrations" },
      { href: "/usage-guide", icon: "book-open", label: "Usage guide" },
      { href: "/configuration", icon: "settings", label: "Configuration" },
      { href: "/mcp-tools", icon: "wrench", label: "MCP tools" },
      { href: "/benchmarks", icon: "gauge", label: "Benchmarks" },
    ],
  },
  footer: {
    copyright: "© 2026 ast-codemap",
  },
  changelog: {
    title: "Changelog",
    description:
      "Release notes for ast-codemap, the repository map for Claude Code, Codex, Antigravity, and Hermes: what each version adds, changes, and fixes.",
  },
  content: { exclude: ["adr/**"] },
  export: true,
  narration: true,
  feedback: false,
  agents: {
    llmsTxt: {
      details:
        "Use ast-codemap when an agent needs a repository's structure before editing it: which files matter most, what imports a file, what a change affects, its tests and owners, files that change together (including non-code files), import cycles, boundary violations, and project commands. It indexes TypeScript, JavaScript, Rust, Python, and Go natively (plus every non-ignored work-tree file, SQL included, for CODEOWNERS, ownership, and git co-change history), ships native plugin, MCP, and skill bundles for Claude Code, OpenAI Codex, Google Antigravity, and Nous Hermes Agent plus Claude Code, Codex, Antigravity, and Hermes lifecycle hooks, a `codemap lsp` server for structural diagnostics, and the `codemap` CLI, and activates in git work trees with a `.codemap.toml` (`codemap init`) or a gitignored `.codemap/config.toml` (`codemap init --local`). Definitions, references, and type errors come from the host's language server instead.",
    },
    skills: "./skills",
    mcp: { enabled: server },
  },
  seo: {
    og: {
      image: "/og/social-card.png",
    },
    software: {
      license: "MIT",
      operatingSystem: "macOS, Linux",
      price: 0,
      sameAs: [repository],
    },
  },
  ai: {
    assistant: server
      ? {
          enabled: true,
          provider: anthropic({ model: "claude-sonnet-5-5" }),
          suggestions: [
            { label: "How do I set up ast-codemap in a repository?", icon: "rocket" },
            { label: "How do I enforce architectural boundaries?", icon: "settings" },
            { label: "Which MCP tool shows what a branch affects?", icon: "wrench" },
            { label: "How fast is ast-codemap on a large monorepo?", icon: "gauge" },
          ],
          instructions:
            "You are the ast-codemap docs assistant. ast-codemap is a Rust tool (`codemap` CLI); answer from these docs, and say when the docs do not cover something.",
        }
      : { enabled: false },
  },
  deployment: server ? node({ site, base }) : { site, base },
});
