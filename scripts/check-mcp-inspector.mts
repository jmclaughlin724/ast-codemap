#!/usr/bin/env oxnode

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { MAX_OUTPUT_BYTES, REPO_ROOT } from "./generated-inputs.mts";
import { ajv2020 } from "./validators.mts";

const INSPECTOR = "@modelcontextprotocol/inspector@2.18.0";
const CODEMAP = join(REPO_ROOT, "target", "release", "codemap");
const TOOLS_DIR = join(REPO_ROOT, "docs", "_generated", "tools");
const REQUIRED_ARGUMENTS = new Map([
  ["path", "src/graph.rs"],
  ["query", "Graph"],
]);

if (!existsSync(CODEMAP)) {
  throw new Error(`${CODEMAP} is missing; run cargo build --release --locked`);
}

function inspector(args: string[]): unknown {
  return JSON.parse(
    execFileSync("npx", ["-y", INSPECTOR, "--cli", CODEMAP, "mcp", ...args], {
      cwd: REPO_ROOT,
      encoding: "utf8",
      maxBuffer: MAX_OUTPUT_BYTES,
      stdio: ["ignore", "pipe", "inherit"],
    }),
  );
}

const published = readdirSync(TOOLS_DIR)
  .filter((name) => name.endsWith(".input.schema.json"))
  .map((name) => name.slice(0, -".input.schema.json".length))
  .toSorted();

const listed = inspector(["--method", "tools/list"]);
const validateList = ajv2020.compile<{ tools: { name: string }[] }>({
  type: "object",
  required: ["tools"],
  properties: {
    tools: {
      type: "array",
      items: { type: "object", required: ["name"], properties: { name: { type: "string" } } },
    },
  },
});
if (!validateList(listed)) {
  throw new Error(`tools/list returned no tool list: ${ajv2020.errorsText(validateList.errors)}`);
}
const names = listed.tools.map((tool) => tool.name).toSorted();
if (JSON.stringify(names) !== JSON.stringify(published)) {
  throw new Error(
    `codemap mcp lists ${names.join(", ")}, but docs/_generated/tools publishes ${published.join(", ")}`,
  );
}

const validateInputSchema = ajv2020.compile<{ required?: string[] }>({
  type: "object",
  properties: { required: { type: "array", items: { type: "string" } } },
});
const failures: string[] = [];
for (const name of published) {
  const input: unknown = JSON.parse(
    readFileSync(join(TOOLS_DIR, `${name}.input.schema.json`), "utf8"),
  );
  const output: unknown = JSON.parse(
    readFileSync(join(TOOLS_DIR, `${name}.output.schema.json`), "utf8"),
  );
  if (!validateInputSchema(input)) {
    throw new Error(
      `${name}.input.schema.json names no list of required inputs: ${ajv2020.errorsText(validateInputSchema.errors)}`,
    );
  }
  const toolArgs = [`repo=${REPO_ROOT}`];
  for (const key of input.required ?? []) {
    const value = REQUIRED_ARGUMENTS.get(key);
    if (value === undefined) {
      throw new Error(
        `no test argument for the required ${name} input ${key}; add one to REQUIRED_ARGUMENTS`,
      );
    }
    toolArgs.push(`${key}=${value}`);
  }
  const call = inspector([
    "--method",
    "tools/call",
    "--tool-name",
    name,
    "--tool-arg",
    ...toolArgs,
  ]);
  const validateCall = ajv2020.compile<{ isError?: boolean; structuredContent: unknown }>({
    type: "object",
    required: ["structuredContent"],
    properties: { isError: { type: "boolean" }, structuredContent: {} },
  });
  if (!validateCall(call)) {
    failures.push(
      `${name}: the result has no structuredContent: ${ajv2020.errorsText(validateCall.errors)}`,
    );
    continue;
  }
  if (call.isError === true) {
    failures.push(`${name}: the call returned isError`);
    continue;
  }
  const validateOutput = ajv2020.compile(
    typeof output === "object" && output !== null ? output : {},
  );
  if (!validateOutput(call.structuredContent)) {
    failures.push(
      `${name}: structuredContent fails its output schema: ${ajv2020.errorsText(validateOutput.errors)}`,
    );
  } else {
    console.log(`${name}: valid through ${INSPECTOR}`);
  }
}
for (const failure of failures) {
  console.error(failure);
}
if (failures.length > 0) {
  process.exitCode = 1;
}
