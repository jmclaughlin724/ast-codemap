import { spawn } from "node:child_process";
import { join, resolve } from "node:path";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";

const HOOKS_DIR = resolve(import.meta.dirname, "..");

export interface RunnerResult {
  status: number | null;
  stdout: string;
  stderr: string;
}

export function runNodeScript(
  scriptPath: string,
  args: string[],
  input: string,
  env?: NodeJS.ProcessEnv,
): Promise<RunnerResult> {
  return new Promise((resolveResult, rejectResult) => {
    const child = spawn(process.execPath, [scriptPath, ...args], {
      ...(env === undefined ? {} : { env }),
      stdio: ["pipe", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk: string) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk: string) => {
      stderr += chunk;
    });
    child.once("error", rejectResult);
    child.once("close", (status) => {
      resolveResult({ status, stdout, stderr });
    });
    child.stdin.end(input, "utf8");
  });
}

export function feed(
  event: "PostToolUse",
  input: string,
  env?: NodeJS.ProcessEnv,
): Promise<RunnerResult> {
  return runNodeScript(join(HOOKS_DIR, event, "index.mts"), [], input, env);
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
