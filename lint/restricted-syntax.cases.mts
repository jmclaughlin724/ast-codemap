import { spawnSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { test } from "node:test";
import { deepStrictEqual, strictEqual } from "node:assert/strict";
import oxlintPackage from "oxlint/package.json" with { type: "json" };
import pluginPackage from "oxlint-plugin-eslint/package.json" with { type: "json" };

const ROOT = resolve(import.meta.dirname, "..");
const RULE = "eslint-js(no-restricted-syntax)";

const REFUSED = [
  'export const isText = (value: unknown): value is string => typeof value === "string";',
  "export function check(value: unknown): asserts value is number {",
  '  if (typeof value !== "number") throw new Error("not a number");',
  "}",
  "export class Box { isEmpty(): this is { size: 0 } { return true; } }",
  "declare const ajv: { compile<T>(schema: object): T };",
  'export const unchecked = ajv.compile<{ count: number }>({ type: "object" });',
  "declare function take(values: readonly string[]): void;",
  'take(["a"] as const);',
  "type Fn = () => number;",
  "export type FromAlias = ReturnType<Fn>;",
  "export type Wrapped = Awaited<Promise<number>>;",
];

const ALLOWED = [
  "declare const ajv: { compile<T>(schema: object): T };",
  "declare const generated: object;",
  "declare const pending: Promise<number>;",
  "declare function load(): Promise<{ id: string }>;",
  'export const inferred = (value: unknown) => typeof value === "string";',
  'export const viaRef = ajv.compile<{ count: number }>({ $ref: "defs#/definitions/Count" });',
  "export const viaGenerated = ajv.compile<{ count: number }>(generated);",
  'export const LEVELS = ["low", "high"] as const;',
  "export type Loaded = Awaited<ReturnType<typeof load>>;",
  "export type First = Parameters<typeof load>;",
  "export type Value = Awaited<typeof pending>;",
];

function flaggedLines(output: string, file: string): number[] {
  const shown = relative(ROOT, file);
  return output
    .split("\n")
    .filter((line) => line.startsWith(`${shown}:`) && line.includes(`error ${RULE}`))
    .map((line) => Number(line.slice(shown.length + 1).split(":")[0]))
    .toSorted((a, b) => a - b);
}

await test("oxlint-plugin-eslint is pinned to the installed oxlint version", () => {
  strictEqual(pluginPackage.version, oxlintPackage.version);
});

await test("the lint script refuses each restricted form and allows each owned alternative", () => {
  const dir = join(ROOT, "target", "lint-cases-syntax");
  mkdirSync(dir, { recursive: true });
  const refused = join(dir, "refused.mts");
  const allowed = join(dir, "allowed.mts");
  writeFileSync(refused, `${REFUSED.join("\n")}\n`);
  writeFileSync(allowed, `${ALLOWED.join("\n")}\n`);
  const result = spawnSync("npm", ["run", "--silent", "lint", "--", refused, allowed], {
    cwd: ROOT,
    encoding: "utf8",
  });
  rmSync(dir, { recursive: true, force: true });
  const output = `${result.stdout}${result.stderr}`;
  strictEqual(result.status, 1, output);
  deepStrictEqual(flaggedLines(output, refused), [1, 2, 5, 7, 9, 11, 12], output);
  deepStrictEqual(flaggedLines(output, allowed), [], output);
});
