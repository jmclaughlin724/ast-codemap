import { deepStrictEqual, equal, ok, throws } from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  closeSync,
  constants,
  fstatSync,
  globSync,
  linkSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  readdirSync,
  realpathSync,
  renameSync,
  rmSync,
  symlinkSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { test, type TestContext } from "node:test";
import { compile, compileFromFile } from "json-schema-to-typescript";
import { format } from "oxfmt";
import { ajvDraft07 } from "./schema-validation.mts";

import {
  agentRuns,
  callSummary,
  headlessPanels,
  type ComparisonCard,
  type QuotaCard,
} from "./components/benchmarks/content.ts";
import { agentRunTable, agentSummaryRows } from "./components/benchmarks/tables.ts";
import { report } from "./components/shared/measurements.ts";

void test("benchmark call counts agree with observed runs on cards and tables", () => {
  const hermes = report.agents.hermes;
  ok(hermes);
  const [missing] = agentRuns(hermes);
  ok(missing);
  const zero = {
    default: { ...missing.default, tool_calls: 0 },
    codemap: { ...missing.codemap, tool_calls: 0 },
  };
  const observed = {
    default: { ...missing.default, tool_calls: 3 },
    codemap: { ...missing.codemap, tool_calls: 1 },
  };
  equal(callSummary([zero]), "0 → 0 calls");
  equal(callSummary([observed, observed]), "6 → 2 calls");
  equal(callSummary([observed, missing]), "partial (1/2) → partial (1/2) calls");
  equal(callSummary([{ ...missing, default: zero.default }]), "0 → not recorded calls");
  const panels = headlessPanels((logo) => logo);
  for (const panel of panels) {
    const card: ComparisonCard | QuotaCard | undefined = panel.cards.find(
      (item) => item.name === hermes.name,
    );
    ok(card?.kind === "comparison");
    ok(card.turns.includes("calls not recorded"), JSON.stringify(card.breakdown));
    ok(card.breakdown.every((stat) => !stat.label.includes("Calls")));
  }
  const summary = agentSummaryRows().find((row) => row.name === hermes.name);
  ok(summary?.turns.includes("calls not recorded"));
  ok(agentRunTable(hermes.id).rows.every((row) => row.turnsCalls.includes("not recorded")));
});

void test("pinned local producers reproduce hook, tool and manifest schemas", (t) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "codemap-schema-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const cwd = join(root, "schemas");
  mkdirSync(cwd);
  symlinkSync(realpathSync("node_modules"), join(root, "node_modules"), "dir");
  const owner = "antigravity-hooks.ts";
  const source = readFileSync(join("schemas", owner), "utf8");
  writeFileSync(join(cwd, owner), source);
  writeFileSync(join(cwd, "package.json"), readFileSync("schemas/package.json"));
  const modules = realpathSync("schemas/node_modules");
  equal(
    realpathSync(join(modules, ".bin/ts-json-schema-generator")),
    realpathSync(join(modules, "ts-json-schema-generator/bin/ts-json-schema-generator.js")),
  );
  symlinkSync(modules, join(cwd, "node_modules"), "dir");
  execFileSync("npm", ["run", "generate:local"], { cwd });
  const compare = (file: string) => {
    const actual: unknown = JSON.parse(readFileSync(join(cwd, file), "utf8"));
    const expected: unknown = JSON.parse(readFileSync(join("schemas", file), "utf8"));
    deepStrictEqual(actual, expected, file);
  };
  for (const file of [
    "claude-code-hooks.schema.json",
    "claude-code-tools.schema.json",
    "antigravity-hooks.schema.json",
    "manifests/claude-sync-hook-output.schema.json",
    "manifests/claude-plugin-hooks.schema.json",
    "manifests/antigravity-hooks-manifest.schema.json",
  ])
    compare(file);
  writeFileSync(
    join(cwd, owner),
    `${source}\nexport interface AntigravityCommonInput { staleOwner: string }\n`,
  );
  execFileSync("npm", ["run", "generate:antigravity"], { cwd });
  throws(() => compare("antigravity-hooks.schema.json"), { code: "ERR_ASSERTION" });
});

const reportsDir = "schemas/reports";
const widgets = "visual-widgets.schema.json";
const docTypesDir = "docs/_generated/types";

function declarationFixture(t: TestContext) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "codemap-types-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const directory = join(root, "types");
  mkdirSync(directory);
  const names = ["a.schema.ts", "b.schema.ts"];
  for (const name of names) writeFileSync(join(directory, name), "old");
  const outputs = names.map((name) => ({ name, code: `new ${name}` }));
  return { root, directory, names, outputs, target: join(directory, "b.schema.ts") };
}

void test("documentation publication updates and creates selected outputs; verification is read-only", (t) => {
  const { root, directory, names, outputs, target } = declarationFixture(t);
  unlinkSync(target);
  throws(() => documentationCheck(directory, names, "a.schema.ts", undefined), {
    code: "ERR_ASSERTION",
  });
  const finish = documentationCheck(directory, names, names.join(","), undefined);
  finish(outputs);
  deepStrictEqual(readdirSync(root), ["types"]);
  deepStrictEqual(readdirSync(directory).toSorted(), names);
  for (const { name, code } of outputs) equal(readFileSync(join(directory, name), "utf8"), code);
  const state = () => names.map((name) => readDeclaration(join(directory, name)));
  const before = state();
  throws(() => finish(outputs), { code: "ERR_ASSERTION" });
  documentationCheck(directory, names, undefined, "true")(outputs);
  documentationCheck(directory, names, names.join(","), undefined)(outputs);
  throws(
    () =>
      documentationCheck(
        directory,
        names,
        undefined,
        undefined,
      )(outputs.map(({ name }) => ({ name, code: "different" }))),
    { code: "ERR_ASSERTION" },
  );
  deepStrictEqual(state(), before);
});

void test("documentation publication rejects linked declaration directories", (t) => {
  const { root, directory, names, outputs } = declarationFixture(t);
  const finish = documentationCheck(directory, names, names.join(","), undefined);
  const other = join(root, "other");
  renameSync(directory, other);
  symlinkSync(other, directory, "dir");
  throws(() => finish(outputs), { code: "ERR_ASSERTION" });
  for (const name of names) equal(readFileSync(join(other, name), "utf8"), "old");
});

function docUpdates(expected: string[], selector: string | undefined, ci: string | undefined) {
  if (selector === undefined) return [];
  ok(!ci, "CI must only verify generated declarations");
  const requested = selector.split(",");
  equal(new Set(requested).size, requested.length, "Duplicate declaration selector");
  for (const name of requested) ok(expected.includes(name), `Unknown declaration: ${name}`);
  return requested;
}

function directoryIdentity(directory: string) {
  equal(realpathSync(directory), resolve(directory), "Unexpected linked declaration directory");
  const stat = lstatSync(directory, { bigint: true });
  ok(stat.isDirectory(), directory);
  return { dev: stat.dev, ino: stat.ino };
}

function readDeclaration(path: string) {
  const stat = lstatSync(path, { bigint: true });
  ok(stat.isFile() && stat.nlink === 1n, `Unsafe declaration output: ${path}`);
  const fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const { dev, ino, mtimeNs, nlink, mode } = fstatSync(fd, { bigint: true });
    deepStrictEqual(
      [dev, ino, mtimeNs, nlink, mode],
      [stat.dev, stat.ino, stat.mtimeNs, 1n, stat.mode],
      path,
    );
    const bytes = readFileSync(fd);
    equal(fstatSync(fd, { bigint: true }).mtimeNs, mtimeNs, path);
    return { dev, ino, mtimeNs, mode, bytes };
  } finally {
    closeSync(fd);
  }
}

function documentationCheck(
  directory: string,
  expected: string[],
  selector: string | undefined,
  ci: string | undefined,
) {
  const requested = docUpdates(expected, selector, ci);
  const identity = directoryIdentity(directory);
  const assertDirectory = () => deepStrictEqual(directoryIdentity(directory), identity, directory);
  const inventory = () => {
    assertDirectory();
    const entries = readdirSync(directory);
    deepStrictEqual(
      [...new Set([...entries, ...requested])].toSorted(),
      expected,
      "Unexpected declaration inventory",
    );
    return new Map(entries.map((name) => [name, readDeclaration(join(directory, name))]));
  };
  const before = inventory();
  return (outputs: { name: string; code: string }[]) => {
    deepStrictEqual(
      outputs.map(({ name }) => name).toSorted(),
      expected,
      "Incomplete declaration compilation",
    );
    const changes = outputs.filter(({ name, code }) => {
      ok(code.trim(), `Empty declaration: ${name}`);
      if (before.get(name)?.bytes.equals(Buffer.from(code))) return false;
      ok(requested.includes(name), `Stale declaration: ${name}`);
      return true;
    });
    deepStrictEqual(inventory(), before, "Declarations changed during compilation");
    if (changes.length === 0) return;
    const stage = `${directory}.update`;
    mkdirSync(stage, { mode: 0o700 });
    const workspace = directoryIdentity(stage);
    const assertStage = () => deepStrictEqual(directoryIdentity(stage), workspace, stage);
    const undo: (() => void)[] = [];
    let preserve = false;
    try {
      const after = new Map(before);
      const staged = changes.map(({ name, code }) => {
        assertStage();
        const fresh = join(stage, name);
        writeFileSync(fresh, code, { flag: "wx" });
        const next = readDeclaration(fresh);
        deepStrictEqual(next.bytes, Buffer.from(code), name);
        after.set(name, next);
        return {
          path: join(directory, name),
          fresh,
          backup: `${fresh}.prior`,
          prior: before.get(name),
          next,
        };
      });
      deepStrictEqual(inventory(), before, "Declarations changed during staging");
      for (const { prior, path, backup } of staged) {
        if (!prior) continue;
        assertStage();
        assertDirectory();
        deepStrictEqual(readDeclaration(path), prior, path);
        renameSync(path, backup);
        undo.push(() => {
          linkSync(backup, path);
          unlinkSync(backup);
        });
        deepStrictEqual(readDeclaration(backup), prior, path);
      }
      for (const { path, fresh, next } of staged) {
        assertStage();
        assertDirectory();
        linkSync(fresh, path);
        unlinkSync(fresh);
        undo.push(() => {
          deepStrictEqual(readDeclaration(path), next, path);
          renameSync(path, fresh);
          deepStrictEqual(readDeclaration(fresh), next, path);
        });
      }
      deepStrictEqual(inventory(), after, "Unexpected published declarations");
      for (const { backup, prior } of staged)
        if (prior) deepStrictEqual(readDeclaration(backup), prior, backup);
    } catch (cause) {
      const failures: unknown[] = [];
      for (const restore of undo.toReversed()) {
        try {
          assertStage();
          assertDirectory();
          restore();
        } catch (error) {
          failures.push(error);
        }
      }
      if (failures.length) {
        preserve = true;
        throw new AggregateError(failures, `Declaration conflict; recover files from ${stage}`, {
          cause,
        });
      }
      throw cause;
    } finally {
      if (!preserve) {
        assertStage();
        rmSync(stage, { recursive: true });
      }
    }
  };
}

for (const conflict of [
  "changed contents",
  "replaced file",
  "replaced directory",
  "symlink",
  "hard link",
  "concurrent creation",
  "stale unselected output",
  "incomplete compilation",
  "empty declaration",
  "new directory entry",
]) {
  void test(`documentation publication refuses ${conflict} before writing`, (t) => {
    const { root, directory, names, outputs, target } = declarationFixture(t);
    if (conflict === "concurrent creation") unlinkSync(target);
    const finish = documentationCheck(
      directory,
      names,
      conflict === "stale unselected output" ? "a.schema.ts" : names.join(","),
      undefined,
    );
    const extra = join(root, "other");
    if (conflict === "changed contents" || conflict === "concurrent creation")
      writeFileSync(target, "edited");
    if (conflict === "replaced file") {
      writeFileSync(extra, "old");
      renameSync(extra, target);
    }
    if (conflict === "replaced directory") {
      renameSync(directory, extra);
      mkdirSync(directory);
      for (const name of names) renameSync(join(extra, name), join(directory, name));
    }
    if (conflict === "symlink") {
      renameSync(target, extra);
      symlinkSync(extra, target);
    }
    if (conflict === "hard link") linkSync(target, extra);
    if (conflict === "incomplete compilation") outputs.pop();
    if (conflict === "empty declaration") outputs.splice(1, 1, { name: "b.schema.ts", code: "" });
    if (conflict === "new directory entry") writeFileSync(join(directory, "extra.ts"), "extra");
    const state = () =>
      readdirSync(directory)
        .toSorted()
        .map((name) => [
          name,
          lstatSync(join(directory, name)).ino,
          readFileSync(join(directory, name), "utf8"),
        ]);
    const before = state();
    throws(() => finish(outputs), { code: "ERR_ASSERTION" });
    deepStrictEqual(state(), before);
  });
}

void test("documentation publication never reuses another update’s workspace", (t) => {
  const { directory, names, outputs } = declarationFixture(t);
  const finish = documentationCheck(directory, names, names.join(","), undefined);
  const stage = `${directory}.update`;
  mkdirSync(stage);
  const prior = join(stage, "a.schema.ts.prior");
  writeFileSync(prior, "pending recovery");
  throws(() => finish(outputs), { code: "EEXIST" });
  equal(readFileSync(prior, "utf8"), "pending recovery");
  for (const name of names) equal(readFileSync(join(directory, name), "utf8"), "old");
});

void test("only named documentation outputs can be refreshed locally", () => {
  const names = ["example.input.schema.ts", "example.output.schema.ts"];
  deepStrictEqual(docUpdates(names, undefined, "true"), []);
  deepStrictEqual(docUpdates(names, names.join(","), undefined), names);
  for (const invalid of ["../other.ts", "", "example.input.schema.ts,example.input.schema.ts"])
    throws(() => docUpdates(names, invalid, undefined), { code: "ERR_ASSERTION" });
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

function documentationInputs() {
  return [
    "docs/_generated/**/*.schema.json",
    "schemas/manifests/*.schema.json",
    `${reportsDir}/${widgets}`,
  ]
    .flatMap((pattern) => {
      const files = globSync(pattern);
      ok(files.length > 0, `Missing schema inputs: ${pattern}`);
      return files;
    })
    .toSorted();
}

void test("the documentation compiler reproduces every published TypeScript declaration", async () => {
  const inputs = documentationInputs();
  const expected = inputs.map(declaration).toSorted();
  equal(new Set(expected).size, inputs.length, "Duplicate documentation declaration name");
  const finish = documentationCheck(
    docTypesDir,
    expected,
    process.env["CODEMAP_UPDATE_DOC_TYPE"],
    process.env["CI"],
  );
  const outputs = await Promise.all(
    inputs.map(async (input) => {
      const source = await compileFromFile(resolve(input), {
        additionalProperties: false,
        bannerComment: "",
      });
      const name = declaration(input);
      const path = `${docTypesDir}/${name}`;
      return { name, code: await formatProjection(path, source) };
    }),
  );
  deepStrictEqual(documentationInputs(), inputs, "Schema inventory changed during compilation");
  finish(outputs);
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
