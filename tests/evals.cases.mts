import { deepStrictEqual, equal, ok, throws } from "node:assert/strict";
import { readdirSync, readFileSync, realpathSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve, sep } from "node:path";
import { test } from "node:test";
import { parse } from "yaml";
import type { ClaudePluginHooksManifest } from "../docs/_generated/types/claude-plugin-hooks.schema.ts";
import { ajvDraft07 } from "../schema-validation.mts";
import hookSchema from "../schemas/manifests/claude-plugin-hooks.schema.json" with { type: "json" };
import caseSchema from "../schemas/reports/claude-eval-case.schema.json" with { type: "json" };
import resultSchema from "../schemas/reports/claude-eval-results.schema.json" with { type: "json" };

const root = resolve(import.meta.dirname, "..");
const plugin = join(root, "claude/ast-codemap");
const prefix = "mcp__plugin_ast-codemap_ast-codemap__";
const negative = "no-structure-question";
const validateHooks = ajvDraft07.compile<ClaudePluginHooksManifest>(hookSchema);
const validateCase = ajvDraft07.compile(caseSchema);
const validateReport = ajvDraft07.compile(resultSchema);

function interactiveTools() {
  const suffix = ".input.schema.json";
  const tools = new Set(
    readdirSync(join(root, "docs/_generated/tools"))
      .filter((name) => name.endsWith(suffix))
      .map((name) => name.slice(0, -suffix.length)),
  );
  equal(tools.size, 9, "MCP catalog changed: reconcile evaluation coverage");
  const manifest: unknown = JSON.parse(readFileSync(join(plugin, "hooks/hooks.json"), "utf8"));
  ok(validateHooks(manifest), ajvDraft07.errorsText(validateHooks.errors));
  const transport = new Set<string>();
  for (const group of Object.values(manifest.hooks).flat()) {
    for (const hook of group.hooks) {
      if (hook.type !== "mcp_tool") continue;
      equal(hook.server, "plugin:ast-codemap:ast-codemap");
      ok(tools.has(hook.tool), "Unknown hook transport");
      transport.add(hook.tool);
    }
  }
  deepStrictEqual(transport, new Set(["hook_evaluate"]));
  return tools.difference(transport);
}

function nonempty(items: unknown, at: string): readonly unknown[] {
  ok(Array.isArray(items) && items.length > 0, `${at}: expected nonempty list`);
  return items;
}

function named(items: unknown, at: string) {
  const entries = new Map<string, object>();
  for (const item of nonempty(items, at)) {
    ok(
      item &&
        typeof item === "object" &&
        "name" in item &&
        typeof item.name === "string" &&
        item.name.trim(),
      `${at}: missing name`,
    );
    ok(!entries.has(item.name), `${at}: duplicate name`);
    entries.set(item.name, item);
  }
  return entries;
}

function caseCoverage(cases: ReadonlyMap<string, unknown>, tools: ReadonlySet<string>) {
  const required = new Map<string, Set<string>>();
  const positive = new Set<string>();
  const forbidden = new Set<string>();
  for (const [name, spec] of cases) {
    ok(validateCase(spec), `${name}: ${ajvDraft07.errorsText(validateCase.errors)}`);
    ok(
      spec && typeof spec === "object" && "name" in spec && spec.name === name && "graders" in spec,
      `${name}: inconsistent case name`,
    );
    if ("context" in spec) {
      const context = spec.context;
      ok(context && typeof context === "object");
      for (const file of [
        "scaffold_script" in context && context.scaffold_script,
        "history_file" in context && context.history_file,
      ]) {
        if (file === false) continue;
        ok(typeof file === "string" && file.length > 0);
        const path = realpathSync(resolve(plugin, "evals", name, file));
        ok(
          path.startsWith(`${realpathSync(plugin)}${sep}`) && statSync(path).isFile(),
          `${name}: invalid fixture`,
        );
      }
    }
    const graders = new Set<string>();
    for (const [id, grader] of named(spec.graders, name)) {
      const withPlugin = !("arm" in grader && grader.arm === "without-only");
      if (withPlugin) graders.add(id);
      if (!("type" in grader) || grader.type !== "tool_used") continue;
      ok(
        "tool" in grader && typeof grader.tool === "string" && grader.tool.length > 0,
        `${name}: missing tool`,
      );
      if (!grader.tool.startsWith(prefix)) continue;
      const tool = grader.tool.slice(prefix.length);
      ok(tools.has(tool), `${name}: unknown or noninteractive tool`);
      if (!withPlugin) continue;
      const min = "min" in grader ? grader.min : 1;
      ok(typeof min === "number" && Number.isInteger(min) && min >= 0);
      if ("max" in grader)
        ok(typeof grader.max === "number" && Number.isInteger(grader.max) && grader.max >= min);
      if (name === negative && min === 0 && "max" in grader && grader.max === 0)
        forbidden.add(tool);
      if (name !== negative && min >= 1) positive.add(tool);
    }
    ok(graders.size > 0, `${name}: no with-plugin graders`);
    required.set(name, graders);
  }
  ok(required.has(negative), "Missing negative control");
  deepStrictEqual(forbidden, tools, "Incomplete tool exclusions in negative control");
  deepStrictEqual(positive, tools, "Missing positive tool coverage");
  return required;
}

function verifyResults(report: unknown, expected: ReadonlyMap<string, Set<string>>) {
  ok(validateReport(report), ajvDraft07.errorsText(validateReport.errors));
  const normalized = JSON.stringify(report).replaceAll("\\\\", "/");
  for (const path of [root, homedir(), "/Users/", "/home/"]) {
    ok(!normalized.includes(path), "Unsanitized personal path in evaluation evidence");
  }
  ok(
    report &&
      typeof report === "object" &&
      "partial" in report &&
      report.partial === false &&
      "cases" in report,
    "Partial evaluation",
  );
  const cases = named(report.cases, "results");
  deepStrictEqual(
    new Set(cases.keys()),
    new Set(expected.keys()),
    "Result membership differs from suite",
  );
  for (const [name, entry] of cases) {
    ok("arms" in entry && entry.arms && typeof entry.arms === "object" && "with" in entry.arms);
    const runs = nonempty(entry.arms.with, name);
    ok(
      "runsPerCase" in entry && entry.runsPerCase === runs.length,
      `${name}: incomplete run count`,
    );
    for (const run of runs) {
      ok(
        run && typeof run === "object" && "error" in run && run.error === null,
        `${name}: run error`,
      );
      ok(
        !("skippedPaidGraders" in run) || run.skippedPaidGraders === false,
        `${name}: skipped graders`,
      );
      ok("passed" in run && run.passed === true && "graders" in run, `${name}: failed run`);
      const graders = named(run.graders, name);
      deepStrictEqual(
        new Set(graders.keys()),
        expected.get(name),
        `${name}: grader membership differs`,
      );
      for (const [id, grader] of graders)
        ok("passed" in grader && grader.passed === true, `${name}: failed grader ${id}`);
    }
  }
  ok("aggregates" in report && report.aggregates && typeof report.aggregates === "object");
  const totals = report.aggregates;
  ok(
    "casesTotal" in totals &&
      totals.casesTotal === cases.size &&
      "casesPassed" in totals &&
      totals.casesPassed === cases.size &&
      "overallPassRate" in totals &&
      totals.overallPassRate === 1,
    "Contradictory evaluation totals",
  );
}

void test("recorded plugin evaluations cover the interactive catalog and pass every declared grader", () => {
  const dir = join(plugin, "evals");
  const cases = new Map<string, unknown>();
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === "shared" || entry.name === "results") continue;
    ok(!entry.isSymbolicLink(), "Unexpected linked case");
    if (!entry.isDirectory()) continue;
    cases.set(entry.name, parse(readFileSync(join(dir, entry.name, "case.yaml"), "utf8")));
  }
  ok(cases.size >= 8 && cases.has("check-edits") && cases.has("rename-callers"));
  const expected = caseCoverage(cases, interactiveTools());
  const report: unknown = JSON.parse(
    readFileSync(join(root, "evals/claude-plugin/results/latest.json"), "utf8"),
  );
  verifyResults(report, expected);
});

void test("coverage rejects missing negatives, weak exclusions and unknown or absent positives", () => {
  const tools = new Set(["repo_map"]);
  const grader = { name: "map", type: "tool_used", tool: `${prefix}repo_map` };
  const spec = {
    name: "positive",
    description: "fixture",
    schema_version: "1",
    execution: { prompt: "fixture" },
    graders: [grader],
  };
  const control = { ...spec, name: negative, graders: [{ ...grader, min: 0, max: 0 }] };
  const cases = new Map<string, unknown>([
    [spec.name, spec],
    [negative, control],
  ]);
  caseCoverage(cases, tools);
  for (const invalid of [
    { ...spec, name: "wrong" },
    { ...spec, graders: [] },
    { ...spec, graders: [grader, grader] },
    { ...spec, graders: [{ ...grader, tool: `${prefix}unknown` }] },
    { ...spec, graders: [{ ...grader, min: 0 }] },
    { ...spec, graders: [{ ...grader, arm: "without-only" }] },
    { ...spec, context: { scaffold_script: "missing.sh" } },
  ]) {
    throws(() => caseCoverage(new Map(cases).set(spec.name, invalid), tools));
  }
  throws(() =>
    caseCoverage(
      new Map(cases).set(negative, { ...control, graders: [{ ...grader, min: 0, max: 1 }] }),
      tools,
    ),
  );
  cases.delete(negative);
  throws(() => caseCoverage(cases, tools));
});

void test("partial, unsanitized, missing or failed evidence cannot pass on aggregate scores", () => {
  const expected = new Map([["fixture", new Set(["indicator"])]]);
  const grader = {
    name: "indicator",
    passed: true,
    scored: false,
    weight: 1,
    withOnly: true,
    explanation: "synthetic",
  };
  const run = {
    error: null,
    score: 1,
    passed: true,
    turns: 1,
    costUsd: 0,
    judgeCostUsd: 0,
    durationSeconds: 1,
    startedAt: "fixture",
    graders: [grader],
  };
  const entry = {
    name: "fixture",
    dir: "evals/fixture",
    source: "case_yaml",
    promptMarkdown: "fixture",
    runsPerCase: 1,
    maxTurns: 1,
    timeoutSeconds: 2,
    arms: { with: [run] },
    aggregates: { score: 1, passRate: 1 },
  };
  const report = {
    schemaVersion: 1,
    claudeVersion: "fixture",
    startedAt: "fixture",
    durationSeconds: 1,
    costUsd: 0,
    partial: false,
    suite: { root: "plugin", ablation: "with", threshold: 1, concurrency: 1 },
    cases: [entry],
    aggregates: { casesTotal: 1, casesPassed: 1, overallScore: 1, overallPassRate: 1 },
  };
  verifyResults(report, expected);
  for (const change of [
    { partial: true },
    { partial: "false" },
    { cases: [] },
    { cases: [entry, entry] },
    { cases: [{ ...entry, name: "unexpected" }] },
    { cases: [{ ...entry, arms: { with: [] } }] },
    { aggregates: { ...report.aggregates, casesPassed: 0 } },
  ])
    throws(() => verifyResults({ ...report, ...change }, expected));
  for (const change of [
    { passed: false },
    { error: "synthetic" },
    { skippedPaidGraders: true },
    { graders: [] },
    { graders: [grader, grader] },
    { graders: [{ ...grader, passed: false }] },
    { graders: [{ ...grader, name: "different" }] },
    { tracePath: "/Users/fixture/private" },
    { tracePath: "C:\\Users\\fixture\\private" },
  ]) {
    throws(() =>
      verifyResults(
        { ...report, cases: [{ ...entry, arms: { with: [{ ...run, ...change }] } }] },
        expected,
      ),
    );
  }
});
