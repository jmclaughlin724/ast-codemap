import { execFileSync } from "node:child_process";
import { globSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { strictEqual } from "node:assert/strict";
import YAML from "yaml";
import { REPO_ROOT } from "./generated-inputs.mts";
import {
  validateAgyPluginList,
  validateAgyStreamEvent,
  validateAntigravityEditFileArgs,
  validateAntigravityPostInvocationInput,
  validateAntigravityPostInvocationOutput,
  validateAntigravityPostToolUseInput,
  validateBashToolResponse,
  validateCargoMetadata,
  validateClaudeEvalCase,
  validateClaudeEvalResults,
  validateCodemapConfig,
  validateGlamaServer,
  validateGoListPackage,
  validateHermesUsage,
  validateHyperfineExport,
  validateRuffGraph,
} from "./validators.mts";

function objectEntries(value: unknown): Map<string, unknown> | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return undefined;
  }
  return new Map(Object.entries(value));
}

function collectDegenerateObjects(node: unknown, path: string, issues: string[]): void {
  if (Array.isArray(node)) {
    for (let i = 0; i < node.length; i += 1) {
      collectDegenerateObjects(node[i], `${path}[${String(i)}]`, issues);
    }
    return;
  }
  const fields = objectEntries(node);
  if (fields === undefined) {
    return;
  }
  const hasCombinator =
    fields.has("$ref") ||
    fields.has("anyOf") ||
    fields.has("oneOf") ||
    fields.has("allOf") ||
    fields.has("const");
  const properties = objectEntries(fields.get("properties"));
  if (
    fields.get("type") === "object" &&
    !hasCombinator &&
    properties !== undefined &&
    properties.size === 0 &&
    !fields.has("additionalProperties") &&
    !fields.has("patternProperties")
  ) {
    issues.push(`${path}: degenerate empty-object schema without additionalProperties`);
  }
  for (const [key, child] of fields) {
    if (key === "examples" || key === "default") {
      continue;
    }
    collectDegenerateObjects(child, `${path}.${key}`, issues);
  }
}

await test("no tracked JSON Schema contains a degenerate empty-object schema", () => {
  const files = [
    ...globSync("schemas/**/*.schema.json", { cwd: REPO_ROOT }),
    ...globSync("docs/_generated/**/*.schema.json", { cwd: REPO_ROOT }),
  ].toSorted();
  strictEqual(files.length > 0, true);
  const issues: string[] = [];
  for (const rel of files) {
    const parsed: unknown = JSON.parse(readFileSync(join(REPO_ROOT, rel), "utf8"));
    collectDegenerateObjects(parsed, rel, issues);
  }
  strictEqual(issues.join("\n"), "");
});

await test("Antigravity edit_file schema accepts both single-edit and multi-edit payloads", () => {
  strictEqual(
    validateAntigravityEditFileArgs({ Path: "src/a.ts", Target: "x", Replacement: "y" }),
    true,
  );
  strictEqual(
    validateAntigravityEditFileArgs({
      Path: "src/a.ts",
      Edits: [
        { Target: "a", Replacement: "b" },
        { Target: "c", Replacement: "d" },
      ],
    }),
    true,
  );
  strictEqual(validateAntigravityEditFileArgs({ Target: "x", Replacement: "y" }), false);
  strictEqual(
    validateAntigravityPostToolUseInput({
      hookEventName: "PostToolUse",
      cwd: "/repo",
      stepIdx: 3,
      toolCall: {
        id: "call_1",
        name: "edit_file",
        args: { Path: "src/a.ts", Edits: [{ Target: "a", Replacement: "b" }] },
      },
    }),
    true,
  );
  strictEqual(
    validateAntigravityPostInvocationInput({
      hookEventName: "PostInvocation",
      cwd: "/repo",
      invocationNum: 1,
      initialNumSteps: 2,
      conversationId: "conv-1",
    }),
    true,
  );
  strictEqual(
    validateAntigravityPostInvocationOutput({
      injectSteps: [{ systemMessage: { systemMessage: "codemap diagnostic" } }],
    }),
    true,
  );
});

await test("live cargo metadata output validates against CargoMetadata schema", () => {
  const raw = execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
    cwd: REPO_ROOT,
    encoding: "utf8",
  });
  const parsed: unknown = JSON.parse(raw);
  strictEqual(validateCargoMetadata(parsed), true);
});

await test("recorded third-party tool payloads validate against generated report schemas", () => {
  strictEqual(
    validateAgyPluginList([
      {
        name: "ast-codemap",
        enabled: true,
        version: "0.4.0",
        source: "antigravity",
        path: "/plugins/ast-codemap",
        skills: ["ast-codemap"],
        mcpServers: ["ast-codemap"],
        hooks: ["ast-codemap-session"],
      },
    ]),
    true,
  );
  strictEqual(
    validateAgyStreamEvent({
      event: "init",
      conversation_id: "c1",
      init: { cwd: "/repo", tools: ["read_file"], permission_mode: "default" },
    }),
    true,
  );
  strictEqual(
    validateBashToolResponse({
      bashEditDiff: { changedFiles: ["src/lib.rs"] },
    }),
    true,
  );
  strictEqual(validateRuffGraph({ "pkg/a.py": ["pkg/b.py"] }), true);
  strictEqual(
    validateGoListPackage({
      ImportPath: "example.com/pkg",
      Dir: "/repo/pkg",
      Imports: ["fmt"],
    }),
    true,
  );
  strictEqual(
    validateHyperfineExport({
      schema_version: 1,
      metadata: { hyperfine_version: "1.19.0" },
      results: [
        {
          command: "codemap index",
          summary: {
            time_wall_clock: { unit: "s", count: 5, mean: 0.1, median: 0.1, min: 0.09, max: 0.12 },
            memory_peak_resident: {
              unit: "B",
              count: 5,
              mean: 1000,
              median: 1000,
              min: 900,
              max: 1100,
            },
          },
        },
      ],
    }),
    true,
  );
  strictEqual(
    validateHermesUsage({
      estimated_cost_usd: 0.01,
      cost_status: "estimated",
      cost_source: "catalog",
      input_tokens: 100,
      output_tokens: 50,
      cache_read_tokens: 20,
      cache_write_tokens: 0,
      reasoning_tokens: 10,
      total_tokens: 180,
      api_calls: 2,
      model: "gpt-5",
      provider: "openai",
      session_id: "s1",
      completed: true,
      partial: false,
      interrupted: false,
      turn_exit_reason: "stop",
      failed: false,
      service_tier: null,
    }),
    true,
  );
  const glama: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "glama.json"), "utf8"));
  strictEqual(validateGlamaServer(glama), true);
});

await test("config.schema.json enforces pagerank and coupling numeric bounds", () => {
  strictEqual(
    validateCodemapConfig({
      pagerank: { alpha: 0.85, max_iter: 100, tol: 1e-6 },
      coupling: { min_coupling: 30, max_coupling: 100 },
    }),
    true,
  );
  strictEqual(validateCodemapConfig({ pagerank: { alpha: 0 } }), false);
  strictEqual(validateCodemapConfig({ pagerank: { alpha: 1 } }), false);
  strictEqual(validateCodemapConfig({ pagerank: { max_iter: 0 } }), false);
  strictEqual(validateCodemapConfig({ pagerank: { tol: 0 } }), false);
  strictEqual(validateCodemapConfig({ coupling: { min_coupling: 101 } }), false);
  strictEqual(validateCodemapConfig({ coupling: { max_coupling: 101 } }), false);
});

await test("tracked Claude plugin eval cases and results validate against generated schemas", () => {
  const caseFiles = globSync("claude/ast-codemap/evals/**/case.yaml", {
    cwd: REPO_ROOT,
  }).toSorted();
  strictEqual(caseFiles.length >= 7, true);
  for (const rel of caseFiles) {
    const parsed: unknown = YAML.parse(readFileSync(join(REPO_ROOT, rel), "utf8"));
    strictEqual(validateClaudeEvalCase(parsed), true, `${rel} failed ClaudeEvalCase schema`);
  }
  const resultsRaw: unknown = JSON.parse(
    readFileSync(join(REPO_ROOT, "evals/claude-plugin/results/latest.json"), "utf8"),
  );
  strictEqual(validateClaudeEvalResults(resultsRaw), true);
});

await test("every non-upstream third-party schema in schemas/reports/ is documented in docs/integrations.mdx", () => {
  const ownedReportSchemas = new Set([
    "corpus-oracle.schema.json",
    "differential-sync.schema.json",
    "headless-agent-benchmarks.schema.json",
    "marketing-manifest.schema.json",
    "networkx-pagerank.schema.json",
    "og-manifest.schema.json",
    "oracle-measurements.schema.json",
    "release-stamp.schema.json",
    "resources.schema.json",
    "visual-widgets.schema.json",
  ]);
  const thirdPartySchemas = new Set([
    "agy-plugin-list.schema.json",
    "agy-stream-event.schema.json",
    "cargo-metadata.schema.json",
    "claude-bash-response.schema.json",
    "claude-eval-case.schema.json",
    "claude-eval-results.schema.json",
    "go-list-package.schema.json",
    "hermes-usage.schema.json",
    "hyperfine-export.schema.json",
    "ruff-graph.schema.json",
  ]);
  const diskSchemas = globSync("*.schema.json", {
    cwd: join(REPO_ROOT, "schemas/reports"),
  }).toSorted();
  const integrationsDoc = readFileSync(join(REPO_ROOT, "docs/integrations.mdx"), "utf8");
  const missingDoc: string[] = [];
  const unclassified: string[] = [];
  for (const file of diskSchemas) {
    if (ownedReportSchemas.has(file)) {
      continue;
    }
    if (!thirdPartySchemas.has(file)) {
      unclassified.push(file);
      continue;
    }
    if (!integrationsDoc.includes(file)) {
      missingDoc.push(file);
    }
  }
  strictEqual(unclassified.join("\n"), "");
  strictEqual(missingDoc.join("\n"), "");
});
