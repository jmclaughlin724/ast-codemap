import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import type {
  FileEditInput,
  FileWriteInput,
  NotebookEditInput,
} from "@anthropic-ai/claude-agent-sdk/sdk-tools";
import { Ajv } from "ajv";
import { Ajv2020 } from "ajv/dist/2020.js";
import addFormats from "ajv-formats";
import type { AgentPluginsManifest } from "./docs/_generated/types/agent-plugin.schema.ts";
import type { AntigravityHooksManifest } from "./docs/_generated/types/antigravity-hooks-manifest.schema.ts";
import type { VisualWidgets } from "./docs/_generated/types/visual-widgets.schema.ts";
import antigravityHooks from "./schemas/antigravity-hooks.schema.json" with { type: "json" };
import type {
  AntigravityEditFileArgs,
  AntigravityPostInvocationInput,
  AntigravityPostInvocationOutput,
  AntigravityPostToolUseInput,
  AntigravityPostToolUseOutput,
  AntigravityWriteFileArgs,
} from "./schemas/antigravity-hooks.ts";
import claudeHooks from "./schemas/claude-code-hooks.schema.json" with { type: "json" };
import claudeTools from "./schemas/claude-code-tools.schema.json" with { type: "json" };
import agentPlugin from "./schemas/manifests/agent-plugin.schema.json" with { type: "json" };
import antigravityManifest from "./schemas/manifests/antigravity-hooks-manifest.schema.json" with { type: "json" };
import cargoLock from "./schemas/reports/cargo-lock.schema.json" with { type: "json" };
import type { CargoLockSchema } from "./schemas/reports/cargo-lock.schema.ts";
import cargoMetadata from "./schemas/reports/cargo-metadata.schema.json" with { type: "json" };
import type { CargoMetadataSchema } from "./schemas/reports/cargo-metadata.schema.ts";
import bashResponse from "./schemas/reports/claude-bash-response.schema.json" with { type: "json" };
import type { ClaudeBashResponseSchema } from "./schemas/reports/claude-bash-response.schema.ts";
import benchmarks from "./schemas/reports/headless-agent-benchmarks.schema.json" with { type: "json" };
import type { HeadlessAgentBenchmarksSchema } from "./schemas/reports/headless-agent-benchmarks.schema.ts";
import npmManifest from "./schemas/reports/npm-package-manifest.schema.json" with { type: "json" };
import type { NpmPackageManifestSchema } from "./schemas/reports/npm-package-manifest.schema.ts";
import oracle from "./schemas/reports/oracle-measurements.schema.json" with { type: "json" };
import type { OracleMeasurementsSchema } from "./schemas/reports/oracle-measurements.schema.ts";
import widgets from "./schemas/reports/visual-widgets.schema.json" with { type: "json" };

import diagnostics from "./docs/_generated/tools/diagnostics.output.schema.json" with { type: "json" };
import type { DiagnosticsOutput } from "./docs/_generated/types/diagnostics.output.schema.ts";

export const ajvDraft07 = new Ajv({ strict: true, allErrors: true });
addFormats(ajvDraft07);
export const ajv2020 = new Ajv2020({ strict: true, allErrors: true });
export const validateDiagnostics = ajv2020.compile<DiagnosticsOutput>(diagnostics);

ajvDraft07.addSchema(claudeHooks, "claude-hooks");
ajvDraft07.addSchema(claudeTools, "claude-tools");
ajvDraft07.addSchema(antigravityHooks, "antigravity-hooks");

export const validatePostToolUseHookInput = ajvDraft07.compile<PostToolUseHookInput>({
  $ref: "claude-hooks#/definitions/PostToolUseHookInput",
});
export const validateFileEditInput = ajvDraft07.compile<FileEditInput>({
  $ref: "claude-tools#/definitions/FileEditInput",
});
export const validateFileWriteInput = ajvDraft07.compile<FileWriteInput>({
  $ref: "claude-tools#/definitions/FileWriteInput",
});
export const validateNotebookEditInput = ajvDraft07.compile<NotebookEditInput>({
  $ref: "claude-tools#/definitions/NotebookEditInput",
});
export const validateBashToolResponse = ajvDraft07.compile<ClaudeBashResponseSchema>(bashResponse);
export const validateCargoMetadata = ajvDraft07.compile<CargoMetadataSchema>(cargoMetadata);

export const validateAntigravityHooksManifest =
  ajvDraft07.compile<AntigravityHooksManifest>(antigravityManifest);
export const validateAntigravityEditFileArgs = ajvDraft07.compile<AntigravityEditFileArgs>({
  $ref: "antigravity-hooks#/definitions/AntigravityEditFileArgs",
});
export const validateAntigravityWriteFileArgs = ajvDraft07.compile<AntigravityWriteFileArgs>({
  $ref: "antigravity-hooks#/definitions/AntigravityWriteFileArgs",
});
export const validateAntigravityPostInvocationInput =
  ajvDraft07.compile<AntigravityPostInvocationInput>({
    $ref: "antigravity-hooks#/definitions/AntigravityPostInvocationInput",
  });
export const validateAntigravityPostInvocationOutput =
  ajvDraft07.compile<AntigravityPostInvocationOutput>({
    $ref: "antigravity-hooks#/definitions/AntigravityPostInvocationOutput",
  });
export const validateAntigravityPostToolUseInput = ajvDraft07.compile<AntigravityPostToolUseInput>({
  $ref: "antigravity-hooks#/definitions/AntigravityPostToolUseInput",
});
export const validateAntigravityPostToolUseOutput =
  ajvDraft07.compile<AntigravityPostToolUseOutput>({
    $ref: "antigravity-hooks#/definitions/AntigravityPostToolUseOutput",
  });

export const validateBenchReport = ajvDraft07.compile<HeadlessAgentBenchmarksSchema>(benchmarks);
export const validateOracleReport = ajvDraft07.compile<OracleMeasurementsSchema>(oracle);
export const validateCargoLock = ajvDraft07.compile<CargoLockSchema>(cargoLock);
export const validateNpmPackageManifest = ajvDraft07.compile<NpmPackageManifestSchema>(npmManifest);
export const validateVisualWidgets = ajv2020.compile<VisualWidgets>(widgets);
export const validateAgentPlugin = ajv2020.compile<AgentPluginsManifest>(agentPlugin);
