import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import { bashEvent, editEvent, feed } from "../feed/runner.mts";
import { PROJECT_ROOT } from "../protocol/event.mts";

const DIR = join(PROJECT_ROOT, "target", "hook-cases", "lint");

const BANNED_PY = "import re\n\nPATTERN = re.compile('a')\n";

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
  if (status !== 0 || !stdout.includes("[PostToolUse/lint#ruff]")) {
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
      t.test("lint reports what Ruff refuses in a file that bashEditDiff lists", async () => {
        await edited(
          "bash_banned.py",
          BANNED_PY,
          (path) =>
            bashEvent(PROJECT_ROOT, { ...BASH_OUTPUT, bashEditDiff: { changedFiles: [path] } }),
          blocksWithLintFinding,
        );
      }),
      t.test("lint reports what Ruff refuses in an edited Python file", async () => {
        await edited(
          "banned.py",
          BANNED_PY,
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
      ...[
        { file: "unused.mts", text: "const  unused = 1;\nexport {};\n" },
        { file: "unused.js", text: "const  unused = 1;\nexport {};\n" },
        { file: "unused.astro", text: "---\nconst  unused = 1;\n---\n" },
      ].map(({ file, text }) =>
        t.test(`lint and format leave ${file} to the Oxcgen plugin`, async () => {
          const shimDir = mkdtempSync(join(tmpdir(), "codemap-no-npm-"));
          try {
            const fakeNpm = join(shimDir, "npm");
            writeFileSync(fakeNpm, "#!/bin/sh\necho 'npm must not run' >&2\nexit 99\n", "utf8");
            chmodSync(fakeNpm, 0o755);
            await edited(
              file,
              text,
              (path) => editEvent(PROJECT_ROOT, path),
              (status, stdout) =>
                status === 0 && stdout === "" ? undefined : "expected no check and no output",
              { ...process.env, PATH: `${shimDir}${delimiter}${process.env["PATH"] ?? ""}` },
            );
          } finally {
            rmSync(shimDir, { recursive: true, force: true });
          }
        }),
      ),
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
