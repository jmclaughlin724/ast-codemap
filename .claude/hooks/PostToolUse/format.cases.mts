/**
 * Cases of the `PostToolUse` `format` action, fed to the runner as Claude Code feeds them. Each case
 * writes an unformatted file under `target/hook-cases/`, which git ignores, and checks the file the
 * runner left.
 */

import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { editEvent, feed } from "../feed/runner.mts";
import { PROJECT_ROOT } from "../protocol/event.mts";

const DIR = join(PROJECT_ROOT, "target", "hook-cases", "format");

/** Writes `text` to `name`, feeds an edit of it to the runner, and returns the file it left. */
function formatted(name: string, text: string): string {
  mkdirSync(DIR, { recursive: true });
  const file = join(DIR, name);
  writeFileSync(file, text, "utf8");
  try {
    const out = feed("PostToolUse", JSON.stringify(editEvent(PROJECT_ROOT, file)));
    if (out.status !== 0 || out.stdout !== "") {
      throw new Error(
        `expected no output; status ${String(out.status)}: ${out.stdout}${out.stderr}`,
      );
    }
    return readFileSync(file, "utf8");
  } finally {
    rmSync(file, { force: true });
  }
}

export async function formatCases(): Promise<void> {
  await test("format runs oxfmt on an edited TypeScript file", () => {
    const text = formatted("spaced.mts", "export const  spaced=1\n");
    if (text !== "export const spaced = 1;\n") {
      throw new Error(`oxfmt did not format the file: ${JSON.stringify(text)}`);
    }
  });

  await test("format runs rustfmt with the crate's 2024 edition on an edited Rust file", () => {
    // A let chain parses only in Rust 2024, so this fails unless the edition reaches rustfmt.
    const text = formatted(
      "chain.rs",
      "pub fn f(a:Option<u8>,b:bool)->bool{if let Some(x)=a&&b{x>0}else{false}}\n",
    );
    if (!text.includes("if let Some(x) = a\n        && b\n")) {
      throw new Error(`rustfmt did not format the file with edition 2024: ${JSON.stringify(text)}`);
    }
  });
}
