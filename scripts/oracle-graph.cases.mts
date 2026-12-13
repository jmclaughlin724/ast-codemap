import { deepStrictEqual, strictEqual, throws } from "node:assert/strict";
import { after, test } from "node:test";
import { isModuleDeclaration, isStringLiteralLikeNode } from "tsrs/ast";
import type { Node, StringLiteralLikeNode } from "tsrs/ast";
import { API } from "tsrs/sync";
import {
  compare,
  discoverScriptExtensions,
  edgeWeight,
  extraRequireSpecifiers,
  gateMetrics,
  isGlobalAugmentation,
  mapPooled,
  pooled,
  referenceKind,
  sampleBySha256,
  scoreMetrics,
  stronglyConnected,
} from "./oracle-graph.mts";

const tsrsApi = new API();

after(() => {
  tsrsApi.close();
});

function specifiers(source: string): StringLiteralLikeNode[] {
  const found: StringLiteralLikeNode[] = [];
  const visit = (node: Node): void => {
    if (isStringLiteralLikeNode(node)) {
      found.push(node);
    }
    node.forEachChild(visit);
  };
  const retained = tsrsApi.createSourceFile("/case.ts", source);
  try {
    visit(retained.sourceFile);
  } finally {
    retained.dispose();
  }
  return found;
}

function kindOf(source: string): string {
  const [literal] = specifiers(source);
  if (literal === undefined) {
    throw new Error(`no string literal in ${source}`);
  }
  const { kind, symbols } = referenceKind(literal);
  return `${kind}:${String(symbols)}`;
}

void test("referenceKind classifies each import form and counts its symbols", () => {
  deepStrictEqual(
    [
      kindOf('import "./side";'),
      kindOf('import a, { b, c } from "./x";'),
      kindOf('import * as ns from "./x";'),
      kindOf('import type { A, B } from "./x";'),
      kindOf('export { a, b } from "./x";'),
      kindOf('export * from "./x";'),
      kindOf('export type { A } from "./x";'),
      kindOf('import x = require("./x");'),
      kindOf('const x = require("./x");'),
      kindOf('const x = import("./x");'),
      kindOf('type T = import("./x").T;'),
      kindOf('declare module "./x" { }'),
      kindOf('define(["./x"], function () {});'),
    ],
    [
      "static:1",
      "static:3",
      "static:1",
      "type:2",
      "re_export:2",
      "re_export:1",
      "type:1",
      "require:1",
      "require:1",
      "dynamic:1",
      "type:1",
      "type:1",
      "require:1",
    ],
  );
});

void test("referenceKind refuses a specifier in an unknown position", () => {
  const [literal] = specifiers('const x = "./x";');
  if (literal === undefined) {
    throw new Error("no string literal");
  }
  throws(
    () => referenceKind(literal),
    (err: unknown) => err instanceof Error && err.message.includes("no import kind"),
  );
});

void test("edgeWeight halves type-only imports", () => {
  strictEqual(edgeWeight({ kind: "type", symbols: 3 }), 1.5);
  strictEqual(edgeWeight({ kind: "static", symbols: 3 }), 3);
});

void test("stronglyConnected returns only cycles, each sorted", () => {
  const edges = new Map([
    ["a", ["b"]],
    ["b", ["c"]],
    ["c", ["a", "d"]],
    ["d", []],
    ["e", ["e"]],
  ]);
  deepStrictEqual(
    stronglyConnected(edges.keys(), (node) => edges.get(node) ?? []),
    [["a", "b", "c"]],
  );
});

void test("compare and pooled report precision and recall", () => {
  const first = compare("x", new Set(["a", "b"]), new Set(["b", "c"]));
  deepStrictEqual(
    [first.true_positives, first.false_positive_items, first.false_negative_items],
    [1, ["c"], ["a"]],
  );
  const second = compare("y", new Set(["d"]), new Set(["d"]));
  deepStrictEqual(pooled([first, second]), {
    true_positives: 2,
    false_positives: 1,
    false_negatives: 1,
    precision: 2 / 3,
    recall: 2 / 3,
  });
  strictEqual(compare("z", new Set(["a"]), new Set()).precision, null);
});

void test("scoreMetrics counts an empty side as a perfect score", () => {
  deepStrictEqual(scoreMetrics("m", { precision: null, recall: 0.5 }), [
    ["m.precision", 1],
    ["m.recall", 0.5],
  ]);
});

void test("gateMetrics fails a value below its floor or without one, and refuses a stale floor", () => {
  const gates = gateMetrics(
    [
      { metric: "a", floor: 0.5 },
      { metric: "b", floor: 0.9 },
    ],
    new Map([
      ["a", 0.5],
      ["b", 0.8],
      ["c", 1],
    ]),
  );
  deepStrictEqual(
    gates.map((gate) => [gate.metric, gate.passed]),
    [
      ["a", true],
      ["b", false],
      ["c", false],
    ],
  );
  throws(
    () => gateMetrics([{ metric: "gone", floor: 1 }], new Map()),
    (err: unknown) => err instanceof Error && err.message.includes("no longer measures: gone"),
  );
});

void test("sampleBySha256 picks the same sample for the same input", () => {
  const items = Array.from({ length: 50 }, (_, index) => `file-${String(index)}.ts`);
  deepStrictEqual(sampleBySha256(items, 5), sampleBySha256(items.toReversed(), 5));
  strictEqual(sampleBySha256(items, 5).length, 5);
});

void test("mapPooled keeps input order", async () => {
  deepStrictEqual(
    await mapPooled([3, 1, 2], 2, async (value) => {
      await new Promise((resolve) => {
        setTimeout(resolve, value);
      });
      return value * 10;
    }),
    [30, 10, 20],
  );
});

function isGlobalModuleDecl(source: string): boolean {
  const retained = tsrsApi.createSourceFile("/mod.ts", source);
  try {
    const first = retained.sourceFile.statements[0];
    if (first === undefined || !isModuleDeclaration(first)) {
      throw new Error(`expected ModuleDeclaration in ${source}`);
    }
    return isGlobalAugmentation(first, retained.sourceFile);
  } finally {
    retained.dispose();
  }
}

void test("isGlobalAugmentation distinguishes declare global from module and namespace declarations", () => {
  strictEqual(isGlobalModuleDecl("declare global { let x: number; }"), true);
  strictEqual(isGlobalModuleDecl("declare module global {}"), false);
  strictEqual(isGlobalModuleDecl("declare namespace global {}"), false);
  strictEqual(isGlobalModuleDecl("namespace Foo {}"), false);
});

void test("extraRequireSpecifiers extracts only unseen string-literal require calls", () => {
  const retained = tsrsApi.createSourceFile(
    "/req.ts",
    'import a from "./a";\nconst b = require("./b");\nconst c = require(dyn);\n',
  );
  try {
    const seen = new Set<number>(
      retained.sourceFile.imports.map((node) => node.getStart(retained.sourceFile)),
    );
    const extras = extraRequireSpecifiers(retained.sourceFile, seen);
    deepStrictEqual(
      extras.map((node) => node.text),
      ["./b"],
    );
    const allSeen = new Set<number>([
      ...seen,
      ...extras.map((node) => node.getStart(retained.sourceFile)),
    ]);
    deepStrictEqual(extraRequireSpecifiers(retained.sourceFile, allSeen), []);
  } finally {
    retained.dispose();
  }
});

void test("discoverScriptExtensions delegates supported JS/TS extensions to tsrs", () => {
  deepStrictEqual(
    discoverScriptExtensions([
      "src/a.ts",
      "src/b.tsx",
      "src/c.d.ts",
      "src/d.mts",
      "src/e.cts",
      "src/f.js",
      "src/g.jsx",
      "src/h.mjs",
      "src/i.cjs",
      "package.json",
      "tsconfig.tsbuildinfo",
      "README.md",
      "src/lib.rs",
    ]),
    [".cjs", ".cts", ".js", ".jsx", ".mjs", ".mts", ".ts", ".tsx"],
  );
});
