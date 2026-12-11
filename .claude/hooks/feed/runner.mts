/**
 * Feeds one event to an event's runner the way Claude Code does: a new `node` process with the
 * event's JSON on stdin (hooks.md, "Hook input and output"), so a case proves what the registered
 * command prints, not what an action returns.
 */

import { spawnSync } from "node:child_process";
import { join, resolve } from "node:path";
import type { PostToolUseHookInput, StopHookInput } from "@anthropic-ai/claude-agent-sdk";

const HOOKS_DIR = resolve(import.meta.dirname, "..");

export interface RunnerResult {
  status: number | null;
  stdout: string;
  stderr: string;
}

/** Runs `<event>/index.mts` with `input` as its stdin text. */
export function feed(event: "PostToolUse" | "Stop", input: string): RunnerResult {
  const result = spawnSync(process.execPath, [join(HOOKS_DIR, event, "index.mts")], {
    input,
    encoding: "utf8",
  });
  if (result.error !== undefined) {
    throw result.error;
  }
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

/** A `PostToolUse` event for an `Edit` of `filePath`, as Claude Code sends it. */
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

/** A `Stop` event, continued by a stop hook or not. */
export function stopEvent(cwd: string, stopHookActive: boolean): StopHookInput {
  return {
    session_id: "hook-cases",
    transcript_path: "/dev/null",
    cwd,
    hook_event_name: "Stop",
    stop_hook_active: stopHookActive,
  };
}
