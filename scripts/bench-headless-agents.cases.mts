import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { addDetail } from "../components/scripts/benchmark-content.ts";
import {
  ANTIGRAVITY_ISOLATION_SETTINGS,
  CLAUDE_BENCH_DISALLOWED_TOOLS,
  CLAUDE_READONLY_ALLOWED_TOOLS,
  EXTRA_GIT_EXCLUDES,
  antigravityPluginDir,
  assertAntigravityInitTools,
  assertAntigravityPluginState,
  buildHermesProfileConfig,
  cleanupBenchPluginDirs,
  codemapBinary,
  isAntigravityCodemapToolCall,
  sanitizeHostPaths,
  stageAntigravityPlugin,
  stageCodexPluginHome,
  stageHermesPlugin,
  summarizeAgent,
} from "./bench-headless-agents.mts";
import { REPO_ROOT, readPluginVersion } from "./generated-inputs.mts";
import { EXPECTED_BENCH_AGENTS } from "./release.mts";
import { validateAntigravityPlugin } from "./validators.mts";

void test("a replaced benchmark executable fails before it can run", () => {
  const dir = mkdtempSync(join(tmpdir(), "codemap-bench-identity-"));
  try {
    const file = join(dir, "codemap");
    writeFileSync(file, "#!/bin/sh\necho 'codemap 0.0.0'\n", { mode: 0o700 });
    assert.throws(
      () => codemapBinary(file),
      (error: unknown) => error instanceof Error && error.message.includes("executable version"),
    );
    writeFileSync(file, `#!/bin/sh\necho 'codemap ${readPluginVersion()}'\n`);
    const identity = codemapBinary(file);
    assert.deepEqual(codemapBinary(file, identity), identity);
    writeFileSync(file, "#!/bin/sh\nexit 42\n");
    assert.throws(
      () => codemapBinary(file, identity),
      (error: unknown) => error instanceof Error && error.message.includes("digest changed"),
    );
    writeFileSync(file, `#!/bin/sh\necho 'codemap ${readPluginVersion()}'\nprintf ' ' >> "$0"\n`);
    assert.throws(
      () => codemapBinary(file),
      (error: unknown) => error instanceof Error && error.message.includes("digest changed"),
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

void test("antigravity benchmark stages under .agents/plugins/ast-codemap and cleans up", () => {
  const dir = mkdtempSync(join(tmpdir(), "codemap-bench-stage-"));
  try {
    const fakeBin = join(dir, "codemap-bin");
    writeFileSync(fakeBin, "#!/bin/sh\nexit 0\n", "utf8");
    const repoDir = join(dir, "corpus");
    mkdirSync(repoDir, { recursive: true });

    const staged = stageAntigravityPlugin(
      repoDir,
      join(REPO_ROOT, "antigravity", "ast-codemap"),
      fakeBin,
    );
    assert.equal(staged, join(repoDir, ".agents", "plugins", "ast-codemap"));
    assert.equal(antigravityPluginDir(repoDir), staged);
    assert.equal(existsSync(join(repoDir, ".gemini")), false);
    assert.equal(existsSync(join(staged, "plugin.json")), true);
    assert.equal(existsSync(join(staged, "hooks.json")), true);
    assert.equal(existsSync(join(staged, "mcp_config.json")), true);
    assert.equal(existsSync(join(staged, "rules", "AGENTS.md")), true);
    assert.equal(existsSync(join(staged, "skills", "ast-codemap", "SKILL.md")), true);
    assert.equal(existsSync(join(staged, "scripts", "codemap-bin")), true);

    const manifest: unknown = JSON.parse(readFileSync(join(staged, "plugin.json"), "utf8"));
    assert.equal(validateAntigravityPlugin(manifest), true);

    if (spawnSync("agy", ["--version"], { stdio: "ignore" }).status === 0) {
      execFileSync("agy", ["plugin", "validate", staged, "--strict"], { stdio: "pipe" });
    }

    const excludes: readonly string[] = EXTRA_GIT_EXCLUDES;
    assert.equal(excludes.includes(".agents/"), true);
    assert.equal(excludes.includes(".codex/"), true);
    assert.equal(excludes.includes(".gemini/"), false);

    mkdirSync(join(repoDir, ".codex", "skills"), { recursive: true });
    cleanupBenchPluginDirs(repoDir);
    assert.equal(existsSync(join(repoDir, ".agents")), false);
    assert.equal(existsSync(join(repoDir, ".codex")), false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

void test("assertAntigravityPluginState rejects global baseline contamination and disabled conflicts", () => {
  assert.doesNotThrow(() => {
    assertAntigravityPluginState([{ name: "ast-codemap", enabled: false }], "default");
  });
  assert.doesNotThrow(() => {
    assertAntigravityPluginState([{ name: "other-plugin", enabled: true }], "default");
  });
  assert.throws(
    () => {
      assertAntigravityPluginState(
        [{ name: "ast-codemap", enabled: true, path: "/global/plugins/ast-codemap" }],
        "default",
      );
    },
    (err: unknown) => err instanceof Error && err.message.includes("contaminated"),
  );
  assert.throws(
    () => {
      assertAntigravityPluginState([{ name: "ast-codemap", enabled: false }], "codemap");
    },
    (err: unknown) => err instanceof Error && err.message.includes("explicitly disabled"),
  );
  assert.doesNotThrow(() => {
    assertAntigravityPluginState([{ name: "other-plugin", enabled: true }], "codemap");
  });
});

void test("assertAntigravityInitTools and isAntigravityCodemapToolCall enforce mode isolation across eager and lazy MCP tools", () => {
  assert.doesNotThrow(() => {
    assertAntigravityInitTools(["read_file", "run_command", "call_mcp_tool"], "default");
  });
  assert.throws(
    () => {
      assertAntigravityInitTools(["read_file", "mcp_ast-codemap_impact"], "default");
    },
    (err: unknown) => err instanceof Error && err.message.includes("exposed codemap tools"),
  );
  assert.throws(
    () => {
      assertAntigravityInitTools(["read_file", "run_command"], "codemap");
    },
    (err: unknown) =>
      err instanceof Error && err.message.includes("neither codemap tools nor call_mcp_tool"),
  );
  assert.doesNotThrow(() => {
    assertAntigravityInitTools(["read_file", "mcp_ast-codemap_repo_map"], "codemap");
  });
  assert.doesNotThrow(() => {
    assertAntigravityInitTools(["read_file", "call_mcp_tool"], "codemap");
  });
  assert.equal(
    isAntigravityCodemapToolCall({
      name: "mcp_ast-codemap_repo_map",
      parameters: {},
    }),
    true,
  );
  assert.equal(
    isAntigravityCodemapToolCall({
      name: "call_mcp_tool",
      parameters: {
        ServerName: "ast-codemap_ast-codemap",
        ToolName: "repo_map",
        Arguments: { repo: "/repo" },
      },
    }),
    true,
  );
  assert.equal(
    isAntigravityCodemapToolCall({
      name: "call_mcp_tool",
      parameters: {
        ServerName: "oxcgen_oxcgen",
        ToolName: "oxcgen_doctor",
      },
    }),
    false,
  );
  assert.equal(
    isAntigravityCodemapToolCall({
      name: "read_file",
      parameters: { Path: "src/main.rs" },
    }),
    false,
  );
});

void test("sanitizeHostPaths strips absolute corpus and home paths from benchmark answers", () => {
  const home = ["", "Users", "dev"].join("/");
  const corpus = `${home}/ast-codemap/target/bench/grafana`;
  const input = `See [FolderPath.tsx](file://${corpus}/src/FolderPath.tsx) in ${corpus}`;
  const output = sanitizeHostPaths(input, [
    { prefix: `file://${corpus}/`, replacement: "" },
    { prefix: `${corpus}/`, replacement: "" },
    { prefix: corpus, replacement: "." },
    { prefix: home, replacement: "~" },
  ]);
  assert.equal(output, "See [FolderPath.tsx](src/FolderPath.tsx) in .");
});

void test("summarizeAgent produces finite zero aggregates when completed_task_count is 0", () => {
  const summary = summarizeAgent(
    "codex",
    "codex-cli 0.177.3",
    {
      default: new Map([
        [
          "blast_radius",
          {
            agent: "codex",
            mode: "default",
            task: "blast_radius",
            total_tokens: 1000,
            fresh_tokens: 400,
            fresh_input_tokens: 300,
            cached_input_tokens: 600,
            output_tokens: 100,
            turns: 3,
            tool_calls: 2,
            codemap_tool_calls: 0,
            duration_ms: 1500,
          },
        ],
      ]),
      codemap: new Map(),
    },
    undefined,
  );
  assert.equal(summary.completed_task_count, 0);
  assert.equal(Number.isFinite(summary.aggregate.total_reduction_pct), true);
  assert.equal(Number.isFinite(summary.aggregate.total_ratio), true);
  assert.equal(Number.isFinite(summary.aggregate.fresh_reduction_pct), true);
  assert.equal(Number.isFinite(summary.aggregate.fresh_ratio), true);
  assert.equal(summary.aggregate.total_reduction_pct, 0);
  assert.equal(summary.aggregate.total_ratio, 0);
  assert.equal(summary.aggregate.fresh_reduction_pct, 0);
  assert.equal(summary.aggregate.fresh_ratio, 0);
});

void test("benchmark-content addDetail handles Hermes runs without tool_calls", () => {
  const total = addDetail(
    { freshInput: 10, cached: 20, output: 5, toolCalls: 3 },
    {
      agent: "hermes",
      mode: "codemap",
      task: "blast_radius",
      total_tokens: 150,
      fresh_tokens: 50,
      fresh_input_tokens: 40,
      cached_input_tokens: 100,
      output_tokens: 10,
      turns: 2,
      duration_ms: 800,
    },
  );
  assert.deepEqual(total, { freshInput: 50, cached: 120, output: 15, toolCalls: 3 });
});

void test("hermes benchmark stages isolated native plugin and codex stages hooks and plugin home", () => {
  const dir = mkdtempSync(join(tmpdir(), "codemap-hermes-stage-"));
  try {
    const fakeBin = join(dir, "codemap-bin");
    writeFileSync(fakeBin, "#!/bin/sh\nexit 0\n", "utf8");
    const profileDir = join(dir, "profile");
    mkdirSync(profileDir, { recursive: true });

    const staged = stageHermesPlugin(profileDir, join(REPO_ROOT, "hermes", "ast-codemap"), fakeBin);
    assert.equal(staged, join(profileDir, "plugins", "ast-codemap"));
    assert.equal(existsSync(join(staged, "plugin.yaml")), true);
    assert.equal(existsSync(join(staged, "__init__.py")), true);
    assert.equal(existsSync(join(staged, "desktop", "plugin.js")), true);
    assert.equal(existsSync(join(staged, "skills", "ast-codemap", "SKILL.md")), true);
    assert.equal(existsSync(join(staged, "scripts", "codemap-bin")), true);
    assert.equal(existsSync(join(staged, "plugin.json")), false);
    assert.equal(existsSync(join(staged, "mcp.json")), false);

    if (spawnSync("hermes", ["--version"], { stdio: "ignore" }).status === 0) {
      execFileSync("hermes", ["plugins", "validate", staged], { stdio: "pipe" });
    }

    const codexHome = join(dir, "codex-home");
    mkdirSync(codexHome, { recursive: true });
    const stagedCodex = stageCodexPluginHome(
      codexHome,
      join(REPO_ROOT, "codex", "ast-codemap"),
      fakeBin,
    );
    assert.equal(stagedCodex, join(codexHome, "plugins", "ast-codemap"));
    assert.equal(existsSync(join(codexHome, "hooks.json")), true);
    assert.equal(existsSync(join(stagedCodex, "scripts", "codemap-bin")), true);

    for (const tool of CLAUDE_READONLY_ALLOWED_TOOLS) {
      assert.equal(CLAUDE_BENCH_DISALLOWED_TOOLS.includes(tool), false);
    }
    for (const blocked of ["Bash", "PowerShell", "Write", "Edit", "Agent", "Workflow"]) {
      assert.equal(CLAUDE_BENCH_DISALLOWED_TOOLS.includes(blocked), true);
    }

    const defaultCfg = buildHermesProfileConfig({ provider: "zai", model: "glm-5.3" }, "default");
    const codemapCfg = buildHermesProfileConfig({ provider: "zai", model: "glm-5.3" }, "codemap");
    assert.equal(defaultCfg.includes("mcp_servers: {}"), true);
    assert.equal(defaultCfg.includes("enabled: []"), true);
    assert.equal(codemapCfg.includes("mcp_servers: {}"), true);
    assert.equal(codemapCfg.includes("- ast-codemap"), true);
    assert.deepEqual(EXPECTED_BENCH_AGENTS, ["claude", "antigravity", "hermes"]);
    assert.equal(ANTIGRAVITY_ISOLATION_SETTINGS.includes("mcp(ast-grep/*)"), true);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
