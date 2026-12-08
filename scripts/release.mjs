#!/usr/bin/env node
/**
 * Unified release automation for ast-codemap:
 *
 *   npm run release:prepare -- <X.Y.Z>      Sync all versions/manifests/fallbacks/schemas/OG cards + verify
 *   npm run release:verify                  Run all local Rust, benchmark, packaging, and Blume audit gates
 *   npm run release:cut [--retag-unpublished]
 *                                           Push master + tag separately, auto-heal dropped/orphaned CI/release
 *                                           runs, and verify GitHub Release (7 assets), crates.io, and Pages.
 */

import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parse as parseToml } from "smol-toml";

const REPO_ROOT = resolve(import.meta.dirname, "..");
const REPO_SLUG = "jmclaughlin724/ast-codemap";
const STAMP_PATH = join(REPO_ROOT, ".blume", "release-verified.json");
const SEMVER_RE = /^\d+\.\d+\.\d+$/;

function log(msg) {
  const ts = new Date().toISOString().slice(11, 19);
  console.log(`[release ${ts}] ${msg}`);
}

function fail(msg) {
  console.error(`\n[release ERROR] ${msg}`);
  process.exit(1);
}

function run(cmd, args, opts = {}) {
  log(`$ ${cmd} ${args.join(" ")}`);
  const res = spawnSync(cmd, args, {
    cwd: REPO_ROOT,
    stdio: opts.capture ? ["ignore", "pipe", "pipe"] : "inherit",
    encoding: "utf8",
    env: opts.env ? { ...process.env, ...opts.env } : process.env,
  });
  if (res.error) {
    fail(`Failed to spawn ${cmd}: ${res.error.message}`);
  }
  if (res.status !== 0 && !opts.allowFailure) {
    if (opts.capture) {
      if (res.stdout) console.error(res.stdout);
      if (res.stderr) console.error(res.stderr);
    }
    fail(`Command exited with code ${res.status}: ${cmd} ${args.join(" ")}`);
  }
  return res;
}

function capture(cmd, args, opts = {}) {
  return execFileSync(cmd, args, {
    cwd: REPO_ROOT,
    encoding: "utf8",
    stdio: ["ignore", "pipe", opts.quietStderr ? "ignore" : "pipe"],
  }).trim();
}

function sleep(ms) {
  return new Promise((resolvePromise) => setTimeout(resolvePromise, ms));
}

function readCrateVersion() {
  const raw = readFileSync(join(REPO_ROOT, "Cargo.toml"), "utf8");
  const pkg = parseToml(raw).package;
  if (!pkg || typeof pkg.version !== "string") {
    fail("Cargo.toml missing [package].version");
  }
  return pkg.version;
}

function gitHeadSha() {
  return capture("git", ["rev-parse", "HEAD"]);
}

function gitBranch() {
  return capture("git", ["rev-parse", "--abbrev-ref", "HEAD"]);
}

function gitStatusPorcelain() {
  return capture("git", ["status", "--porcelain"]);
}

function validateChangelog(version) {
  const rel = `docs/changelog/v${version.replaceAll(".", "-")}.mdx`;
  const full = join(REPO_ROOT, rel);
  if (!existsSync(full)) {
    fail(
      `Missing changelog file ${rel}.\nCreate it first with frontmatter:\n` +
        `---\ntitle: ${version}\ndescription: <70..155 char summary>\ntype: changelog\n` +
        `date: "${new Date().toISOString()}"\nchangelog:\n  version: ${version}\n  category: Features\n---`
    );
  }
  const raw = readFileSync(full, "utf8");
  if (!raw.includes(`version: ${version}`)) {
    fail(`${rel} frontmatter must include \`version: ${version}\``);
  }
  const descLine = raw.split(/\r?\n/).find((l) => l.startsWith("description:"));
  if (!descLine) {
    fail(`${rel} frontmatter is missing \`description:\``);
  }
  const desc = descLine
    .slice("description:".length)
    .trim()
    .replace(/^["']|["']$/g, "");
  if (desc.length < 70 || desc.length > 155) {
    fail(`${rel} description must be 70..155 chars for blume audit (got ${desc.length}): ${desc}`);
  }
  log(`✓ Validated ${rel} (description: ${desc.length} chars)`);
}

function verifyOgManifest(version) {
  const manifestPath = join(REPO_ROOT, "public", "og", "manifest.json");
  if (!existsSync(manifestPath)) {
    fail("Missing public/og/manifest.json — run `npm run og`.");
  }
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  if (manifest.version !== version) {
    fail(`public/og/manifest.json version is ${manifest.version}, expected ${version} — run \`npm run og\`.`);
  }
  const benchRaw = readFileSync(
    join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json"),
    "utf8"
  );
  const benchSha = createHash("sha256").update(benchRaw, "utf8").digest("hex");
  if (manifest.benchmarks_sha256 !== benchSha) {
    fail(
      `public/og/manifest.json benchmarks_sha256 (${manifest.benchmarks_sha256}) does not match docs/_generated/headless-agent-benchmarks.json (${benchSha}) — run \`npm run og\`.`
    );
  }
  log(`✓ Verified public/og/manifest.json (v${version}, benchmarks sha256 match)`);
}

function replaceVersionInFile(relPath, replacer) {
  const full = join(REPO_ROOT, relPath);
  const before = readFileSync(full, "utf8");
  const after = replacer(before);
  if (after === before) {
    log(`  (unchanged) ${relPath}`);
    return;
  }
  writeFileSync(full, after, "utf8");
  log(`✓ Updated ${relPath}`);
}

function cmdPrepare(version) {
  if (!version || !SEMVER_RE.test(version)) {
    fail("Usage: npm run release:prepare -- <X.Y.Z> (strict semver, e.g. 0.4.0)");
  }
  validateChangelog(version);

  replaceVersionInFile("Cargo.toml", (raw) =>
    raw.replace(/^version = "[^"]+"$/m, `version = "${version}"`)
  );

  for (const rel of [
    "plugin.json",
    "server.json",
    ".claude-plugin/plugin.json",
    ".codex-plugin/plugin.json",
    ".antigravity-plugin/plugin.json",
  ]) {
    replaceVersionInFile(rel, (raw) => {
      const obj = JSON.parse(raw);
      obj.version = version;
      return JSON.stringify(obj, null, 2) + "\n";
    });
  }

  replaceVersionInFile(".claude-plugin/marketplace.json", (raw) => {
    const obj = JSON.parse(raw);
    obj.plugins[0].version = version;
    return JSON.stringify(obj, null, 2) + "\n";
  });

  for (const rel of ["components/Logo.astro", "components/Footer.astro"]) {
    replaceVersionInFile(rel, (raw) =>
      raw.replace(/return "\d+\.\d+\.\d+";/, `return "${version}";`)
    );
  }

  run("cargo", ["test", "--test", "cli", "docs_reference_is_current"], {
    env: { CODEMAP_UPDATE_DOCS: "1" },
  });
  run("npm", ["run", "og"]);

  cmdVerify({ allowDirty: true });
  log(`✓ Release v${version} prepared and verified locally. Review \`git status\` and commit before running \`npm run release:cut\`.`);
}

function cmdVerify({ allowDirty = false } = {}) {
  const version = readCrateVersion();
  const dirty = gitStatusPorcelain().length > 0;
  log(`Verifying ast-codemap v${version} (dirty=${dirty}, allowDirty=${allowDirty})`);

  validateChangelog(version);
  verifyOgManifest(version);

  run("cargo", ["fmt", "--all", "--", "--check"]);
  run("cargo", ["clippy", "--all-targets", "--", "-D", "warnings"]);
  run("cargo", ["test"]);
  run("cargo", ["build", "--release", "--locked"]);

  const verOut = capture("./scripts/codemap", ["--version"]);
  if (verOut !== `codemap ${version}`) {
    fail(`./scripts/codemap --version returned "${verOut}", expected "codemap ${version}"`);
  }
  log(`✓ ./scripts/codemap --version -> ${verOut}`);

  const diagRaw = capture("./scripts/codemap", ["diagnostics", "--json"]);
  const diag = JSON.parse(diagRaw);
  for (const key of [
    "import_cycles",
    "boundary_violations",
    "unresolved_imports",
    "unparsed_files",
    "codeowners_errors",
  ]) {
    if (!Array.isArray(diag[key]) || diag[key].length !== 0) {
      fail(`Self-diagnostics failed (${key} non-empty): ${diagRaw}`);
    }
  }
  log("✓ ./scripts/codemap diagnostics --json -> 0 findings");

  run("cargo", ["run", "--release", "--example", "agent_vs_codemap"]);

  const publishArgs = ["publish", "--dry-run", "--locked"];
  if (allowDirty) publishArgs.push("--allow-dirty");
  run("cargo", publishArgs);

  run("npm", ["run", "doctor"]);
  run("npm", ["run", "check"]);
  run("npm", ["run", "validate"]);
  run("npm", ["run", "build"]);
  run("npm", ["run", "audit"]);

  mkdirSync(join(REPO_ROOT, ".blume"), { recursive: true });
  const stamp = {
    version,
    head_sha: gitHeadSha(),
    dirty,
    verified_at: new Date().toISOString(),
  };
  writeFileSync(STAMP_PATH, JSON.stringify(stamp, null, 2) + "\n", "utf8");
  log(`✓ All verification gates passed for v${version} (${stamp.head_sha.slice(0, 7)})`);
}

async function fetchHttpStatus(url, headers = {}) {
  const res = await fetch(url, { headers });
  return { status: res.status, json: res.ok ? await res.json().catch(() => null) : null };
}

function ghJson(args) {
  return JSON.parse(capture("gh", args));
}

function listRunsForSha(sha) {
  return ghJson([
    "api",
    `repos/${REPO_SLUG}/actions/runs?head_sha=${sha}&per_page=30`,
  ]).workflow_runs ?? [];
}

function getRunJobs(runId) {
  return ghJson([
    "api",
    `repos/${REPO_SLUG}/actions/runs/${runId}/jobs?per_page=50`,
  ]).jobs ?? [];
}

function getRun(runId) {
  return ghJson(["api", `repos/${REPO_SLUG}/actions/runs/${runId}`]);
}

async function waitForWorkflowRun({
  workflowFile,
  workflowName,
  sha,
  dispatchArgs,
  minCreatedAtMs,
  timeoutMs = 25 * 60_000,
}) {
  const start = Date.now();
  let dispatched = false;
  let activeRunId = null;
  let queuedSinceMs = null;

  while (Date.now() - start < timeoutMs) {
    const runs = listRunsForSha(sha).filter(
      (r) =>
        r.name === workflowName &&
        Date.parse(r.created_at) >= minCreatedAtMs - 10_000 &&
        r.conclusion !== "cancelled"
    );

    // Prefer a completed success or non-startup-failure run with real jobs.
    let candidate =
      runs.find((r) => r.status === "completed" && r.conclusion === "success") ||
      runs.find((r) => r.status === "in_progress") ||
      runs.find((r) => r.status === "queued") ||
      runs[0];

    if (candidate && candidate.conclusion === "startup_failure") {
      log(`⚠ ${workflowName} run ${candidate.id} hit startup_failure; dispatching cleanly…`);
      candidate = null;
    }

    if (!candidate) {
      if (!dispatched && Date.now() - start > 30_000) {
        log(`Dispatching ${workflowFile} (${dispatchArgs.join(" ")})…`);
        run("gh", ["workflow", "run", workflowFile, ...dispatchArgs]);
        dispatched = true;
        queuedSinceMs = Date.now();
      }
      await sleep(10_000);
      continue;
    }

    activeRunId = candidate.id;
    const runObj = getRun(activeRunId);
    const jobs = getRunJobs(activeRunId);

    if (runObj.status === "completed") {
      if (runObj.conclusion === "success") {
        log(`✓ ${workflowName} run ${activeRunId} completed with success (${runObj.html_url})`);
        return runObj;
      }
      const failedJobs = jobs
        .filter((j) => j.conclusion && j.conclusion !== "success" && j.conclusion !== "skipped")
        .map((j) => `${j.name}=${j.conclusion}`)
        .join(", ");
      fail(`${workflowName} run ${activeRunId} finished with conclusion=${runObj.conclusion} (${failedJobs || "see URL"}): ${runObj.html_url}`);
    }

    if (runObj.status === "queued" && jobs.length === 0) {
      if (!queuedSinceMs) queuedSinceMs = Date.now();
      const stuckSec = Math.round((Date.now() - queuedSinceMs) / 1000);
      log(`… ${workflowName} run ${activeRunId} queued (0 jobs initialized, ${stuckSec}s)`);
      if (stuckSec >= 120 && !dispatched) {
        log(`⚠ ${workflowName} run ${activeRunId} appears orphaned (0 jobs after ${stuckSec}s); cancelling and re-dispatching…`);
        run("gh", ["run", "cancel", String(activeRunId)], { allowFailure: true, capture: true });
        run("gh", ["workflow", "run", workflowFile, ...dispatchArgs]);
        dispatched = true;
        queuedSinceMs = Date.now();
      }
    } else {
      queuedSinceMs = null;
      const summary = jobs.map((j) => `${j.name}:${j.conclusion || j.status}`).join(" | ");
      log(`… ${workflowName} run ${activeRunId} [${runObj.status}] ${summary}`);
    }

    await sleep(15_000);
  }

  fail(`Timed out waiting for ${workflowName} (last run: ${activeRunId ?? "none"})`);
}

async function cmdCut({ retagUnpublished = false } = {}) {
  const version = readCrateVersion();
  const tag = `v${version}`;

  if (gitBranch() !== "master") {
    fail(`Releases must be cut from master (currently on ${gitBranch()}).`);
  }
  const porcelain = gitStatusPorcelain();
  if (porcelain.length > 0) {
    fail(`Working tree is not clean. Commit or stash all changes before cutting ${tag}:\n${porcelain}`);
  }

  const head = gitHeadSha();
  let alreadyVerified = false;
  if (existsSync(STAMP_PATH)) {
    try {
      const stamp = JSON.parse(readFileSync(STAMP_PATH, "utf8"));
      if (stamp.head_sha === head && stamp.version === version && stamp.dirty === false) {
        alreadyVerified = true;
        log(`✓ Reusing fresh verification stamp for ${tag} @ ${head.slice(0, 7)} (${stamp.verified_at})`);
      }
    } catch {
      // ignore corrupted stamp
    }
  }
  if (!alreadyVerified) {
    cmdVerify({ allowDirty: false });
  }

  const crateCheck = await fetchHttpStatus(`https://crates.io/api/v1/crates/ast-codemap/${version}`, {
    "User-Agent": "ast-codemap-release-script",
  });
  const ghReleaseExists =
    run("gh", ["api", `repos/${REPO_SLUG}/releases/tags/${tag}`], {
      capture: true,
      allowFailure: true,
    }).status === 0;

  if (crateCheck.status === 200 && ghReleaseExists) {
    log(`✓ ${tag} is already live on both GitHub Releases and crates.io.`);
    return;
  }

  if (retagUnpublished) {
    if (crateCheck.status === 200 || ghReleaseExists) {
      fail(
        `Refusing --retag-unpublished because ${tag} is already partially published (crates.io=${crateCheck.status}, ghRelease=${ghReleaseExists}).`
      );
    }
    log(`Cleaning up unpublished tag ${tag} and any stuck runs before re-tagging ${head.slice(0, 7)}…`);
    const existingRuns = ghJson([
      "api",
      `repos/${REPO_SLUG}/actions/workflows/release.yml/runs?per_page=10`,
    ]).workflow_runs ?? [];
    for (const r of existingRuns) {
      if (r.head_branch === tag && r.status !== "completed") {
        log(`  Cancelling stale Release binaries run ${r.id} (${r.status})…`);
        run("gh", ["run", "cancel", String(r.id)], { allowFailure: true, capture: true });
      }
    }
    const remoteHasTag = capture("git", ["ls-remote", "--tags", "origin", `refs/tags/${tag}`]).length > 0;
    if (remoteHasTag) {
      run("git", ["push", "origin", `:refs/tags/${tag}`]);
    }
    const localHasTag =
      run("git", ["rev-parse", "-q", "--verify", `refs/tags/${tag}`], {
        capture: true,
        allowFailure: true,
      }).status === 0;
    if (localHasTag) {
      run("git", ["tag", "-d", tag]);
    }
  }

  const cutStartMs = Date.now();

  // 1. Push master alone (never combine branch + tag in one push pack).
  run("git", ["push", "origin", "master"]);

  // 2. Create annotated tag pointing to HEAD if missing, then push tag alone.
  const localTagExists =
    run("git", ["rev-parse", "-q", "--verify", `refs/tags/${tag}`], {
      capture: true,
      allowFailure: true,
    }).status === 0;
  if (!localTagExists) {
    run("git", ["tag", "-a", tag, "-m", `Release ast-codemap ${tag}`]);
  }
  const tagTarget = capture("git", ["rev-list", "-n", "1", tag]);
  if (tagTarget !== head) {
    fail(`Local tag ${tag} points to ${tagTarget}, not HEAD ${head}. Pass --retag-unpublished if unpublished.`);
  }
  run("git", ["push", "origin", tag]);

  // 3. Wait for Release binaries (auto-healing via --ref master -f tag=<tag> if push webhook drops or orphans).
  const releaseRun = await waitForWorkflowRun({
    workflowFile: "release.yml",
    workflowName: "Release binaries",
    sha: head,
    dispatchArgs: ["--ref", "master", "-f", `tag=${tag}`, "-f", "publish_crate=true"],
    minCreatedAtMs: cutStartMs,
    timeoutMs: 30 * 60_000,
  });

  // 4. Verify GitHub Release has all 7 assets (6 archives + SHA256SUMS).
  const ghRel = ghJson(["api", `repos/${REPO_SLUG}/releases/tags/${tag}`]);
  const assetNames = (ghRel.assets ?? []).map((a) => a.name).sort();
  if (assetNames.length !== 7 || !assetNames.includes("SHA256SUMS")) {
    fail(`Expected 7 assets (6 archives + SHA256SUMS) on GitHub Release ${tag}, found ${assetNames.length}: ${assetNames.join(", ")}`);
  }
  log(`✓ GitHub Release ${tag} verified (${assetNames.length} assets): ${ghRel.html_url}`);

  // 5. Verify crates.io HTTP 200.
  let crateLive = false;
  for (let attempt = 1; attempt <= 6; attempt++) {
    const check = await fetchHttpStatus(`https://crates.io/api/v1/crates/ast-codemap/${version}`, {
      "User-Agent": "ast-codemap-release-script",
    });
    if (check.status === 200) {
      crateLive = true;
      break;
    }
    log(`… Waiting for crates.io index for ast-codemap ${version} (HTTP ${check.status}, attempt ${attempt}/6)`);
    await sleep(5_000);
  }
  if (!crateLive) {
    fail(`ast-codemap ${version} did not appear on crates.io after Release binaries run ${releaseRun.id}`);
  }
  log(`✓ crates.io verified: https://crates.io/crates/ast-codemap/${version}`);

  // 6. Verify CI and Deploy docs to Pages complete cleanly for HEAD.
  await waitForWorkflowRun({
    workflowFile: "docs.yml",
    workflowName: "Deploy docs to Pages",
    sha: head,
    dispatchArgs: ["--ref", "master"],
    minCreatedAtMs: Date.parse(ghRel.published_at || releaseRun.created_at),
    timeoutMs: 10 * 60_000,
  });

  await waitForWorkflowRun({
    workflowFile: "ci.yml",
    workflowName: "CI",
    sha: head,
    dispatchArgs: ["--ref", "master"],
    minCreatedAtMs: cutStartMs,
    timeoutMs: 15 * 60_000,
  });

  log(`✓ RELEASE ${tag} COMPLETE — GitHub Release (7 assets), crates.io, CI, and GitHub Pages are all verified green.`);
}

async function main() {
  const [sub, ...rest] = process.argv.slice(2);
  if (sub === "prepare") {
    cmdPrepare(rest[0]);
  } else if (sub === "verify") {
    cmdVerify({ allowDirty: rest.includes("--allow-dirty") });
  } else if (sub === "cut") {
    await cmdCut({ retagUnpublished: rest.includes("--retag-unpublished") });
  } else {
    fail("Usage: node scripts/release.mjs <prepare <X.Y.Z> | verify [--allow-dirty] | cut [--retag-unpublished]>");
  }
}

main().catch((err) => {
  fail(err?.stack || String(err));
});
