import { deepStrictEqual, equal, ok } from "node:assert/strict";
import { globSync, readFileSync, readdirSync } from "node:fs";
import { basename, dirname, resolve } from "node:path";
import { test } from "node:test";
import { compile, compileFromFile } from "json-schema-to-typescript";
import { format } from "oxfmt";
import { ajvDraft07 } from "./schema-validation.mts";

async function compareProjection(output: string, source: string): Promise<void> {
  const formatted = await format(output, source);
  deepStrictEqual(formatted.errors, [], output);
  equal(readFileSync(output, "utf8"), formatted.code, output);
}

void test("the documentation compiler reproduces every published TypeScript declaration", async () => {
  const inputs = [
    "docs/_generated/**/*.schema.json",
    "schemas/manifests/*.schema.json",
    "schemas/reports/visual-widgets.schema.json",
  ].flatMap((pattern) => {
    const files = globSync(pattern);
    ok(files.length > 0, `Missing schema inputs: ${pattern}`);
    return files;
  });
  const outputs = inputs.map((input) => `${basename(input, ".json")}.ts`);
  const directory = "docs/_generated/types";
  deepStrictEqual(outputs.toSorted(), readdirSync(directory).toSorted());
  await Promise.all(
    inputs.map(async (input) => {
      const source = await compileFromFile(resolve(input), {
        additionalProperties: false,
        bannerComment: "",
      });
      await compareProjection(`${directory}/${basename(input, ".json")}.ts`, source);
    }),
  );
});

void test("the report compiler retains the CLI declaration names consumed by the validators", async () => {
  const reports = globSync("schemas/reports/*.schema.ts");
  ok(reports.length > 0);
  await Promise.all(
    reports.map(async (output) => {
      const input = `${output.slice(0, -3)}.json`;
      const schema: unknown = JSON.parse(readFileSync(input, "utf8"));
      ok(schema && typeof schema === "object" && !Array.isArray(schema), input);
      equal(ajvDraft07.validateSchema(schema), true, input);
      const source = await compile(schema, input, {
        cwd: dirname(resolve(input)),
        unknownAny: true,
        bannerComment: "",
      });
      await compareProjection(output, source);
    }),
  );
});
