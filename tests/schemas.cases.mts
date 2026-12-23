import { deepStrictEqual, equal, ok } from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  existsSync,
  globSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { BUILTIN_TOOL_NAMES, HOOK_EVENTS } from "@anthropic-ai/claude-agent-sdk";
import { parse } from "smol-toml";
import type { ClaudePluginHooksManifest } from "../docs/_generated/types/claude-plugin-hooks.schema.ts";
import type { CodexPluginHooksManifest } from "../docs/_generated/types/codex-plugin-hooks.schema.ts";
import {
  ajvDraft07,
  ajv2020,
  validateAntigravityEditFileArgs,
  validateAntigravityHooksManifest,
  validateAntigravityPostInvocationInput,
  validateAntigravityPostInvocationOutput,
  validateAntigravityPostToolUseInput,
  validateAntigravityPostToolUseOutput,
  validateAntigravityWriteFileArgs,
  validateBashToolResponse,
  validateCargoMetadata,
  validateCargoLock,
  validateNpmPackageManifest,
} from "../schema-validation.mts";
import codexTools from "../schemas/codex-tools.schema.json" with { type: "json" };
import claudeHooks from "../schemas/manifests/claude-plugin-hooks.schema.json" with { type: "json" };
import claudeResponse from "../schemas/manifests/claude-sync-hook-output.schema.json" with { type: "json" };
import codexHooks from "../schemas/manifests/codex-plugin-hooks.schema.json" with { type: "json" };
import config from "../docs/_generated/config.schema.json" with { type: "json" };

const validateClaude = ajvDraft07.compile<ClaudePluginHooksManifest>(claudeHooks);
const validateCodex = ajvDraft07.compile<CodexPluginHooksManifest>(codexHooks);
const binary = resolve("node_modules/.bin/oxcgen");

function readJson(path: string): unknown {
  return JSON.parse(readFileSync(path, "utf8"));
}

void test("npm lock, installed package and Apple Silicon executable agree", () => {
  const root = readJson("package.json");
  ok(validateNpmPackageManifest(root));
  const pin = root.devDependencies?.["oxcgen"];
  equal(pin, "0.7.5");
  for (const mode of [["--package-lock-only"], []]) {
    const tree = execFileSync("npm", [
      "ls",
      "--offline",
      ...mode,
      "--all",
      "--json",
      "oxcgen",
      "oxcgen-darwin-arm64",
    ]);
    const versions = execFileSync(
      "jq",
      ["-er", '.dependencies.oxcgen | .version, .dependencies["oxcgen-darwin-arm64"].version'],
      { input: tree, encoding: "utf8" },
    );
    equal(versions, `${pin}\n${pin}\n`);
  }
  equal(
    execFileSync(binary, ["--version"], { encoding: "utf8" }).trim(),
    `oxcgen ${pin} (native-rust)`,
  );
});

void test("Codex uses one Oxcgen registration and rejects a missing native verifier from nested directories", () => {
  const settings = parse(readFileSync(".codex/config.toml", "utf8"));
  const plugins = settings["plugins"];
  ok(plugins && typeof plugins === "object" && "oxcgen@oxcgen" in plugins);
  const plugin = plugins["oxcgen@oxcgen"];
  ok(plugin && typeof plugin === "object" && "enabled" in plugin && plugin["enabled"] === true);
  const servers = settings["mcp_servers"];
  if (servers !== undefined) ok(servers && typeof servers === "object" && !("oxcgen" in servers));
  equal(existsSync(".codex/hooks.json"), false);
  const packaged = resolve("node_modules/oxcgen/codex/oxcgen");
  const bindings = readJson(join(packaged, "hooks/hooks.json"));
  ok(validateCodex(bindings), ajvDraft07.errorsText(validateCodex.errors));
  const root = mkdtempSync(join(tmpdir(), "codemap-nested-"));
  try {
    const cwd = join(root, "project/nested");
    mkdirSync(cwd, { recursive: true });
    symlinkSync(resolve(".oxlintrc.json"), join(root, "project/.oxlintrc.json"));
    symlinkSync(join(packaged, "run-oxcgen.sh"), join(root, "run-oxcgen.sh"));
    for (const groups of [bindings.hooks.PreToolUse, bindings.hooks.PostToolUse]) {
      ok(groups?.length);
      for (const group of groups) {
        ok(group.hooks?.length);
        for (const entry of group.hooks) {
          equal(entry.type, "command");
          equal(entry.onFailure, "block");
          equal(entry.command, '"${PLUGIN_ROOT}/run-oxcgen.sh" verify --hook');
          const result = spawnSync("/bin/sh", ["-c", entry.command], {
            cwd,
            input: "",
            encoding: "utf8",
            timeout: 5000,
            env: { HOME: root, PLUGIN_ROOT: root, PATH: "/usr/bin:/bin" },
          });
          if (result.error) throw result.error;
          equal(result.status, 127, result.stderr);
          ok(result.stderr.includes("native binary not found"));
        }
      }
    }
  } finally {
    rmSync(root, { recursive: true });
  }
});

void test("Codex patch and shell commands are strings; delegation accepts tagged input", () => {
  const command = ajvDraft07.compile({
    ...codexTools,
    $ref: "#/definitions/CodexCommandToolInput",
  });
  for (const value of ["*** Begin Patch\n*** End Patch\n", "pwd"]) ok(command({ command: value }));
  for (const value of [{}, { command: 42 }, { command: null }, { command: ["pwd"] }])
    equal(command(value), false);
  const delegate = ajvDraft07.compile({
    ...codexTools,
    $ref: "#/definitions/CodexSpawnAgentToolInput",
  });
  ok(delegate({ items: [{ type: "text", text: "Read src/lib.rs" }] }));
  equal(delegate({ items: [{ text: "missing tag" }] }), false);
});

void test("Hermes forwards the same host turn on both callbacks without importing the plugin", () => {
  const output = execFileSync(
    "python3",
    [
      "-I",
      "-c",
      `import ast, sys
module = ast.parse(sys.stdin.read())
register = next(n for n in module.body if isinstance(n, ast.FunctionDef) and n.name == 'register')
expected = ast.parse("str(kwargs.get('turn_id') or '')", mode='eval').body
for callback in register.body:
    if isinstance(callback, ast.FunctionDef) and callback.name in ('_pre_tool_call', '_transform_tool_result'):
        for item in ast.walk(callback):
            if isinstance(item, ast.AnnAssign) and isinstance(item.target, ast.Name) and item.target.id == 'payload':
                for key, value in zip(item.value.keys, item.value.values, strict=True):
                    if isinstance(key, ast.Constant) and key.value == 'turn_id' and ast.dump(value) == ast.dump(expected):
                        print(callback.name)`,
    ],
    { input: readFileSync("hermes/ast-codemap/__init__.py"), encoding: "utf8" },
  );
  deepStrictEqual(output.trim().split("\n").toSorted(), [
    "_pre_tool_call",
    "_transform_tool_result",
  ]);
  const schema = readJson("schemas/hermes-hooks.schema.json");
  ok(schema && typeof schema === "object");
  const validate = ajvDraft07.compile({ ...schema, $ref: "#/definitions/HermesPreToolCallInput" });
  ok(validate({ cwd: "/repo", tool_name: "patch", args: {}, turn_id: "T" }));
  equal(validate({ cwd: "/repo", tool_name: "patch", args: {}, turn_id: 2 }), false);
});

void test("Antigravity validates both edit shapes, batch delegation, and request and response fields", () => {
  const file = { Path: "src/a.ts" };
  const edit = { Target: "a", Replacement: "b" };
  const batch = { ...file, Edits: [edit, { Target: "c", Replacement: "d" }] };
  ok(validateAntigravityEditFileArgs({ ...file, ...edit }));
  ok(validateAntigravityEditFileArgs(batch));
  equal(validateAntigravityEditFileArgs(edit), false);
  ok(validateAntigravityWriteFileArgs({ ...file, Content: "x" }));
  equal(validateAntigravityWriteFileArgs({ Content: "x" }), false);
  const agent = { TypeName: "research", Role: "Reviewer", Prompt: "Read src/a.ts" };
  const command = { CommandLine: "pwd" };
  const call = { ServerName: "local", ToolName: "list", Arguments: {} };
  const pre = { cwd: "/repo", conversationId: "C", rootConversationId: "C" };
  const invocation = { ...pre, initialNumSteps: 0, invocationNum: 0 };
  const fixtures: [string, unknown, unknown][] = [
    ["RunCommandArgs", command, {}],
    ["CallMcpToolArgs", call, { ServerName: "local" }],
    ["InvokeSubagentArgs", { Subagents: [agent] }, agent],
    [
      "PreToolUseInput",
      {
        ...pre,
        hookEventName: "PreToolUse",
        stepIdx: 0,
        toolCall: { id: "T", name: "run_command", args: command },
      },
      pre,
    ],
    [
      "PreInvocationInput",
      { ...invocation, hookEventName: "PreInvocation", lastUserInput: "Read src/a.ts" },
      pre,
    ],
    ["PreInvocationOutput", {}, { terminationBehavior: "force_continue" }],
    [
      "PreInvocationOutput",
      {
        injectSteps: [{ systemMessage: { systemMessage: "note" } }],
        terminationBehavior: "terminate",
      },
      { additionalContext: "invalid" },
    ],
    [
      "PreToolUseOutput",
      {
        decision: "deny",
        reason: "boundary",
        permissionOverrides: ["read_file(/repo/src/a.ts)"],
        overwrite: command,
      },
      { decision: "block" },
    ],
    [
      "PreToolUseOutput",
      { decision: "allow" },
      { decision: "allow", additionalContext: "invalid" },
    ],
    ["PreToolUseOutput", { decision: "auto_approve" }, { decision: "unknown" }],
    ["PreToolUseOutput", { decision: "deny_unless_prior_grant" }, { decision: false }],
  ];
  for (const [name, accepted, rejected] of fixtures) {
    const validate = ajvDraft07.compile({
      $ref: `antigravity-hooks#/definitions/Antigravity${name}`,
    });
    ok(validate(accepted), name);
    equal(validate(rejected), false, name);
  }
  ok(
    validateAntigravityPostToolUseInput({
      ...pre,
      hookEventName: "PostToolUse",
      stepIdx: 3,
      result: "ok",
      toolCall: { id: "T", name: "edit_file", args: batch },
    }),
  );
  ok(validateAntigravityPostInvocationInput({ ...invocation, hookEventName: "PostInvocation" }));
  ok(
    validateAntigravityPostInvocationOutput({
      injectSteps: [
        { systemMessage: { systemMessage: "note", metadata: { source: "codemap" } } },
        { userMessage: "note" },
        { errorMessage: { userMessage: "blocked" } },
      ],
    }),
  );
  equal(validateAntigravityPostInvocationOutput({ injectSteps: [{}] }), false);
  ok(validateAntigravityPostToolUseOutput({}));
  ok(validateAntigravityPostToolUseOutput({ overwriteResult: "ok" }));
  equal(validateAntigravityPostToolUseOutput({ additionalContext: "invalid" }), false);
});

void test("plugin manifests satisfy host schemas and reference supported SDK events and tools", () => {
  const claude = readJson("claude/ast-codemap/hooks/hooks.json");
  const codex = readJson("codex/ast-codemap/hooks/hooks.json");
  ok(validateClaude(claude), ajvDraft07.errorsText(validateClaude.errors));
  ok(validateCodex(codex), ajvDraft07.errorsText(validateCodex.errors));
  for (const hooks of [claude.hooks, codex.hooks]) {
    for (const event of ["Stop", "SubagentStop"]) equal(Object.hasOwn(hooks, event), false);
  }
  for (const [event, groups] of Object.entries(claude.hooks)) {
    ok(
      HOOK_EVENTS.some((known) => known === event),
      event,
    );
    for (const group of groups) {
      if (group.matcher && group.matcher !== "^mcp__(?!plugin_ast-codemap_ast-codemap__).*$") {
        for (const name of group.matcher.split("|")) {
          if (event === "ConfigChange")
            ok(["project_settings", "local_settings", "user_settings"].includes(name), name);
          else ok(name === "REPL" || BUILTIN_TOOL_NAMES.some((tool) => tool === name), name);
        }
      }
      if (
        [
          "SessionStart",
          "FileChanged",
          "SessionEnd",
          "PreCompact",
          "PostCompact",
          "TaskCompleted",
          "TeammateIdle",
        ].includes(event)
      ) {
        for (const entry of group.hooks) equal(Object.hasOwn(entry, "onFailure"), false, event);
      }
    }
  }
  for (const [event, groups] of Object.entries(codex.hooks)) {
    for (const group of groups) {
      if (event === "PreToolUse" || event === "PostToolUse")
        ok(
          ["apply_patch", "Bash", "^mcp__.*$"].includes(group.matcher ?? "") ||
            (event === "PreToolUse" && group.matcher === "spawn_agent"),
        );
      else
        for (const entry of group.hooks ?? [])
          if (entry.type === "command") equal(entry.onFailure, undefined, event);
    }
  }
  for (const validate of [validateClaude, validateCodex]) {
    equal(validate({}), false);
    for (const handler of [
      { type: "command" },
      { type: "command", command: "x", onFailure: "bogus" },
    ]) {
      equal(validate({ hooks: { PostToolUse: [{ hooks: [handler] }] } }), false);
    }
  }
  equal(
    validateClaude({
      hooks: { PostToolUse: [{ hooks: [{ type: "command", command: "x", unknownKey: 1 }] }] },
    }),
    false,
  );
  equal(
    validateCodex({
      hooks: { PostToolUse: [{ hooks: [{ type: "command", command: "x", timeout: -5 }] }] },
    }),
    false,
  );
  const response = ajvDraft07.compile(claudeResponse);
  ok(response({ hookSpecificOutput: { hookEventName: "PostToolUse", additionalContext: "ok" } }));
  equal(response({ unknownKey: 1 }), false);
  equal(response({ hookSpecificOutput: { hookEventName: "PostToolUse", unknownKey: 1 } }), false);
});

void test("Antigravity registrations reject legacy keys and unsupported post-tool fields", () => {
  for (const path of [".agents/hooks.json", "antigravity/ast-codemap/hooks.json"]) {
    const hooks = readJson(path);
    ok(validateAntigravityHooksManifest(hooks), path);
    const specs = Object.values(hooks);
    ok(specs.some((s) => s.PostToolUse?.length));
    ok(specs.some((s) => s.PostInvocation?.length));
    ok(specs.every((s) => !Object.hasOwn(s, "Stop")));
  }
  for (const command of [
    { type: "command" },
    { type: "command", command: "./x", unknownKey: 1 },
    { type: "command", command: "./x", onFailure: "block" },
  ]) {
    equal(validateAntigravityHooksManifest({ bad: { PostInvocation: [command] } }), false);
  }
  const retired = new Set([
    "view_file",
    "write_to_file",
    "replace_file_content",
    "ephemeralMessage",
    "display_name",
    "suggested_prompts",
    "onFailure",
    "httpUrl",
    "sseUrl",
  ]);
  for (const path of [
    ".agents/hooks.json",
    "antigravity/ast-codemap/hooks.json",
    "antigravity/ast-codemap/plugin.json",
    "antigravity/ast-codemap/mcp_config.json",
  ]) {
    JSON.parse(readFileSync(path, "utf8"), (key, value: unknown) => {
      ok(!retired.has(key) && !key.includes(".agent/"), `${path}: ${key}`);
      if (typeof value === "string")
        ok(!retired.has(value) && !value.includes(".agent/"), `${path}: ${key}`);
      return value;
    });
  }
  for (const path of ["antigravity/ast-codemap/rules/AGENTS.md", "skills/ast-codemap/SKILL.md"]) {
    const source = readFileSync(path, "utf8");
    equal(source.includes(".agent/"), false, path);
    for (const key of retired) equal(source.includes(`"${key}"`), false, `${path}: ${key}`);
  }
});

function checkSchema(node: unknown, path: string) {
  if (!node || typeof node !== "object") return;
  if (
    "type" in node &&
    node.type === "object" &&
    "properties" in node &&
    node.properties &&
    typeof node.properties === "object" &&
    Object.keys(node.properties).length === 0
  ) {
    ok(
      [
        "$ref",
        "anyOf",
        "oneOf",
        "allOf",
        "const",
        "additionalProperties",
        "patternProperties",
      ].some((k) => Object.hasOwn(node, k)),
      `Degenerate object: ${path}`,
    );
  }
  for (const [key, child] of Object.entries(node))
    if (key !== "examples" && key !== "default") checkSchema(child, `${path}.${key}`);
}

void test("JSON Schema object declarations have constraints or explicit openness", () => {
  for (const pattern of ["schemas/**/*.schema.json", "docs/_generated/**/*.schema.json"]) {
    const files = globSync(pattern);
    ok(files.length, pattern);
    for (const path of files) checkSchema(readJson(path), path);
  }
});

void test("Cargo, Oxcgen and the npm manifest satisfy their real report contracts", () => {
  const raw: unknown = JSON.parse(
    execFileSync(
      "cargo",
      ["metadata", "--offline", "--locked", "--no-deps", "--format-version", "1"],
      { encoding: "utf8" },
    ),
  );
  ok(validateCargoMetadata(raw), ajvDraft07.errorsText(validateCargoMetadata.errors));
  const lock = parse(readFileSync("Cargo.lock", "utf8"));
  ok(validateCargoLock(lock));
  ok(lock.package.some((p) => p.name === "rmcp" && p.version.length > 0));
  const report: unknown = JSON.parse(
    execFileSync(binary, ["inspect", "components/scripts/measurements.ts"], {
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    }),
  );
  const schema = readJson("schemas/manifests/oxcgen-inspect.schema.json");
  ok(schema && typeof schema === "object");
  const validate = ajvDraft07.compile(schema);
  ok(validate(report), ajvDraft07.errorsText(validate.errors));
  ok(validateNpmPackageManifest(readJson("package.json")));
});

void test("third-party fixtures conform to the recorded report and manifest contracts", () => {
  ok(validateBashToolResponse({ bashEditDiff: { changedFiles: ["src/lib.rs"] } }));
  const samples = new Map<string, unknown>([
    [
      "reports/agy-plugin-list",
      [
        {
          name: "ast-codemap",
          enabled: true,
          version: "0.4.0",
          source: "antigravity",
          path: "/plugins/ast-codemap",
          skills: ["ast-codemap"],
          mcpServers: ["ast-codemap"],
          hooks: ["ast-codemap-session"],
        },
      ],
    ],
    [
      "reports/claude-plugin-list",
      [
        {
          id: "ast-codemap@codemap",
          version: "0.4.0",
          scope: "user",
          enabled: true,
          installPath: "/plugins/ast-codemap",
        },
      ],
    ],
    [
      "reports/agy-stream-event",
      {
        event: "init",
        conversation_id: "c1",
        init: { cwd: "/repo", tools: ["read_file"], permission_mode: "default" },
      },
    ],
    [
      "reports/go-list-package",
      { ImportPath: "example.com/pkg", Dir: "/repo/pkg", Imports: ["fmt"] },
    ],
    ["reports/ruff-graph", { "pkg/a.py": ["pkg/b.py"] }],
    [
      "manifests/codex-marketplace-list",
      {
        marketplaces: [
          {
            name: "oxcgen",
            root: "/projects/oxcgen",
            marketplaceSource: { sourceType: "local", source: "/projects/oxcgen" },
          },
          {
            name: "custom",
            root: "/projects/custom",
            marketplaceSource: { sourceType: "custom", source: "https://example.com/custom" },
          },
        ],
      },
    ],
    ["manifests/glama-server", readJson("glama.json")],
    [
      "manifests/hyperfine-export",
      {
        schema_version: 2,
        metadata: {
          hyperfine_version: "2.0.0",
          start_time: "2026-12-14T00:00:00Z",
          platform: { os: "Darwin", architecture: "arm64" },
        },
        primary_metric: "time_wall_clock",
        results: [
          {
            command: "codemap index",
            summary: {
              time_wall_clock: {
                unit: "second",
                count: 5,
                mean: 0.1,
                stddev: 0.01,
                median: 0.1,
                min: 0.09,
                max: 0.12,
              },
              memory_peak_resident: {
                unit: "byte",
                count: 1,
                mean: 1000,
                stddev: null,
                median: 1000,
                min: 1000,
                max: 1000,
              },
              cpu_cycles: {
                count: 1,
                mean: 5000,
                stddev: null,
                median: 5000,
                min: 5000,
                max: 5000,
              },
            },
          },
        ],
      },
    ],
    [
      "manifests/hermes-usage",
      {
        estimated_cost_usd: null,
        cost_status: "unknown",
        cost_source: "none",
        input_tokens: 100,
        output_tokens: 50,
        cache_read_tokens: 20,
        cache_write_tokens: 0,
        reasoning_tokens: 10,
        total_tokens: 180,
        api_calls: 2,
        model: "sample",
        provider: "sample",
        session_id: "s1",
        completed: true,
        partial: false,
        interrupted: false,
        turn_exit_reason: "stop",
        failed: false,
        service_tier: null,
        failure: "none",
      },
    ],
  ]);
  for (const [name, input] of samples) {
    const schema = readJson(`schemas/${name}.schema.json`);
    ok(schema && typeof schema === "object");
    const validate = ajvDraft07.compile(schema);
    ok(validate(input), `${name}: ${ajvDraft07.errorsText(validate.errors)}`);
    equal(validate(null), false, name);
  }
});

void test("configuration rejects invalid iteration, tolerance and coupling values", () => {
  const validate = ajv2020.compile(config);
  ok(
    validate({
      pagerank: { alpha: 0.85, max_iter: 100, tol: 1e-6 },
      coupling: { min_coupling: 30, max_coupling: 100 },
    }),
  );
  for (const pagerank of [{ alpha: 0 }, { alpha: 1 }, { max_iter: 0 }, { tol: 0 }])
    equal(validate({ pagerank }), false);
  for (const coupling of [{ min_coupling: 101 }, { max_coupling: 101 }])
    equal(validate({ coupling }), false);
});

void test("installed tsrs validates the project and rejects a non-boolean strict option", () => {
  for (const keyword of [
    "allowComments",
    "allowTrailingCommas",
    "markdownDescription",
    "enumDescriptions",
    "deprecationMessage",
  ])
    ajvDraft07.addKeyword(keyword);
  const schema = readJson("node_modules/tsrs/schemas/tsconfig.schema.json");
  ok(schema && typeof schema === "object");
  const validate = ajvDraft07.compile(schema);
  ok(validate(readJson("tsconfig.json")), ajvDraft07.errorsText(validate.errors));
  equal(validate({ compilerOptions: { strict: "yes" } }), false);
});

void test("report schemas are classified and all third-party projections are documented", () => {
  const internal = [
    "corpus-oracle",
    "differential-sync",
    "headless-agent-benchmarks",
    "marketing-manifest",
    "networkx-pagerank",
    "og-manifest",
    "oracle-measurements",
    "release-stamp",
    "resources",
    "visual-widgets",
  ];
  const thirdParty = [
    "agy-plugin-list",
    "agy-stream-event",
    "cargo-lock",
    "cargo-metadata",
    "claude-bash-response",
    "claude-eval-case",
    "claude-eval-results",
    "claude-plugin-list",
    "go-list-package",
    "npm-package-manifest",
    "ruff-graph",
  ];
  const files = globSync("*.schema.json", { cwd: "schemas/reports" });
  deepStrictEqual(
    files.toSorted(),
    [...internal, ...thirdParty].map((name) => `${name}.schema.json`).toSorted(),
  );
  const compatibility = readFileSync("docs/upstream-compatibility.mdx", "utf8");
  deepStrictEqual(
    thirdParty.filter((name) => !compatibility.includes(`${name}.schema.json`)),
    [],
  );
});
