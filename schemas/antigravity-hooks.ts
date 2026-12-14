export interface AntigravityCommonInput {
  conversationId?: string;
  rootConversationId?: string;
  workspacePaths?: string[];
  transcriptPath?: string;
  artifactDirectoryPath?: string;
  modelName?: string;
  lastUserInput?: string;
  cwd: string;
}

export interface AntigravitySessionStartInput extends AntigravityCommonInput {
  hookEventName: "SessionStart";
}

export interface AntigravityToolCall {
  id: string;
  name: string;
  args: { [argument: string]: unknown };
}

export interface AntigravityPostToolUseInput extends AntigravityCommonInput {
  hookEventName: "PostToolUse";
  toolCall: AntigravityToolCall;
  stepIdx: number;
  result?: string;
  error?: string;
}

export interface AntigravityWriteFileArgs {
  Path: string;
  Content: string;
  Overwrite?: boolean;
  Append?: boolean;
  ArtifactMetadata?: { [key: string]: unknown };
}

export interface AntigravityEditFileEdit {
  Target: string;
  Replacement: string;
}

export interface AntigravityEditFileArgs {
  Path: string;
  Target?: string;
  Replacement?: string;
  Edits?: AntigravityEditFileEdit[];
  ArtifactMetadata?: { [key: string]: unknown };
}

export interface AntigravityPostInvocationInput extends AntigravityCommonInput {
  hookEventName: "PostInvocation";
  invocationNum: number;
  initialNumSteps: number;
}

export interface AntigravityStopInput extends AntigravityCommonInput {
  hookEventName: "Stop";
  executionNum?: number;
  terminationReason?: string;
  error?: string;
  fullyIdle?: boolean;
  continuationActive?: boolean;
}

export interface AntigravitySystemMessage {
  systemMessage: string;
  metadata?: { [key: string]: unknown };
}

export interface AntigravityErrorMessage {
  userMessage: string;
}

export type AntigravityInjectStep =
  | { systemMessage: AntigravitySystemMessage }
  | { userMessage: string }
  | { errorMessage: AntigravityErrorMessage };

export interface AntigravitySessionStartOutput {
  injectSteps?: AntigravityInjectStep[];
}

export interface AntigravityPostToolUseOutput {
  overwriteResult?: string;
}

export interface AntigravityPostInvocationOutput {
  injectSteps?: AntigravityInjectStep[];
  terminationBehavior?: "" | "force_continue" | "terminate";
}

export interface AntigravityStopOutput {
  decision?: "" | "continue";
  reason?: string;
}

export interface AntigravityCommandHook {
  type?: "command";
  command: string;
  timeout?: number;
}

export interface AntigravityToolMatcherGroup {
  matcher: string;
  hooks: AntigravityCommandHook[];
}

export interface AntigravityNamedHookSpec {
  enabled?: boolean;
  SessionStart?: AntigravityCommandHook[];
  PreToolUse?: AntigravityToolMatcherGroup[];
  PostToolUse?: AntigravityToolMatcherGroup[];
  PreInvocation?: AntigravityCommandHook[];
  PostInvocation?: AntigravityCommandHook[];
  Stop?: AntigravityCommandHook[];
}

export interface AntigravityHooksManifest {
  [hookName: string]: AntigravityNamedHookSpec;
}
