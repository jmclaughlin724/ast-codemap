import assert from "node:assert/strict";
import { test } from "node:test";
import { namesFile } from "./path-grading.mts";

const TRACKED = [
  "packages/react/src/React.js",
  "packages/react-dom/src/index.js",
  "packages/shared/src/index.js",
  "packages/shared/src/invariant.js",
  "src/foo.ts",
  "src/foo.tsx",
];

await test("namesFile matches exact paths, unique basenames, and disambiguated suffixes", () => {
  assert.equal(namesFile("Check React.js first.", "packages/react/src/React.js", TRACKED), true);
  assert.equal(
    namesFile("See `packages/react-dom/src/index.js`", "packages/react-dom/src/index.js", TRACKED),
    true,
  );
  assert.equal(
    namesFile("Only index.js is mentioned", "packages/react-dom/src/index.js", TRACKED),
    false,
  );
  assert.equal(
    namesFile("react-dom/src/index.js imports it", "packages/react-dom/src/index.js", TRACKED),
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
