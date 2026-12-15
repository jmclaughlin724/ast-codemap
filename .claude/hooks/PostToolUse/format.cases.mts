import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import { bashEvent, editEvent, feed } from "../feed/runner.mts";
import { PROJECT_ROOT } from "../protocol/event.mts";

const DIR = join(PROJECT_ROOT, "target", "hook-cases", "format");

const UNFORMATTED_TS = "export const  spaced=1\n";
const FORMATTED_TS = "export const spaced = 1;\n";
const UNFORMATTED_RS = "pub fn f(a:Option<u8>,b:bool)->bool{if let Some(x)=a&&b{x>0}else{false}}\n";
const FORMATTED_RS_CHAIN = "if let Some(x) = a\n        && b\n";

interface CaseFile {
  name: string;
  text: string;
}

async function formatted(
  files: CaseFile[],
  event: (paths: string[]) => PostToolUseHookInput,
  env?: NodeJS.ProcessEnv,
): Promise<string[]> {
  mkdirSync(DIR, { recursive: true });
  const paths = files.map(({ name, text }) => {
    const path = join(DIR, name);
    writeFileSync(path, text, "utf8");
    return path;
  });
  try {
    const out = await feed("PostToolUse", JSON.stringify(event(paths)), env);
    if (out.status !== 0 || out.stdout !== "") {
      throw new Error(
        `expected no output; status ${String(out.status)}: ${out.stdout}${out.stderr}`,
      );
    }
    return paths.map((path) => readFileSync(path, "utf8"));
  } finally {
    for (const path of paths) {
      rmSync(path, { force: true });
    }
  }
}

function editOf(paths: string[]): PostToolUseHookInput {
  const [path] = paths;
  if (path === undefined) {
    throw new Error("an Edit case names one file");
  }
  return editEvent(PROJECT_ROOT, path);
}

function findOnPath(command: string): string {
  const raw = process.env["PATH"] ?? "";
  for (const dir of raw.split(delimiter)) {
    if (dir === "") {
      continue;
    }
    const candidate = join(dir, command);
    if (existsSync(candidate)) {
      return candidate;
    }
  }
  throw new Error(`${command} not found on PATH`);
}

export async function formatCases(): Promise<void> {
  await test("PostToolUse format cases", { concurrency: true }, async (t) => {
    await Promise.all([
      t.test("format runs oxfmt on an edited TypeScript file", async () => {
        const [text] = await formatted([{ name: "spaced.mts", text: UNFORMATTED_TS }], editOf);
        if (text !== FORMATTED_TS) {
          throw new Error(`oxfmt did not format the file: ${JSON.stringify(text)}`);
        }
      }),
      t.test(
        "format runs rustfmt with the crate's 2024 edition on an edited Rust file",
        async () => {
          const [text] = await formatted([{ name: "chain.rs", text: UNFORMATTED_RS }], editOf);
          if (text === undefined || !text.includes(FORMATTED_RS_CHAIN)) {
            throw new Error(
              `rustfmt did not format the file with edition 2024: ${JSON.stringify(text)}`,
            );
          }
        },
      ),
      t.test(
        "format parses cargo metadata stdout cleanly when cargo emits stderr warnings",
        async () => {
          const realCargo = findOnPath("cargo");
          const shimDir = mkdtempSync(join(tmpdir(), "codemap-cargo-stderr-"));
          try {
            const shimCargo = join(shimDir, "cargo");
            writeFileSync(
              shimCargo,
              `#!/bin/sh\necho "warning: updating crates.io index" >&2\nexec ${JSON.stringify(realCargo)} "$@"\n`,
              "utf8",
            );
            chmodSync(shimCargo, 0o755);
            const env = {
              ...process.env,
              PATH: `${shimDir}${delimiter}${process.env["PATH"] ?? ""}`,
            };
            const [text] = await formatted(
              [{ name: "stderr-chain.rs", text: UNFORMATTED_RS }],
              editOf,
              env,
            );
            if (text === undefined || !text.includes(FORMATTED_RS_CHAIN)) {
              throw new Error(
                `rustfmt failed when cargo wrote to stderr before stdout JSON: ${JSON.stringify(text)}`,
              );
            }
          } finally {
            rmSync(shimDir, { recursive: true, force: true });
          }
        },
      ),
      t.test("format runs oxfmt and rustfmt on the files that bashEditDiff lists", async () => {
        const [ts, rs] = await formatted(
          [
            { name: "bash-spaced.mts", text: UNFORMATTED_TS },
            { name: "bash-chain.rs", text: UNFORMATTED_RS },
          ],
          (paths) =>
            bashEvent(PROJECT_ROOT, {
              stdout: "",
              stderr: "",
              interrupted: false,
              bashEditDiff: { changedFiles: paths },
            }),
        );
        if (ts !== FORMATTED_TS) {
          throw new Error(`oxfmt did not format the Bash-changed file: ${JSON.stringify(ts)}`);
        }
        if (rs === undefined || !rs.includes(FORMATTED_RS_CHAIN)) {
          throw new Error(`rustfmt did not format the Bash-changed file: ${JSON.stringify(rs)}`);
        }
      }),
      t.test("format ignores symlinks escaping the project root", async () => {
        const outsideDir = mkdtempSync(join(tmpdir(), "codemap-outside-"));
        const outsideFile = join(outsideDir, "escape.mts");
        writeFileSync(outsideFile, UNFORMATTED_TS, "utf8");
        mkdirSync(DIR, { recursive: true });
        const linkPath = join(DIR, "escape-link.mts");
        rmSync(linkPath, { force: true });
        symlinkSync(outsideFile, linkPath);
        try {
          const out = await feed("PostToolUse", JSON.stringify(editEvent(PROJECT_ROOT, linkPath)));
          if (out.status !== 0 || out.stdout !== "") {
            throw new Error(
              `expected silent ignore on escaping symlink: ${out.stdout}${out.stderr}`,
            );
          }
          const after = readFileSync(outsideFile, "utf8");
          if (after !== UNFORMATTED_TS) {
            throw new Error(`format modified file outside project via symlink: ${after}`);
          }
        } finally {
          rmSync(linkPath, { force: true });
          rmSync(outsideDir, { recursive: true, force: true });
        }
      }),
      t.test(
        "format accepts double-dot filenames inside the project root and dash-prefixed Rust files",
        async () => {
          const [dotTs, dashRs] = await formatted(
            [
              { name: "..dotfile.mts", text: UNFORMATTED_TS },
              { name: "-leading.rs", text: UNFORMATTED_RS },
            ],
            (paths) =>
              bashEvent(PROJECT_ROOT, {
                stdout: "",
                stderr: "",
                interrupted: false,
                bashEditDiff: { changedFiles: paths },
              }),
          );
          if (dotTs !== FORMATTED_TS) {
            throw new Error(`oxfmt skipped ..dotfile.mts: ${JSON.stringify(dotTs)}`);
          }
          if (dashRs === undefined || !dashRs.includes(FORMATTED_RS_CHAIN)) {
            throw new Error(`rustfmt failed on -leading.rs: ${JSON.stringify(dashRs)}`);
          }
        },
      ),
    ]);
  });
}
