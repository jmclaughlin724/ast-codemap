import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import { bashEvent, editEvent, feed } from "../feed/runner.mts";
import { PROJECT_ROOT } from "../protocol/event.mts";

const DIR = join(PROJECT_ROOT, "target", "hook-cases", "lint");

const BASH_OUTPUT = { stdout: "", stderr: "", interrupted: false };

async function edited(
  file: string,
  text: string,
  event: (path: string) => PostToolUseHookInput,
  check: (status: number | null, stdout: string, stderr: string) => string | undefined,
  env?: NodeJS.ProcessEnv,
): Promise<void> {
  mkdirSync(DIR, { recursive: true });
  const path = join(DIR, file);
  writeFileSync(path, text, "utf8");
  try {
    const out = await feed("PostToolUse", JSON.stringify(event(path)), env);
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

async function silent(event: PostToolUseHookInput): Promise<void> {
  const out = await feed("PostToolUse", JSON.stringify(event));
  if (out.status !== 0 || out.stdout !== "") {
    throw new Error(`expected no output; status ${String(out.status)}: ${out.stdout}${out.stderr}`);
  }
}

export async function lintCases(): Promise<void> {
  await test("PostToolUse lint cases", { concurrency: true }, async (t) => {
    await Promise.all([
      ...["js", "mjs", "cjs", "jsx"].map((extension) =>
        t.test(`lint reports unresolved findings in .${extension}`, async () => {
          await edited(
            `unused.${extension}`,
            "const unused = 1;\nexport {};\n",
            (path) => editEvent(PROJECT_ROOT, path),
            blocksWithLintFinding,
          );
        }),
      ),
      t.test("lint reports what --fix leaves in an edited TypeScript file", async () => {
        await edited(
          "unused.mts",
          "const unused = 1;\nexport {};\n",
          (path) => editEvent(PROJECT_ROOT, path),
          blocksWithLintFinding,
        );
      }),
      t.test("lint reports what --fix leaves in a file that bashEditDiff lists", async () => {
        await edited(
          "bash-unused.mts",
          "const unused = 1;\nexport {};\n",
          (path) =>
            bashEvent(PROJECT_ROOT, { ...BASH_OUTPUT, bashEditDiff: { changedFiles: [path] } }),
          blocksWithLintFinding,
        );
      }),
      t.test("lint reports what Ruff refuses in an edited Python file", async () => {
        await edited(
          "banned.py",
          "import re\n\nPATTERN = re.compile('a')\n",
          (path) => editEvent(PROJECT_ROOT, path),
          (status, stdout) =>
            status === 0 &&
            stdout.includes("[PostToolUse/lint#ruff]") &&
            stdout.includes("TID251") &&
            stdout.includes('"decision":"block"')
              ? undefined
              : "expected a blocking Ruff finding from the lint action",
        );
      }),
      t.test("lint prints nothing for a clean Python file", async () => {
        await edited(
          "clean.py",
          "VALUE = 1\n",
          (path) => editEvent(PROJECT_ROOT, path),
          (status, stdout) => (status === 0 && stdout === "" ? undefined : "expected no output"),
        );
      }),
      t.test("lint and format print nothing for a clean file", async () => {
        await edited(
          "clean.mts",
          "export const clean = 1;\n",
          (path) => editEvent(PROJECT_ROOT, path),
          (status, stdout) => (status === 0 && stdout === "" ? undefined : "expected no output"),
        );
      }),
      t.test("lint skips oxlint on edited Rust files", async () => {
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
          await edited(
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
      }),
      t.test("a file outside the project is not the project's to check", async () => {
        await silent(editEvent(PROJECT_ROOT, "/tmp/elsewhere.mts"));
      }),
      t.test("a Bash command without bashEditDiff gets no check", async () => {
        await silent(bashEvent(PROJECT_ROOT, BASH_OUTPUT));
      }),
      t.test(
        "a deleted file and a file outside the project in bashEditDiff get no check",
        async () => {
          await silent(
            bashEvent(PROJECT_ROOT, {
              ...BASH_OUTPUT,
              bashEditDiff: { changedFiles: [join(DIR, "deleted.mts"), "/tmp/elsewhere.mts"] },
            }),
          );
        },
      ),
      t.test("a bashEditDiff that breaks its documented shape fails visibly", async () => {
        const out = await feed(
          "PostToolUse",
          JSON.stringify(
            bashEvent(PROJECT_ROOT, {
              ...BASH_OUTPUT,
              bashEditDiff: { changedFiles: "src/lib.rs" },
            }),
          ),
        );
        if (
          out.status !== 0 ||
          !out.stdout.includes("[PostToolUse/lint#crashed]") ||
          !out.stdout.includes("bashEditDiff")
        ) {
          throw new Error(
            `expected a crashed finding; status ${String(out.status)}: ${out.stdout}`,
          );
        }
      }),
      t.test("malformed input fails visibly instead of passing", async () => {
        const out = await feed("PostToolUse", "{}");
        if (out.status === 0 || !out.stderr.includes("fails its schema")) {
          throw new Error(`expected a schema failure; status ${String(out.status)}: ${out.stderr}`);
        }
      }),
    ]);
  });
}
