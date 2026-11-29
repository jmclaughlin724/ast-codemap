import { readFileSync } from "node:fs";
import { defineConfig } from "blume";
import { anthropic } from "blume/ai";
import { node } from "blume/deploy";
import { parse } from "smol-toml";

// GitHub Pages serves files only, so the published site is a static build. `DOCS_SERVER=1`
// builds the Node server instead, which adds the in-page assistant and the docs MCP server
// (both need server output: useblume.dev/docs/configuration/assistant#server-output-required).
const server = process.env.DOCS_SERVER === "1";
const site = "https://jmclaughlin724.github.io";
const base = "/code-map";
const repository = "https://github.com/jmclaughlin724/code-map";

// The version comes from Cargo.toml, the crate's own record of it.
const pkg = parse(readFileSync("Cargo.toml", "utf8")).package;
if (typeof pkg !== "object" || pkg === null || !("version" in pkg) || typeof pkg.version !== "string") {
  throw new Error("Cargo.toml has no [package] version");
}
const version = pkg.version;

export default defineConfig({
  title: "codemap",
  description:
    "A repository map for Claude Code: an MCP server, hooks, and a CLI that index a git work tree's imports, definitions, owners, and history.",
  github: { owner: "jmclaughlin724", repo: "code-map", branch: "master" },
  lastModified: "git",
  variables: { version, repository },
  theme: { accent: "teal", mode: "system" },
  search: {
    popular: [
      { href: "/quickstart", icon: "rocket", label: "Quickstart" },
      { href: "/configuration", icon: "settings", label: "Configuration" },
      { href: "/mcp-tools", icon: "wrench", label: "MCP tools" },
      { href: "/hooks", icon: "zap", label: "Hooks" },
    ],
  },
  changelog: {
    title: "Changelog",
    description:
      "Release notes for codemap, the repository map for Claude Code: what each version adds, changes, and fixes, newest first.",
  },
  export: true,
  narration: true,
  // No analytics adapter is configured, so a page rating would be recorded nowhere.
  feedback: false,
  agents: {
    llmsTxt: {
      details:
        "Use codemap when an agent needs a repository's structure before editing it: which files matter most, what imports a file, what a change affects, its tests and owners, files that change together, import cycles, and project commands. It runs as a Claude Code plugin (MCP tools plus hooks) or as the `codemap` CLI, and needs a `.codemap.toml` at the work-tree root (`codemap init` writes one). Definitions, references, and type errors come from the LSP tool instead.",
    },
    // The plugin's own skill, published as the site's skill (same name as the site title).
    skills: "./skills",
    mcp: { enabled: server },
  },
  seo: {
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
            { label: "How do I install codemap?", icon: "rocket" },
            { label: "What does .codemap.toml configure?", icon: "settings" },
            { label: "Which MCP tool shows what a change affects?", icon: "wrench" },
            { label: "What do the hooks add to a session?", icon: "zap" },
          ],
          instructions:
            "You are the codemap docs assistant. codemap is a Rust tool; answer from these docs, and say when the docs do not cover something.",
        }
      : { enabled: false },
  },
  deployment: server ? node({ site, base }) : { site, base },
});
