#!/usr/bin/env oxnode
/**
 * Generate TypeScript types from every JSON Schema the repository owns or pins:
 *
 *   npm run types
 *
 * Output is `.ts`, not `.d.ts`, because `skipLibCheck` skips project `.d.ts` files too.
 */

import { globSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { compileFromFile } from "json-schema-to-typescript";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`Type generator must execute from a .mts module, got ${import.meta.filename}`);
}

const REPO_ROOT = resolve(import.meta.dirname, "..");
const OUT_DIR = join(REPO_ROOT, "docs", "_generated", "types");
const SCHEMA_SUFFIX = ".schema.json";

const schemaFiles = [
  ...globSync("docs/_generated/**/*.schema.json", { cwd: REPO_ROOT }),
  ...globSync("schemas/manifests/*.schema.json", { cwd: REPO_ROOT }),
  // The one schema under schemas/reports that no TypeScript declaration owns:
  // examples/agent_vs_codemap.rs derives it. The others are generated from scripts/report-types.ts.
  ...globSync("schemas/reports/visual-widgets.schema.json", { cwd: REPO_ROOT }),
].toSorted();
if (schemaFiles.length === 0) {
  throw new Error("No *.schema.json files found under docs/_generated or schemas/manifests");
}

rmSync(OUT_DIR, { recursive: true, force: true });
mkdirSync(OUT_DIR, { recursive: true });

await Promise.all(
  schemaFiles.map(async (schemaFile) => {
    const source = await compileFromFile(join(REPO_ROOT, schemaFile), {
      additionalProperties: false,
      bannerComment: "",
    });
    const outFile: `${string}.ts` = `${basename(schemaFile, SCHEMA_SUFFIX)}.schema.ts`;
    writeFileSync(join(OUT_DIR, outFile), source, "utf8");
  }),
);

console.log(`✓ Generated ${String(schemaFiles.length)} type modules in ${OUT_DIR}`);
