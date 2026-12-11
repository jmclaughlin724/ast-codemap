import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import type { Diagnostic } from "vscode-languageserver-types";
import { runCommand } from "../commands/process.mts";
import { editedFiles, finding } from "../protocol/event.mts";
import type { Action } from "../protocol/event.mts";

function findings(event: PostToolUseHookInput): Diagnostic[] {
  const files = editedFiles(event);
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

export const lint: Action<PostToolUseHookInput> = {
  name: "lint",
  tools: ["Bash", "Edit", "Write", "NotebookEdit"],
  runsAfter: [],
  decides:
    "Runs the repository's `lint` script with `--fix` on the file an edit wrote, or on the files a Bash command changed as Claude Code lists them in `tool_response.bashEditDiff.changedFiles`, and reports what the fix left.",
  href: import.meta.url,
  findings,
};
