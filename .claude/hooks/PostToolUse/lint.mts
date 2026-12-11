/**
 * Runs the repository's `lint` script with `--fix` on the file an edit tool wrote, and reports the
 * findings the fix left. The lint script is the gate's own Oxlint command, so the hook and CI apply
 * one definition (`~/.claude/rules/claude-code-hooks.md`: `oxlint --fix`, then `oxfmt`).
 */

import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import type { Diagnostic } from "vscode-languageserver-types";
import { runCommand } from "../commands/process.mts";
import { editedFile, finding } from "../protocol/event.mts";
import type { Action } from "../protocol/event.mts";

function findings(event: PostToolUseHookInput): Diagnostic[] {
  const file = editedFile(event);
  if (file === undefined) {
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
    file,
  ]);
  if (result.status === 0) {
    return [];
  }
  return [finding("oxlint", `\`npm run lint -- --fix ${file}\` left findings:\n${result.output}`)];
}

export const lint: Action<PostToolUseHookInput> = {
  name: "lint",
  tools: ["Edit", "Write", "NotebookEdit"],
  runsAfter: [],
  decides:
    "Runs the repository's `lint` script with `--fix` on the file an edit wrote, and reports what the fix left.",
  href: import.meta.url,
  findings,
};
