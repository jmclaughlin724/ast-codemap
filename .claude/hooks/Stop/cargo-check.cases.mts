import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { feed, stopEvent } from "../feed/runner.mts";
import { PROJECT_ROOT } from "../protocol/event.mts";
import { cargoCheck } from "./cargo-check.mts";

export async function cargoCheckCases(): Promise<void> {
  await test("cargo-check reports no findings when the workspace compiles", () => {
    const found = cargoCheck.findings(stopEvent(PROJECT_ROOT, false));
    if (found.length > 0) {
      throw new Error(`expected no cargo check errors, got: ${JSON.stringify(found)}`);
    }
  });

  await test("cargo-check blocks Stop when cargo clippy fails", () => {
    const shimDir = mkdtempSync(join(tmpdir(), "codemap-cargo-fail-"));
    try {
      const fakeCargo = join(shimDir, "cargo");
      writeFileSync(
        fakeCargo,
        "#!/bin/sh\necho 'error[E0308]: mismatched types' >&2\nexit 101\n",
        "utf8",
      );
      chmodSync(fakeCargo, 0o755);
      const env = {
        ...process.env,
        PATH: `${shimDir}${delimiter}${process.env["PATH"] ?? ""}`,
      };
      const out = feed("Stop", JSON.stringify(stopEvent(PROJECT_ROOT, false)), env);
      if (
        out.status !== 0 ||
        !out.stdout.includes("[Stop/cargo-check#cargo-clippy]") ||
        !out.stdout.includes("E0308") ||
        !out.stdout.includes('"decision":"block"')
      ) {
        throw new Error(
          `expected Stop to block on cargo clippy failure; status ${String(out.status)}: ${out.stdout}${out.stderr}`,
        );
      }
    } finally {
      rmSync(shimDir, { recursive: true, force: true });
    }
  });
}
