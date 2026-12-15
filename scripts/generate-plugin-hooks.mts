#!/usr/bin/env oxnode

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { BUILTIN_TOOL_NAMES, HOOK_EVENTS } from "@anthropic-ai/claude-agent-sdk";
import { format } from "oxfmt";
import type { AntigravityHooksManifest } from "../docs/_generated/types/antigravity-hooks-manifest.schema.ts";
import type { ClaudePluginHooksManifest } from "../docs/_generated/types/claude-plugin-hooks.schema.ts";
import type {
  CodexPluginHooksManifest,
  HookHandlerConfig,
} from "../docs/_generated/types/codex-plugin-hooks.schema.ts";
import { REPO_ROOT } from "./generated-inputs.mts";
import {
  ajvDraft07,
  validateAntigravityHooksManifest,
  validateClaudePluginHooks,
  validateCodexPluginHooks,
} from "./validators.mts";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(
    `Plugin hook generator must execute from a .mts module, got ${import.meta.filename}`,
  );
}

const CLAUDE_MCP_SERVER = "plugin:ast-codemap:ast-codemap";
const CLAUDE_MCP_TOOL = "hook_evaluate";
const CODEX_MCP_SERVER = "ast-codemap";
const CODEX_MCP_TOOL = "hook_evaluate";

const CLAUDE_WRITE_TOOLS: readonly string[] = [
  "Edit",
  "Write",
  "NotebookEdit",
  "Bash",
  "PowerShell",
  "Monitor",
];
const CLAUDE_POST_EXTRA_TOOLS: readonly string[] = ["REPL"];
const CLAUDE_ENRICH_TOOLS: readonly string[] = [
  "Grep",
  "Glob",
  "Agent",
  "ExitPlanMode",
  "AskUserQuestion",
  "Workflow",
];
const CLAUDE_SKILL_SHELL_TOOLS: readonly string[] = ["Bash", "PowerShell"];
const CLAUDE_CONFIG_CHANGE_MATCHER = "project_settings|local_settings|user_settings";
const CLAUDE_MCP_MATCHER = "^mcp__(?!plugin_ast-codemap_ast-codemap__).*$";

const CODEX_PRE_MATCHERS: readonly string[] = ["apply_patch", "Bash", "spawn_agent", "^mcp__.*$"];
const CODEX_POST_MATCHERS: readonly string[] = ["apply_patch", "Bash", "^mcp__.*$"];
const ANTIGRAVITY_PRE_MATCHERS: readonly string[] = [
  "edit_file",
  "write_file",
  "run_command",
  "call_mcp_tool",
  "invoke_subagent",
  "^mcp_.*$",
];
const ANTIGRAVITY_POST_MATCHERS: readonly string[] = [
  "edit_file",
  "write_file",
  "run_command",
  "call_mcp_tool",
  "^mcp_.*$",
];

function assertClaudeBuiltinTools(tools: readonly string[]): string {
  for (const tool of tools) {
    if (!BUILTIN_TOOL_NAMES.some((known) => known === tool)) {
      throw new Error(`Tool "${tool}" is not in @anthropic-ai/claude-agent-sdk BUILTIN_TOOL_NAMES`);
    }
  }
  return tools.join("|");
}

function assertClaudeEvents(manifest: ClaudePluginHooksManifest): void {
  for (const event of Object.keys(manifest.hooks)) {
    if (!HOOK_EVENTS.some((known) => known === event)) {
      throw new Error(`Event "${event}" is not in @anthropic-ai/claude-agent-sdk HOOK_EVENTS`);
    }
  }
}

function claudeMcpHook(
  action: string,
  payloadFields: readonly string[],
  timeout: number,
  onFailure?: "block",
): ClaudePluginHooksManifest["hooks"][string][number]["hooks"][number] {
  const payload: { [k: string]: string } = {};
  for (const field of payloadFields) {
    payload[field] = `\${${field}}`;
  }
  return {
    type: "mcp_tool",
    server: CLAUDE_MCP_SERVER,
    tool: CLAUDE_MCP_TOOL,
    input: {
      agent: "claude",
      action,
      payload,
    },
    timeout,
    ...(onFailure === undefined ? {} : { onFailure }),
  };
}

function codexCommand(
  action: "session-start" | "pre-edit" | "post-edit" | "session-end",
  timeout: number,
  onFailure?: "block",
): HookHandlerConfig {
  return {
    type: "command",
    command: `"$PLUGIN_ROOT/scripts/codemap" hook --agent codex ${action}`,
    commandWindows: `pwsh -NoProfile -File "%PLUGIN_ROOT%\\scripts\\codemap.ps1" hook --agent codex ${action}`,
    timeout,
    ...(onFailure === undefined ? {} : { onFailure }),
  };
}

function codexMcpHook(
  action: "user-prompt-submit" | "subagent-start" | "pre-compact" | "post-compact",
  payloadFields: readonly string[],
  timeout: number,
  onFailure?: "block",
): HookHandlerConfig {
  const payload: { [k: string]: string } = {};
  for (const field of payloadFields) {
    payload[field] = `\${${field}}`;
  }
  return {
    type: "mcp_tool",
    server: CODEX_MCP_SERVER,
    tool: CODEX_MCP_TOOL,
    input: {
      agent: "codex",
      action,
      payload,
    },
    timeout,
    ...(onFailure === undefined ? {} : { onFailure }),
  };
}

export function buildClaudeHooksManifest(): ClaudePluginHooksManifest {
  const writeToolsMatcher = assertClaudeBuiltinTools(CLAUDE_WRITE_TOOLS);
  const postWriteToolsMatcher = `${writeToolsMatcher}|${CLAUDE_POST_EXTRA_TOOLS.join("|")}`;
  const enrichToolsMatcher = assertClaudeBuiltinTools(CLAUDE_ENRICH_TOOLS);
  const skillShellMatcher = assertClaudeBuiltinTools(CLAUDE_SKILL_SHELL_TOOLS);

  const preToolPayload = [
    "hook_event_name",
    "session_id",
    "transcript_path",
    "cwd",
    "tool_name",
    "tool_input",
    "tool_use_id",
  ];
  const postToolPayload = [...preToolPayload, "tool_response"];
  const postToolFailurePayload = [...preToolPayload, "error"];
  const preSkillPayload = [...preToolPayload, "command_name", "invoked_by"];

  const manifest: ClaudePluginHooksManifest = {
    description:
      "ast-codemap: fail-closed multi-file AST policy, duplicate/boundary/cycle enforcement, canonical-owner diversion, and session lifecycle context",
    hooks: {
      SessionStart: [
        {
          hooks: [
            {
              type: "command",
              command: "${CLAUDE_PLUGIN_ROOT}/scripts/codemap",
              args: ["hook", "session-start"],
              timeout: 30,
            },
            {
              type: "command",
              command: "${CLAUDE_PLUGIN_ROOT}/scripts/codemap",
              args: ["hook", "history"],
              async: true,
            },
          ],
        },
      ],
      UserPromptSubmit: [
        {
          hooks: [
            claudeMcpHook(
              "user-prompt-submit",
              ["hook_event_name", "session_id", "transcript_path", "cwd", "prompt"],
              15,
            ),
          ],
        },
      ],
      UserPromptExpansion: [
        {
          hooks: [
            claudeMcpHook(
              "user-prompt-expansion",
              [
                "hook_event_name",
                "session_id",
                "transcript_path",
                "cwd",
                "expansion_type",
                "command_name",
                "command_args",
                "prompt",
              ],
              15,
            ),
          ],
        },
      ],
      SubagentStart: [
        {
          hooks: [
            claudeMcpHook(
              "subagent-start",
              ["hook_event_name", "session_id", "transcript_path", "cwd", "agent_id", "agent_type"],
              15,
            ),
          ],
        },
      ],
      PreToolUse: [
        {
          matcher: writeToolsMatcher,
          hooks: [claudeMcpHook("pre-edit", preToolPayload, 15, "block")],
        },
        {
          matcher: enrichToolsMatcher,
          hooks: [claudeMcpHook("pre-edit", preToolPayload, 15, "block")],
        },
        {
          matcher: CLAUDE_MCP_MATCHER,
          hooks: [claudeMcpHook("pre-edit", preToolPayload, 15, "block")],
        },
      ],
      PreSkillShellCommand: [
        {
          matcher: skillShellMatcher,
          hooks: [claudeMcpHook("pre-skill-shell-command", preSkillPayload, 15, "block")],
        },
      ],
      PostToolUse: [
        {
          matcher: postWriteToolsMatcher,
          hooks: [claudeMcpHook("post-edit", postToolPayload, 15, "block")],
        },
        {
          matcher: CLAUDE_MCP_MATCHER,
          hooks: [claudeMcpHook("post-edit", postToolPayload, 15, "block")],
        },
      ],
      PostToolUseFailure: [
        {
          matcher: postWriteToolsMatcher,
          hooks: [claudeMcpHook("post-tool-use-failure", postToolFailurePayload, 15, "block")],
        },
        {
          matcher: CLAUDE_MCP_MATCHER,
          hooks: [claudeMcpHook("post-tool-use-failure", postToolFailurePayload, 15, "block")],
        },
      ],
      PostToolBatch: [
        {
          hooks: [
            claudeMcpHook(
              "post-tool-batch",
              ["hook_event_name", "session_id", "transcript_path", "cwd", "tool_calls"],
              15,
            ),
          ],
        },
      ],
      PreCompact: [
        {
          hooks: [
            claudeMcpHook(
              "pre-compact",
              [
                "hook_event_name",
                "session_id",
                "transcript_path",
                "cwd",
                "trigger",
                "custom_instructions",
              ],
              10,
            ),
          ],
        },
      ],
      PostCompact: [
        {
          hooks: [
            claudeMcpHook(
              "post-compact",
              [
                "hook_event_name",
                "session_id",
                "transcript_path",
                "cwd",
                "trigger",
                "compact_summary",
              ],
              10,
            ),
          ],
        },
      ],
      CwdChanged: [
        {
          hooks: [
            claudeMcpHook(
              "cwd-changed",
              ["hook_event_name", "session_id", "transcript_path", "cwd", "old_cwd", "new_cwd"],
              10,
            ),
          ],
        },
      ],
      DirectoryAdded: [
        {
          hooks: [
            {
              type: "command",
              command: "${CLAUDE_PLUGIN_ROOT}/scripts/codemap",
              args: ["hook", "directory-added"],
              timeout: 15,
            },
          ],
        },
      ],
      ConfigChange: [
        {
          matcher: CLAUDE_CONFIG_CHANGE_MATCHER,
          hooks: [
            {
              type: "command",
              command: "${CLAUDE_PLUGIN_ROOT}/scripts/codemap",
              args: ["hook", "config-change"],
              timeout: 10,
              onFailure: "block",
            },
          ],
        },
      ],
      FileChanged: [
        {
          hooks: [
            {
              type: "command",
              command: "${CLAUDE_PLUGIN_ROOT}/scripts/codemap",
              args: ["hook", "file-changed"],
              async: true,
            },
          ],
        },
      ],
      SessionEnd: [
        {
          hooks: [
            {
              type: "command",
              command: "${CLAUDE_PLUGIN_ROOT}/scripts/codemap",
              args: ["hook", "session-end"],
              timeout: 3,
            },
          ],
        },
      ],
    },
  };
  assertClaudeEvents(manifest);
  if (!validateClaudePluginHooks(manifest)) {
    throw new Error(
      `Generated Claude hooks manifest failed upstream schema: ${ajvDraft07.errorsText(validateClaudePluginHooks.errors)}`,
    );
  }
  return manifest;
}

export function buildCodexHooksManifest(): CodexPluginHooksManifest {
  const manifest: CodexPluginHooksManifest = {
    hooks: {
      SessionStart: [{ hooks: [codexCommand("session-start", 30)] }],
      UserPromptSubmit: [
        {
          hooks: [
            codexMcpHook(
              "user-prompt-submit",
              [
                "hook_event_name",
                "session_id",
                "turn_id",
                "transcript_path",
                "cwd",
                "model",
                "permission_mode",
                "prompt",
              ],
              15,
            ),
          ],
        },
      ],
      SubagentStart: [
        {
          hooks: [
            codexMcpHook(
              "subagent-start",
              [
                "hook_event_name",
                "session_id",
                "turn_id",
                "transcript_path",
                "cwd",
                "model",
                "permission_mode",
                "agent_id",
                "agent_type",
              ],
              15,
            ),
          ],
        },
      ],
      PreToolUse: CODEX_PRE_MATCHERS.map((matcher) => ({
        matcher,
        hooks: [codexCommand("pre-edit", 15, "block")],
      })),
      PostToolUse: CODEX_POST_MATCHERS.map((matcher) => ({
        matcher,
        hooks: [codexCommand("post-edit", 15, "block")],
      })),
      PreCompact: [
        {
          hooks: [
            codexMcpHook(
              "pre-compact",
              [
                "hook_event_name",
                "session_id",
                "turn_id",
                "transcript_path",
                "cwd",
                "model",
                "trigger",
              ],
              10,
            ),
          ],
        },
      ],
      PostCompact: [
        {
          hooks: [
            codexMcpHook(
              "post-compact",
              [
                "hook_event_name",
                "session_id",
                "turn_id",
                "transcript_path",
                "cwd",
                "model",
                "trigger",
              ],
              10,
            ),
          ],
        },
      ],
      SessionEnd: [{ hooks: [codexCommand("session-end", 3)] }],
    },
  };
  if (!validateCodexPluginHooks(manifest)) {
    throw new Error(
      `Generated Codex hooks manifest failed upstream schema: ${ajvDraft07.errorsText(validateCodexPluginHooks.errors)}`,
    );
  }
  return manifest;
}

export function buildAntigravityHooksManifest(): AntigravityHooksManifest {
  const manifest: AntigravityHooksManifest = {
    "ast-codemap-session": {
      SessionStart: [
        {
          type: "command",
          command: "./scripts/codemap hook --agent antigravity session-start",
          timeout: 30,
        },
      ],
    },
    "ast-codemap-pre-invocation": {
      PreInvocation: [
        {
          type: "command",
          command: "./scripts/codemap hook --agent antigravity pre-invocation",
          timeout: 15,
        },
      ],
    },
    "ast-codemap-pre-edit": {
      PreToolUse: ANTIGRAVITY_PRE_MATCHERS.map((matcher) => ({
        matcher,
        hooks: [
          {
            type: "command",
            command: "./scripts/codemap hook --agent antigravity pre-edit",
            timeout: 15,
          },
        ],
      })),
    },
    "ast-codemap-post-edit": {
      PostToolUse: ANTIGRAVITY_POST_MATCHERS.map((matcher) => ({
        matcher,
        hooks: [
          {
            type: "command",
            command: "./scripts/codemap hook --agent antigravity post-edit",
            timeout: 15,
          },
        ],
      })),
    },
    "ast-codemap-post-invocation": {
      PostInvocation: [
        {
          type: "command",
          command: "./scripts/codemap hook --agent antigravity post-invocation",
          timeout: 15,
        },
      ],
    },
  };
  if (!validateAntigravityHooksManifest(manifest)) {
    throw new Error(
      `Generated Antigravity hooks manifest failed schema: ${ajvDraft07.errorsText(validateAntigravityHooksManifest.errors)}`,
    );
  }
  return manifest;
}

async function formatJson(relPath: string, value: unknown): Promise<string> {
  const result = await format(relPath, JSON.stringify(value));
  if (result.errors.length > 0) {
    throw new Error(`oxfmt could not format ${relPath}: ${JSON.stringify(result.errors)}`);
  }
  return result.code;
}

const isEntrypoint = process.argv[1]?.endsWith("generate-plugin-hooks.mts") === true;

if (isEntrypoint) {
  const { values } = parseArgs({
    options: {
      check: { type: "boolean", default: false },
    },
    strict: true,
  });

  const targets: { relPath: string; value: unknown }[] = [
    { relPath: "claude/ast-codemap/hooks/hooks.json", value: buildClaudeHooksManifest() },
    { relPath: "codex/ast-codemap/hooks/hooks.json", value: buildCodexHooksManifest() },
    { relPath: "antigravity/ast-codemap/hooks.json", value: buildAntigravityHooksManifest() },
  ];

  const rendered = await Promise.all(
    targets.map(async ({ relPath, value }) => ({
      relPath,
      absPath: join(REPO_ROOT, relPath),
      text: await formatJson(relPath, value),
    })),
  );

  const stale = rendered.filter(
    ({ absPath, text }) => !existsSync(absPath) || readFileSync(absPath, "utf8") !== text,
  );

  if (values.check) {
    for (const { relPath } of stale) {
      process.stderr.write(
        `${relPath} differs from scripts/generate-plugin-hooks.mts; run \`npm run plugin-hooks:generate\`.\n`,
      );
    }
    if (stale.length > 0) {
      process.exit(1);
    }
    console.log("✓ All 3 plugin hooks.json manifests match scripts/generate-plugin-hooks.mts");
  } else {
    for (const { relPath, absPath, text } of rendered) {
      writeFileSync(absPath, text, "utf8");
      console.log(`✓ Wrote ${relPath}`);
    }
  }
}
