export interface ClaudePluginHooksManifest {
  description?: string;
  hooks: {
    [k: string]: {
      hooks: (
        | {
            args?: string[];
            async?: boolean;
            asyncRewake?: boolean;
            command: string;
            if?: string;
            onFailure?: "continue" | "block";
            once?: boolean;
            shell?: "bash" | "powershell";
            statusMessage?: string;
            timeout?: number;
            type: "command";
          }
        | {
            continueOnBlock?: boolean;
            if?: string;
            model?: string;
            once?: boolean;
            prompt: string;
            statusMessage?: string;
            timeout?: number;
            type: "prompt";
          }
        | {
            if?: string;
            model?: string;
            once?: boolean;
            prompt: string;
            statusMessage?: string;
            timeout?: number;
            type: "agent";
          }
        | {
            allowedEnvVars?: string[];
            headers?: {
              [k: string]: string;
            };
            if?: string;
            onFailure?: "continue" | "block";
            once?: boolean;
            statusMessage?: string;
            timeout?: number;
            type: "http";
            url: string;
          }
        | {
            if?: string;
            input?: {
              [k: string]: unknown;
            };
            onFailure?: "continue" | "block";
            once?: boolean;
            server: string;
            statusMessage?: string;
            timeout?: number;
            tool: string;
            type: "mcp_tool";
          }
      )[];
      matcher?: string;
    }[];
  };
}
