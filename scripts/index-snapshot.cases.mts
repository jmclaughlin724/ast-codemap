import { strictEqual } from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { after, beforeEach, test } from "node:test";
import { CODEMAP_BIN } from "./corpora.mts";
import { indexFile, snapshot } from "./index-snapshot.mts";
import { compare } from "./oracle-graph.mts";

const scratch = mkdtempSync(join(tmpdir(), "codemap-snapshot-"));
after(() => {
  rmSync(scratch, { recursive: true, force: true });
});

function run(command: string, args: string[]): void {
  execFileSync(command, args, { stdio: ["ignore", "ignore", "inherit"] });
}

function fullIndex(root: string): void {
  run(CODEMAP_BIN, ["index", "--full", "--root", root]);
}

const origin = join(scratch, "origin");
run("git", ["init", "-q", origin]);
writeFileSync(join(origin, "a.ts"), 'import { b } from "./b";\nexport const a = b + 1;\n');
writeFileSync(
  join(origin, "b.ts"),
  "export const b = 1;\nexport function twice(x: number) {\n  return x * 2;\n}\n",
);
run("git", ["-C", origin, "add", "."]);
run("git", [
  "-C",
  origin,
  "-c",
  "user.name=case",
  "-c",
  "user.email=case@example.invalid",
  "commit",
  "-q",
  "-m",
  "init",
]);
const clone = join(scratch, "clone");
run("git", ["clone", "-q", "--local", origin, clone]);
for (const root of [origin, clone]) {
  run(CODEMAP_BIN, ["init", "--root", root]);
}
fullIndex(origin);

beforeEach(() => {
  fullIndex(clone);
});

function differencesAfter(change: string): number {
  if (change !== "") {
    const db = new DatabaseSync(indexFile(clone));
    try {
      db.exec(change);
    } finally {
      db.close();
    }
  }
  const result = compare("clone", snapshot(origin), snapshot(clone));
  return result.false_positives + result.false_negatives;
}

void test("two clones of one commit at different paths give the same snapshot", () => {
  strictEqual(differencesAfter(""), 0);
  strictEqual(snapshot(origin).size > 0, true);
});

void test("a deleted import row is a difference", () => {
  strictEqual(
    differencesAfter("DELETE FROM imports WHERE rowid = (SELECT min(rowid) FROM imports)"),
    1,
  );
});

void test("a duplicated symbol row is a difference", () => {
  strictEqual(
    differencesAfter(
      "INSERT INTO symbols (file_id, name, kind, line, end_line, exported, signature) SELECT file_id, name, kind, line, end_line, exported, signature FROM symbols LIMIT 1",
    ),
    1,
  );
});

void test("a stale file hash is a difference", () => {
  strictEqual(differencesAfter("UPDATE files SET hash = x'00' WHERE path = 'b.ts'"), 2);
});

void test("a changed history count is a difference", () => {
  strictEqual(differencesAfter("UPDATE file_revs SET revs = revs + 1 WHERE path = 'a.ts'"), 2);
});
