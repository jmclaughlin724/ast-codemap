import { createHash, randomUUID } from "node:crypto";
import {
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { inspect } from "node:util";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import type {
  AntigravityPostInvocationOutput,
  AntigravityPostToolUseOutput,
} from "../../../schemas/antigravity-hooks.ts";
import {
  ajvDraft07,
  validateAntigravityEditFileArgs,
  validateAntigravityPostInvocationInput,
  validateAntigravityPostToolUseInput,
  validateAntigravityWriteFileArgs,
} from "../../../scripts/validators.mts";
import { PROJECT_ROOT, formatReason, run } from "../protocol/event.mts";
import { lint } from "../PostToolUse/lint.mts";
import { format } from "../PostToolUse/format.mts";

function noteDirectory(conversationId: string | undefined): string {
  if (!conversationId?.trim()) throw new Error("Missing conversationId for hook diagnostics");
  const dir = join(
    tmpdir(),
    "ast-codemap-agy-hooks",
    createHash("sha256").update(`${PROJECT_ROOT}\0${conversationId}`).digest("hex").slice(0, 24),
  );
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  return dir;
}

function readNotes(filePath: string): string[] {
  const parsed: unknown = JSON.parse(readFileSync(filePath, "utf8"));
  if (!Array.isArray(parsed)) {
    throw new Error("Invalid hook diagnostics in " + filePath);
  }
  const notes: string[] = [];
  for (const item of parsed) {
    if (typeof item !== "string" || item.trim() === "") {
      throw new Error("Invalid diagnostic in " + filePath);
    }
    notes.push(item);
  }
  return notes;
}

function queueNote(conversationId: string | undefined, note: string): void {
  const path = join(noteDirectory(conversationId), randomUUID());
  writeFileSync(path, JSON.stringify([note]), { encoding: "utf8", mode: 0o600, flag: "wx" });
  renameSync(path, path + ".json");
}

function writeJson(payload: AntigravityPostToolUseOutput | AntigravityPostInvocationOutput): void {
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
      queueNote(input.conversationId, formatReason("PostToolUse", findings));
    }
  } else {
    queueNote(input.conversationId, "Invalid arguments for " + input.toolCall.name);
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
  const dir = noteDirectory(input.conversationId);
  const files = readdirSync(dir)
    .filter((file) => file.endsWith(".json"))
    .map((file) => join(dir, file));
  const notes = files.flatMap(readNotes);
  if (notes.length === 0) {
    writeJson({});
    return;
  }
  const output: AntigravityPostInvocationOutput = {
    injectSteps: [{ systemMessage: { systemMessage: notes.join("\n\n") } }],
  };
  writeJson(output);
  for (const file of files) unlinkSync(file);
}

const eventName = process.argv[2];
try {
  const input: unknown = JSON.parse(readFileSync(0, "utf8"));
  if (eventName === "PostToolUse") {
    handlePostToolUse(input);
  } else if (eventName === "PostInvocation") {
    handlePostInvocation(input);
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
  } else {
    process.stderr.write(`antigravity hook error: ${detail}\n`);
    writeJson({});
  }
}
