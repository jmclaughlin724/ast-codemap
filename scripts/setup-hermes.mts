import { execFileSync, type ExecFileSyncOptions } from "node:child_process";
import { createHash } from "node:crypto";
import {
  appendFileSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { HERMES_IMPORTS_SHA256, HERMES_REVISION } from "./hermes-source.mts";

const root = resolve("target/python");
const source = join(root, "hermes-imports");
const cached = lstatSync(source, { throwIfNoEntry: false });
if (cached && !cached.isDirectory()) throw new Error(`Invalid Hermes import directory: ${source}`);
mkdirSync(root, { recursive: true });
const stage = mkdtempSync(join(root, ".hermes-"));
const candidate = cached ? source : join(stage, "imports");
let operation = cached ? "verify cached imports" : "fetch pinned source";
try {
  console.log(`Hermes ${HERMES_REVISION}: ${operation}`);
  if (!cached) {
    const options: ExecFileSyncOptions = {
      cwd: stage,
      stdio: "inherit",
      timeout: 180_000,
      env: { ...process.env, GIT_TERMINAL_PROMPT: "0" },
    };
    execFileSync("git", ["init", "--quiet"], options);
    execFileSync(
      "git",
      ["remote", "add", "origin", "https://github.com/NousResearch/hermes-agent.git"],
      options,
    );
    execFileSync(
      "git",
      ["fetch", "--no-tags", "--depth=1", "--filter=blob:none", "origin", HERMES_REVISION],
      options,
    );
    operation = "restore pinned Python packages";
    execFileSync(
      "git",
      ["restore", `--source=${HERMES_REVISION}`, "--worktree", "--", "agent", "hermes_cli"],
      options,
    );
    mkdirSync(candidate);
    for (const name of ["agent", "hermes_cli"])
      renameSync(join(stage, name), join(candidate, name));
  }
  operation = "verify Python package contents";
  const hash = createHash("sha256");
  for (const path of readdirSync(candidate, { recursive: true, encoding: "utf8" }).toSorted()) {
    const file = join(candidate, path);
    const stat = lstatSync(file);
    if (stat.isDirectory()) continue;
    if (!stat.isFile()) throw new Error(`Invalid Hermes package entry: ${path}`);
    hash
      .update(path)
      .update("\0")
      .update(createHash("sha256").update(readFileSync(file)).digest());
  }
  const actual = hash.digest("hex");
  if (actual !== HERMES_IMPORTS_SHA256)
    throw new Error(
      `Hermes imports SHA-256 mismatch: expected ${HERMES_IMPORTS_SHA256}, got ${actual}`,
    );
  operation = "install verified packages";
  if (!cached) renameSync(candidate, source);
  console.log(`Verified Hermes ${HERMES_REVISION} SHA-256 ${actual}`);
} catch (error) {
  const status =
    error instanceof Error &&
    "status" in error &&
    typeof error.status === "number" &&
    error.status > 0
      ? error.status
      : 1;
  const message = `Hermes ${HERMES_REVISION}: failed to ${operation} (exit ${String(status)}). See setup stderr.`;
  console.error(error);
  console.error(message);
  process.exitCode = status;
  const summary = process.env["GITHUB_STEP_SUMMARY"];
  if (summary) {
    console.error(`::error file=scripts/setup-hermes.mts,title=Hermes setup failed::${message}`);
    appendFileSync(summary, `${message}\n`);
  }
} finally {
  rmSync(stage, { recursive: true });
}
