import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  EXTRA_GIT_EXCLUDES,
  antigravityPluginDir,
  assertAntigravityInitTools,
  assertAntigravityPluginState,
  cleanupBenchPluginDirs,
  sanitizeHostPaths,
  stageAntigravityPlugin,
} from "./bench-headless-agents.mts";
import { REPO_ROOT } from "./generated-inputs.mts";
import { validateAntigravityPlugin } from "./validators.mts";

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

void test("assertAntigravityInitTools enforces mode isolation on stream-json init tools", () => {
  assert.doesNotThrow(() => {
    assertAntigravityInitTools(["read_file", "run_command"], "default");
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
    (err: unknown) => err instanceof Error && err.message.includes("zero codemap tools"),
  );
  assert.doesNotThrow(() => {
    assertAntigravityInitTools(["read_file", "mcp_ast-codemap_repo_map"], "codemap");
  });
});

void test("sanitizeHostPaths strips absolute corpus and home paths from benchmark answers", () => {
  const home = ["", "Users", "dev"].join("/");
  const corpus = `${home}/ast-codemap/target/bench/react`;
  const input = `See [Pipeline.ts](file://${corpus}/src/Pipeline.ts) in ${corpus}`;
  const output = sanitizeHostPaths(input, [
    { prefix: `file://${corpus}/`, replacement: "" },
    { prefix: `${corpus}/`, replacement: "" },
    { prefix: corpus, replacement: "." },
    { prefix: home, replacement: "~" },
  ]);
  assert.equal(output, "See [Pipeline.ts](src/Pipeline.ts) in .");
});
