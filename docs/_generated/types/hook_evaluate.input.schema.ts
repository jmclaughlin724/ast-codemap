export type HookPayloadInput =
  | {
      [k: string]: unknown;
    }
  | string;

export interface HookEvaluateInput {
  /**
   * Agent harness wire format (`claude`, `codex`, `antigravity`, or `hermes`).
   */
  agent: "claude" | "codex" | "antigravity" | "hermes";
  /**
   * Hook lifecycle action to evaluate.
   */
  action:
    | "session-start"
    | "history"
    | "user-prompt-submit"
    | "user-prompt-expansion"
    | "subagent-start"
    | "pre-invocation"
    | "pre-edit"
    | "pre-skill-shell-command"
    | "post-edit"
    | "post-tool-use-failure"
    | "post-tool-batch"
    | "post-invocation"
    | "pre-compact"
    | "post-compact"
    | "cwd-changed"
    | "directory-added"
    | "config-change"
    | "file-changed"
    | "session-end";
  /**
   * Hook event JSON payload as an object or JSON-encoded string; omitted keys fall back to additional top-level fields.
   */
  payload?: HookPayloadInput | null;
  [k: string]: unknown;
}
