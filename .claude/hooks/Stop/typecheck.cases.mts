import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { feed, stopEvent } from "../feed/runner.mts";
import { PROJECT_ROOT } from "../protocol/event.mts";

export async function typecheckCases(): Promise<void> {
  await test("a stop that a stop hook already continued runs no check and prints nothing", () => {
    const out = feed("Stop", JSON.stringify(stopEvent(PROJECT_ROOT, true)));
    if (out.status !== 0 || out.stdout !== "") {
      throw new Error(
        `expected no output; status ${String(out.status)}: ${out.stdout}${out.stderr}`,
      );
    }
  });

  await test("a stop on a tree that type-checks prints nothing", () => {
    const out = feed("Stop", JSON.stringify(stopEvent(PROJECT_ROOT, false)));
    if (out.status !== 0 || out.stdout !== "") {
      throw new Error(
        `expected no output (the tree must type-check); status ${String(out.status)}: ${out.stdout}${out.stderr}`,
      );
    }
  });

  await test("typecheck blocks Stop when npm run typecheck fails", () => {
    const shimDir = mkdtempSync(join(tmpdir(), "codemap-tsrs-fail-"));
    try {
      const fakeNpm = join(shimDir, "npm");
      writeFileSync(
        fakeNpm,
        '#!/bin/sh\nif [ "$3" = "typecheck" ]; then\n  echo "components/scripts/foo.ts(1,1): error TS2307: Cannot find module node:fs" >&2\n  exit 2\nfi\nexit 0\n',
        "utf8",
      );
      chmodSync(fakeNpm, 0o755);
      const env = {
        ...process.env,
        PATH: `${shimDir}${delimiter}${process.env["PATH"] ?? ""}`,
      };
      const out = feed("Stop", JSON.stringify(stopEvent(PROJECT_ROOT, false)), env);
      if (
        out.status !== 0 ||
        !out.stdout.includes("[Stop/typecheck#tsrs]") ||
        !out.stdout.includes("TS2307") ||
        !out.stdout.includes('"decision":"block"')
      ) {
        throw new Error(
          `expected Stop to block on typecheck failure; status ${String(out.status)}: ${out.stdout}${out.stderr}`,
        );
      }
    } finally {
      rmSync(shimDir, { recursive: true, force: true });
    }
  });
}
