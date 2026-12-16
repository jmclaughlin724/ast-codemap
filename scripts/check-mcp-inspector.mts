#!/usr/bin/env oxnode

import { execFile } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { promisify } from "node:util";
import {
  CallToolResultSchema,
  ListToolsResultSchema,
  ToolSchema,
} from "@modelcontextprotocol/sdk/types.js";
import { MAX_OUTPUT_BYTES, REPO_ROOT } from "./generated-inputs.mts";
import { ajv2020 } from "./validators.mts";

const execFileAsync = promisify(execFile);
const INSPECTOR = "@modelcontextprotocol/inspector@2.18.0";
const INSPECTOR_BIN = join(
  REPO_ROOT,
  "node_modules",
  ".bin",
  process.platform === "win32" ? "mcp-inspector.cmd" : "mcp-inspector",
);
const ENV_BIN = process.env["CODEMAP_BIN"];
const CODEMAP =
  ENV_BIN !== undefined && ENV_BIN !== ""
    ? ENV_BIN
    : join(REPO_ROOT, "target", "release", "codemap");
const TOOLS_DIR = join(REPO_ROOT, "docs", "_generated", "tools");
const REQUIRED_ARGUMENTS = new Map([
  ["path", "src/graph.rs"],
  ["query", "Graph"],
]);
const EXTRA_TOOL_ARGUMENTS = new Map<string, readonly string[]>([
  [
    "hook_evaluate",
    [
      "agent=claude",
      "action=session-start",
      `cwd=${REPO_ROOT}`,
      "hook_event_name=SessionStart",
      "session_id=mcp-inspector",
      "source=startup",
      "transcript_path=/tmp/mcp-inspector.jsonl",
    ],
  ],
]);

if (!existsSync(CODEMAP)) {
  throw new Error(
    ENV_BIN !== undefined && ENV_BIN !== ""
      ? `${CODEMAP} is missing (set by CODEMAP_BIN)`
      : `${CODEMAP} is missing; run cargo build --release --locked`,
  );
}

if (!existsSync(INSPECTOR_BIN)) {
  throw new Error(`${INSPECTOR_BIN} is missing; run npm ci`);
}

async function inspector(args: string[]): Promise<{ json: unknown; stderr: string }> {
  const { stdout, stderr } = await execFileAsync(
    INSPECTOR_BIN,
    ["--cli", CODEMAP, "mcp", ...args],
    {
      cwd: REPO_ROOT,
      encoding: "utf8",
      maxBuffer: MAX_OUTPUT_BYTES,
    },
  );
  return {
    json: JSON.parse(stdout),
    stderr,
  };
}

const published = readdirSync(TOOLS_DIR)
  .filter((name) => name.endsWith(".input.schema.json"))
  .map((name) => name.slice(0, -".input.schema.json".length))
  .toSorted();

const listResult = await inspector(["--method", "tools/list", "--strict"]);
if (listResult.stderr.trim() !== "") {
  const hasStrictFailure =
    listResult.stderr.includes("Warning:") ||
    listResult.stderr.includes("Error:") ||
    !listResult.stderr.includes("0 errors, 0 warnings");
  if (hasStrictFailure) {
    throw new Error(
      `${INSPECTOR} --strict reported schema errors or warnings:\n${listResult.stderr.trim()}`,
    );
  }
}
const listed = ListToolsResultSchema.safeParse(listResult.json);
if (!listed.success) {
  throw new Error(`tools/list returned no MCP tool list: ${listed.error.message}`);
}
const names = listed.data.tools.map((tool) => tool.name).toSorted();
if (JSON.stringify(names) !== JSON.stringify(published)) {
  throw new Error(
    `codemap mcp lists ${names.join(", ")}, but docs/_generated/tools publishes ${published.join(", ")}`,
  );
}

const results = await Promise.all(
  published.map(async (name): Promise<string | null> => {
    const input = ToolSchema.shape.inputSchema.safeParse(
      JSON.parse(readFileSync(join(TOOLS_DIR, `${name}.input.schema.json`), "utf8")),
    );
    if (!input.success) {
      throw new Error(
        `${name}.input.schema.json is no MCP tool input schema: ${input.error.message}`,
      );
    }
    const output: unknown = JSON.parse(
      readFileSync(join(TOOLS_DIR, `${name}.output.schema.json`), "utf8"),
    );
    const toolArgs: string[] = [];
    if (input.data.properties !== undefined && Object.hasOwn(input.data.properties, "repo")) {
      toolArgs.push(`repo=${REPO_ROOT}`);
    }
    const extraToolArgs = EXTRA_TOOL_ARGUMENTS.get(name);
    if (extraToolArgs !== undefined) {
      toolArgs.push(...extraToolArgs);
    }
    for (const key of input.data.required ?? []) {
      if (toolArgs.some((arg) => arg.startsWith(`${key}=`))) {
        continue;
      }
      const value = REQUIRED_ARGUMENTS.get(key);
      if (value === undefined) {
        throw new Error(
          `no test argument for the required ${name} input ${key}; add one to REQUIRED_ARGUMENTS`,
        );
      }
      toolArgs.push(`${key}=${value}`);
    }
    const callResult = await inspector([
      "--method",
      "tools/call",
      "--tool-name",
      name,
      "--tool-arg",
      ...toolArgs,
    ]);
    const call = CallToolResultSchema.safeParse(callResult.json);
    if (!call.success) {
      return `${name}: the result is no MCP tool result: ${call.error.message}`;
    }
    if (call.data.isError === true) {
      return `${name}: the call returned isError`;
    }
    if (call.data.structuredContent === undefined) {
      return `${name}: the result has no structuredContent`;
    }
    const validateOutput = ajv2020.compile(
      typeof output === "object" && output !== null ? output : {},
    );
    if (!validateOutput(call.data.structuredContent)) {
      return `${name}: structuredContent fails its output schema: ${ajv2020.errorsText(validateOutput.errors)}`;
    }
    console.log(`${name}: valid through ${INSPECTOR}`);
    return null;
  }),
);

const failures = results.filter((entry) => entry !== null);
for (const failure of failures) {
  console.error(failure);
}
if (failures.length > 0) {
  process.exitCode = 1;
}
