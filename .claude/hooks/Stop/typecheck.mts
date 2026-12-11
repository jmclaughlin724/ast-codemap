/**
 * Runs the repository's `typecheck` script when Claude ends its turn, and reports the errors it
 * prints, so Claude fixes a type error before it stops instead of after CI fails
 * (`~/.claude/rules/ci.md`: an agent hook runs a check when the agent ends its turn). The runner
 * skips a stop that a stop hook already continued (`stop_hook_active`), so one error never holds
 * the turn more than once (hooks.md, "Stop input").
 */

import type { StopHookInput } from "@anthropic-ai/claude-agent-sdk";
import type { Diagnostic } from "vscode-languageserver-types";
import { runCommand } from "../commands/process.mts";
import { finding } from "../protocol/event.mts";
import type { Action } from "../protocol/event.mts";

function findings(_event: StopHookInput): Diagnostic[] {
  const result = runCommand(["npm", "run", "--silent", "typecheck"]);
  return result.status === 0
    ? []
    : [finding("tsrs", `\`npm run typecheck\` reported type errors:\n${result.output}`)];
}

export const typecheck: Action<StopHookInput> = {
  name: "typecheck",
  tools: [],
  runsAfter: [],
  decides:
    "Runs the repository's `typecheck` script when the turn ends, and reports the type errors it prints.",
  href: import.meta.url,
  findings,
};
