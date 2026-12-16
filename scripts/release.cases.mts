import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { Octokit } from "@octokit/rest";
import type { VisualWidgets } from "../docs/_generated/types/visual-widgets.schema.ts";
import { REPO_ROOT } from "./generated-inputs.mts";
import {
  VERIFY_NPM_SCRIPTS,
  assertClaudePluginVersions,
  assertInstalledAgyVersions,
  codexMarketplaceAction,
  cutWorkflowPlan,
  expectedMarketplaces,
  findExistingReleaseRun,
  mcpRegistryVersionUrl,
  promoteDraftChangelog,
  stampServerRegistryJson,
  syncMarketingDocsVersion,
  validateChangelogFile,
  verifyBenchmarks,
  verifyFreshBenchmarks,
  verifyMarketingDocs,
  verifyServerRegistryCargoOwnership,
  verifyStagedDocsAndChangelog,
  waitForWorkflowRun,
} from "./release.mts";
import { validateServerRegistry } from "./validators.mts";
import type {
  AgentBenchSummary,
  AgentId,
  BenchReport,
  RunMetrics,
  TaskComparison,
  TaskId,
} from "./report-types.ts";

function sampleRun(agent: AgentId, mode: "default" | "codemap", task: TaskId): RunMetrics {
  return {
    agent,
    mode,
    task,
    total_tokens: 150,
    fresh_tokens: 50,
    fresh_input_tokens: 30,
    cached_input_tokens: 100,
    output_tokens: 20,
    turns: 2,
    duration_ms: 1000,
    recall_pct: 100,
    graded_against: "oracle-v1",
  };
}

function sampleComparison(agent: AgentId, task: TaskId): TaskComparison {
  return {
    default: sampleRun(agent, "default", task),
    codemap: sampleRun(agent, "codemap", task),
  };
}

function sampleAgent(id: AgentId): AgentBenchSummary {
  return {
    id,
    name: id,
    logo: `/agents/${id}.svg`,
    cli: id,
    cli_version: "1.0.0",
    completed_task_count: 3,
    aggregate: {
      default_total_tokens: 450,
      codemap_total_tokens: 450,
      total_reduction_pct: 0,
      total_ratio: 1,
      default_fresh_tokens: 150,
      codemap_fresh_tokens: 150,
      fresh_reduction_pct: 0,
      fresh_ratio: 1,
      default_turns: 6,
      codemap_turns: 6,
      default_duration_ms: 3000,
      codemap_duration_ms: 3000,
    },
    tasks: {
      blast_radius: sampleComparison(id, "blast_radius"),
      package_map: sampleComparison(id, "package_map"),
      symbol_lookup: sampleComparison(id, "symbol_lookup"),
    },
  };
}

function sampleBenchReport(): BenchReport {
  return {
    generated_at: "2026-12-11T00:00:00Z",
    corpus: {
      repo: "grafana/grafana",
      commit: "abc123",
      indexed_files: 100,
    },
    codemap: {
      version: "codemap 0.4.0",
      sha256: "0000",
    },
    tasks: [
      { id: "blast_radius", label: "Blast Radius", short: "01" },
      { id: "package_map", label: "Package Map", short: "02" },
      { id: "symbol_lookup", label: "Symbol Lookup", short: "03" },
    ],
    payloads: {
      tokenizer: "o200k_base",
      blast_radius: {
        default_bytes: 10,
        default_tokens_o200k: 5,
        default_tokens_cl100k: 5,
        codemap_bytes: 5,
        codemap_tokens_o200k: 2,
        codemap_tokens_cl100k: 2,
        codemap_impact_bytes: 5,
        codemap_impact_tokens_o200k: 2,
        codemap_impact_tokens_cl100k: 2,
      },
      package_map: {
        file_count: 10,
        default_bytes: 10,
        default_tokens_o200k: 5,
        default_tokens_cl100k: 5,
        codemap_bytes: 5,
        codemap_tokens_o200k: 2,
        codemap_tokens_cl100k: 2,
      },
      symbol_lookup: {
        default_lines: 10,
        default_bytes: 10,
        default_tokens_o200k: 5,
        default_tokens_cl100k: 5,
        codemap_decls: 2,
        codemap_bytes: 5,
        codemap_tokens_o200k: 2,
        codemap_tokens_cl100k: 2,
      },
    },
    agents: {
      claude: sampleAgent("claude"),
      antigravity: sampleAgent("antigravity"),
      hermes: sampleAgent("hermes"),
    },
  };
}

const SAMPLE_WIDGETS: VisualWidgets = {
  corpus: {
    repo: "grafana/grafana",
    commit: "abc123",
    indexed_files: 100,
    index_db_bytes: 1024,
    import_edges: 200,
  },
  blast_radius: {
    path: "a.ts",
    impact_ms: 1,
    impact_json_bytes: 100,
  },
  hubs: {
    focus: "src",
    limit: 5,
    map_ms: 1,
  },
  symbols: [],
  coupling: {
    commits: 1,
    pairs: 1,
    found_pairs: 1,
    false_pairs: 0,
    recall_pct: 100,
    git_log_pairs: 1,
    git_log_false_pairs: 0,
    git_log_recall_pct: 100,
    git_log_calls: 1,
    ownership_ms: 1,
    strongest_pair: {
      a: "a.ts",
      b: "b.ts",
      degree: 100,
      shared_revisions: 1,
      average_revisions: 1,
    },
  },
  languages: ["TypeScript"],
  micro: [],
};

void test("cutWorkflowPlan reuses auto-triggered release.yml and existing ci.yml for exact HEAD, and gates retagUnpublished on cutStartMs", () => {
  const plan = cutWorkflowPlan({
    head: "aaaa1111",
    cutStartMs: 1000,
    publishedAtMs: 2500,
  });
  assert.equal(plan.release.sha, "aaaa1111");
  assert.equal(plan.release.minCreatedAtMs, 0);
  assert.equal(plan.docs.sha, "aaaa1111");
  assert.equal(plan.docs.minCreatedAtMs, 2500);
  assert.equal(plan.ci.sha, "aaaa1111");
  assert.equal(plan.ci.minCreatedAtMs, 0);

  const retagPlan = cutWorkflowPlan({
    head: "aaaa1111",
    cutStartMs: 1000,
    publishedAtMs: 2500,
    retagUnpublished: true,
  });
  assert.equal(retagPlan.release.sha, "aaaa1111");
  assert.equal(retagPlan.release.minCreatedAtMs, 1000);
});

void test("findExistingReleaseRun and waitForWorkflowRun reuse an auto-triggered push: master release.yml run without double-dispatching", async () => {
  const headSha = "cccc3333cccc3333cccc3333cccc3333cccc3333";
  let dispatched = false;
  let polls = 0;
  const createdBeforeCut = new Date(Date.now() - 300_000).toISOString();

  const fakeFetch: typeof fetch = async (input) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    if (url.includes("/actions/workflows/release.yml/runs")) {
      polls += 1;
      const status = polls >= 2 ? "completed" : "in_progress";
      const conclusion = polls >= 2 ? "success" : null;
      return jsonResponse({
        workflow_runs: [
          {
            id: 951,
            event: "push",
            head_branch: "master",
            head_sha: headSha,
            status,
            conclusion,
            created_at: createdBeforeCut,
            html_url: "https://example.test/runs/951",
          },
        ],
      });
    }
    if (url.includes("/actions/workflows/release.yml/dispatches")) {
      dispatched = true;
      return new Response(null, { status: 204 });
    }
    if (url.includes("/actions/runs/951/jobs")) {
      return jsonResponse({
        jobs: [
          { id: 1, name: "Verify tag & version", status: "completed", conclusion: "success" },
          { id: 2, name: "Publish GitHub Release", status: "completed", conclusion: "success" },
        ],
      });
    }
    if (url.includes("/actions/runs/951")) {
      return jsonResponse({
        id: 951,
        event: "push",
        head_branch: "master",
        head_sha: headSha,
        status: "completed",
        conclusion: "success",
        created_at: createdBeforeCut,
        html_url: "https://example.test/runs/951",
      });
    }
    throw new Error(`Unexpected Octokit request URL: ${url}`);
  };

  const octokit = new Octokit({ auth: "test-token", request: { fetch: fakeFetch } });
  const found = await findExistingReleaseRun({
    octokit,
    head: headSha,
    tag: "v0.5.5",
    remoteHasTag: false,
  });
  assert.ok(found !== null, "Expected active auto-triggered push: master release.yml run");
  assert.equal(found.id, 951);

  const plan = cutWorkflowPlan({
    head: headSha,
    cutStartMs: Date.now(),
    publishedAtMs: Date.now() + 5_000,
  });
  const completed = await waitForWorkflowRun({
    octokit,
    workflowFile: "release.yml",
    sha: plan.release.sha,
    dispatchRef: "master",
    dispatchInputs: { tag: "v0.5.5" },
    minCreatedAtMs: plan.release.minCreatedAtMs,
    requiredJobName: "Publish GitHub Release",
    timeoutMs: 5_000,
    pollIntervalMs: 10,
    dispatchDelayMs: 0,
  });
  assert.equal(completed.id, 951);
  assert.equal(
    dispatched,
    false,
    "release.yml must not dispatch a second run when auto-triggered push: master run already covers HEAD",
  );
});

void test("findExistingReleaseRun and waitForWorkflowRun ignore skipped no-op push: master runs and follow the real publishing run", async () => {
  const headSha = "dddd4444dddd4444dddd4444dddd4444dddd4444";
  let dispatched = false;
  const nowIso = new Date().toISOString();

  const fakeFetch: typeof fetch = async (input) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    if (url.includes("/actions/workflows/release.yml/runs")) {
      return jsonResponse({
        workflow_runs: [
          {
            id: 960,
            event: "push",
            head_branch: "master",
            head_sha: headSha,
            status: "completed",
            conclusion: "success",
            created_at: nowIso,
            html_url: "https://example.test/runs/960",
          },
          {
            id: 961,
            event: "push",
            head_branch: "v0.5.5",
            head_sha: headSha,
            status: "completed",
            conclusion: "success",
            created_at: nowIso,
            html_url: "https://example.test/runs/961",
          },
        ],
      });
    }
    if (url.includes("/actions/workflows/release.yml/dispatches")) {
      dispatched = true;
      return new Response(null, { status: 204 });
    }
    if (url.includes("/actions/runs/960/jobs")) {
      return jsonResponse({
        jobs: [
          { id: 1, name: "Verify tag & version", status: "completed", conclusion: "success" },
          { id: 2, name: "Publish GitHub Release", status: "completed", conclusion: "skipped" },
        ],
      });
    }
    if (url.includes("/actions/runs/960")) {
      return jsonResponse({
        id: 960,
        event: "push",
        head_branch: "master",
        head_sha: headSha,
        status: "completed",
        conclusion: "success",
        created_at: nowIso,
        html_url: "https://example.test/runs/960",
      });
    }
    if (url.includes("/actions/runs/961/jobs")) {
      return jsonResponse({
        jobs: [
          { id: 3, name: "Verify tag & version", status: "completed", conclusion: "success" },
          { id: 4, name: "Publish GitHub Release", status: "completed", conclusion: "success" },
        ],
      });
    }
    if (url.includes("/actions/runs/961")) {
      return jsonResponse({
        id: 961,
        event: "push",
        head_branch: "v0.5.5",
        head_sha: headSha,
        status: "completed",
        conclusion: "success",
        created_at: nowIso,
        html_url: "https://example.test/runs/961",
      });
    }
    throw new Error(`Unexpected Octokit request URL: ${url}`);
  };

  const octokit = new Octokit({ auth: "test-token", request: { fetch: fakeFetch } });
  const found = await findExistingReleaseRun({
    octokit,
    head: headSha,
    tag: "v0.5.5",
    remoteHasTag: true,
  });
  assert.ok(
    found !== null,
    "Expected real publishing tag run to be selected over skipped master run",
  );
  assert.equal(found.id, 961);

  const completed = await waitForWorkflowRun({
    octokit,
    workflowFile: "release.yml",
    sha: headSha,
    dispatchRef: "master",
    dispatchInputs: { tag: "v0.5.5" },
    minCreatedAtMs: 0,
    requiredJobName: "Publish GitHub Release",
    timeoutMs: 5_000,
    pollIntervalMs: 10,
    dispatchDelayMs: 0,
  });
  assert.equal(completed.id, 961);
  assert.equal(dispatched, false);
});

void test("waitForWorkflowRun reuses pre-existing passing ci.yml run for exact HEAD without dispatching a duplicate", async () => {
  const headSha = "bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222";
  let dispatched = false;
  const createdBeforeCut = new Date(Date.now() - 600_000).toISOString();

  const fakeFetch: typeof fetch = async (input) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    if (url.includes("/actions/workflows/ci.yml/runs")) {
      return jsonResponse({
        workflow_runs: [
          {
            id: 901,
            status: "completed",
            conclusion: "success",
            created_at: createdBeforeCut,
            html_url: "https://example.test/runs/901",
          },
        ],
      });
    }
    if (url.includes("/actions/workflows/ci.yml/dispatches")) {
      dispatched = true;
      return new Response(null, { status: 204 });
    }
    if (url.includes("/actions/runs/901/jobs")) {
      return jsonResponse({
        jobs: [{ id: 1, name: "Rust", status: "completed", conclusion: "success" }],
      });
    }
    if (url.includes("/actions/runs/901")) {
      return jsonResponse({
        id: 901,
        status: "completed",
        conclusion: "success",
        created_at: createdBeforeCut,
        html_url: "https://example.test/runs/901",
      });
    }
    throw new Error(`Unexpected Octokit request URL: ${url}`);
  };

  const plan = cutWorkflowPlan({
    head: headSha,
    cutStartMs: Date.now(),
    publishedAtMs: Date.now() + 5_000,
  });
  const octokit = new Octokit({ auth: "test-token", request: { fetch: fakeFetch } });
  const run = await waitForWorkflowRun({
    octokit,
    workflowFile: "ci.yml",
    sha: plan.ci.sha,
    dispatchRef: "master",
    minCreatedAtMs: plan.ci.minCreatedAtMs,
    timeoutMs: 5_000,
    pollIntervalMs: 10,
    dispatchDelayMs: 0,
  });
  assert.equal(run.id, 901);
  assert.equal(
    dispatched,
    false,
    "ci.yml must not dispatch a duplicate run when exact HEAD already passed",
  );
});

void test("both marketplaces use unpinned local plugin paths with no ref or sha", () => {
  for (const { file, manifest } of expectedMarketplaces()) {
    const onDisk: unknown = JSON.parse(readFileSync(join(REPO_ROOT, file), "utf8"));
    assert.deepEqual(onDisk, manifest, `${file} must match unpinned marketplace manifest`);
    const serialized = JSON.stringify(onDisk);
    assert.equal(serialized.includes('"sha"'), false, `${file} must not pin a commit sha`);
    assert.equal(serialized.includes('"ref"'), false, `${file} must not pin a git ref`);
  }
});

void test("verifyBenchmarks validates committed snapshot invariants and verifyFreshBenchmarks enforces fresh-capture completeness", () => {
  const valid = sampleBenchReport();
  assert.doesNotThrow(() => {
    verifyBenchmarks("0.4.0", valid, SAMPLE_WIDGETS);
    verifyBenchmarks("0.5.0", valid, SAMPLE_WIDGETS);
    verifyFreshBenchmarks("0.4.0", valid, SAMPLE_WIDGETS);
  });

  const historicalQuota = sampleBenchReport();
  if (historicalQuota.agents.hermes !== undefined) {
    historicalQuota.agents.hermes.completed_task_count = 2;
    historicalQuota.agents.hermes.note = "Quota cap reached on symbol_lookup.";
    if (historicalQuota.agents.hermes.tasks.symbol_lookup !== undefined) {
      historicalQuota.agents.hermes.tasks.symbol_lookup.quota_limited = true;
      historicalQuota.agents.hermes.tasks.symbol_lookup.codemap = null;
    }
  }
  assert.doesNotThrow(() => {
    verifyBenchmarks("0.5.0", historicalQuota, SAMPLE_WIDGETS);
  });
  assert.throws(
    () => {
      verifyFreshBenchmarks("0.5.0", historicalQuota, SAMPLE_WIDGETS);
    },
    (err: unknown) => err instanceof Error && err.message.includes("quota_limited"),
  );

  const partialBreakdown = sampleBenchReport();
  const hermesBlast = partialBreakdown.agents.hermes?.tasks.blast_radius?.codemap;
  if (hermesBlast !== undefined && hermesBlast !== null) {
    delete hermesBlast.fresh_input_tokens;
  }
  assert.throws(
    () => {
      verifyBenchmarks("0.4.0", partialBreakdown, SAMPLE_WIDGETS);
    },
    (err: unknown) => err instanceof Error && err.message.includes("partial token breakdown"),
  );

  const futureVersion = sampleBenchReport();
  futureVersion.codemap = { version: "codemap 0.6.0", sha256: "0000" };
  assert.throws(
    () => {
      verifyBenchmarks("0.5.0", futureVersion, SAMPLE_WIDGETS);
    },
    (err: unknown) => err instanceof Error && err.message.includes("newer than release"),
  );

  const missingGrading = sampleBenchReport();
  const claudeBlast = missingGrading.agents.claude?.tasks.blast_radius?.default;
  if (claudeBlast !== undefined && claudeBlast !== null) {
    delete claudeBlast.graded_against;
  }
  assert.throws(
    () => {
      verifyFreshBenchmarks("0.4.0", missingGrading, SAMPLE_WIDGETS);
    },
    (err: unknown) => err instanceof Error && err.message.includes("missing graded_against"),
  );

  const wrongVersion = sampleBenchReport();
  wrongVersion.codemap = { version: "codemap 0.3.9", sha256: "0000" };
  assert.throws(
    () => {
      verifyFreshBenchmarks("0.4.0", wrongVersion, SAMPLE_WIDGETS);
    },
    (err: unknown) => err instanceof Error && err.message.includes("codemap.version"),
  );
});

void test("mcpRegistryVersionUrl encodes server name and verifyMarketingDocs validates current release pins", () => {
  assert.equal(
    mcpRegistryVersionUrl("io.github.jmclaughlin724/ast-codemap", "0.5.0"),
    "https://registry.modelcontextprotocol.io/v0.1/servers/io.github.jmclaughlin724%2Fast-codemap/versions/0.5.0",
  );
  assert.equal(typeof syncMarketingDocsVersion, "function");
  const serverRaw: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "server.json"), "utf8"));
  assert.equal(validateServerRegistry(serverRaw), true);
  if (!validateServerRegistry(serverRaw)) {
    return;
  }
  assert.doesNotThrow(() => {
    verifyMarketingDocs(serverRaw.version);
  });
});

function extractNpmRunScripts(workflowText: string): string[] {
  const found = new Set<string>();
  const marker = "npm run ";
  let cursor = workflowText.indexOf(marker);
  while (cursor >= 0) {
    const start = cursor + marker.length;
    let end = start;
    while (end < workflowText.length) {
      const ch = workflowText.charAt(end);
      const isNameChar =
        (ch >= "a" && ch <= "z") ||
        (ch >= "A" && ch <= "Z") ||
        (ch >= "0" && ch <= "9") ||
        ch === ":" ||
        ch === "-" ||
        ch === "_";
      if (!isNameChar) {
        break;
      }
      end += 1;
    }
    const name = workflowText.slice(start, end);
    if (name.length > 0) {
      found.add(name);
    }
    cursor = workflowText.indexOf(marker, end);
  }
  return [...found].toSorted();
}

void test("release:verify executes every npm run script gated in .github/workflows/ci.yml", () => {
  const ciYml = readFileSync(join(REPO_ROOT, ".github", "workflows", "ci.yml"), "utf8");
  const ciScripts = extractNpmRunScripts(ciYml);
  assert.ok(ciScripts.length > 0, "Expected npm run commands in .github/workflows/ci.yml");

  const missingFromList = ciScripts.filter((script) => !VERIFY_NPM_SCRIPTS.includes(script));
  assert.deepEqual(
    missingFromList,
    [],
    `ci.yml runs npm scripts missing from VERIFY_NPM_SCRIPTS: ${missingFromList.join(", ")}`,
  );

  const releaseSource = readFileSync(join(REPO_ROOT, "scripts", "release.mts"), "utf8");
  const cmdVerifyStart = releaseSource.indexOf("async function cmdVerify(");
  const cmdVerifyEnd = releaseSource.indexOf("interface WaitWorkflowArgs", cmdVerifyStart);
  assert.ok(cmdVerifyStart >= 0 && cmdVerifyEnd > cmdVerifyStart);
  const cmdVerifyBody = releaseSource.substring(cmdVerifyStart, cmdVerifyEnd);

  assert.ok(
    cmdVerifyBody.includes("verifyRepositoryFiles("),
    "cmdVerify must call verifyRepositoryFiles()",
  );
  assert.ok(
    cmdVerifyBody.includes("verifySelfDiagnostics("),
    "cmdVerify must call verifySelfDiagnostics()",
  );
  assert.ok(
    cmdVerifyBody.includes("VERIFY_PARALLEL_TS_SCRIPTS.map("),
    "cmdVerify must execute every script in VERIFY_PARALLEL_TS_SCRIPTS",
  );
  assert.ok(
    cmdVerifyBody.includes("VERIFY_DOCS_COMMANDS.reduce("),
    "cmdVerify must execute every docs command in VERIFY_DOCS_COMMANDS",
  );
  assert.ok(
    cmdVerifyBody.includes('"test", "--workspace", "--locked"'),
    "cmdVerify must run cargo test --workspace --locked (covering lib, tests/cli, and xtask policy/comment/restricted-syntax checks)",
  );
  assert.equal(
    cmdVerifyBody.includes('"check:policy"'),
    false,
    "cmdVerify must not duplicate check:policy after cargo test --workspace --locked already ran xtask",
  );
  assert.equal(
    cmdVerifyBody.includes('"hermes"'),
    false,
    "cmdVerify must run hermes validators once through verifyRepositoryFiles({ requireHermes: true })",
  );
  assert.ok(
    cmdVerifyBody.includes("requireHermes: true"),
    "cmdVerify must require hermes validation inside verifyRepositoryFiles",
  );
  for (const directScript of ["types", "check:hooks", "check:mcp-inspector"]) {
    assert.ok(
      cmdVerifyBody.includes(`"${directScript}"`),
      `cmdVerify must invoke npm script "${directScript}"`,
    );
  }
  assert.ok(
    cmdVerifyBody.includes('"shellcheck"'),
    "cmdVerify must run shellcheck on launcher/install scripts",
  );
  assert.ok(
    releaseSource.includes('["push", "--atomic", "origin", "master", `refs/tags/${tag}`]'),
    "cmdCut must push master and the annotated release tag in one atomic push",
  );
});

void test("pre-push hook skips redundantly only on clean matching release stamp, scopes Rust on docs-only pushes, and fails closed otherwise", () => {
  const repo = mkdtempSync(join(tmpdir(), "codemap-pre-push-"));
  const shimDir = mkdtempSync(join(tmpdir(), "codemap-pre-push-shims-"));
  try {
    const logFile = join(repo, ".invocations.log");
    const makeShim = (name: string): void => {
      const p = join(shimDir, name);
      writeFileSync(
        p,
        `#!/bin/sh\nprintf '%s %s\\n' ${JSON.stringify(name)} "$*" >> ${JSON.stringify(logFile)}\nexit 0\n`,
        "utf8",
      );
      chmodSync(p, 0o755);
    };
    makeShim("cargo");
    makeShim("npm");
    makeShim("npx");
    makeShim("actionlint");
    makeShim("zizmor");
    makeShim("shellcheck");

    execFileSync("git", ["init", "-q", "-b", "master"], { cwd: repo });
    execFileSync("git", ["config", "user.email", "test@ast-codemap.local"], { cwd: repo });
    execFileSync("git", ["config", "user.name", "Test"], { cwd: repo });
    mkdirSync(join(repo, ".githooks"), { recursive: true });
    copyFileSync(join(REPO_ROOT, ".githooks", "pre-push"), join(repo, ".githooks", "pre-push"));
    chmodSync(join(repo, ".githooks", "pre-push"), 0o755);
    writeFileSync(join(repo, ".gitignore"), ".blume/\n.invocations.log\n.scratch/\n", "utf8");
    mkdirSync(join(repo, "docs"), { recursive: true });
    writeFileSync(join(repo, "docs", "a.mdx"), "# A\n", "utf8");
    execFileSync("git", ["add", "-A"], { cwd: repo });
    execFileSync("git", ["commit", "-q", "-m", "init"], { cwd: repo });
    const baseSha = execFileSync("git", ["rev-parse", "HEAD"], {
      cwd: repo,
      encoding: "utf8",
    }).trim();

    writeFileSync(join(repo, "docs", "a.mdx"), "# A updated\n", "utf8");
    execFileSync("git", ["add", "-A"], { cwd: repo });
    execFileSync("git", ["commit", "-q", "-m", "docs update"], { cwd: repo });
    const headSha = execFileSync("git", ["rev-parse", "HEAD"], {
      cwd: repo,
      encoding: "utf8",
    }).trim();
    const headTree = execFileSync("git", ["rev-parse", "HEAD^{tree}"], {
      cwd: repo,
      encoding: "utf8",
    }).trim();
    execFileSync("git", ["tag", "-a", "v0.5.3", "-m", "Release v0.5.3"], { cwd: repo });
    const tagOid = execFileSync("git", ["rev-parse", "refs/tags/v0.5.3"], {
      cwd: repo,
      encoding: "utf8",
    }).trim();

    const env = {
      ...process.env,
      PATH: `${shimDir}${delimiter}${process.env["PATH"] ?? ""}`,
    };
    const runHook = (stdin: string): string => {
      rmSync(logFile, { force: true });
      const res = spawnSync(
        join(repo, ".githooks", "pre-push"),
        ["origin", "https://example.invalid/repo.git"],
        {
          cwd: repo,
          env,
          input: stdin,
          encoding: "utf8",
        },
      );
      assert.equal(res.status, 0, `pre-push failed: ${res.stdout}${res.stderr}`);
      return readFileSync(logFile, { encoding: "utf8", flag: "a+" });
    };

    const docsLog = runHook(`refs/heads/master ${headSha} refs/heads/master ${baseSha}\n`);
    assert.equal(docsLog.includes("cargo "), false, `docs-only push must skip cargo: ${docsLog}`);
    assert.ok(docsLog.includes("npm run --silent check:repository"), docsLog);
    assert.ok(docsLog.includes("npx --no-install blume doctor"), docsLog);
    assert.ok(docsLog.includes("npx --no-install blume validate"), docsLog);
    assert.equal(
      docsLog.includes("check:plugin-hooks:manifests"),
      false,
      "pre-push must not duplicate check:plugin-hooks:manifests outside check:repository",
    );

    mkdirSync(join(repo, ".blume"), { recursive: true });
    writeFileSync(
      join(repo, ".blume", "release-verified.json"),
      JSON.stringify({
        version: "0.5.3",
        head_sha: headSha,
        tree_sha: headTree,
        dirty: false,
        verified_at: new Date().toISOString(),
      }),
      "utf8",
    );
    const stampedLog = runHook(
      `refs/heads/master ${headSha} refs/heads/master ${baseSha}\nrefs/tags/v0.5.3 ${tagOid} refs/tags/v0.5.3 0000000000000000000000000000000000000000\n`,
    );
    assert.equal(
      stampedLog,
      "",
      `clean matching release stamp must skip redundant re-run, got: ${stampedLog}`,
    );

    writeFileSync(join(repo, "docs", "untracked.mdx"), "dirty\n", "utf8");
    const dirtyLog = runHook(`refs/heads/master ${headSha} refs/heads/master ${baseSha}\n`);
    assert.ok(
      dirtyLog.includes("cargo "),
      `dirty tree must fail closed and run full gates: ${dirtyLog}`,
    );
    rmSync(join(repo, "docs", "untracked.mdx"), { force: true });

    writeFileSync(
      join(repo, ".blume", "release-verified.json"),
      JSON.stringify({
        version: "0.5.3",
        head_sha: headSha,
        tree_sha: "deadbeef",
        dirty: false,
        verified_at: new Date().toISOString(),
      }),
      "utf8",
    );
    const badTreeLog = runHook(`refs/heads/master ${headSha} refs/heads/master ${baseSha}\n`);
    assert.ok(
      badTreeLog.includes("npm run --silent check:repository"),
      `mismatched tree_sha must not reuse stamp: ${badTreeLog}`,
    );

    mkdirSync(join(repo, "src"), { recursive: true });
    writeFileSync(join(repo, "src", "lib.rs"), "pub fn x() {}\n", "utf8");
    execFileSync("git", ["add", "-A"], { cwd: repo });
    execFileSync("git", ["commit", "-q", "-m", "rust change"], { cwd: repo });
    const rustHead = execFileSync("git", ["rev-parse", "HEAD"], {
      cwd: repo,
      encoding: "utf8",
    }).trim();
    const rustLog = runHook(`refs/heads/master ${rustHead} refs/heads/master ${headSha}\n`);
    assert.ok(
      rustLog.includes("cargo clippy --workspace"),
      `Rust commit must run workspace cargo clippy: ${rustLog}`,
    );
    assert.ok(
      rustLog.includes("cargo test --workspace --locked"),
      `Rust commit must run workspace cargo test: ${rustLog}`,
    );
    assert.equal(
      rustLog.includes("npm run --silent check:repository"),
      false,
      `pure Rust push must skip redundant TS/plugin checks: ${rustLog}`,
    );
  } finally {
    rmSync(repo, { recursive: true, force: true });
    rmSync(shimDir, { recursive: true, force: true });
  }
});

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

void test("waitForWorkflowRun switches to resolved dispatchRef SHA after fallback dispatch", async () => {
  const prePinSha = "1111111111111111111111111111111111111111";
  const postPinSha = "2222222222222222222222222222222222222222";
  const queriedShas: string[] = [];
  let dispatched = false;
  const nowIso = new Date().toISOString();

  const fakeFetch: typeof fetch = async (input) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    if (url.includes("/actions/workflows/docs.yml/runs")) {
      const parsed = new URL(url);
      const headSha = parsed.searchParams.get("head_sha") ?? "";
      queriedShas.push(headSha);
      if (dispatched && headSha === postPinSha) {
        return jsonResponse({
          workflow_runs: [
            {
              id: 777,
              status: "completed",
              conclusion: "success",
              created_at: nowIso,
              html_url: "https://example.test/runs/777",
            },
          ],
        });
      }
      return jsonResponse({ workflow_runs: [] });
    }
    if (url.includes("/commits/master")) {
      return jsonResponse({ sha: postPinSha });
    }
    if (url.includes("/actions/workflows/docs.yml/dispatches")) {
      dispatched = true;
      return new Response(null, { status: 204 });
    }
    if (url.includes("/actions/runs/777/jobs")) {
      return jsonResponse({
        jobs: [{ id: 1, name: "deploy", status: "completed", conclusion: "success" }],
      });
    }
    if (url.includes("/actions/runs/777")) {
      return jsonResponse({
        id: 777,
        status: "completed",
        conclusion: "success",
        created_at: nowIso,
        html_url: "https://example.test/runs/777",
      });
    }
    throw new Error(`Unexpected Octokit request URL: ${url}`);
  };

  const octokit = new Octokit({ auth: "test-token", request: { fetch: fakeFetch } });
  const run = await waitForWorkflowRun({
    octokit,
    workflowFile: "docs.yml",
    sha: prePinSha,
    dispatchRef: "master",
    minCreatedAtMs: Date.now() - 1000,
    timeoutMs: 5_000,
    pollIntervalMs: 10,
    dispatchDelayMs: 0,
  });
  assert.equal(run.id, 777);
  assert.equal(dispatched, true);
  assert.deepEqual(queriedShas, [prePinSha, postPinSha]);
});

void test("stampServerRegistryJson updates top-level version, icon tag, and cargo package version", () => {
  const currentRaw = readFileSync(join(REPO_ROOT, "server.json"), "utf8");
  const bumpedRaw = stampServerRegistryJson(currentRaw, "0.6.0");
  const bumped: unknown = JSON.parse(bumpedRaw);
  assert.equal(validateServerRegistry(bumped), true);
  if (!validateServerRegistry(bumped)) {
    return;
  }
  assert.equal(bumped.version, "0.6.0");
  assert.ok(bumped.icons?.[0]?.src.includes("/v0.6.0/"));
  assert.equal(bumped.packages?.[0]?.registryType, "cargo");
  assert.equal(bumped.packages?.[0]?.identifier, "ast-codemap");
  assert.equal(bumped.packages?.[0]?.version, "0.6.0");
});

void test("verifyServerRegistryCargoOwnership enforces cargo package version and visible README token", () => {
  const serverRaw: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "server.json"), "utf8"));
  assert.equal(validateServerRegistry(serverRaw), true);
  if (!validateServerRegistry(serverRaw)) {
    return;
  }
  const readmeText = readFileSync(join(REPO_ROOT, "README.md"), "utf8");

  assert.doesNotThrow(() => {
    verifyServerRegistryCargoOwnership(serverRaw.version, serverRaw, readmeText);
  });

  const withoutPackages = { ...serverRaw };
  delete withoutPackages.packages;
  assert.throws(
    () => {
      verifyServerRegistryCargoOwnership(serverRaw.version, withoutPackages, readmeText);
    },
    (err: unknown) => err instanceof Error && err.message.includes("must declare a cargo package"),
  );

  const driftedPackage = {
    ...serverRaw,
    packages: serverRaw.packages?.map((pkg) => ({ ...pkg, version: "0.4.0" })),
  };
  assert.throws(
    () => {
      verifyServerRegistryCargoOwnership(serverRaw.version, driftedPackage, readmeText);
    },
    (err: unknown) => err instanceof Error && err.message.includes("expected"),
  );

  assert.throws(
    () => {
      verifyServerRegistryCargoOwnership(
        serverRaw.version,
        serverRaw,
        `# ast-codemap\n\n<!-- mcp-name: ${serverRaw.name} -->\n`,
      );
    },
    (err: unknown) =>
      err instanceof Error && err.message.includes("must contain a visible standalone line"),
  );
});

void test("release.yml guards push-to-master auto-release, tag-after-build ordering, checkout-free gh release, crates.io 302 redirect, and fast cross-platform builds", () => {
  const releaseYml = readFileSync(join(REPO_ROOT, ".github", "workflows", "release.yml"), "utf8");
  assert.ok(
    releaseYml.includes(
      '    branches:\n      - master\n    paths:\n      - "Cargo.toml"\n      - "plugin.json"\n    tags:\n      - "v*"',
    ),
    "release.yml must trigger on push to master (Cargo.toml/plugin.json) alongside v* tags",
  );
  assert.ok(
    releaseYml.includes("concurrency:\n  group: release\n  cancel-in-progress: false"),
    "release.yml concurrency must prevent overlapping release runs across triggers",
  );
  assert.ok(
    releaseYml.includes("should_run: ${{ steps.verify.outputs.should_run }}") &&
      releaseYml.includes("create_tag: ${{ steps.verify.outputs.create_tag }}"),
    "release.yml preflight must expose should_run and create_tag outputs",
  );
  assert.ok(
    releaseYml.includes("if: needs.preflight.outputs.should_run == 'true'"),
    "release.yml test and build jobs must gate on needs.preflight.outputs.should_run == 'true'",
  );
  assert.ok(
    releaseYml.includes("needs: [preflight, test, build]"),
    "release job must wait for preflight, test, and all 6 build jobs before creating tags or publishing",
  );
  const createTagIdx = releaseYml.indexOf("- name: Create annotated release tag");
  const publishReleaseIdx = releaseYml.indexOf("- name: Publish release");
  const releaseJobIdx = releaseYml.indexOf("  release:\n    name: Publish GitHub Release");
  assert.ok(
    releaseJobIdx >= 0 && createTagIdx > releaseJobIdx && publishReleaseIdx > createTagIdx,
    "Annotated tag creation must run inside the release job after test/build and before Publish release",
  );
  assert.ok(
    releaseYml.includes('gh api "repos/${GH_REPO}/git/tags"') &&
      releaseYml.includes('gh api "repos/${GH_REPO}/git/refs"'),
    "release.yml must create annotated tags via GitHub Git Data API using GITHUB_TOKEN",
  );
  assert.ok(
    releaseYml.includes("GH_REPO: ${{ github.repository }}"),
    "Publish GitHub Release job has no checkout and must pass GH_REPO",
  );
  assert.ok(
    releaseYml.includes('--repo "$GH_REPO" --verify-tag'),
    "Publish GitHub Release must pass --repo and --verify-tag to gh release create",
  );
  assert.ok(
    releaseYml.includes("needs: [preflight, test, build, release]"),
    "Irreversible crates.io publish must wait for GitHub Release publication to succeed",
  );
  assert.ok(
    releaseYml.includes('curl -fsSL -H "User-Agent: ast-codemap-release-workflow" "$url"'),
    "crates.io README check must follow 302 redirects with curl -L",
  );
  assert.ok(
    releaseYml.includes("cargo publish --locked --no-verify"),
    "crates-io publish should use --no-verify after preflight, test, and 4-target builds",
  );
  assert.ok(
    releaseYml.includes("defaults:\n      run:\n        shell: bash"),
    "Cross-OS build job must default run steps to bash",
  );
  assert.equal(
    releaseYml.includes("cargo test --locked --target"),
    false,
    "Build matrix jobs must smoke-test unpacked archives directly without recompiling tests/cli/ in test profile",
  );
  assert.ok(
    releaseYml.includes("restore-cache: false"),
    "release.yml must disable cache restoration per ADR-0003 supply-chain hardening",
  );
  assert.equal(
    releaseYml.includes("macos-15-intel"),
    false,
    "release.yml must cross-compile x86_64-apple-darwin on macos-latest instead of legacy macos-15-intel",
  );
  assert.equal(
    releaseYml.includes("windows-"),
    false,
    "release.yml must not run Windows build runners (POSIX macOS and Linux only)",
  );
  const cargoToml = readFileSync(join(REPO_ROOT, "Cargo.toml"), "utf8");
  assert.equal(
    cargoToml.includes("codegen-units = 1"),
    false,
    "Cargo.toml [profile.release] must not pin codegen-units = 1 now that Callgrind resets SQLite DBs cleanly",
  );
  const ciYml = readFileSync(join(REPO_ROOT, ".github", "workflows", "ci.yml"), "utf8");
  assert.ok(
    ciYml.includes("needs.changes.outputs.docs_site == 'true'"),
    "ci.yml must gate docs build and Playwright a11y checks on changed docs paths",
  );
  assert.ok(
    ciYml.includes("needs.changes.outputs.rust_ast == 'true'"),
    "ci.yml must gate Rust toolchain installation and AST comment checks on changed Rust/JS/TS paths",
  );
  assert.ok(
    ciYml.includes("npx --no-install blume build"),
    "ci.yml docs job must invoke blume directly after npm run types instead of repeating npm run types four times",
  );
  assert.ok(
    ciYml.includes("cache-key: publish-verify-linux"),
    "ci.yml must isolate cargo publish --dry-run into its own cached parallel package job",
  );
  assert.ok(
    ciYml.includes("npx playwright install --with-deps --only-shell chromium"),
    "ci.yml docs job must install only chromium headless shell per Playwright CI guidance",
  );
  assert.equal(
    ciYml.includes("binary-checks:"),
    false,
    "ci.yml must run Linux binary checks inside Rust (ubuntu-latest) without a downstream artifact hop",
  );
  assert.equal(
    ciYml.includes("windows-"),
    false,
    "ci.yml must not run Windows runners (POSIX macOS and Linux only)",
  );
  assert.ok(
    ciYml.includes("shared-key: msrv-${{ steps.msrv.outputs.toolchain }}"),
    "ci.yml msrv job must cache directly under its declared rust-version toolchain instead of restoring the stable toolchain cache",
  );
  assert.equal(
    ciYml.includes("cargo build --release"),
    false,
    "ci.yml must reuse the dev/test profile binary via CODEMAP_BIN instead of cold double-compiling --release",
  );
  const docsYml = readFileSync(join(REPO_ROOT, ".github", "workflows", "docs.yml"), "utf8");
  assert.ok(
    docsYml.includes('      - "docs/**"'),
    "docs.yml push trigger must filter on docs-relevant paths to avoid redundant deploys on non-docs commits",
  );
  const instructionsYml = readFileSync(
    join(REPO_ROOT, ".github", "workflows", "instructions.yml"),
    "utf8",
  );
  assert.ok(
    instructionsYml.includes("gungraun-master-"),
    "instructions.yml must cache and reuse the master Gungraun baseline on PRs",
  );
  const fuzzYml = readFileSync(join(REPO_ROOT, ".github", "workflows", "fuzz.yml"), "utf8");
  assert.ok(
    fuzzYml.includes("cargo-fuzz-cache") && fuzzYml.includes("Swatinem/rust-cache@"),
    "fuzz.yml must cache the cargo-fuzz binary and fuzz workspace build dependencies",
  );
  const oraclesYml = readFileSync(join(REPO_ROOT, ".github", "workflows", "oracles.yml"), "utf8");
  assert.ok(
    oraclesYml.includes("save-cache: true") && oraclesYml.includes("oracle-grafana-"),
    "oracles.yml must save its Rust cache and cache the Grafana corpus and oracle tools",
  );
  const dependabotAutoMergeYml = readFileSync(
    join(REPO_ROOT, ".github", "workflows", "dependabot-auto-merge.yml"),
    "utf8",
  );
  assert.ok(
    dependabotAutoMergeYml.includes('cron: "17 6,18 * * *"'),
    "dependabot-auto-merge.yml must run twice daily aligned with dependabot.yml cadence",
  );
});

void test("dogfood:sync enforces fail-closed version checks across hosts and never installs stale node_modules plugins", () => {
  assertInstalledAgyVersions(
    [
      { name: "ast-codemap", enabled: true, version: "0.5.1" },
      { name: "oxcgen", enabled: true, version: "0.6.0" },
    ],
    [
      { name: "ast-codemap", version: "0.5.1" },
      { name: "oxcgen", version: "0.6.0" },
    ],
  );
  assert.throws(
    () =>
      assertInstalledAgyVersions(
        [
          { name: "ast-codemap", enabled: true, version: "0.5.1" },
          { name: "oxcgen", enabled: true, version: "0.5.0" },
        ],
        [
          { name: "ast-codemap", version: "0.5.1" },
          { name: "oxcgen", version: "0.6.0" },
        ],
      ),
    (err: unknown) =>
      err instanceof Error && err.message.includes("installed version is 0.5.0, expected 0.6.0"),
  );
  assert.throws(
    () =>
      assertInstalledAgyVersions(
        [{ name: "oxcgen", enabled: false, version: "0.6.0" }],
        [{ name: "oxcgen", version: "0.6.0" }],
      ),
    (err: unknown) => err instanceof Error && err.message.includes("is disabled after sync"),
  );

  const claudePlugins = [
    { id: "ast-codemap@ast-codemap", version: "0.5.1", enabled: true },
    { id: "oxcgen@oxcgen", version: "0.6.0", enabled: true },
  ];
  assertClaudePluginVersions(claudePlugins, [
    { id: "ast-codemap@ast-codemap", version: "0.5.1" },
    { id: "oxcgen@oxcgen", version: "0.6.0" },
  ]);
  assert.throws(
    () => assertClaudePluginVersions(claudePlugins, [{ id: "oxcgen@oxcgen", version: "0.7.0" }]),
    (err: unknown) =>
      err instanceof Error && err.message.includes("installed version is 0.6.0, expected 0.7.0"),
  );
  assert.throws(
    () =>
      assertClaudePluginVersions(
        [{ id: "oxcgen@oxcgen", version: "0.6.0-rc.1", enabled: true }],
        [{ id: "oxcgen@oxcgen", version: "0.6.0" }],
      ),
    (err: unknown) =>
      err instanceof Error &&
      err.message.includes("installed version is 0.6.0-rc.1, expected 0.6.0"),
  );
  assert.throws(
    () =>
      assertClaudePluginVersions(
        [{ id: "oxcgen@oxcgen", version: "0.6.0", enabled: false }],
        [{ id: "oxcgen@oxcgen", version: "0.6.0" }],
      ),
    (err: unknown) => err instanceof Error && err.message.includes("is not enabled after sync"),
  );

  const codexMarketplaces = {
    marketplaces: [
      {
        name: "ast-codemap",
        root: "/marketplaces/ast-codemap",
        marketplaceSource: {
          sourceType: "git",
          source: "https://github.com/jmclaughlin724/ast-codemap.git",
        },
      },
      {
        name: "oxcgen",
        root: "/projects/oxcgen",
        marketplaceSource: {
          sourceType: "local",
          source: "/projects/oxcgen",
        },
      },
    ],
  };
  assert.equal(codexMarketplaceAction(codexMarketplaces, "ast-codemap"), "upgrade");
  assert.equal(codexMarketplaceAction(codexMarketplaces, "oxcgen"), "skip");
  assert.equal(codexMarketplaceAction(codexMarketplaces, "missing"), "add");

  const releaseScript = readFileSync(join(REPO_ROOT, "scripts", "release.mts"), "utf8");
  assert.equal(
    releaseScript.includes('"node_modules", "oxcgen"'),
    false,
    "dogfood:sync must install oxcgen plugins from published GitHub releases, not stale node_modules/oxcgen",
  );
  assert.ok(
    releaseScript.includes('"oxcgen@oxcgen"'),
    "dogfood:sync must sync oxcgen@oxcgen in Codex and Claude Code",
  );
});

void test("verifyStagedDocsAndChangelog enforces Blume changelog updates, draft hygiene, and deleted-path checks", () => {
  const repo = mkdtempSync(join(tmpdir(), "codemap-staged-docs-"));
  try {
    mkdirSync(join(repo, "docs", "changelog"), { recursive: true });
    writeFileSync(
      join(repo, "plugin.json"),
      JSON.stringify({
        name: "ast-codemap",
        version: "0.5.3",
        homepage: "https://jmclaughlin724.github.io/ast-codemap",
        repository: "https://github.com/jmclaughlin724/ast-codemap",
      }),
      "utf8",
    );
    const validDesc =
      "A sufficiently detailed changelog description staying strictly between seventy and one hundred fifty five chars.";
    const v053 = `---\ntitle: 0.5.3\ndescription: "${validDesc}"\ntype: changelog\ndate: "2026-12-15T23:15:06Z"\nchangelog:\n  version: 0.5.3\n  category: Improvements\n---\n\nPublished notes.\n`;
    const v054Draft = `---\ntitle: 0.5.4\ndescription: "${validDesc}"\ntype: changelog\ndraft: true\ndate: "2026-12-15T23:50:00Z"\nchangelog:\n  version: 0.5.4\n  category: Improvements\n---\n\nUpcoming notes.\n`;
    const v054Live = promoteDraftChangelog(v054Draft);
    assert.equal(v054Live.includes("draft: true"), false);
    writeFileSync(join(repo, "docs", "changelog", "v0-5-3.mdx"), v053, "utf8");
    writeFileSync(join(repo, "docs", "changelog", "v0-5-4.mdx"), v054Draft, "utf8");
    writeFileSync(join(repo, "docs", "hooks.mdx"), "Current hooks reference.\n", "utf8");

    assert.throws(
      () =>
        verifyStagedDocsAndChangelog({
          stagedFiles: ["src/hooks/antigravity.rs"],
          version: "0.5.3",
          currentTagExists: true,
          repoRoot: repo,
        }),
      (err: unknown) =>
        err instanceof Error &&
        err.message.includes("docs/changelog/v0-5-4.mdx") &&
        err.message.includes("draft: true"),
    );

    assert.throws(
      () =>
        verifyStagedDocsAndChangelog({
          stagedFiles: ["src/hooks/antigravity.rs", "docs/changelog/v0-5-3.mdx"],
          version: "0.5.3",
          currentTagExists: true,
          repoRoot: repo,
        }),
      (err: unknown) => err instanceof Error && err.message.includes("docs/changelog/v0-5-4.mdx"),
    );

    const reminders = verifyStagedDocsAndChangelog({
      stagedFiles: ["src/hooks/antigravity.rs", "docs/changelog/v0-5-4.mdx"],
      version: "0.5.3",
      currentTagExists: true,
      repoRoot: repo,
    });
    assert.deepEqual(reminders, ["src/hooks/ -> docs/hooks.mdx"]);

    assert.doesNotThrow(() =>
      verifyStagedDocsAndChangelog({
        stagedFiles: ["docs/changelog/v0-5-3.mdx", "docs/hooks.mdx"],
        version: "0.5.3",
        currentTagExists: true,
        repoRoot: repo,
      }),
    );

    writeFileSync(join(repo, "docs", "changelog", "v0-5-4.mdx"), v054Live, "utf8");
    assert.throws(
      () =>
        verifyStagedDocsAndChangelog({
          stagedFiles: ["src/hooks/antigravity.rs", "docs/changelog/v0-5-4.mdx"],
          version: "0.5.3",
          currentTagExists: true,
          repoRoot: repo,
        }),
      (err: unknown) => err instanceof Error && err.message.includes("must set `draft: true`"),
    );

    assert.doesNotThrow(() =>
      verifyStagedDocsAndChangelog({
        stagedFiles: ["src/hooks/antigravity.rs", "docs/changelog/v0-5-4.mdx"],
        version: "0.5.4",
        currentTagExists: false,
        repoRoot: repo,
      }),
    );

    writeFileSync(join(repo, "docs", "changelog", "v0-5-4.mdx"), v054Draft, "utf8");
    assert.throws(
      () =>
        validateChangelogFile("docs/changelog/v0-5-4.mdx", "0.5.4", {
          forbidDraft: true,
          repoRoot: repo,
        }),
      (err: unknown) => err instanceof Error && err.message.includes("must not set `draft: true`"),
    );

    writeFileSync(join(repo, "docs", "hooks.mdx"), "Still cites `src/hooks.rs`.\n", "utf8");
    assert.throws(
      () =>
        verifyStagedDocsAndChangelog({
          stagedFiles: ["src/hooks.rs", "docs/changelog/v0-5-4.mdx"],
          deletedFiles: ["src/hooks.rs"],
          version: "0.5.3",
          currentTagExists: true,
          repoRoot: repo,
        }),
      (err: unknown) => err instanceof Error && err.message.includes("still references deleted"),
    );
  } finally {
    rmSync(repo, { recursive: true, force: true });
  }
});

void test("pre-commit hook gates staged Blume docs, changelog, generated types, and .scratch exclusions", () => {
  const repo = mkdtempSync(join(tmpdir(), "codemap-pre-commit-"));
  const shimDir = mkdtempSync(join(tmpdir(), "codemap-pre-commit-shims-"));
  try {
    const logFile = join(repo, ".invocations.log");
    const makeShim = (name: string): void => {
      const p = join(shimDir, name);
      writeFileSync(
        p,
        `#!/bin/sh\nprintf '%s %s\\n' ${JSON.stringify(name)} "$*" >> ${JSON.stringify(logFile)}\nexit 0\n`,
        "utf8",
      );
      chmodSync(p, 0o755);
    };
    makeShim("cargo");
    makeShim("npm");
    makeShim("npx");
    makeShim("actionlint");
    makeShim("zizmor");
    makeShim("shellcheck");
    makeShim("npx");

    execFileSync("git", ["init", "-q", "-b", "master"], { cwd: repo });
    execFileSync("git", ["config", "user.email", "test@ast-codemap.local"], { cwd: repo });
    execFileSync("git", ["config", "user.name", "Test"], { cwd: repo });
    mkdirSync(join(repo, ".githooks"), { recursive: true });
    copyFileSync(join(REPO_ROOT, ".githooks", "pre-commit"), join(repo, ".githooks", "pre-commit"));
    chmodSync(join(repo, ".githooks", "pre-commit"), 0o755);

    const env = {
      ...process.env,
      PATH: `${shimDir}${delimiter}${process.env["PATH"] ?? ""}`,
    };
    const runPreCommit = (): { status: number | null; stderr: string; log: string } => {
      rmSync(logFile, { force: true });
      const res = spawnSync(join(repo, ".githooks", "pre-commit"), [], {
        cwd: repo,
        env,
        encoding: "utf8",
      });
      return {
        status: res.status,
        stderr: res.stderr,
        log: readFileSync(logFile, { encoding: "utf8", flag: "a+" }),
      };
    };

    mkdirSync(join(repo, ".scratch"), { recursive: true });
    writeFileSync(join(repo, ".scratch", "tmp.txt"), "x\n", "utf8");
    execFileSync("git", ["add", "-f", ".scratch/tmp.txt"], { cwd: repo });
    const scratchRes = runPreCommit();
    assert.equal(scratchRes.status, 1, "pre-commit must reject staged .scratch/ files");
    assert.ok(scratchRes.stderr.includes(".scratch/"));
    execFileSync("git", ["reset", "-q"], { cwd: repo });

    mkdirSync(join(repo, "src"), { recursive: true });
    writeFileSync(join(repo, "src", "lib.rs"), "pub fn a() {}\n", "utf8");
    execFileSync("git", ["add", "src/lib.rs"], { cwd: repo });
    const srcRes = runPreCommit();
    assert.equal(srcRes.status, 0, srcRes.stderr);
    assert.ok(srcRes.log.includes("npm run --silent check:staged-docs"), srcRes.log);
    assert.ok(srcRes.log.includes("cargo test --lib --locked -- docs_"), srcRes.log);
    assert.ok(srcRes.log.includes("cargo test -p xtask --locked -- docs_"), srcRes.log);
    assert.ok(srcRes.log.includes("npm run --silent check:types-generated"), srcRes.log);
    assert.ok(srcRes.log.includes("npx --no-install blume doctor"), srcRes.log);
    assert.ok(srcRes.log.includes("npx --no-install blume validate"), srcRes.log);
    assert.equal(srcRes.log.includes("blume check --isolated"), false, srcRes.log);

    execFileSync("git", ["reset", "-q"], { cwd: repo });
    mkdirSync(join(repo, ".github", "workflows"), { recursive: true });
    writeFileSync(join(repo, ".github", "workflows", "ci.yml"), "name: CI\n", "utf8");
    execFileSync("git", ["add", ".github/workflows/ci.yml"], { cwd: repo });
    const wfRes = runPreCommit();
    assert.equal(wfRes.status, 0, wfRes.stderr);
    assert.ok(wfRes.log.includes("actionlint"), wfRes.log);
    assert.ok(wfRes.log.includes("zizmor --persona pedantic .github/workflows"), wfRes.log);
    assert.equal(
      wfRes.log.includes("blume validate"),
      false,
      `workflow-only commit must not run Blume docs checks: ${wfRes.log}`,
    );
    assert.equal(
      wfRes.log.includes("cargo test -p xtask"),
      false,
      `workflow-only commit must not run Rust doc tests: ${wfRes.log}`,
    );

    mkdirSync(join(repo, "components"), { recursive: true });
    writeFileSync(join(repo, "components", "X.astro"), "---\n---\n", "utf8");
    execFileSync("git", ["add", "components/X.astro"], { cwd: repo });
    const compRes = runPreCommit();
    assert.equal(compRes.status, 0, compRes.stderr);
    assert.ok(compRes.log.includes("npx --no-install blume check --isolated"), compRes.log);
  } finally {
    rmSync(repo, { recursive: true, force: true });
    rmSync(shimDir, { recursive: true, force: true });
  }
});
