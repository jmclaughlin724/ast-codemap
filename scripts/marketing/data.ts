import { posix } from "node:path";
import {
  BYTES,
  COUNT,
  MILLISECONDS,
  MULTIPLE,
  PERCENT,
  TOKEN_COUNT,
  change,
  quotient,
} from "../../components/scripts/format.ts";
import type { BoundaryRule } from "../../docs/_generated/types/config.schema.ts";
import {
  readAgentIcon,
  readBenchReport,
  readBrandIcons,
  readCodemapConfig,
  readMarketingInputHashes,
  readOracleReport,
  readPluginVersion,
  readProductLinks,
  readVisualWidgets,
} from "../generated-inputs.mts";
import type { LogoRowDims } from "../image-theme.ts";
import {
  benchAgent,
  benchComparison,
  benchRun,
  bestBaseline,
  gradedByOracle,
  hubName,
  measured,
  measuredAgents,
  microMedianMs,
  oracleRecallPct,
} from "../measurement-lookups.ts";
import type { AgentBenchSummary } from "../report-types.ts";

export const CRATE_VERSION = readPluginVersion();
const BENCH = readBenchReport();
export const INPUT_HASHES = readMarketingInputHashes();
export const WIDGETS = readVisualWidgets();
export const ORACLE = readOracleReport();
export const LINKS = readProductLinks();
export const ICONS = readBrandIcons();

function firstBoundary(): BoundaryRule {
  const rule = readCodemapConfig().boundaries?.[0];
  if (rule === undefined) {
    throw new Error(".codemap.toml has no [[boundaries]] rule for card 07 to show");
  }
  return rule;
}

export const BOUNDARY = firstBoundary();

export interface AgentFigures {
  name: string;
  icon: Uint8Array;
  defaultTokens: number;
  codemapTokens: number;
  cut: string;
  faster: boolean;
  speedRatio: number;
  speedup: string;
  speedLabel: string;
  defaultDurationMs: number;
  codemapDurationMs: number;
  defaultPct: number;
  codemapPct: number;
  proof: string;
}

function agentFigures(agent: AgentBenchSummary): AgentFigures {
  const totals = agent.aggregate;
  const speedRatio = quotient(
    totals.default_duration_ms,
    totals.codemap_duration_ms,
    `${agent.id} aggregate duration`,
  );
  const faster = totals.default_duration_ms >= totals.codemap_duration_ms;
  const speedLabel = faster
    ? `${MULTIPLE.format(speedRatio)}× faster`
    : `${MULTIPLE.format(quotient(totals.codemap_duration_ms, totals.default_duration_ms, `${agent.id} aggregate slowdown`))}× slower`;
  const maxTokens = Math.max(totals.default_total_tokens, totals.codemap_total_tokens);
  return {
    name: agent.name,
    icon: readAgentIcon(agent),
    defaultTokens: totals.default_total_tokens,
    codemapTokens: totals.codemap_total_tokens,
    cut: change(totals.total_reduction_pct),
    faster,
    speedRatio,
    speedup: MULTIPLE.format(speedRatio),
    speedLabel,
    defaultDurationMs: totals.default_duration_ms,
    codemapDurationMs: totals.codemap_duration_ms,
    defaultPct:
      quotient(totals.default_total_tokens, maxTokens, `${agent.id} default token share`) * 100,
    codemapPct:
      quotient(totals.codemap_total_tokens, maxTokens, `${agent.id} codemap token share`) * 100,
    proof: `${TOKEN_COUNT.format(totals.default_total_tokens)} -> ${TOKEN_COUNT.format(totals.codemap_total_tokens)} tok · ${COUNT.format(totals.default_turns)} -> ${COUNT.format(totals.codemap_turns)} ${agent.turns_unit ?? "turns"}`,
  };
}

const AGENTS = measuredAgents(BENCH).toSorted(
  (a, b) => b.aggregate.total_reduction_pct - a.aggregate.total_reduction_pct,
);
export const AGENT_COUNT = AGENTS.length;
export const TASK_COUNT = BENCH.tasks.length;
export const AGENT_FIGS = AGENTS.map((agent) => agentFigures(agent));
const CUTS = AGENTS.map((agent) => agent.aggregate.total_reduction_pct);
const MIN_CUT = Math.min(...CUTS);
const MAX_CUT = Math.max(...CUTS);
export const TOKEN_CUT_HEADLINE =
  MIN_CUT >= 0
    ? `${PERCENT.format(MIN_CUT)}–${PERCENT.format(MAX_CUT)} fewer tokens`
    : `Up to ${PERCENT.format(MAX_CUT)} fewer tokens`;
export const CUT_SCOPE = `${COUNT.format(AGENT_COUNT)} agents · ${COUNT.format(TASK_COUNT)} tasks on ${WIDGETS.corpus.repo}`;
export const SPEEDUP_MAX = MULTIPLE.format(Math.max(...AGENT_FIGS.map((fig) => fig.speedRatio)));
export const GRADED_RECALL_MIN = AGENTS.every((agent) => gradedByOracle(agent))
  ? Math.min(
      ...AGENTS.map((agent) =>
        measured(agent.aggregate.codemap_avg_recall_pct, `${agent.id} codemap_avg_recall_pct`),
      ),
    )
  : undefined;

export const CLAUDE = benchAgent(BENCH, "claude");
export const RACE_DEFAULT = benchRun(CLAUDE, "blast_radius", "default");
export const RACE_CODEMAP = benchRun(CLAUDE, "blast_radius", "codemap");
export const RACE_DEFAULT_SEC = RACE_DEFAULT.duration_ms / 1000;
export const RACE_TURNS = CLAUDE.turns_unit ?? "turns";
export const RACE_DEFAULT_CALLS = measured(
  RACE_DEFAULT.tool_calls,
  "claude blast_radius default calls",
);
export const RACE_CODEMAP_CALLS = measured(
  RACE_CODEMAP.tool_calls,
  "claude blast_radius codemap calls",
);
export const RACE_DEFAULT_RECALL = oracleRecallPct(RACE_DEFAULT);
export const RACE_CODEMAP_RECALL = oracleRecallPct(RACE_CODEMAP);
export const RACE_SPEEDUP = MULTIPLE.format(
  quotient(RACE_DEFAULT.duration_ms, RACE_CODEMAP.duration_ms, "claude blast_radius duration"),
);
export const RACE_TOKEN_CUT = change(
  measured(
    benchComparison(CLAUDE, "blast_radius").total_reduction_pct,
    "claude blast_radius total_reduction_pct",
  ),
);
export const RACE_COST_CUT = change(
  (1 -
    quotient(
      measured(RACE_CODEMAP.cost_usd, "claude blast_radius codemap cost"),
      measured(RACE_DEFAULT.cost_usd, "claude blast_radius default cost"),
      "claude blast_radius cost",
    )) *
    100,
);

const BLAST_PAYLOAD = BENCH.payloads.blast_radius;
export const HOOK_TOKENS = COUNT.format(BLAST_PAYLOAD.codemap_tokens_o200k);
export const BLAST_TOKEN_RATIO = COUNT.format(
  quotient(
    BLAST_PAYLOAD.default_tokens_o200k,
    BLAST_PAYLOAD.codemap_tokens_o200k,
    "blast_radius payload",
  ),
);

export const MAP_PAYLOAD = BENCH.payloads.package_map;
export const MAP_DEFAULT_TOK = TOKEN_COUNT.format(MAP_PAYLOAD.default_tokens_o200k);
export const MAP_CODEMAP_TOK = TOKEN_COUNT.format(MAP_PAYLOAD.codemap_tokens_o200k);
export const MAP_CODEMAP_TOK_EXACT = COUNT.format(MAP_PAYLOAD.codemap_tokens_o200k);
export const MAP_TOKEN_RATIO = COUNT.format(
  quotient(
    MAP_PAYLOAD.default_tokens_o200k,
    MAP_PAYLOAD.codemap_tokens_o200k,
    "package_map payload",
  ),
);
export const MAP_DEFAULT_BYTES = BYTES.format(MAP_PAYLOAD.default_bytes);
export const MAP_CODEMAP_BYTES = BYTES.format(MAP_PAYLOAD.codemap_bytes);

export const IMPORT_EDGES = `${COUNT.format(WIDGETS.corpus.import_edges)} file-to-file import edges`;
export const INDEXED_FILES = COUNT.format(WIDGETS.corpus.indexed_files);
export const INDEX_SIZE = BYTES.format(WIDGETS.corpus.index_db_bytes);
export const LANGUAGES = WIDGETS.languages.join(" · ");

export const ORACLE_NAME = `TypeScript ${ORACLE.typescript_version} import graph + Jest test lists`;
export const TARGET_NAME = hubName(ORACLE.hubs, ORACLE.target);
export const TARGET_STEM = posix.basename(ORACLE.target, posix.extname(ORACLE.target));
export const DEPENDENTS = ORACLE.transitive_dependents.codemap;
export const DEPENDENTS_RECALL = measured(
  DEPENDENTS.recall,
  "transitive_dependents codemap recall",
);
export const DEPENDENTS_PRECISION = measured(
  DEPENDENTS.precision,
  "transitive_dependents codemap precision",
);
export const DEPENDENTS_FOUND = `${DEPENDENTS.true_positives} / ${DEPENDENTS.oracle_count}`;
export const DEPENDENTS_GREP = bestBaseline(
  ORACLE.transitive_dependents.baselines,
  "transitive_dependents",
);
export const DEPENDENTS_GREP_RECALL = measured(
  DEPENDENTS_GREP.recall,
  "transitive_dependents baseline recall",
);
export const DEPENDENTS_GREP_PRECISION = measured(
  DEPENDENTS_GREP.precision,
  "transitive_dependents baseline precision",
);
export const DEPENDENTS_GREP_FOUND = `${DEPENDENTS_GREP.true_positives} / ${DEPENDENTS_GREP.oracle_count}`;
export const DIRECT = ORACLE.direct_importers.codemap;

export const TESTS = ORACLE.covering_tests.codemap;
export const TESTS_RECALL = measured(TESTS.recall, "covering_tests codemap recall");
export const TESTS_FOUND = `${TESTS.true_positives} / ${TESTS.oracle_count}`;
export const TESTS_SEARCH = bestBaseline(ORACLE.covering_tests.baselines, "covering_tests");
export const TESTS_SEARCH_RECALL = measured(TESTS_SEARCH.recall, "covering_tests baseline recall");
export const TESTS_SEARCH_FOUND = `${TESTS_SEARCH.true_positives} / ${TESTS_SEARCH.oracle_count}`;
export const TESTS_SEARCH_METHOD = TESTS_SEARCH.candidate.startsWith("git grep")
  ? "git grep"
  : "file names";

const HUB_RANKING = ORACLE.hubs.codemap;
export const HUBS_FOUND = `${HUB_RANKING.true_positives} / ${HUB_RANKING.oracle_count}`;
export const HUBS_AGREEMENT = measured(HUB_RANKING.recall, "hubs codemap recall");
const HUB_SEARCH = bestBaseline(ORACLE.hubs.baselines, "hubs");
export const HUB_SEARCH_FOUND = `${HUB_SEARCH.true_positives} / ${HUB_SEARCH.oracle_count}`;
export const HUB_SEARCH_RECALL = measured(HUB_SEARCH.recall, "hubs baseline recall");
export const MAP_MS = MILLISECONDS.format(WIDGETS.hubs.map_ms);
export const MAP_COMMAND = `codemap map --focus ${WIDGETS.hubs.focus} --limit ${COUNT.format(WIDGETS.hubs.limit)}`;
export const TOP_HUBS = ORACLE.hubs.rows.slice(0, 4).map((hub, index) => ({
  rank: `#${COUNT.format(index + 1)}`,
  file: hubName(ORACLE.hubs, hub.path),
  deps: `${COUNT.format(hub.codemap_importers)} importers · tsc ${COUNT.format(hub.oracle_importers)}`,
}));

export const COUPLING = WIDGETS.coupling;
export const OWNERSHIP_MS = MILLISECONDS.format(COUPLING.ownership_ms);
export const COUPLING_FOUND = `${COUNT.format(COUPLING.found_pairs)} / ${COUNT.format(COUPLING.pairs)}`;
export const GIT_LOG_FOUND = `${COUNT.format(COUPLING.git_log_pairs)} / ${COUNT.format(COUPLING.pairs)}`;
export const GIT_LOG_CALLS = `${COUNT.format(COUPLING.git_log_calls)} git log calls`;
export const PLANTED = `${COUNT.format(COUPLING.pairs)} planted pairs, ${COUNT.format(COUPLING.commits)}-commit fixture`;
export const STRONGEST_PAIR_TEXT = `${COUPLING.strongest_pair.a} <-> ${COUPLING.strongest_pair.b}`;
export const STRONGEST_DEGREE_TEXT = `${COUNT.format(COUPLING.strongest_pair.degree)}% · ${COUNT.format(COUPLING.strongest_pair.shared_revisions)} of ${COUNT.format(COUPLING.strongest_pair.average_revisions)} revisions`;

export const PRE_EDIT_FIRST = MILLISECONDS.format(microMedianMs(WIDGETS, "hooks/pre_edit_first"));
export const POST_EDIT_UNCHANGED = MILLISECONDS.format(
  microMedianMs(WIDGETS, "hooks/post_edit_unchanged"),
);
export const SESSION_START = MILLISECONDS.format(microMedianMs(WIDGETS, "hooks/session_start"));
export const FIRST_SYNC = MILLISECONDS.format(microMedianMs(WIDGETS, "index/first_sync"));
const RESYNC = MILLISECONDS.format(microMedianMs(WIDGETS, "index/resync_unchanged"));
export const PAGERANK = MILLISECONDS.format(microMedianMs(WIDGETS, "graph/load_and_pagerank"));
export const SYNC_LINE = `${FIRST_SYNC} full index · ${RESYNC} re-sync, nothing changed`;
export const HOOK_LINE = `${PRE_EDIT_FIRST} first pre-edit · ${POST_EDIT_UNCHANGED} post-edit, file unchanged`;

export const SESSION_START_DOES = "Indexed files, top hubs, scripts, problem counts";
export const PRE_EDIT_DOES = "Importers, tests, owners & co-changes of the file";
export const POST_EDIT_DOES = "Re-index the file; unresolved imports & boundary rules";

export const LOGO_ICONS = [...AGENT_FIGS.map((fig) => fig.icon), ICONS.mcp];
export const LOGO_LG: LogoRowDims = { tile: 68, icon: 38, gap: 20, radius: 16 };
export const LOGO_MD: LogoRowDims = { tile: 58, icon: 32, gap: 16, radius: 14 };
export const LOGO_SM: LogoRowDims = { tile: 44, icon: 24, gap: 12, radius: 11 };
