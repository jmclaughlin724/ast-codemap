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

interface AntigravityToolInput extends AntigravityCommonInput {
  toolCall: AntigravityToolCall;
  stepIdx: number;
}

export interface AntigravityPreToolUseInput extends AntigravityToolInput {
  hookEventName: "PreToolUse";
}

export interface AntigravityPostToolUseInput extends AntigravityToolInput {
  hookEventName: "PostToolUse";
  result?: string;
  error?: string;
}

export interface AntigravityRunCommandArgs {
  CommandLine: string;
  WaitMsBeforeAsync?: number;
  IsDaemon?: boolean;
  BypassSandbox?: boolean;
  NotificationTimeoutSeconds?: number;
  toolSummary?: string;
}

export interface AntigravityCallMcpToolArgs {
  ServerName: string;
  ToolName: string;
  Arguments?: { [argument: string]: unknown };
}

interface AntigravitySubagentSpec {
  TypeName: string;
  Role: string;
  Prompt: string;
  Model?: string;
  Workspace?: string;
}

export interface AntigravityInvokeSubagentArgs {
  Subagents?: AntigravitySubagentSpec[];
  TypeName?: string;
  Role?: string;
  Prompt?: string;
  Model?: string;
  Workspace?: string;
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

interface AntigravityInvocationInput extends AntigravityCommonInput {
  invocationNum: number;
  initialNumSteps: number;
}

export interface AntigravityPreInvocationInput extends AntigravityInvocationInput {
  hookEventName: "PreInvocation";
}

export interface AntigravityPostInvocationInput extends AntigravityInvocationInput {
  hookEventName: "PostInvocation";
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

export type AntigravityPreToolUseDecision =
  | "allow"
  | "auto_approve"
  | "deny"
  | "ask"
  | "force_ask"
  | "deny_unless_prior_grant";

export interface AntigravityPreToolUseOutput {
  decision?: AntigravityPreToolUseDecision;
  reason?: string;
  permissionOverrides?: string[];
  overwrite?: { [argument: string]: unknown };
}

export interface AntigravityPostToolUseOutput {
  overwriteResult?: string;
}

export interface AntigravityPreInvocationOutput extends AntigravitySessionStartOutput {
  terminationBehavior?: "" | "terminate";
}

export interface AntigravityPostInvocationOutput extends AntigravitySessionStartOutput {
  terminationBehavior?: AntigravityPreInvocationOutput["terminationBehavior"] | "force_continue";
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
