import { existsSync } from "node:fs";
import { dirname, extname, join } from "node:path";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import { Ajv } from "ajv";
import type { JSONSchemaType } from "ajv";
import type { Diagnostic } from "vscode-languageserver-types";
import { runCommand } from "../commands/process.mts";
import { PROJECT_ROOT, editedFiles, finding } from "../protocol/event.mts";
import type { Action } from "../protocol/event.mts";

interface CargoMetadata {
  packages: { manifest_path: string; edition: string }[];
}

const metadataSchema: JSONSchemaType<CargoMetadata> = {
  type: "object",
  required: ["packages"],
  properties: {
    packages: {
      type: "array",
      items: {
        type: "object",
        required: ["manifest_path", "edition"],
        properties: { manifest_path: { type: "string" }, edition: { type: "string" } },
      },
    },
  },
};
const decodeMetadata = new Ajv().compile(metadataSchema);

function crateManifest(dir: string): string | undefined {
  const manifest = join(dir, "Cargo.toml");
  if (existsSync(manifest)) {
    return manifest;
  }
  const parent = dirname(dir);
  return dir === PROJECT_ROOT || parent === dir ? undefined : crateManifest(parent);
}

function edition(manifest: string): string | undefined {
  const result = runCommand([
    "cargo",
    "metadata",
    "--no-deps",
    "--format-version",
    "1",
    "--manifest-path",
    manifest,
  ]);
  if (result.status !== 0) {
    return undefined;
  }
  const metadata: unknown = JSON.parse(result.output);
  if (!decodeMetadata(metadata)) {
    return undefined;
  }
  return metadata.packages.find((pkg) => pkg.manifest_path === manifest)?.edition;
}

function rustfmt(files: string[]): Diagnostic[] {
  const crates = files.map((file) => ({ file, manifest: crateManifest(dirname(file)) }));
  const manifests = [
    ...new Set(crates.flatMap((crate) => (crate.manifest === undefined ? [] : [crate.manifest]))),
  ];
  const editions = new Map(manifests.map((manifest) => [manifest, edition(manifest)]));
  const groups = new Map<string, string[]>();
  const found: Diagnostic[] = [];
  for (const { file, manifest } of crates) {
    const crateEdition = manifest === undefined ? undefined : editions.get(manifest);
    if (crateEdition === undefined) {
      found.push(
        finding(
          "edition",
          `${file}: \`cargo metadata\` resolved no edition for a package above it, so rustfmt cannot be given the crate's edition; run \`cargo fmt --all\`.`,
        ),
      );
    } else {
      groups.set(crateEdition, [...(groups.get(crateEdition) ?? []), file]);
    }
  }
  for (const [crateEdition, group] of groups) {
    const result = runCommand(["rustfmt", "--edition", crateEdition, ...group]);
    if (result.status !== 0) {
      found.push(
        finding(
          "rustfmt",
          `\`rustfmt --edition ${crateEdition} ${group.join(" ")}\` failed:\n${result.output}`,
        ),
      );
    }
  }
  return found;
}

function oxfmt(files: string[]): Diagnostic[] {
  if (files.length === 0) {
    return [];
  }
  const result = runCommand([
    "npm",
    "run",
    "--silent",
    "format",
    "--",
    "--no-error-on-unmatched-pattern",
    ...files,
  ]);
  return result.status === 0
    ? []
    : [finding("oxfmt", `\`npm run format -- ${files.join(" ")}\` failed:\n${result.output}`)];
}

function findings(event: PostToolUseHookInput): Diagnostic[] {
  const files = editedFiles(event);
  return [
    ...rustfmt(files.filter((file) => extname(file) === ".rs")),
    ...oxfmt(files.filter((file) => extname(file) !== ".rs")),
  ];
}

export const format: Action<PostToolUseHookInput> = {
  name: "format",
  tools: ["Bash", "Edit", "Write", "NotebookEdit"],
  runsAfter: ["lint"],
  decides:
    "Formats the file an edit wrote, or the files a Bash command changed as Claude Code lists them in `tool_response.bashEditDiff.changedFiles`: Oxfmt through the `format` script, and `rustfmt` with each crate's edition for `.rs` files.",
  href: import.meta.url,
  findings,
};
