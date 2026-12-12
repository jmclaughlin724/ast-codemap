interface AntigravityCommonInput {
  conversationId?: string;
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
  error?: string;
}

export interface AntigravityWriteFileArgs {
  Path: string;
  Content: string;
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
}

export interface AntigravityPostInvocationInput extends AntigravityCommonInput {
  hookEventName: "PostInvocation";
  invocationNum: number;
  initialNumSteps: number;
}

export interface AntigravitySystemMessage {
  systemMessage: string;
}

export interface AntigravityInjectStep {
  systemMessage: AntigravitySystemMessage;
}

export interface AntigravitySessionStartOutput {
  injectSteps?: AntigravityInjectStep[];
}

export interface AntigravityPostInvocationOutput {
  injectSteps?: AntigravityInjectStep[];
  terminationBehavior?: "" | "force_continue" | "terminate";
}
