/**
 * Cases of the `PostToolUse` `lint` action, fed to the runner as Claude Code feeds them. Each case
 * writes its file under `target/hook-cases/`, which git ignores, and checks what the runner printed.
 */

import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { editEvent, feed } from "../feed/runner.mts";
import { PROJECT_ROOT } from "../protocol/event.mts";

const DIR = join(PROJECT_ROOT, "target", "hook-cases", "lint");

/** Feeds an edit of `file`, written with `text`, and fails unless `check` accepts the output. */
function edited(
  file: string,
  text: string,
  check: (status: number | null, stdout: string, stderr: string) => string | undefined,
): void {
  mkdirSync(DIR, { recursive: true });
  const path = join(DIR, file);
  writeFileSync(path, text, "utf8");
  try {
    const out = feed("PostToolUse", JSON.stringify(editEvent(PROJECT_ROOT, path)));
    const problem = check(out.status, out.stdout, out.stderr);
    if (problem !== undefined) {
      throw new Error(`${problem}; status ${String(out.status)}: ${out.stdout}${out.stderr}`);
    }
  } finally {
    rmSync(path, { force: true });
  }
}

export async function lintCases(): Promise<void> {
  await test("lint reports what --fix leaves in an edited TypeScript file", () => {
    edited("unused.mts", "const unused = 1;\nexport {};\n", (status, stdout) => {
      if (status !== 0 || !stdout.includes("[PostToolUse/lint#oxlint]")) {
        return "expected a lint finding from the lint action";
      }
      return stdout.includes('"decision":"block"')
        ? undefined
        : "a finding must block, so Claude Code shows its reason";
    });
  });

  await test("lint and format print nothing for a clean file", () => {
    edited("clean.mts", "export const clean = 1;\n", (status, stdout) =>
      status === 0 && stdout === "" ? undefined : "expected no output",
    );
  });

  await test("a file outside the project is not the project's to check", () => {
    const out = feed("PostToolUse", JSON.stringify(editEvent(PROJECT_ROOT, "/tmp/elsewhere.mts")));
    if (out.status !== 0 || out.stdout !== "") {
      throw new Error(
        `expected no output; status ${String(out.status)}: ${out.stdout}${out.stderr}`,
      );
    }
  });

  await test("malformed input fails visibly instead of passing", () => {
    const out = feed("PostToolUse", "{}");
    if (out.status === 0 || !out.stderr.includes("fails its schema")) {
      throw new Error(`expected a schema failure; status ${String(out.status)}: ${out.stderr}`);
    }
  });
}
