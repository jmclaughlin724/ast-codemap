/**
 * The two generated data files and the plugin manifest, validated against their schemas once per
 * build. The components and their view modules read every figure from here; nothing in the
 * browser imports this module.
 */

import benchJson from "../../docs/_generated/headless-agent-benchmarks.json";
import type { AgentPluginsManifest } from "../../docs/_generated/types/agent-plugin.schema.ts";
import type { VisualWidgets } from "../../docs/_generated/types/visual-widgets.schema.ts";
import widgetsJson from "../../docs/_generated/visual-widgets.json";
import pluginJson from "../../plugin.json";
import type { BenchReport } from "../../scripts/report-types.ts";
import {
  ajv2020,
  validateAgentPlugin,
  validateBenchReport,
  validateVisualWidgets,
} from "../../scripts/validators.mts";
import { fileName } from "./format.ts";

function validatedReport(): BenchReport {
  const candidate: unknown = benchJson;
  if (!validateBenchReport(candidate)) {
    throw new Error(
      `headless-agent-benchmarks.json fails its schema: ${ajv2020.errorsText(validateBenchReport.errors)}`,
    );
  }
  return candidate;
}

function validatedWidgets(): VisualWidgets {
  const candidate: unknown = widgetsJson;
  if (!validateVisualWidgets(candidate)) {
    throw new Error(
      `visual-widgets.json fails its schema: ${ajv2020.errorsText(validateVisualWidgets.errors)}`,
    );
  }
  return candidate;
}

function validatedPlugin(): AgentPluginsManifest {
  const candidate: unknown = pluginJson;
  if (!validateAgentPlugin(candidate)) {
    throw new Error(
      `plugin.json fails its schema: ${ajv2020.errorsText(validateAgentPlugin.errors)}`,
    );
  }
  return candidate;
}

export const report: BenchReport = validatedReport();
export const widgets: VisualWidgets = validatedWidgets();
const plugin: AgentPluginsManifest = validatedPlugin();

if (report.corpus.repo !== widgets.corpus.repo || report.corpus.commit !== widgets.corpus.commit) {
  throw new Error(
    `The two data files measured different corpora: ${report.corpus.repo}@${report.corpus.commit} and ${widgets.corpus.repo}@${widgets.corpus.commit}`,
  );
}

// The Agent Plugins schema makes both fields optional; the site shows both, so they are required here.
if (plugin.version === undefined || plugin.repository === undefined) {
  throw new Error("plugin.json: the site needs both version and repository");
}

export const pluginVersion: string = plugin.version;
export const pluginRepository: string = plugin.repository;

/** Path of a ranked hub relative to the directory the map was focused on. */
export function hubName(path: string): string {
  const prefix = `${widgets.hubs.focus}/`;
  if (!path.startsWith(prefix)) {
    throw new Error(`visual-widgets.json: hub ${path} is outside ${widgets.hubs.focus}`);
  }
  return path.slice(prefix.length);
}

/** File names of the ranked hubs the file-name search did not match. */
export function missedHubNames(): string[] {
  return widgets.hubs.hubs.filter((hub) => !hub.glob_hit).map((hub) => fileName(hub.path));
}
