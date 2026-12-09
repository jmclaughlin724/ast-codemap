/**
 * Machine-readable schema for plugin.json in Agent Plugins 1.0.0. The Agent Plugins specification defines additional semantic and operational requirements.
 */
export interface AgentPluginsManifest {
  /**
   * Canonical identifier of the plugin manifest schema for the Agent Plugins version targeted by this document.
   */
  $schema: "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";
  /**
   * Human-readable plugin name.
   */
  name: string;
  version?: string;
  description?: string;
  author?: {
    name?: string;
    email?: string;
    url?: string;
  };
  homepage?: string;
  repository?: string;
  license?: string;
  keywords?: string[];
  /**
   * Client-specific manifest data keyed by reverse-domain extension namespace. Agent Plugins assigns no semantics to namespace object contents.
   */
  extensions?: {
    [k: string]: {};
  };
}
