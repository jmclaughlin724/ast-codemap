import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  EVALS_DIR,
  loadHookTransportMcpTools,
  loadRegisteredMcpTools,
  sanitizeEvalJsonText,
  validateEvalCases,
  validateEvalResults,
} from "./check-evals.mts";
import type { ClaudeEvalResults } from "./report-types.ts";

function sampleEvalResults(
  caseNames: readonly string[],
  unscoredPassed: boolean,
): ClaudeEvalResults {
  return {
    schemaVersion: 1,
    claudeVersion: "2.1.340",
    startedAt: "2026-12-11T00:00:00.000Z",
    durationSeconds: 30,
    costUsd: 0.5,
    partial: false,
    suite: {
      root: "claude/ast-codemap",
      ablation: "with-without",
      threshold: 0.66,
      concurrency: 1,
    },
    cases: caseNames.map((name) => ({
      name,
      dir: `evals/${name}`,
      source: "case_yaml",
      promptMarkdown: "prompt",
      runsPerCase: 1,
      timeoutSeconds: 120,
      maxTurns: 8,
      arms: {
        with: [
          {
            score: 1,
            passed: true,
            turns: 2,
            costUsd: 0.1,
            judgeCostUsd: 0,
            durationSeconds: 5,
            startedAt: "2026-12-11T00:00:00.000Z",
            error: null,
            graders: [
              {
                name: "tool-indicator",
                passed: unscoredPassed,
                weight: 1,
                explanation: unscoredPassed ? "called 1x" : "called 0x",
                withOnly: true,
                scored: false,
              },
              {
                name: "answer-check",
                passed: true,
                weight: 1,
                explanation: "matched",
                withOnly: false,
                scored: true,
              },
            ],
          },
        ],
      },
      aggregates: {
        score: 1,
        passRate: 1,
      },
    })),
    aggregates: {
      casesTotal: caseNames.length,
      casesPassed: caseNames.length,
      overallScore: 1,
      overallPassRate: 1,
    },
  };
}

void describe("Claude plugin eval suite verification", () => {
  void it("validates all repository case.yaml definitions cover 100% of registered MCP tools", () => {
    const tools = loadRegisteredMcpTools();
    const hookTools = loadHookTransportMcpTools();
    assert.equal(tools.size, 9);
    assert.deepEqual([...hookTools], ["hook_evaluate"]);
    const cases = validateEvalCases(EVALS_DIR, tools, hookTools);
    assert.ok(cases.size >= 8);
    assert.ok(cases.has("check-edits"));
    assert.ok(cases.has("no-structure-question"));
    assert.ok(cases.has("rename-callers"));
  });

  void it("fails closed on scored: false 0/N grader failures and missing cases", () => {
    const names = ["impact-question", "rename-callers"];
    assert.doesNotThrow(() => {
      validateEvalResults(sampleEvalResults(names, true), names);
    });
    assert.throws(
      () => {
        validateEvalResults(sampleEvalResults(names, false), names);
      },
      (err: unknown) => err instanceof Error && err.message.includes("[scored: false]: 0/1 passed"),
    );
    assert.throws(
      () => {
        validateEvalResults(sampleEvalResults(["impact-question"], true), names);
      },
      (err: unknown) =>
        err instanceof Error && err.message.includes('missing eval case "rename-callers"'),
    );

    const skipped = sampleEvalResults(names, true);
    const firstRun = skipped.cases[0]?.arms.with[0];
    if (firstRun !== undefined) {
      firstRun.skippedPaidGraders = true;
    }
    assert.throws(
      () => {
        validateEvalResults(skipped, names);
      },
      (err: unknown) => err instanceof Error && err.message.includes("skippedPaidGraders is true"),
    );

    const missingDeclared = sampleEvalResults(names, true);
    assert.throws(
      () => {
        validateEvalResults(
          missingDeclared,
          names,
          new Map([
            ["impact-question", ["tool-indicator", "answer-check", "required-extra"]],
            ["rename-callers", ["tool-indicator", "answer-check"]],
          ]),
        );
      },
      (err: unknown) =>
        err instanceof Error && err.message.includes('missing declared grader "required-extra"'),
    );

    const duplicated = sampleEvalResults(["impact-question", "impact-question"], true);
    assert.throws(
      () => {
        validateEvalResults(duplicated, ["impact-question"]);
      },
      (err: unknown) =>
        err instanceof Error && err.message.includes('duplicate eval case "impact-question"'),
    );
  });

  void it("sanitizeEvalJsonText strips both POSIX and JSON-escaped Windows host paths", () => {
    const winRepo = "C:\\Users\\dev\\ast-codemap";
    const winHome = "C:\\Users\\dev";
    const raw = JSON.stringify({
      file: `${winRepo}\\src\\lib.rs`,
      home: `${winHome}\\.claude`,
    });
    const sanitized = sanitizeEvalJsonText(raw, winRepo, winHome);
    assert.equal(sanitized.includes("Users"), false);
    assert.equal(sanitized.includes("src\\\\lib.rs"), true);
    assert.equal(sanitized.includes("~\\\\.claude"), true);
  });
});
