#!/usr/bin/env oxnode

import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import { join } from "node:path";
import { query } from "@anthropic-ai/claude-agent-sdk";
import type { SDKHookResponseMessage, SDKResultMessage } from "@anthropic-ai/claude-agent-sdk";
import { REPO_ROOT } from "./generated-inputs.mts";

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

  const responses: SDKHookResponseMessage[] = [];
  let result: SDKResultMessage | undefined;

  for await (const message of query({
    prompt: PROMPT,
    options: {
      cwd: workspace,
      env,
      model: MODEL,
      maxTurns: 6,
      permissionMode: "acceptEdits",
      includeHookEvents: true,
      settingSources: [],
      persistSession: false,
      plugins: [{ type: "local", path: PLUGIN_DIR }],
    },
  })) {
    if (message.type === "system" && message.subtype === "hook_response") {
      responses.push(message);
    } else if (message.type === "result") {
      result = message;
    }
  }

  if (result === undefined || result.subtype !== "success" || result.is_error) {
    throw new Error("the headless session ended without a successful result");
  }
  const missing = EXPECTED.filter(
    ({ event, name, output }) =>
      !responses.some(
        (response) =>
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
