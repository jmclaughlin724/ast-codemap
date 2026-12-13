import { deepStrictEqual, strictEqual } from "node:assert/strict";
import { test } from "node:test";
import {
  checkDependencyHygiene,
  extractAstroFrontmatter,
  extractAstroScriptSrcs,
} from "./check-deps.mts";

await test("extractAstroFrontmatter and extractAstroScriptSrcs parse Astro blocks without regex", () => {
  const astro = [
    "---",
    'import { x } from "./scripts/a.ts";',
    "---",
    "<div>{x}</div>",
    '<script src="./scripts/widget.client.ts"></script>',
    "<script src='./scripts/other.client.ts'></script>",
  ].join("\n");
  strictEqual(extractAstroFrontmatter(astro), 'import { x } from "./scripts/a.ts";');
  deepStrictEqual(extractAstroScriptSrcs(astro), [
    "./scripts/widget.client.ts",
    "./scripts/other.client.ts",
  ]);
  strictEqual(extractAstroFrontmatter("<div>no frontmatter</div>"), undefined);
});

await test("checkDependencyHygiene flags unused deps, unlisted imports, and unreachable files", () => {
  const issues = checkDependencyHygiene({
    declaredDeps: ["used-pkg", "cli-pkg", "peer-pkg", "unused-pkg", "@types/node"],
    usedExternalPkgs: ["used-pkg", "unlisted-pkg"],
    usedNodeBuiltins: true,
    binLookup: new Map([["cli-pkg", ["my-cli"]]]),
    peerDepsLookup: new Map([["used-pkg", ["peer-pkg"]]]),
    scriptCorpus: "my-cli --check",
    programRoots: ["scripts/entry.mts", "scripts/helper.ts", "scripts/orphan.ts"],
    entryRoots: ["scripts/entry.mts"],
    resolvedEdges: new Map([["scripts/entry.mts", ["scripts/helper.ts"]]]),
  });
  deepStrictEqual(issues, [
    "unused package.json dependency: unused-pkg",
    "unlisted external import not declared in package.json: unlisted-pkg",
    "unreachable TypeScript module (not imported from any entry): scripts/orphan.ts",
  ]);
});
