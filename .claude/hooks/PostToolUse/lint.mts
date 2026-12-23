import { extname } from "node:path";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import type { Diagnostic } from "vscode-languageserver-types";
import { runCommand } from "../commands/process.mts";
import { editedFiles, finding } from "../protocol/event.mts";
import type { Action } from "../protocol/event.mts";

const LINT_EXTENSIONS = new Set([
  ".js",
  ".mjs",
  ".cjs",
  ".jsx",
  ".ts",
  ".mts",
  ".cts",
  ".tsx",
  ".astro",
]);
const RUFF_EXTENSIONS = new Set([".py", ".pyi"]);

function oxlintFindings(files: string[]): Diagnostic[] {
  if (files.length === 0) {
    return [];
  }
  const result = runCommand([
    "npm",
    "run",
    "--silent",
    "lint",
    "--",
    "--fix",
    "--no-error-on-unmatched-pattern",
    ...files,
  ]);
  if (result.status === 0) {
    return [];
  }
  return [
    finding(
      "oxlint",
      `\`npm run lint -- --fix ${files.join(" ")}\` left findings:\n${result.output}`,
    ),
  ];
}

function ruffFindings(files: string[]): Diagnostic[] {
  if (files.length === 0) {
    return [];
  }
  const result = runCommand(["npm", "run", "--silent", "check:ruff", "--", ...files]);
  if (result.status === 0) {
    return [];
  }
  return [
    finding(
      "ruff",
      `\`npm run check:ruff -- ${files.join(" ")}\` left findings:\n${result.output}`,
    ),
  ];
}

function findings(event: PostToolUseHookInput): Diagnostic[] {
  const files = editedFiles(event);
  return [
    ...oxlintFindings(files.filter((file) => LINT_EXTENSIONS.has(extname(file)))),
    ...ruffFindings(files.filter((file) => RUFF_EXTENSIONS.has(extname(file)))),
  ];
}

export const lint: Action<PostToolUseHookInput> = {
  name: "lint",
  tools: ["Bash", "Edit", "Write", "NotebookEdit"],
  runsAfter: [],
  decides:
    "Runs the repository's `lint` script with `--fix` on edited JavaScript, TypeScript, JSX, TSX, and Astro files, and its `check:ruff` script on edited Python files (or those listed in `tool_response.bashEditDiff.changedFiles`), skipping other files such as `.rs`, and reports what each run left.",
  href: import.meta.url,
  findings,
};
