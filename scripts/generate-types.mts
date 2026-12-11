#!/usr/bin/env oxnode
/**
 * Generate TypeScript types from every JSON Schema the repository owns or pins:
 *
 *   npm run types
 *
 * Output is `.ts`, not `.d.ts`, because `skipLibCheck` skips project `.d.ts` files too.
 */

import { existsSync, globSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { compileFromFile } from "json-schema-to-typescript";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`Type generator must execute from a .mts module, got ${import.meta.filename}`);
}

const REPO_ROOT = resolve(import.meta.dirname, "..");
const OUT_DIR = join(REPO_ROOT, "docs", "_generated", "types");
const SCHEMA_SUFFIX = ".schema.json";

// The one schema under schemas/reports that no TypeScript declaration owns:
// examples/agent_vs_codemap.rs derives it. The others are generated from scripts/report-types.ts.
const WIDGETS_SCHEMA = "schemas/reports/visual-widgets.schema.json";
if (!existsSync(join(REPO_ROOT, WIDGETS_SCHEMA))) {
  throw new Error(
    `Missing ${WIDGETS_SCHEMA}: run CODEMAP_WRITE_VISUAL_WIDGETS=1 cargo run --release --example agent_vs_codemap`,
  );
}
// Each pattern must match a schema, so a moved directory fails here instead of emitting no types.
const SCHEMA_GLOBS: readonly string[] = [
  "docs/_generated/**/*.schema.json",
  "schemas/manifests/*.schema.json",
];
const schemaFiles = [
  ...SCHEMA_GLOBS.flatMap((pattern) => {
    const found = globSync(pattern, { cwd: REPO_ROOT });
    if (found.length === 0) {
      throw new Error(`No schema matches ${pattern}`);
    }
    return found;
  }),
  WIDGETS_SCHEMA,
].toSorted();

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
