import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { inspect } from "node:util";
import type { PostToolUseHookInput, StopHookInput } from "@anthropic-ai/claude-agent-sdk";
import type {
  AntigravityPostInvocationOutput,
  AntigravityPostToolUseOutput,
  AntigravityStopOutput,
} from "../../../schemas/antigravity-hooks.ts";
import {
  ajvDraft07,
  validateAntigravityEditFileArgs,
  validateAntigravityPostInvocationInput,
  validateAntigravityPostToolUseInput,
  validateAntigravityStopInput,
  validateAntigravityWriteFileArgs,
} from "../../../scripts/validators.mts";
import { PROJECT_ROOT, formatReason, run } from "../protocol/event.mts";
import { lint } from "../PostToolUse/lint.mts";
import { format } from "../PostToolUse/format.mts";
import { cargoCheck } from "../Stop/cargo-check.mts";
import { policy } from "../Stop/policy.mts";
import { typecheck } from "../Stop/typecheck.mts";

function notePath(conversationId: string): string {
  const dir = join(
    tmpdir(),
    "ast-codemap-agy-hooks",
    createHash("sha256").update(`${PROJECT_ROOT}\0${conversationId}`).digest("hex").slice(0, 24),
  );
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  return join(dir, "notes.json");
}

function readNotes(filePath: string): string[] {
  if (!existsSync(filePath)) {
    return [];
  }
  try {
    const parsed: unknown = JSON.parse(readFileSync(filePath, "utf8"));
    if (!Array.isArray(parsed)) {
      return [];
    }
    const notes: string[] = [];
    for (const item of parsed) {
      if (typeof item === "string") {
        notes.push(item);
      }
    }
    return notes;
  } catch {
    return [];
  }
}

function queueNote(conversationId: string, note: string): void {
  const filePath = notePath(conversationId);
  const notes = [...readNotes(filePath), note];
  writeFileSync(filePath, JSON.stringify(notes), { encoding: "utf8", mode: 0o600 });
}

function drainNotes(conversationId: string): string[] {
  const filePath = notePath(conversationId);
  const notes = readNotes(filePath);
  rmSync(filePath, { force: true });
  return notes;
}

function writeJson(
  payload: AntigravityPostToolUseOutput | AntigravityPostInvocationOutput | AntigravityStopOutput,
): void {
  process.stdout.write(`${JSON.stringify(payload)}\n`);
}

function handlePostToolUse(input: unknown): void {
  if (!validateAntigravityPostToolUseInput(input)) {
    process.stderr.write(
      `antigravity PostToolUse input failed schema: ${ajvDraft07.errorsText(validateAntigravityPostToolUseInput.errors)}\n`,
    );
    writeJson({});
    return;
  }
  let claudeEvent: PostToolUseHookInput | undefined;
  if (input.toolCall.name === "edit_file" && validateAntigravityEditFileArgs(input.toolCall.args)) {
    claudeEvent = {
      session_id: input.conversationId ?? "antigravity",
      transcript_path: input.transcriptPath ?? "/dev/null",
      cwd: input.cwd,
      hook_event_name: "PostToolUse",
      tool_name: "Edit",
      tool_input: { file_path: input.toolCall.args.Path, old_string: "", new_string: "" },
      tool_response: {},
      tool_use_id: input.toolCall.id,
    };
  } else if (
    input.toolCall.name === "write_file" &&
    validateAntigravityWriteFileArgs(input.toolCall.args)
  ) {
    claudeEvent = {
      session_id: input.conversationId ?? "antigravity",
      transcript_path: input.transcriptPath ?? "/dev/null",
      cwd: input.cwd,
      hook_event_name: "PostToolUse",
      tool_name: "Write",
      tool_input: { file_path: input.toolCall.args.Path, content: input.toolCall.args.Content },
      tool_response: {},
      tool_use_id: input.toolCall.id,
    };
  }
  if (claudeEvent !== undefined) {
    const findings = [...run(lint, claudeEvent), ...run(format, claudeEvent)];
    if (findings.length > 0) {
      queueNote(input.conversationId ?? "antigravity", formatReason("PostToolUse", findings));
    }
  }
  writeJson({});
}

function handlePostInvocation(input: unknown): void {
  if (!validateAntigravityPostInvocationInput(input)) {
    const output: AntigravityPostInvocationOutput = {
      injectSteps: [
        {
          systemMessage: {
            systemMessage: `[PostInvocation/antigravity#schema] ${ajvDraft07.errorsText(validateAntigravityPostInvocationInput.errors)}`,
          },
        },
      ],
    };
    writeJson(output);
    return;
  }
  const notes = drainNotes(input.conversationId ?? "antigravity");
  if (notes.length === 0) {
    writeJson({});
    return;
  }
  const output: AntigravityPostInvocationOutput = {
    injectSteps: [{ systemMessage: { systemMessage: notes.join("\n\n") } }],
  };
  writeJson(output);
}

function handleStop(input: unknown): void {
  if (!validateAntigravityStopInput(input)) {
    const output: AntigravityStopOutput = {
      decision: "continue",
      reason: `[Stop/antigravity#schema] ${ajvDraft07.errorsText(validateAntigravityStopInput.errors)}`,
    };
    writeJson(output);
    return;
  }
  if (input.continuationActive === true) {
    writeJson({});
    return;
  }
  const claudeEvent: StopHookInput = {
    session_id: input.conversationId ?? "antigravity",
    transcript_path: input.transcriptPath ?? "/dev/null",
    cwd: input.cwd,
    hook_event_name: "Stop",
    stop_hook_active: false,
  };
  const findings = [
    ...run(cargoCheck, claudeEvent),
    ...run(policy, claudeEvent),
    ...run(typecheck, claudeEvent),
  ];
  if (findings.length === 0) {
    writeJson({});
    return;
  }
  const output: AntigravityStopOutput = {
    decision: "continue",
    reason: formatReason("Stop", findings),
  };
  writeJson(output);
}

const eventName = process.argv[2];
try {
  const input: unknown = JSON.parse(readFileSync(0, "utf8"));
  if (eventName === "PostToolUse") {
    handlePostToolUse(input);
  } else if (eventName === "PostInvocation") {
    handlePostInvocation(input);
  } else if (eventName === "Stop") {
    handleStop(input);
  } else {
    process.stderr.write(`antigravity hook received unknown event: ${String(eventName)}\n`);
    writeJson({});
  }
} catch (error) {
  const detail = inspect(error);
  if (eventName === "PostInvocation") {
    writeJson({
      injectSteps: [
        { systemMessage: { systemMessage: `[PostInvocation/antigravity#crashed] ${detail}` } },
      ],
    });
  } else if (eventName === "Stop") {
    writeJson({
      decision: "continue",
      reason: `[Stop/antigravity#crashed] ${detail}`,
    });
  } else {
    process.stderr.write(`antigravity hook error: ${detail}\n`);
    writeJson({});
  }
}
