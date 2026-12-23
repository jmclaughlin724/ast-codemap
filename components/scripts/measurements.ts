import benchJson from "../../docs/_generated/headless-agent-benchmarks.json" with { type: "json" };
import oracleJson from "../../docs/_generated/oracle-measurements.json" with { type: "json" };
import type { VisualWidgets } from "../../docs/_generated/types/visual-widgets.schema.ts";
import widgetsJson from "../../docs/_generated/visual-widgets.json" with { type: "json" };
import pluginJson from "../../plugin.json" with { type: "json" };
import {
  ajv2020,
  ajvDraft07,
  validateAgentPlugin,
  validateBenchReport,
  validateOracleReport,
  validateVisualWidgets,
} from "../../schema-validation.mts";
import type { HeadlessAgentBenchmarksSchema } from "../../schemas/reports/headless-agent-benchmarks.schema.ts";
import type {
  OracleComparison,
  OracleMeasurementsSchema,
} from "../../schemas/reports/oracle-measurements.schema.ts";

function validatedReport(): HeadlessAgentBenchmarksSchema {
  if (!validateBenchReport(benchJson)) {
    throw new Error(
      `headless-agent-benchmarks.json fails its schema: ${ajvDraft07.errorsText(validateBenchReport.errors)}`,
    );
  }
  return benchJson;
}

function validatedWidgets(): VisualWidgets {
  if (!validateVisualWidgets(widgetsJson)) {
    throw new Error(
      `visual-widgets.json fails its schema: ${ajv2020.errorsText(validateVisualWidgets.errors)}`,
    );
  }
  return widgetsJson;
}

function validatedOracle(): OracleMeasurementsSchema {
  if (!validateOracleReport(oracleJson)) {
    throw new Error(
      `oracle-measurements.json fails its schema: ${ajvDraft07.errorsText(validateOracleReport.errors)}`,
    );
  }
  return oracleJson;
}

if (!validateAgentPlugin(pluginJson)) {
  throw new Error(
    `plugin.json fails its schema: ${ajv2020.errorsText(validateAgentPlugin.errors)}`,
  );
}
if (!pluginJson.version?.trim() || !pluginJson.repository?.trim()) {
  throw new Error("plugin.json must specify both version and repository");
}

export const report = validatedReport();
export const widgets = validatedWidgets();
export const oracle = validatedOracle();
export const pluginVersion = pluginJson.version.trim();
export const pluginRepository = new URL(pluginJson.repository).href;

if (
  report.corpus.repo !== widgets.corpus.repo ||
  report.corpus.commit !== widgets.corpus.commit ||
  report.corpus.indexed_files !== widgets.corpus.indexed_files
) {
  throw new Error(
    `The two data files measured different corpora: ${report.corpus.repo}@${report.corpus.commit} (${String(report.corpus.indexed_files)} files) and ${widgets.corpus.repo}@${widgets.corpus.commit} (${String(widgets.corpus.indexed_files)} files)`,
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

export const measuredAgents = Object.entries({ ...report.agents }).map(([id, agent]) => {
  if (agent.id !== id) {
    throw new Error(`headless-agent-benchmarks.json: expected ${id}, found ${agent.id}`);
  }
  return agent;
});
if (measuredAgents.length === 0) {
  throw new Error("headless-agent-benchmarks.json records no agents");
}

export function microMedianMs(name: string): number {
  const [bench, duplicate] = widgets.micro.filter((entry) => entry.name === name);
  if (bench === undefined || duplicate !== undefined) {
    throw new Error(`visual-widgets.json must record exactly one median for ${name}`);
  }
  return bench.median_ms;
}

export function recallOf(comparison: OracleComparison): number {
  if (comparison.recall === null) {
    throw new Error(`oracle-measurements.json records no recall for ${comparison.candidate}`);
  }
  return comparison.recall;
}

function strongestBaseline(baselines: OracleComparison[], task: string): OracleComparison {
  const [best] = baselines.toSorted(
    (a, b) => recallOf(b) - recallOf(a) || a.false_positives - b.false_positives,
  );
  if (best === undefined) {
    throw new Error(`oracle-measurements.json records no baseline for ${task}`);
  }
  return best;
}

export const dependentsBaseline = strongestBaseline(
  oracle.transitive_dependents.baselines,
  "transitive dependents",
);
export const testsBaseline = strongestBaseline(oracle.covering_tests.baselines, "covering tests");
export const hubsBaseline = strongestBaseline(oracle.hubs.baselines, "hubs");
export const symbolMeasurements = widgets.symbols.map(({ query, search_ms }) => {
  const [lookup, duplicate] = oracle.symbols.filter((entry) => entry.query === query);
  if (lookup === undefined || duplicate !== undefined) {
    throw new Error(`oracle-measurements.json must grade exactly one lookup for ${query}`);
  }
  return {
    query,
    declarations: lookup.declarations,
    grep_lines: lookup.grep_lines,
    search_ms,
    baseline: strongestBaseline(lookup.declarations.baselines, query),
  };
});
if (
  symbolMeasurements.length !== oracle.symbols.length ||
  new Set(symbolMeasurements.map((lookup) => lookup.query)).size !== symbolMeasurements.length
) {
  throw new Error("The oracle and timing reports must cover the same distinct symbol queries");
}
