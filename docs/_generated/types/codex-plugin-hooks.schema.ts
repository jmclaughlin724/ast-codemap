export type HookHandlerConfig =
  | {
      /**
       * Approximate token threshold for spilling this hook's `additionalContext` to disk. Unset uses 2,500 tokens; `0` disables spilling for this hook. The threshold is evaluated against the original context; a spilled preview also includes recovery metadata.
       */
      additionalContextLimit?: number;
      async?: boolean;
      command: string;
      commandWindows?: string;
      /**
       * Include `workspace_roots` in PreToolUse, PostToolUse, Stop and SubagentStop input. Defaults to the legacy payload. Opted-in handlers receive an array, including `[]`. Older hosts may ignore this flag; roots-dependent hooks must check input presence.
       */
      includeWorkspaceRoots?: boolean;
      /**
       * Failure policy for synchronous hooks that support blocking. Defaults to continue; block applies the event's blocking behavior on failure.
       */
      onFailure?: HookFailurePolicy;
      statusMessage?: string;
      timeout?: number;
      type: "command";
    }
  | {
      /**
       * Approximate token threshold for spilling plaintext `additionalContext` to disk. Defaults to 2,500. For MCP hooks, `0` and values above 10,000 trigger a warning and use 10,000. Command hooks can disable spilling with `0` or set a higher threshold. The MCP ceiling mirrors the current default tool-output budget and may change in the future. Encrypted hook output has a separate byte limit.
       */
      additionalContextLimit?: number;
      /**
       * Include `workspace_roots` in PreToolUse, PostToolUse, Stop and SubagentStop input. Defaults to the legacy payload. Opted-in handlers receive an array, including `[]`. Older hosts may ignore this flag; roots-dependent hooks must check input presence.
       */
      includeWorkspaceRoots?: boolean;
      input?: {
        [k: string]: unknown;
      };
      /**
       * Failure policy for MCP hooks that support blocking. Defaults to continue; block applies the event's blocking behavior on failure.
       */
      onFailure?: HookFailurePolicy;
      server: string;
      statusMessage?: string;
      timeout?: number;
      tool: string;
      type: "mcp_tool";
    }
  | {
      type: "prompt";
    }
  | {
      type: "agent";
    };
export type HookFailurePolicy = "continue" | "block";

export interface CodexPluginHooksManifest {
  description?: string;
  hooks: {
    Interrupt?: MatcherGroup[];
    PermissionRequest?: MatcherGroup[];
    PostCompact?: MatcherGroup[];
    PostModelRequest?: MatcherGroup[];
    PostToolUse?: MatcherGroup[];
    PreCompact?: MatcherGroup[];
    PreModelRequest?: MatcherGroup[];
    PreToolUse?: MatcherGroup[];
    SessionEnd?: MatcherGroup[];
    SessionStart?: MatcherGroup[];
    Stop?: MatcherGroup[];
    SubagentStart?: MatcherGroup[];
    SubagentStop?: MatcherGroup[];
    UserPromptSubmit?: MatcherGroup[];
  };
}
export interface MatcherGroup {
  hooks?: HookHandlerConfig[];
  matcher?: string;
}
