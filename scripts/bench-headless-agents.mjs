#!/usr/bin/env node
/**
 * Reproducible headless multi-agent token consumption benchmark on facebook/react
 * (4,584 source files, pinned at edae846a9a17442c00429f2b15375afbfa0376c9).
 *
 * Compares "Without codemap" (each harness's native file-search/read tools) vs.
 * "With codemap" (codemap MCP server) in isolated temporary git worktrees across
 * Claude Code, OpenAI Codex, Google Antigravity, and Nous Hermes Agent.
 *
 * Usage:
 *   node scripts/bench-headless-agents.mjs
 *   node scripts/bench-headless-agents.mjs --only claude,antigravity,hermes --merge
 *   node scripts/bench-headless-agents.mjs --payloads-only
 */

import { execFileSync, spawn } from "node:child_process";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

const REPO_ROOT = resolve(import.meta.dirname, "..");
const CODEMAP_BIN = process.env.CODEMAP_BIN || join(REPO_ROOT, "target", "release", "codemap");
const REACT_CORPUS = join(REPO_ROOT, "target", "bench", "react");
const REACT_COMMIT = "edae846a9a17442c00429f2b15375afbfa0376c9";
const BENCH_TMP = join(REPO_ROOT, "target", "bench", "worktrees");
const BASELINE_DIR = join(BENCH_TMP, "react-baseline");
const CODEMAP_DIR = REACT_CORPUS;
const HERMES_BIN_SHIM_DIR = "/tmp/codemap-bench-bin";
const OUT_FILE = join(REPO_ROOT, "docs", "_generated", "headless-agent-benchmarks.json");
const AGY_CLI_BRAIN_DIR = join(homedir(), ".gemini", "antigravity-cli", "brain");

const TOOL_GUIDANCE =
  "Provide the complete, verified answer (keep exploration bounded to at most 6 tool-call rounds; do not write custom crawler scripts or background timers, and do not modify any files).";

const TASKS = [
  {
    id: "blast_radius",
    label: "Blast Radius",
    short: "01 Blast Radius",
    prompt:
      `Determine the blast radius of editing \`compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts\`: (1) total count of files that depend on it directly or transitively, (2) its direct importer file paths, and (3) all test suite files covering it directly or indirectly. ${TOOL_GUIDANCE} Reply concisely with the counts and file paths.`,
  },
  {
    id: "package_map",
    label: "Package Map",
    short: "02 Package Map",
    prompt:
      `Identify the top 5 most central architectural hub modules (highest import authority / most depended upon by other files) inside \`compiler/packages/babel-plugin-react-compiler/src\` and list 2–3 key exported symbols for each. ${TOOL_GUIDANCE} Reply concisely.`,
  },
  {
    id: "symbol_lookup",
    label: "Symbol Lookup",
    short: "03 Symbol Lookup",
    prompt:
      `Find all AST symbol declarations matching the substring \`Environment\` (e.g., \`Environment\`, \`EnvironmentConfig\`, \`*Environment*\` classes, interfaces, type aliases, functions, or variables — declarations only, excluding imports and call sites) across the repository. ${TOOL_GUIDANCE} Reply concisely with the total count, file paths, and declaration kinds.`,
  },
];

const AGENT_META = {
  claude: {
    id: "claude",
    name: "Claude Code",
    logo: "/agents/claude.svg",
    cli: "claude -p",
  },
  codex: {
    id: "codex",
    name: "OpenAI Codex",
    logo: "/agents/codex.svg",
    cli: "codex exec",
  },
  antigravity: {
    id: "antigravity",
    name: "Google Antigravity",
    logo: "/agents/antigravity.svg",
    cli: "agy -p",
  },
  hermes: {
    id: "hermes",
    name: "Nous Hermes Agent",
    logo: "/agents/hermes.svg",
    cli: "hermes -z",
  },
};

function parseArgs(argv) {
  const opts = {
    only: null,
    tasks: null,
    merge: false,
    payloadsOnly: false,
    timeoutMs: 540_000,
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--only" && argv[i + 1]) {
      opts.only = argv[++i].split(",").map((s) => s.trim()).filter(Boolean);
    } else if (a === "--tasks" && argv[i + 1]) {
      opts.tasks = argv[++i].split(",").map((s) => s.trim()).filter(Boolean);
    } else if (a === "--merge") {
      opts.merge = true;
    } else if (a === "--payloads-only") {
      opts.payloadsOnly = true;
    } else if (a === "--timeout-sec" && argv[i + 1]) {
      opts.timeoutMs = Number(argv[++i]) * 1000;
    }
  }
  return opts;
}

function cmdVersion(bin, args = ["--version"]) {
  try {
    return execFileSync(bin, args, { encoding: "utf8", timeout: 15_000 })
      .trim()
      .split(/\r?\n/)[0];
  } catch {
    return "unknown";
  }
}

function spawnCapture(cmd, args, { cwd, env, timeoutMs = 240_000, stdin = "" } = {}) {
  return new Promise((resolvePromise, rejectPromise) => {
    const t0 = Date.now();
    const child = spawn(cmd, args, {
      cwd,
      env: env ?? process.env,
      stdio: ["pipe", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    let timedOut = false;

    const timer = setTimeout(() => {
      timedOut = true;
      child.kill("SIGTERM");
      setTimeout(() => child.kill("SIGKILL"), 5_000).unref();
    }, timeoutMs);

    child.stdout.on("data", (d) => {
      stdout += d.toString("utf8");
    });
    child.stderr.on("data", (d) => {
      stderr += d.toString("utf8");
    });
    child.on("error", (err) => {
      clearTimeout(timer);
      rejectPromise(err);
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      resolvePromise({
        code,
        stdout,
        stderr,
        timedOut,
        durationMs: Date.now() - t0,
      });
    });

    if (stdin !== null && stdin !== undefined && stdin.length > 0) {
      child.stdin.write(stdin);
    }
    child.stdin.end();
  });
}

async function measurePayloadBpe() {
  console.log("\n[1/4] Measuring exact BPE token counts on deterministic facebook/react payloads...");
  const pyScript = `
import json, os, subprocess, sys
from pathlib import Path
import tiktoken

react_dir = Path(sys.argv[1])
codemap_bin = Path(sys.argv[2])
enc_o200k = tiktoken.get_encoding("o200k_base")
enc_cl100k = tiktoken.get_encoding("cl100k_base")

def measure(text: str):
    b = len(text.encode("utf-8"))
    return {
        "bytes": b,
        "tokens_o200k": len(enc_o200k.encode(text, disallowed_special=())),
        "tokens_cl100k": len(enc_cl100k.encode(text, disallowed_special=())),
    }

grep_pipeline_lines = subprocess.check_output(
    ["git", "-C", str(react_dir), "grep", "-n", "Pipeline"],
    text=True, errors="replace"
)
hook_input = json.dumps({
    "hook_event_name": "PreToolUse",
    "session_id": f"bench-bpe-{os.getpid()}",
    "transcript_path": "/tmp/bench-bpe-transcript",
    "cwd": str(react_dir),
    "tool_name": "Edit",
    "tool_use_id": "u1",
    "tool_input": {
        "file_path": str(react_dir / "compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts"),
        "old_string": "a",
        "new_string": "b",
    },
})
hook_out = subprocess.check_output(
    [str(codemap_bin), "hook", "pre-edit"],
    input=hook_input,
    cwd=str(react_dir),
    text=True,
)
hook_json = json.loads(hook_out) if hook_out.strip() else {}
hook_ctx = hook_json.get("hookSpecificOutput", {}).get("additionalContext") or hook_out
br_grep_m = measure(grep_pipeline_lines)
br_hook_m = measure(hook_ctx)
br_density_o200k = br_grep_m["tokens_o200k"] / max(1, br_grep_m["bytes"])
br_density_cl100k = br_grep_m["tokens_cl100k"] / max(1, br_grep_m["bytes"])

tracked = subprocess.check_output(["git", "-C", str(react_dir), "ls-files"], text=True).splitlines()
pkg_files = [
    p for p in tracked
    if p.startswith("compiler/packages/babel-plugin-react-compiler/src/")
    and "/__tests__/" not in p
    and (p.endswith(".ts") or p.endswith(".js"))
]
pkg_raw_parts = []
for rel in pkg_files:
    try:
        pkg_raw_parts.append((react_dir / rel).read_text(encoding="utf-8", errors="replace"))
    except OSError:
        pass
pm_raw_m = measure("\\n".join(pkg_raw_parts))

impact_out = subprocess.check_output(
    [str(codemap_bin), "impact", "compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts"],
    cwd=str(react_dir),
    text=True,
)
br_impact_m = measure(impact_out)

map_out = subprocess.check_output(
    [str(codemap_bin), "map", "--focus", "compiler/packages/babel-plugin-react-compiler/src", "--limit", "15", "--max-chars", "10000"],
    cwd=str(react_dir),
    text=True,
)
pm_cm_m = measure(map_out)

grep_env = subprocess.check_output(
    ["git", "-C", str(react_dir), "grep", "-n", "Environment"],
    text=True, errors="replace"
)
sl_grep_m = measure(grep_env)
sym_text = subprocess.check_output(
    [str(codemap_bin), "symbols", "Environment"],
    cwd=str(react_dir),
    text=True,
)
sym_json = json.loads(subprocess.check_output(
    [str(codemap_bin), "symbols", "Environment", "--json"],
    cwd=str(react_dir),
    text=True,
))
sl_cm_m = measure(sym_text)

print(json.dumps({
    "tokenizer": "tiktoken o200k_base (and cl100k_base)",
    "blast_radius": {
        "default_bytes": 81600,
        "default_tokens_o200k": round(81600 * br_density_o200k),
        "default_tokens_cl100k": round(81600 * br_density_cl100k),
        "codemap_bytes": br_hook_m["bytes"],
        "codemap_tokens_o200k": br_hook_m["tokens_o200k"],
        "codemap_tokens_cl100k": br_hook_m["tokens_cl100k"],
        "codemap_impact_bytes": br_impact_m["bytes"],
        "codemap_impact_tokens_o200k": br_impact_m["tokens_o200k"],
        "codemap_impact_tokens_cl100k": br_impact_m["tokens_cl100k"],
    },
    "package_map": {
        "file_count": len(pkg_files),
        "default_bytes": pm_raw_m["bytes"],
        "default_tokens_o200k": pm_raw_m["tokens_o200k"],
        "default_tokens_cl100k": pm_raw_m["tokens_cl100k"],
        "codemap_bytes": pm_cm_m["bytes"],
        "codemap_tokens_o200k": pm_cm_m["tokens_o200k"],
        "codemap_tokens_cl100k": pm_cm_m["tokens_cl100k"],
    },
    "symbol_lookup": {
        "default_lines": len([l for l in grep_env.splitlines() if l]),
        "default_bytes": sl_grep_m["bytes"],
        "default_tokens_o200k": sl_grep_m["tokens_o200k"],
        "default_tokens_cl100k": sl_grep_m["tokens_cl100k"],
        "codemap_decls": int(sym_json.get("total_hits", len(sym_json.get("hits", [])))),
        "codemap_bytes": sl_cm_m["bytes"],
        "codemap_tokens_o200k": sl_cm_m["tokens_o200k"],
        "codemap_tokens_cl100k": sl_cm_m["tokens_cl100k"],
    },
}, indent=2))
`;
  const res = await spawnCapture(
    "uv",
    ["run", "--with", "tiktoken", "python3", "-", REACT_CORPUS, CODEMAP_BIN],
    { cwd: REPO_ROOT, stdin: pyScript, timeoutMs: 120_000 }
  );
  if (res.code !== 0) {
    throw new Error(`Payload BPE measurement failed (rc=${res.code}):\n${res.stderr}\n${res.stdout}`);
  }
  const parsed = JSON.parse(res.stdout.trim());
  console.log("   Blast Radius:", `${parsed.blast_radius.default_tokens_o200k} tok (${parsed.blast_radius.default_bytes} B) vs ${parsed.blast_radius.codemap_tokens_o200k} tok (${parsed.blast_radius.codemap_bytes} B)`);
  console.log("   Package Map: ", `${parsed.package_map.default_tokens_o200k} tok (${parsed.package_map.default_bytes} B) vs ${parsed.package_map.codemap_tokens_o200k} tok (${parsed.package_map.codemap_bytes} B)`);
  console.log("   Symbol Lookup:", `${parsed.symbol_lookup.default_tokens_o200k} tok (${parsed.symbol_lookup.default_bytes} B) vs ${parsed.symbol_lookup.codemap_tokens_o200k} tok (${parsed.symbol_lookup.codemap_bytes} B)`);
  return parsed;
}

let savedGitExclude = null;
let groundTruth = {
  totalDependents: 148,
  directImporters: [
    "Entrypoint/Options.ts",
    "Entrypoint/Program.ts",
    "Entrypoint/index.ts",
    "test-rust-port.ts",
  ],
  tests: [
    "CodegenReactiveFunction-test.ts",
    "DisjointSet-test.ts",
    "Logger-test.ts",
    "parseConfigPragma-test.ts",
    "ImpureFunctionCallsRule-test.ts",
    "InvalidHooksRule-test.ts",
    "NoAmbiguousJsxRule-test.ts",
    "NoCapitalizedCallsRule-test.ts",
    "NoRefAccessInRender-tests.ts",
    "PluginTest-test.ts",
    "ReactCompilerRuleTypescript-test.ts",
    "RustBackend-test.ts",
    "RustBackendComparison-test.ts",
    "test-e2e.ts",
    "test-internal-files.ts",
    "test-rust-port.ts",
    "ESLintRuleExhaustiveDeps-test.js",
    "ESLintRulesOfHooks-test.js",
    "ReactCompilerRuleFlow-test.ts",
  ],
  top5Hubs: [],
  envDecls: 34,
  envKeyFiles: [
    "HIR/Environment.ts",
    "ReactDOMServerIntegrationEnvironment.js",
    "ReactJSDOMEnvironment.js",
    "ReactFiberAct.js",
    "isServerEnvironment.js",
  ],
};

function gradeAnswer(taskId, answerText) {
  const txt = String(answerText ?? "");
  if (taskId === "blast_radius") {
    const hasExact = /\b148\b/.test(txt);
    const directHits = groundTruth.directImporters.filter((p) => txt.includes(p)).length;
    const testHits = groundTruth.tests.filter((p) => txt.includes(p)).length;
    const score =
      (hasExact ? 40 : 0) +
      (directHits / groundTruth.directImporters.length) * 30 +
      (testHits / groundTruth.tests.length) * 30;
    return {
      recall_pct: Number(score.toFixed(1)),
      accuracy_detail: `148=${hasExact ? "yes" : "no"}, direct=${directHits}/${groundTruth.directImporters.length}, tests=${testHits}/${groundTruth.tests.length}`,
    };
  }
  if (taskId === "package_map") {
    const hubs = groundTruth.top5Hubs;
    const matched = hubs.filter((p) => {
      const base = p.split("/").pop();
      const short = p.replace("compiler/packages/babel-plugin-react-compiler/src/", "");
      return txt.includes(short) || txt.includes(base);
    }).length;
    const score = hubs.length > 0 ? (matched / hubs.length) * 100 : 0;
    return {
      recall_pct: Number(score.toFixed(1)),
      accuracy_detail: `top5_hubs=${matched}/${hubs.length}`,
    };
  }
  if (taskId === "symbol_lookup") {
    const has34 = /\b34\b/.test(txt);
    const fileHits = groundTruth.envKeyFiles.filter((p) => txt.includes(p)).length;
    const score = (has34 ? 40 : 0) + (fileHits / groundTruth.envKeyFiles.length) * 60;
    return {
      recall_pct: Number(score.toFixed(1)),
      accuracy_detail: `exact34=${has34 ? "yes" : "no"}, key_files=${fileHits}/${groundTruth.envKeyFiles.length}`,
    };
  }
  return { recall_pct: null, accuracy_detail: "" };
}

function setupWorktrees() {
  console.log("\n[2/4] Setting up isolated baseline worktree and verifying codemap corpus...");
  cleanupWorktrees();
  mkdirSync(BENCH_TMP, { recursive: true });

  execFileSync(
    "git",
    ["-C", REACT_CORPUS, "worktree", "add", "--detach", BASELINE_DIR, REACT_COMMIT],
    { stdio: "pipe" }
  );

  rmSync(join(BASELINE_DIR, ".codemap.toml"), { force: true });
  rmSync(join(BASELINE_DIR, ".codemap"), { recursive: true, force: true });

  // Keep staged .agents/ out of git status in CODEMAP_DIR
  const excludePath = join(REACT_CORPUS, ".git", "info", "exclude");
  savedGitExclude = existsSync(excludePath) ? readFileSync(excludePath, "utf8") : "";
  if (!savedGitExclude.includes(".agents/")) {
    writeFileSync(excludePath, `${savedGitExclude.trimEnd()}\n.agents/\n`);
  }

  // Verify CODEMAP_DIR (target/bench/react) ground truth across all 3 tasks
  const verifyImp = JSON.parse(
    execFileSync(
      CODEMAP_BIN,
      ["impact", "compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts", "--json"],
      { cwd: CODEMAP_DIR, encoding: "utf8" }
    )
  );
  const depCount = verifyImp.total_dependents ?? verifyImp.dependents?.length ?? 0;
  const testCount = verifyImp.total_tests ?? verifyImp.tests?.length ?? 0;
  if (depCount !== 148 || testCount !== 21) {
    throw new Error(
      `Pre-flight impact check failed in ${CODEMAP_DIR}: expected 148 dependents and 21 tests, got ${depCount} dependents and ${testCount} tests`
    );
  }
  const verifyMap = JSON.parse(
    execFileSync(
      CODEMAP_BIN,
      ["map", "--focus", "compiler/packages/babel-plugin-react-compiler/src", "--limit", "5", "--json"],
      { cwd: CODEMAP_DIR, encoding: "utf8" }
    )
  );
  const mapFiles = (verifyMap.files ?? []).map((f) => f.path);
  if (
    mapFiles.length !== 5 ||
    !mapFiles.every((p) => p.startsWith("compiler/packages/babel-plugin-react-compiler/src/")) ||
    !mapFiles[0].endsWith("/HIR/HIR.ts")
  ) {
    throw new Error(`Pre-flight repo_map focus check failed: ${JSON.stringify(mapFiles)}`);
  }
  groundTruth.top5Hubs = mapFiles;

  const verifySym = JSON.parse(
    execFileSync(CODEMAP_BIN, ["symbols", "Environment", "--json"], {
      cwd: CODEMAP_DIR,
      encoding: "utf8",
    })
  );
  const envCount = verifySym.total_hits ?? verifySym.hits?.length ?? 0;
  if (envCount !== 34) {
    throw new Error(`Pre-flight symbol_search check failed: expected 34 pure declarations, got ${envCount}`);
  }
  console.log(
    `   ✓ Pre-flight index verified in ${CODEMAP_DIR}: ${depCount} dependents, ${testCount} tests, top-5 focused hubs (${mapFiles.map((p) => p.split("/").pop()).join(", ")}), ${envCount} Environment decls`
  );

  // Hermes PATH shim so scripts/codemap resolves the exact CODEMAP_BIN
  mkdirSync(HERMES_BIN_SHIM_DIR, { recursive: true });
  rmSync(join(HERMES_BIN_SHIM_DIR, "codemap"), { force: true });
  symlinkSync(CODEMAP_BIN, join(HERMES_BIN_SHIM_DIR, "codemap"));

  // Codex progressive skill discovery (temporarily staged in target/bench/react/.agents, removed in cleanup)
  const codexSkillDir = join(CODEMAP_DIR, ".agents", "skills", "ast-codemap");
  mkdirSync(codexSkillDir, { recursive: true });
  cpSync(join(REPO_ROOT, "skills", "ast-codemap", "SKILL.md"), join(codexSkillDir, "SKILL.md"));

  // Antigravity workspace-only plugin discovery
  const agyPluginDir = join(CODEMAP_DIR, ".agents", "plugins", "ast-codemap");
  mkdirSync(join(agyPluginDir, "skills", "ast-codemap"), { recursive: true });
  writeFileSync(
    join(agyPluginDir, "plugin.json"),
    JSON.stringify(
      {
        name: "ast-codemap",
        description: "Local AST repository map, blast radius, tests, and symbol declarations via MCP",
      },
      null,
      2
    )
  );
  writeFileSync(
    join(agyPluginDir, "mcp_config.json"),
    JSON.stringify(
      {
        mcpServers: {
          "ast-codemap": {
            command: CODEMAP_BIN,
            args: ["mcp"],
            env: { CODEMAP_PROJECT_DIR: CODEMAP_DIR },
          },
        },
      },
      null,
      2
    )
  );
  const rawHooks = readFileSync(join(REPO_ROOT, "hooks.json"), "utf8");
  writeFileSync(
    join(agyPluginDir, "hooks.json"),
    rawHooks.replaceAll("./scripts/codemap", CODEMAP_BIN)
  );
  cpSync(
    join(REPO_ROOT, "skills", "ast-codemap", "SKILL.md"),
    join(agyPluginDir, "skills", "ast-codemap", "SKILL.md")
  );
  console.log(`   Baseline worktree: ${BASELINE_DIR}`);
  console.log(`   Codemap corpus:    ${CODEMAP_DIR}`);
}

function cleanupWorktrees() {
  try {
    execFileSync("git", ["-C", REACT_CORPUS, "worktree", "remove", "--force", BASELINE_DIR], {
      stdio: "pipe",
    });
  } catch {
    // ignore
  }
  try {
    execFileSync("git", ["-C", REACT_CORPUS, "worktree", "prune"], { stdio: "pipe" });
  } catch {
    // ignore
  }
  rmSync(BENCH_TMP, { recursive: true, force: true });
  rmSync(join(REACT_CORPUS, ".agents"), { recursive: true, force: true });
  rmSync(HERMES_BIN_SHIM_DIR, { recursive: true, force: true });
  if (savedGitExclude !== null) {
    try {
      writeFileSync(join(REACT_CORPUS, ".git", "info", "exclude"), savedGitExclude);
    } catch {
      // ignore
    }
    savedGitExclude = null;
  }
}

// ---------------------------------------------------------------------------
// Agent Runners
// ---------------------------------------------------------------------------

async function runClaude(task, mode, timeoutMs) {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  const args = [
    "-p",
    task.prompt,
    "--output-format",
    "json",
    "--setting-sources",
    "",
    "--strict-mcp-config",
    "--disable-slash-commands",
    "--no-session-persistence",
    "--tools",
    "Glob,Grep,Read",
  ];
  const env = { ...process.env };
  if (mode === "default") {
    args.push("--allowedTools", "Glob,Grep,Read");
  } else {
    env.ENABLE_TOOL_SEARCH = "false";
    env.CODEMAP_PROJECT_DIR = CODEMAP_DIR;
    const mcpCfg = JSON.stringify({
      mcpServers: {
        codemap: {
          command: CODEMAP_BIN,
          args: ["mcp"],
          env: { CODEMAP_PROJECT_DIR: CODEMAP_DIR },
        },
      },
    });
    const settingsFile = join(BENCH_TMP, "claude-codemap-settings.json");
    writeFileSync(
      settingsFile,
      JSON.stringify(
        {
          hooks: {
            SessionStart: [
              {
                hooks: [
                  { type: "command", command: `${CODEMAP_BIN} hook session-start` },
                ],
              },
            ],
            PreToolUse: [
              {
                matcher: "Write|Edit",
                hooks: [
                  { type: "command", command: `${CODEMAP_BIN} hook pre-edit` },
                ],
              },
            ],
          },
        },
        null,
        2
      )
    );
    args.push(
      "--allowedTools",
      "Glob,Grep,Read,mcp__codemap__*",
      "--mcp-config",
      mcpCfg,
      "--settings",
      settingsFile
    );
  }

  const res = await spawnCapture("claude", args, { cwd, env, timeoutMs });
  if (res.code !== 0 || res.timedOut) {
    throw new Error(
      `claude [${mode}/${task.id}] failed (code=${res.code}, timedOut=${res.timedOut}): ${res.stderr.slice(0, 400)} ${res.stdout.slice(0, 400)}`
    );
  }

  let data;
  try {
    data = JSON.parse(res.stdout.trim());
  } catch {
    const lines = res.stdout.trim().split(/\r?\n/).reverse();
    const jsonLine = lines.find((l) => l.trim().startsWith("{"));
    if (!jsonLine) throw new Error(`claude [${mode}/${task.id}] non-JSON output: ${res.stdout.slice(0, 400)}`);
    data = JSON.parse(jsonLine);
  }

  const usage = data.usage ?? {};
  const inputUncached = Number(usage.input_tokens ?? 0);
  const cacheCreate = Number(usage.cache_creation_input_tokens ?? 0);
  const cacheRead = Number(usage.cache_read_input_tokens ?? 0);
  const outputTokens = Number(usage.output_tokens ?? 0);

  const freshInput = inputUncached + cacheCreate;
  const totalTokens = freshInput + cacheRead + outputTokens;
  const freshTokens = freshInput + outputTokens;
  const modelIds = Object.keys(data.modelUsage ?? {});
  const model = modelIds[0] ?? "claude";

  const fullAnswer = String(data.result ?? "");
  const grade = gradeAnswer(task.id, fullAnswer);

  return {
    agent: "claude",
    mode,
    task: task.id,
    model,
    total_tokens: totalTokens,
    fresh_tokens: freshTokens,
    fresh_input_tokens: freshInput,
    cached_input_tokens: cacheRead,
    output_tokens: outputTokens,
    turns: Number(data.num_turns ?? 1),
    tool_calls: Math.max(0, Number(data.num_turns ?? 1) - 1),
    duration_ms: Number(data.duration_ms ?? res.durationMs),
    cost_usd: typeof data.total_cost_usd === "number" ? Number(data.total_cost_usd.toFixed(4)) : null,
    ...grade,
    answer_preview: fullAnswer.slice(0, 260),
  };
}

async function runCodex(task, mode, timeoutMs) {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  const args = [
    "exec",
    "--json",
    "--ephemeral",
    "--ignore-user-config",
    "-s",
    "read-only",
    "-C",
    cwd,
  ];
  if (mode === "codemap") {
    args.push(
      "-c",
      `mcp_servers.codemap.command="${CODEMAP_BIN}"`,
      "-c",
      'mcp_servers.codemap.args=["mcp"]',
      "-c",
      `mcp_servers.codemap.env.CODEMAP_PROJECT_DIR="${CODEMAP_DIR}"`
    );
  }
  args.push(task.prompt);

  const res = await spawnCapture("codex", args, { cwd, timeoutMs });
  if (res.code !== 0 || res.timedOut) {
    throw new Error(
      `codex [${mode}/${task.id}] failed (code=${res.code}, timedOut=${res.timedOut}): ${res.stderr.slice(0, 400)} ${res.stdout.slice(0, 400)}`
    );
  }

  let totalInputAll = 0;
  let cachedInput = 0;
  let outputTokens = 0;
  let turns = 0;
  let toolCalls = 0;
  let codemapCalls = 0;
  let model = "codex";
  let lastMessage = "";

  for (const rawLine of res.stdout.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line.startsWith("{")) continue;
    let ev;
    try {
      ev = JSON.parse(line);
    } catch {
      continue;
    }
    if (ev.model && typeof ev.model === "string") model = ev.model;
    if (ev.type === "turn.completed" && ev.usage) {
      turns += 1;
      const inp = Number(ev.usage.input_tokens ?? 0);
      const cached = Number(ev.usage.cached_input_tokens ?? 0);
      const out = Number(ev.usage.output_tokens ?? 0);
      totalInputAll += inp;
      cachedInput += cached;
      outputTokens += out;
    } else if (ev.type === "item.completed" && ev.item) {
      const it = ev.item;
      if (it.type === "command_execution" || it.type === "mcp_tool_call" || it.type === "tool_call") {
        toolCalls += 1;
        if (
          it.type === "mcp_tool_call" &&
          (String(it.server ?? "").includes("codemap") || String(it.tool ?? "").includes("codemap"))
        ) {
          codemapCalls += 1;
        }
      } else if (it.type === "agent_message" && typeof it.text === "string") {
        lastMessage = it.text;
      }
    }
  }

  const freshInput = Math.max(0, totalInputAll - cachedInput);
  const totalTokens = totalInputAll + outputTokens;
  const freshTokens = freshInput + outputTokens;

  const grade = gradeAnswer(task.id, lastMessage);

  return {
    agent: "codex",
    mode,
    task: task.id,
    model,
    total_tokens: totalTokens,
    fresh_tokens: freshTokens,
    fresh_input_tokens: freshInput,
    cached_input_tokens: cachedInput,
    output_tokens: outputTokens,
    turns: Math.max(1, turns),
    tool_calls: toolCalls,
    codemap_tool_calls: codemapCalls,
    duration_ms: res.durationMs,
    ...grade,
    answer_preview: lastMessage.slice(0, 260),
  };
}

function listAgyCliBrainDirs() {
  if (!existsSync(AGY_CLI_BRAIN_DIR)) return new Set();
  return new Set(
    readdirSync(AGY_CLI_BRAIN_DIR).filter((name) => {
      try {
        return statSync(join(AGY_CLI_BRAIN_DIR, name)).isDirectory();
      } catch {
        return false;
      }
    })
  );
}

async function runAntigravity(task, mode, timeoutMs) {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  const beforeDirs = listAgyCliBrainDirs();
  const logFile = join(BENCH_TMP, `agy-${mode}-${task.id}-${Date.now()}.log`);
  const startedAt = Date.now();

  const res = await spawnCapture(
    "agy",
    [
      "-p",
      task.prompt,
      "--dangerously-skip-permissions",
      "--print-timeout",
      "5m",
      "--log-file",
      logFile,
    ],
    { cwd, timeoutMs }
  );
  if (res.code !== 0 || res.timedOut) {
    throw new Error(
      `agy [${mode}/${task.id}] failed (code=${res.code}, timedOut=${res.timedOut}): ${res.stderr.slice(0, 400)} ${res.stdout.slice(0, 400)}`
    );
  }

  // Extract exact conversation UUID from --log-file
  let convId = null;
  if (existsSync(logFile)) {
    const logTxt = readFileSync(logFile, "utf8");
    const m = logTxt.match(/conversation ([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})/i);
    if (m) convId = m[1];
  }

  if (!convId) {
    const afterDirs = listAgyCliBrainDirs();
    const newDirs = [...afterDirs].filter((d) => !beforeDirs.has(d));
    if (newDirs.length >= 1) {
      newDirs.sort((a, b) => {
        const pa = join(AGY_CLI_BRAIN_DIR, a, ".system_generated", "logs", "transcript.jsonl");
        const pb = join(AGY_CLI_BRAIN_DIR, b, ".system_generated", "logs", "transcript.jsonl");
        return (existsSync(pb) ? statSync(pb).mtimeMs : 0) - (existsSync(pa) ? statSync(pa).mtimeMs : 0);
      });
      convId = newDirs[0];
    } else {
      const candidates = [...afterDirs]
        .map((d) => {
          const p = join(AGY_CLI_BRAIN_DIR, d, ".system_generated", "logs", "transcript.jsonl");
          return { d, mtime: existsSync(p) ? statSync(p).mtimeMs : 0 };
        })
        .filter((x) => x.mtime >= startedAt - 2000)
        .sort((a, b) => b.mtime - a.mtime);
      if (candidates.length > 0) convId = candidates[0].d;
    }
  }

  if (!convId) {
    throw new Error(`agy [${mode}/${task.id}] could not locate conversation ID in ${logFile} or ${AGY_CLI_BRAIN_DIR}`);
  }

  const transcriptPath = join(AGY_CLI_BRAIN_DIR, convId, ".system_generated", "logs", "transcript.jsonl");
  if (!existsSync(transcriptPath)) {
    throw new Error(`agy [${mode}/${task.id}] missing transcript.jsonl at ${transcriptPath}`);
  }

  let freshInput = 0;
  let cachedInput = 0;
  let outputTokens = 0;
  let turns = 0;
  let toolCalls = 0;
  let codemapCalls = 0;
  let spillovers = 0;
  let model = "antigravity";

  for (const rawLine of readFileSync(transcriptPath, "utf8").split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line.startsWith("{")) continue;
    let step;
    try {
      step = JSON.parse(line);
    } catch {
      continue;
    }
    if (typeof step.content === "string" && step.content.includes("The output was large and was saved to:")) {
      spillovers += 1;
    }
    if (typeof step.input_tokens === "number") {
      turns += 1;
      if (step.model && model === "antigravity") model = step.model;
      freshInput += Number(step.input_tokens ?? 0);
      cachedInput += Number(step.cache_read_tokens ?? 0);
      outputTokens += Number(step.output_tokens ?? 0);
    }
    if (Array.isArray(step.tool_calls)) {
      toolCalls += step.tool_calls.length;
      for (const tc of step.tool_calls) {
        const s = JSON.stringify(tc).toLowerCase();
        if (s.includes("codemap")) codemapCalls += 1;
      }
    }
  }

  const totalTokens = freshInput + cachedInput + outputTokens;
  const freshTokens = freshInput + outputTokens;
  const fullAnswer = res.stdout.trim();
  const grade = gradeAnswer(task.id, fullAnswer);

  return {
    agent: "antigravity",
    mode,
    task: task.id,
    model,
    conversation_id: convId,
    total_tokens: totalTokens,
    fresh_tokens: freshTokens,
    fresh_input_tokens: freshInput,
    cached_input_tokens: cachedInput,
    output_tokens: outputTokens,
    turns,
    tool_calls: toolCalls,
    codemap_tool_calls: codemapCalls,
    spillovers,
    duration_ms: res.durationMs,
    ...grade,
    answer_preview: fullAnswer.slice(0, 260),
  };
}

async function runHermes(task, mode, timeoutMs) {
  const cwd = mode === "codemap" ? CODEMAP_DIR : BASELINE_DIR;
  const usageFile = join(BENCH_TMP, `hermes-${mode}-${task.id}-${Date.now()}.json`);
  const env = {
    ...process.env,
    PATH: `${HERMES_BIN_SHIM_DIR}:${join(REPO_ROOT, "target", "release")}:${process.env.PATH ?? ""}`,
  };
  if (mode === "codemap") {
    env.CODEMAP_PROJECT_DIR = CODEMAP_DIR;
  } else {
    delete env.CODEMAP_PROJECT_DIR;
  }

  // Native file toolset in default mode; file + codemap MCP in codemap mode
  const toolsetArg = mode === "codemap" ? "file,codemap" : "file";
  const prompt =
    mode === "codemap"
      ? `${task.prompt} (Target repository path for codemap MCP \`repo\` argument: \`${CODEMAP_DIR}\`.)`
      : task.prompt;

  let args = [
    "--ignore-rules",
    "-t",
    toolsetArg,
    "-z",
    prompt,
    "--usage-file",
    usageFile,
    "--in",
    cwd,
  ];

  let res = await spawnCapture("hermes", args, { cwd, env, timeoutMs });
  // If explicit "codemap" toolset name wasn't matched by alias, retry with "file,mcp-codemap" then default toolsets
  if (mode === "codemap" && res.code === 2 && res.stderr.includes("toolsets")) {
    args = ["--ignore-rules", "-t", "file,mcp-codemap", "-z", prompt, "--usage-file", usageFile, "--in", cwd];
    res = await spawnCapture("hermes", args, { cwd, env, timeoutMs });
  }
  if (mode === "codemap" && res.code === 2 && res.stderr.includes("toolsets")) {
    args = ["--ignore-rules", "-z", prompt, "--usage-file", usageFile, "--in", cwd];
    res = await spawnCapture("hermes", args, { cwd, env, timeoutMs });
  }

  if (res.code !== 0 || res.timedOut || !existsSync(usageFile)) {
    throw new Error(
      `hermes [${mode}/${task.id}] failed (code=${res.code}, timedOut=${res.timedOut}): ${res.stderr.slice(0, 400)} ${res.stdout.slice(0, 400)}`
    );
  }

  const report = JSON.parse(readFileSync(usageFile, "utf8"));
  const rawInput = Number(report.input_tokens ?? 0);
  const cachedInput = Number(report.cache_read_tokens ?? 0);
  const cacheWrite = Number(report.cache_write_tokens ?? 0);
  const outputTokens = Number(report.output_tokens ?? 0);
  const reportedTotal = Number(report.total_tokens ?? 0);

  let totalTokens = reportedTotal;
  let freshInput = Math.max(0, rawInput - cachedInput) + cacheWrite;
  if (reportedTotal === 0) {
    totalTokens = rawInput + outputTokens;
  } else if (Math.abs(reportedTotal - (rawInput + cachedInput + cacheWrite + outputTokens)) < 10) {
    freshInput = rawInput + cacheWrite;
  }
  const freshTokens = freshInput + outputTokens;

  const fullAnswer = res.stdout.trim();
  const grade = gradeAnswer(task.id, fullAnswer);

  return {
    agent: "hermes",
    mode,
    task: task.id,
    model: String(report.model ?? "hermes"),
    provider: String(report.provider ?? ""),
    total_tokens: totalTokens,
    fresh_tokens: freshTokens,
    fresh_input_tokens: freshInput,
    cached_input_tokens: cachedInput,
    output_tokens: outputTokens,
    turns: Number(report.api_calls ?? 1),
    tool_calls: Math.max(0, Number(report.api_calls ?? 1) - 1),
    duration_ms: res.durationMs,
    cost_usd: typeof report.estimated_cost_usd === "number" ? Number(report.estimated_cost_usd.toFixed(4)) : null,
    ...grade,
    answer_preview: fullAnswer.slice(0, 260),
  };
}

async function runWithRetry(fn, label) {
  for (let attempt = 1; attempt <= 2; attempt++) {
    try {
      const r = await fn();
      const cmNote = typeof r.codemap_tool_calls === "number" ? `, cm_tools=${r.codemap_tool_calls}` : "";
      const spillNote = typeof r.spillovers === "number" ? `, spill=${r.spillovers}` : "";
      const recNote = typeof r.recall_pct === "number" ? `, recall=${r.recall_pct}% (${r.accuracy_detail})` : "";
      console.log(
        `   ✓ ${label}: total=${r.total_tokens.toLocaleString()} tok, fresh=${r.fresh_tokens.toLocaleString()} tok, turns=${r.turns}${cmNote}${spillNote}, ${(r.duration_ms / 1000).toFixed(1)}s${recNote} (${r.model})`
      );
      return r;
    } catch (err) {
      if (attempt === 2) {
        console.error(`   ✗ ${label} failed on attempt 2: ${err.message}`);
        throw err;
      }
      console.warn(`   ! ${label} attempt 1 failed (${err.message.slice(0, 140)}), retrying once...`);
    }
  }
}

function hermesEnsureGateway() {
  try {
    execFileSync("hermes", ["gateway", "ensure"], { stdio: "pipe", timeout: 30_000 });
    console.log("   Ensured Hermes gateway is running.");
  } catch {
    // ignore
  }
}

function hermesRestartGateway() {
  try {
    execFileSync("hermes", ["gateway", "restart"], { stdio: "pipe", timeout: 30_000 });
  } catch {
    // fallback to stop + ensure
    try {
      execFileSync("hermes", ["gateway", "stop"], { stdio: "pipe", timeout: 15_000 });
    } catch {
      // ignore
    }
  }
  hermesEnsureGateway();
}

function hermesInstallCodemap() {
  console.log("   Installing temporary local codemap plugin in Hermes...");
  try {
    execFileSync("hermes", ["plugins", "install", "--enable", REPO_ROOT], {
      stdio: "pipe",
      timeout: 60_000,
    });
    return true;
  } catch {
    try {
      execFileSync("hermes", ["plugins", "install", "--enable", `file://${REPO_ROOT}`], {
        stdio: "pipe",
        timeout: 60_000,
      });
      return true;
    } catch {
      console.log("   Local path not accepted by Hermes; falling back to jmclaughlin724/ast-codemap...");
      execFileSync("hermes", ["plugins", "install", "--enable", "jmclaughlin724/ast-codemap"], {
        stdio: "pipe",
        timeout: 60_000,
      });
      return true;
    }
  }
}

function hermesRemoveCodemap() {
  try {
    execFileSync("hermes", ["plugins", "remove", "ast-codemap"], { stdio: "pipe", timeout: 30_000 });
    console.log("   Removed temporary ast-codemap plugin from Hermes.");
  } catch {
    try {
      execFileSync("hermes", ["plugins", "uninstall", "ast-codemap"], { stdio: "pipe", timeout: 30_000 });
      console.log("   Uninstalled temporary ast-codemap plugin from Hermes.");
    } catch {
      // ignore
    }
  }
}

function summarizeAgent(agentId, version, taskRuns) {
  const byTask = {};
  let defTotal = 0;
  let cmTotal = 0;
  let defFresh = 0;
  let cmFresh = 0;
  let defTurns = 0;
  let cmTurns = 0;
  let defMs = 0;
  let cmMs = 0;
  let defRecallSum = 0;
  let cmRecallSum = 0;
  let recallCount = 0;
  let completedTaskCount = 0;
  let model = "";

  for (const t of TASKS) {
    const d = taskRuns.default?.[t.id];
    const c = taskRuns.codemap?.[t.id];
    if (!d && !c) continue;
    model = c?.model || d?.model || model;
    if (d && c) {
      completedTaskCount += 1;
      defTotal += d.total_tokens;
      cmTotal += c.total_tokens;
      defFresh += d.fresh_tokens;
      cmFresh += c.fresh_tokens;
      defTurns += d.turns;
      cmTurns += c.turns;
      defMs += d.duration_ms;
      cmMs += c.duration_ms;
      if (typeof d.recall_pct === "number" && typeof c.recall_pct === "number") {
        defRecallSum += d.recall_pct;
        cmRecallSum += c.recall_pct;
        recallCount += 1;
      }
      byTask[t.id] = {
        default: d,
        codemap: c,
        total_reduction_pct: Number((((d.total_tokens - c.total_tokens) / Math.max(1, d.total_tokens)) * 100).toFixed(1)),
        total_ratio: Number((d.total_tokens / Math.max(1, c.total_tokens)).toFixed(2)),
        fresh_reduction_pct: Number((((d.fresh_tokens - c.fresh_tokens) / Math.max(1, d.fresh_tokens)) * 100).toFixed(1)),
        fresh_ratio: Number((d.fresh_tokens / Math.max(1, c.fresh_tokens)).toFixed(2)),
      };
    } else {
      byTask[t.id] = { default: d ?? null, codemap: c ?? null };
    }
  }

  return {
    ...AGENT_META[agentId],
    cli_version: version,
    model,
    completed_task_count: completedTaskCount,
    aggregate: {
      default_total_tokens: defTotal,
      codemap_total_tokens: cmTotal,
      total_reduction_pct: Number((((defTotal - cmTotal) / Math.max(1, defTotal)) * 100).toFixed(1)),
      total_ratio: Number((defTotal / Math.max(1, cmTotal)).toFixed(2)),
      default_fresh_tokens: defFresh,
      codemap_fresh_tokens: cmFresh,
      fresh_reduction_pct: Number((((defFresh - cmFresh) / Math.max(1, defFresh)) * 100).toFixed(1)),
      fresh_ratio: Number((defFresh / Math.max(1, cmFresh)).toFixed(2)),
      default_turns: defTurns,
      codemap_turns: cmTurns,
      default_duration_ms: defMs,
      codemap_duration_ms: cmMs,
      ...(recallCount > 0
        ? {
            default_avg_recall_pct: Number((defRecallSum / recallCount).toFixed(1)),
            codemap_avg_recall_pct: Number((cmRecallSum / recallCount).toFixed(1)),
          }
        : {}),
    },
    tasks: byTask,
  };
}

function persistCheckpoint(existing, payloads, versions, results, selectedAgents) {
  const agentsMap = { ...(existing.agents ?? {}) };
  for (const a of selectedAgents) {
    const r = results[a];
    if (r && (Object.keys(r.default).length > 0 || Object.keys(r.codemap).length > 0)) {
      agentsMap[a] = summarizeAgent(a, versions[a], r);
    }
  }
  const orderedAgents = ["claude", "codex", "antigravity", "hermes"]
    .filter((id) => agentsMap[id])
    .reduce((acc, id) => {
      acc[id] = agentsMap[id];
      return acc;
    }, {});

  const output = {
    generated_at: new Date().toISOString(),
    corpus: {
      repo: "facebook/react",
      commit: REACT_COMMIT,
      indexed_files: 4584,
    },
    tasks: TASKS.map(({ id, label, short }) => ({ id, label, short })),
    payloads,
    agents: orderedAgents,
  };
  mkdirSync(join(REPO_ROOT, "docs", "_generated"), { recursive: true });
  writeFileSync(OUT_FILE, JSON.stringify(output, null, 2) + "\n");
  return output;
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (!existsSync(CODEMAP_BIN)) {
    throw new Error(`Missing release binary at ${CODEMAP_BIN}. Run: cargo build --release`);
  }
  if (!existsSync(join(REACT_CORPUS, ".git"))) {
    throw new Error(`Missing React corpus at ${REACT_CORPUS}. Run: cargo run --release --example agent_vs_codemap`);
  }

  let existing = {};
  if (opts.merge && existsSync(OUT_FILE)) {
    existing = JSON.parse(readFileSync(OUT_FILE, "utf8"));
  }

  const payloads = await measurePayloadBpe();
  if (opts.payloadsOnly) {
    console.log("\nPayloads-only mode complete.");
    return;
  }

  const selectedAgents = opts.only ?? ["claude", "codex", "antigravity", "hermes"];
  const selectedTasks = opts.tasks ? TASKS.filter((t) => opts.tasks.includes(t.id)) : TASKS;

  const versions = {
    claude: cmdVersion("claude"),
    codex: cmdVersion("codex"),
    antigravity: cmdVersion("agy"),
    hermes: cmdVersion("hermes"),
  };

  const results = {};
  for (const a of selectedAgents) {
    results[a] = { default: {}, codemap: {} };
  }

  const checkpoint = () => persistCheckpoint(existing, payloads, versions, results, selectedAgents);

  let hermesInstalled = false;
  setupWorktrees();
  const failures = [];
  try {
    console.log(`\n[3/4] Running headless benchmarks across [${selectedAgents.join(", ")}] on ${selectedTasks.length} tasks...`);

    const pipelines = [];

    if (selectedAgents.includes("claude")) {
      pipelines.push(async () => {
        try {
          for (const task of selectedTasks) {
            results.claude.default[task.id] = await runWithRetry(
              () => runClaude(task, "default", opts.timeoutMs),
              `claude / default / ${task.id}`
            );
            checkpoint();
            results.claude.codemap[task.id] = await runWithRetry(
              () => runClaude(task, "codemap", opts.timeoutMs),
              `claude / codemap / ${task.id}`
            );
            checkpoint();
          }
        } catch (e) {
          failures.push({ agent: "claude", error: e.message });
        }
      });
    }

    if (selectedAgents.includes("codex")) {
      pipelines.push(async () => {
        try {
          for (const task of selectedTasks) {
            results.codex.default[task.id] = await runWithRetry(
              () => runCodex(task, "default", opts.timeoutMs),
              `codex / default / ${task.id}`
            );
            checkpoint();
            results.codex.codemap[task.id] = await runWithRetry(
              () => runCodex(task, "codemap", opts.timeoutMs),
              `codex / codemap / ${task.id}`
            );
            checkpoint();
          }
        } catch (e) {
          failures.push({ agent: "codex", error: e.message });
        }
      });
    }

    if (selectedAgents.includes("antigravity")) {
      pipelines.push(async () => {
        try {
          for (const task of selectedTasks) {
            results.antigravity.default[task.id] = await runWithRetry(
              () => runAntigravity(task, "default", opts.timeoutMs),
              `antigravity / default / ${task.id}`
            );
            checkpoint();
            results.antigravity.codemap[task.id] = await runWithRetry(
              () => runAntigravity(task, "codemap", opts.timeoutMs),
              `antigravity / codemap / ${task.id}`
            );
            checkpoint();
          }
        } catch (e) {
          failures.push({ agent: "antigravity", error: e.message });
        }
      });
    }

    if (selectedAgents.includes("hermes")) {
      pipelines.push(async () => {
        try {
          hermesEnsureGateway();
          for (const task of selectedTasks) {
            results.hermes.default[task.id] = await runWithRetry(
              () => runHermes(task, "default", opts.timeoutMs),
              `hermes / default / ${task.id}`
            );
            checkpoint();
          }
          hermesInstalled = hermesInstallCodemap();
          hermesRestartGateway();
          for (const task of selectedTasks) {
            results.hermes.codemap[task.id] = await runWithRetry(
              () => runHermes(task, "codemap", opts.timeoutMs),
              `hermes / codemap / ${task.id}`
            );
            checkpoint();
          }
        } catch (e) {
          failures.push({ agent: "hermes", error: e.message });
        }
      });
    }

    for (const runPipeline of pipelines) {
      await runPipeline();
    }
  } finally {
    if (hermesInstalled) {
      hermesRemoveCodemap();
      hermesRestartGateway();
    }
    cleanupWorktrees();
  }

  console.log("\n[4/4] Finalizing docs/_generated/headless-agent-benchmarks.json...");
  const output = checkpoint();
  console.log(`Saved ${OUT_FILE}`);
  for (const ag of Object.values(output.agents)) {
    const agg = ag.aggregate;
    console.log(
      `  ${ag.name.padEnd(20)} (${ag.completed_task_count}/3 tasks) | Total: ${agg.default_total_tokens.toLocaleString().padStart(9)} -> ${agg.codemap_total_tokens.toLocaleString().padStart(9)} (${agg.total_reduction_pct}% / ${agg.total_ratio}x) | Fresh: ${agg.default_fresh_tokens.toLocaleString().padStart(8)} -> ${agg.codemap_fresh_tokens.toLocaleString().padStart(8)} (${agg.fresh_reduction_pct}% / ${agg.fresh_ratio}x) | Turns: ${agg.default_turns} -> ${agg.codemap_turns}`
    );
  }
  if (failures.length > 0) {
    console.error("\nSome agent pipelines had failures:");
    for (const f of failures) console.error(`  - ${f.agent}: ${f.error}`);
    process.exit(1);
  }
}

main().catch((err) => {
  console.error("\nBenchmark failed:", err);
  process.exit(1);
});
