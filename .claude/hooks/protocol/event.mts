import { existsSync, readFileSync, realpathSync } from "node:fs";
import { isAbsolute, relative, resolve, sep } from "node:path";
import { inspect } from "node:util";
import type { PostToolUseHookInput, SyncHookJSONOutput } from "@anthropic-ai/claude-agent-sdk";
import type { ValidateFunction } from "ajv";
import { Diagnostic, DiagnosticSeverity, Range } from "vscode-languageserver-types";
import {
  ajvDraft07,
  validateBashToolResponse,
  validateFileEditInput,
  validateFileWriteInput,
  validateNotebookEditInput,
  validatePostToolUseHookInput,
  validateStopHookInput,
} from "../../../scripts/validators.mts";

export const PROJECT_ROOT = resolve(import.meta.dirname, "../../..");
const REAL_PROJECT_ROOT = realpathSync(PROJECT_ROOT);

const REASON_LIMIT = 10_000;

export const CODECS = {
  PostToolUse: validatePostToolUseHookInput,
  Stop: validateStopHookInput,
};

function toolPaths(event: PostToolUseHookInput): string[] {
  const input = event.tool_input;
  if (event.tool_name === "Edit" && validateFileEditInput(input)) {
    return [input.file_path];
  }
  if (event.tool_name === "Write" && validateFileWriteInput(input)) {
    return [input.file_path];
  }
  if (event.tool_name === "NotebookEdit" && validateNotebookEditInput(input)) {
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
  const results: string[] = [];
  for (const rawPath of toolPaths(event)) {
    const absolute = resolve(event.cwd, rawPath);
    if (!existsSync(absolute)) {
      continue;
    }
    const real = realpathSync(absolute);
    const inProject = relative(REAL_PROJECT_ROOT, real);
    if (
      inProject !== "" &&
      inProject !== ".." &&
      !inProject.startsWith(`..${sep}`) &&
      !isAbsolute(inProject)
    ) {
      results.push(real);
    }
  }
  return results;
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

export function formatReason(event: "PostToolUse" | "Stop", findings: Diagnostic[]): string {
  const text = findings.map((diagnostic) => line(event, diagnostic)).join("\n\n");
  const cut = "\n… (cut at 10,000 characters; run the command to see the rest)";
  return text.length > REASON_LIMIT ? `${text.slice(0, REASON_LIMIT - cut.length)}${cut}` : text;
}

export function respond(event: "PostToolUse" | "Stop", findings: Diagnostic[]): void {
  if (findings.length === 0) {
    return;
  }
  const output: SyncHookJSONOutput = { decision: "block", reason: formatReason(event, findings) };
  process.stdout.write(`${JSON.stringify(output)}\n`);
}
