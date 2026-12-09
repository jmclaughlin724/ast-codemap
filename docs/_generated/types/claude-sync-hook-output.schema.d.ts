export type HookPermissionDecision = "allow" | "deny" | "ask" | "defer";
export type PermissionUpdate =
  | {
      behavior: PermissionBehavior;
      destination: PermissionUpdateDestination;
      rules: PermissionRuleValue[];
      type: "addRules";
    }
  | {
      behavior: PermissionBehavior;
      destination: PermissionUpdateDestination;
      rules: PermissionRuleValue[];
      type: "replaceRules";
    }
  | {
      behavior: PermissionBehavior;
      destination: PermissionUpdateDestination;
      rules: PermissionRuleValue[];
      type: "removeRules";
    }
  | {
      destination: PermissionUpdateDestination;
      mode: PermissionMode;
      type: "setMode";
    }
  | {
      destination: PermissionUpdateDestination;
      directories: string[];
      type: "addDirectories";
    }
  | {
      destination: PermissionUpdateDestination;
      directories: string[];
      type: "removeDirectories";
    };
export type PermissionBehavior = "allow" | "deny" | "ask";
export type PermissionUpdateDestination =
  | "userSettings"
  | "projectSettings"
  | "localSettings"
  | "session"
  | "cliArg";
export type PermissionMode =
  | "default"
  | "acceptEdits"
  | "bypassPermissions"
  | "plan"
  | "dontAsk"
  | "auto";

export interface ClaudeSyncHookOutputSchema {
  continue?: boolean;
  decision?: "approve" | "block";
  hookSpecificOutput?:
    | PreToolUseHookSpecificOutput
    | UserPromptSubmitHookSpecificOutput
    | UserPromptExpansionHookSpecificOutput
    | SessionStartHookSpecificOutput
    | SetupHookSpecificOutput
    | PreModelSwitchHookSpecificOutput
    | PostModelSwitchHookSpecificOutput
    | SubagentStartHookSpecificOutput
    | PostToolUseHookSpecificOutput
    | PostToolUseFailureHookSpecificOutput
    | PostToolBatchHookSpecificOutput
    | StopHookSpecificOutput
    | SubagentStopHookSpecificOutput
    | PermissionDeniedHookSpecificOutput
    | NotificationHookSpecificOutput
    | PermissionRequestHookSpecificOutput
    | ElicitationHookSpecificOutput
    | ElicitationResultHookSpecificOutput
    | CwdChangedHookSpecificOutput
    | FileChangedHookSpecificOutput
    | WorktreeCreateHookSpecificOutput
    | MessageDisplayHookSpecificOutput
    | PreSkillShellCommandHookSpecificOutput;
  reason?: string;
  stopReason?: string;
  suppressOutput?: boolean;
  systemMessage?: string;
  terminalSequence?: string;
}
export interface PreToolUseHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "PreToolUse";
  permissionDecision?: HookPermissionDecision;
  permissionDecisionReason?: string;
  updatedInput?: {
    [k: string]: unknown;
  };
}
export interface UserPromptSubmitHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "UserPromptSubmit";
  sessionTitle?: string;
  suppressOriginalPrompt?: boolean;
}
export interface UserPromptExpansionHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "UserPromptExpansion";
  suppressOriginalPrompt?: boolean;
}
export interface SessionStartHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "SessionStart";
  initialUserMessage?: string;
  reloadSkills?: boolean;
  sessionTitle?: string;
  watchPaths?: string[];
}
export interface SetupHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "Setup";
}
export interface PreModelSwitchHookSpecificOutput {
  hookEventName: "PreModelSwitch";
  permissionDecision?: "allow" | "deny" | "ask";
  permissionDecisionReason?: string;
}
export interface PostModelSwitchHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "PostModelSwitch";
}
export interface SubagentStartHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "SubagentStart";
}
export interface PostToolUseHookSpecificOutput {
  additionalContext?: string;
  classifierContext?: string;
  hookEventName: "PostToolUse";
  updatedMCPToolOutput?: unknown;
  updatedToolOutput?: unknown;
}
export interface PostToolUseFailureHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "PostToolUseFailure";
}
export interface PostToolBatchHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "PostToolBatch";
}
export interface StopHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "Stop";
}
export interface SubagentStopHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "SubagentStop";
}
export interface PermissionDeniedHookSpecificOutput {
  hookEventName: "PermissionDenied";
  retry?: boolean;
}
export interface NotificationHookSpecificOutput {
  additionalContext?: string;
  hookEventName: "Notification";
}
export interface PermissionRequestHookSpecificOutput {
  decision:
    | {
        behavior: "allow";
        updatedInput?: {
          [k: string]: unknown;
        };
        updatedPermissions?: PermissionUpdate[];
      }
    | {
        behavior: "deny";
        interrupt?: boolean;
        message?: string;
      };
  hookEventName: "PermissionRequest";
}
export interface PermissionRuleValue {
  ruleContent?: string;
  toolName: string;
}
export interface ElicitationHookSpecificOutput {
  action?: "accept" | "decline" | "cancel";
  content?: {
    [k: string]: unknown;
  };
  hookEventName: "Elicitation";
}
export interface ElicitationResultHookSpecificOutput {
  action?: "accept" | "decline" | "cancel";
  content?: {
    [k: string]: unknown;
  };
  hookEventName: "ElicitationResult";
}
export interface CwdChangedHookSpecificOutput {
  hookEventName: "CwdChanged";
  watchPaths?: string[];
}
export interface FileChangedHookSpecificOutput {
  hookEventName: "FileChanged";
  watchPaths?: string[];
}
export interface WorktreeCreateHookSpecificOutput {
  hookEventName: "WorktreeCreate";
  worktreePath: string;
}
export interface MessageDisplayHookSpecificOutput {
  displayContent?: string;
  hookEventName: "MessageDisplay";
}
export interface PreSkillShellCommandHookSpecificOutput {
  hookEventName: "PreSkillShellCommand";
  permissionDecision?: HookPermissionDecision;
  permissionDecisionReason?: string;
  updatedInput?: {
    [k: string]: unknown;
  };
}
