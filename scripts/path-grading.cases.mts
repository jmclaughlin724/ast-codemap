import assert from "node:assert/strict";
import { test } from "node:test";
import { namesFile } from "./path-grading.mts";

const TRACKED = [
  "packages/grafana-ui/src/Theme.ts",
  "packages/grafana-data/src/index.ts",
  "packages/grafana-runtime/src/index.ts",
  "packages/grafana-runtime/src/config.ts",
  "src/foo.ts",
  "src/foo.tsx",
];

await test("namesFile matches exact paths, unique basenames, and disambiguated suffixes", () => {
  assert.equal(
    namesFile("Check Theme.ts first.", "packages/grafana-ui/src/Theme.ts", TRACKED),
    true,
  );
  assert.equal(
    namesFile(
      "See `packages/grafana-data/src/index.ts`",
      "packages/grafana-data/src/index.ts",
      TRACKED,
    ),
    true,
  );
  assert.equal(
    namesFile("Only index.ts is mentioned", "packages/grafana-data/src/index.ts", TRACKED),
    false,
  );
  assert.equal(
    namesFile(
      "grafana-data/src/index.ts imports it",
      "packages/grafana-data/src/index.ts",
      TRACKED,
    ),
    true,
  );
});

await test("namesFile handles sentence periods, ellipses, brackets, and line suffixes", () => {
  assert.equal(namesFile("Updated src/foo.ts...", "src/foo.ts", TRACKED), true);
  assert.equal(namesFile("Updated [src/foo.ts]:42", "src/foo.ts", TRACKED), true);
  assert.equal(namesFile("See (src/foo.ts) for details.", "src/foo.ts", TRACKED), true);
  assert.equal(namesFile("Edited src/foo.tsx", "src/foo.ts", TRACKED), false);
  assert.equal(namesFile("Edited bar_foo.ts", "src/foo.ts", TRACKED), false);
});

await test("namesFile throws when target is not a tracked file", () => {
  assert.throws(
    () => namesFile("src/missing.ts", "src/missing.ts", TRACKED),
    (err: unknown) =>
      err instanceof Error && err.message.includes("is not one tracked file of the corpus"),
  );
});
