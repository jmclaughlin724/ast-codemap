import { extname } from "node:path";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import type { Diagnostic } from "vscode-languageserver-types";
import { runCommand } from "../commands/process.mts";
import { editedFiles, finding } from "../protocol/event.mts";
import type { Action } from "../protocol/event.mts";

const RUFF_EXTENSIONS = new Set([".py", ".pyi"]);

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
  return ruffFindings(editedFiles(event).filter((file) => RUFF_EXTENSIONS.has(extname(file))));
}

export const lint: Action<PostToolUseHookInput> = {
  name: "lint",
  tools: ["Bash", "Edit", "Write", "NotebookEdit"],
  runsAfter: [],
  decides:
    "Runs the repository's `check:ruff` script on edited Python files, or those listed in `tool_response.bashEditDiff.changedFiles`, and reports what it left. The Oxcgen plugin lints JavaScript, TypeScript and Astro.",
  href: import.meta.url,
  findings,
};
