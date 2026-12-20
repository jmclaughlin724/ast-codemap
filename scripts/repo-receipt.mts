#!/usr/bin/env oxnode

import { execFileSync } from "node:child_process";
import type { ExecFileSyncOptionsWithStringEncoding } from "node:child_process";
import { existsSync, mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { basename, join, posix, resolve } from "node:path";
import { parseArgs } from "node:util";
import { render } from "takumi-js";
import type { FontLoader } from "takumi-js";
import { container, googleFonts, text } from "takumi-js/helpers";
import { ownershipOf } from "./codemap-queries.mts";
import { CODEMAP_BIN } from "./corpora.mts";
import { PALETTE, brandMark } from "./image-theme.ts";
import type { ImpactOutput } from "../docs/_generated/types/impact.output.schema.ts";
import {
  FONT_FAMILIES,
  GRAFANA_CORPUS,
  MAX_OUTPUT_BYTES,
  MONO,
  REPO_ROOT,
  VSCODE_CORPUS,
  VSCODE_REPO,
  readBrandIcons,
  readGitHubRepository,
  readVisualWidgets,
} from "./generated-inputs.mts";
import {
  ajv2020,
  validateDiagnostics,
  validateImpact,
  validateProjectInfo,
  validateRepoMap,
} from "./validators.mts";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`Receipt script must execute from a .mts module, got ${import.meta.filename}`);
}

const OUT_DIR = join(REPO_ROOT, "marketing", "assets", "receipts");
const GITHUB = readGitHubRepository();

const LOGO = readBrandIcons().logo;

export interface ReceiptStat {
  label: string;
  value: string;
}

export interface ReceiptHub {
  rank: number;
  path: string;
  importers: number;
  transitive: number;
}

export interface ReceiptData {
  slug: string;
  repoLabel: string;
  subtitle: string;
  stats: ReceiptStat[];
  hubs: ReceiptHub[];
  hotspot: {
    path: string;
    dependents: number;
    tests: number;
  } | null;
  coupling: {
    a: string;
    b: string;
    degree: number;
    shared: number;
  } | null;
  health: {
    cycles: number;
    boundaries: number;
    unresolved: number;
    codeowners: string;
  };
}

export function compactPath(p: string | undefined, maxLen: number): string {
  if (!p) return "N/A";
  if (maxLen < 2) {
    throw new Error(`compactPath maxLen must be >= 2, got ${String(maxLen)}`);
  }
  if (p.length <= maxLen) return p;
  const parts = p.split("/");
  for (let start = 1; start < parts.length; start += 1) {
    const candidate = parts.slice(start).join("/");
    if (candidate.length <= maxLen) {
      return candidate;
    }
  }
  const base = posix.basename(p);
  return base.length <= maxLen ? base : `${base.slice(0, maxLen - 1)}…`;
}

export function validateReceiptRepo(repoDir: string): string {
  const resolvedDir = realpathSync(resolve(repoDir));
  const topLevel = realpathSync(
    execFileSync("git", ["-C", resolvedDir, "rev-parse", "--show-toplevel"], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim(),
  );
  if (topLevel !== resolvedDir) {
    throw new Error(
      `Receipt target ${resolvedDir} is not a git repository root (git toplevel is ${topLevel})`,
    );
  }
  return resolvedDir;
}

export function assertReceiptCounts(
  indexedFiles: number,
  trackedFiles: number,
  repoLabel: string,
): void {
  if (trackedFiles <= 0) {
    throw new Error(`${repoLabel}: git ls-files returned ${String(trackedFiles)} tracked files`);
  }
  if (indexedFiles > trackedFiles) {
    throw new Error(
      `${repoLabel}: AST indexed_files (${String(indexedFiles)}) exceeds git tracked files (${String(trackedFiles)})`,
    );
  }
}

export function collectLiveReceipt(repoDir: string): ReceiptData {
  const resolvedDir = validateReceiptRepo(repoDir);
  const codemap: ExecFileSyncOptionsWithStringEncoding = {
    cwd: resolvedDir,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  };
  const t0 = performance.now();
  const map: unknown = JSON.parse(
    execFileSync(CODEMAP_BIN, ["map", "--limit", "5", "--json"], codemap),
  );
  if (!validateRepoMap(map)) {
    throw new Error(`codemap map --json: ${ajv2020.errorsText(validateRepoMap.errors)}`);
  }
  const diag: unknown = JSON.parse(execFileSync(CODEMAP_BIN, ["diagnostics", "--json"], codemap));
  if (!validateDiagnostics(diag)) {
    throw new Error(
      `codemap diagnostics --json: ${ajv2020.errorsText(validateDiagnostics.errors)}`,
    );
  }
  const owners = ownershipOf(resolvedDir);
  if (!map.coverage_complete || !diag.coverage_complete || diag.truncated) {
    throw new Error(
      "Cannot generate a repository receipt from incomplete diagnostics or index coverage",
    );
  }
  const topHub = map.files[0];
  let topImpact: ImpactOutput | null = null;
  if (topHub) {
    const impact: unknown = JSON.parse(
      execFileSync(CODEMAP_BIN, ["impact", topHub.path, "--json"], codemap),
    );
    if (!validateImpact(impact)) {
      throw new Error(`codemap impact --json: ${ajv2020.errorsText(validateImpact.errors)}`);
    }
    if (!impact.coverage_complete) throw new Error("Incomplete top hub impact coverage");
    topImpact = impact;
  }
  const queryMs = Math.round(performance.now() - t0);

  const project: unknown = JSON.parse(execFileSync(CODEMAP_BIN, ["project", "--json"], codemap));
  if (!validateProjectInfo(project)) {
    throw new Error(`codemap project --json: ${ajv2020.errorsText(validateProjectInfo.errors)}`);
  }
  const langs = Object.entries(project.languages)
    .toSorted(([, a], [, b]) => b - a)
    .slice(0, 3)
    .map(([lang]) => lang.toUpperCase());
  if (langs.length === 0) {
    throw new Error(`codemap project found no indexed source files in ${repoDir}`);
  }
  const tracked = execFileSync("git", ["-C", resolvedDir, "ls-files", "-z"], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  })
    .split("\0")
    .filter((p) => p.length > 0).length;

  const hubs: ReceiptHub[] = map.files.slice(0, 5).map((f, i) => ({
    rank: i + 1,
    path: f.path,
    importers: f.importers,
    transitive: f.transitive_dependents,
  }));

  const topCoupling = owners.couplings[0] ?? null;
  const repoName = basename(resolvedDir);
  let slug = repoName;
  let repoLabel = repoName;
  if (resolvedDir === realpathSync(REPO_ROOT) || repoName === GITHUB.repo) {
    slug = GITHUB.repo;
    repoLabel = `${GITHUB.owner}/${GITHUB.repo}`;
  } else if (existsSync(GRAFANA_CORPUS) && resolvedDir === realpathSync(GRAFANA_CORPUS)) {
    repoLabel = readVisualWidgets().corpus.repo;
    slug = repoLabel.replaceAll("/", "-");
  } else if (existsSync(VSCODE_CORPUS) && resolvedDir === realpathSync(VSCODE_CORPUS)) {
    repoLabel = VSCODE_REPO;
    slug = repoLabel.replaceAll("/", "-");
  }
  assertReceiptCounts(map.indexed_files, tracked, repoLabel);

  return {
    slug,
    repoLabel,
    subtitle: "Live local SQLite X-Ray",
    stats: [
      { label: "AST FILES", value: String(map.indexed_files) },
      { label: "TRACKED", value: String(tracked) },
      { label: "4 CLI CALLS", value: `${String(queryMs)} ms` },
      { label: "LANGUAGES", value: langs.join(" · ") },
    ],
    hubs,
    hotspot:
      topHub && topImpact
        ? {
            path: topHub.path,
            dependents: topImpact.total_dependents,
            tests: topImpact.total_tests,
          }
        : null,
    coupling: topCoupling
      ? {
          a: topCoupling.a,
          b: topCoupling.b,
          degree: topCoupling.degree,
          shared: topCoupling.shared_revisions,
        }
      : null,
    health: {
      cycles: diag.import_cycles.length,
      boundaries: diag.boundary_violations.length,
      unresolved: diag.unresolved_imports.length,
      codeowners: owners.codeowners_file ? "Detected" : "None",
    },
  };
}

export function formatAsciiReceipt(r: ReceiptData): string {
  const inner = 72;
  const hr = "─".repeat(inner + 2);
  const row = (s: string): string => {
    if (s.length > inner) {
      throw new Error(`Receipt row exceeds ${String(inner)} chars (${String(s.length)}): ${s}`);
    }
    return `│ ${s.padEnd(inner)} │`;
  };
  const headerPrefix = "AST-CODEMAP REPO X-RAY RECEIPT · ";
  const headerLabel = compactPath(r.repoLabel, inner - headerPrefix.length);
  const statRow1 = r.stats
    .slice(0, 2)
    .map((s) => `${s.label}: ${s.value}`)
    .join("   |   ");
  const statRow2 = r.stats
    .slice(2, 4)
    .map((s) => `${s.label}: ${s.value}`)
    .join("   |   ");
  const lines = [
    `┌${hr}┐`,
    row(`${headerPrefix}${headerLabel}`),
    `├${hr}┤`,
    row(statRow1),
    row(statRow2),
    `├${hr}┤`,
    row("TOP 5 PAGERANK ARCHITECTURAL HUBS"),
    ...r.hubs.map((h) => {
      const prefix = `  #${String(h.rank)} `;
      const suffix = ` (${String(h.importers)} direct · ${String(h.transitive)} reach)`;
      const path = compactPath(h.path, inner - prefix.length - suffix.length);
      return row(`${prefix}${path}${suffix}`);
    }),
    `├${hr}┤`,
  ];
  if (r.hotspot) {
    const prefix = "HOTSPOT: ";
    const suffix = ` -> ${String(r.hotspot.dependents)} deps · ${String(r.hotspot.tests)} tests`;
    const path = compactPath(r.hotspot.path, inner - prefix.length - suffix.length);
    lines.push(row(`${prefix}${path}${suffix}`));
  }
  if (r.coupling) {
    const prefix = "CO-CHANGE: ";
    const mid = " <-> ";
    const suffix = ` (${String(r.coupling.degree)}%)`;
    const budget = inner - prefix.length - mid.length - suffix.length;
    const pathA = compactPath(r.coupling.a, Math.floor(budget / 2));
    const pathB = compactPath(r.coupling.b, budget - pathA.length);
    lines.push(row(`${prefix}${pathA}${mid}${pathB}${suffix}`));
  }
  lines.push(`├${hr}┤`);
  lines.push(
    row(
      `HEALTH: ${String(r.health.cycles)} cycles · ${String(r.health.boundaries)} boundary errs · ${String(r.health.unresolved)} unresolved`,
    ),
  );
  lines.push(row("Generate yours: codemap init --local && codemap map"));
  lines.push(`└${hr}┘`);
  return `${lines.join("\n")}\n`;
}

export function formatCouplingLabel(a: string, b: string, maxChars = 36): string {
  const separator = " <-> ";
  const full = `${basename(a)}${separator}${basename(b)}`;
  if (full.length <= maxChars) {
    return full;
  }
  const budget = Math.max(4, Math.floor((maxChars - separator.length) / 2));
  const clampName = (name: string): string =>
    name.length <= budget ? name : `${name.slice(0, budget - 1)}…`;
  return `${clampName(basename(a))}${separator}${clampName(basename(b))}`;
}

export type ReceiptPreset = "grafana" | "vscode";

export interface ReceiptCliOptions {
  help: boolean;
  allPresets: boolean;
  preset: ReceiptPreset | undefined;
  targetDir: string | undefined;
}

export function parseReceiptArgs(argv: readonly string[]): ReceiptCliOptions {
  const { values, positionals } = parseArgs({
    args: [...argv],
    strict: true,
    allowPositionals: true,
    options: {
      help: { type: "boolean", short: "h", default: false },
      "all-presets": { type: "boolean", default: false },
      preset: { type: "string" },
    },
  });
  let preset: ReceiptPreset | undefined;
  if (values.preset !== undefined) {
    if (values.preset !== "grafana" && values.preset !== "vscode") {
      throw new Error(`Unknown --preset ${values.preset}; expected "grafana" or "vscode".`);
    }
    preset = values.preset;
  }
  if (positionals.length > 1) {
    throw new Error(`Expected at most one repository path, got ${String(positionals.length)}.`);
  }
  if ((values["all-presets"] || preset !== undefined) && positionals.length > 0) {
    throw new Error("Cannot combine --preset/--all-presets with a positional repository path.");
  }
  return {
    help: values.help,
    allPresets: values["all-presets"],
    preset,
    targetDir: positionals[0],
  };
}

function buildReceiptCard(r: ReceiptData) {
  const healthy = r.health.cycles === 0 && r.health.boundaries === 0 && r.health.unresolved === 0;

  return container({
    style: {
      width: 1200,
      height: 675,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 44,
      paddingRight: 44,
      paddingTop: 32,
      paddingBottom: 28,
    },
    children: [
      container({
        style: {
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          paddingBottom: 16,
          borderBottom: `1.5px dashed ${PALETTE.border}`,
        },
        children: [
          brandMark(LOGO, r.repoLabel, { logo: 44, font: 38, gap: 16 }),
          container({
            style: {
              display: "flex",
              alignItems: "center",
              backgroundColor: healthy ? PALETTE.greenTint : PALETTE.brandTint,
              border: `1.5px solid ${healthy ? PALETTE.greenBorder : PALETTE.brandBorder}`,
              borderRadius: 999,
              paddingLeft: 18,
              paddingRight: 18,
              paddingTop: 8,
              paddingBottom: 8,
            },
            children: [
              text(
                healthy
                  ? "0 CYCLES"
                  : `${String(r.health.cycles)} CYCLES · ${String(r.health.boundaries)} ERR`,
                {
                  color: healthy ? PALETTE.green : PALETTE.brandBright,
                  fontFamily: MONO,
                  fontSize: 16,
                  fontWeight: 600,
                },
              ),
            ],
          }),
        ],
      }),

      container({
        style: { display: "flex", gap: 14, marginTop: 16 },
        children: r.stats.map((s) =>
          container({
            style: {
              flex: 1,
              display: "flex",
              flexDirection: "column",
              gap: 4,
              backgroundColor: PALETTE.card,
              border: `1px solid ${PALETTE.border}`,
              borderRadius: 12,
              paddingLeft: 18,
              paddingRight: 18,
              paddingTop: 12,
              paddingBottom: 12,
            },
            children: [
              text(s.label, {
                color: PALETTE.dim,
                fontFamily: MONO,
                fontSize: 15,
                fontWeight: 600,
              }),
              text(s.value, {
                color: PALETTE.ink,
                fontFamily: MONO,
                fontSize: 26,
                fontWeight: 600,
              }),
            ],
          }),
        ),
      }),

      container({
        style: { display: "flex", gap: 18, flex: 1, marginTop: 16, marginBottom: 16 },
        children: [
          container({
            style: {
              flex: 1.32,
              display: "flex",
              flexDirection: "column",
              backgroundColor: PALETTE.terminal,
              border: `1px solid ${PALETTE.border}`,
              borderRadius: 14,
              padding: 18,
            },
            children: [
              text("TOP 5 PAGERANK HUBS", {
                color: PALETTE.brandBright,
                fontFamily: MONO,
                fontSize: 15,
                fontWeight: 600,
                letterSpacing: "0.06em",
              }),
              container({
                style: {
                  flex: 1,
                  display: "flex",
                  flexDirection: "column",
                  gap: 9,
                  marginTop: 12,
                },
                children: r.hubs.map((h) =>
                  container({
                    style: {
                      flex: 1,
                      display: "flex",
                      justifyContent: "space-between",
                      alignItems: "center",
                      backgroundColor: PALETTE.card,
                      border: `1px solid ${PALETTE.borderSoft}`,
                      borderRadius: 10,
                      paddingLeft: 16,
                      paddingRight: 16,
                    },
                    children: [
                      container({
                        style: { display: "flex", alignItems: "center", gap: 12 },
                        children: [
                          text(`#${String(h.rank)}`, {
                            color: PALETTE.brandBright,
                            fontFamily: MONO,
                            fontSize: 19,
                            fontWeight: 600,
                          }),
                          text(compactPath(h.path, 35), {
                            color: PALETTE.ink,
                            fontFamily: MONO,
                            fontSize: 17,
                            fontWeight: 600,
                          }),
                        ],
                      }),
                      text(`${String(h.transitive)} reach`, {
                        color: PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 17,
                        fontWeight: 500,
                      }),
                    ],
                  }),
                ),
              }),
            ],
          }),

          container({
            style: { flex: 0.92, display: "flex", flexDirection: "column", gap: 14 },
            children: [
              container({
                style: {
                  flex: 1,
                  display: "flex",
                  flexDirection: "column",
                  justifyContent: "space-between",
                  backgroundColor: PALETTE.card,
                  border: `1.5px solid ${PALETTE.brandBorder}`,
                  borderRadius: 14,
                  padding: 20,
                },
                children: [
                  text("BLAST-RADIUS HOTSPOT", {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 15,
                    fontWeight: 600,
                    letterSpacing: "0.06em",
                  }),
                  text(compactPath(r.hotspot?.path, 28), {
                    color: PALETTE.ink,
                    fontFamily: MONO,
                    fontSize: 20,
                    fontWeight: 600,
                  }),
                  text(
                    r.hotspot
                      ? `${String(r.hotspot.dependents)} deps · ${String(r.hotspot.tests)} tests`
                      : "Run on indexed repo",
                    {
                      color: PALETTE.green,
                      fontFamily: MONO,
                      fontSize: 20,
                      fontWeight: 600,
                    },
                  ),
                ],
              }),
              container({
                style: {
                  flex: 1,
                  display: "flex",
                  flexDirection: "column",
                  justifyContent: "space-between",
                  backgroundColor: PALETTE.card,
                  border: `1px solid ${PALETTE.border}`,
                  borderRadius: 14,
                  padding: 20,
                },
                children: [
                  text("TOP GIT CO-CHANGE", {
                    color: PALETTE.amber,
                    fontFamily: MONO,
                    fontSize: 15,
                    fontWeight: 600,
                    letterSpacing: "0.06em",
                  }),
                  text(
                    r.coupling
                      ? formatCouplingLabel(r.coupling.a, r.coupling.b)
                      : "No high-frequency pair",
                    {
                      color: PALETTE.ink,
                      fontFamily: MONO,
                      fontSize: 20,
                      fontWeight: 600,
                    },
                  ),
                  text(
                    r.coupling
                      ? `${String(r.coupling.degree)}% coupled · ${String(r.coupling.shared)} commits`
                      : `CODEOWNERS: ${r.health.codeowners}`,
                    {
                      color: PALETTE.muted,
                      fontFamily: MONO,
                      fontSize: 18,
                      fontWeight: 500,
                    },
                  ),
                ],
              }),
            ],
          }),
        ],
      }),

      container({
        style: {
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          paddingTop: 14,
          borderTop: `1.5px dashed ${PALETTE.border}`,
        },
        children: [
          text("codemap init --local && codemap map", {
            color: PALETTE.muted,
            fontFamily: MONO,
            fontSize: 17,
            fontWeight: 500,
          }),
          text(`github.com/${GITHUB.owner}/${GITHUB.repo}`, {
            color: PALETTE.brandBright,
            fontFamily: MONO,
            fontSize: 17,
            fontWeight: 600,
          }),
        ],
      }),
    ],
  });
}

async function emitReceipt(fonts: FontLoader[], receipt: ReceiptData): Promise<void> {
  mkdirSync(OUT_DIR, { recursive: true });
  const ascii = formatAsciiReceipt(receipt);
  const txtPath = join(OUT_DIR, `xray-receipt-${receipt.slug}.txt`);
  const pngPath = join(OUT_DIR, `xray-receipt-${receipt.slug}.png`);

  writeFileSync(txtPath, ascii, "utf8");
  const buf = await render(buildReceiptCard(receipt), {
    fonts,
    format: "png",
    width: 1200,
    height: 675,
  });
  writeFileSync(pngPath, buf);

  console.log(ascii);
  console.log(`✓ Wrote ${txtPath}`);
  console.log(`✓ Wrote ${pngPath} (1200×675, ${(buf.length / 1024).toFixed(1)} KB)\n`);
}

async function main(): Promise<void> {
  const opts = parseReceiptArgs(process.argv.slice(2));
  if (opts.help) {
    console.log(
      "Usage: oxnode ./scripts/repo-receipt.mts [--all-presets | --preset grafana | --preset vscode | <repo-dir>]",
    );
    return;
  }
  const needGrafana = opts.allPresets || opts.preset === "grafana";
  const needVscode = opts.allPresets || opts.preset === "vscode";
  if (needGrafana && !existsSync(join(GRAFANA_CORPUS, ".git"))) {
    throw new Error(
      `Missing ${join(GRAFANA_CORPUS, ".git")} — run \`cargo run --release --example agent_vs_codemap\` to clone the pinned grafana/grafana corpus.`,
    );
  }
  if (needVscode && !existsSync(join(VSCODE_CORPUS, ".git"))) {
    throw new Error(
      `Missing ${join(VSCODE_CORPUS, ".git")} — run \`npm run bench:resources\` to clone the pinned microsoft/vscode corpus.`,
    );
  }
  const fonts = await googleFonts(FONT_FAMILIES);

  if (opts.allPresets || opts.preset !== undefined) {
    if (opts.allPresets) {
      await emitReceipt(fonts, collectLiveReceipt(REPO_ROOT));
    }
    if (needGrafana) {
      await emitReceipt(fonts, collectLiveReceipt(GRAFANA_CORPUS));
    }
    if (needVscode) {
      await emitReceipt(fonts, collectLiveReceipt(VSCODE_CORPUS));
    }
    return;
  }

  const targetDir = opts.targetDir !== undefined ? resolve(opts.targetDir) : REPO_ROOT;
  await emitReceipt(fonts, collectLiveReceipt(targetDir));
}

if (resolve(process.argv[1] ?? "") === import.meta.filename) {
  await main();
}
