import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import { bashEvent, editEvent, feed } from "../feed/runner.mts";
import { PROJECT_ROOT } from "../protocol/event.mts";

const DIR = join(PROJECT_ROOT, "target", "hook-cases", "lint");

const BASH_OUTPUT = { stdout: "", stderr: "", interrupted: false };

function edited(
  file: string,
  text: string,
  event: (path: string) => PostToolUseHookInput,
  check: (status: number | null, stdout: string, stderr: string) => string | undefined,
  env?: NodeJS.ProcessEnv,
): void {
  mkdirSync(DIR, { recursive: true });
  const path = join(DIR, file);
  writeFileSync(path, text, "utf8");
  try {
    const out = feed("PostToolUse", JSON.stringify(event(path)), env);
    const problem = check(out.status, out.stdout, out.stderr);
    if (problem !== undefined) {
      throw new Error(`${problem}; status ${String(out.status)}: ${out.stdout}${out.stderr}`);
    }
  } finally {
    rmSync(path, { force: true });
  }
}

function blocksWithLintFinding(status: number | null, stdout: string): string | undefined {
  if (status !== 0 || !stdout.includes("[PostToolUse/lint#oxlint]")) {
    return "expected a lint finding from the lint action";
  }
  return stdout.includes('"decision":"block"')
    ? undefined
    : "a finding must block, so Claude Code shows its reason";
}

function silent(event: PostToolUseHookInput): void {
  const out = feed("PostToolUse", JSON.stringify(event));
  if (out.status !== 0 || out.stdout !== "") {
    throw new Error(`expected no output; status ${String(out.status)}: ${out.stdout}${out.stderr}`);
  }
}

export async function lintCases(): Promise<void> {
  await test("lint reports what --fix leaves in an edited TypeScript file", () => {
    edited(
      "unused.mts",
      "const unused = 1;\nexport {};\n",
      (path) => editEvent(PROJECT_ROOT, path),
      blocksWithLintFinding,
    );
  });

  await test("lint reports what --fix leaves in a file that bashEditDiff lists", () => {
    edited(
      "bash-unused.mts",
      "const unused = 1;\nexport {};\n",
      (path) => bashEvent(PROJECT_ROOT, { ...BASH_OUTPUT, bashEditDiff: { changedFiles: [path] } }),
      blocksWithLintFinding,
    );
  });

  await test("lint and format print nothing for a clean file", () => {
    edited(
      "clean.mts",
      "export const clean = 1;\n",
      (path) => editEvent(PROJECT_ROOT, path),
      (status, stdout) => (status === 0 && stdout === "" ? undefined : "expected no output"),
    );
  });

  await test("lint skips oxlint on edited Rust files", () => {
    const shimDir = mkdtempSync(join(tmpdir(), "codemap-no-npm-"));
    try {
      const fakeNpm = join(shimDir, "npm");
      writeFileSync(
        fakeNpm,
        "#!/bin/sh\necho 'npm must not run for .rs edits' >&2\nexit 99\n",
        "utf8",
      );
      chmodSync(fakeNpm, 0o755);
      const env = {
        ...process.env,
        PATH: `${shimDir}${delimiter}${process.env["PATH"] ?? ""}`,
      };
      edited(
        "skip.rs",
        "pub fn clean() -> u8 {\n    1\n}\n",
        (path) => editEvent(PROJECT_ROOT, path),
        (status, stdout) =>
          status === 0 && stdout === "" ? undefined : "expected .rs edit to skip npm/oxlint",
        env,
      );
    } finally {
      rmSync(shimDir, { recursive: true, force: true });
    }
  });

  await test("a file outside the project is not the project's to check", () => {
    silent(editEvent(PROJECT_ROOT, "/tmp/elsewhere.mts"));
  });

  await test("a Bash command without bashEditDiff gets no check", () => {
    silent(bashEvent(PROJECT_ROOT, BASH_OUTPUT));
  });

  await test("a deleted file and a file outside the project in bashEditDiff get no check", () => {
    silent(
      bashEvent(PROJECT_ROOT, {
        ...BASH_OUTPUT,
        bashEditDiff: { changedFiles: [join(DIR, "deleted.mts"), "/tmp/elsewhere.mts"] },
      }),
    );
  });

  await test("a bashEditDiff that breaks its documented shape fails visibly", () => {
    const out = feed(
      "PostToolUse",
      JSON.stringify(
        bashEvent(PROJECT_ROOT, { ...BASH_OUTPUT, bashEditDiff: { changedFiles: "src/lib.rs" } }),
      ),
    );
    if (
      out.status !== 0 ||
      !out.stdout.includes("[PostToolUse/lint#crashed]") ||
      !out.stdout.includes("bashEditDiff")
    ) {
      throw new Error(`expected a crashed finding; status ${String(out.status)}: ${out.stdout}`);
    }
  });

  await test("malformed input fails visibly instead of passing", () => {
    const out = feed("PostToolUse", "{}");
    if (out.status === 0 || !out.stderr.includes("fails its schema")) {
      throw new Error(`expected a schema failure; status ${String(out.status)}: ${out.stderr}`);
    }
  });
}
