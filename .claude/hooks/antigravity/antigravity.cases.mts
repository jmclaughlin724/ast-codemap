import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import type {
  AntigravityPostInvocationInput,
  AntigravityPostToolUseInput,
} from "../../../schemas/antigravity-hooks.ts";
import {
  validateAntigravityPostInvocationOutput,
  validateAntigravityPostToolUseOutput,
} from "../../../scripts/validators.mts";
import { runNodeScript } from "../feed/runner.mts";
import type { RunnerResult } from "../feed/runner.mts";
import { PROJECT_ROOT } from "../protocol/event.mts";

const RUNNER = join(PROJECT_ROOT, ".claude", "hooks", "antigravity", "index.mts");
const DIR = join(PROJECT_ROOT, "target", "hook-cases", "antigravity");

function runAntigravity(
  eventName: "PostToolUse" | "PostInvocation",
  payload: unknown,
): Promise<RunnerResult> {
  return runNodeScript(RUNNER, [eventName], JSON.stringify(payload));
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

export async function antigravityCases(): Promise<void> {
  await test("Antigravity hook cases", { concurrency: true }, async (t) => {
    await Promise.all([
      t.test(
        "corrupt queued evidence remains visible through repeated invocations and a repair",
        async () => {
          const temp = mkdtempSync(join(tmpdir(), "codemap-queue-"));
          try {
            const env = { ...process.env, TMPDIR: temp };
            const request = JSON.stringify(postInvocation("evidence"));
            const first = await runNodeScript(RUNNER, ["PostInvocation"], request, env);
            if (first.status !== 0 || first.stdout.trim() !== "{}") throw new Error(first.stderr);
            const root = join(temp, "ast-codemap-agy-hooks");
            const [folder] = readdirSync(root);
            if (!folder) throw new Error("missing diagnostics directory");
            const bad = join(root, folder, "notes.json");
            const good = join(root, folder, "pending.json");
            writeFileSync(good, JSON.stringify(["prior finding"]));
            const invalid = "{";
            {
              writeFileSync(bad, invalid);
              const failure = await runNodeScript(RUNNER, ["PostInvocation"], request, env);
              if (
                failure.status !== 0 ||
                !failure.stdout.includes("#crashed") ||
                readFileSync(bad, "utf8") !== invalid ||
                !readFileSync(good, "utf8").includes("prior finding")
              ) {
                throw new Error(`corrupt queue lost evidence: ${failure.stdout}${failure.stderr}`);
              }
            }
            writeFileSync(bad, "[1]");
            const second = await runNodeScript(RUNNER, ["PostInvocation"], request, env);
            if (
              second.status !== 0 ||
              !second.stdout.includes("#crashed") ||
              readFileSync(bad, "utf8") !== "[1]"
            ) {
              throw new Error("invalid queue entry was discarded");
            }
            const foreign = await runNodeScript(
              RUNNER,
              ["PostInvocation"],
              JSON.stringify(postInvocation("foreign")),
              env,
            );
            if (foreign.status !== 0 || foreign.stdout.trim() !== "{}")
              throw new Error("cross-session leak");
            writeFileSync(bad, JSON.stringify(["repaired"]));
            const repaired = await runNodeScript(RUNNER, ["PostInvocation"], request, env);
            if (
              repaired.status !== 0 ||
              !repaired.stdout.includes("prior finding") ||
              !repaired.stdout.includes("repaired") ||
              readdirSync(join(root, folder)).length !== 0
            ) {
              throw new Error("expected both diagnostics to be delivered once");
            }
          } finally {
            rmSync(temp, { recursive: true, force: true });
          }
        },
      ),
      t.test(
        "antigravity PostToolUse formats edited files and emits strict empty JSON, while PostInvocation drains queued lint findings once",
        async () => {
          const conversationId = `agy-case-post-${String(process.pid)}`;
          mkdirSync(DIR, { recursive: true });
          const filePath = join(DIR, "unformatted-unused.mts");
          writeFileSync(filePath, "const   unused=1\nexport {};\n", "utf8");
          try {
            const postOut = await runAntigravity(
              "PostToolUse",
              postToolUseEdit(conversationId, filePath),
            );
            if (postOut.status !== 0) {
              throw new Error(
                `antigravity PostToolUse exited ${String(postOut.status)}: ${postOut.stdout}${postOut.stderr}`,
              );
            }
            const parsedPost: unknown = JSON.parse(postOut.stdout);
            if (
              !validateAntigravityPostToolUseOutput(parsedPost) ||
              postOut.stdout.trim() !== "{}"
            ) {
              throw new Error(`expected strict {} from PostToolUse, got: ${postOut.stdout}`);
            }
            const afterDisk = readFileSync(filePath, "utf8");
            if (afterDisk !== "const unused = 1;\n") {
              throw new Error(
                `expected PostToolUse to format file on disk, got: ${JSON.stringify(afterDisk)}`,
              );
            }

            const invOut = await runAntigravity("PostInvocation", postInvocation(conversationId));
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
              throw new Error(
                `expected PostInvocation to inject lint finding, got: ${invOut.stdout}`,
              );
            }

            const secondInvOut = await runAntigravity(
              "PostInvocation",
              postInvocation(conversationId),
            );
            if (secondInvOut.status !== 0 || secondInvOut.stdout.trim() !== "{}") {
              throw new Error(
                `expected empty second PostInvocation after drain, got: ${secondInvOut.stdout}`,
              );
            }
          } finally {
            rmSync(filePath, { force: true });
          }
        },
      ),
      t.test("antigravity PostToolUse formats written Rust files with edition 2024", async () => {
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
          const postOut = await runAntigravity("PostToolUse", payload);
          if (postOut.status !== 0 || postOut.stdout.trim() !== "{}") {
            throw new Error(
              `expected {} from Rust write_file PostToolUse; status ${String(postOut.status)}: ${postOut.stdout}${postOut.stderr}`,
            );
          }
          const afterDisk = readFileSync(filePath, "utf8");
          if (afterDisk === source || !afterDisk.includes("if let Some(x) = a")) {
            throw new Error(`expected rustfmt to format let-chain Rust file, got: ${afterDisk}`);
          }
          const invOut = await runAntigravity("PostInvocation", postInvocation(conversationId));
          if (invOut.status !== 0 || invOut.stdout.trim() !== "{}") {
            throw new Error(
              `expected clean PostInvocation after Rust format, got: ${invOut.stdout}`,
            );
          }
        } finally {
          rmSync(filePath, { force: true });
        }
      }),
    ]);
  });
}
