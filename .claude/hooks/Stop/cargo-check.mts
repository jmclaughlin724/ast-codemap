import type { StopHookInput } from "@anthropic-ai/claude-agent-sdk";
import type { Diagnostic } from "vscode-languageserver-types";
import { runCommand } from "../commands/process.mts";
import { finding } from "../protocol/event.mts";
import type { Action } from "../protocol/event.mts";

function findings(_event: StopHookInput): Diagnostic[] {
  const result = runCommand([
    "cargo",
    "clippy",
    "--all-targets",
    "--locked",
    "--",
    "-D",
    "warnings",
  ]);
  return result.status === 0
    ? []
    : [
        finding(
          "cargo-clippy",
          `\`cargo clippy --all-targets --locked -- -D warnings\` reported errors:\n${result.output}`,
        ),
      ];
}

export const cargoCheck: Action<StopHookInput> = {
  name: "cargo-check",
  tools: [],
  runsAfter: [],
  decides:
    "Runs `cargo clippy --all-targets --locked -- -D warnings` when the turn ends, and reports any Rust compiler or clippy errors it prints.",
  href: import.meta.url,
  findings,
};
