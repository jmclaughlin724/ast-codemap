import { spawnSync } from "node:child_process";
import { join, resolve } from "node:path";
import type { PostToolUseHookInput, StopHookInput } from "@anthropic-ai/claude-agent-sdk";

const HOOKS_DIR = resolve(import.meta.dirname, "..");

export interface RunnerResult {
  status: number | null;
  stdout: string;
  stderr: string;
}

export function feed(
  event: "PostToolUse" | "Stop",
  input: string,
  env?: NodeJS.ProcessEnv,
): RunnerResult {
  const result = spawnSync(process.execPath, [join(HOOKS_DIR, event, "index.mts")], {
    input,
    encoding: "utf8",
    ...(env === undefined ? {} : { env }),
  });
  if (result.error !== undefined) {
    throw result.error;
  }
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

export function editEvent(cwd: string, filePath: string): PostToolUseHookInput {
  return {
    session_id: "hook-cases",
    transcript_path: "/dev/null",
    cwd,
    hook_event_name: "PostToolUse",
    tool_name: "Edit",
    tool_input: { file_path: filePath, old_string: "a", new_string: "b" },
    tool_response: {},
    tool_use_id: "hook-case",
  };
}

export function bashEvent(cwd: string, toolResponse: unknown): PostToolUseHookInput {
  return {
    session_id: "hook-cases",
    transcript_path: "/dev/null",
    cwd,
    hook_event_name: "PostToolUse",
    tool_name: "Bash",
    tool_input: { command: "true" },
    tool_response: toolResponse,
    tool_use_id: "hook-case",
  };
}

export function stopEvent(cwd: string, stopHookActive: boolean): StopHookInput {
  return {
    session_id: "hook-cases",
    transcript_path: "/dev/null",
    cwd,
    hook_event_name: "Stop",
    stop_hook_active: stopHookActive,
  };
}
