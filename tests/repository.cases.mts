import { deepStrictEqual, ok, strictEqual } from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { ajv2020, ajvDraft07, validateAgentPlugin } from "../schema-validation.mts";
import claudePlugins from "../.claude-plugin/marketplace.json" with { type: "json" };
import codexPlugins from "../.agents/plugins/marketplace.json" with { type: "json" };
import antigravityMcp from "../antigravity/ast-codemap/mcp_config.json" with { type: "json" };
import codexMcp from "../codex/ast-codemap/mcp.json" with { type: "json" };
import claudeMarketplace from "../schemas/claude-code/marketplace.schema.json" with { type: "json" };
import claudePlugin from "../schemas/claude-code/plugin.schema.json" with { type: "json" };
import mcp from "../schemas/manifests/agent-plugins-mcp.schema.json" with { type: "json" };
import antigravityPlugin from "../schemas/manifests/antigravity-plugin.schema.json" with { type: "json" };
import glama from "../schemas/manifests/glama-server.schema.json" with { type: "json" };

function json(path: string): unknown {
  return JSON.parse(readFileSync(path, "utf8"));
}

void test("the pinned Claude SDK strictly validates the plugin and marketplace", (t) => {
  const home = mkdtempSync(join(tmpdir(), "codemap-validation-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const env = {
    PATH: process.env["PATH"],
    HOME: home,
    CLAUDE_CONFIG_DIR: join(home, "claude"),
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
  };
  const platform = `@anthropic-ai/claude-agent-sdk-${process.platform}-${process.arch}`;
  const executable = fileURLToPath(
    new URL("./claude", import.meta.resolve(`${platform}/package.json`)),
  );
  const options = { env, timeout: 60000 };
  execFileSync(
    executable,
    ["plugin", "validate", "--strict", "--profile", "directory", "claude/ast-codemap"],
    options,
  );
  execFileSync(
    executable,
    ["plugin", "validate", "--strict", ".claude-plugin/marketplace.json"],
    options,
  );
});

void test("host and registry manifests satisfy their published schemas", () => {
  const validators = new Map([
    ["plugin.json", validateAgentPlugin],
    ["codex/ast-codemap/plugin.json", validateAgentPlugin],
    ["glama.json", ajvDraft07.compile(glama)],
    ["antigravity/ast-codemap/plugin.json", ajv2020.compile(antigravityPlugin)],
    ["claude/ast-codemap/.claude-plugin/plugin.json", ajvDraft07.compile(claudePlugin)],
    [".claude-plugin/marketplace.json", ajvDraft07.compile(claudeMarketplace)],
    ["mcp.json", ajv2020.compile(mcp)],
  ]);
  for (const [path, validate] of validators)
    ok(validate(json(path)), `${path}: ${JSON.stringify(validate.errors)}`);
});

void test("both marketplaces pin the commit of the release that Homebrew installs", () => {
  const formula = readFileSync("Formula/ast-codemap.rb", "utf8");
  const [, arm = "", intel = ""] = formula.split("/releases/download/");
  const [ref = ""] = arm.split("/", 1);
  strictEqual(intel.split("/", 1)[0], ref);
  const sha = execFileSync("git", ["rev-parse", "--verify", `refs/tags/${ref}^{commit}`], {
    encoding: "utf8",
  }).trim();
  const url = "https://github.com/jmclaughlin724/ast-codemap.git";
  deepStrictEqual(
    claudePlugins.plugins.map((plugin) => plugin.source),
    [{ source: "git-subdir", url, path: "claude/ast-codemap", ref, sha }],
  );
  deepStrictEqual(
    codexPlugins.plugins.map((plugin) => plugin.source),
    [{ source: "git-subdir", url, path: "./codex/ast-codemap", ref, sha }],
  );
});

void test("packaged MCP servers agree", () => {
  const { type, ...server } = codexMcp.mcpServers["ast-codemap"];
  deepStrictEqual(type, "stdio");
  deepStrictEqual(antigravityMcp.mcpServers, { "ast-codemap": server });
});

void test("self-contained plugins ship the same launcher, skill and icons", () => {
  const canonical = readFileSync("skills/ast-codemap/SKILL.md");
  const launcher = readFileSync("claude/ast-codemap/scripts/codemap");
  for (const host of ["claude", "codex", "antigravity", "hermes"]) {
    const folder = join(host, "ast-codemap");
    const path = join(folder, "scripts/codemap");
    deepStrictEqual(readFileSync(path), launcher, path);
    deepStrictEqual(readFileSync(join(folder, "skills/ast-codemap/SKILL.md")), canonical, folder);
  }
  for (const [src, copy] of new Map([
    ["claude/ast-codemap/.claude-plugin/icon.png", "assets/icon.png"],
    ["codex/ast-codemap/assets/icon.png", "assets/icon.png"],
    ["antigravity/ast-codemap/assets/logo.svg", "assets/logo.svg"],
  ]))
    deepStrictEqual(readFileSync(src), readFileSync(copy), src);
});
