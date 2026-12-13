import assert from "node:assert/strict";
import { test } from "node:test";
import { parseCsvRow } from "./measure-history-oracle.mts";

void test("parseCsvRow preserves commas and escaped quotes inside RFC-4180 quoted fields", () => {
  assert.deepEqual(parseCsvRow('src/lib.rs,"Doe, Jane",12'), ["src/lib.rs", "Doe, Jane", "12"]);
  assert.deepEqual(parseCsvRow('"src/a""b.rs","O""Connor, Pat",3'), [
    'src/a"b.rs',
    'O"Connor, Pat',
    "3",
  ]);
  assert.deepEqual(parseCsvRow("a,b,"), ["a", "b", ""]);
  assert.throws(
    () => parseCsvRow('src/lib.rs,"unterminated'),
    (err: unknown) => err instanceof Error && err.message.includes("unterminated"),
  );
});
