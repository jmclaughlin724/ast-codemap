import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import type {
  AntigravityPostInvocationInput,
  AntigravityPostToolUseInput,
  AntigravityStopInput,
} from "../../../schemas/antigravity-hooks.ts";
import {
  validateAntigravityPostInvocationOutput,
  validateAntigravityPostToolUseOutput,
  validateAntigravityStopOutput,
} from "../../../scripts/validators.mts";
import { PROJECT_ROOT } from "../protocol/event.mts";

const RUNNER = join(PROJECT_ROOT, ".claude", "hooks", "antigravity", "index.mts");
const DIR = join(PROJECT_ROOT, "target", "hook-cases", "antigravity");

function runAntigravity(
  eventName: "PostToolUse" | "PostInvocation" | "Stop",
  payload: unknown,
  env?: NodeJS.ProcessEnv,
): { status: number | null; stdout: string; stderr: string } {
  const result = spawnSync(process.execPath, [RUNNER, eventName], {
    input: JSON.stringify(payload),
    encoding: "utf8",
    ...(env === undefined ? {} : { env }),
  });
  if (result.error !== undefined) {
    throw result.error;
  }
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

function postToolUseEdit(conversationId: string, filePath: string): AntigravityPostToolUseInput {
  return {
    hookEventName: "PostToolUse",
    cwd: PROJECT_ROOT,
    conversationId,
    stepIdx: 1,
    toolCall: {
      id: "call_edit_1",
      name: "edit_file",
      args: { Path: filePath, Target: "a", Replacement: "b" },
    },
  };
}

function postInvocation(conversationId: string): AntigravityPostInvocationInput {
  return {
    hookEventName: "PostInvocation",
    cwd: PROJECT_ROOT,
    conversationId,
    invocationNum: 1,
    initialNumSteps: 2,
  };
}

function stopInput(conversationId: string, continuationActive: boolean): AntigravityStopInput {
  return {
    hookEventName: "Stop",
    cwd: PROJECT_ROOT,
    conversationId,
    executionNum: continuationActive ? 1 : 0,
    terminationReason: "NO_TOOL_CALL",
    fullyIdle: true,
    continuationActive,
  };
}

export async function antigravityCases(): Promise<void> {
  await test("antigravity PostToolUse formats edited files and emits strict empty JSON, while PostInvocation drains queued lint findings once", () => {
    const conversationId = `agy-case-post-${String(process.pid)}`;
    mkdirSync(DIR, { recursive: true });
    const filePath = join(DIR, "unformatted-unused.mts");
    writeFileSync(filePath, "const   unused=1\nexport {};\n", "utf8");
    try {
      const postOut = runAntigravity("PostToolUse", postToolUseEdit(conversationId, filePath));
      if (postOut.status !== 0) {
        throw new Error(
          `antigravity PostToolUse exited ${String(postOut.status)}: ${postOut.stdout}${postOut.stderr}`,
        );
      }
      const parsedPost: unknown = JSON.parse(postOut.stdout);
      if (!validateAntigravityPostToolUseOutput(parsedPost) || postOut.stdout.trim() !== "{}") {
        throw new Error(`expected strict {} from PostToolUse, got: ${postOut.stdout}`);
      }
      const afterDisk = readFileSync(filePath, "utf8");
      if (afterDisk !== "const unused = 1;\n") {
        throw new Error(
          `expected PostToolUse to format file on disk, got: ${JSON.stringify(afterDisk)}`,
        );
      }

      const invOut = runAntigravity("PostInvocation", postInvocation(conversationId));
      if (invOut.status !== 0) {
        throw new Error(
          `antigravity PostInvocation exited ${String(invOut.status)}: ${invOut.stdout}${invOut.stderr}`,
        );
      }
      const parsedInv: unknown = JSON.parse(invOut.stdout);
      if (!validateAntigravityPostInvocationOutput(parsedInv)) {
        throw new Error(`PostInvocation output failed schema: ${invOut.stdout}`);
      }
      const firstStep = parsedInv.injectSteps?.[0];
      if (
        firstStep === undefined ||
        !("systemMessage" in firstStep) ||
        !firstStep.systemMessage.systemMessage.includes("[PostToolUse/lint#oxlint]")
      ) {
        throw new Error(`expected PostInvocation to inject lint finding, got: ${invOut.stdout}`);
      }

      const secondInvOut = runAntigravity("PostInvocation", postInvocation(conversationId));
      if (secondInvOut.status !== 0 || secondInvOut.stdout.trim() !== "{}") {
        throw new Error(
          `expected empty second PostInvocation after drain, got: ${secondInvOut.stdout}`,
        );
      }
    } finally {
      rmSync(filePath, { force: true });
    }
  });

  await test("antigravity PostToolUse formats written Rust files with edition 2024", () => {
    const conversationId = `agy-case-rs-${String(process.pid)}`;
    mkdirSync(DIR, { recursive: true });
    const filePath = join(DIR, "let-chain.rs");
    const source =
      "fn f(a: Option<i32>, b: Option<i32>) -> bool { if let Some(x) = a && let Some(y) = b { x == y } else { false } }\n";
    writeFileSync(filePath, source, "utf8");
    try {
      const payload: AntigravityPostToolUseInput = {
        hookEventName: "PostToolUse",
        cwd: PROJECT_ROOT,
        conversationId,
        stepIdx: 2,
        toolCall: {
          id: "call_write_1",
          name: "write_file",
          args: { Path: filePath, Content: source },
        },
      };
      const postOut = runAntigravity("PostToolUse", payload);
      if (postOut.status !== 0 || postOut.stdout.trim() !== "{}") {
        throw new Error(
          `expected {} from Rust write_file PostToolUse; status ${String(postOut.status)}: ${postOut.stdout}${postOut.stderr}`,
        );
      }
      const afterDisk = readFileSync(filePath, "utf8");
      if (afterDisk === source || !afterDisk.includes("if let Some(x) = a")) {
        throw new Error(`expected rustfmt to format let-chain Rust file, got: ${afterDisk}`);
      }
      const invOut = runAntigravity("PostInvocation", postInvocation(conversationId));
      if (invOut.status !== 0 || invOut.stdout.trim() !== "{}") {
        throw new Error(`expected clean PostInvocation after Rust format, got: ${invOut.stdout}`);
      }
    } finally {
      rmSync(filePath, { force: true });
    }
  });

  await test("antigravity Stop returns decision continue when a gate fails and returns {} when continuationActive is true", () => {
    const conversationId = `agy-case-stop-${String(process.pid)}`;
    const activeOut = runAntigravity("Stop", stopInput(conversationId, true));
    if (activeOut.status !== 0 || activeOut.stdout.trim() !== "{}") {
      throw new Error(
        `expected {} when continuationActive is true; status ${String(activeOut.status)}: ${activeOut.stdout}${activeOut.stderr}`,
      );
    }

    const shimDir = mkdtempSync(join(tmpdir(), "codemap-agy-stop-fail-"));
    try {
      const fakeNpm = join(shimDir, "npm");
      writeFileSync(
        fakeNpm,
        '#!/bin/sh\nif [ "$3" = "check:policy" ]; then\n  echo "AST policy violation" >&2\n  exit 1\nfi\nexit 0\n',
        "utf8",
      );
      chmodSync(fakeNpm, 0o755);
      const fakeCargo = join(shimDir, "cargo");
      writeFileSync(fakeCargo, "#!/bin/sh\nexit 0\n", "utf8");
      chmodSync(fakeCargo, 0o755);
      const env = {
        ...process.env,
        PATH: `${shimDir}${delimiter}${process.env["PATH"] ?? ""}`,
      };
      const failOut = runAntigravity("Stop", stopInput(conversationId, false), env);
      if (failOut.status !== 0) {
        throw new Error(
          `Stop exited ${String(failOut.status)}: ${failOut.stdout}${failOut.stderr}`,
        );
      }
      const parsedStop: unknown = JSON.parse(failOut.stdout);
      if (!validateAntigravityStopOutput(parsedStop)) {
        throw new Error(`Stop output failed schema: ${failOut.stdout}`);
      }
      if (
        parsedStop.decision !== "continue" ||
        parsedStop.reason === undefined ||
        !parsedStop.reason.includes("[Stop/policy#check-policy]") ||
        !parsedStop.reason.includes("AST policy violation")
      ) {
        throw new Error(
          `expected Stop decision continue with policy reason, got: ${failOut.stdout}`,
        );
      }
    } finally {
      rmSync(shimDir, { recursive: true, force: true });
    }
  });
}
