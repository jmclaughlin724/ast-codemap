import { Ajv } from "ajv";
import { Ajv2020 } from "ajv/dist/2020.js";
import addFormats from "ajv-formats";
import codemapConfigSchema from "../docs/_generated/config.schema.json" with { type: "json" };
import diagnosticsOutputSchema from "../docs/_generated/tools/diagnostics.output.schema.json" with { type: "json" };
import fileContextOutputSchema from "../docs/_generated/tools/file_context.output.schema.json" with { type: "json" };
import impactOutputSchema from "../docs/_generated/tools/impact.output.schema.json" with { type: "json" };
import projectInfoOutputSchema from "../docs/_generated/tools/project_info.output.schema.json" with { type: "json" };
import ownershipOutputSchema from "../docs/_generated/tools/ownership.output.schema.json" with { type: "json" };
import repoMapOutputSchema from "../docs/_generated/tools/repo_map.output.schema.json" with { type: "json" };
import symbolSearchOutputSchema from "../docs/_generated/tools/symbol_search.output.schema.json" with { type: "json" };
import type { AgentPluginsManifest } from "../docs/_generated/types/agent-plugin.schema.ts";
import type { AgentPluginsMCPConfiguration } from "../docs/_generated/types/agent-plugins-mcp.schema.ts";
import type { AntigravityPluginManifest } from "../docs/_generated/types/antigravity-plugin.schema.ts";
import type { ClaudeSyncHookOutput } from "../docs/_generated/types/claude-sync-hook-output.schema.ts";
import type { Config } from "../docs/_generated/types/config.schema.ts";
import type { DiagnosticsOutput } from "../docs/_generated/types/diagnostics.output.schema.ts";
import type { FileContextOutput } from "../docs/_generated/types/file_context.output.schema.ts";
import type { ImpactOutput } from "../docs/_generated/types/impact.output.schema.ts";
import type { ServerJsonDefiningAModelContextProtocolMCPServer } from "../docs/_generated/types/mcp-registry-server.schema.ts";
import type { OwnershipOutput } from "../docs/_generated/types/ownership.output.schema.ts";
import type { ProjectInfoOutput } from "../docs/_generated/types/project_info.output.schema.ts";
import type { RepoMapOutput } from "../docs/_generated/types/repo_map.output.schema.ts";
import type { SymbolSearchOutput } from "../docs/_generated/types/symbol_search.output.schema.ts";
import type { VisualWidgets } from "../docs/_generated/types/visual-widgets.schema.ts";
import agentPluginSchema from "../schemas/manifests/agent-plugin.schema.json" with { type: "json" };
import agentPluginsMcpSchema from "../schemas/manifests/agent-plugins-mcp.schema.json" with { type: "json" };
import antigravityPluginSchema from "../schemas/manifests/antigravity-plugin.schema.json" with { type: "json" };
import claudeCodeMarketplaceSchema from "../schemas/claude-code/marketplace.schema.json" with { type: "json" };
import claudeCodePluginSchema from "../schemas/claude-code/plugin.schema.json" with { type: "json" };
import claudeSyncHookOutputSchema from "../schemas/manifests/claude-sync-hook-output.schema.json" with { type: "json" };
import mcpRegistryServerSchema from "../schemas/manifests/mcp-registry-server.schema.json" with { type: "json" };
import agyStreamEventSchema from "../schemas/reports/agy-stream-event.schema.json" with { type: "json" };
import differentialReportSchema from "../schemas/reports/differential-sync.schema.json" with { type: "json" };
import goListPackageSchema from "../schemas/reports/go-list-package.schema.json" with { type: "json" };
import corpusOracleReportSchema from "../schemas/reports/corpus-oracle.schema.json" with { type: "json" };
import ruffGraphSchema from "../schemas/reports/ruff-graph.schema.json" with { type: "json" };
import hermesUsageSchema from "../schemas/reports/hermes-usage.schema.json" with { type: "json" };
import type { SDKHookResponseMessage, SDKResultMessage } from "@anthropic-ai/claude-agent-sdk";
import claudeHookResponseSchema from "../schemas/reports/claude-hook-response.schema.json" with { type: "json" };
import claudeResultSchema from "../schemas/reports/claude-result.schema.json" with { type: "json" };
import hyperfineExportSchema from "../schemas/reports/hyperfine-export.schema.json" with { type: "json" };
import resourcesReportSchema from "../schemas/reports/resources.schema.json" with { type: "json" };
import benchReportSchema from "../schemas/reports/headless-agent-benchmarks.schema.json" with { type: "json" };
import marketingManifestSchema from "../schemas/reports/marketing-manifest.schema.json" with { type: "json" };
import networkxPageRankSchema from "../schemas/reports/networkx-pagerank.schema.json" with { type: "json" };
import ogManifestSchema from "../schemas/reports/og-manifest.schema.json" with { type: "json" };
import oracleReportSchema from "../schemas/reports/oracle-measurements.schema.json" with { type: "json" };
import releaseStampSchema from "../schemas/reports/release-stamp.schema.json" with { type: "json" };
import visualWidgetsSchema from "../schemas/reports/visual-widgets.schema.json" with { type: "json" };
import type {
  AgyStreamEvent,
  BenchReport,
  DifferentialReport,
  GoListPackage,
  HermesUsage,
  HyperfineExport,
  CorpusOracleReport,
  MarketingManifest,
  NetworkxPageRank,
  OgManifest,
  OracleReport,
  ReleaseStamp,
  ResourcesReport,
  RuffGraph,
} from "./report-types.ts";

export const ajv2020 = new Ajv2020({ allErrors: true, formats: { uint: true, uint32: true } });
addFormats(ajv2020);
const ajvDraft07 = new Ajv({ allErrors: true, keywords: ["example"] });
addFormats(ajvDraft07);

export const validateRepoMap = ajv2020.compile<RepoMapOutput>(repoMapOutputSchema);
export const validateDiagnostics = ajv2020.compile<DiagnosticsOutput>(diagnosticsOutputSchema);
export const validateOwnership = ajv2020.compile<OwnershipOutput>(ownershipOutputSchema);
export const validateProjectInfo = ajv2020.compile<ProjectInfoOutput>(projectInfoOutputSchema);
export const validateImpact = ajv2020.compile<ImpactOutput>(impactOutputSchema);
export const validateFileContext = ajv2020.compile<FileContextOutput>(fileContextOutputSchema);
export const validateSymbolSearch = ajv2020.compile<SymbolSearchOutput>(symbolSearchOutputSchema);
export const validateAgentPlugin = ajv2020.compile<AgentPluginsManifest>(agentPluginSchema);
export const validateAgentPluginsMcp =
  ajv2020.compile<AgentPluginsMCPConfiguration>(agentPluginsMcpSchema);
export const validateAntigravityPlugin =
  ajv2020.compile<AntigravityPluginManifest>(antigravityPluginSchema);
export const validateServerRegistry =
  ajvDraft07.compile<ServerJsonDefiningAModelContextProtocolMCPServer>(mcpRegistryServerSchema);
export const validateClaudeCodePlugin = ajvDraft07.compile(claudeCodePluginSchema);
export const validateClaudeCodeMarketplace = ajvDraft07.compile(claudeCodeMarketplaceSchema);
export const validateSyncHookOutput = ajvDraft07.compile<ClaudeSyncHookOutput>(
  claudeSyncHookOutputSchema,
);

export const validateBenchReport = ajvDraft07.compile<BenchReport>(benchReportSchema);
export const validateOgManifest = ajvDraft07.compile<OgManifest>(ogManifestSchema);
export const validateMarketingManifest =
  ajvDraft07.compile<MarketingManifest>(marketingManifestSchema);
export const validateAgyStreamEvent = ajvDraft07.compile<AgyStreamEvent>(agyStreamEventSchema);
export const validateHermesUsage = ajvDraft07.compile<HermesUsage>(hermesUsageSchema);
export const validateReleaseStamp = ajvDraft07.compile<ReleaseStamp>(releaseStampSchema);
export const validateVisualWidgets = ajv2020.compile<VisualWidgets>(visualWidgetsSchema);
export const validateCodemapConfig = ajv2020.compile<Config>(codemapConfigSchema);

export interface PluginIdentity {
  name: string;
  version: string;
  repository: string;
  homepage: string;
}

export function pluginIdentity(manifest: unknown): PluginIdentity {
  if (!validateAgentPlugin(manifest)) {
    throw new Error(
      `plugin.json fails its upstream schema: ${ajv2020.errorsText(validateAgentPlugin.errors)}`,
    );
  }
  if (
    manifest.version === undefined ||
    manifest.repository === undefined ||
    manifest.homepage === undefined
  ) {
    throw new Error("plugin.json needs version, repository and homepage");
  }
  return {
    name: manifest.name,
    version: manifest.version,
    repository: manifest.repository,
    homepage: manifest.homepage,
  };
}

export const validateOracleReport = ajvDraft07.compile<OracleReport>(oracleReportSchema);
export const validateNetworkxPageRank =
  ajvDraft07.compile<NetworkxPageRank>(networkxPageRankSchema);
export const validateCorpusOracleReport =
  ajvDraft07.compile<CorpusOracleReport>(corpusOracleReportSchema);
export const validateRuffGraph = ajvDraft07.compile<RuffGraph>(ruffGraphSchema);
export const validateHyperfineExport = ajvDraft07.compile<HyperfineExport>(hyperfineExportSchema);
export const validateClaudeHookResponse =
  ajvDraft07.compile<SDKHookResponseMessage>(claudeHookResponseSchema);
export const validateClaudeResult = ajvDraft07.compile<SDKResultMessage>(claudeResultSchema);
export const validateResourcesReport = ajvDraft07.compile<ResourcesReport>(resourcesReportSchema);
export const validateDifferentialReport =
  ajvDraft07.compile<DifferentialReport>(differentialReportSchema);
export const validateGoListPackage = ajvDraft07.compile<GoListPackage>(goListPackageSchema);
