import type { StopHookInput } from "@anthropic-ai/claude-agent-sdk";
import type { Diagnostic } from "vscode-languageserver-types";
import { runCommand } from "../commands/process.mts";
import { finding } from "../protocol/event.mts";
import type { Action } from "../protocol/event.mts";

function findings(_event: StopHookInput): Diagnostic[] {
  const result = runCommand(["cargo", "check", "--all-targets", "--locked"]);
  return result.status === 0
    ? []
    : [
        finding(
          "cargo-check",
          `\`cargo check --all-targets --locked\` reported errors:\n${result.output}`,
        ),
      ];
}

export const cargoCheck: Action<StopHookInput> = {
  name: "cargo-check",
  tools: [],
  runsAfter: [],
  decides:
    "Runs `cargo check --all-targets --locked` when the turn ends, and reports any Rust compiler errors it prints.",
  href: import.meta.url,
  findings,
};
