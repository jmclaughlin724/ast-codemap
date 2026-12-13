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

const CLAUDE_PRE_EDIT_TOOLS: readonly string[] = ["Edit", "Write", "NotebookEdit"];
const CLAUDE_POST_EDIT_TOOLS: readonly string[] = [
  "Edit",
  "Write",
  "NotebookEdit",
  "Bash",
  "PowerShell",
  "Monitor",
];
const CLAUDE_MCP_MATCHER = "^mcp__(?!plugin_ast-codemap_ast-codemap__).*$";

const CODEX_POST_EDIT_MATCHERS: readonly string[] = ["apply_patch", "Bash", "^mcp__.*$"];
const ANTIGRAVITY_POST_EDIT_MATCHERS: readonly string[] = [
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

export function buildClaudeHooksManifest(): ClaudePluginHooksManifest {
  const manifest: ClaudePluginHooksManifest = {
    description:
      "ast-codemap: refresh the index, describe the repository at session start, and add dependents, tests, owners, and co-changes around edits",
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
      PreToolUse: [
        {
          matcher: assertClaudeBuiltinTools(CLAUDE_PRE_EDIT_TOOLS),
          hooks: [
            {
              type: "command",
              command: "${CLAUDE_PLUGIN_ROOT}/scripts/codemap",
              args: ["hook", "pre-edit"],
              timeout: 15,
            },
          ],
        },
      ],
      PostToolUse: [
        {
          matcher: assertClaudeBuiltinTools(CLAUDE_POST_EDIT_TOOLS),
          hooks: [
            {
              type: "command",
              command: "${CLAUDE_PLUGIN_ROOT}/scripts/codemap",
              args: ["hook", "post-edit"],
              timeout: 15,
              onFailure: "block",
            },
          ],
        },
        {
          matcher: CLAUDE_MCP_MATCHER,
          hooks: [
            {
              type: "command",
              command: "${CLAUDE_PLUGIN_ROOT}/scripts/codemap",
              args: ["hook", "post-edit"],
              timeout: 15,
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
      PreToolUse: [{ matcher: "apply_patch", hooks: [codexCommand("pre-edit", 15)] }],
      PostToolUse: CODEX_POST_EDIT_MATCHERS.map((matcher) => ({
        matcher,
        hooks: [codexCommand("post-edit", 15, "block")],
      })),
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
    "ast-codemap-post-edit": {
      PostToolUse: ANTIGRAVITY_POST_EDIT_MATCHERS.map((matcher) => ({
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
