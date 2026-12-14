#!/usr/bin/env oxnode

import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { format } from "oxfmt";
import { codemapVersion } from "./codemap-queries.mts";
import { BENCH_ROOT, CODEMAP_BIN, corpusByName, corpusDir, ensureCorpus } from "./corpora.mts";
import {
  MAX_OUTPUT_BYTES,
  REPO_ROOT,
  VSCODE_COMMIT,
  VSCODE_REPO,
  readVisualWidgets,
} from "./generated-inputs.mts";
import { snapshot } from "./index-snapshot.mts";
import { compare } from "./oracle-graph.mts";
import type { DifferentialCorpus, DifferentialReport, DifferentialStep } from "./report-types.ts";
import { ajv2020, validateDifferentialReport } from "./validators.mts";

const OUT_FILE = join(REPO_ROOT, "docs", "_generated", "differential-sync.json");
const STEPS = 20;
const SAMPLE = 20;
const GRAFANA_REPO = readVisualWidgets().corpus.repo;
const GRAFANA_COMMIT = readVisualWidgets().corpus.commit;
const CHECKOUT_FLAGS = [
  "-c",
  "advice.detachedHead=false",
  "-c",
  "filter.lfs.smudge=",
  "-c",
  "filter.lfs.process=",
  "-c",
  "filter.lfs.required=false",
];

function git(dir: string, args: string[]): string {
  return execFileSync("git", ["-C", dir, ...args], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  }).trim();
}

function codemap(dir: string, args: string[]): void {
  execFileSync(CODEMAP_BIN, [...args, "--root", dir], { stdio: ["ignore", "ignore", "inherit"] });
}

function hasCommit(dir: string, commit: string): boolean {
  return (
    spawnSync("git", ["-C", dir, "cat-file", "-e", `${commit}^{commit}`], { stdio: "ignore" })
      .status === 0
  );
}

function shallowBase(name: string, repo: string, commit: string): string {
  const dir = join(BENCH_ROOT, `${name}-differential-base`);
  if (!existsSync(join(dir, ".git"))) {
    execFileSync("git", ["init", "-q", dir]);
  }
  if (!hasCommit(dir, commit)) {
    git(dir, ["fetch", "-q", "--depth", String(STEPS + 6), `https://github.com/${repo}`, commit]);
    git(dir, ["update-ref", "refs/heads/pinned", commit]);
  }
  return dir;
}

function prepare(base: string, dir: string, first: string): void {
  if (!existsSync(join(dir, ".git"))) {
    execFileSync("git", ["clone", "-q", "--local", "--no-checkout", base, dir]);
  } else if (!hasCommit(dir, first)) {
    git(dir, ["fetch", "-q", base, first]);
  }
  git(dir, [...CHECKOUT_FLAGS, "checkout", "-q", "--force", "--detach", first]);
  rmSync(join(dir, ".codemap"), { recursive: true, force: true });
  if (!existsSync(join(dir, ".codemap.toml"))) {
    codemap(dir, ["init"]);
  }
  codemap(dir, ["index", "--full"]);
}

function differentialCorpus(
  name: string,
  repo: string,
  base: string,
  pinned: string,
): DifferentialCorpus {
  const commits = git(base, ["rev-list", "--first-parent", "-n", String(STEPS + 1), pinned])
    .split("\n")
    .toReversed();
  const [first, ...rest] = commits;
  if (first === undefined || rest.length === 0) {
    throw new Error(`${base} has no first-parent history before ${pinned}`);
  }
  const incremental = join(BENCH_ROOT, `${name}-incremental`);
  const rebuild = join(BENCH_ROOT, `${name}-rebuild`);
  prepare(base, incremental, first);
  prepare(base, rebuild, first);
  let previous = first;
  const steps: DifferentialStep[] = rest.map((commit) => {
    for (const dir of [incremental, rebuild]) {
      git(dir, [...CHECKOUT_FLAGS, "checkout", "-q", "--force", "--detach", commit]);
    }
    codemap(incremental, ["index"]);
    codemap(rebuild, ["index", "--full"]);
    const result = compare("incremental sync", snapshot(rebuild), snapshot(incremental));
    const changed = git(incremental, ["diff", "--name-only", previous, commit])
      .split("\n")
      .filter((line) => line !== "").length;
    previous = commit;
    return {
      commit,
      changed_files: changed,
      rows: result.oracle_count,
      differences: result.false_positives + result.false_negatives,
      incremental_only: result.false_positive_items.slice(0, SAMPLE),
      rebuild_only: result.false_negative_items.slice(0, SAMPLE),
    };
  });
  return { name, repo, commits: commits.length, steps };
}

const corpora: DifferentialCorpus[] = [
  differentialCorpus(
    "grafana",
    GRAFANA_REPO,
    shallowBase("grafana", GRAFANA_REPO, GRAFANA_COMMIT),
    GRAFANA_COMMIT,
  ),
  differentialCorpus(
    "vscode",
    VSCODE_REPO,
    shallowBase("vscode", VSCODE_REPO, VSCODE_COMMIT),
    VSCODE_COMMIT,
  ),
  ...["requests", "fzf", "ripgrep"].map((name) => {
    const corpus = corpusByName(name);
    ensureCorpus(corpus);
    return differentialCorpus(corpus.name, corpus.repo, corpusDir(corpus), corpus.commit);
  }),
];
const report: DifferentialReport = {
  generated_at: new Date().toISOString(),
  codemap_version: codemapVersion(),
  corpora,
};
if (!validateDifferentialReport(report)) {
  throw new Error(
    `differential report fails its schema: ${ajv2020.errorsText(validateDifferentialReport.errors)}`,
  );
}
const formatted = await format(OUT_FILE, JSON.stringify(report));
if (formatted.errors.length > 0) {
  throw new Error(`oxfmt could not format ${OUT_FILE}: ${JSON.stringify(formatted.errors)}`);
}
writeFileSync(OUT_FILE, formatted.code);
console.log(`wrote ${OUT_FILE}`);
const differing = corpora.flatMap((corpus) =>
  corpus.steps
    .filter((step) => step.differences > 0)
    .map((step) => `${corpus.name} ${step.commit}: ${String(step.differences)} rows differ`),
);
for (const line of differing) {
  console.error(`incremental sync differs from a full rebuild: ${line}`);
}
if (differing.length > 0) {
  process.exitCode = 1;
}
