import { deepStrictEqual, equal, ok, throws } from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { isAbsolute, resolve } from "node:path";
import { test } from "node:test";
import { ajv2020, validateDiagnostics } from "../schema-validation.mts";

function assertCleanDiagnostics(report: unknown) {
  if (!validateDiagnostics(report)) {
    throw new Error(`Invalid diagnostics: ${ajv2020.errorsText(validateDiagnostics.errors)}`);
  }
  equal(report.path_prefix, null, "scoped diagnostics");
  equal(report.coverage_complete, true, "incomplete coverage");
  equal(report.truncated, false, "truncated page");
  equal(report.next_cursor, null, "unread page");
  equal(report.required_max_chars, null, "insufficient budget");
  equal(report.unparsed_count, 0, "unparsed files");
  equal(report.parse_error_count, 0, "parse errors");
  const counts = new Map<string, number>();
  for (const [category, findings] of Object.entries(report)) {
    if (!Array.isArray(findings)) continue;
    deepStrictEqual(findings, [], category);
    if (category !== "index_notes") counts.set(category, 0);
  }
  const expected = Object.fromEntries(counts);
  deepStrictEqual(report.totals, expected, "diagnostic totals");
  deepStrictEqual(report.omitted, expected, "omitted diagnostics");
  return report;
}

void test("the selected CLI reports a complete, clean repository", () => {
  const binary = process.env["CODEMAP_BIN"];
  ok(binary && isAbsolute(binary), "CODEMAP_BIN must be the absolute path to the verified CLI");
  const output = execFileSync(binary, ["diagnostics", "--json"], {
    cwd: resolve(import.meta.dirname, ".."),
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    timeout: 120_000,
  });
  const report = assertCleanDiagnostics(JSON.parse(output));
  for (const change of [
    { coverage_complete: "true" },
    { coverage_complete: false },
    { path_prefix: "src" },
    { truncated: true },
    { next_cursor: "more" },
    { required_max_chars: 4096 },
    { parse_error_count: 1 },
    { index_notes: ["partial"] },
    { import_cycles: [["a", "b"]] },
    { totals: {} },
    { omitted: { ...report.omitted, unparsed_files: 1 } },
  ]) {
    throws(() => assertCleanDiagnostics({ ...report, ...change }), JSON.stringify(change));
  }
});
