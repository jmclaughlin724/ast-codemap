import type { StopHookInput } from "@anthropic-ai/claude-agent-sdk";
import type { Diagnostic } from "vscode-languageserver-types";
import { runCommand } from "../commands/process.mts";
import { finding } from "../protocol/event.mts";
import type { Action } from "../protocol/event.mts";

const POLICY_CHECKS: readonly { rule: string; label: string; args: [string, ...string[]] }[] = [
  {
    rule: "check-policy",
    label: "npm run check:policy",
    args: ["npm", "run", "--silent", "check:policy"],
  },
  {
    rule: "check-deps",
    label: "npm run check:deps",
    args: ["npm", "run", "--silent", "check:deps"],
  },
  {
    rule: "check-oxcgen",
    label: "npm run check:oxcgen",
    args: ["npm", "run", "--silent", "check:oxcgen"],
  },
  {
    rule: "plugin-hooks-manifests",
    label: "npm run check:plugin-hooks:manifests",
    args: ["npm", "run", "--silent", "check:plugin-hooks:manifests"],
  },
  {
    rule: "hooks-generated",
    label: "npm run hooks:generate -- --check",
    args: ["npm", "run", "--silent", "hooks:generate", "--", "--check"],
  },
];

function findings(_event: StopHookInput): Diagnostic[] {
  const found: Diagnostic[] = [];
  for (const check of POLICY_CHECKS) {
    const result = runCommand(check.args);
    if (result.status !== 0) {
      found.push(finding(check.rule, `\`${check.label}\` reported violations:\n${result.output}`));
    }
  }
  return found;
}

export const policy: Action<StopHookInput> = {
  name: "policy",
  tools: [],
  runsAfter: [],
  decides:
    "Runs `check:policy`, `check:deps`, `check:oxcgen`, `check:plugin-hooks:manifests`, and `hooks:generate -- --check` when the turn ends, blocking on any AST, dependency, tsconfig, or generated-manifest regression.",
  href: import.meta.url,
  findings,
};
