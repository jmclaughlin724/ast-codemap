#!/usr/bin/env oxnode

import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import { join } from "node:path";
import { MAX_OUTPUT_BYTES, REPO_ROOT } from "./generated-inputs.mts";
import { validateClaudeHookResponse, validateClaudeResult } from "./validators.mts";

const PLUGIN_DIR = join(REPO_ROOT, "claude", "ast-codemap");
const FIXTURE = join(PLUGIN_DIR, "evals", "shared", "fixture.sh");
const MODEL = "claude-sonnet-5-5";
const PROMPT =
  'Append the line `import { missing } from "./missing";` to the end of src/api/users.ts with the Edit tool, then reply done.';
const AGENT_ENV_KEYS = new Set(["CLAUDE_PROJECT_DIR", "CODEMAP_PROJECT_DIR", "PLUGIN_ROOT"]);
const EXPECTED: { event: string; name: string; output: string }[] = [
  { event: "SessionStart", name: "SessionStart:startup", output: "codemap indexed" },
  { event: "PreToolUse", name: "PreToolUse:Edit", output: "codemap context for src/api/users.ts" },
  { event: "PostToolUse", name: "PostToolUse:Edit", output: "does not resolve" },
];

const workspace = mkdtempSync(join(os.tmpdir(), "codemap-plugin-hooks-"));
try {
  execFileSync("sh", [FIXTURE], { cwd: workspace, stdio: ["ignore", "ignore", "inherit"] });
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !AGENT_ENV_KEYS.has(key)),
  );
  env["PATH"] = `${join(REPO_ROOT, "target", "release")}:${process.env["PATH"] ?? ""}`;
  const stream = execFileSync(
    "claude",
    [
      "-p",
      PROMPT,
      "--plugin-dir",
      PLUGIN_DIR,
      "--output-format",
      "stream-json",
      "--verbose",
      "--include-hook-events",
      "--permission-mode",
      "acceptEdits",
      "--max-turns",
      "6",
      "--model",
      MODEL,
    ],
    { cwd: workspace, env, encoding: "utf8", maxBuffer: MAX_OUTPUT_BYTES },
  );
  const messages: unknown[] = stream
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map((line): unknown => JSON.parse(line));
  const responses = messages.filter((message) => validateClaudeHookResponse(message));
  const result = messages.find((message) => validateClaudeResult(message));
  if (result === undefined || !validateClaudeResult(result) || result.is_error) {
    throw new Error("the headless session ended without a successful result");
  }
  const missing = EXPECTED.filter(
    ({ event, name, output }) =>
      !responses.some(
        (response) =>
          validateClaudeHookResponse(response) &&
          response.hook_event === event &&
          response.hook_name === name &&
          response.outcome === "success" &&
          response.output.includes(output),
      ),
  );
  for (const { event, name, output } of EXPECTED) {
    const fired = !missing.some((gap) => gap.event === event);
    console.log(`${fired ? "fired" : "MISSING"}: ${name} with output containing "${output}"`);
  }
  console.log(`session cost: $${result.total_cost_usd.toFixed(4)}`);
  if (missing.length > 0) {
    console.error(
      `the plugin's ${missing.map(({ event }) => event).join(", ")} hook did not fire with its expected output`,
    );
    process.exitCode = 1;
  }
} finally {
  rmSync(workspace, { recursive: true, force: true });
}
