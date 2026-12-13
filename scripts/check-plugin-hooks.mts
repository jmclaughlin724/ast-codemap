#!/usr/bin/env oxnode

import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import { delimiter, join } from "node:path";
import { parseArgs } from "node:util";
import { query } from "@anthropic-ai/claude-agent-sdk";
import type { SDKHookResponseMessage, SDKResultMessage } from "@anthropic-ai/claude-agent-sdk";
import { REPO_ROOT } from "./generated-inputs.mts";
import {
  ajvDraft07,
  validateAntigravityHooksManifest,
  validateAntigravityPostInvocationOutput,
  validateAntigravityPostToolUseOutput,
  validateClaudePluginHooks,
  validateCodexPluginHooks,
} from "./validators.mts";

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

function extractCodemapArgs(command: string): string[] {
  const parts = command
    .trim()
    .split(" ")
    .filter((token) => token.length > 0);
  if (parts.length < 2) {
    throw new Error(`Expected codemap hook command with arguments, got: ${command}`);
  }
  return parts.slice(1);
}

function runCodemapHook(
  codemapBin: string,
  args: string[],
  input: string,
  cwd: string,
): { status: number | null; stdout: string; stderr: string } {
  const result = spawnSync(codemapBin, args, {
    cwd,
    input,
    encoding: "utf8",
  });
  if (result.error !== undefined) {
    throw new Error(`Failed to spawn ${codemapBin}: ${result.error.message}`, {
      cause: result.error,
    });
  }
  return {
    status: result.status,
    stdout: result.stdout,
    stderr: result.stderr,
  };
}

function runOfflineManifestChecks(codemapBin: string): void {
  const workspace = mkdtempSync(join(os.tmpdir(), "codemap-offline-hooks-"));
  const artifacts = mkdtempSync(join(os.tmpdir(), "codemap-offline-artifacts-"));
  try {
    execFileSync("sh", [FIXTURE], { cwd: workspace, stdio: ["ignore", "ignore", "inherit"] });

    const codexRaw: unknown = JSON.parse(
      readFileSync(join(REPO_ROOT, "codex", "ast-codemap", "hooks", "hooks.json"), "utf8"),
    );
    if (!validateCodexPluginHooks(codexRaw)) {
      throw new Error(
        `codex hooks.json fails schema: ${ajvDraft07.errorsText(validateCodexPluginHooks.errors)}`,
      );
    }
    const codexSessionEntry = codexRaw.hooks.SessionStart?.[0]?.hooks?.[0];
    const codexPostGroup = codexRaw.hooks.PostToolUse?.find(
      (group) => group.matcher === "apply_patch",
    );
    const codexPostEntry = codexPostGroup?.hooks?.[0];
    if (
      codexSessionEntry === undefined ||
      codexSessionEntry.type !== "command" ||
      codexPostEntry === undefined ||
      codexPostEntry.type !== "command"
    ) {
      throw new Error("codex hooks.json missing expected SessionStart or apply_patch PostToolUse");
    }

    const codexStart = runCodemapHook(
      codemapBin,
      extractCodemapArgs(codexSessionEntry.command),
      JSON.stringify({
        cwd: workspace,
        hook_event_name: "SessionStart",
        model: "gpt-5.4",
        permission_mode: "default",
        session_id: "offline-codex",
        source: "startup",
        transcript_path: null,
      }),
      workspace,
    );
    if (codexStart.status !== 0 || !codexStart.stdout.includes("codemap indexed")) {
      throw new Error(`Codex SessionStart failed: ${codexStart.stderr} ${codexStart.stdout}`);
    }

    appendFileSync(
      join(workspace, "src", "api", "users.ts"),
      '\nimport { codexMissing } from "./codex-missing";\n',
      "utf8",
    );
    const codexPostArgs = extractCodemapArgs(codexPostEntry.command);
    const codexPost = runCodemapHook(
      codemapBin,
      codexPostArgs,
      JSON.stringify({
        cwd: workspace,
        workspace_cwd: workspace,
        hook_event_name: "PostToolUse",
        model: "gpt-5.4",
        permission_mode: "default",
        session_id: "offline-codex",
        turn_id: "turn-1",
        tool_name: "apply_patch",
        tool_use_id: "call-1",
        tool_input: {
          command: "*** Begin Patch\n*** Update File: src/api/users.ts\n*** End Patch\n",
        },
        tool_response: { ok: true },
        tool_target_is_remote: false,
        transcript_path: null,
      }),
      workspace,
    );
    if (codexPost.status !== 0 || !codexPost.stdout.includes("./codex-missing")) {
      throw new Error(
        `Codex PostToolUse missed broken import: ${codexPost.stderr} ${codexPost.stdout}`,
      );
    }
    const codexFailure = runCodemapHook(codemapBin, codexPostArgs, "{invalid", workspace);
    if (codexFailure.status === 0) {
      throw new Error("Codex PostToolUse must exit nonzero on invalid JSON for onFailure: block");
    }

    const agyRaw: unknown = JSON.parse(
      readFileSync(join(REPO_ROOT, "antigravity", "ast-codemap", "hooks.json"), "utf8"),
    );
    if (!validateAntigravityHooksManifest(agyRaw)) {
      throw new Error(
        `antigravity hooks.json fails schema: ${ajvDraft07.errorsText(validateAntigravityHooksManifest.errors)}`,
      );
    }
    const agySpecs = Object.values(agyRaw);
    const agySessionCmd = agySpecs.flatMap((spec) => spec.SessionStart ?? [])[0]?.command;
    const agyPostCmd = agySpecs
      .flatMap((spec) => spec.PostToolUse ?? [])
      .find((group) => group.matcher === "edit_file")?.hooks[0]?.command;
    const agyInvCmd = agySpecs.flatMap((spec) => spec.PostInvocation ?? [])[0]?.command;
    if (agySessionCmd === undefined || agyPostCmd === undefined || agyInvCmd === undefined) {
      throw new Error(
        "antigravity hooks.json missing SessionStart, edit_file PostToolUse, or PostInvocation",
      );
    }

    const agyStart = runCodemapHook(
      codemapBin,
      extractCodemapArgs(agySessionCmd),
      JSON.stringify({
        hookEventName: "SessionStart",
        cwd: workspace,
        conversationId: "offline-agy",
        rootConversationId: "offline-agy",
        artifactDirectoryPath: artifacts,
      }),
      workspace,
    );
    if (agyStart.status !== 0 || !agyStart.stdout.includes("codemap indexed")) {
      throw new Error(`Antigravity SessionStart failed: ${agyStart.stderr} ${agyStart.stdout}`);
    }

    appendFileSync(
      join(workspace, "src", "api", "users.ts"),
      '\nimport { agyMissing } from "./agy-missing";\n',
      "utf8",
    );
    const agyPost = runCodemapHook(
      codemapBin,
      extractCodemapArgs(agyPostCmd),
      JSON.stringify({
        hookEventName: "PostToolUse",
        cwd: workspace,
        conversationId: "offline-agy",
        rootConversationId: "offline-agy",
        artifactDirectoryPath: artifacts,
        stepIdx: 1,
        result: "ok",
        toolCall: {
          id: "call-agy",
          name: "edit_file",
          args: { Path: "src/api/users.ts", Target: "a", Replacement: "b" },
        },
      }),
      workspace,
    );
    if (agyPost.status !== 0) {
      throw new Error(`Antigravity PostToolUse must exit 0: ${agyPost.stderr}`);
    }
    const agyPostParsed: unknown = JSON.parse(agyPost.stdout);
    if (!validateAntigravityPostToolUseOutput(agyPostParsed)) {
      throw new Error(
        `Antigravity PostToolUse stdout failed schema: ${ajvDraft07.errorsText(validateAntigravityPostToolUseOutput.errors)}`,
      );
    }

    const agyInv = runCodemapHook(
      codemapBin,
      extractCodemapArgs(agyInvCmd),
      JSON.stringify({
        hookEventName: "PostInvocation",
        cwd: workspace,
        conversationId: "offline-agy",
        rootConversationId: "offline-agy",
        artifactDirectoryPath: artifacts,
        invocationNum: 1,
        initialNumSteps: 1,
      }),
      workspace,
    );
    if (agyInv.status !== 0 || !agyInv.stdout.includes("./agy-missing")) {
      throw new Error(
        `Antigravity PostInvocation missed diagnostic: ${agyInv.stderr} ${agyInv.stdout}`,
      );
    }
    const agyInvParsed: unknown = JSON.parse(agyInv.stdout);
    if (!validateAntigravityPostInvocationOutput(agyInvParsed)) {
      throw new Error(
        `Antigravity PostInvocation stdout failed schema: ${ajvDraft07.errorsText(validateAntigravityPostInvocationOutput.errors)}`,
      );
    }

    console.log("✓ Offline Codex and Antigravity manifest hook pipe checks passed");
  } finally {
    rmSync(workspace, { recursive: true, force: true });
    rmSync(artifacts, { recursive: true, force: true });
  }
}

async function runLiveClaudeChecks(env: NodeJS.ProcessEnv): Promise<void> {
  const workspace = mkdtempSync(join(os.tmpdir(), "codemap-plugin-hooks-"));
  const failingPluginDir = mkdtempSync(join(os.tmpdir(), "codemap-plugin-hooks-fail-"));
  try {
    execFileSync("sh", [FIXTURE], { cwd: workspace, stdio: ["ignore", "ignore", "inherit"] });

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
      throw new Error(
        `the plugin's ${missing.map(({ event }) => event).join(", ")} hook did not fire with its expected output`,
      );
    }

    cpSync(PLUGIN_DIR, failingPluginDir, { recursive: true });
    const failingHooksPath = join(failingPluginDir, "hooks", "hooks.json");
    const manifestRaw: unknown = JSON.parse(readFileSync(failingHooksPath, "utf8"));
    if (!validateClaudePluginHooks(manifestRaw)) {
      throw new Error("copied Claude hooks.json failed schema validation");
    }
    const postGroups = manifestRaw.hooks["PostToolUse"] ?? [];
    for (const group of postGroups) {
      for (const entry of group.hooks) {
        if (entry.type === "command") {
          entry.args = ["hook", "nonexistent-action"];
        }
      }
    }
    writeFileSync(failingHooksPath, JSON.stringify(manifestRaw, null, 2), "utf8");

    const failureResponses: SDKHookResponseMessage[] = [];
    for await (const message of query({
      prompt:
        "Append the line `export const probe = 1;` to the end of src/api/users.ts with the Edit tool, then reply done.",
      options: {
        cwd: workspace,
        env,
        model: MODEL,
        maxTurns: 4,
        permissionMode: "acceptEdits",
        includeHookEvents: true,
        settingSources: [],
        persistSession: false,
        plugins: [{ type: "local", path: failingPluginDir }],
      },
    })) {
      if (message.type === "system" && message.subtype === "hook_response") {
        failureResponses.push(message);
      }
    }
    const surfacedFailure = failureResponses.some(
      (response) =>
        response.hook_event === "PostToolUse" &&
        response.outcome === "error" &&
        (response.exit_code ?? 0) !== 0,
    );
    if (!surfacedFailure) {
      throw new Error(
        "Claude PostToolUse with onFailure: block did not report a hook error response",
      );
    }
    console.log('✓ Claude PostToolUse failure surfaced under onFailure: "block"');
  } finally {
    rmSync(workspace, { recursive: true, force: true });
    rmSync(failingPluginDir, { recursive: true, force: true });
  }
}

const { values } = parseArgs({
  options: {
    offline: { type: "boolean", default: false },
  },
  strict: true,
});

const codemapBin = join(
  REPO_ROOT,
  "target",
  "release",
  process.platform === "win32" ? "codemap.exe" : "codemap",
);
runOfflineManifestChecks(codemapBin);

if (!values.offline) {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !AGENT_ENV_KEYS.has(key)),
  );
  env["PATH"] = `${join(REPO_ROOT, "target", "release")}${delimiter}${process.env["PATH"] ?? ""}`;
  await runLiveClaudeChecks(env);
}
