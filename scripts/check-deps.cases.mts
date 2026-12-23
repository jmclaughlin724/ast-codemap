import { parse } from "@astrojs/compiler/sync";
import { is } from "@astrojs/compiler/utils";
import { deepStrictEqual, strictEqual, throws } from "node:assert/strict";
import { test } from "node:test";
import {
  activePeerDependencies,
  checkDependencyHygiene,
  extractAstroScriptSrcs,
} from "./check-deps.mts";

await test("Astro parser distinguishes nested scripts, comments and dynamic sources", () => {
  const astro = [
    "---",
    'import { x } from "./scripts/a.ts";',
    "---",
    '<!-- <script src="ignored.ts"></script> -->',
    '<div data-info=">">{x}',
    '<script src="./scripts/widget.client.ts"></script>',
    "</div>",
    "<script src='./scripts/other.client.ts'></script>",
  ].join("\n");
  const { ast } = parse(astro, undefined);
  strictEqual(
    ast.children.find(is.frontmatter)?.value.trim(),
    'import { x } from "./scripts/a.ts";',
  );
  deepStrictEqual(extractAstroScriptSrcs(ast), [
    "./scripts/widget.client.ts",
    "./scripts/other.client.ts",
  ]);
  strictEqual(
    parse("<div>no frontmatter</div>", undefined).ast.children.find(is.frontmatter),
    undefined,
  );
  throws(() => extractAstroScriptSrcs(parse("<script src={dynamic}></script>", undefined).ast));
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

await test("activePeerDependencies excludes unused optional peers and checkDependencyHygiene audits schemas/package.json", () => {
  deepStrictEqual(
    activePeerDependencies(
      {
        peerDependencies: {
          "req-peer": "^1.0.0",
          "opt-unused": "^1.0.0",
          "opt-parent-dep": "^1.0.0",
          "opt-subpath": "^1.0.0",
        },
        peerDependenciesMeta: {
          "opt-unused": { optional: true },
          "opt-parent-dep": { optional: true },
          "opt-subpath": { optional: true },
        },
      },
      new Set(["opt-parent-dep"]),
      (peer) => peer === "opt-subpath",
    ),
    ["req-peer", "opt-parent-dep", "opt-subpath"],
  );
  const schemaIssues = checkDependencyHygiene({
    declaredDeps: [],
    usedExternalPkgs: [],
    usedNodeBuiltins: false,
    binLookup: new Map(),
    peerDepsLookup: new Map(),
    scriptCorpus: "",
    programRoots: [],
    entryRoots: [],
    resolvedEdges: new Map(),
    schemasDeclaredDeps: ["ts-json-schema-generator", "typescript", "dead-pkg"],
    schemasBinLookup: new Map([["ts-json-schema-generator", ["ts-json-schema-generator"]]]),
    schemasScriptCorpus: "ts-json-schema-generator -p foo.ts",
  });
  deepStrictEqual(schemaIssues, [
    "unused schemas/package.json dependency: dead-pkg",
    "schemas/package.json must not declare typescript",
  ]);
});
