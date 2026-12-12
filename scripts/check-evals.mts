#!/usr/bin/env oxnode

import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { parse } from "yaml";
import { REPO_ROOT } from "./generated-inputs.mts";
import type { ClaudeEvalCase } from "./report-types.ts";
import { ajvDraft07, validateClaudeEvalCase, validateClaudeEvalResults } from "./validators.mts";

export const MCP_TOOL_PREFIX = "mcp__plugin_ast-codemap_ast-codemap__";
export const EVALS_DIR = join(REPO_ROOT, "claude", "ast-codemap", "evals");
export const EVAL_RESULTS_PATH = join(
  REPO_ROOT,
  "evals",
  "claude-plugin",
  "results",
  "latest.json",
);

export function loadRegisteredMcpTools(repoRoot: string = REPO_ROOT): Set<string> {
  const toolsDir = join(repoRoot, "docs", "_generated", "tools");
  const suffix = ".input.schema.json";
  const tools = readdirSync(toolsDir)
    .filter((name) => name.endsWith(suffix))
    .map((name) => name.slice(0, -suffix.length));
  if (tools.length === 0) {
    throw new Error(`No generated MCP tool input schemas found in ${toolsDir}`);
  }
  return new Set(tools);
}

export function validateEvalCases(
  evalsDir: string,
  registeredTools: ReadonlySet<string>,
): Map<string, ClaudeEvalCase> {
  const entries = readdirSync(evalsDir, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && entry.name !== "shared" && entry.name !== "results")
    .map((entry) => entry.name)
    .toSorted();

  const cases = new Map<string, ClaudeEvalCase>();
  const positivelyCovered = new Set<string>();
  const problems: string[] = [];

  for (const dirName of entries) {
    const caseDir = join(evalsDir, dirName);
    const casePath = join(caseDir, "case.yaml");
    if (!existsSync(casePath)) {
      problems.push(`${dirName}: missing case.yaml`);
      continue;
    }
    const parsed: unknown = parse(readFileSync(casePath, "utf8"));
    if (!validateClaudeEvalCase(parsed)) {
      problems.push(
        `${dirName}/case.yaml fails schema: ${ajvDraft07.errorsText(validateClaudeEvalCase.errors)}`,
      );
      continue;
    }
    if (parsed.name !== dirName) {
      problems.push(`${dirName}/case.yaml: name "${parsed.name}" does not match directory name`);
    }
    if (parsed.graders.length === 0) {
      problems.push(`${dirName}/case.yaml: must define at least one grader`);
    }
    const scaffold = parsed.context?.scaffold_script;
    if (scaffold !== undefined && !existsSync(join(caseDir, scaffold))) {
      problems.push(`${dirName}/case.yaml: scaffold_script "${scaffold}" does not exist`);
    }
    for (const grader of parsed.graders) {
      if (grader.type === "tool_used" && grader.tool?.startsWith(MCP_TOOL_PREFIX) === true) {
        const toolName = grader.tool.slice(MCP_TOOL_PREFIX.length);
        if (!registeredTools.has(toolName)) {
          problems.push(
            `${dirName}/case.yaml grader "${grader.name}": unknown MCP tool "${toolName}"`,
          );
        } else if ((grader.min ?? 1) >= 1) {
          positivelyCovered.add(toolName);
        }
      }
    }
    cases.set(dirName, parsed);
  }

  const negativeCase = cases.get("no-structure-question");
  if (negativeCase === undefined) {
    problems.push("missing required negative-control eval case: no-structure-question");
  } else {
    const forbiddenTools = new Set<string>();
    for (const grader of negativeCase.graders) {
      if (
        grader.type === "tool_used" &&
        grader.tool?.startsWith(MCP_TOOL_PREFIX) === true &&
        grader.min === 0 &&
        grader.max === 0
      ) {
        forbiddenTools.add(grader.tool.slice(MCP_TOOL_PREFIX.length));
      }
    }
    for (const tool of [...registeredTools].toSorted()) {
      if (!forbiddenTools.has(tool)) {
        problems.push(
          `no-structure-question/case.yaml is missing min: 0, max: 0 guard for MCP tool "${tool}"`,
        );
      }
    }
  }

  for (const tool of [...registeredTools].toSorted()) {
    if (!positivelyCovered.has(tool)) {
      problems.push(`no eval case positively tests MCP tool "${tool}"`);
    }
  }

  if (problems.length > 0) {
    throw new Error(`Claude plugin eval case validation failed:\n${problems.join("\n")}`);
  }
  return cases;
}

export function validateEvalResults(
  resultsRaw: unknown,
  expectedCaseNames: readonly string[],
): void {
  if (!validateClaudeEvalResults(resultsRaw)) {
    throw new Error(
      `eval results JSON fails schema: ${ajvDraft07.errorsText(validateClaudeEvalResults.errors)}`,
    );
  }
  const problems: string[] = [];
  if (resultsRaw.partial) {
    problems.push("eval run is marked partial: true");
  }
  const byName = new Map(resultsRaw.cases.map((entry) => [entry.name, entry]));
  for (const expectedName of expectedCaseNames) {
    const found = byName.get(expectedName);
    if (found === undefined) {
      problems.push(`results missing eval case "${expectedName}" (rerun \`npm run eval:plugin\`)`);
      continue;
    }
    const withRuns = found.arms.with;
    if (withRuns.length === 0) {
      problems.push(`${expectedName}: zero with-plugin runs recorded`);
      continue;
    }
    const graderCounts = new Map<string, { passed: number; total: number; unscored: boolean }>();
    for (const [index, run] of withRuns.entries()) {
      if (run.error !== null) {
        problems.push(`${expectedName} run #${String(index + 1)}: error "${run.error}"`);
      }
      if (!run.passed) {
        problems.push(
          `${expectedName} run #${String(index + 1)}: passed=false (score=${String(run.score)})`,
        );
      }
      for (const grader of run.graders) {
        const prev = graderCounts.get(grader.name) ?? {
          passed: 0,
          total: 0,
          unscored: !grader.scored,
        };
        graderCounts.set(grader.name, {
          passed: prev.passed + (grader.passed ? 1 : 0),
          total: prev.total + 1,
          unscored: prev.unscored || !grader.scored,
        });
      }
    }
    for (const [graderName, stats] of graderCounts) {
      if (stats.passed < stats.total) {
        const tag = stats.unscored ? " [scored: false]" : "";
        problems.push(
          `${expectedName} grader "${graderName}"${tag}: ${String(stats.passed)}/${String(stats.total)} passed`,
        );
      }
    }
  }
  if (problems.length > 0) {
    throw new Error(`Claude plugin eval results verification failed:\n${problems.join("\n")}`);
  }
}

export function sanitizeEvalJsonText(text: string): string {
  return text.replaceAll(`${REPO_ROOT}/`, "").replaceAll(REPO_ROOT, ".").replaceAll(homedir(), "~");
}

if (resolve(process.argv[1] ?? "") === import.meta.filename) {
  const sanitize = process.argv.includes("--sanitize");
  const registeredTools = loadRegisteredMcpTools();
  const cases = validateEvalCases(EVALS_DIR, registeredTools);
  if (!existsSync(EVAL_RESULTS_PATH)) {
    throw new Error(
      `Missing eval results file: ${EVAL_RESULTS_PATH} (run \`npm run eval:plugin\`)`,
    );
  }
  const originalText = readFileSync(EVAL_RESULTS_PATH, "utf8");
  const effectiveText = sanitize ? sanitizeEvalJsonText(originalText) : originalText;
  if (sanitize && effectiveText !== originalText) {
    writeFileSync(EVAL_RESULTS_PATH, effectiveText, "utf8");
  }
  const rawResults: unknown = JSON.parse(effectiveText);
  validateEvalResults(rawResults, [...cases.keys()]);
  console.log(
    `✓ Claude plugin evals verified (${String(cases.size)} cases covering ${String(registeredTools.size)} MCP tools)`,
  );
}
