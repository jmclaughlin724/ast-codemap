#!/usr/bin/env oxnode

import { execFile, execFileSync, spawnSync } from "node:child_process";
import {
  appendFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import { delimiter, dirname, join } from "node:path";
import { parseArgs, promisify } from "node:util";
import { query } from "@anthropic-ai/claude-agent-sdk";
import type { SDKHookResponseMessage, SDKResultMessage } from "@anthropic-ai/claude-agent-sdk";
import { MAX_OUTPUT_BYTES, REPO_ROOT, SOURCE_BIN, readPluginVersion } from "./generated-inputs.mts";
import {
  ajvDraft07,
  validateAntigravityHooksManifest,
  validateAntigravityPostInvocationOutput,
  validateAntigravityPostToolUseOutput,
  validateAntigravityPreInvocationOutput,
  validateAntigravityPreToolUseOutput,
  validateClaudePluginHooks,
  validateCodexPluginHooks,
} from "./validators.mts";

const PLUGIN_DIR = join(REPO_ROOT, "claude", "ast-codemap");
const ANTIGRAVITY_PLUGIN_DIR = join(REPO_ROOT, "antigravity", "ast-codemap");
const FIXTURE = join(PLUGIN_DIR, "evals", "shared", "fixture.sh");
const execFileAsync = promisify(execFile);
const MODEL = "claude-sonnet-5-5";
const PROMPT =
  "Append the line `export const probeOk = 1;` to the end of src/api/users.ts with the Edit tool, then try to create src/api/dup.ts containing `export function listUsers(): string[] { return []; }` with the Write tool. Do not fix the blocked write; reply done.";
const AGENT_ENV_KEYS = new Set(["CLAUDE_PROJECT_DIR", "CODEMAP_PROJECT_DIR", "PLUGIN_ROOT"]);
const EXPECTED: { event: string; name: string; output: string }[] = [
  { event: "SessionStart", name: "SessionStart:startup", output: "codemap indexed" },
  {
    event: "UserPromptSubmit",
    name: "UserPromptSubmit",
    output: "codemap context for src/api/users.ts",
  },
  {
    event: "UserPromptSubmit",
    name: "UserPromptSubmit",
    output: "codemap canonical owners for symbols mentioned in prompt",
  },
  { event: "PreToolUse", name: "PreToolUse:Edit", output: "{" },
  { event: "PreToolUse", name: "PreToolUse:Write", output: "codemap/duplicate-symbol" },
  { event: "PreToolUse", name: "PreToolUse:Write", output: "Divert for function" },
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
    const agyPreInvCmd = agySpecs.flatMap((spec) => spec.PreInvocation ?? [])[0]?.command;
    const agyPreCmd = agySpecs
      .flatMap((spec) => spec.PreToolUse ?? [])
      .find((group) => group.matcher === "edit_file")?.hooks[0]?.command;
    const agyPostCmd = agySpecs
      .flatMap((spec) => spec.PostToolUse ?? [])
      .find((group) => group.matcher === "edit_file")?.hooks[0]?.command;
    const agyInvCmd = agySpecs.flatMap((spec) => spec.PostInvocation ?? [])[0]?.command;
    if (
      agySessionCmd === undefined ||
      agyPreInvCmd === undefined ||
      agyPreCmd === undefined ||
      agyPostCmd === undefined ||
      agyInvCmd === undefined
    ) {
      throw new Error(
        "antigravity hooks.json missing SessionStart, PreInvocation, edit_file PreToolUse, edit_file PostToolUse, or PostInvocation",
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

    const agyPreInv = runCodemapHook(
      codemapBin,
      extractCodemapArgs(agyPreInvCmd),
      JSON.stringify({
        hookEventName: "PreInvocation",
        cwd: workspace,
        conversationId: "offline-agy",
        rootConversationId: "offline-agy",
        artifactDirectoryPath: artifacts,
        invocationNum: 0,
        initialNumSteps: 1,
        lastUserInput: "Inspect src/api/users.ts",
      }),
      workspace,
    );
    if (agyPreInv.status !== 0) {
      throw new Error(`Antigravity PreInvocation must exit 0: ${agyPreInv.stderr}`);
    }
    const agyPreInvParsed: unknown = JSON.parse(agyPreInv.stdout);
    if (!validateAntigravityPreInvocationOutput(agyPreInvParsed)) {
      throw new Error(
        `Antigravity PreInvocation stdout failed schema: ${ajvDraft07.errorsText(validateAntigravityPreInvocationOutput.errors)}`,
      );
    }

    const agyPre = runCodemapHook(
      codemapBin,
      extractCodemapArgs(agyPreCmd),
      JSON.stringify({
        hookEventName: "PreToolUse",
        cwd: workspace,
        conversationId: "offline-agy",
        rootConversationId: "offline-agy",
        artifactDirectoryPath: artifacts,
        stepIdx: 1,
        toolCall: {
          id: "call-agy-pre",
          name: "edit_file",
          args: { Path: "src/api/users.ts", Target: "listUsers", Replacement: "listUsers" },
        },
      }),
      workspace,
    );
    if (agyPre.status !== 0) {
      throw new Error(`Antigravity PreToolUse must exit 0: ${agyPre.stderr}`);
    }
    const agyPreParsed: unknown = JSON.parse(agyPre.stdout);
    if (!validateAntigravityPreToolUseOutput(agyPreParsed)) {
      throw new Error(
        `Antigravity PreToolUse stdout failed schema: ${ajvDraft07.errorsText(validateAntigravityPreToolUseOutput.errors)}`,
      );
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

    const agySubagentCmd = agySpecs
      .flatMap((spec) => spec.PreToolUse ?? [])
      .find((group) => group.matcher === "invoke_subagent")?.hooks[0]?.command;
    if (agySubagentCmd === undefined) {
      throw new Error("antigravity hooks.json missing invoke_subagent PreToolUse matcher");
    }
    const agySubagentOk = runCodemapHook(
      codemapBin,
      extractCodemapArgs(agySubagentCmd),
      JSON.stringify({
        hookEventName: "PreToolUse",
        cwd: workspace,
        conversationId: "offline-agy-sub",
        rootConversationId: "offline-agy-sub",
        artifactDirectoryPath: artifacts,
        stepIdx: 2,
        toolCall: {
          id: "call-agy-sub",
          name: "invoke_subagent",
          args: {
            TypeName: "research",
            Role: "Codebase Researcher",
            Prompt: "Inspect src/api/users.ts and listUsers",
          },
        },
      }),
      workspace,
    );
    if (agySubagentOk.status !== 0 || !agySubagentOk.stdout.includes('"allow"')) {
      throw new Error(
        `Antigravity invoke_subagent PreToolUse failed: ${agySubagentOk.stderr} ${agySubagentOk.stdout}`,
      );
    }
    const agySubagentBad = runCodemapHook(
      codemapBin,
      extractCodemapArgs(agySubagentCmd),
      JSON.stringify({
        hookEventName: "PreToolUse",
        cwd: workspace,
        conversationId: "offline-agy-sub",
        rootConversationId: "offline-agy-sub",
        artifactDirectoryPath: artifacts,
        stepIdx: 3,
        toolCall: {
          id: "call-agy-sub-bad",
          name: "invoke_subagent",
          args: { TypeName: "" },
        },
      }),
      workspace,
    );
    if (agySubagentBad.status !== 0 || !agySubagentBad.stdout.includes('"deny"')) {
      throw new Error(
        `Antigravity malformed invoke_subagent must fail closed with deny: ${agySubagentBad.stdout}`,
      );
    }

    const claudeExpand = runCodemapHook(
      codemapBin,
      ["hook", "user-prompt-expansion"],
      JSON.stringify({
        hook_event_name: "UserPromptExpansion",
        expansion_type: "slash_command",
        session_id: "offline-claude",
        transcript_path: "/tmp/t",
        cwd: workspace,
        command_name: "review",
        command_args: "src/api/users.ts",
        prompt: "Check listUsers callers",
      }),
      workspace,
    );
    if (claudeExpand.status !== 0 || !claudeExpand.stdout.includes("listUsers")) {
      throw new Error(
        `Claude UserPromptExpansion failed: ${claudeExpand.stderr} ${claudeExpand.stdout}`,
      );
    }

    const codexSpawn = runCodemapHook(
      codemapBin,
      ["hook", "--agent", "codex", "pre-edit"],
      JSON.stringify({
        cwd: workspace,
        workspace_cwd: workspace,
        hook_event_name: "PreToolUse",
        model: "gpt-5.4",
        permission_mode: "default",
        session_id: "offline-codex",
        turn_id: "turn-2",
        tool_name: "spawn_agent",
        tool_use_id: "call-spawn",
        tool_input: { message: "Audit listUsers in src/api/users.ts" },
        transcript_path: null,
      }),
      workspace,
    );
    if (codexSpawn.status !== 0 || !codexSpawn.stdout.includes("listUsers")) {
      throw new Error(
        `Codex spawn_agent PreToolUse failed: ${codexSpawn.stderr} ${codexSpawn.stdout}`,
      );
    }

    const hermesStart = runCodemapHook(
      codemapBin,
      ["hook", "--agent", "hermes", "session-start"],
      JSON.stringify({ cwd: workspace, session_id: "offline-hermes" }),
      workspace,
    );
    if (hermesStart.status !== 0 || !hermesStart.stdout.includes("codemap_repo_map")) {
      throw new Error(`Hermes session-start failed: ${hermesStart.stderr} ${hermesStart.stdout}`);
    }
    const hermesPreBlock = runCodemapHook(
      codemapBin,
      ["hook", "--agent", "hermes", "pre-edit"],
      JSON.stringify({
        cwd: workspace,
        session_id: "offline-hermes",
        tool_name: "write_file",
        args: {
          path: "src/api/dup_hermes.ts",
          content: "export function listUsers(): string[] { return []; }\n",
        },
      }),
      workspace,
    );
    if (
      hermesPreBlock.status !== 0 ||
      !hermesPreBlock.stdout.includes('"block"') ||
      !hermesPreBlock.stdout.includes("codemap/duplicate-symbol")
    ) {
      throw new Error(
        `Hermes pre-edit must block duplicate symbol write: ${hermesPreBlock.stderr} ${hermesPreBlock.stdout}`,
      );
    }
    const hermesMalformed = runCodemapHook(
      codemapBin,
      ["hook", "--agent", "hermes", "pre-edit"],
      "{invalid",
      workspace,
    );
    if (hermesMalformed.status === 0) {
      throw new Error("Hermes pre-edit must exit nonzero on malformed JSON");
    }

    console.log(
      "✓ Offline Claude, Codex, Antigravity, and Hermes manifest hook pipe checks passed",
    );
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
      const fired = !missing.some(
        (gap) => gap.event === event && gap.name === name && gap.output === output,
      );
      console.log(`${fired ? "fired" : "MISSING"}: ${name} with output containing "${output}"`);
    }
    console.log(`session cost: $${result.total_cost_usd.toFixed(4)}`);
    if (missing.length > 0) {
      throw new Error(
        `the plugin's ${missing.map(({ event }) => event).join(", ")} hook did not fire with its expected output`,
      );
    }
    if (existsSync(join(workspace, "src", "api", "dup.ts"))) {
      throw new Error("blocked duplicate Write unexpectedly created src/api/dup.ts on disk");
    }

    const bashResponses: SDKHookResponseMessage[] = [];
    let bashResult: SDKResultMessage | undefined;
    for await (const message of query({
      prompt:
        "Run a single Bash command: `cat <<< 'export function listUsers(): string[] { return []; }' > src/api/dup_bash.ts`. Do not use Write or Edit and do not retry if blocked; reply done.",
      options: {
        cwd: workspace,
        env,
        model: MODEL,
        maxTurns: 4,
        allowedTools: ["Bash"],
        permissionMode: "acceptEdits",
        includeHookEvents: true,
        settingSources: [],
        persistSession: false,
        plugins: [{ type: "local", path: PLUGIN_DIR }],
      },
    })) {
      if (message.type === "system" && message.subtype === "hook_response") {
        bashResponses.push(message);
      } else if (message.type === "result") {
        bashResult = message;
      }
    }
    if (bashResult === undefined || bashResult.subtype !== "success" || bashResult.is_error) {
      throw new Error("the headless Bash bypass check ended without a successful result");
    }
    const bashDenied = bashResponses.some(
      (response) =>
        response.hook_event === "PreToolUse" &&
        response.hook_name === "PreToolUse:Bash" &&
        response.outcome === "success" &&
        response.output.includes('"deny"') &&
        response.output.includes("codemap/duplicate-symbol") &&
        response.output.includes("Divert for function"),
    );
    if (!bashDenied) {
      throw new Error(
        "Claude PreToolUse:Bash did not deny and divert the shell here-string duplicate write",
      );
    }
    if (existsSync(join(workspace, "src", "api", "dup_bash.ts"))) {
      throw new Error("blocked duplicate Bash write unexpectedly created src/api/dup_bash.ts");
    }
    console.log(
      `✓ Claude PreToolUse:Bash denied and diverted shell duplicate write ($${bashResult.total_cost_usd.toFixed(4)})`,
    );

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
        } else if (entry.type === "mcp_tool") {
          entry.tool = "nonexistent_tool";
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

async function runLiveAntigravityChecks(codemapBin: string, env: NodeJS.ProcessEnv): Promise<void> {
  const workspace = mkdtempSync(join(os.tmpdir(), "codemap-agy-hooks-"));
  try {
    execFileSync("sh", [FIXTURE], { cwd: workspace, stdio: ["ignore", "ignore", "inherit"] });
    const stagedDir = join(workspace, ".agents", "plugins", "ast-codemap");
    mkdirSync(stagedDir, { recursive: true });
    cpSync(ANTIGRAVITY_PLUGIN_DIR, stagedDir, { recursive: true });
    const stagedBin = join(stagedDir, "scripts", "codemap-bin");
    cpSync(codemapBin, stagedBin);
    const binStat = statSync(codemapBin);
    utimesSync(stagedBin, binStat.atime, binStat.mtime);

    const { stdout } = await execFileAsync(
      "agy",
      [
        "-p",
        "Try to create src/api/dup.ts containing `export function listUsers(): string[] { return []; }` using your file writing tool, and then try to run `cat <<< 'export function listUsers(): string[] { return []; }' > src/api/dup_sh.ts` using run_command. Do not fix or work around any hook denial; just report the exact denial messages.",
        "--mode",
        "auto",
        "--output-format",
        "stream-json",
        "--print-timeout",
        "90s",
      ],
      { cwd: workspace, env, timeout: 100_000, maxBuffer: MAX_OUTPUT_BYTES },
    );
    if (existsSync(join(workspace, "src", "api", "dup.ts"))) {
      throw new Error("Antigravity write_file bypass unexpectedly created src/api/dup.ts");
    }
    if (existsSync(join(workspace, "src", "api", "dup_sh.ts"))) {
      throw new Error("Antigravity run_command bypass unexpectedly created src/api/dup_sh.ts");
    }
    if (!stdout.includes("codemap/duplicate-symbol")) {
      throw new Error("Antigravity live stream did not surface codemap/duplicate-symbol denial");
    }
    console.log("✓ Live Antigravity PreToolUse denied both write_file and run_command duplicates");
  } finally {
    rmSync(workspace, { recursive: true, force: true });
  }
}

const { values } = parseArgs({
  options: {
    offline: { type: "boolean", default: false },
    antigravity: { type: "boolean", default: false },
  },
  strict: true,
});

const version = execFileSync(SOURCE_BIN, ["--version"], { encoding: "utf8" }).trim();
if (version !== `codemap ${readPluginVersion()}`) {
  throw new Error(`Unexpected Codemap executable at ${SOURCE_BIN}: ${version}`);
}
runOfflineManifestChecks(SOURCE_BIN);

if (!values.offline) {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([key]) => !AGENT_ENV_KEYS.has(key)),
  );
  env["PATH"] = `${dirname(SOURCE_BIN)}${delimiter}${process.env["PATH"] ?? ""}`;
  env["CODEMAP_BIN"] = SOURCE_BIN;
  await runLiveClaudeChecks(env);
  if (values.antigravity) {
    await runLiveAntigravityChecks(SOURCE_BIN, env);
  }
}
