/**
 * The three generated data files and the plugin manifest, validated against their schemas once per
 * build. The components and their view modules read every figure from here; nothing in the
 * browser imports this module. Every accuracy figure comes from `oracle`, which grades codemap and
 * the default searches against the TypeScript compiler and Jest; `widgets` holds timings only.
 */

import benchJson from "../../docs/_generated/headless-agent-benchmarks.json";
import oracleJson from "../../docs/_generated/oracle-measurements.json";
import type { VisualWidgets } from "../../docs/_generated/types/visual-widgets.schema.ts";
import widgetsJson from "../../docs/_generated/visual-widgets.json";
import pluginJson from "../../plugin.json";
import type { BenchReport, OracleReport } from "../../scripts/report-types.ts";
import {
  ajv2020,
  pluginIdentity,
  validateBenchReport,
  validateOracleReport,
  validateVisualWidgets,
} from "../../scripts/validators.mts";
import type { PluginIdentity } from "../../scripts/validators.mts";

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

function validatedOracle(): OracleReport {
  const candidate: unknown = oracleJson;
  if (!validateOracleReport(candidate)) {
    throw new Error(
      `oracle-measurements.json fails its schema: ${ajv2020.errorsText(validateOracleReport.errors)}`,
    );
  }
  return candidate;
}

export const report: BenchReport = validatedReport();
export const widgets: VisualWidgets = validatedWidgets();
export const oracle: OracleReport = validatedOracle();
const plugin: PluginIdentity = pluginIdentity(pluginJson);

if (report.corpus.repo !== widgets.corpus.repo || report.corpus.commit !== widgets.corpus.commit) {
  throw new Error(
    `The two data files measured different corpora: ${report.corpus.repo}@${report.corpus.commit} and ${widgets.corpus.repo}@${widgets.corpus.commit}`,
  );
}
if (
  oracle.corpus_commit !== widgets.corpus.commit ||
  oracle.target !== widgets.blast_radius.path ||
  oracle.hubs.focus !== widgets.hubs.focus ||
  oracle.hubs.limit !== widgets.hubs.limit
) {
  throw new Error(
    `oracle-measurements.json graded ${oracle.target} and the top ${String(oracle.hubs.limit)} of ${oracle.hubs.focus} at ${oracle.corpus_commit}; visual-widgets.json timed ${widgets.blast_radius.path} and the top ${String(widgets.hubs.limit)} of ${widgets.hubs.focus} at ${widgets.corpus.commit}`,
  );
}

export const pluginVersion: string = plugin.version;
export const pluginRepository: string = plugin.repository;
