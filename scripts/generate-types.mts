#!/usr/bin/env oxnode

import { execFileSync } from "node:child_process";
import {
  existsSync,
  globSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { compileFromFile } from "json-schema-to-typescript";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`Type generator must execute from a .mts module, got ${import.meta.filename}`);
}

const REPO_ROOT = resolve(import.meta.dirname, "..");
const OUT_DIR = join(REPO_ROOT, "docs", "_generated", "types");
const SCHEMA_SUFFIX = ".schema.json";
const CHECK_MODE = process.argv.includes("--check");

const WIDGETS_SCHEMA = "schemas/reports/visual-widgets.schema.json";
if (!existsSync(join(REPO_ROOT, WIDGETS_SCHEMA))) {
  throw new Error(
    `Missing ${WIDGETS_SCHEMA}: run CODEMAP_WRITE_VISUAL_WIDGETS=1 cargo run --release --example agent_vs_codemap`,
  );
}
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

if (CHECK_MODE) {
  const scratchDir = mkdtempSync(join(tmpdir(), "codemap-types-check-"));
  try {
    await Promise.all(
      schemaFiles.map(async (schemaFile) => {
        const source = await compileFromFile(join(REPO_ROOT, schemaFile), {
          additionalProperties: false,
          bannerComment: "",
        });
        const outFile: `${string}.ts` = `${basename(schemaFile, SCHEMA_SUFFIX)}.schema.ts`;
        writeFileSync(join(scratchDir, outFile), source, "utf8");
      }),
    );
    execFileSync("npx", ["--no-install", "oxfmt", scratchDir], {
      cwd: REPO_ROOT,
      stdio: "inherit",
    });

    const expectedFiles = readdirSync(scratchDir).toSorted();
    const actualFiles = existsSync(OUT_DIR) ? readdirSync(OUT_DIR).toSorted() : [];
    const expectedSet = new Set(expectedFiles);
    const actualSet = new Set(actualFiles);
    const drifted: string[] = [];

    for (const file of expectedFiles) {
      if (!actualSet.has(file)) {
        drifted.push(`missing docs/_generated/types/${file}`);
        continue;
      }
      const expectedText = readFileSync(join(scratchDir, file), "utf8");
      const actualText = readFileSync(join(OUT_DIR, file), "utf8");
      if (expectedText !== actualText) {
        drifted.push(`outdated docs/_generated/types/${file}`);
      }
    }
    for (const file of actualFiles) {
      if (!expectedSet.has(file)) {
        drifted.push(`unexpected docs/_generated/types/${file}`);
      }
    }
    if (drifted.length > 0) {
      throw new Error(
        `docs/_generated/types is out of sync (run \`npm run types\`):\n${drifted.join("\n")}`,
      );
    }
    console.log(
      `✓ Verified ${String(expectedFiles.length)} generated type modules in docs/_generated/types`,
    );
  } finally {
    rmSync(scratchDir, { recursive: true, force: true });
  }
} else {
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
}
