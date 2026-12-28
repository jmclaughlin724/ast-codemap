import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { parseArgs } from "node:util";
import { BUILTIN_TOOL_NAMES } from "@anthropic-ai/claude-agent-sdk";
import { format } from "oxfmt";
import { parseDocument, stringify } from "yaml";
import type { AntigravityHooksManifest } from "../../docs/_generated/types/antigravity-hooks-manifest.schema.ts";
import { ajvDraft07, validateAntigravityHooksManifest } from "../../schema-validation.mts";
import { identifier } from "./naming/identifier.mts";
import { PROJECT_ROOT } from "./protocol/event.mts";
import { EVENTS } from "./registry.generated.mts";

const HOOKS_DIR = import.meta.dirname;
const SETTINGS = join(PROJECT_ROOT, ".claude", "settings.json");
const ANTIGRAVITY_HOOKS = join(PROJECT_ROOT, ".agents", "hooks.json");
const ANTIGRAVITY_RUNNER = join(HOOKS_DIR, "antigravity", "index.mts");
const CLAUDE_RULES_DIR = join(PROJECT_ROOT, ".claude", "rules");
const ANTIGRAVITY_RULES_DIR = join(PROJECT_ROOT, ".agents", "rules");
const CLAUDE_SKILLS_DIR = join(PROJECT_ROOT, ".claude", "skills");
const ANTIGRAVITY_SKILLS_DIR = join(PROJECT_ROOT, ".agents", "skills");
const MANUAL_WORKFLOW_PREFIX =
  "Manual workflow — invoke only when explicitly requested by the user. ";
const MAX_GLOB_EXPANSIONS = 1000;
const RULE_DESCRIPTIONS = new Map<string, string>([
  ["rust", "Rust boundaries, generated wire types, storage sync, and workspace lints."],
  ["hooks", "Shipped agent lifecycle hooks and project hook generation."],
  ["docs", "Documentation sources, generated references, and Blume site checks."],
  ["release", "Self-contained plugins, manifest consistency, and release verification."],
]);

const NO_ON_FAILURE = new Set(["Stop", "SubagentStop", "TaskCompleted", "TeammateIdle"]);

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
  const misnamed = actions.filter(
    (action) => !existsSync(join(HOOKS_DIR, event, `${action.name}.mts`)),
  );
  if (misnamed.length > 0) {
    throw new Error(
      `${event}: ${misnamed.map((action) => action.name).join(", ")} must be exported from a file of the same name.`,
    );
  }
  const calls = `[${actions.map((action) => `...run(${identifier(action.name)}, event)`).join(", ")}]`;
  const codec = `validate${event}HookInput`;
  return [
    `import { ${codec} } from "../../../schema-validation.mts";`,
    `import { readEvent, respond, run } from "../protocol/event.mts";`,
    ...actions.map(
      (action) => `import { ${identifier(action.name)} } from "./${action.name}.mts";`,
    ),
    "",
    `const event = readEvent(${codec});`,
    `respond(${JSON.stringify(event)}, ${calls});`,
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
    `await Promise.all([${cases.map(([, name]) => `${identifier(name)}Cases()`).join(", ")}]);`,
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
  const current: unknown = JSON.parse(readFileSync(SETTINGS, "utf8"));
  if (typeof current !== "object" || current === null || Array.isArray(current)) {
    throw new Error(`${SETTINGS} must be a project settings object`);
  }
  return JSON.stringify({ ...current, hooks });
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
  const postActions =
    postToolEntry === undefined ? [] : ordered("PostToolUse", postToolEntry.actions);
  const postCalls = `[${postActions.map((action) => `...run(${identifier(action.name)}, claudeEvent)`).join(", ")}]`;
  return [
    `import { createHash, randomUUID } from "node:crypto";`,
    `import { mkdirSync, readdirSync, readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";`,
    `import { tmpdir } from "node:os";`,
    `import { join } from "node:path";`,
    `import { inspect } from "node:util";`,
    `import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";`,
    `import type {`,
    `  AntigravityPostInvocationOutput,`,
    `  AntigravityPostToolUseOutput,`,
    `} from "../../../schemas/antigravity-hooks.ts";`,
    `import {`,
    `  ajvDraft07,`,
    `  validateAntigravityEditFileArgs,`,
    `  validateAntigravityPostInvocationInput,`,
    `  validateAntigravityPostToolUseInput,`,
    `  validateAntigravityWriteFileArgs,`,
    `} from "../../../schema-validation.mts";`,
    `import { PROJECT_ROOT, formatReason, run } from "../protocol/event.mts";`,
    ...postActions.map(
      (action) => `import { ${identifier(action.name)} } from "../PostToolUse/${action.name}.mts";`,
    ),
    "",
    `function noteDirectory(conversationId: string | undefined): string {`,
    `  if (!conversationId?.trim()) throw new Error("Missing conversationId for hook diagnostics");`,
    `  const dir = join(`,
    `    tmpdir(),`,
    `    "ast-codemap-agy-hooks",`,
    `    createHash("sha256").update(\`\${PROJECT_ROOT}\\0\${conversationId}\`).digest("hex").slice(0, 24),`,
    `  );`,
    `  mkdirSync(dir, { recursive: true, mode: 0o700 });`,
    `  return dir;`,
    `}`,
    "",
    `function readNotes(filePath: string): string[] {`,
    `    const parsed: unknown = JSON.parse(readFileSync(filePath, "utf8"));`,
    `    if (!Array.isArray(parsed)) {`,
    `      throw new Error("Invalid hook diagnostics in " + filePath);`,
    `    }`,
    `    const notes: string[] = [];`,
    `    for (const item of parsed) {`,
    `      if (typeof item !== "string" || item.trim() === "") {`,
    `        throw new Error("Invalid diagnostic in " + filePath);`,
    `      }`,
    `      notes.push(item);`,
    `    }`,
    `    return notes;`,
    `}`,
    "",
    `function queueNote(conversationId: string | undefined, note: string): void {`,
    `  const path = join(noteDirectory(conversationId), randomUUID());`,
    `  writeFileSync(path, JSON.stringify([note]), { encoding: "utf8", mode: 0o600, flag: "wx" });`,
    `  renameSync(path, path + ".json");`,
    `}`,
    "",
    `function writeJson(payload: AntigravityPostToolUseOutput | AntigravityPostInvocationOutput): void {`,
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
    `      queueNote(input.conversationId, formatReason("PostToolUse", findings));`,
    `    }`,
    `  } else {`,
    `    queueNote(input.conversationId, "Invalid arguments for " + input.toolCall.name);`,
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
    `  const dir = noteDirectory(input.conversationId);`,
    `  const files = readdirSync(dir).filter(file => file.endsWith(".json")).map(file => join(dir, file));`,
    `  const notes = files.flatMap(readNotes);`,
    `  if (notes.length === 0) {`,
    `    writeJson({});`,
    `    return;`,
    `  }`,
    `  const output: AntigravityPostInvocationOutput = {`,
    `    injectSteps: [{ systemMessage: { systemMessage: notes.join("\\n\\n") } }],`,
    `  };`,
    `  writeJson(output);`,
    `  for (const file of files) unlinkSync(file);`,
    `}`,
    "",
    `const eventName = process.argv[2];`,
    `try {`,
    `  const input: unknown = JSON.parse(readFileSync(0, "utf8"));`,
    `  if (eventName === "PostToolUse") {`,
    `    handlePostToolUse(input);`,
    `  } else if (eventName === "PostInvocation") {`,
    `    handlePostInvocation(input);`,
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
    },
  };
  if (!validateAntigravityHooksManifest(manifest)) {
    throw new Error(
      `.agents/hooks.json fails its Antigravity schema: ${ajvDraft07.errorsText(validateAntigravityHooksManifest.errors)}`,
    );
  }
  return JSON.stringify(manifest);
}

function expandBraces(pattern: string): string[] {
  let openIdx = -1;
  let closeIdx = -1;
  let depth = 0;
  const choices: string[] = [];
  let choiceStart = -1;
  for (let i = 0; i < pattern.length; i += 1) {
    const ch = pattern[i];
    if (ch === "{") {
      if (depth === 0) {
        openIdx = i;
        choiceStart = i + 1;
      }
      depth += 1;
    } else if (ch === ",") {
      if (depth === 1 && choiceStart >= 0) {
        choices.push(pattern.slice(choiceStart, i));
        choiceStart = i + 1;
      }
    } else if (ch === "}") {
      if (depth === 0) {
        throw new Error(`unbalanced closing brace in glob pattern: ${pattern}`);
      }
      depth -= 1;
      if (depth === 0) {
        if (choiceStart >= 0) {
          choices.push(pattern.slice(choiceStart, i));
        }
        closeIdx = i;
        break;
      }
    }
  }
  if (depth !== 0) {
    throw new Error(`unbalanced opening brace in glob pattern: ${pattern}`);
  }
  if (openIdx < 0 || closeIdx < 0) {
    return [pattern];
  }
  if (choices.length < 2) {
    throw new Error(`invalid brace group in glob pattern: ${pattern}`);
  }
  const prefix = pattern.slice(0, openIdx);
  const suffix = pattern.slice(closeIdx + 1);
  const expanded: string[] = [];
  for (const choice of choices) {
    for (const tail of expandBraces(`${prefix}${choice}${suffix}`)) {
      expanded.push(tail);
      if (expanded.length > MAX_GLOB_EXPANSIONS) {
        throw new Error(`glob brace expansion exceeded ${String(MAX_GLOB_EXPANSIONS)}: ${pattern}`);
      }
    }
  }
  return expanded;
}

function expandAntigravityGlobs(paths: readonly string[]): string {
  const seen = new Set<string>();
  const normalizedList: string[] = [];
  for (const rawPattern of paths) {
    for (const expanded of expandBraces(rawPattern.trim())) {
      let normalized = expanded;
      if (normalized.startsWith("/")) {
        normalized = `**/${normalized.slice(1)}`;
      } else if (normalized.includes("/") && !normalized.startsWith("**/")) {
        normalized = `**/${normalized}`;
      }
      if (!seen.has(normalized)) {
        seen.add(normalized);
        normalizedList.push(normalized);
      }
    }
  }
  return normalizedList.join(", ");
}

function antigravityRuleOutputs(): { path: string; text: string }[] {
  const entries = readdirSync(CLAUDE_RULES_DIR)
    .filter((file) => file.endsWith(".md"))
    .toSorted();
  return entries.map((file) => {
    const stem = file.slice(0, -".md".length);
    const description = RULE_DESCRIPTIONS.get(stem);
    if (description === undefined) {
      throw new Error(`missing Antigravity rule description for .claude/rules/${file}`);
    }
    const source = readFileSync(join(CLAUDE_RULES_DIR, file), "utf8");
    const prefix = "---\n";
    if (!source.startsWith(prefix)) {
      throw new Error(`.claude/rules/${file} must start with YAML frontmatter`);
    }
    const end = source.indexOf("\n---\n", prefix.length);
    if (end === -1) {
      throw new Error(`.claude/rules/${file} is missing a closing frontmatter fence`);
    }
    const parsed: unknown = parseDocument(source.slice(prefix.length, end)).toJS();
    if (typeof parsed !== "object" || parsed === null || !("paths" in parsed)) {
      throw new Error(`.claude/rules/${file} frontmatter must define paths`);
    }
    const rawPaths = parsed.paths;
    if (!Array.isArray(rawPaths) || rawPaths.length === 0) {
      throw new Error(`.claude/rules/${file} frontmatter paths must be a non-empty list`);
    }
    const globs: string[] = [];
    for (const item of rawPaths) {
      if (typeof item !== "string" || item.length === 0) {
        throw new Error(`.claude/rules/${file} frontmatter paths must be non-empty strings`);
      }
      globs.push(item);
    }
    const body = source
      .slice(end + "\n---\n".length)
      .replaceAll("](../hooks/", "](../../.claude/hooks/");
    const header = stringify(
      {
        trigger: "glob",
        description,
        globs: expandAntigravityGlobs(globs),
      },
      { lineWidth: 0 },
    ).trimEnd();
    return {
      path: join(ANTIGRAVITY_RULES_DIR, file),
      text: `---\n${header}\n---\n${body}`,
    };
  });
}

function antigravitySkillOutputs(): { path: string; text: string }[] {
  const dirs = readdirSync(CLAUDE_SKILLS_DIR, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .toSorted();
  const outputs: { path: string; text: string }[] = [];
  for (const name of dirs) {
    const sourcePath = join(CLAUDE_SKILLS_DIR, name, "SKILL.md");
    const source = readFileSync(sourcePath, "utf8");
    const prefix = "---\n";
    if (!source.startsWith(prefix)) {
      throw new Error(`.claude/skills/${name}/SKILL.md must start with YAML frontmatter`);
    }
    const end = source.indexOf("\n---\n", prefix.length);
    if (end === -1) {
      throw new Error(`.claude/skills/${name}/SKILL.md is missing a closing frontmatter fence`);
    }
    const parsed: unknown = parseDocument(source.slice(prefix.length, end)).toJS();
    if (
      typeof parsed !== "object" ||
      parsed === null ||
      !("name" in parsed) ||
      typeof parsed.name !== "string" ||
      !("description" in parsed) ||
      typeof parsed.description !== "string"
    ) {
      throw new Error(
        `.claude/skills/${name}/SKILL.md frontmatter must define name and description`,
      );
    }
    const manual =
      "disable-model-invocation" in parsed && parsed["disable-model-invocation"] === true;
    const description = manual
      ? `${MANUAL_WORKFLOW_PREFIX}${parsed.description}`
      : parsed.description;
    const header = stringify({ name: parsed.name, description }, { lineWidth: 0 }).trimEnd();
    const body = source.slice(end + "\n---\n".length);
    outputs.push({
      path: join(ANTIGRAVITY_SKILLS_DIR, name, "SKILL.md"),
      text: `---\n${header}\n---\n${body}`,
    });
    if (manual) {
      outputs.push({
        path: join(ANTIGRAVITY_SKILLS_DIR, name, "agents", "openai.yaml"),
        text: `${stringify({ policy: { allow_implicit_invocation: false } }, { lineWidth: 0 }).trimEnd()}\n`,
      });
    }
  }
  return outputs;
}

const outputs = [
  ...EVENTS.map(({ event, actions }) => ({
    path: join(HOOKS_DIR, event, "index.mts"),
    text: runnerText(event, ordered(event, actions)),
  })),
  { path: ANTIGRAVITY_RUNNER, text: antigravityRunnerText() },
  { path: ANTIGRAVITY_HOOKS, text: antigravityHooksText() },
  ...antigravityRuleOutputs(),
  ...antigravitySkillOutputs(),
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
