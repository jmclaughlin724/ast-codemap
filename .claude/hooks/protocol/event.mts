/**
 * The event protocol of this repository's Claude Code hooks: each event's codec, the file an edit
 * tool wrote, the call of one action, and the one place findings become hook JSON
 * (code.claude.com/docs/en/hooks, "PostToolUse decision control" and "Stop decision control").
 *
 * The codecs bind `schemas/claude-code-hooks.schema.json` and `schemas/claude-code-tools.schema.json`,
 * which `npm --prefix schemas run generate` writes from the pinned SDK, to the SDK's own types. They
 * are bound here instead of in `scripts/validators.mts` because a hook compiles its schemas on
 * every call, and that module compiles every schema of the repository (0.17 s against 0.06 s).
 */

import { readFileSync } from "node:fs";
import { isAbsolute, relative, resolve } from "node:path";
import { inspect } from "node:util";
import type {
  PostToolUseHookInput,
  StopHookInput,
  SyncHookJSONOutput,
} from "@anthropic-ai/claude-agent-sdk";
import type {
  FileEditInput,
  FileWriteInput,
  NotebookEditInput,
} from "@anthropic-ai/claude-agent-sdk/sdk-tools";
import { Ajv } from "ajv";
import type { ValidateFunction } from "ajv";
import { Diagnostic, DiagnosticSeverity, Range } from "vscode-languageserver-types";
import hookSchema from "../../../schemas/claude-code-hooks.schema.json" with { type: "json" };
import toolSchema from "../../../schemas/claude-code-tools.schema.json" with { type: "json" };

/** The repository root: this module sits in `<root>/.claude/hooks/protocol/`. */
export const PROJECT_ROOT = resolve(import.meta.dirname, "../../..");

/** Claude Code's limit for the text a hook adds to the conversation (hooks.md, "Add context for Claude"). */
const REASON_LIMIT = 10_000;

const ajv = new Ajv({ allErrors: true, keywords: ["example"] });
ajv.addSchema(hookSchema, "hooks");
ajv.addSchema(toolSchema, "tools");

/** The codec of each event this folder has a runner for, keyed by the event's name. */
export const CODECS = {
  PostToolUse: ajv.compile<PostToolUseHookInput>({
    $ref: "hooks#/definitions/PostToolUseHookInput",
  }),
  Stop: ajv.compile<StopHookInput>({ $ref: "hooks#/definitions/StopHookInput" }),
};
const decodeEditInput = ajv.compile<FileEditInput>({ $ref: "tools#/definitions/FileEditInput" });
const decodeWriteInput = ajv.compile<FileWriteInput>({ $ref: "tools#/definitions/FileWriteInput" });
const decodeNotebookInput = ajv.compile<NotebookEditInput>({
  $ref: "tools#/definitions/NotebookEditInput",
});

/** The event on stdin, decoded by `validate`; malformed input throws with the schema's message. */
export function readEvent<T>(validate: ValidateFunction<T>): T {
  const input: unknown = JSON.parse(readFileSync(0, "utf8"));
  if (!validate(input)) {
    throw new Error(`the hook input fails its schema: ${ajv.errorsText(validate.errors)}`);
  }
  return input;
}

/**
 * The absolute path an edit tool wrote, when it lies inside the project: `file_path` of `Edit` and
 * `Write`, `notebook_path` of `NotebookEdit`. A path outside the project is not this project's to
 * check, and another tool names no file.
 */
export function editedFile(event: PostToolUseHookInput): string | undefined {
  const input = event.tool_input;
  let path: string | undefined;
  if (event.tool_name === "Edit" && decodeEditInput(input)) {
    path = input.file_path;
  } else if (event.tool_name === "Write" && decodeWriteInput(input)) {
    path = input.file_path;
  } else if (event.tool_name === "NotebookEdit" && decodeNotebookInput(input)) {
    path = input.notebook_path;
  }
  if (path === undefined) {
    return undefined;
  }
  const absolute = resolve(event.cwd, path);
  const inProject = relative(PROJECT_ROOT, absolute);
  return inProject === "" || inProject.startsWith("..") || isAbsolute(inProject)
    ? undefined
    : absolute;
}

/** A finding at the start of the file, its `code` the rule id; the runner sets `source`. */
export function finding(rule: string, message: string): Diagnostic {
  return Diagnostic.create(Range.create(0, 0, 0, 0), message, DiagnosticSeverity.Error, rule);
}

/**
 * What an action module exports, as one object named after the action and its file: what the
 * generator reads to register and order it, and the function the runner calls.
 */
export interface Action<E> {
  /** The action's name, which is also its file name and its export. */
  name: string;
  /** The tools whose calls run it; their union is the event's matcher. Empty on a tool-less event. */
  tools: readonly string[];
  /** The actions of the same event it runs after. */
  runsAfter: readonly string[];
  /** One sentence that says what it decides, for the generated action table. */
  decides: string;
  /** The module's URL, which each finding links to. */
  href: string;
  findings: (event: E) => Diagnostic[];
}

/**
 * The findings of one action, each with `source` set to the action and `codeDescription` to its
 * module. An action that throws becomes one `crashed` finding, so the other actions still report.
 */
export function run<E>(action: Action<E>, event: E): Diagnostic[] {
  let found: Diagnostic[];
  try {
    found = action.findings(event);
  } catch (error) {
    found = [finding("crashed", inspect(error))];
  }
  for (const diagnostic of found) {
    diagnostic.source = action.name;
    diagnostic.codeDescription = { href: action.href };
  }
  return found;
}

/** The text of one finding: `[<event>/<action>#<rule>]`, then its message. */
function line(event: string, diagnostic: Diagnostic): string {
  const message =
    typeof diagnostic.message === "string" ? diagnostic.message : diagnostic.message.value;
  return `[${event}/${diagnostic.source ?? "unknown"}#${String(diagnostic.code ?? "unknown")}] ${message}`;
}

/**
 * Prints the hook JSON for `findings`: nothing when there are none, otherwise `decision: "block"`
 * with every finding in `reason`, cut to Claude Code's 10,000-character limit. On `PostToolUse` the
 * reason appears beside the tool result; on `Stop` it sends Claude back to fix it.
 */
export function respond(event: "PostToolUse" | "Stop", findings: Diagnostic[]): void {
  if (findings.length === 0) {
    return;
  }
  const text = findings.map((diagnostic) => line(event, diagnostic)).join("\n\n");
  const cut = "\n… (cut at 10,000 characters; run the command to see the rest)";
  const reason =
    text.length > REASON_LIMIT ? `${text.slice(0, REASON_LIMIT - cut.length)}${cut}` : text;
  const output: SyncHookJSONOutput = { decision: "block", reason };
  process.stdout.write(`${JSON.stringify(output)}\n`);
}
