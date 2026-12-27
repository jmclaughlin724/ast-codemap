import pluginJson from "../../plugin.json" with { type: "json" };
import { ajv2020, validateAgentPlugin } from "../../schema-validation.mts";

if (!validateAgentPlugin(pluginJson)) {
  throw new Error(
    `plugin.json fails its schema: ${ajv2020.errorsText(validateAgentPlugin.errors)}`,
  );
}
if (!pluginJson.version?.trim() || !pluginJson.repository?.trim()) {
  throw new Error("plugin.json must specify both version and repository");
}

export const pluginVersion = pluginJson.version.trim();
export const pluginRepository = new URL(pluginJson.repository).href;
