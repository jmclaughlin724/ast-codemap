import { execFileSync, spawnSync } from "node:child_process";
import {
  cpSync,
  existsSync,
  globSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { strictEqual } from "node:assert/strict";
import { BUILTIN_TOOL_NAMES, HOOK_EVENTS } from "@anthropic-ai/claude-agent-sdk";
import { parse } from "smol-toml";
import codexToolSchema from "../schemas/codex-tools.schema.json" with { type: "json" };
import YAML from "yaml";
import { REPO_ROOT, asRecord, readDocVariables } from "./generated-inputs.mts";
import {
  buildAntigravityHooksManifest,
  buildClaudeHooksManifest,
  buildCodexHooksManifest,
} from "./generate-plugin-hooks.mts";
import {
  ajvDraft07,
  validateAgyPluginList,
  validateAgyStreamEvent,
  validateAntigravityCallMcpToolArgs,
  validateAntigravityEditFileArgs,
  validateAntigravityHooksManifest,
  validateAntigravityInvokeSubagentArgs,
  validateAntigravityPostInvocationInput,
  validateAntigravityPostInvocationOutput,
  validateAntigravityPostToolUseInput,
  validateAntigravityPostToolUseOutput,
  validateAntigravityPreInvocationInput,
  validateAntigravityPreInvocationOutput,
  validateAntigravityPreToolUseInput,
  validateAntigravityPreToolUseOutput,
  validateAntigravityRunCommandArgs,
  validateAntigravityWriteFileArgs,
  validateBashToolResponse,
  validateCargoLock,
  validateCargoMetadata,
  validateClaudeEvalCase,
  validateClaudeEvalResults,
  validateClaudePluginHooks,
  validateClaudePluginList,
  validateCodexMarketplaceList,
  validateCodemapConfig,
  validateCodexPluginHooks,
  validateGlamaServer,
  validateGoListPackage,
  validateHermesUsage,
  validateHyperfineExport,
  validateNpmPackageManifest,
  validateOxcgenInspectReport,
  validateRuffGraph,
  validateSyncHookOutput,
  validateTsrsTsconfig,
} from "./validators.mts";

void test("the npm lock and installed Oxcgen verify the same Apple Silicon release", () => {
  const manifest: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "package.json"), "utf8"));
  if (!validateNpmPackageManifest(manifest))
    throw new Error(JSON.stringify(validateNpmPackageManifest.errors));
  const version = manifest.devDependencies?.["oxcgen"];
  strictEqual(version, "0.7.5");
  for (const option of [["--package-lock-only"], []]) {
    const tree = execFileSync(
      "npm",
      ["ls", ...option, "--all", "--json", "oxcgen", "oxcgen-darwin-arm64"],
      {
        cwd: REPO_ROOT,
        encoding: "utf8",
      },
    );
    const versions = execFileSync(
      "jq",
      ["-er", '.dependencies.oxcgen | .version, .dependencies["oxcgen-darwin-arm64"].version'],
      { input: tree, encoding: "utf8" },
    );
    strictEqual(versions, `${version}\n${version}\n`, tree);
  }
  const reported = execFileSync(join(REPO_ROOT, "node_modules/.bin/oxcgen"), ["--version"], {
    encoding: "utf8",
  });
  strictEqual(reported.trim(), `oxcgen ${version} (native-rust)`);
});

void test("Codex patch and shell payloads require the same string command", () => {
  const validate = ajvDraft07.compile({
    ...codexToolSchema,
    $ref: "#/definitions/CodexCommandToolInput",
  });
  for (const command of ["*** Begin Patch\n*** End Patch\n", "pwd"])
    strictEqual(validate({ command }), true);
  for (const invalid of [{}, { command: 42 }, { command: null }, { command: ["pwd"] }])
    strictEqual(validate(invalid), false);
});

void test("Hermes forwards the host turn on both sides of the call", () => {
  const payloads = execFileSync(
    "python3",
    [
      "-c",
      [
        "import ast, sys",
        "tree = ast.parse(sys.stdin.read())",
        "register = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == 'register')",
        "for callback in register.body:",
        "    if not isinstance(callback, ast.FunctionDef) or callback.name not in ('_pre_tool_call', '_transform_tool_result'):",
        "        continue",
        "    for statement in ast.walk(callback):",
        "        if isinstance(statement, ast.AnnAssign) and isinstance(statement.target, ast.Name) and statement.target.id == 'payload':",
        "            for key, value in zip(statement.value.keys, statement.value.values, strict=True):",
        "                if isinstance(key, ast.Constant) and key.value == 'turn_id':",
        "                    print(callback.name, ast.unparse(value))",
      ].join("\n"),
    ],
    { input: readFileSync(join(REPO_ROOT, "hermes/ast-codemap/__init__.py")), encoding: "utf8" },
  );
  strictEqual(
    payloads.trim(),
    "_pre_tool_call str(kwargs.get('turn_id') or '')\n_transform_tool_result str(kwargs.get('turn_id') or '')",
  );
});

void test("Codex uses one Oxcgen plugin and its verifier refuses a missing executable from a nested directory", () => {
  const project = parse(readFileSync(join(REPO_ROOT, ".codex/config.toml"), "utf8"));
  const plugins = asRecord(project["plugins"]);
  strictEqual(asRecord(plugins?.get("oxcgen@oxcgen"))?.get("enabled"), true);
  strictEqual(asRecord(project["mcp_servers"])?.has("oxcgen") ?? false, false);
  const plugin = join(REPO_ROOT, "node_modules/oxcgen/codex/oxcgen");
  const manifest: unknown = JSON.parse(readFileSync(join(plugin, "hooks/hooks.json"), "utf8"));
  if (!validateCodexPluginHooks(manifest))
    throw new Error(ajvDraft07.errorsText(validateCodexPluginHooks.errors));
  const root = mkdtempSync(join(tmpdir(), "codemap-codex-"));
  try {
    const cwd = join(root, "project", "nested");
    mkdirSync(cwd, { recursive: true });
    cpSync(join(REPO_ROOT, ".oxlintrc.json"), join(root, "project/.oxlintrc.json"));
    cpSync(join(plugin, "run-oxcgen.sh"), join(root, "run-oxcgen.sh"));
    for (const groups of [manifest.hooks.PreToolUse, manifest.hooks.PostToolUse]) {
      if (!groups?.length) throw new Error("missing verification hooks");
      for (const group of groups) {
        if (!group.hooks?.length) throw new Error("empty verification hook");
        for (const entry of group.hooks) {
          if (entry.type !== "command") throw new Error("expected a native verifier command");
          strictEqual(entry.onFailure, "block");
          const result = spawnSync("/bin/sh", ["-c", entry.command], {
            cwd,
            env: { PLUGIN_ROOT: root, HOME: root, PATH: "/usr/bin:/bin" },
            encoding: "utf8",
            input: "",
          });
          strictEqual(result.status, 127, result.stderr);
          strictEqual(result.stderr.includes("native binary not found"), true);
        }
      }
    }
    strictEqual(existsSync(join(REPO_ROOT, ".codex/hooks.json")), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

function collectDegenerateObjects(node: unknown, path: string, issues: string[]): void {
  if (Array.isArray(node)) {
    for (let i = 0; i < node.length; i += 1) {
      collectDegenerateObjects(node[i], `${path}[${String(i)}]`, issues);
    }
    return;
  }
  const fields = asRecord(node);
  if (fields === undefined) {
    return;
  }
  const hasCombinator =
    fields.has("$ref") ||
    fields.has("anyOf") ||
    fields.has("oneOf") ||
    fields.has("allOf") ||
    fields.has("const");
  const properties = asRecord(fields.get("properties"));
  if (
    fields.get("type") === "object" &&
    !hasCombinator &&
    properties !== undefined &&
    properties.size === 0 &&
    !fields.has("additionalProperties") &&
    !fields.has("patternProperties")
  ) {
    issues.push(`${path}: degenerate empty-object schema without additionalProperties`);
  }
  for (const [key, child] of fields) {
    if (key === "examples" || key === "default") {
      continue;
    }
    collectDegenerateObjects(child, `${path}.${key}`, issues);
  }
}

await test("no tracked JSON Schema contains a degenerate empty-object schema", () => {
  const files = [
    ...globSync("schemas/**/*.schema.json", { cwd: REPO_ROOT }),
    ...globSync("docs/_generated/**/*.schema.json", { cwd: REPO_ROOT }),
  ].toSorted();
  strictEqual(files.length > 0, true);
  const issues: string[] = [];
  for (const rel of files) {
    const parsed: unknown = JSON.parse(readFileSync(join(REPO_ROOT, rel), "utf8"));
    collectDegenerateObjects(parsed, rel, issues);
  }
  strictEqual(issues.join("\n"), "");
});

await test("Antigravity edit_file schema accepts both single-edit and multi-edit payloads", () => {
  strictEqual(
    validateAntigravityEditFileArgs({ Path: "src/a.ts", Target: "x", Replacement: "y" }),
    true,
  );
  strictEqual(
    validateAntigravityEditFileArgs({
      Path: "src/a.ts",
      Edits: [
        { Target: "a", Replacement: "b" },
        { Target: "c", Replacement: "d" },
      ],
    }),
    true,
  );
  strictEqual(validateAntigravityEditFileArgs({ Target: "x", Replacement: "y" }), false);
  strictEqual(
    validateAntigravityPostToolUseInput({
      hookEventName: "PostToolUse",
      cwd: "/repo",
      conversationId: "conv-1",
      rootConversationId: "conv-1",
      stepIdx: 3,
      result: "ok",
      toolCall: {
        id: "call_1",
        name: "edit_file",
        args: { Path: "src/a.ts", Edits: [{ Target: "a", Replacement: "b" }] },
      },
    }),
    true,
  );
  strictEqual(
    validateAntigravityPostInvocationInput({
      hookEventName: "PostInvocation",
      cwd: "/repo",
      invocationNum: 1,
      initialNumSteps: 2,
      conversationId: "conv-1",
      rootConversationId: "conv-1",
    }),
    true,
  );
  strictEqual(
    validateAntigravityPostInvocationOutput({
      injectSteps: [
        { systemMessage: { systemMessage: "codemap diagnostic", metadata: { source: "codemap" } } },
        { userMessage: "note" },
        { errorMessage: { userMessage: "blocked" } },
      ],
    }),
    true,
  );
  strictEqual(validateAntigravityPostInvocationOutput({ injectSteps: [{}] }), false);
  strictEqual(validateAntigravityPostToolUseOutput({}), true);
  strictEqual(validateAntigravityPostToolUseOutput({ overwriteResult: "ok" }), true);
  strictEqual(
    validateAntigravityPostToolUseOutput({ additionalContext: "rejected by protojson" }),
    false,
  );
  strictEqual(validateAntigravityWriteFileArgs({ Path: "src/a.ts", Content: "x" }), true);
  strictEqual(validateAntigravityWriteFileArgs({ Content: "x" }), false);
  strictEqual(validateAntigravityRunCommandArgs({ CommandLine: "echo x > src/a.ts" }), true);
  strictEqual(validateAntigravityRunCommandArgs({}), false);
  strictEqual(
    validateAntigravityCallMcpToolArgs({
      ServerName: "oxcgen_oxcgen",
      ToolName: "oxcgen_publish",
      Arguments: { artifacts: [{ path: "src/a.ts" }] },
    }),
    true,
  );
  strictEqual(validateAntigravityCallMcpToolArgs({ ServerName: "oxcgen_oxcgen" }), false);
  strictEqual(
    validateAntigravityInvokeSubagentArgs({
      TypeName: "research",
      Role: "Codebase Researcher",
      Prompt: "Inspect src/a.ts",
    }),
    true,
  );
  strictEqual(validateAntigravityInvokeSubagentArgs({ TypeName: "research" }), false);
  strictEqual(
    validateAntigravityPreToolUseInput({
      hookEventName: "PreToolUse",
      cwd: "/repo",
      conversationId: "conv-1",
      rootConversationId: "conv-1",
      stepIdx: 2,
      toolCall: {
        id: "call_pre",
        name: "run_command",
        args: { CommandLine: "echo x > src/a.ts" },
      },
    }),
    true,
  );
  strictEqual(validateAntigravityPreToolUseOutput({ decision: "allow" }), true);
  strictEqual(
    validateAntigravityPreToolUseOutput({
      decision: "deny",
      reason: "boundary violation",
      permissionOverrides: ["read_file(/repo/src/a.ts)"],
      overwrite: { CommandLine: "ls" },
    }),
    true,
  );
  strictEqual(validateAntigravityPreToolUseOutput({ decision: "auto_approve" }), true);
  strictEqual(validateAntigravityPreToolUseOutput({ decision: "deny_unless_prior_grant" }), true);
  strictEqual(validateAntigravityPreToolUseOutput({ decision: "block" }), false);
  strictEqual(
    validateAntigravityPreToolUseOutput({ decision: "allow", additionalContext: "invalid" }),
    false,
  );
  strictEqual(
    validateAntigravityPreInvocationInput({
      hookEventName: "PreInvocation",
      cwd: "/repo",
      invocationNum: 0,
      initialNumSteps: 0,
      conversationId: "conv-1",
      lastUserInput: "Refactor src/a.ts",
    }),
    true,
  );
  strictEqual(validateAntigravityPreInvocationOutput({}), true);
  strictEqual(
    validateAntigravityPreInvocationOutput({
      injectSteps: [{ systemMessage: { systemMessage: "codemap context" } }],
      terminationBehavior: "terminate",
    }),
    true,
  );
  strictEqual(
    validateAntigravityPreInvocationOutput({ terminationBehavior: "force_continue" }),
    false,
  );
  strictEqual(
    validateAntigravityPreInvocationOutput({ additionalContext: "rejected by protojson" }),
    false,
  );
  strictEqual(
    validateSyncHookOutput({
      hookSpecificOutput: { hookEventName: "PostToolUse", additionalContext: "ok" },
    }),
    true,
  );
  strictEqual(validateSyncHookOutput({ unknownKey: 1 }), false);
  strictEqual(
    validateSyncHookOutput({
      hookSpecificOutput: { hookEventName: "PostToolUse", unknownKey: 1 },
    }),
    false,
  );
});

await test("shipped plugin hooks.json manifests validate against upstream schemas and semantic policies", () => {
  const claudeRaw: unknown = JSON.parse(
    readFileSync(join(REPO_ROOT, "claude/ast-codemap/hooks/hooks.json"), "utf8"),
  );
  strictEqual(validateClaudePluginHooks(claudeRaw), true);
  strictEqual(JSON.stringify(claudeRaw), JSON.stringify(buildClaudeHooksManifest()));
  if (validateClaudePluginHooks(claudeRaw)) {
    for (const event of ["Stop", "SubagentStop"]) {
      strictEqual(
        Object.hasOwn(claudeRaw.hooks, event),
        false,
        `the Claude plugin must register no ${event} hook`,
      );
    }
    const claudeBlockEvents = new Set([
      "PreToolUse",
      "PreSkillShellCommand",
      "PostToolUse",
      "PostToolUseFailure",
      "ConfigChange",
    ]);
    const disallowedClaudeBlock = new Set([
      "SessionStart",
      "FileChanged",
      "SessionEnd",
      "PreCompact",
      "PostCompact",
      "TaskCompleted",
      "TeammateIdle",
    ]);
    const claudeExtraTools = new Set(["REPL"]);
    const claudeConfigSources = new Set(["project_settings", "local_settings", "user_settings"]);
    strictEqual(
      Object.hasOwn(claudeRaw.hooks, "UserPromptExpansion"),
      true,
      "the Claude plugin must register UserPromptExpansion",
    );
    for (const [event, groups] of Object.entries(claudeRaw.hooks)) {
      strictEqual(
        HOOK_EVENTS.some((known) => known === event),
        true,
        `unknown Claude hook event ${event}`,
      );
      for (const group of groups) {
        if (group.matcher !== undefined && !group.matcher.startsWith("^mcp__")) {
          if (event === "ConfigChange") {
            for (const src of group.matcher.split("|")) {
              strictEqual(
                claudeConfigSources.has(src),
                true,
                `unknown Claude ConfigChange source ${src}`,
              );
            }
          } else {
            for (const tool of group.matcher.split("|")) {
              strictEqual(
                BUILTIN_TOOL_NAMES.some((known) => known === tool) || claudeExtraTools.has(tool),
                true,
                `unknown Claude tool ${tool}`,
              );
            }
          }
        }
        for (const entry of group.hooks) {
          strictEqual(entry.type === "command" || entry.type === "mcp_tool", true);
          if (entry.type === "mcp_tool") {
            strictEqual(entry.server, "plugin:ast-codemap:ast-codemap");
            strictEqual(entry.tool, "hook_evaluate");
          }
          if (entry.type === "command" || entry.type === "mcp_tool") {
            if (claudeBlockEvents.has(event)) {
              strictEqual(
                entry.onFailure,
                "block",
                `${event} (${group.matcher ?? "*"}) must block on failure`,
              );
            }
            if (
              disallowedClaudeBlock.has(event) ||
              (entry.type === "command" && (entry.async === true || entry.asyncRewake === true))
            ) {
              strictEqual(entry.onFailure, undefined, `${event} must not set onFailure`);
            }
          }
        }
      }
    }
  }

  strictEqual(validateClaudePluginHooks({}), false);
  strictEqual(
    validateClaudePluginHooks({
      hooks: {
        PostToolUse: [{ hooks: [{ type: "command" }] }],
      },
    }),
    false,
  );
  strictEqual(
    validateClaudePluginHooks({
      hooks: {
        PostToolUse: [{ hooks: [{ type: "command", command: "x", onFailure: "bogus" }] }],
      },
    }),
    false,
  );
  strictEqual(
    validateClaudePluginHooks({
      hooks: {
        PostToolUse: [{ hooks: [{ type: "command", command: "x", unknownKey: 1 }] }],
      },
    }),
    false,
  );

  const codexSchemaRaw = readFileSync(
    join(REPO_ROOT, "schemas/manifests/codex-plugin-hooks.schema.json"),
    "utf8",
  );
  strictEqual(codexSchemaRaw.includes('"format": "uint"'), false);
  strictEqual(codexSchemaRaw.includes('"format": "uint64"'), false);
  const codexRaw: unknown = JSON.parse(
    readFileSync(join(REPO_ROOT, "codex/ast-codemap/hooks/hooks.json"), "utf8"),
  );
  strictEqual(validateCodexPluginHooks(codexRaw), true);
  strictEqual(JSON.stringify(codexRaw), JSON.stringify(buildCodexHooksManifest()));
  if (validateCodexPluginHooks(codexRaw)) {
    const codexPreExactTools = new Set(["apply_patch", "Bash", "spawn_agent"]);
    const codexPostExactTools = new Set(["apply_patch", "Bash"]);
    const codexPreMatchers = new Set(
      (codexRaw.hooks.PreToolUse ?? []).map((group) => group.matcher ?? ""),
    );
    for (const want of ["apply_patch", "Bash", "spawn_agent", "^mcp__.*$"]) {
      strictEqual(codexPreMatchers.has(want), true, `Codex PreToolUse missing ${want}`);
    }
    for (const group of codexRaw.hooks.PreToolUse ?? []) {
      const matcher = group.matcher ?? "";
      strictEqual(
        codexPreExactTools.has(matcher) || (matcher.startsWith("^") && matcher.endsWith("$")),
        true,
        `Codex PreToolUse matcher must be an exact tool literal or anchored regex, got ${matcher}`,
      );
      for (const entry of group.hooks ?? []) {
        strictEqual(entry.type, "command");
        if (entry.type === "command") {
          strictEqual(entry.onFailure, "block");
          strictEqual(entry.async ?? false, false);
        }
      }
    }
    for (const group of codexRaw.hooks.PostToolUse ?? []) {
      const matcher = group.matcher ?? "";
      strictEqual(
        codexPostExactTools.has(matcher) || (matcher.startsWith("^") && matcher.endsWith("$")),
        true,
        `Codex matcher must be an exact tool literal or anchored regex, got ${matcher}`,
      );
      for (const entry of group.hooks ?? []) {
        strictEqual(entry.type, "command");
        if (entry.type === "command") {
          strictEqual(entry.onFailure, "block");
          strictEqual(entry.async ?? false, false);
        }
      }
    }
    for (const groups of [
      codexRaw.hooks.UserPromptSubmit,
      codexRaw.hooks.SubagentStart,
      codexRaw.hooks.PreCompact,
      codexRaw.hooks.PostCompact,
    ]) {
      strictEqual((groups ?? []).length > 0, true);
      for (const group of groups ?? []) {
        for (const entry of group.hooks ?? []) {
          strictEqual(entry.type, "mcp_tool");
          if (entry.type === "mcp_tool") {
            strictEqual(entry.server, "ast-codemap");
            strictEqual(entry.tool, "hook_evaluate");
          }
        }
      }
    }
    strictEqual(codexRaw.hooks.Stop, undefined, "the Codex plugin must register no Stop hook");
    strictEqual(
      codexRaw.hooks.SubagentStop,
      undefined,
      "the Codex plugin must register no SubagentStop hook",
    );
    for (const groups of [
      codexRaw.hooks.SessionStart,
      codexRaw.hooks.UserPromptSubmit,
      codexRaw.hooks.SubagentStart,
      codexRaw.hooks.PreCompact,
      codexRaw.hooks.PostCompact,
      codexRaw.hooks.SessionEnd,
      codexRaw.hooks.PreModelRequest,
      codexRaw.hooks.PostModelRequest,
    ]) {
      for (const group of groups ?? []) {
        for (const entry of group.hooks ?? []) {
          if (entry.type === "command") {
            strictEqual(entry.onFailure, undefined);
          }
        }
      }
    }
  }

  strictEqual(validateCodexPluginHooks({}), false);
  strictEqual(
    validateCodexPluginHooks({
      hooks: {
        PostToolUse: [{ hooks: [{ type: "command" }] }],
      },
    }),
    false,
  );
  strictEqual(
    validateCodexPluginHooks({
      hooks: {
        PostToolUse: [{ hooks: [{ type: "command", command: "x", onFailure: "bogus" }] }],
      },
    }),
    false,
  );
  strictEqual(
    validateCodexPluginHooks({
      hooks: {
        PostToolUse: [{ hooks: [{ type: "command", command: "x", timeout: -5 }] }],
      },
    }),
    false,
  );

  const agyText = readFileSync(join(REPO_ROOT, "antigravity/ast-codemap/hooks.json"), "utf8");
  const agyRaw: unknown = JSON.parse(agyText);
  strictEqual(validateAntigravityHooksManifest(agyRaw), true);
  strictEqual(JSON.stringify(agyRaw), JSON.stringify(buildAntigravityHooksManifest()));
  if (validateAntigravityHooksManifest(agyRaw)) {
    const specs = Object.values(agyRaw);
    strictEqual(
      specs.some((spec) => (spec.SessionStart?.length ?? 0) > 0),
      true,
    );
    strictEqual(
      specs.some((spec) => (spec.PreInvocation?.length ?? 0) > 0),
      true,
    );
    strictEqual(
      specs.some((spec) => (spec.PreToolUse?.length ?? 0) > 0),
      true,
    );
    strictEqual(
      specs.some((spec) => (spec.PostToolUse?.length ?? 0) > 0),
      true,
    );
    strictEqual(
      specs.some((spec) => (spec.PostInvocation?.length ?? 0) > 0),
      true,
    );
    strictEqual(
      specs
        .flatMap((spec) => spec.PreToolUse ?? [])
        .some((group) => group.matcher === "invoke_subagent"),
      true,
      "the Antigravity plugin must register PreToolUse invoke_subagent",
    );
    strictEqual(
      specs.some((spec) => spec.Stop !== undefined),
      false,
      "the Antigravity plugin must register no Stop hook",
    );
  }
  strictEqual(
    readFileSync(join(REPO_ROOT, "schemas/hermes-hooks.schema.json"), "utf8").includes(
      "HermesPreToolCallInput",
    ),
    true,
  );
  strictEqual(
    readFileSync(join(REPO_ROOT, "schemas/codex-tools.schema.json"), "utf8").includes(
      "CodexSpawnAgentToolInput",
    ),
    true,
  );
  const repoAgyRaw: unknown = JSON.parse(
    readFileSync(join(REPO_ROOT, ".agents/hooks.json"), "utf8"),
  );
  strictEqual(validateAntigravityHooksManifest(repoAgyRaw), true);
  if (validateAntigravityHooksManifest(repoAgyRaw)) {
    const specs = Object.values(repoAgyRaw);
    strictEqual(
      specs.some((spec) => (spec.PostToolUse?.length ?? 0) > 0),
      true,
    );
    strictEqual(
      specs.some((spec) => (spec.PostInvocation?.length ?? 0) > 0),
      true,
    );
    strictEqual(
      specs.some((spec) => spec.Stop !== undefined),
      false,
      "this repository's Antigravity hooks must register no Stop hook",
    );
  }
  const agyFiles = [
    ".agents/hooks.json",
    "antigravity/ast-codemap/hooks.json",
    "antigravity/ast-codemap/plugin.json",
    "antigravity/ast-codemap/mcp_config.json",
    "antigravity/ast-codemap/rules/AGENTS.md",
  ];
  for (const rel of agyFiles) {
    const text = readFileSync(join(REPO_ROOT, rel), "utf8");
    for (const deprecated of [
      "view_file",
      "write_to_file",
      "replace_file_content",
      "ephemeralMessage",
      "display_name",
      "suggested_prompts",
      "onFailure",
      "httpUrl",
      "sseUrl",
    ]) {
      strictEqual(
        text.includes(`"${deprecated}"`),
        false,
        `${rel}: forbidden Antigravity key ${deprecated}`,
      );
    }
    strictEqual(text.includes(".agent/"), false, `${rel}: forbidden legacy .agent/ directory`);
  }
  const skillText = readFileSync(join(REPO_ROOT, "skills/ast-codemap/SKILL.md"), "utf8");
  strictEqual(skillText.includes(".agent/"), false, "SKILL.md: forbidden legacy .agent/ directory");

  strictEqual(
    validateAntigravityHooksManifest({
      bad: {
        SessionStart: [{ type: "command" }],
      },
    }),
    false,
  );
  strictEqual(
    validateAntigravityHooksManifest({
      bad: {
        PostInvocation: [{ type: "command", command: "./x", unknownKey: 1 }],
      },
    }),
    false,
  );
  strictEqual(
    validateAntigravityHooksManifest({
      bad: {
        PostInvocation: [{ type: "command", command: "./x", onFailure: "block" }],
      },
    }),
    false,
  );
});

await test("live cargo metadata output validates against CargoMetadata schema", () => {
  const raw = execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
    cwd: REPO_ROOT,
    encoding: "utf8",
  });
  const parsed: unknown = JSON.parse(raw);
  strictEqual(validateCargoMetadata(parsed), true);
});

await test("recorded third-party tool payloads validate against generated report schemas", () => {
  strictEqual(
    validateAgyPluginList([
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
    ]),
    true,
  );
  strictEqual(
    validateClaudePluginList([
      {
        id: "ast-codemap@codemap",
        version: "0.4.0",
        scope: "user",
        enabled: true,
        installPath: "/plugins/ast-codemap",
      },
    ]),
    true,
  );
  strictEqual(
    validateCodexMarketplaceList({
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
    }),
    true,
  );
  strictEqual(
    validateAgyStreamEvent({
      event: "init",
      conversation_id: "c1",
      init: { cwd: "/repo", tools: ["read_file"], permission_mode: "default" },
    }),
    true,
  );
  strictEqual(
    validateBashToolResponse({
      bashEditDiff: { changedFiles: ["src/lib.rs"] },
    }),
    true,
  );
  strictEqual(validateRuffGraph({ "pkg/a.py": ["pkg/b.py"] }), true);
  strictEqual(
    validateGoListPackage({
      ImportPath: "example.com/pkg",
      Dir: "/repo/pkg",
      Imports: ["fmt"],
    }),
    true,
  );
  strictEqual(
    validateHyperfineExport({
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
    }),
    true,
  );
  strictEqual(
    validateHermesUsage({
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
      model: "gpt-5",
      provider: "openai",
      session_id: "s1",
      completed: true,
      partial: false,
      interrupted: false,
      turn_exit_reason: "stop",
      failed: false,
      service_tier: null,
      failure: "none",
    }),
    true,
  );
  const glama: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "glama.json"), "utf8"));
  strictEqual(validateGlamaServer(glama), true);
  const pkgManifest: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "package.json"), "utf8"));
  strictEqual(validateNpmPackageManifest(pkgManifest), true);
  const cargoLock: unknown = parse(readFileSync(join(REPO_ROOT, "Cargo.lock"), "utf8"));
  strictEqual(validateCargoLock(cargoLock), true);
  const docVars = readDocVariables();
  strictEqual(docVars.claude_sdk_version.length > 0, true);
  strictEqual(docVars.ts_json_schema_generator_version.length > 0, true);
  strictEqual(docVars.rmcp_version.length > 0, true);
  const oxcgenOut = execFileSync("npx", ["oxcgen", "inspect", "scripts/measurement-lookups.ts"], {
    cwd: REPO_ROOT,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  const oxcgenParsed: unknown = JSON.parse(oxcgenOut);
  strictEqual(validateOxcgenInspectReport(oxcgenParsed), true);
});

await test("config.schema.json enforces pagerank and coupling numeric bounds", () => {
  strictEqual(
    validateCodemapConfig({
      pagerank: { alpha: 0.85, max_iter: 100, tol: 1e-6 },
      coupling: { min_coupling: 30, max_coupling: 100 },
    }),
    true,
  );
  strictEqual(validateCodemapConfig({ pagerank: { alpha: 0 } }), false);
  strictEqual(validateCodemapConfig({ pagerank: { alpha: 1 } }), false);
  strictEqual(validateCodemapConfig({ pagerank: { max_iter: 0 } }), false);
  strictEqual(validateCodemapConfig({ pagerank: { tol: 0 } }), false);
  strictEqual(validateCodemapConfig({ coupling: { min_coupling: 101 } }), false);
  strictEqual(validateCodemapConfig({ coupling: { max_coupling: 101 } }), false);
});

await test("tracked Claude plugin eval cases and results validate against generated schemas", () => {
  const caseFiles = globSync("claude/ast-codemap/evals/**/case.yaml", {
    cwd: REPO_ROOT,
  }).toSorted();
  strictEqual(caseFiles.length >= 7, true);
  for (const rel of caseFiles) {
    const parsed: unknown = YAML.parse(readFileSync(join(REPO_ROOT, rel), "utf8"));
    strictEqual(validateClaudeEvalCase(parsed), true, `${rel} failed ClaudeEvalCase schema`);
  }
  const resultsRaw: unknown = JSON.parse(
    readFileSync(join(REPO_ROOT, "evals/claude-plugin/results/latest.json"), "utf8"),
  );
  strictEqual(validateClaudeEvalResults(resultsRaw), true);
});

await test("every non-upstream third-party schema in schemas/reports/ is documented in docs/upstream-compatibility.mdx", () => {
  const ownedReportSchemas = new Set([
    "corpus-oracle.schema.json",
    "differential-sync.schema.json",
    "headless-agent-benchmarks.schema.json",
    "marketing-manifest.schema.json",
    "networkx-pagerank.schema.json",
    "og-manifest.schema.json",
    "oracle-measurements.schema.json",
    "release-stamp.schema.json",
    "resources.schema.json",
    "visual-widgets.schema.json",
  ]);
  const thirdPartySchemas = new Set([
    "agy-plugin-list.schema.json",
    "agy-stream-event.schema.json",
    "cargo-lock.schema.json",
    "cargo-metadata.schema.json",
    "claude-bash-response.schema.json",
    "claude-eval-case.schema.json",
    "claude-eval-results.schema.json",
    "claude-plugin-list.schema.json",
    "go-list-package.schema.json",
    "npm-package-manifest.schema.json",
    "ruff-graph.schema.json",
  ]);
  const diskSchemas = globSync("*.schema.json", {
    cwd: join(REPO_ROOT, "schemas/reports"),
  }).toSorted();
  const compatDoc = readFileSync(join(REPO_ROOT, "docs/upstream-compatibility.mdx"), "utf8");
  const missingDoc: string[] = [];
  const unclassified: string[] = [];
  for (const file of diskSchemas) {
    if (ownedReportSchemas.has(file)) {
      continue;
    }
    if (!thirdPartySchemas.has(file)) {
      unclassified.push(file);
      continue;
    }
    if (!compatDoc.includes(file)) {
      missingDoc.push(file);
    }
  }
  strictEqual(unclassified.join("\n"), "");
  strictEqual(missingDoc.join("\n"), "");
});

await test("tsconfig.json validates against tsrs/schemas/tsconfig.schema.json", () => {
  const parsed: unknown = JSON.parse(readFileSync(join(REPO_ROOT, "tsconfig.json"), "utf8"));
  strictEqual(
    validateTsrsTsconfig(parsed),
    true,
    `tsconfig.json failed tsrs tsconfig.schema.json: ${ajvDraft07.errorsText(validateTsrsTsconfig.errors)}`,
  );
  strictEqual(
    validateTsrsTsconfig({
      compilerOptions: {
        strict: "yes",
      },
    }),
    false,
  );
});
