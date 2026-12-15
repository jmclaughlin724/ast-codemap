export interface CodexApplyPatchToolInput {
  command: string;
}

export interface CodexBashToolInput {
  command: string;
}

export interface CodexSpawnAgentItem {
  type?: string;
  text?: string;
}

export interface CodexSpawnAgentToolInput {
  message?: string;
  task_name?: string;
  agent_type?: string;
  items?: CodexSpawnAgentItem[];
}
