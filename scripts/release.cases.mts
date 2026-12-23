import assert from "node:assert/strict";
import { execFileSync, spawnSync, type SpawnSyncReturns } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  copyFileSync,
  cpSync,
  mkdirSync,
  mkdtempDisposableSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { pathToFileURL } from "node:url";
import { test } from "node:test";
import { resolveSettings } from "@anthropic-ai/claude-agent-sdk";
import { Octokit } from "@octokit/rest";
import { isMap, isSeq, parseDocument } from "yaml";
import type { VisualWidgets } from "../docs/_generated/types/visual-widgets.schema.ts";
import { REPO_ROOT } from "./generated-inputs.mts";
import { setupHermes } from "./setup-hermes.mts";
import {
  EXPECTED_BENCH_AGENTS,
  EXPECTED_BENCH_TASKS,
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
import { validateBenchReport, validateServerRegistry } from "./validators.mts";
import type {
  AgentBenchSummary,
  AgentId,
  BenchReport,
  RunMetrics,
  RunMode,
  TaskComparison,
  TaskId,
} from "./report-types.ts";

function sampleRun(agent: AgentId, mode: RunMode, task: TaskId): RunMetrics {
  return {
    agent,
    mode,
    task,
    cli_version: "1.0.0",
    started_at: "2026-12-10T23:59:59Z",
    completed_at: "2026-12-11T00:00:00Z",
    result_is_error: false,
    result_ms: 900,
    stream_closed_ms: 990,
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
      sha256: "0".repeat(64),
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
  if (valid.codemap === undefined) throw new Error("Missing executable in the benchmark fixture");
  const expectedDigest = valid.codemap.sha256;
  for (const agentId of EXPECTED_BENCH_AGENTS) {
    const agent = valid.agents[agentId];
    if (agent === undefined) throw new Error("Missing agent in the benchmark fixture");
    for (const taskId of EXPECTED_BENCH_TASKS) {
      const pair = agent.tasks[taskId];
      if (pair === undefined) throw new Error("Missing task in the benchmark fixture");
      if (!pair.default || !pair.codemap) throw new Error(`Missing run for ${agentId}/${taskId}`);
      pair.codemap.codemap = structuredClone(valid.codemap);
    }
  }
  assert.doesNotThrow(() => {
    verifyBenchmarks("0.4.0", valid, SAMPLE_WIDGETS);
    verifyBenchmarks("0.5.0", valid, SAMPLE_WIDGETS);
    verifyFreshBenchmarks("0.4.0", expectedDigest, valid, SAMPLE_WIDGETS);
  });

  if (!validateBenchReport(valid)) {
    throw new Error(`Invalid benchmark fixture: ${JSON.stringify(validateBenchReport.errors)}`);
  }
  const failedSdk = structuredClone(valid);
  const sdkRun = failedSdk.agents.claude?.tasks.symbol_lookup?.codemap;
  if (!sdkRun) throw new Error("Missing SDK fixture");
  sdkRun.result_is_error = true;
  assert.throws(
    () => verifyFreshBenchmarks("0.4.0", expectedDigest, failedSdk, SAMPLE_WIDGETS),
    (err: unknown) => err instanceof Error && err.message.includes("SDK result"),
  );
  const missingAgent = structuredClone(valid);
  delete missingAgent.agents.hermes;
  assert.throws(
    () => verifyFreshBenchmarks("0.4.0", expectedDigest, missingAgent, SAMPLE_WIDGETS),
    (err: unknown) => err instanceof Error && err.message.includes("agents.hermes is missing"),
  );
  const missingTask = structuredClone(valid);
  if (missingTask.agents.claude === undefined) throw new Error("Missing Claude fixture");
  delete missingTask.agents.claude.tasks.package_map;
  assert.throws(
    () => verifyFreshBenchmarks("0.4.0", expectedDigest, missingTask, SAMPLE_WIDGETS),
    (err: unknown) =>
      err instanceof Error && err.message.includes("agents.claude.tasks.package_map is missing"),
  );
  assert.throws(
    () => verifyFreshBenchmarks("0.4.0", "f".repeat(64), valid, SAMPLE_WIDGETS),
    (err: unknown) => err instanceof Error && err.message.includes("requested executable SHA-256"),
  );
  const invalidDate = structuredClone(valid);
  invalidDate.generated_at = "invalid";
  assert.throws(
    () => verifyFreshBenchmarks("0.4.0", expectedDigest, invalidDate, SAMPLE_WIDGETS),
    (err: unknown) => err instanceof Error && err.message.includes("generation timestamp"),
  );
  const retained = structuredClone(valid);
  const oldRun = retained.agents.hermes?.tasks.package_map?.codemap;
  assert.ok(oldRun?.codemap);
  oldRun.codemap.sha256 = "1".repeat(64);
  assert.throws(
    () => verifyFreshBenchmarks("0.4.0", expectedDigest, retained, SAMPLE_WIDGETS),
    (error: unknown) =>
      error instanceof Error &&
      error.message.includes("hermes.tasks.package_map.codemap: executable"),
  );
  oldRun.codemap.sha256 = valid.codemap.sha256;
  oldRun.codemap.version = "codemap 0.3.9";
  assert.throws(
    () => verifyFreshBenchmarks("0.4.0", expectedDigest, retained, SAMPLE_WIDGETS),
    (error: unknown) => error instanceof Error && error.message.includes("executable version"),
  );
  delete oldRun.codemap;
  assert.throws(
    () => verifyFreshBenchmarks("0.4.0", expectedDigest, retained, SAMPLE_WIDGETS),
    (error: unknown) => error instanceof Error && error.message.includes("SHA-256"),
  );
  const mixed = structuredClone(valid);
  const baseline = mixed.agents.claude?.tasks.symbol_lookup?.default;
  assert.ok(baseline);
  baseline.stream_closed_ms = 100;
  baseline.cli_version = "older";
  baseline.task = "package_map";
  assert.throws(
    () => verifyFreshBenchmarks("0.4.0", expectedDigest, mixed, SAMPLE_WIDGETS),
    (error: unknown) =>
      error instanceof Error &&
      error.message.includes("stream closure") &&
      error.message.includes("CLI version") &&
      error.message.includes("run identity"),
  );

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
      verifyFreshBenchmarks("0.5.0", expectedDigest, historicalQuota, SAMPLE_WIDGETS);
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
      verifyFreshBenchmarks("0.4.0", expectedDigest, missingGrading, SAMPLE_WIDGETS);
    },
    (err: unknown) => err instanceof Error && err.message.includes("missing graded_against"),
  );

  const wrongVersion = sampleBenchReport();
  wrongVersion.codemap = { version: "codemap 0.3.9", sha256: "0000" };
  assert.throws(
    () => {
      verifyFreshBenchmarks("0.4.0", expectedDigest, wrongVersion, SAMPLE_WIDGETS);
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

void test("the required workflow check rejects missing, skipped, failed and cancelled CI evidence", () => {
  const ci = parseDocument(readFileSync(join(REPO_ROOT, ".github/workflows/ci.yml"), "utf8"));
  assert.deepEqual(ci.errors, []);
  const jobs = ci.get("jobs");
  if (!isMap(jobs)) throw new Error("Missing jobs");
  const gate = jobs.get("workflows");
  if (!isMap(gate)) throw new Error("Missing workflow gate");
  assert.equal(gate.get("name"), "Workflows (actionlint & zizmor)");
  assert.equal(gate.get("if"), "always()");
  const needs = gate.get("needs");
  const steps = gate.get("steps");
  if (!isSeq(needs) || !isSeq(steps)) throw new Error("Missing workflow dependencies or steps");
  const verify = steps.items.at(-1);
  if (!isMap(verify)) throw new Error("Missing final verification");
  assert.equal(verify.get("if"), "always()");
  assert.equal(verify.getIn(["env", "RESULTS"]), "${{ toJSON(needs) }}");
  assert.equal(verify.getIn(["env", "WORKFLOW_CHECKS"]), "${{ job.status }}");
  const script = verify.get("run");
  if (typeof script !== "string") throw new Error("Missing verification script");
  using dir = mkdtempDisposableSync(join(tmpdir(), "codemap-ci-"));
  const success = { result: "success" };
  const skipped = { result: "skipped" };
  const outputs = { rust: "true", rust_ast: "true", docs_site: "true" };
  const full = {
    changes: { result: "success", outputs },
    workflow_lint: success,
    rust: success,
    rust_lint: success,
    fuzz_lint: success,
    rust_deps: success,
    cli_1: success,
    cli_2: success,
    cli_3: success,
    cli_4: success,
    rust_checks: success,
    package: success,
    msrv: success,
    ts: success,
    policy: skipped,
    docs: success,
  };
  assert.equal(ci.hasIn(["jobs", "workflow_lint", "needs"]), false);
  assert.deepEqual(needs.toJSON(), Object.keys(full));
  assert.equal(jobs.items.length, Object.keys(full).length + 1);
  const partial = {
    ...full,
    changes: { result: "success", outputs: { ...outputs, rust: "false", docs_site: "false" } },
    rust: skipped,
    rust_lint: skipped,
    fuzz_lint: skipped,
    rust_deps: skipped,
    cli_1: skipped,
    cli_2: skipped,
    cli_3: skipped,
    cli_4: skipped,
    rust_checks: skipped,
    msrv: skipped,
    package: skipped,
    docs: skipped,
    policy: success,
  };
  const cases = [
    { evidence: full, pass: true },
    { evidence: partial, pass: true },
    { evidence: { ...partial, policy: skipped }, pass: false },
    {
      evidence: { ...full, changes: { result: "success", outputs: { ...outputs, rust: "" } } },
      pass: false,
    },
    {
      evidence: {
        ...full,
        changes: { result: "success", outputs: { ...outputs, rust_ast: "false" } },
      },
      pass: false,
    },
    { evidence: { ...full, docs: undefined }, pass: false },
    { evidence: { ...full, workflow_lint: skipped }, pass: false },
    { evidence: { ...full, workflow_lint: { result: "failure" } }, pass: false },
    { evidence: { ...full, msrv: skipped }, pass: false },
    { evidence: { ...full, package: { result: "cancelled" } }, pass: false },
    { evidence: { ...full, rust: { result: "failure" } }, pass: false },
    { evidence: { ...full, cli_1: undefined }, pass: false },
    { evidence: { ...full, cli_2: skipped }, pass: false },
    { evidence: { ...full, cli_3: { result: "failure" } }, pass: false },
    { evidence: { ...full, cli_4: { result: "cancelled" } }, pass: false },
    { evidence: { ...full, rust_checks: skipped }, pass: false },
    { evidence: { ...full, fuzz_lint: skipped }, pass: false },
    { evidence: { ...full, rust_lint: skipped }, pass: false },
    { evidence: { ...full, rust_deps: skipped }, pass: false },
    { evidence: { ...full, ts: { result: "neutral" } }, pass: false },
    { evidence: full, checks: "failure", pass: false },
  ];
  for (const [index, scenario] of cases.entries()) {
    const summary = join(dir.path, String(index));
    const result: SpawnSyncReturns<string> = spawnSync(
      "/bin/bash",
      ["-eo", "pipefail", "-c", script],
      {
        encoding: "utf8",
        env: {
          PATH: process.env["PATH"],
          RESULTS: JSON.stringify(scenario.evidence),
          WORKFLOW_CHECKS: scenario.checks ?? "success",
          GITHUB_STEP_SUMMARY: summary,
        },
      },
    );
    assert.equal(
      result.status === 0,
      scenario.pass,
      `${String(index)} ${result.stdout} ${result.stderr}`,
    );
    assert.equal(result.stdout.includes("::error"), !scenario.pass);
    assert.ok(readFileSync(summary, "utf8").length > 0);
  }
});

void test("schema probes accept only a verified 404 and reject broken tool output", () => {
  const workflow = parseDocument(
    readFileSync(join(REPO_ROOT, ".github/workflows/schema-drift.yml"), "utf8"),
  );
  assert.deepEqual(workflow.errors, []);
  const steps = workflow.getIn(["jobs", "drift", "steps"]);
  if (!isSeq(steps)) throw new Error("Missing drift checks");
  const http = steps.items.find(
    (step) => isMap(step) && step.get("name") === "Probe upstream capability shifts",
  );
  const tools = steps.items.find(
    (step) => isMap(step) && step.get("name") === "Check Oxlint and schema capabilities",
  );
  if (!isMap(http) || !isMap(tools)) throw new Error("Missing probes");
  const probe = http.get("run");
  const checks = tools.get("run");
  if (typeof probe !== "string" || typeof checks !== "string")
    throw new Error("Missing probe commands");
  using dir = mkdtempDisposableSync(join(tmpdir(), "codemap-probes-"));
  writeFileSync(join(dir.path, "curl"), '#!/bin/sh\nprintf "%s" "$CODE"\nexit "$STATUS"\n', {
    mode: 0o700,
  });
  for (const code of ["404", "200", "429", "500", "", "invalid", "transport"]) {
    const result: SpawnSyncReturns<string> = spawnSync(
      "/bin/bash",
      ["-eo", "pipefail", "-c", probe],
      {
        encoding: "utf8",
        env: { PATH: dir.path, CODE: code, STATUS: code === "transport" ? "56" : "0" },
      },
    );
    assert.equal(result.status, code === "404" ? 0 : code === "transport" ? 56 : 1, result.stderr);
  }
  writeFileSync(
    join(dir.path, "npx"),
    '#!/bin/sh\nif [ "$3" = --help ]; then echo "Usage: --config"; else printf "%s" "$RULES"; exit "$STATUS"; fi\n',
    { mode: 0o700 },
  );
  const valid = JSON.stringify([{ value: "valid-rule" }]);
  for (const rules of [valid, "", "invalid", "[]", "[{}]", "failure"]) {
    const result: SpawnSyncReturns<string> = spawnSync(
      "/bin/bash",
      ["-eo", "pipefail", "-c", checks],
      {
        cwd: REPO_ROOT,
        encoding: "utf8",
        env: {
          RUNNER_TEMP: dir.path,
          PATH: `${dir.path}${delimiter}${process.env["PATH"] ?? ""}`,
          RULES: rules === "failure" ? valid : rules,
          STATUS: rules === "failure" ? "9" : "0",
        },
      },
    );
    assert.equal(result.status === 0, rules === valid, `${rules}: ${result.stderr}`);
  }
});

void test("Dependabot rejects untrusted check results and propagates merge failures", () => {
  const workflow = parseDocument(
    readFileSync(join(REPO_ROOT, ".github/workflows/dependabot-auto-merge.yml"), "utf8"),
  );
  assert.deepEqual(workflow.errors, []);
  const script = workflow.getIn(["jobs", "merge", "steps", 0, "run"]);
  if (typeof script !== "string") throw new Error("Missing merge step");
  using dir = mkdtempDisposableSync(join(tmpdir(), "codemap-merge-"));
  const sha = "a".repeat(40);
  const run = {
    head_sha: sha,
    event: "pull_request",
    status: "completed",
    conclusion: "success",
    path: ".github/workflows/ci.yml",
  };
  const app = { id: 15368 };
  const name = "Workflows (actionlint & zizmor)";
  const gate = { ...run, name, app };
  const ts = { ...run, name: "TypeScript, schemas, manifests, and hooks", app };
  const operations = `#!/bin/sh
case "$1 $2" in
  'pr list') printf '%s' "$PRS" ;;
  'api repos/fixture/actions/runs?'*) printf '%s' "$RUNS" ;;
  'api repos/fixture/commits/'*'/check-runs?'*) printf '%s' "$CHECKS" ;;
  'api repos/fixture/commits/'*'/status?'*) printf '%s' "$STATUSES" ;;
  'pr merge') echo 'attempted merge'; exit 17 ;;
  *) exit 19 ;;
esac\n`;
  writeFileSync(join(dir.path, "gh"), operations, { mode: 0o700 });
  for (const check of [
    gate,
    { ...gate, name: `not ${name}` },
    { ...gate, app: { id: 1 } },
    { ...gate, conclusion: "skipped" },
    { ...gate, head_sha: "b".repeat(40) },
  ]) {
    const result: SpawnSyncReturns<string> = spawnSync(
      "/bin/bash",
      ["-eo", "pipefail", "-c", script],
      {
        cwd: dir.path,
        encoding: "utf8",
        env: {
          PATH: `${dir.path}${delimiter}${process.env["PATH"] ?? ""}`,
          GH_REPO: "fixture",
          RUNNER_TEMP: dir.path,
          GITHUB_STEP_SUMMARY: join(dir.path, "summary"),
          PRS: JSON.stringify([
            { number: 1, headRefOid: sha, isDraft: false, mergeable: "MERGEABLE" },
          ]),
          RUNS: JSON.stringify({ total_count: 1, workflow_runs: [run] }),
          CHECKS: JSON.stringify({ total_count: 2, check_runs: [check, ts] }),
          STATUSES: JSON.stringify({ sha, statuses: [], total_count: 0 }),
        },
      },
    );
    assert.equal(result.status, check === gate ? 17 : 1, `${result.stdout} ${result.stderr}`);
    assert.equal(result.stdout.includes("attempted merge"), check === gate);
    assert.ok(result.stdout.includes("::error::"));
  }
});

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
  assert.ok(cmdVerifyBody.includes("await VERIFY_TYPED_SCRIPTS.reduce("));
  assert.ok(cmdVerifyBody.includes("CODEMAP_BIN: VERIFICATION_BIN"));
  assert.ok(cmdVerifyBody.includes("fileSha256(VERIFICATION_BIN) !== digest"));
  assert.ok(
    cmdVerifyBody.includes('["./scripts/check-plugin-hooks.mts", "--offline"], verifiedEnv'),
  );
  for (const script of ["lint", "typecheck", "check:deps", "check:oxcgen"]) {
    assert.equal(VERIFY_NPM_SCRIPTS.filter((name) => name === script).length, 1);
  }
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
  for (const script of ["check:hooks", "check:oracles", "check:mcp-inspector"]) {
    assert.equal(VERIFY_NPM_SCRIPTS.filter((name) => name === script).length, 1);
    assert.ok(cmdVerifyBody.includes(`["run", "${script}"], verifiedEnv`));
  }
  for (const directScript of ["types", "setup:pyright", "check:package"]) {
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

function prepareGitHookFixture(root: string, hook: "pre-push" | "pre-commit") {
  const repo = join(root, "repo");
  const shimDir = join(root, "tools");
  mkdirSync(repo);
  mkdirSync(shimDir);
  const logFile = join(root, "invocations.log");
  const localKeys = new Set(
    execFileSync("git", ["rev-parse", "--local-env-vars"], {
      cwd: REPO_ROOT,
      encoding: "utf8",
      timeout: 5000,
    })
      .trim()
      .split("\n"),
  );
  const env = {
    ...Object.fromEntries(Object.entries(process.env).filter(([key]) => !localKeys.has(key))),
    HOOK_TEST_LOG: logFile,
    PATH: `${shimDir}${delimiter}${process.env["PATH"] ?? ""}`,
  };
  const gitOptions = { cwd: repo, env, timeout: 15000 };
  for (const name of ["cargo", "npm", "npx", "actionlint", "zizmor", "shellcheck"]) {
    writeFileSync(
      join(shimDir, name),
      `#!/bin/sh\nprintf '%s %s\\n' ${name} "$*" >> "$HOOK_TEST_LOG"\nif [ "$*" = "run --silent lint" ]; then sleep 0.1; echo lint-finished >> "$HOOK_TEST_LOG"; if [ -f fail-lint ]; then exit 1; fi; fi\nexit 0\n`,
      { mode: 0o755, flag: "wx" },
    );
  }
  execFileSync("git", ["init", "-q", "-b", "master"], gitOptions);
  execFileSync("git", ["config", "user.email", "test@ast-codemap.local"], gitOptions);
  execFileSync("git", ["config", "user.name", "Test"], gitOptions);
  mkdirSync(join(repo, ".githooks"), { recursive: true });
  const path = join(repo, ".githooks", hook);
  copyFileSync(join(REPO_ROOT, ".githooks", hook), path);
  chmodSync(path, 0o755);
  const args = hook === "pre-push" ? ["origin", "https://example.invalid/repo.git"] : [];
  const run = (input = "") => {
    writeFileSync(logFile, "");
    const result = spawnSync(path, args, { ...gitOptions, input, encoding: "utf8" });
    if (result.error) throw result.error;
    if (result.signal) throw new Error(`${hook} terminated by ${result.signal}`);
    return {
      status: result.status,
      stdout: result.stdout,
      stderr: result.stderr,
      log: readFileSync(logFile, "utf8"),
    };
  };
  return { repo, gitOptions, run };
}

void test("pre-push hook skips redundantly only on clean matching release stamp, scopes Rust on docs-only pushes, and fails closed otherwise", () => {
  using fixture = mkdtempDisposableSync(join(tmpdir(), "codemap-pre-push-"));
  const { repo, gitOptions, run } = prepareGitHookFixture(fixture.path, "pre-push");
  writeFileSync(join(repo, ".gitignore"), ".blume/\n.scratch/\n", "utf8");
  mkdirSync(join(repo, "docs"), { recursive: true });
  writeFileSync(join(repo, "docs", "a.mdx"), "# A\n", "utf8");
  execFileSync("git", ["add", "-A"], gitOptions);
  execFileSync("git", ["commit", "-q", "-m", "init"], gitOptions);
  const baseSha = execFileSync("git", ["rev-parse", "HEAD"], {
    ...gitOptions,
    encoding: "utf8",
  }).trim();

  writeFileSync(join(repo, "docs", "a.mdx"), "# A updated\n", "utf8");
  execFileSync("git", ["add", "-A"], gitOptions);
  execFileSync("git", ["commit", "-q", "-m", "docs update"], gitOptions);
  const headSha = execFileSync("git", ["rev-parse", "HEAD"], {
    ...gitOptions,
    encoding: "utf8",
  }).trim();
  const headTree = execFileSync("git", ["rev-parse", "HEAD^{tree}"], {
    ...gitOptions,
    encoding: "utf8",
  }).trim();
  execFileSync("git", ["tag", "-a", "v0.5.3", "-m", "Release v0.5.3"], gitOptions);
  const tagOid = execFileSync("git", ["rev-parse", "refs/tags/v0.5.3"], {
    ...gitOptions,
    encoding: "utf8",
  }).trim();

  mkdirSync(join(repo, ".scratch"), { recursive: true });
  writeFileSync(join(repo, ".scratch", "foreign.txt"), "another session", "utf8");
  const runHook = (stdin: string, expectedExit = 0): string => {
    const res = run(stdin);
    assert.equal(res.status, expectedExit, `pre-push: ${res.stdout}${res.stderr}`);
    assert.equal(readFileSync(join(repo, ".scratch", "foreign.txt"), "utf8"), "another session");
    return res.log;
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

  writeFileSync(join(repo, "fail-lint"), "broken");
  const failedLog = runHook("", 1);
  const pushOrder = failedLog
    .split("\n")
    .filter((line) =>
      [
        "npm run --silent lint",
        "lint-finished",
        "npm run --silent typecheck",
        "npm run --silent check:oxcgen",
      ].includes(line),
    );
  assert.deepEqual(pushOrder, [
    "npm run --silent lint",
    "lint-finished",
    "npm run --silent typecheck",
    "npm run --silent check:oxcgen",
  ]);
  rmSync(join(repo, "fail-lint"));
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
  execFileSync("git", ["add", "-A"], gitOptions);
  execFileSync("git", ["commit", "-q", "-m", "rust change"], gitOptions);
  const rustHead = execFileSync("git", ["rev-parse", "HEAD"], {
    ...gitOptions,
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
  assert.equal(runHook("refs/heads/master truncated\n", 1), "");
  assert.equal(
    runHook(
      `refs/heads/master ${rustHead} refs/heads/master ${baseSha}\nrefs/heads/other ${headSha} refs/heads/other ${baseSha}\n`,
      1,
    ),
    "",
  );
  writeFileSync(join(repo, "unclassified.input"), "verify\n");
  execFileSync("git", ["add", "unclassified.input"], gitOptions);
  execFileSync("git", ["commit", "-q", "-m", "unknown input"], gitOptions);
  const unknownHead = execFileSync("git", ["rev-parse", "HEAD"], {
    ...gitOptions,
    encoding: "utf8",
  }).trim();
  const unknownLog = runHook(`refs/heads/master ${unknownHead} refs/heads/master ${rustHead}\n`);
  assert.ok(unknownLog.includes("cargo test --workspace --locked"), unknownLog);
  assert.ok(unknownLog.includes("npm run --silent check:repository"), unknownLog);
  assert.ok(unknownLog.includes("blume validate"), unknownLog);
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

void test("Hermes materializes both packages in bulk and reuses the verified tree", async () => {
  using dir = mkdtempDisposableSync(join(tmpdir(), "codemap-sparse-"));
  const remote = join(dir.path, "upstream");
  const root = join(dir.path, "python");
  const hash = createHash("sha256");
  for (const name of ["agent", "hermes_cli", "unrelated"]) {
    mkdirSync(join(remote, name), { recursive: true });
    for (const file of ["a.py", "b.py", "c.py"]) {
      const path = `${name}/${file}`;
      writeFileSync(join(remote, path), path);
      if (name !== "unrelated")
        hash.update(path).update("\0").update(createHash("sha256").update(path).digest());
    }
  }
  const options = {
    cwd: remote,
    env: { PATH: process.env["PATH"], HOME: dir.path },
    timeout: 10000,
  };
  execFileSync("git", ["init", "-q"], options);
  execFileSync("git", ["config", "uploadpack.allowFilter", "true"], options);
  execFileSync("git", ["add", "."], options);
  execFileSync(
    "git",
    [
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "commit",
      "-qm",
      "fixture",
    ],
    options,
  );
  const revision = execFileSync("git", ["rev-parse", "HEAD"], {
    ...options,
    encoding: "utf8",
  }).trim();
  const digest = createHash("sha256")
    .update(revision)
    .update("\0")
    .update(hash.digest())
    .digest("hex");
  const trace = join(dir.path, "git.trace");
  const prior = process.env["GIT_TRACE2_EVENT"];
  try {
    process.env["GIT_TRACE2_EVENT"] = trace;
    await setupHermes(root, pathToFileURL(remote).href, revision, digest);
    const operations = readFileSync(trace, "utf8");
    const fetches = operations
      .split("\n")
      .filter(
        (line) =>
          line.includes('"child_start"') && line.includes('"fetch"') && line.includes('"--stdin"'),
      );
    assert.ok(
      fetches.length > 0 && fetches.length < 6,
      `Expected batched fetches: ${String(fetches.length)}`,
    );
    assert.deepEqual(readdirSync(join(root, "hermes-imports")).toSorted(), ["agent", "hermes_cli"]);
    await setupHermes(root, "file:///missing", revision, digest);
    await assert.rejects(
      setupHermes(root, "file:///missing", "a".repeat(40), digest),
      (error: unknown) => error instanceof Error && error.message.includes("SHA-256 mismatch"),
    );
    await setupHermes(root, "file:///missing", revision, digest);
    rmSync(join(root, "hermes-imports", "hermes_cli", "a.py"));
    await assert.rejects(
      setupHermes(root, "file:///missing", revision, digest),
      (error: unknown) => error instanceof Error && error.message.includes("SHA-256 mismatch"),
    );
    assert.equal(readFileSync(trace, "utf8"), operations);
  } finally {
    if (prior === undefined) delete process.env["GIT_TRACE2_EVENT"];
    else process.env["GIT_TRACE2_EVENT"] = prior;
  }
});

void test("Hermes revision override is scoped to the schema drift workflow", () => {
  const tag = "v1.0.0";
  const repository = "fixture/fixture";
  for (const workflow of ["ci.yml", "schema-drift.yml"]) {
    const result = spawnSync(
      process.execPath,
      [
        "--input-type=module",
        "-e",
        'import {HERMES_REVISION} from "./scripts/hermes-source.mts"; console.log(HERMES_REVISION)',
      ],
      {
        cwd: REPO_ROOT,
        encoding: "utf8",
        timeout: 5000,
        env: {
          HERMES_TAG: tag,
          GITHUB_ACTIONS: "true",
          GITHUB_REPOSITORY: repository,
          GITHUB_WORKFLOW_REF: `${repository}/.github/workflows/${workflow}@refs/heads/master`,
        },
      },
    );
    if (result.error) throw result.error;
    if (workflow === "schema-drift.yml") {
      assert.equal(result.status, 0, result.stderr);
      assert.equal(result.stdout.trim(), tag);
    } else {
      assert.equal(result.status, 1);
      assert.ok(result.stderr.includes("Hermes revision override"));
    }
  }
});

void test("Hermes timeout stops the owned Git process group before stage removal", async () => {
  using dir = mkdtempDisposableSync(join(tmpdir(), "codemap-timeout-"));
  const root = join(dir.path, "python");
  const pidFile = join(dir.path, "pid");
  writeFileSync(
    join(dir.path, "git"),
    `#!/bin/sh\nif [ "$1" = fetch ]; then\n  /bin/sleep 15 &\n  echo $! > ../../pid\n  wait\nfi\n`,
    { mode: 0o700 },
  );
  const prior = process.env["PATH"];
  try {
    process.env["PATH"] = dir.path;
    await assert.rejects(
      setupHermes(root, "unused", "test", "unused", 500),
      (error: unknown) =>
        error instanceof Error &&
        error.message.includes("git fetch timeout") &&
        error.message.includes("SIGKILL") &&
        "status" in error &&
        error.status === 124,
    );
    const pid = Number(readFileSync(pidFile, "utf8").trim());
    assert.ok(Number.isSafeInteger(pid) && pid > 0);
    assert.throws(() => process.kill(pid, 0), { code: "ESRCH" });
    assert.deepEqual(readdirSync(root), []);
  } finally {
    if (prior === undefined) delete process.env["PATH"];
    else process.env["PATH"] = prior;
  }
});

void test("Hermes setup rejects fetch failures and corrupt cached imports", () => {
  using dir = mkdtempDisposableSync(join(tmpdir(), "codemap-hermes-"));
  const source = join(dir.path, "target/python/hermes-imports/agent");
  const previous = join(source, "context_references.py");
  writeFileSync(join(dir.path, "git"), `#!/bin/sh\nif [ "$1" = fetch ]; then exit 22; fi\n`, {
    mode: 0o700,
  });
  for (const cached of [false, true]) {
    if (cached) {
      mkdirSync(source, { recursive: true });
      writeFileSync(previous, "previous");
    }
    const summary = join(dir.path, `summary-${String(cached)}`);
    const result = spawnSync(process.execPath, [join(REPO_ROOT, "scripts/setup-hermes.mts")], {
      cwd: dir.path,
      env: { PATH: dir.path, GITHUB_STEP_SUMMARY: summary },
      encoding: "utf8",
    });
    assert.equal(result.status, cached ? 1 : 22, result.stderr);
    assert.ok(
      result.stderr.includes(cached ? "SHA-256 mismatch" : "git fetch failed"),
      result.stderr,
    );
    assert.ok(result.stderr.includes("::error file=scripts/setup-hermes.mts"));
    assert.ok(
      readFileSync(summary, "utf8").includes(cached ? "SHA-256 mismatch" : "git fetch failed"),
    );
    if (cached) assert.equal(readFileSync(previous, "utf8"), "previous");
  }
});

void test("package verification requires a fresh Cargo archive with all original notices before the publish dry run", () => {
  using dir = mkdtempDisposableSync(join(tmpdir(), "codemap-package-"));
  const output = join(dir.path, "target/publish-verify/package");
  const crate = "ast-codemap-1.2.3";
  const archive = join(output, `${crate}.crate`);
  mkdirSync(output, { recursive: true });
  const calls = join(dir.path, "calls");
  writeFileSync(
    join(dir.path, "cargo"),
    `#!/bin/sh
set -eu
printf '%s\\n' "$*" >> calls
case "$1" in
  metadata) printf '%s' '{"packages":[{"name":"ast-codemap","version":"1.2.3"}]}' ;;
  package)
    case "$MODE" in
      missing|stale) exit 0 ;;
      empty) : > "$ARCHIVE" ;;
      *) tar -czf "$ARCHIVE" "$CRATE" ;;
    esac ;;
  publish) test "$2" = --dry-run ;;
  *) exit 9 ;;
esac\n`,
    { mode: 0o700 },
  );
  for (const file of ["LICENSE", "LICENSE-oxc", "LICENSE-oxcgen", "licenses"]) {
    cpSync(join(REPO_ROOT, file), join(dir.path, file), { recursive: true });
    cpSync(join(REPO_ROOT, file), join(dir.path, crate, file), { recursive: true });
  }
  const notice = join(dir.path, crate, "licenses/unicode-id-start-1.1.2/LICENSE-UNICODE");
  const saved = readFileSync(notice);
  for (const mode of ["missing", "valid", "stale", "empty", "modified", "omitted"]) {
    if (mode === "modified") writeFileSync(notice, Buffer.concat([saved, Buffer.from("changed")]));
    if (mode === "omitted") rmSync(notice);
    writeFileSync(calls, "");
    const result: SpawnSyncReturns<string> = spawnSync(
      process.execPath,
      [join(REPO_ROOT, "scripts/check-package.mts")],
      {
        cwd: dir.path,
        env: {
          PATH: `${dir.path}${delimiter}${process.env["PATH"] ?? ""}`,
          MODE: mode,
          ARCHIVE: archive,
          CRATE: crate,
        },
        encoding: "utf8",
        timeout: 10000,
      },
    );
    assert.equal(result.status, mode === "valid" ? 0 : 1, `${mode}: ${result.stderr}`);
    const commands = readFileSync(calls, "utf8").trim().split("\n");
    assert.equal(commands[1], "package --locked -p ast-codemap --target-dir target/publish-verify");
    assert.deepEqual(
      commands.slice(2),
      mode === "valid"
        ? ["publish --dry-run --locked -p ast-codemap --target-dir target/publish-verify"]
        : [],
    );
  }
});

void test("the installer checks the requested version before replacing the executable", () => {
  using dir = mkdtempDisposableSync(join(tmpdir(), "codemap-install-"));
  const stage =
    process.arch === "arm64" ? "codemap-aarch64-apple-darwin" : "codemap-x86_64-apple-darwin";
  const archive = `${stage}.tar.gz`;
  mkdirSync(join(dir.path, stage));
  const binary = join(dir.path, stage, "codemap");
  const installed = join(dir.path, "codemap");
  writeFileSync(installed, "previous");
  for (const response of ["exit 42", "echo 'codemap 1.0.0'", "echo 'codemap 2.0.0'"]) {
    writeFileSync(binary, `#!/bin/sh\n${response}\n`, { mode: 0o700 });
    execFileSync("tar", ["-czf", archive, stage], { cwd: dir.path });
    const digest = createHash("sha256")
      .update(readFileSync(join(dir.path, archive)))
      .digest("hex");
    writeFileSync(join(dir.path, "SHA256SUMS"), `${digest}  ${archive}\n`);
    const result = spawnSync("/bin/sh", [join(REPO_ROOT, "scripts/install.sh")], {
      env: {
        ...process.env,
        CODEMAP_VERSION: "v2.0.0",
        CODEMAP_RELEASE_BASE_URL: pathToFileURL(dir.path).href,
        CODEMAP_INSTALL_DIR: dir.path,
      },
      encoding: "utf8",
    });
    if (response === "echo 'codemap 2.0.0'") {
      assert.equal(result.status, 0, result.stderr);
      assert.deepEqual(readFileSync(installed), readFileSync(binary));
    } else {
      assert.equal(result.status, response === "exit 42" ? 42 : 1, result.stderr);
      assert.equal(readFileSync(installed, "utf8"), "previous");
    }
  }
});

void test("unsupported hosts cannot run an override or activate an installation", () => {
  using dir = mkdtempDisposableSync(join(tmpdir(), "codemap-platform-"));
  const probe = join(dir.path, "uname");
  const roots = [
    ".",
    "claude/ast-codemap",
    "codex/ast-codemap",
    "antigravity/ast-codemap",
    "hermes/ast-codemap",
  ];
  for (const [system, arch] of [
    ["Linux", "x86_64"],
    ["Linux", "aarch64"],
    ["Darwin", "i386"],
  ]) {
    writeFileSync(
      probe,
      `#!/bin/sh\ncase "$1" in -s) echo ${system} ;; -m) echo ${arch} ;; *) exit 2 ;; esac\n`,
      { mode: 0o700 },
    );
    for (const script of [
      ...roots.map((root) => join(root, "scripts/codemap")),
      "scripts/install.sh",
    ]) {
      const result = spawnSync("/bin/sh", [script, "--activate", "invalid"], {
        cwd: REPO_ROOT,
        env: { PATH: dir.path, CODEMAP_BIN: "/usr/bin/true", CODEMAP_INSTALL_DIR: dir.path },
        encoding: "utf8",
      });
      assert.equal(result.status, 1, script);
      assert.ok(result.stderr.includes(`unsupported platform ${system}:${arch}`), result.stderr);
    }
  }
});

void test("release.yml guards push-to-master auto-release, tag-after-build ordering, checkout-free gh release, crates.io redirects and native Mac builds", () => {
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
    releaseYml.split("\n").some((line) => line.trim() === "run: cargo publish --locked"),
    "crates.io publication must retain Cargo verification and use the lockfile",
  );
  assert.equal(releaseYml.includes("--no-verify"), false);
  assert.ok(
    releaseYml.includes("defaults:\n      run:\n        shell: bash"),
    "Native Mac builds must default run steps to bash",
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
  const release = parseDocument(releaseYml);
  assert.deepEqual(release.errors, []);
  const matrix = release.getIn(["jobs", "build", "strategy", "matrix", "include"]);
  if (!isSeq(matrix)) throw new Error("Missing native build matrix");
  assert.deepEqual(matrix.toJSON(), [
    { os: "macos-latest", target: "aarch64-apple-darwin", archive: "tar.gz", smoke_test: true },
    { os: "macos-15-intel", target: "x86_64-apple-darwin", archive: "tar.gz", smoke_test: true },
  ]);
  for (const job of ["test", "crates-io"]) {
    assert.equal(release.getIn(["jobs", job, "runs-on"]), "macos-latest");
  }
  const installers = parseDocument(
    readFileSync(join(REPO_ROOT, ".github/workflows/installers.yml"), "utf8"),
  );
  assert.deepEqual(installers.errors, []);
  const systems = installers.getIn(["jobs", "install", "strategy", "matrix", "os"]);
  if (!isSeq(systems)) throw new Error("Missing installer matrix");
  assert.deepEqual(systems.toJSON(), ["macos-latest", "macos-15-intel"]);
  const cargoToml = readFileSync(join(REPO_ROOT, "Cargo.toml"), "utf8");
  assert.equal(
    cargoToml.includes("codegen-units = 1"),
    false,
    "Cargo.toml [profile.release] must not pin codegen-units = 1",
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
    ciYml.includes("run: npm run check:package"),
    "CI must use the shared package verifier",
  );
  assert.ok(
    ciYml.includes("npx playwright install --with-deps --only-shell chromium"),
    "ci.yml docs job must install only chromium headless shell per Playwright CI guidance",
  );
  const ci = parseDocument(ciYml);
  assert.deepEqual(ci.errors, []);
  for (const job of ["rust", "rust_lint", "fuzz_lint", "rust_deps"]) {
    assert.equal(ci.getIn(["jobs", job, "needs"]), "changes");
  }
  for (const part of [1, 2, 3, 4]) {
    const job = `cli_${String(part)}`;
    assert.equal(ci.getIn(["jobs", job, "needs"]), "rust");
    assert.equal(ci.getIn(["jobs", job, "env", "PARTITION"]), `slice:${String(part)}/4`);
    assert.equal(ci.getIn(["jobs", job, "runs-on"]), "macos-latest");
  }
  assert.equal(ci.getIn(["jobs", "rust_checks", "needs"]), "rust");
  assert.equal(ciYml.split("cargo nextest archive").length, 2);
  assert.ok(ciYml.includes("--no-tests fail"));
  for (const job of [
    "rust",
    "rust_lint",
    "fuzz_lint",
    "rust_deps",
    "rust_checks",
    "package",
    "msrv",
    "ts",
    "policy",
    "docs",
  ]) {
    assert.equal(ci.getIn(["jobs", job, "runs-on"]), "macos-latest", job);
  }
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
  const benchmarksYml = readFileSync(
    join(REPO_ROOT, ".github", "workflows", "benchmarks.yml"),
    "utf8",
  );
  assert.ok(
    benchmarksYml.includes("--save-baseline base") &&
      benchmarksYml.includes("--baseline base --noise-threshold 0.05"),
    "benchmarks.yml must support manual baseline comparisons on the same Mac",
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
  assert.throws(
    () =>
      assertClaudePluginVersions(
        [
          { id: "ast-codemap@ast-codemap", scope: "user", version: "0.5.5", enabled: true },
          { id: "ast-codemap@ast-codemap", scope: "project", version: "0.5.4", enabled: true },
        ],
        [{ id: "ast-codemap@ast-codemap", version: "0.5.5" }],
      ),
    (err: unknown) => err instanceof Error && err.message.includes("installed version is 0.5.4"),
  );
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
  assert.equal(releaseScript.includes("oxcgen@latest"), false);
  assert.ok(releaseScript.includes("const oxcgenVersion = packageJson.devDependencies.oxcgen"));
  assert.ok(releaseScript.includes('["plugin", "list", "--marketplace", name, "--json"]'));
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

void test("regenerating the project hooks twice preserves unrelated settings and project denials", async () => {
  const dir = mkdtempSync(join(tmpdir(), "codemap-settings-"));
  try {
    cpSync(join(REPO_ROOT, ".claude/hooks"), join(dir, ".claude/hooks"), { recursive: true });
    for (const directory of ["node_modules", "scripts", "schemas"]) {
      symlinkSync(join(REPO_ROOT, directory), join(dir, directory), "dir");
    }
    const file = join(dir, ".claude/settings.json");
    copyFileSync(join(REPO_ROOT, ".claude/settings.json"), file);
    const previous = readFileSync(file, "utf8");
    for (const pass of [1, 2]) {
      execFileSync(process.execPath, [".claude/hooks/generate.mts", "--write-settings"], {
        cwd: dir,
      });
      assert.equal(readFileSync(file, "utf8"), previous, `pass ${pass}`);
    }
    const { sources } = await resolveSettings({ cwd: dir, settingSources: ["project"] });
    const project = sources.find((source) => source.source === "project")?.settings;
    assert.ok(project?.permissions?.deny?.includes("Read(/.env.local)"));
    assert.equal(project?.hooks?.["PostToolUse"]?.length, 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

void test("pre-commit hook gates staged Blume docs, changelog, generated types, and .scratch exclusions", () => {
  using fixture = mkdtempDisposableSync(join(tmpdir(), "codemap-pre-commit-"));
  const { repo, gitOptions, run } = prepareGitHookFixture(fixture.path, "pre-commit");

  mkdirSync(join(repo, ".scratch"), { recursive: true });
  writeFileSync(join(repo, ".scratch", "tmp.txt"), "x\n", "utf8");
  execFileSync("git", ["add", "-f", ".scratch/tmp.txt"], gitOptions);
  const scratchRes = run();
  assert.equal(scratchRes.status, 1, "pre-commit must reject staged .scratch/ files");
  assert.ok(scratchRes.stderr.includes(".scratch/"));
  assert.equal(readFileSync(join(repo, ".scratch", "tmp.txt"), "utf8"), "x\n");
  execFileSync("git", ["reset", "-q"], gitOptions);

  mkdirSync(join(repo, "src"), { recursive: true });
  writeFileSync(join(repo, "src", "lib.rs"), "pub fn a() {}\n", "utf8");
  execFileSync("git", ["add", "src/lib.rs"], gitOptions);
  const srcRes = run();
  assert.equal(srcRes.status, 0, srcRes.stderr);
  assert.ok(srcRes.log.includes("npm run --silent check:staged-docs"), srcRes.log);
  assert.ok(srcRes.log.includes("cargo test --lib --locked -- docs_"), srcRes.log);
  assert.ok(srcRes.log.includes("cargo test -p xtask --locked -- docs_"), srcRes.log);
  assert.ok(srcRes.log.includes("npm run --silent check:types-generated"), srcRes.log);
  assert.ok(srcRes.log.includes("npx --no-install blume doctor"), srcRes.log);
  assert.ok(srcRes.log.includes("npx --no-install blume validate"), srcRes.log);
  assert.equal(srcRes.log.includes("blume check --isolated"), false, srcRes.log);

  execFileSync("git", ["reset", "-q"], gitOptions);
  mkdirSync(join(repo, ".github", "workflows"), { recursive: true });
  writeFileSync(join(repo, ".github", "workflows", "ci.yml"), "name: CI\n", "utf8");
  execFileSync("git", ["add", ".github/workflows/ci.yml"], gitOptions);
  const wfRes = run();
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
  execFileSync("git", ["add", "components/X.astro"], gitOptions);
  const compRes = run();
  assert.equal(compRes.status, 0, compRes.stderr);
  assert.ok(compRes.log.includes("npx --no-install blume check --isolated"), compRes.log);
  writeFileSync(join(repo, "fail-lint"), "broken");
  const failed = run();
  assert.equal(failed.status, 1, failed.stderr);
  assert.deepEqual(
    failed.log
      .split("\n")
      .filter((line) =>
        ["npm run --silent lint", "lint-finished", "npm run --silent typecheck"].includes(line),
      ),
    ["npm run --silent lint", "lint-finished", "npm run --silent typecheck"],
  );
});
