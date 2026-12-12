import { existsSync, readFileSync } from "node:fs";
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
import type { ValidateFunction } from "ajv";
import { Diagnostic, DiagnosticSeverity, Range } from "vscode-languageserver-types";
import hookSchema from "../../../schemas/claude-code-hooks.schema.json" with { type: "json" };
import toolSchema from "../../../schemas/claude-code-tools.schema.json" with { type: "json" };
import { ajvDraft07, validateBashToolResponse } from "../../../scripts/validators.mts";

export const PROJECT_ROOT = resolve(import.meta.dirname, "../../..");

const REASON_LIMIT = 10_000;

if (ajvDraft07.getSchema("hooks") === undefined) {
  ajvDraft07.addSchema(hookSchema, "hooks");
}
if (ajvDraft07.getSchema("tools") === undefined) {
  ajvDraft07.addSchema(toolSchema, "tools");
}

export const CODECS = {
  PostToolUse: ajvDraft07.compile<PostToolUseHookInput>({
    $ref: "hooks#/definitions/PostToolUseHookInput",
  }),
  Stop: ajvDraft07.compile<StopHookInput>({ $ref: "hooks#/definitions/StopHookInput" }),
};
const decodeEditInput = ajvDraft07.compile<FileEditInput>({
  $ref: "tools#/definitions/FileEditInput",
});
const decodeWriteInput = ajvDraft07.compile<FileWriteInput>({
  $ref: "tools#/definitions/FileWriteInput",
});
const decodeNotebookInput = ajvDraft07.compile<NotebookEditInput>({
  $ref: "tools#/definitions/NotebookEditInput",
});

function toolPaths(event: PostToolUseHookInput): string[] {
  const input = event.tool_input;
  if (event.tool_name === "Edit" && decodeEditInput(input)) {
    return [input.file_path];
  }
  if (event.tool_name === "Write" && decodeWriteInput(input)) {
    return [input.file_path];
  }
  if (event.tool_name === "NotebookEdit" && decodeNotebookInput(input)) {
    return [input.notebook_path];
  }
  if (event.tool_name !== "Bash" || typeof event.tool_response === "string") {
    return [];
  }
  const response = event.tool_response;
  if (!validateBashToolResponse(response)) {
    throw new Error(
      `the Bash tool_response fails the documented bashEditDiff shape: ${ajvDraft07.errorsText(validateBashToolResponse.errors)}`,
    );
  }
  return response.bashEditDiff?.changedFiles ?? [];
}

export function editedFiles(event: PostToolUseHookInput): string[] {
  return toolPaths(event)
    .map((path) => resolve(event.cwd, path))
    .filter((absolute) => {
      const inProject = relative(PROJECT_ROOT, absolute);
      return (
        inProject !== "" &&
        !inProject.startsWith("..") &&
        !isAbsolute(inProject) &&
        existsSync(absolute)
      );
    });
}

export function readEvent<T>(validate: ValidateFunction<T>): T {
  const input: unknown = JSON.parse(readFileSync(0, "utf8"));
  if (!validate(input)) {
    throw new Error(`the hook input fails its schema: ${ajvDraft07.errorsText(validate.errors)}`);
  }
  return input;
}

export function finding(rule: string, message: string): Diagnostic {
  return Diagnostic.create(Range.create(0, 0, 0, 0), message, DiagnosticSeverity.Error, rule);
}

export interface Action<E> {
  name: string;
  tools: readonly string[];
  runsAfter: readonly string[];
  decides: string;
  href: string;
  findings: (event: E) => Diagnostic[];
}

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

function line(event: string, diagnostic: Diagnostic): string {
  const message =
    typeof diagnostic.message === "string" ? diagnostic.message : diagnostic.message.value;
  return `[${event}/${diagnostic.source ?? "unknown"}#${String(diagnostic.code ?? "unknown")}] ${message}`;
}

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
