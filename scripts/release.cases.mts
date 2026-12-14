import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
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
  marketplacePinCommitMessage,
  mcpRegistryVersionUrl,
  stampServerRegistryJson,
  syncMarketingDocsVersion,
  verifyBenchmarks,
  verifyFreshBenchmarks,
  verifyMarketingDocs,
  verifyServerRegistryCargoOwnership,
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
      repo: "facebook/react",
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
      codex: sampleAgent("codex"),
      antigravity: sampleAgent("antigravity"),
      hermes: sampleAgent("hermes"),
    },
  };
}

const SAMPLE_WIDGETS: VisualWidgets = {
  corpus: {
    repo: "facebook/react",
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

void test("cutWorkflowPlan waits on tag SHA for release.yml and docs.yml and post-pin SHA for ci.yml", () => {
  const plan = cutWorkflowPlan({
    prePinHead: "aaaa1111",
    pinnedHead: "bbbb2222",
    cutStartMs: 1000,
    pinPushMs: 3000,
    publishedAtMs: 2500,
  });
  assert.equal(plan.release.sha, "aaaa1111");
  assert.equal(plan.release.minCreatedAtMs, 1000);
  assert.equal(plan.docs.sha, "aaaa1111");
  assert.equal(plan.docs.minCreatedAtMs, 2500);
  assert.equal(plan.ci.sha, "bbbb2222");
  assert.equal(plan.ci.minCreatedAtMs, 3000);

  assert.throws(
    () => {
      cutWorkflowPlan({
        prePinHead: "aaaa1111",
        pinnedHead: "aaaa1111",
        cutStartMs: 1000,
        pinPushMs: 2000,
        publishedAtMs: 1500,
      });
    },
    (err: unknown) => err instanceof Error && err.message.includes("did not advance HEAD"),
  );
});

void test("marketplacePinCommitMessage omits personal email and author trailer", () => {
  const message = marketplacePinCommitMessage("v0.4.0");
  assert.equal(message, "chore(release): pin the marketplaces to v0.4.0");
  assert.equal(message.includes("@"), false);
  assert.equal(message.includes("Authored by:"), false);
});

void test("verifyBenchmarks validates committed snapshot invariants and verifyFreshBenchmarks enforces fresh-capture completeness", () => {
  const valid = sampleBenchReport();
  assert.doesNotThrow(() => {
    verifyBenchmarks("0.4.0", valid, SAMPLE_WIDGETS);
    verifyBenchmarks("0.5.0", valid, SAMPLE_WIDGETS);
    verifyFreshBenchmarks("0.4.0", valid, SAMPLE_WIDGETS);
  });

  const historicalQuota = sampleBenchReport();
  if (historicalQuota.agents.codex !== undefined) {
    historicalQuota.agents.codex.completed_task_count = 2;
    historicalQuota.agents.codex.note = "Quota cap reached on symbol_lookup.";
    if (historicalQuota.agents.codex.tasks.symbol_lookup !== undefined) {
      historicalQuota.agents.codex.tasks.symbol_lookup.quota_limited = true;
      historicalQuota.agents.codex.tasks.symbol_lookup.codemap = null;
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
  const codexBlast = partialBreakdown.agents.codex?.tasks.blast_radius?.codemap;
  if (codexBlast !== undefined && codexBlast !== null) {
    delete codexBlast.fresh_input_tokens;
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
  for (const directScript of ["types", "check:policy", "check:hooks", "check:mcp-inspector"]) {
    assert.ok(
      cmdVerifyBody.includes(`"${directScript}"`),
      `cmdVerify must invoke npm script "${directScript}"`,
    );
  }
  assert.ok(
    cmdVerifyBody.includes('"shellcheck"'),
    "cmdVerify must run shellcheck on launcher/install scripts",
  );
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

void test("release.yml guards checkout-free gh release, crates.io 302 redirect, and fast cross-platform builds", () => {
  const releaseYml = readFileSync(join(REPO_ROOT, ".github", "workflows", "release.yml"), "utf8");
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
    "crates-io publish should use --no-verify after preflight, test, and 6-target builds",
  );
  assert.ok(
    releaseYml.includes("defaults:\n      run:\n        shell: bash"),
    "Cross-OS build job must default run steps to bash",
  );
  assert.equal(
    releaseYml.includes("cargo test --locked --target"),
    false,
    "Build matrix jobs must smoke-test unpacked archives directly without recompiling tests/cli.rs in test profile",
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
        root: "/home/user/.codex/.tmp/marketplaces/ast-codemap",
        marketplaceSource: {
          sourceType: "git",
          source: "https://github.com/jmclaughlin724/ast-codemap.git",
        },
      },
      {
        name: "oxcgen",
        root: "/home/user/projects/oxcgen",
        marketplaceSource: {
          sourceType: "local",
          source: "/home/user/projects/oxcgen",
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
