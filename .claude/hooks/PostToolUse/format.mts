/**
 * Formats the file an edit tool wrote, after `lint` fixed it. Oxfmt formats what it supports
 * through the repository's `format` script. A `.rs` file goes to `rustfmt` with its crate's edition
 * as `cargo metadata` resolves it, because `cargo fmt` formats every file of the crate, other
 * sessions' edits included, and `rustfmt` alone parses with the 2015 edition ("let chains are only
 * allowed in Rust 2024 or later", rustfmt 1.11.0 on `src/inventory.rs`).
 */

import { existsSync } from "node:fs";
import { dirname, extname, join } from "node:path";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import { Ajv } from "ajv";
import type { JSONSchemaType } from "ajv";
import type { Diagnostic } from "vscode-languageserver-types";
import { runCommand } from "../commands/process.mts";
import { PROJECT_ROOT, editedFile, finding } from "../protocol/event.mts";
import type { Action } from "../protocol/event.mts";

/**
 * The fields of `cargo metadata --format-version 1` this action reads: each package's manifest
 * and resolved edition (doc.rust-lang.org/cargo/commands/cargo-metadata.html, "JSON format").
 */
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

/** The nearest `Cargo.toml` at or above `dir`, inside the project. */
function crateManifest(dir: string): string | undefined {
  const manifest = join(dir, "Cargo.toml");
  if (existsSync(manifest)) {
    return manifest;
  }
  const parent = dirname(dir);
  return dir === PROJECT_ROOT || parent === dir ? undefined : crateManifest(parent);
}

/** The edition `cargo metadata` resolves for the package whose manifest is `manifest`. */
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

function rustfmt(file: string): Diagnostic[] {
  const manifest = crateManifest(dirname(file));
  const crateEdition = manifest === undefined ? undefined : edition(manifest);
  if (crateEdition === undefined) {
    return [
      finding(
        "edition",
        `${file}: \`cargo metadata\` resolved no edition for a package above it, so rustfmt cannot be given the crate's edition; run \`cargo fmt --all\`.`,
      ),
    ];
  }
  const result = runCommand(["rustfmt", "--edition", crateEdition, file]);
  return result.status === 0
    ? []
    : [
        finding(
          "rustfmt",
          `\`rustfmt --edition ${crateEdition} ${file}\` failed:\n${result.output}`,
        ),
      ];
}

function findings(event: PostToolUseHookInput): Diagnostic[] {
  const file = editedFile(event);
  if (file === undefined) {
    return [];
  }
  if (extname(file) === ".rs") {
    return rustfmt(file);
  }
  const result = runCommand([
    "npm",
    "run",
    "--silent",
    "format",
    "--",
    "--no-error-on-unmatched-pattern",
    file,
  ]);
  return result.status === 0
    ? []
    : [finding("oxfmt", `\`npm run format -- ${file}\` failed:\n${result.output}`)];
}

export const format: Action<PostToolUseHookInput> = {
  name: "format",
  tools: ["Edit", "Write", "NotebookEdit"],
  runsAfter: ["lint"],
  decides:
    "Formats the file an edit wrote: Oxfmt through the `format` script, or `rustfmt` with the crate's edition for a `.rs` file.",
  href: import.meta.url,
  findings,
};
