import { deepStrictEqual, equal, ok } from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { isAbsolute, join, resolve } from "node:path";
import { test } from "node:test";
import { CallToolResultSchema, ListToolsResultSchema } from "@modelcontextprotocol/sdk/types.js";
import type { CheckEditsOutput } from "../docs/_generated/types/check_edits.output.schema.ts";
import type { ClaudeSyncHookOutput } from "../docs/_generated/types/claude-sync-hook-output.schema.ts";
import type { ImpactOutput } from "../docs/_generated/types/impact.output.schema.ts";
import hookOutput from "../schemas/manifests/claude-sync-hook-output.schema.json" with { type: "json" };
import { ajv2020, ajvDraft07, validateDiagnostics } from "../schema-validation.mts";

void test("directory impact distinguishes complete, partial and unknown MCP selections", (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "codemap-impact-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  writeFileSync(join(cwd, ".codemap.toml"), "exclude = []\n");
  mkdirSync(join(cwd, "src"));
  writeFileSync(join(cwd, "src", "provider.ts"), "export const value = 1;\n");
  writeFileSync(
    join(cwd, "local.ts"),
    'import { value } from "./src/provider"; export const y = value + 1;\n',
  );
  const valid = ajv2020.compile<ImpactOutput>(published("impact", "output"));
  for (const paths of [["src"], ["src", "absent.ts"], ["absent.ts"]]) {
    const result = CallToolResultSchema.parse(
      invoke(cwd, [
        "--method",
        "tools/call",
        "--tool-name",
        "impact",
        "--tool-arg",
        `repo=${cwd}`,
        `paths=${JSON.stringify(paths)}`,
      ]),
    );
    ok(!result.isError);
    const report: unknown = result.structuredContent;
    ok(valid(report), ajv2020.errorsText(valid.errors));
    equal(report.coverage_complete, true);
    equal(report.selection_complete, !paths.includes("absent.ts"));
    deepStrictEqual(
      report.changed_not_indexed,
      paths.filter((path) => path === "absent.ts"),
    );
    equal(report.total_dependents, paths.includes("src") ? 1 : 0);
    equal(valid({ ...report, selection_complete: undefined }), false);
  }
});

const root = resolve(import.meta.dirname, "..");
const directory = join(root, "docs/_generated/tools");
const inspector = join(root, "node_modules/.bin/mcp-inspector");
const files = readdirSync(directory);
const names = files
  .filter((file) => file.endsWith(".input.schema.json"))
  .map((file) => file.slice(0, -".input.schema.json".length))
  .toSorted();

function invoke(cwd: string, args: string[]): unknown {
  const binary = process.env["CODEMAP_BIN"];
  ok(binary && isAbsolute(binary), "Set CODEMAP_BIN to the absolute verified executable");
  const output = spawnSync(inspector, ["--cli", binary, "mcp", "--cwd", cwd, ...args], {
    cwd,
    encoding: "utf8",
    timeout: 90_000,
    maxBuffer: 64 * 1024 * 1024,
  });
  if (output.error) throw output.error;
  equal(output.status, 0, `Inspector failed: ${output.signal ?? output.stderr}`);
  if (args.includes("--strict")) {
    equal(output.stderr.trim(), "", "Unexpected Inspector strict diagnostics");
  }
  return JSON.parse(output.stdout);
}

function published(name: string, side: "input" | "output") {
  const path = join(directory, `${name}.${side}.schema.json`);
  const schema: unknown = JSON.parse(readFileSync(path, "utf8"));
  ok(schema && typeof schema === "object" && !Array.isArray(schema), path);
  return schema;
}

void test("strict Inspector discovery matches every published schema", () => {
  ok(names.length > 0);
  deepStrictEqual(
    files.filter((file) => file.endsWith(".output.schema.json")).toSorted(),
    names.map((name) => `${name}.output.schema.json`),
  );
  const result = ListToolsResultSchema.parse(invoke(root, ["--method", "tools/list", "--strict"]));
  equal(result.nextCursor, undefined);
  deepStrictEqual(result.tools.map((tool) => tool.name).toSorted(), names);
  for (const tool of result.tools) {
    deepStrictEqual(tool.inputSchema, published(tool.name, "input"), tool.name);
    deepStrictEqual(tool.outputSchema, published(tool.name, "output"), tool.name);
  }
});

for (const name of names) {
  void test(`Inspector contract: ${name}`, (t) => {
    const args = new Map<string, string>();
    let cwd = root;
    if (name === "hook_evaluate") {
      cwd = mkdtempSync(join(tmpdir(), "codemap-inspector-"));
      t.after(() => rmSync(cwd, { recursive: true, force: true }));
      writeFileSync(join(cwd, ".codemap.toml"), "exclude = []\n");
      writeFileSync(join(cwd, "fixture.ts"), "export const id = 1;\n");
      args.set("agent", "claude");
      args.set("action", "session-start");
      args.set("cwd", cwd);
      args.set("hook_event_name", "SessionStart");
      args.set("session_id", "inspector-fixture");
      args.set("source", "startup");
      args.set("transcript_path", join(cwd, "session.jsonl"));
    } else {
      args.set("repo", root);
      if (name === "file_context") args.set("path", "src/graph.rs");
      if (name === "symbol_search") args.set("query", "Graph");
    }
    const input = ajv2020.compile(published(name, "input"));
    ok(input(Object.fromEntries(args)), ajv2020.errorsText(input.errors));
    const result = CallToolResultSchema.parse(
      invoke(cwd, [
        "--method",
        "tools/call",
        "--tool-name",
        name,
        "--tool-arg",
        ...Array.from(args, ([key, value]) => `${key}=${value}`),
      ]),
    );
    ok(!result.isError, `${name} returned an MCP error`);
    const output: unknown = result.structuredContent;
    ok(output !== undefined, `${name} omitted structuredContent`);
    const schema = published(name, "output");
    if (name === "check_edits") {
      const valid = ajv2020.compile<CheckEditsOutput>(schema);
      ok(valid(output), ajv2020.errorsText(valid.errors));
      ok(output.ok);
      deepStrictEqual(output.diagnostics, []);
    } else if (name === "diagnostics") {
      ok(validateDiagnostics(output), ajv2020.errorsText(validateDiagnostics.errors));
      ok(output.coverage_complete && !output.truncated);
      ok(Object.values(output.totals).every((count) => count === 0));
    } else {
      const valid = ajv2020.compile(schema);
      ok(valid(output), ajv2020.errorsText(valid.errors));
      if (name === "hook_evaluate") {
        const validHook = ajvDraft07.compile<ClaudeSyncHookOutput>(hookOutput);
        ok(validHook(output), ajvDraft07.errorsText(validHook.errors));
        ok(output.continue !== false && output.decision !== "block");
        equal(output.hookSpecificOutput?.hookEventName, "SessionStart");
      }
    }
  });
}
