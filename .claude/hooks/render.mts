import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { parseArgs } from "node:util";
import { BUILTIN_TOOL_NAMES } from "@anthropic-ai/claude-agent-sdk";
import { format } from "oxfmt";
import type { AntigravityHooksManifest } from "../../docs/_generated/types/antigravity-hooks-manifest.schema.ts";
import { ajvDraft07, validateAntigravityHooksManifest } from "../../scripts/validators.mts";
import { identifier } from "./naming/identifier.mts";
import { CODECS, PROJECT_ROOT } from "./protocol/event.mts";
import { EVENTS } from "./registry.generated.mts";

const HOOKS_DIR = import.meta.dirname;
const SETTINGS = join(PROJECT_ROOT, ".claude", "settings.json");
const ANTIGRAVITY_HOOKS = join(PROJECT_ROOT, ".agents", "hooks.json");
const ANTIGRAVITY_RUNNER = join(HOOKS_DIR, "antigravity", "index.mts");

const NO_ON_FAILURE = new Set(["Stop", "SubagentStop", "TaskCompleted", "TeammateIdle"]);

const STOP_EVENTS = new Set(["Stop", "SubagentStop"]);

const TOOL_EVENT_TIMEOUT = 60;
const POST_INVOCATION_TIMEOUT = 15;
const OTHER_EVENT_TIMEOUT = 300;
const ANTIGRAVITY_EDIT_MATCHERS: readonly string[] = ["edit_file", "write_file"];

const { values } = parseArgs({
  options: {
    check: { type: "boolean", default: false },
    "write-settings": { type: "boolean", default: false },
  },
  strict: true,
});

interface RegisteredAction {
  name: string;
  tools: readonly string[];
  runsAfter: readonly string[];
  decides: string;
}

function ordered(event: string, actions: RegisteredAction[]): RegisteredAction[] {
  const names = new Set(actions.map((action) => action.name));
  for (const action of actions) {
    const missing = action.runsAfter.filter((after) => !names.has(after));
    if (missing.length > 0) {
      throw new Error(
        `${event}/${action.name} runs after ${missing.join(", ")}, which ${event} does not have.`,
      );
    }
  }
  const order: RegisteredAction[] = [];
  const left = actions.toSorted((a, b) => a.name.localeCompare(b.name));
  while (left.length > 0) {
    const next = left.findIndex((action) =>
      action.runsAfter.every((after) => order.some((placed) => placed.name === after)),
    );
    if (next === -1) {
      throw new Error(
        `${event}: the runsAfter of ${left.map((action) => action.name).join(", ")} form a cycle.`,
      );
    }
    order.push(...left.splice(next, 1));
  }
  return order;
}

function matcher(event: string, actions: RegisteredAction[]): string[] {
  const declaring = actions.filter((action) => action.tools.length > 0);
  if (declaring.length > 0 && declaring.length < actions.length) {
    throw new Error(
      `${event}: some actions declare tools and others do not, so no one matcher fits them all.`,
    );
  }
  const tools = [...new Set(actions.flatMap((action) => action.tools))];
  const unknown = tools.filter((tool) => !BUILTIN_TOOL_NAMES.some((known) => known === tool));
  if (unknown.length > 0) {
    throw new Error(`${event}: ${unknown.join(", ")} is not in the SDK's BUILTIN_TOOL_NAMES.`);
  }
  return tools;
}

function runnerText(event: string, actions: RegisteredAction[]): string {
  if (!Object.hasOwn(CODECS, event)) {
    throw new Error(`${event}: protocol/event.mts has no codec for this event in CODECS.`);
  }
  const misnamed = actions.filter(
    (action) => !existsSync(join(HOOKS_DIR, event, `${action.name}.mts`)),
  );
  if (misnamed.length > 0) {
    throw new Error(
      `${event}: ${misnamed.map((action) => action.name).join(", ")} must be exported from a file of the same name.`,
    );
  }
  const calls = `[${actions.map((action) => `...run(${identifier(action.name)}, event)`).join(", ")}]`;
  const respond = `respond(${JSON.stringify(event)}, ${calls});`;
  return [
    `import { CODECS, readEvent, respond, run } from "../protocol/event.mts";`,
    ...actions.map(
      (action) => `import { ${identifier(action.name)} } from "./${action.name}.mts";`,
    ),
    "",
    `const event = readEvent(CODECS.${event});`,
    ...(STOP_EVENTS.has(event) ? ["if (!event.stop_hook_active) {", respond, "}"] : [respond]),
    "",
  ].join("\n");
}

function caseFiles(): [string, string][] {
  const fromEvents = EVENTS.flatMap(({ event }) =>
    readdirSync(join(HOOKS_DIR, event))
      .filter((file) => file.endsWith(".cases.mts"))
      .toSorted()
      .map((file): [string, string] => [event, file.slice(0, -".cases.mts".length)]),
  );
  const antigravityDir = join(HOOKS_DIR, "antigravity");
  const fromAntigravity = existsSync(antigravityDir)
    ? readdirSync(antigravityDir)
        .filter((file) => file.endsWith(".cases.mts"))
        .toSorted()
        .map((file): [string, string] => ["antigravity", file.slice(0, -".cases.mts".length)])
    : [];
  return [...fromEvents, ...fromAntigravity];
}

function casesText(): string {
  const cases = caseFiles();
  return [
    ...cases.map(
      ([event, name]) => `import { ${identifier(name)}Cases } from "./${event}/${name}.cases.mts";`,
    ),
    "",
    ...cases.map(([, name]) => `await ${identifier(name)}Cases();`),
    "",
  ].join("\n");
}

function tableText(): string {
  const rows = EVENTS.flatMap(({ event, actions }) =>
    ordered(event, actions).map(
      (action) =>
        `| \`${event}\` | \`${action.name}\` | ${action.tools.length > 0 ? action.tools.map((tool) => `\`${tool}\``).join(", ") : "every occurrence"} | ${action.decides} |`,
    ),
  );
  return [
    "<!-- Generated by .claude/hooks/generate.mts from each action's `decides`. Do not edit. -->",
    "",
    "| Event | Action | Runs on | Decides |",
    "| --- | --- | --- | --- |",
    ...rows,
    "",
  ].join("\n");
}

function settingsText(): string {
  const hooks = Object.fromEntries(
    EVENTS.map(({ event, actions }) => {
      const tools = matcher(event, actions);
      const handler = {
        type: "command",
        command: "node",
        args: [`\${CLAUDE_PROJECT_DIR}/.claude/hooks/${event}/index.mts`],
        timeout: tools.length > 0 ? TOOL_EVENT_TIMEOUT : OTHER_EVENT_TIMEOUT,
        ...(NO_ON_FAILURE.has(event) ? {} : { onFailure: "block" }),
      };
      return [
        event,
        [{ ...(tools.length > 0 ? { matcher: tools.join("|") } : {}), hooks: [handler] }],
      ];
    }),
  );
  return JSON.stringify({ hooks });
}

async function formatted(file: string, text: string): Promise<string> {
  const result = await format(file, text);
  if (result.errors.length > 0) {
    throw new Error(`oxfmt could not format ${file}: ${JSON.stringify(result.errors)}`);
  }
  return result.code;
}

function antigravityRunnerText(): string {
  const postToolEntry = EVENTS.find(({ event }) => event === "PostToolUse");
  const stopEntry = EVENTS.find(({ event }) => event === "Stop");
  const postActions =
    postToolEntry === undefined ? [] : ordered("PostToolUse", postToolEntry.actions);
  const stopActions = stopEntry === undefined ? [] : ordered("Stop", stopEntry.actions);
  const postCalls = `[${postActions.map((action) => `...run(${identifier(action.name)}, claudeEvent)`).join(", ")}]`;
  const stopCalls = `[${stopActions.map((action) => `...run(${identifier(action.name)}, claudeEvent)`).join(", ")}]`;
  return [
    `import { createHash } from "node:crypto";`,
    `import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";`,
    `import { tmpdir } from "node:os";`,
    `import { join } from "node:path";`,
    `import { inspect } from "node:util";`,
    `import type { PostToolUseHookInput, StopHookInput } from "@anthropic-ai/claude-agent-sdk";`,
    `import type {`,
    `  AntigravityPostInvocationOutput,`,
    `  AntigravityPostToolUseOutput,`,
    `  AntigravityStopOutput,`,
    `} from "../../../schemas/antigravity-hooks.ts";`,
    `import {`,
    `  ajvDraft07,`,
    `  validateAntigravityEditFileArgs,`,
    `  validateAntigravityPostInvocationInput,`,
    `  validateAntigravityPostToolUseInput,`,
    `  validateAntigravityStopInput,`,
    `  validateAntigravityWriteFileArgs,`,
    `} from "../../../scripts/validators.mts";`,
    `import { PROJECT_ROOT, formatReason, run } from "../protocol/event.mts";`,
    ...postActions.map(
      (action) => `import { ${identifier(action.name)} } from "../PostToolUse/${action.name}.mts";`,
    ),
    ...stopActions.map(
      (action) => `import { ${identifier(action.name)} } from "../Stop/${action.name}.mts";`,
    ),
    "",
    `function notePath(conversationId: string): string {`,
    `  const dir = join(`,
    `    tmpdir(),`,
    `    "ast-codemap-agy-hooks",`,
    `    createHash("sha256").update(\`\${PROJECT_ROOT}\\0\${conversationId}\`).digest("hex").slice(0, 24),`,
    `  );`,
    `  mkdirSync(dir, { recursive: true, mode: 0o700 });`,
    `  return join(dir, "notes.json");`,
    `}`,
    "",
    `function readNotes(filePath: string): string[] {`,
    `  if (!existsSync(filePath)) {`,
    `    return [];`,
    `  }`,
    `  try {`,
    `    const parsed: unknown = JSON.parse(readFileSync(filePath, "utf8"));`,
    `    if (!Array.isArray(parsed)) {`,
    `      return [];`,
    `    }`,
    `    const notes: string[] = [];`,
    `    for (const item of parsed) {`,
    `      if (typeof item === "string") {`,
    `        notes.push(item);`,
    `      }`,
    `    }`,
    `    return notes;`,
    `  } catch {`,
    `    return [];`,
    `  }`,
    `}`,
    "",
    `function queueNote(conversationId: string, note: string): void {`,
    `  const filePath = notePath(conversationId);`,
    `  const notes = [...readNotes(filePath), note];`,
    `  writeFileSync(filePath, JSON.stringify(notes), { encoding: "utf8", mode: 0o600 });`,
    `}`,
    "",
    `function drainNotes(conversationId: string): string[] {`,
    `  const filePath = notePath(conversationId);`,
    `  const notes = readNotes(filePath);`,
    `  rmSync(filePath, { force: true });`,
    `  return notes;`,
    `}`,
    "",
    `function writeJson(payload: AntigravityPostToolUseOutput | AntigravityPostInvocationOutput | AntigravityStopOutput): void {`,
    `  process.stdout.write(\`\${JSON.stringify(payload)}\\n\`);`,
    `}`,
    "",
    `function handlePostToolUse(input: unknown): void {`,
    `  if (!validateAntigravityPostToolUseInput(input)) {`,
    `    process.stderr.write(`,
    `      \`antigravity PostToolUse input failed schema: \${ajvDraft07.errorsText(validateAntigravityPostToolUseInput.errors)}\\n\`,`,
    `    );`,
    `    writeJson({});`,
    `    return;`,
    `  }`,
    `  let claudeEvent: PostToolUseHookInput | undefined;`,
    `  if (input.toolCall.name === "edit_file" && validateAntigravityEditFileArgs(input.toolCall.args)) {`,
    `    claudeEvent = {`,
    `      session_id: input.conversationId ?? "antigravity",`,
    `      transcript_path: input.transcriptPath ?? "/dev/null",`,
    `      cwd: input.cwd,`,
    `      hook_event_name: "PostToolUse",`,
    `      tool_name: "Edit",`,
    `      tool_input: { file_path: input.toolCall.args.Path, old_string: "", new_string: "" },`,
    `      tool_response: {},`,
    `      tool_use_id: input.toolCall.id,`,
    `    };`,
    `  } else if (input.toolCall.name === "write_file" && validateAntigravityWriteFileArgs(input.toolCall.args)) {`,
    `    claudeEvent = {`,
    `      session_id: input.conversationId ?? "antigravity",`,
    `      transcript_path: input.transcriptPath ?? "/dev/null",`,
    `      cwd: input.cwd,`,
    `      hook_event_name: "PostToolUse",`,
    `      tool_name: "Write",`,
    `      tool_input: { file_path: input.toolCall.args.Path, content: input.toolCall.args.Content },`,
    `      tool_response: {},`,
    `      tool_use_id: input.toolCall.id,`,
    `    };`,
    `  }`,
    `  if (claudeEvent !== undefined) {`,
    `    const findings = ${postCalls};`,
    `    if (findings.length > 0) {`,
    `      queueNote(input.conversationId ?? "antigravity", formatReason("PostToolUse", findings));`,
    `    }`,
    `  }`,
    `  writeJson({});`,
    `}`,
    "",
    `function handlePostInvocation(input: unknown): void {`,
    `  if (!validateAntigravityPostInvocationInput(input)) {`,
    `    const output: AntigravityPostInvocationOutput = {`,
    `      injectSteps: [`,
    `        {`,
    `          systemMessage: {`,
    `            systemMessage: \`[PostInvocation/antigravity#schema] \${ajvDraft07.errorsText(validateAntigravityPostInvocationInput.errors)}\`,`,
    `          },`,
    `        },`,
    `      ],`,
    `    };`,
    `    writeJson(output);`,
    `    return;`,
    `  }`,
    `  const notes = drainNotes(input.conversationId ?? "antigravity");`,
    `  if (notes.length === 0) {`,
    `    writeJson({});`,
    `    return;`,
    `  }`,
    `  const output: AntigravityPostInvocationOutput = {`,
    `    injectSteps: [{ systemMessage: { systemMessage: notes.join("\\n\\n") } }],`,
    `  };`,
    `  writeJson(output);`,
    `}`,
    "",
    `function handleStop(input: unknown): void {`,
    `  if (!validateAntigravityStopInput(input)) {`,
    `    const output: AntigravityStopOutput = {`,
    `      decision: "continue",`,
    `      reason: \`[Stop/antigravity#schema] \${ajvDraft07.errorsText(validateAntigravityStopInput.errors)}\`,`,
    `    };`,
    `    writeJson(output);`,
    `    return;`,
    `  }`,
    `  if (input.continuationActive === true) {`,
    `    writeJson({});`,
    `    return;`,
    `  }`,
    `  const claudeEvent: StopHookInput = {`,
    `    session_id: input.conversationId ?? "antigravity",`,
    `    transcript_path: input.transcriptPath ?? "/dev/null",`,
    `    cwd: input.cwd,`,
    `    hook_event_name: "Stop",`,
    `    stop_hook_active: false,`,
    `  };`,
    `  const findings = ${stopCalls};`,
    `  if (findings.length === 0) {`,
    `    writeJson({});`,
    `    return;`,
    `  }`,
    `  const output: AntigravityStopOutput = {`,
    `    decision: "continue",`,
    `    reason: formatReason("Stop", findings),`,
    `  };`,
    `  writeJson(output);`,
    `}`,
    "",
    `const eventName = process.argv[2];`,
    `try {`,
    `  const input: unknown = JSON.parse(readFileSync(0, "utf8"));`,
    `  if (eventName === "PostToolUse") {`,
    `    handlePostToolUse(input);`,
    `  } else if (eventName === "PostInvocation") {`,
    `    handlePostInvocation(input);`,
    `  } else if (eventName === "Stop") {`,
    `    handleStop(input);`,
    `  } else {`,
    `    process.stderr.write(\`antigravity hook received unknown event: \${String(eventName)}\\n\`);`,
    `    writeJson({});`,
    `  }`,
    `} catch (error) {`,
    `  const detail = inspect(error);`,
    `  if (eventName === "PostInvocation") {`,
    `    writeJson({`,
    `      injectSteps: [{ systemMessage: { systemMessage: \`[PostInvocation/antigravity#crashed] \${detail}\` } }],`,
    `    });`,
    `  } else if (eventName === "Stop") {`,
    `    writeJson({`,
    `      decision: "continue",`,
    `      reason: \`[Stop/antigravity#crashed] \${detail}\`,`,
    `    });`,
    `  } else {`,
    `    process.stderr.write(\`antigravity hook error: \${detail}\\n\`);`,
    `    writeJson({});`,
    `  }`,
    `}`,
    "",
  ].join("\n");
}

function antigravityHooksText(): string {
  const manifest: AntigravityHooksManifest = {
    "ast-codemap-repo": {
      PostToolUse: ANTIGRAVITY_EDIT_MATCHERS.map((tool) => ({
        matcher: tool,
        hooks: [
          {
            type: "command",
            command: "node ../.claude/hooks/antigravity/index.mts PostToolUse",
            timeout: TOOL_EVENT_TIMEOUT,
          },
        ],
      })),
      PostInvocation: [
        {
          type: "command",
          command: "node ../.claude/hooks/antigravity/index.mts PostInvocation",
          timeout: POST_INVOCATION_TIMEOUT,
        },
      ],
      Stop: [
        {
          type: "command",
          command: "node ../.claude/hooks/antigravity/index.mts Stop",
          timeout: OTHER_EVENT_TIMEOUT,
        },
      ],
    },
  };
  if (!validateAntigravityHooksManifest(manifest)) {
    throw new Error(
      `.agents/hooks.json fails its Antigravity schema: ${ajvDraft07.errorsText(validateAntigravityHooksManifest.errors)}`,
    );
  }
  return JSON.stringify(manifest);
}

const outputs = [
  ...EVENTS.map(({ event, actions }) => ({
    path: join(HOOKS_DIR, event, "index.mts"),
    text: runnerText(event, ordered(event, actions)),
  })),
  { path: ANTIGRAVITY_RUNNER, text: antigravityRunnerText() },
  { path: ANTIGRAVITY_HOOKS, text: antigravityHooksText() },
  { path: join(HOOKS_DIR, "cases.generated.mts"), text: casesText() },
  { path: join(HOOKS_DIR, "ACTIONS.generated.md"), text: tableText() },
];
const settings = { path: SETTINGS, text: await formatted(SETTINGS, settingsText()) };
const files = [
  ...(await Promise.all(
    outputs.map(async ({ path, text }) => ({ path, text: await formatted(path, text) })),
  )),
  settings,
];

const stale = files.filter(
  ({ path, text }) => !existsSync(path) || readFileSync(path, "utf8") !== text,
);
if (values.check) {
  for (const { path } of stale) {
    const remedy =
      path === SETTINGS
        ? "the user runs `npm run hooks:generate -- --write-settings`, because only the user changes .claude/settings.json"
        : "run `npm run hooks:generate`";
    process.stderr.write(`${path} differs from what the hook actions generate; ${remedy}.\n`);
  }
  if (stale.length > 0) {
    process.exit(1);
  }
} else {
  for (const { path, text } of stale) {
    if (path === SETTINGS && !values["write-settings"]) {
      process.stderr.write(
        `${path} differs; the user writes it with \`npm run hooks:generate -- --write-settings\`.\n`,
      );
      continue;
    }
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text, "utf8");
    process.stdout.write(`wrote ${path}\n`);
  }
}
