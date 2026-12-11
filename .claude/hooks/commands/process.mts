/**
 * Runs one of the repository's own commands for a hook action and keeps its output and exit
 * status, so an action reports what the command printed instead of restating its rules
 * (`~/.claude/rules/ci.md`: a hook runs a check only through the repository's own command).
 */

import { spawnSync } from "node:child_process";
import { PROJECT_ROOT } from "../protocol/event.mts";

export interface CommandResult {
  /** The exit status; `null` when a signal ended the command. */
  status: number | null;
  /** Standard output, then standard error. */
  output: string;
}

/** Runs `argv` in the project root without a shell; a command that cannot start throws. */
export function runCommand(argv: [string, ...string[]]): CommandResult {
  const [command, ...args] = argv;
  const result = spawnSync(command, args, { cwd: PROJECT_ROOT, encoding: "utf8" });
  if (result.error !== undefined) {
    throw result.error;
  }
  return { status: result.status, output: `${result.stdout}${result.stderr}`.trim() };
}
