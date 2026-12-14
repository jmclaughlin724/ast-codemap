import assert from "node:assert/strict";
import { join } from "node:path";
import { describe, it } from "node:test";
import { REPO_ROOT } from "./generated-inputs.mts";
import {
  assertReceiptCounts,
  compactPath,
  formatAsciiReceipt,
  formatCouplingLabel,
  parseReceiptArgs,
  validateReceiptRepo,
} from "./repo-receipt.mts";
import type { ReceiptData } from "./repo-receipt.mts";

void describe("repo-receipt formatting and invariants", () => {
  void it("compacts long hub, hotspot, and co-change paths without slicing numeric suffixes", () => {
    const sample: ReceiptData = {
      slug: "grafana-grafana",
      repoLabel: "grafana/grafana",
      subtitle: "Live local SQLite X-Ray",
      stats: [
        { label: "AST FILES", value: "18472" },
        { label: "TRACKED", value: "25943" },
        { label: "4 CLI CALLS", value: "543 ms" },
        { label: "LANGUAGES", value: "TYPESCRIPT · GO · JAVASCRIPT" },
      ],
      hubs: [
        {
          rank: 1,
          path: "public/app/features/alerting/unified/mockApi.ts",
          importers: 546,
          transitive: 549,
        },
        {
          rank: 2,
          path: "public/app/features/alerting/unified/utils/constants.ts",
          importers: 51,
          transitive: 184,
        },
      ],
      hotspot: {
        path: "public/app/features/alerting/unified/mockApi.ts",
        dependents: 549,
        tests: 32,
      },
      coupling: {
        a: "public/app/features/alerting/unified/gma-rule-list/rule-row/FolderPath.tsx",
        b: "public/app/features/alerting/unified/gma-rule-list/rule-row/FolderPath.test.tsx",
        degree: 87,
        shared: 42,
      },
      health: {
        cycles: 1,
        boundaries: 0,
        unresolved: 157,
        codeowners: "None",
      },
    };

    const ascii = formatAsciiReceipt(sample);
    const lines = ascii.trimEnd().split("\n");
    for (const line of lines) {
      assert.equal(
        line.length,
        76,
        `Expected 76-char receipt line, got ${String(line.length)}: ${line}`,
      );
    }
    assert.ok(ascii.includes("(546 direct · 549 reach)"));
    assert.ok(ascii.includes("(51 direct · 184 reach)"));
    assert.ok(ascii.includes("-> 549 deps · 32 tests"));
    assert.ok(ascii.includes("(87%)"));
    assert.ok(ascii.includes("4 CLI CALLS: 543 ms"));
  });

  void it("throws instead of silently slicing when a non-path field exceeds row width", () => {
    const oversized: ReceiptData = {
      slug: "overflow",
      repoLabel: "owner/repo",
      subtitle: "Live local SQLite X-Ray",
      stats: [
        { label: "AST FILES", value: "10" },
        { label: "TRACKED", value: "20" },
        { label: "4 CLI CALLS", value: "10 ms" },
        {
          label: "LANGUAGES",
          value: "TYPESCRIPT · JAVASCRIPT · RUST · PYTHON · GO · EXTRA-LONG-OVERFLOW",
        },
      ],
      hubs: [],
      hotspot: null,
      coupling: null,
      health: { cycles: 0, boundaries: 0, unresolved: 0, codeowners: "None" },
    };

    assert.throws(
      () => formatAsciiReceipt(oversized),
      (err: unknown) => err instanceof Error && err.message.includes("exceeds 72 chars"),
    );
  });

  void it("rejects indexed_files > tracked_files and subdirectory targets", () => {
    assert.throws(
      () => assertReceiptCounts(18472, 236, "grafana/grafana"),
      (err: unknown) => err instanceof Error && err.message.includes("exceeds git tracked files"),
    );
    assert.doesNotThrow(() => assertReceiptCounts(18472, 25943, "grafana/grafana"));
    assert.throws(
      () => validateReceiptRepo(join(REPO_ROOT, "scripts")),
      (err: unknown) => err instanceof Error && err.message.includes("not a git repository root"),
    );
    assert.equal(compactPath("a/b/c/file.ts", 10), "c/file.ts");
  });

  void it("parses CLI flags strictly before font loading and clamps long coupling labels", () => {
    assert.deepEqual(parseReceiptArgs(["--help"]), {
      help: true,
      allPresets: false,
      preset: undefined,
      targetDir: undefined,
    });
    assert.deepEqual(parseReceiptArgs(["--preset", "grafana"]), {
      help: false,
      allPresets: false,
      preset: "grafana",
      targetDir: undefined,
    });
    assert.deepEqual(parseReceiptArgs(["--preset", "vscode"]), {
      help: false,
      allPresets: false,
      preset: "vscode",
      targetDir: undefined,
    });
    assert.throws(() => parseReceiptArgs(["--unknown-flag"]));
    assert.throws(
      () => parseReceiptArgs(["--preset", "nope"]),
      (err: unknown) =>
        err instanceof Error && err.message.includes('expected "grafana" or "vscode"'),
    );
    assert.throws(() => parseReceiptArgs(["--all-presets", "/tmp/repo"]));
    assert.equal(formatCouplingLabel("src/a.ts", "src/b.ts"), "a.ts <-> b.ts");
    const clamped = formatCouplingLabel(
      "packages/very-long-module-implementation-name.ts",
      "packages/another-extremely-long-test-filename.spec.ts",
      36,
    );
    assert.ok(clamped.length <= 36);
    assert.ok(clamped.includes(" <-> "));
  });
});
