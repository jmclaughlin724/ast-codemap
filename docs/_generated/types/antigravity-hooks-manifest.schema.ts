export interface AntigravityHooksManifest {
  [k: string]: AntigravityNamedHookSpec;
}
export interface AntigravityNamedHookSpec {
  PostInvocation?: AntigravityCommandHook[];
  PostToolUse?: AntigravityToolMatcherGroup[];
  PreInvocation?: AntigravityCommandHook[];
  PreToolUse?: AntigravityToolMatcherGroup[];
  SessionStart?: AntigravityCommandHook[];
  Stop?: AntigravityCommandHook[];
  enabled?: boolean;
}
export interface AntigravityCommandHook {
  command: string;
  timeout?: number;
  type?: "command";
}
export interface AntigravityToolMatcherGroup {
  hooks: AntigravityCommandHook[];
  matcher: string;
}
