import { execFile, execFileSync } from "node:child_process";
import { promisify } from "node:util";
import type { DiagnosticsOutput } from "../docs/_generated/types/diagnostics.output.schema.ts";
import type { FileContextOutput } from "../docs/_generated/types/file_context.output.schema.ts";
import type { OwnershipOutput } from "../docs/_generated/types/ownership.output.schema.ts";
import { CODEMAP_BIN } from "./corpora.mts";
import { MAX_OUTPUT_BYTES } from "./generated-inputs.mts";
import {
  ajv2020,
  validateDiagnostics,
  validateFileContext,
  validateOwnership,
} from "./validators.mts";

const MAX_CHARS = String(MAX_OUTPUT_BYTES);
const execFileAsync = promisify(execFile);

export function indexFull(root: string): void {
  execFileSync(CODEMAP_BIN, ["index", "--full", "--root", root], {
    stdio: ["ignore", "ignore", "inherit"],
  });
}

export function codemapVersion(): string {
  return execFileSync(CODEMAP_BIN, ["--version"], { encoding: "utf8" }).trim();
}

export async function contextOf(root: string, path: string): Promise<FileContextOutput> {
  const { stdout } = await execFileAsync(
    CODEMAP_BIN,
    ["context", path, "--root", root, "--json", "--max-chars", MAX_CHARS],
    { encoding: "utf8", maxBuffer: MAX_OUTPUT_BYTES },
  );
  const context: unknown = JSON.parse(stdout);
  if (!validateFileContext(context)) {
    throw new Error(
      `codemap context ${path} --json fails its output schema: ${ajv2020.errorsText(validateFileContext.errors)}`,
    );
  }
  if (!context.coverage_complete) {
    throw new Error(
      `Incomplete context index coverage: ${context.index_notes.join(", ")} (${context.unparsed_count} unparsed, ${context.parse_error_count} parse errors)`,
    );
  }
  if (context.truncated) {
    throw new Error(`codemap context truncated its lists for ${path}`);
  }
  return context;
}

export function ownershipOf(root: string): OwnershipOutput {
  const ownership: unknown = JSON.parse(
    execFileSync(CODEMAP_BIN, ["owners", "--root", root, "--json", "--max-chars", MAX_CHARS], {
      encoding: "utf8",
      maxBuffer: MAX_OUTPUT_BYTES,
    }),
  );
  if (!validateOwnership(ownership)) {
    throw new Error(
      `codemap owners --json fails its output schema: ${ajv2020.errorsText(validateOwnership.errors)}`,
    );
  }
  if (!ownership.coverage_complete) {
    throw new Error(
      `Incomplete ownership index coverage: ${ownership.index_notes.join(", ")} (${ownership.unparsed_count} unparsed, ${ownership.parse_error_count} parse errors)`,
    );
  }
  if (ownership.truncated) {
    throw new Error("codemap owners truncated its lists");
  }
  return ownership;
}

export function diagnosticsOf(root: string): DiagnosticsOutput {
  const diagnostics: unknown = JSON.parse(
    execFileSync(CODEMAP_BIN, ["diagnostics", "--root", root, "--json", "--max-chars", MAX_CHARS], {
      encoding: "utf8",
      maxBuffer: MAX_OUTPUT_BYTES,
    }),
  );
  if (!validateDiagnostics(diagnostics)) {
    throw new Error(
      `codemap diagnostics --json fails its output schema: ${ajv2020.errorsText(validateDiagnostics.errors)}`,
    );
  }
  if (!diagnostics.coverage_complete) {
    throw new Error(
      `Incomplete diagnostics index coverage: ${diagnostics.index_notes.join(", ")} (${diagnostics.unparsed_count} unparsed, ${diagnostics.parse_error_count} parse errors)`,
    );
  }
  if (diagnostics.truncated) {
    throw new Error("codemap diagnostics truncated its lists");
  }
  return diagnostics;
}
