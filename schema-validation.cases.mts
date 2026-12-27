import { deepStrictEqual, equal, ok, throws } from "node:assert/strict";
import {
  globSync,
  lstatSync,
  readFileSync,
  readdirSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, resolve } from "node:path";
import { test } from "node:test";
import { compile, compileFromFile } from "json-schema-to-typescript";
import { format } from "oxfmt";
import { ajvDraft07 } from "./schema-validation.mts";

const reportsDir = "schemas/reports";
const widgets = "visual-widgets.schema.json";
const docTypesDir = "docs/_generated/types";

function docUpdates(expected: string[], selector: string | undefined, ci: string | undefined) {
  if (selector === undefined) return [];
  ok(!ci, "CI must only verify generated declarations");
  const requested = selector.split(",");
  equal(realpathSync(docTypesDir), resolve(docTypesDir), "Unexpected linked declaration directory");
  for (const name of requested) {
    ok(expected.includes(name), `Unknown declaration: ${name}`);
    const file = lstatSync(`${docTypesDir}/${name}`, { throwIfNoEntry: false });
    if (file) ok(file.isFile() && file.nlink === 1, `Unsafe declaration output: ${name}`);
  }
  return requested;
}

void test("only named documentation outputs can be refreshed locally", () => {
  const names = ["example.input.schema.ts", "example.output.schema.ts"];
  deepStrictEqual(docUpdates(names, undefined, "true"), []);
  deepStrictEqual(docUpdates(names, names.join(","), undefined), names);
  throws(() => docUpdates(names, "../other.ts", undefined), { code: "ERR_ASSERTION" });
  throws(() => docUpdates(names, names.join(","), "true"), { code: "ERR_ASSERTION" });
});

function declaration(input: string): string {
  return `${basename(input, ".json")}.ts`;
}

function reportInputs(entries: string[]): string[] {
  ok(entries.includes(widgets), `Missing schema input: ${widgets}`);
  const inputs = entries.filter((entry) => entry.endsWith(".schema.json") && entry !== widgets);
  ok(inputs.length > 0, "Missing report schema inputs");
  deepStrictEqual(
    entries.filter((entry) => entry.endsWith(".ts")).toSorted(),
    inputs.map(declaration).toSorted(),
  );
  return inputs;
}

void test("report declarations match their sources, with visual widgets published only in docs", () => {
  const files = [widgets, "example.schema.json", "example.schema.ts"];
  deepStrictEqual(reportInputs(files), ["example.schema.json"]);
  throws(() => reportInputs([...files, "missing.schema.json"]), { code: "ERR_ASSERTION" });
  throws(() => reportInputs([...files, "orphan.schema.ts"]), { code: "ERR_ASSERTION" });
  throws(() => reportInputs([...files, declaration(widgets)]), { code: "ERR_ASSERTION" });
});

async function formatProjection(output: string, source: string): Promise<string> {
  const formatted = await format(output, source);
  deepStrictEqual(formatted.errors, [], output);
  return formatted.code;
}

void test("the documentation compiler reproduces every published TypeScript declaration", async () => {
  const inputs = [
    "docs/_generated/**/*.schema.json",
    "schemas/manifests/*.schema.json",
    `${reportsDir}/${widgets}`,
  ].flatMap((pattern) => {
    const files = globSync(pattern);
    ok(files.length > 0, `Missing schema inputs: ${pattern}`);
    return files;
  });
  const expected = inputs.map(declaration).toSorted();
  equal(new Set(expected).size, inputs.length, "Duplicate documentation declaration name");
  const requested = docUpdates(expected, process.env["CODEMAP_UPDATE_DOC_TYPE"], process.env["CI"]);
  const outputs = await Promise.all(
    inputs.map(async (input) => {
      const source = await compileFromFile(resolve(input), {
        additionalProperties: false,
        bannerComment: "",
      });
      const name = declaration(input);
      const path = `${docTypesDir}/${name}`;
      return { name, path, code: await formatProjection(path, source) };
    }),
  );
  for (const { name, path, code } of outputs) {
    if (requested.includes(name)) writeFileSync(path, code);
  }
  deepStrictEqual(readdirSync(docTypesDir).toSorted(), expected);
  for (const { path, code } of outputs) equal(readFileSync(path, "utf8"), code, path);
});

void test("the report compiler retains the CLI declaration names consumed by the validators", async () => {
  const reports = reportInputs(readdirSync(reportsDir));
  await Promise.all(
    reports.map(async (file) => {
      const input = `${reportsDir}/${file}`;
      const output = `${reportsDir}/${declaration(file)}`;
      const schema: unknown = JSON.parse(readFileSync(input, "utf8"));
      ok(schema && typeof schema === "object" && !Array.isArray(schema), input);
      equal(ajvDraft07.validateSchema(schema), true, input);
      const source = await compile(schema, input, {
        cwd: dirname(resolve(input)),
        unknownAny: true,
        bannerComment: "",
      });
      equal(readFileSync(output, "utf8"), await formatProjection(output, source), output);
    }),
  );
});
