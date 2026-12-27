import { deepStrictEqual, ok, strictEqual, throws } from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { globSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { test } from "node:test";
import { parseArgs } from "node:util";
import { parseDocument } from "yaml";
import rootPackage from "../package.json" with { type: "json" };
import schemaPackage from "../schemas/package.json" with { type: "json" };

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

const npmCalls = JSON.stringify({
  id: "npm-commands",
  language: "Bash",
  severity: "info",
  rule: {
    any: [
      { kind: "ERROR" },
      {
        kind: "command",
        has: { field: "name", regex: "^npm$" },
        any: [{ pattern: "npm $$$ARGS" }, { pattern: "$UNRESOLVED" }],
      },
      { kind: "command", has: { field: "name", regex: "^(cd|pushd|popd)$" }, pattern: "$CHANGE" },
    ],
  },
});

function argument(node: unknown): string {
  ok(node && typeof node === "object" && "text" in node && typeof node.text === "string");
  const { text } = node;
  const quote = text.at(0);
  return (quote === "'" || quote === '"') && text.endsWith(quote) ? text.slice(1, -1) : text;
}

function checkCommands(source: string, input: string, directory: string) {
  try {
    execFileSync("/bin/bash", ["--noprofile", "--norc", "-n"], { input, env: {}, stdio: "pipe" });
  } catch (cause) {
    throw new Error(`Invalid shell unit: ${source}`, { cause });
  }
  const matches: unknown = JSON.parse(
    execFileSync(
      "node_modules/.bin/ast-grep",
      ["scan", "--stdin", "--inline-rules", npmCalls, "--json=compact"],
      { input, encoding: "utf8" },
    ),
  );
  ok(Array.isArray(matches), source);
  let changedDirectory = false;
  for (const match of matches) {
    const item: unknown = match;
    ok(
      item && typeof item === "object" && "metaVariables" in item,
      `${source}: unresolved shell syntax`,
    );
    const meta = item.metaVariables;
    ok(meta && typeof meta === "object" && "single" in meta && "multi" in meta, source);
    if (meta.single && typeof meta.single === "object" && "CHANGE" in meta.single) {
      changedDirectory = true;
      continue;
    }
    const context = `${source}: ${argument(item)}`;
    ok(
      meta.multi &&
        typeof meta.multi === "object" &&
        "ARGS" in meta.multi &&
        Array.isArray(meta.multi.ARGS),
      `Unresolved command in ${context}`,
    );
    const args = meta.multi.ARGS.map(argument);
    const { positionals, values } = parseArgs({
      args,
      allowPositionals: true,
      options: {
        prefix: { type: "string" },
        silent: { type: "boolean", short: "s" },
        loglevel: { type: "string" },
        "no-save": { type: "boolean" },
      },
    });
    const [verb, name] = positionals;
    if (verb === "ci" || verb === "install") continue;
    ok(verb === "run" || verb === "run-script", `Unsupported npm command in ${context}`);
    ok(
      !changedDirectory && !directory.includes("$") && !values.prefix?.includes("$"),
      `Unresolved package directory in ${context}`,
    );
    const location = relative(process.cwd(), resolve(directory, values.prefix ?? "."));
    const owner =
      location === "schemas" ? schemaPackage : location === "" ? rootPackage : undefined;
    ok(owner, `Unknown package directory in ${context}`);
    ok(name && Object.hasOwn(owner.scripts, name), `Undeclared npm script in ${context}`);
  }
}

function workflowMap(value: unknown, path: string): Map<unknown, unknown> {
  ok(value instanceof Map, path);
  return value;
}

function runDefaults(owner: Map<unknown, unknown>, path: string) {
  if (!owner.has("defaults")) return undefined;
  const defaults = workflowMap(owner.get("defaults"), path);
  return workflowMap(defaults.get("run"), path);
}

function checkWorkflow(path: string, source: string) {
  const doc = parseDocument(source);
  deepStrictEqual(doc.errors, [], path);
  const workflow = workflowMap(doc.toJS({ mapAsMap: true }), path);
  const defaults = runDefaults(workflow, path);
  for (const [id, entry] of workflowMap(workflow.get("jobs"), path)) {
    const job = workflowMap(entry, path);
    if (job.has("uses")) continue;
    const overrides = runDefaults(job, path);
    const steps = job.get("steps");
    ok(Array.isArray(steps), path);
    for (const [index, item] of steps.entries()) {
      const label = `${path}: ${String(id)} step ${index + 1}`;
      const step = workflowMap(item, label);
      if (!step.has("run")) continue;
      const body = step.get("run");
      const dir =
        step.get("working-directory") ??
        overrides?.get("working-directory") ??
        defaults?.get("working-directory") ??
        ".";
      const command =
        step.get("shell") ?? overrides?.get("shell") ?? defaults?.get("shell") ?? "bash";
      ok(command === "bash" || command === "sh", `Unsupported shell in ${label}`);
      ok(typeof body === "string" && typeof dir === "string" && dir.length > 0, label);
      checkCommands(label, body, dir);
    }
  }
}

void test("workflows, Git hooks and package scripts only run declared npm commands", () => {
  const workflows = globSync(".github/workflows/*.{yml,yaml}");
  ok(workflows.length > 0);
  for (const path of workflows) checkWorkflow(path, readFileSync(path, "utf8"));
  for (const path of [".githooks/pre-commit", ".githooks/pre-push"])
    checkCommands(path, readFileSync(path, "utf8"), ".");
  for (const [dir, pkg] of Object.entries({ ".": rootPackage, schemas: schemaPackage })) {
    for (const [name, body] of Object.entries(pkg.scripts))
      checkCommands(`${dir}/package.json: ${name}`, body, dir);
  }
});

void test("npm run-script honors step, job, workflow and explicit package scopes", () => {
  const fixture = `defaults: &defaults {run: {working-directory: schemas}}
jobs:
  one:
    steps:
      - run: npm run generate
      - run: npm --prefix .. run-script --silent lint
  two:
    defaults: {run: {working-directory: .}}
    steps:
      - run: npm run lint -- --prefix schemas
      - run: npm --prefix=./schemas run-script generate
      - run: npm run-script generate
        working-directory: ./schemas
  three:
    defaults: *defaults
    steps:
      - run: npm run --prefix=.. lint
      - run: npm run-script 'generate'`;
  checkWorkflow("fixture", fixture);
  throws(() => checkWorkflow("fixture", fixture.replace("npm run generate", "npm run lint")), {
    code: "ERR_ASSERTION",
  });
  throws(
    () =>
      checkWorkflow(
        "fixture",
        fixture.replace("working-directory: ./schemas", "working-directory: $unknown"),
      ),
    { code: "ERR_ASSERTION" },
  );
  checkCommands("fixture", 'echo "npm run missing"', ".");
  for (const invalid of [
    "npm run generate",
    "npm run --silent check:repository",
    "npm --prefix schemas run lint",
    'npm run "$unknown"',
    'npm --prefix "$unknown" run lint',
    "cd schemas && npm run lint",
  ]) {
    throws(() => checkCommands("fixture", invalid, "."), { code: "ERR_ASSERTION" });
  }
  throws(
    () =>
      checkWorkflow("fixture", 'jobs: {sample: {steps: [{run: "if true; then"}, {run: "fi"}]}}'),
    { message: "Invalid shell unit: fixture: sample step 1" },
  );
  throws(() => checkWorkflow("fixture", "jobs: ["), { code: "ERR_ASSERTION" });
});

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
