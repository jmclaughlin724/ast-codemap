/**
 * Manifest for an Antigravity plugin (plugin.json at the plugin root, or in .antigravity-plugin/). Keys are case-sensitive. Antigravity ignores keys it doesn't recognize, and `agy plugin validate` reports them. A recognized key with the wrong type stops the plugin from loading. Documentation: https://antigravity.google/docs/plugins
 */
export interface AntigravityPluginManifest {
  /**
   * URL of this schema, for editor autocomplete and validation.
   */
  $schema?: string;
  /**
   * Machine name of the plugin: letters, digits, hyphens, and underscores. `agy plugin install` requires it. A plugin loaded from a folder without a name is named after the folder.
   */
  name: string;
  /**
   * Name shown in the plugin list instead of name.
   */
  displayName?: string;
  /**
   * Alias of displayName. displayName wins when both are set.
   */
  display_name?: string;
  /**
   * Short description shown in the plugin list.
   */
  description?: string;
  /**
   * Version shown with the plugin. Any string is accepted.
   */
  version?: string;
  /**
   * Whether the plugin starts disabled. Enabling or disabling the plugin yourself takes precedence.
   */
  disabled?: boolean;
  /**
   * Plugin icon: a relative path to a .png, .svg, .jpg, .jpeg, or .webp file inside the plugin, or an https URL on google.com, gstatic.com, or googleusercontent.com. Other values are ignored.
   */
  logo?: {
    [k: string]: unknown;
  } & string;
  /**
   * Up to three example prompts for the plugin.
   *
   * @maxItems 3
   */
  suggestedPrompts?: [] | [string] | [string, string] | [string, string, string];
  /**
   * Alias of suggestedPrompts, used only when suggestedPrompts is empty.
   *
   * @maxItems 3
   */
  suggested_prompts?: [] | [string] | [string, string] | [string, string, string];
  /**
   * Extra skill folders, relative to the plugin root, loaded in addition to skills/. Takes one path or a list of paths.
   */
  skills?: string | string[];
  /**
   * Plugin author.
   */
  author?:
    | string
    | {
        name?: string;
        email?: string;
        url?: string;
      };
  /**
   * Homepage or documentation URL.
   */
  homepage?: string;
  /**
   * Source repository URL.
   */
  repository?: string;
  /**
   * License, for example Apache-2.0.
   */
  license?: string;
  /**
   * Search keywords.
   */
  keywords?: string[];
  /**
   * Client-specific settings, keyed by namespace.
   */
  extensions?: {
    [k: string]: {};
  };
  /**
   * @deprecated
   * Set by older plugin imports. Don't set it yourself.
   */
  source?: string;
  /**
   * @deprecated
   * Set by older plugin imports. Don't set it yourself.
   */
  sourcePath?: string;
  /**
   * @deprecated
   * Alias of sourcePath.
   */
  source_path?: string;
}
