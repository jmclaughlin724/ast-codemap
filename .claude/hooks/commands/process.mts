import { spawnSync } from "node:child_process";
import { PROJECT_ROOT } from "../protocol/event.mts";

export interface CommandResult {
  status: number | null;
  stdout: string;
  stderr: string;
  output: string;
}

export function runCommand(argv: [string, ...string[]]): CommandResult {
  const [command, ...args] = argv;
  const result = spawnSync(command, args, { cwd: PROJECT_ROOT, encoding: "utf8" });
  if (result.error !== undefined) {
    throw result.error;
  }
  const stdout = result.stdout;
  const stderr = result.stderr;
  return {
    status: result.status,
    stdout,
    stderr,
    output: `${stdout}${stderr}`.trim(),
  };
}
