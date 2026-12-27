import { deepStrictEqual, ok, strictEqual } from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { parseDocument } from "yaml";

function jobField(workflow: string, job: string, field: string) {
  const doc = parseDocument(readFileSync(`.github/workflows/${workflow}.yml`, "utf8"));
  deepStrictEqual(doc.errors, []);
  let value: unknown = doc.toJS({ mapAsMap: true });
  for (const key of ["jobs", job, field]) {
    ok(value instanceof Map);
    value = value.get(key);
  }
  return value;
}

function steps(workflow: string, job: string) {
  const value = jobField(workflow, job, "steps");
  ok(Array.isArray(value));
  return value.map((step: unknown): Map<unknown, unknown> => {
    ok(step instanceof Map);
    return step;
  });
}

function before(chain: Map<unknown, unknown>[], field: string, target: string) {
  const index = chain.findIndex((step) => step.get(field) === target);
  const guard = chain[index - 1];
  ok(guard, `Missing guard before ${target}`);
  return guard;
}

const pages = before(steps("docs", "deploy"), "id", "deployment");
const pins = steps("install-pins", "update");
const push = before(pins, "id", "existing");

void test("Pages and install pins recheck the selected identity immediately before each write", () => {
  deepStrictEqual(before(steps("docs", "build"), "id", "source"), pages);
  strictEqual(
    pages.get("if"),
    "inputs.release_tag || inputs.release_sha || inputs.release_run_id || inputs.release_attempt",
  );
  deepStrictEqual(
    pages.get("env"),
    new Map([
      ["GH_TOKEN", "${{ github.token }}"],
      ["TAG", "${{ inputs.release_tag }}"],
      ["SHA", "${{ inputs.release_sha }}"],
      ["RUN_ID", "${{ inputs.release_run_id }}"],
      ["ATTEMPT", "${{ inputs.release_attempt }}"],
    ]),
  );
  const initial = before(pins, "name", "Verify both registries against the published commit");
  strictEqual(initial.get("if"), "steps.pins.outputs.run_id != ''");
  deepStrictEqual(
    initial.get("env"),
    new Map([
      ["TAG", "${{ steps.pins.outputs.tag }}"],
      ["SHA", "${{ steps.pins.outputs.commit }}"],
      ["RUN_ID", "${{ steps.pins.outputs.run_id }}"],
      ["ATTEMPT", "${{ steps.pins.outputs.attempt }}"],
    ]),
  );
  strictEqual(push.get("if"), "steps.sync.outputs.changed == 'true'");
  strictEqual(push.get("run"), pages.get("run"));
  strictEqual(push.get("run"), initial.get("run"));
  deepStrictEqual(push.get("env"), initial.get("env"));
  deepStrictEqual(before(pins, "id", "opened"), push);
  deepStrictEqual(before(pins, "name", "Request auto-merge after CI"), push);
});

void test("release consumers follow successful publishers and both native smoke tests", () => {
  const targets = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
  const matrix = (job: string) => {
    const strategy = jobField("release", job, "strategy");
    ok(strategy instanceof Map);
    const entries: unknown = strategy.get("matrix");
    ok(entries instanceof Map);
    return entries;
  };
  deepStrictEqual(matrix("build").get("target"), targets);
  deepStrictEqual(matrix("smoke").get("include"), [
    new Map([
      ["os", "macos-latest"],
      ["target", targets[0]],
    ]),
    new Map([
      ["os", "macos-15-intel"],
      ["target", targets[1]],
    ]),
  ]);
  strictEqual(jobField("release", "smoke", "needs"), "build");
  deepStrictEqual(jobField("release", "github", "needs"), ["test", "smoke"]);
  strictEqual(jobField("release", "github", "if"), "github.event_name == 'push'");
  strictEqual(jobField("release", "crates-io", "needs"), "github");
  strictEqual(jobField("release", "mcp-registry", "needs"), "crates-io");
  strictEqual(jobField("release", "follow-up", "needs"), "mcp-registry");
  deepStrictEqual(matrix("follow-up").get("workflow"), ["docs.yml", "install-pins.yml"]);
});

void test("already-pinned releases verify both formula digests and reject interrupted downloads", (t) => {
  const sync: unknown = pins.find((step) => step.get("id") === "sync")?.get("run");
  ok(typeof sync === "string");
  const cwd = mkdtempSync(join(tmpdir(), "release-bytes-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const arm = "b94c946de56d6bd2d8c67cc675ba039d35178378e26138d44b38075d2e1ce602";
  const intel = "f762d0e742a88dee835234f797859e38478aa4715116b85790b33a0b61bf1fe0";
  const tag = "v1.0.0";
  const commit = "a".repeat(40);
  const catalog = JSON.stringify({ plugins: [{ source: { ref: tag, sha: commit } }] });
  for (const folder of [".claude-plugin", ".agents/plugins"]) {
    mkdirSync(join(cwd, folder), { recursive: true });
    writeFileSync(join(cwd, folder, "marketplace.json"), catalog);
  }
  mkdirSync(join(cwd, "Formula"));
  const mock = `
  gh() {
    case "$*" in
      'release download v1.0.0 --pattern SHA256SUMS --pattern codemap-aarch64-apple-darwin.tar.gz --pattern codemap-x86_64-apple-darwin.tar.gz --dir '"$assets")
        printf 'arm\\n' > "$assets/$arm_file"
        if [[ "$INTERRUPT" = yes ]]; then return 42; fi
        printf 'intel\\n' > "$assets/$intel_file"
        printf '%s  %s\\n' '${arm}' "$arm_file" '${intel}' "$intel_file" > "$assets/SHA256SUMS" ;;
      'release view --json tagName --jq .tagName') printf '%s\\n' "$TAG" ;;
      *) return 91 ;;
    esac
  }
  `;
  const check = (armDigest: string, intelDigest: string, status: number) => {
    const base = `https://example.invalid/example/project/releases/download/${tag}`;
    writeFileSync(
      join(cwd, "Formula/ast-codemap.rb"),
      `url "${base}/codemap-aarch64-apple-darwin.tar.gz"\nsha256 "${armDigest}"\nurl "${base}/codemap-x86_64-apple-darwin.tar.gz"\nsha256 "${intelDigest}"\n`,
    );
    const result = spawnSync("/bin/bash", ["--noprofile", "--norc", "-eo", "pipefail"], {
      cwd,
      input: mock + sync,
      encoding: "utf8",
      env: {
        TMPDIR: cwd,
        GITHUB_STEP_SUMMARY: join(cwd, "summary"),
        GITHUB_SERVER_URL: "https://example.invalid",
        GITHUB_REPOSITORY: "example/project",
        CURRENT: tag,
        TAG: tag,
        SHA: commit,
        INTERRUPT: status === 42 ? "yes" : "no",
      },
    });
    strictEqual(result.status, status, result.stderr);
  };
  check(arm, intel, 42);
  check(arm, intel, 0);
  check(intel, intel, 1);
  check(arm, arm, 1);
  strictEqual(readFileSync(join(cwd, "summary"), "utf8"), `Verified existing pins for ${tag}\n`);
});

const sha = "a".repeat(40);
const run = {
  id: 42,
  head_sha: sha,
  run_attempt: 2,
  event: "push",
  path: ".github/workflows/release.yml",
  repository: { full_name: "example/project" },
};
function publisher(job: string, attempt: number) {
  const name = jobField("release", job, "name");
  ok(typeof name === "string");
  return { name, run_id: run.id, head_sha: sha, run_attempt: attempt, conclusion: "success" };
}
const github = publisher("github", 1);
const crates = publisher("crates-io", 2);
const registry = publisher("mcp-registry", 2);

function jobPages(latest = crates, total = 4, prior = "failure") {
  return JSON.stringify([
    { total_count: total, jobs: [github, { ...crates, run_attempt: 1, conclusion: prior }] },
    { total_count: total, jobs: [registry, latest] },
  ]);
}

const responses = `
git() {
  test "$*" = 'ls-remote --exit-code https://example.invalid/example/project.git refs/tags/v1.0.0 refs/tags/v1.0.0^{}' || return 90
  printf '%s\\trefs/tags/v1.0.0\\n' "$REMOTE"
}
gh() {
  case "$*" in
    'api --paginate --slurp repos/example/project/actions/runs/42/jobs?filter=all&per_page=100') printf '%s\\n' "$JOBS" ;;
    'api repos/example/project/actions/runs/42') printf '%s\\n' "$RUN" ;;
    'release view --repo example/project --json tagName --jq .tagName') printf '%s\\n' "$LATEST" ;;
    *) return 91 ;;
  esac
}
`;

void test("the release predicate accepts retained publishers but rejects stale or incomplete evidence", () => {
  const predicate = pages.get("run");
  ok(typeof predicate === "string");
  const cwd = mkdtempSync(join(tmpdir(), "release-identity-"));
  try {
    const check = (changes: NodeJS.ProcessEnv, expected: number) => {
      const result = spawnSync("/bin/bash", ["--noprofile", "--norc", "-eo", "pipefail"], {
        cwd,
        encoding: "utf8",
        input: responses + predicate,
        env: {
          GITHUB_SERVER_URL: "https://example.invalid",
          GITHUB_REPOSITORY: run.repository.full_name,
          GITHUB_REF: "refs/heads/master",
          TAG: "v1.0.0",
          SHA: sha,
          RUN_ID: "42",
          ATTEMPT: "2",
          REMOTE: sha,
          LATEST: "v1.0.0",
          RUN: JSON.stringify(run),
          JOBS: jobPages(),
          ...changes,
        },
      });
      strictEqual(result.status, expected, JSON.stringify({ changes, stderr: result.stderr }));
    };
    check({}, 0);
    check({ RUN: JSON.stringify({ ...run, run_attempt: 3 }) }, 1);
    check({ RUN: JSON.stringify({ ...run, id: 43 }) }, 1);
    check({ REMOTE: "b".repeat(40) }, 1);
    check({ LATEST: "v1.0.1" }, 1);
    check({ JOBS: jobPages({ ...crates, conclusion: "failure" }, 4, "success") }, 1);
    check({ JOBS: jobPages({ ...crates, run_id: 43 }) }, 1);
    check({ JOBS: jobPages({ ...crates, run_attempt: 3 }) }, 1);
    check({ JOBS: jobPages(crates, 5) }, 1);
    for (const field of ["TAG", "SHA", "RUN_ID", "ATTEMPT"]) check({ [field]: "" }, 1);
  } finally {
    rmSync(cwd, { recursive: true });
  }
});
