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
