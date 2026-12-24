import { existsSync, realpathSync } from "node:fs";
import { dirname, extname, join } from "node:path";
import type { PostToolUseHookInput } from "@anthropic-ai/claude-agent-sdk";
import type { Diagnostic } from "vscode-languageserver-types";
import { validateCargoMetadata } from "../../../schema-validation.mts";
import { runCommand } from "../commands/process.mts";
import { PROJECT_ROOT, editedFiles, finding } from "../protocol/event.mts";
import type { Action } from "../protocol/event.mts";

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
  const metadata: unknown = JSON.parse(result.stdout);
  if (!validateCargoMetadata(metadata)) {
    return undefined;
  }
  const realManifest = realpathSync(manifest);
  return metadata.packages.find((pkg) => {
    try {
      return realpathSync(pkg.manifest_path) === realManifest;
    } catch {
      return pkg.manifest_path === manifest;
    }
  })?.edition;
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
    const result = runCommand(["rustfmt", "--edition", crateEdition, "--", ...group]);
    if (result.status !== 0) {
      found.push(
        finding(
          "rustfmt",
          `\`rustfmt --edition ${crateEdition} -- ${group.join(" ")}\` failed:\n${result.output}`,
        ),
      );
    }
  }
  return found;
}

function findings(event: PostToolUseHookInput): Diagnostic[] {
  return rustfmt(editedFiles(event).filter((file) => extname(file) === ".rs"));
}

export const format: Action<PostToolUseHookInput> = {
  name: "format",
  tools: ["Bash", "Edit", "Write", "NotebookEdit"],
  runsAfter: [],
  decides:
    "Runs `rustfmt` with each crate's edition on edited `.rs` files, or those listed in `tool_response.bashEditDiff.changedFiles`. The Oxcgen plugin formats every other file type.",
  href: import.meta.url,
  findings,
};
