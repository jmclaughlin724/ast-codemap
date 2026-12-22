import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
} from "node:fs";
import { join, resolve } from "node:path";

import { HERMES_ARCHIVE_SHA256, HERMES_REVISION } from "./hermes-source.mts";

const root = resolve("target/python");
const source = join(root, "hermes-imports");
const archive = join(root, `hermes-${HERMES_ARCHIVE_SHA256}.tar.gz`);
mkdirSync(root, { recursive: true });
const stage = mkdtempSync(join(root, ".hermes-"));
const previous = join(stage, "previous");
let installed = false;
try {
  const download = join(stage, "download.tar.gz");
  const cached = existsSync(archive);
  if (!cached) {
    execFileSync(
      "curl",
      [
        "-q",
        "--fail",
        "--silent",
        "--show-error",
        "--retry",
        "5",
        "--max-time",
        "90",
        "--retry-max-time",
        "180",
        "--output",
        download,
        `https://codeload.github.com/NousResearch/hermes-agent/tar.gz/${HERMES_REVISION}`,
      ],
      { stdio: "inherit" },
    );
  }
  const bytes = readFileSync(cached ? archive : download);
  if (createHash("sha256").update(bytes).digest("hex") !== HERMES_ARCHIVE_SHA256) {
    throw new Error(`Hermes archive SHA-256 mismatch: ${cached ? archive : HERMES_REVISION}`);
  }
  const prefix = `hermes-agent-${HERMES_REVISION}`;
  execFileSync("tar", ["-xzf", "-", "-C", stage, `${prefix}/agent`, `${prefix}/hermes_cli`], {
    input: bytes,
  });
  const candidate = join(stage, prefix);
  for (const file of [
    "agent/context_references.py",
    "hermes_cli/plugin_events.py",
    "hermes_cli/plugin_session.py",
    "hermes_cli/plugins_context.py",
  ]) {
    if (!statSync(join(candidate, file)).isFile())
      throw new Error(`Invalid Hermes module: ${file}`);
  }
  if (!cached) renameSync(download, archive);
  if (existsSync(source)) renameSync(source, previous);
  try {
    renameSync(candidate, source);
    installed = true;
  } catch (error) {
    if (existsSync(previous)) renameSync(previous, source);
    throw error;
  }
} finally {
  if (installed || !existsSync(previous)) rmSync(stage, { recursive: true });
}
