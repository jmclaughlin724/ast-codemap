import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import type {
  FileEditInput,
  FileWriteInput,
  NotebookEditInput,
} from "@anthropic-ai/claude-agent-sdk/sdk-tools";
import { Ajv } from "ajv";
import { Ajv2020 } from "ajv/dist/2020.js";
import addFormats from "ajv-formats";
import tsrsTsconfigSchema from "tsrs/schemas/tsconfig.schema.json" with { type: "json" };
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
import type { AntigravityHooksManifest } from "../docs/_generated/types/antigravity-hooks-manifest.schema.ts";
import type {
  AntigravityCallMcpToolArgs,
  AntigravityEditFileArgs,
  AntigravityInvokeSubagentArgs,
  AntigravityPostInvocationInput,
  AntigravityPostInvocationOutput,
  AntigravityPostToolUseInput,
  AntigravityPostToolUseOutput,
  AntigravityPreInvocationInput,
  AntigravityPreInvocationOutput,
  AntigravityPreToolUseInput,
  AntigravityPreToolUseOutput,
  AntigravityRunCommandArgs,
  AntigravityWriteFileArgs,
} from "../schemas/antigravity-hooks.ts";
import type { AntigravityPluginManifest } from "../docs/_generated/types/antigravity-plugin.schema.ts";
import type { ClaudePluginHooksManifest } from "../docs/_generated/types/claude-plugin-hooks.schema.ts";
import type { ClaudeSyncHookOutput } from "../docs/_generated/types/claude-sync-hook-output.schema.ts";
import type { CodexMarketplaceList } from "../docs/_generated/types/codex-marketplace-list.schema.ts";
import type { CodexPluginHooksManifest } from "../docs/_generated/types/codex-plugin-hooks.schema.ts";
import type { Config } from "../docs/_generated/types/config.schema.ts";
import type { DiagnosticsOutput } from "../docs/_generated/types/diagnostics.output.schema.ts";
import type { FileContextOutput } from "../docs/_generated/types/file_context.output.schema.ts";
import type { HttpsGlamaAiMcpSchemasServerJson } from "../docs/_generated/types/glama-server.schema.ts";
import type { HermesUsage } from "../docs/_generated/types/hermes-usage.schema.ts";
import type { HyperfineExport } from "../docs/_generated/types/hyperfine-export.schema.ts";
import type { ImpactOutput } from "../docs/_generated/types/impact.output.schema.ts";
import type { ServerJsonDefiningAModelContextProtocolMCPServer } from "../docs/_generated/types/mcp-registry-server.schema.ts";
import type { OwnershipOutput } from "../docs/_generated/types/ownership.output.schema.ts";
import type { OxcgenInspectionResponse } from "../docs/_generated/types/oxcgen-inspect.schema.ts";
import type { ProjectInfoOutput } from "../docs/_generated/types/project_info.output.schema.ts";
import type { RepoMapOutput } from "../docs/_generated/types/repo_map.output.schema.ts";
import type { SymbolSearchOutput } from "../docs/_generated/types/symbol_search.output.schema.ts";
import type { VisualWidgets } from "../docs/_generated/types/visual-widgets.schema.ts";
import agentPluginSchema from "../schemas/manifests/agent-plugin.schema.json" with { type: "json" };
import antigravityHooksSchema from "../schemas/antigravity-hooks.schema.json" with { type: "json" };
import antigravityHooksManifestSchema from "../schemas/manifests/antigravity-hooks-manifest.schema.json" with { type: "json" };
import agentPluginsMcpSchema from "../schemas/manifests/agent-plugins-mcp.schema.json" with { type: "json" };
import antigravityPluginSchema from "../schemas/manifests/antigravity-plugin.schema.json" with { type: "json" };
import claudeCodeHooksSchema from "../schemas/claude-code-hooks.schema.json" with { type: "json" };
import claudeCodeToolsSchema from "../schemas/claude-code-tools.schema.json" with { type: "json" };
import claudeCodeMarketplaceSchema from "../schemas/claude-code/marketplace.schema.json" with { type: "json" };
import claudeCodePluginSchema from "../schemas/claude-code/plugin.schema.json" with { type: "json" };
import claudePluginHooksSchema from "../schemas/manifests/claude-plugin-hooks.schema.json" with { type: "json" };
import claudeSyncHookOutputSchema from "../schemas/manifests/claude-sync-hook-output.schema.json" with { type: "json" };
import codexMarketplaceListSchema from "../schemas/manifests/codex-marketplace-list.schema.json" with { type: "json" };
import codexPluginHooksSchema from "../schemas/manifests/codex-plugin-hooks.schema.json" with { type: "json" };
import glamaServerSchema from "../schemas/manifests/glama-server.schema.json" with { type: "json" };
import hermesUsageSchema from "../schemas/manifests/hermes-usage.schema.json" with { type: "json" };
import hyperfineExportSchema from "../schemas/manifests/hyperfine-export.schema.json" with { type: "json" };
import mcpRegistryServerSchema from "../schemas/manifests/mcp-registry-server.schema.json" with { type: "json" };
import oxcgenInspectSchema from "../schemas/manifests/oxcgen-inspect.schema.json" with { type: "json" };
import agyPluginListSchema from "../schemas/reports/agy-plugin-list.schema.json" with { type: "json" };
import agyStreamEventSchema from "../schemas/reports/agy-stream-event.schema.json" with { type: "json" };
import cargoLockSchema from "../schemas/reports/cargo-lock.schema.json" with { type: "json" };
import cargoMetadataSchema from "../schemas/reports/cargo-metadata.schema.json" with { type: "json" };
import claudeBashResponseSchema from "../schemas/reports/claude-bash-response.schema.json" with { type: "json" };
import claudeEvalCaseSchema from "../schemas/reports/claude-eval-case.schema.json" with { type: "json" };
import claudeEvalResultsSchema from "../schemas/reports/claude-eval-results.schema.json" with { type: "json" };
import claudePluginListSchema from "../schemas/reports/claude-plugin-list.schema.json" with { type: "json" };
import differentialReportSchema from "../schemas/reports/differential-sync.schema.json" with { type: "json" };
import goListPackageSchema from "../schemas/reports/go-list-package.schema.json" with { type: "json" };
import corpusOracleReportSchema from "../schemas/reports/corpus-oracle.schema.json" with { type: "json" };
import ruffGraphSchema from "../schemas/reports/ruff-graph.schema.json" with { type: "json" };
import resourcesReportSchema from "../schemas/reports/resources.schema.json" with { type: "json" };
import benchReportSchema from "../schemas/reports/headless-agent-benchmarks.schema.json" with { type: "json" };
import marketingManifestSchema from "../schemas/reports/marketing-manifest.schema.json" with { type: "json" };
import networkxPageRankSchema from "../schemas/reports/networkx-pagerank.schema.json" with { type: "json" };
import npmPackageManifestSchema from "../schemas/reports/npm-package-manifest.schema.json" with { type: "json" };
import ogManifestSchema from "../schemas/reports/og-manifest.schema.json" with { type: "json" };
import oracleReportSchema from "../schemas/reports/oracle-measurements.schema.json" with { type: "json" };
import releaseStampSchema from "../schemas/reports/release-stamp.schema.json" with { type: "json" };
import visualWidgetsSchema from "../schemas/reports/visual-widgets.schema.json" with { type: "json" };
import type {
  AgyPluginList,
  AgyStreamEvent,
  BashToolResponse,
  BenchReport,
  CargoLock,
  CargoMetadata,
  ClaudeEvalCase,
  ClaudeEvalResults,
  ClaudePluginList,
  DifferentialReport,
  GoListPackage,
  CorpusOracleReport,
  MarketingManifest,
  NetworkxPageRank,
  NpmPackageManifest,
  OgManifest,
  OracleReport,
  ReleaseStamp,
  ResourcesReport,
  RuffGraph,
} from "./report-types.ts";

export const ajv2020 = new Ajv2020({ allErrors: true });
addFormats(ajv2020);
export const ajvDraft07 = new Ajv({
  allErrors: true,
  keywords: [
    "example",
    "allowComments",
    "allowTrailingCommas",
    "markdownDescription",
    "enumDescriptions",
    "deprecationMessage",
  ],
});
addFormats(ajvDraft07);
ajvDraft07.addSchema(antigravityHooksSchema, "antigravity-hooks");
ajvDraft07.addSchema(claudeCodeHooksSchema, "hooks");
ajvDraft07.addSchema(claudeCodeToolsSchema, "tools");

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
export const validateAntigravityEditFileArgs = ajvDraft07.compile<AntigravityEditFileArgs>({
  $ref: "antigravity-hooks#/definitions/AntigravityEditFileArgs",
});
export const validateAntigravityWriteFileArgs = ajvDraft07.compile<AntigravityWriteFileArgs>({
  $ref: "antigravity-hooks#/definitions/AntigravityWriteFileArgs",
});
export const validateAntigravityRunCommandArgs = ajvDraft07.compile<AntigravityRunCommandArgs>({
  $ref: "antigravity-hooks#/definitions/AntigravityRunCommandArgs",
});
export const validateAntigravityCallMcpToolArgs = ajvDraft07.compile<AntigravityCallMcpToolArgs>({
  $ref: "antigravity-hooks#/definitions/AntigravityCallMcpToolArgs",
});
export const validateAntigravityInvokeSubagentArgs =
  ajvDraft07.compile<AntigravityInvokeSubagentArgs>({
    $ref: "antigravity-hooks#/definitions/AntigravityInvokeSubagentArgs",
  });
export const validateAntigravityPreToolUseInput = ajvDraft07.compile<AntigravityPreToolUseInput>({
  $ref: "antigravity-hooks#/definitions/AntigravityPreToolUseInput",
});
export const validateAntigravityPreToolUseOutput = ajvDraft07.compile<AntigravityPreToolUseOutput>({
  $ref: "antigravity-hooks#/definitions/AntigravityPreToolUseOutput",
});
export const validateAntigravityPostToolUseInput = ajvDraft07.compile<AntigravityPostToolUseInput>({
  $ref: "antigravity-hooks#/definitions/AntigravityPostToolUseInput",
});
export const validateAntigravityPostToolUseOutput =
  ajvDraft07.compile<AntigravityPostToolUseOutput>({
    $ref: "antigravity-hooks#/definitions/AntigravityPostToolUseOutput",
  });
export const validateAntigravityPreInvocationInput =
  ajvDraft07.compile<AntigravityPreInvocationInput>({
    $ref: "antigravity-hooks#/definitions/AntigravityPreInvocationInput",
  });
export const validateAntigravityPreInvocationOutput =
  ajvDraft07.compile<AntigravityPreInvocationOutput>({
    $ref: "antigravity-hooks#/definitions/AntigravityPreInvocationOutput",
  });
export const validateAntigravityPostInvocationInput =
  ajvDraft07.compile<AntigravityPostInvocationInput>({
    $ref: "antigravity-hooks#/definitions/AntigravityPostInvocationInput",
  });
export const validateAntigravityPostInvocationOutput =
  ajvDraft07.compile<AntigravityPostInvocationOutput>({
    $ref: "antigravity-hooks#/definitions/AntigravityPostInvocationOutput",
  });
export const validateAntigravityHooksManifest = ajvDraft07.compile<AntigravityHooksManifest>(
  antigravityHooksManifestSchema,
);
export const validateClaudePluginHooks =
  ajvDraft07.compile<ClaudePluginHooksManifest>(claudePluginHooksSchema);
export const validateCodexPluginHooks =
  ajvDraft07.compile<CodexPluginHooksManifest>(codexPluginHooksSchema);
export const validateAntigravityPlugin =
  ajv2020.compile<AntigravityPluginManifest>(antigravityPluginSchema);
export const validateServerRegistry =
  ajvDraft07.compile<ServerJsonDefiningAModelContextProtocolMCPServer>(mcpRegistryServerSchema);
export const validateGlamaServer =
  ajvDraft07.compile<HttpsGlamaAiMcpSchemasServerJson>(glamaServerSchema);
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
export const validateAgyPluginList = ajvDraft07.compile<AgyPluginList>(agyPluginListSchema);
export const validateCargoLock = ajvDraft07.compile<CargoLock>(cargoLockSchema);
export const validateCargoMetadata = ajvDraft07.compile<CargoMetadata>(cargoMetadataSchema);
export const validateBashToolResponse =
  ajvDraft07.compile<BashToolResponse>(claudeBashResponseSchema);
export const validatePostToolUseHookInput = ajvDraft07.compile<PostToolUseHookInput>({
  $ref: "hooks#/definitions/PostToolUseHookInput",
});
export const validateFileEditInput = ajvDraft07.compile<FileEditInput>({
  $ref: "tools#/definitions/FileEditInput",
});
export const validateFileWriteInput = ajvDraft07.compile<FileWriteInput>({
  $ref: "tools#/definitions/FileWriteInput",
});
export const validateNotebookEditInput = ajvDraft07.compile<NotebookEditInput>({
  $ref: "tools#/definitions/NotebookEditInput",
});
export const validateClaudeEvalCase = ajvDraft07.compile<ClaudeEvalCase>(claudeEvalCaseSchema);
export const validateClaudeEvalResults =
  ajvDraft07.compile<ClaudeEvalResults>(claudeEvalResultsSchema);
export const validateClaudePluginList =
  ajvDraft07.compile<ClaudePluginList>(claudePluginListSchema);
export const validateCodexMarketplaceList = ajvDraft07.compile<CodexMarketplaceList>(
  codexMarketplaceListSchema,
);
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
export const validateResourcesReport = ajvDraft07.compile<ResourcesReport>(resourcesReportSchema);
export const validateDifferentialReport =
  ajvDraft07.compile<DifferentialReport>(differentialReportSchema);
export const validateGoListPackage = ajvDraft07.compile<GoListPackage>(goListPackageSchema);
export const validateOxcgenInspectReport =
  ajvDraft07.compile<OxcgenInspectionResponse>(oxcgenInspectSchema);
export const validateNpmPackageManifest =
  ajvDraft07.compile<NpmPackageManifest>(npmPackageManifestSchema);
export const validateTsrsTsconfig = ajvDraft07.compile(tsrsTsconfigSchema);
