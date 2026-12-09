/**
 * Antigravity command-hook wire format, declared from the field tables of
 * https://antigravity.google/docs/hooks.md ("Input and output contract"), because Antigravity
 * publishes no hooks schema (`https://antigravity.google/schemas/v1/hooks.json` returns HTTP 404).
 * `npm run generate:antigravity` turns these declarations into `antigravity-hooks.schema.json`,
 * which build.rs turns into Rust types. Only the fields that `codemap hook --agent antigravity`
 * reads or writes are required; the inputs accept every other field.
 */

/** "Common input fields": every hook receives them. */
interface AntigravityCommonInput {
  conversationId?: string;
  workspacePaths?: string[];
  transcriptPath?: string;
  artifactDirectoryPath?: string;
  modelName?: string;
  lastUserInput?: string;
  /** "The agent's default working directory for commands … Empty when the conversation has no workspace." */
  cwd: string;
}

export interface AntigravitySessionStartInput extends AntigravityCommonInput {
  hookEventName: "SessionStart";
}

/** The `toolCall` object of `PreToolUse` and `PostToolUse`. */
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

/** "Supported tools": `write_file` arguments. */
export interface AntigravityWriteFileArgs {
  Path: string;
  Content: string;
}

/** "Supported tools": `edit_file` arguments. */
export interface AntigravityEditFileArgs {
  Path: string;
  Target: string;
  Replacement: string;
}

/** The `systemMessage` inject step: "An out-of-band system instruction for the agent." */
export interface AntigravitySystemMessage {
  systemMessage: string;
}

export interface AntigravityInjectStep {
  systemMessage: AntigravitySystemMessage;
}

/** `SessionStart` output: steps injected "at the start of the session". */
export interface AntigravitySessionStartOutput {
  injectSteps?: AntigravityInjectStep[];
}
