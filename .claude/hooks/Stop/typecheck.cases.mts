/**
 * Cases of the `Stop` `typecheck` action, fed to the runner as Claude Code feeds them.
 */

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
}
