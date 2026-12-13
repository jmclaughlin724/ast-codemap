import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { feed, stopEvent } from "../feed/runner.mts";
import { PROJECT_ROOT } from "../protocol/event.mts";
import { policy } from "./policy.mts";

export async function policyCases(): Promise<void> {
  await test("policy reports no findings on a clean repository", () => {
    const found = policy.findings(stopEvent(PROJECT_ROOT, false));
    if (found.length > 0) {
      throw new Error(`expected no policy findings, got: ${JSON.stringify(found)}`);
    }
  });

  await test("policy blocks Stop when a policy gate fails", () => {
    const shimDir = mkdtempSync(join(tmpdir(), "codemap-policy-fail-"));
    try {
      const fakeNpm = join(shimDir, "npm");
      writeFileSync(
        fakeNpm,
        '#!/bin/sh\nif [ "$3" = "check:policy" ]; then\n  echo "JS/TS/Astro AST policy violations: import rename alias" >&2\n  exit 1\nfi\nexit 0\n',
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
        !out.stdout.includes("[Stop/policy#check-policy]") ||
        !out.stdout.includes("import rename alias") ||
        !out.stdout.includes('"decision":"block"')
      ) {
        throw new Error(
          `expected Stop to block on policy failure; status ${String(out.status)}: ${out.stdout}${out.stderr}`,
        );
      }
    } finally {
      rmSync(shimDir, { recursive: true, force: true });
    }
  });
}
