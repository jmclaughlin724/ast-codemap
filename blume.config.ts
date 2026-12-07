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
    "Give AI coding agents instant AST import graphs, blast radius, covering tests, CODEOWNERS, and git co-changes across Claude, Codex, Antigravity, and Hermes.",
  logo: {
    image: "/logo.svg",
    text: "codemap",
    href: "/",
  },
  github: { owner: "jmclaughlin724", repo: "code-map", branch: "master" },
  lastModified: "git",
  variables: { version, repository },
  theme: {
    mode: "dark",
    toggle: true,
    radius: "md",
    // Runlit's --brand-ink (#B44708, 4.83:1 on #F2F1EC) in light mode and --primary (#F26A1B, 6.30:1 on #0E0E0D) in dark mode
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
        items: ["/quickstart", "/integrations"],
      },
      {
        label: "Guides",
        items: ["/usage-guide"],
      },
      {
        label: "Reference",
        items: ["/configuration", "/mcp-tools", "/hooks", "/cli"],
      },
      {
        label: "Architecture",
        items: ["/how-it-works", "/benchmarks"],
      },
    ],
    actions: [
      { href: "/benchmarks", label: "Benchmarks" },
      { href: "/changelog", label: "Changelog" },
    ],
    cta: { href: "/quickstart", label: "Quickstart" },
  },
  markdown: {
    imageZoom: true,
    code: {
      icons: true,
      // Inline {:lang} code and print fallbacks use github-light-default, while
      // fenced dark-terminal <pre> blocks read --shiki-dark (github-dark-default)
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
    copyright: "© 2026 codemap · MIT License",
    links: [
      { label: "Quickstart", href: "/quickstart" },
      { label: "MCP tools", href: "/mcp-tools" },
      { label: "Benchmarks", href: "/benchmarks" },
      { label: "Changelog", href: "/changelog" },
    ],
  },
  changelog: {
    title: "Changelog",
    description:
      "Release notes for codemap, the repository map for Claude Code, Codex, Antigravity, and Hermes: what each version adds, changes, and fixes.",
  },
  export: true,
  narration: true,
  // No analytics adapter is configured, so a page rating would be recorded nowhere.
  feedback: false,
  agents: {
    llmsTxt: {
      details:
        "Use codemap when an agent needs a repository's structure before editing it: which files matter most, what imports a file, what a change affects, its tests and owners, files that change together (including non-code files), import cycles, boundary violations, and project commands. It indexes TypeScript, JavaScript, Rust, Python, and Go natively, ships native plugin, MCP, skill, and hook bundles for Claude Code, OpenAI Codex, Google Antigravity, and Nous Hermes Agent plus the `codemap` CLI, and activates in git work trees with a `.codemap.toml` (`codemap init`) or a gitignored `.codemap/config.toml` (`codemap init --local`). Definitions, references, and type errors come from the host's LSP tool instead.",
    },
    // The plugin's own skill, published as the site's skill (same name as the site title).
    skills: "./skills",
    mcp: { enabled: server },
  },
  seo: {
    og: {
      enabled: true,
      logo: "/logo.svg",
      palette: {
        accent: "#F26A1B",
        background: "#141414",
        foreground: "#F2F1EC",
        muted: "#A09F97",
        border: "#2C2C29",
      },
    },
    software: {
      license: "MIT",
      operatingSystem: "macOS, Linux, Windows",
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
            { label: "How do I set up codemap in a repository?", icon: "rocket" },
            { label: "How do I enforce architectural boundaries?", icon: "settings" },
            { label: "Which MCP tool shows what a branch affects?", icon: "wrench" },
            { label: "How fast is codemap on a large monorepo?", icon: "gauge" },
          ],
          instructions:
            "You are the codemap docs assistant. codemap is a Rust tool; answer from these docs, and say when the docs do not cover something.",
        }
      : { enabled: false },
  },
  deployment: server ? node({ site, base }) : { site, base },
});
