import { spawnSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, it, test } from "node:test";
import { deepStrictEqual } from "node:assert/strict";
import { RuleTester } from "oxlint/plugins-dev";
import config from "../.oxlintrc.json" with { type: "json" };
import plugin, { commentBudgetRule } from "./comments.mts";

RuleTester.describe = (text, fn) => {
  void describe(text, fn);
};
RuleTester.it = (text, fn) => {
  void it(text, fn);
};

const ROOT = resolve(import.meta.dirname, "..");
const plain = join(ROOT, "src", "plain.ts");
const listed = join(ROOT, "src", "listed.ts");

new RuleTester({ cwd: ROOT }).run(
  "comments/budget",
  commentBudgetRule(new Map([["src/listed.ts", 1]])),
  {
    valid: [
      { code: "export const a = 1;\n", filename: plain },
      { code: "#!/usr/bin/env node\nexport const a = 1;\n", filename: plain },
      { code: "// kept\nexport const a = 1;\n", filename: listed },
    ],
    invalid: [
      {
        code: "// note\nexport const a = 1;\n",
        filename: plain,
        errors: [
          {
            messageId: "over",
            line: 1,
            suggestions: [{ messageId: "remove", output: "\nexport const a = 1;\n" }],
          },
        ],
      },
      {
        code: "/* a */ export const a = 1; // b\n",
        filename: listed,
        errors: [
          {
            messageId: "over",
            column: 0,
            suggestions: [{ messageId: "remove", output: " export const a = 1; // b\n" }],
          },
          {
            messageId: "over",
            column: 28,
            suggestions: [{ messageId: "remove", output: "/* a */ export const a = 1; \n" }],
          },
        ],
      },
      {
        code: "export const a = 1;\n",
        filename: listed,
        errors: [{ messageId: "under", line: 1 }],
      },
    ],
  },
);

await test("every registered JS plugin has an enabled rule, and no rule names an unregistered plugin", () => {
  const native = new Set<string>(["eslint", ...config.plugins]);
  const namespaces = new Set(
    [...Object.keys(config.rules), ...config.overrides.flatMap((entry) => Object.keys(entry.rules))]
      .map((rule) => rule.split("/")[0] ?? "")
      .filter((name) => !native.has(name)),
  );
  deepStrictEqual(config.jsPlugins, [
    "./lint/comments.mts",
    { name: "eslint-js", specifier: "oxlint-plugin-eslint" },
  ]);
  deepStrictEqual(namespaces, new Set([plugin.meta?.name, "eslint-js"]));
});

await test("the repository's lint script reports a comment in a file outside the budget", () => {
  const dir = join(ROOT, "target", "lint-cases");
  mkdirSync(dir, { recursive: true });
  const file = join(dir, "commented.mts");
  writeFileSync(file, "// note\nexport const a = 1;\n");
  const result = spawnSync("npm", ["run", "--silent", "lint", "--", file], {
    cwd: ROOT,
    encoding: "utf8",
  });
  rmSync(dir, { recursive: true, force: true });
  if (result.status !== 1 || !result.stdout.includes("commented.mts:1:1: error comments(budget)")) {
    throw new Error(
      `expected a comments(budget) error; status ${String(result.status)}: ${result.stdout}${result.stderr}`,
    );
  }
});
