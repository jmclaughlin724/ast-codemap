#!/usr/bin/env oxnode
/**
 * Generate a shareable "Repo X-Ray Receipt" (both copy-pasteable Unicode ASCII
 * and a 1200×675 Runlit-styled PNG card) for any codemap-indexed git repository,
 * or for the pinned facebook/react benchmark corpus.
 *
 * Usage:
 *   npm run marketing:receipt                        # live run on this repo (ast-codemap)
 *   npm run marketing:receipt -- /path/to/repo       # live run on any initialized git repo
 *   npm run marketing:receipt -- --preset react      # live run on the pinned facebook/react bench corpus
 *   npm run marketing:receipt -- --all-presets       # generate both ast-codemap + facebook/react
 */

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { Ajv2020 } from "ajv/dist/2020.js";
import { render } from "takumi-js";
import type { FontLoader } from "takumi-js";
import { container, googleFonts, image, text } from "takumi-js/helpers";
import diagnosticsOutputSchema from "../docs/_generated/tools/diagnostics.output.schema.json" with { type: "json" };
import impactOutputSchema from "../docs/_generated/tools/impact.output.schema.json" with { type: "json" };
import ownershipOutputSchema from "../docs/_generated/tools/ownership.output.schema.json" with { type: "json" };
import repoMapOutputSchema from "../docs/_generated/tools/repo_map.output.schema.json" with { type: "json" };
import type { DiagnosticsOutputSchema } from "../docs/_generated/types/diagnostics.output.schema.d.ts";
import type { ImpactOutputSchema } from "../docs/_generated/types/impact.output.schema.d.ts";
import type { OwnershipOutputSchema } from "../docs/_generated/types/ownership.output.schema.d.ts";
import type { RepoMapOutputSchema } from "../docs/_generated/types/repo_map.output.schema.d.ts";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(`Receipt script must execute from a .mts module, got ${import.meta.filename}`);
}

const REPO_ROOT = resolve(import.meta.dirname, "..");
const OUT_DIR = join(REPO_ROOT, "marketing", "assets", "receipts");
const CODEMAP_BIN = join(REPO_ROOT, "scripts", "codemap");
const REACT_CORPUS = join(REPO_ROOT, "target", "bench", "react");

const LOGO_URI = `data:image/svg+xml;base64,${Buffer.from(
  readFileSync(join(REPO_ROOT, "public", "logo.svg"), "utf8"),
  "utf8",
).toString("base64")}`;

const PALETTE = {
  bg: "#0E0E0D",
  terminal: "#0A0A09",
  card: "#151513",
  cardInset: "#1B1B18",
  border: "#2A2925",
  borderSoft: "#22211E",
  ink: "#F2F1EC",
  muted: "#B4B2AA",
  dim: "#828078",
  brand: "#F26A1B",
  brandBright: "#FF8A47",
  brandTint: "rgba(242, 106, 27, 0.16)",
  brandBorder: "rgba(242, 106, 27, 0.45)",
  green: "#34B374",
  greenTint: "rgba(52, 179, 116, 0.15)",
  greenBorder: "rgba(52, 179, 116, 0.45)",
  amber: "#E2A632",
};

const DISPLAY = '"Hanken Grotesk"';
const MONO = '"IBM Plex Mono"';

const ajv = new Ajv2020({ strict: false, allErrors: true });
const validateRepoMap = ajv.compile<RepoMapOutputSchema>(repoMapOutputSchema);
const validateDiagnostics = ajv.compile<DiagnosticsOutputSchema>(diagnosticsOutputSchema);
const validateOwnership = ajv.compile<OwnershipOutputSchema>(ownershipOutputSchema);
const validateImpact = ajv.compile<ImpactOutputSchema>(impactOutputSchema);

interface ReceiptStat {
  label: string;
  value: string;
}

interface ReceiptHub {
  rank: number;
  path: string;
  importers: number;
  transitive: number;
}

interface ReceiptData {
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

function slugify(name: string): string {
  const lower = name.toLowerCase();
  let out = "";
  let prevDash = true;
  for (let i = 0; i < lower.length; i += 1) {
    const code = lower.charCodeAt(i);
    const isAlphaNum = (code >= 97 && code <= 122) || (code >= 48 && code <= 57);
    if (isAlphaNum) {
      out += lower.charAt(i);
      prevDash = false;
    } else if (!prevDash) {
      out += "-";
      prevDash = true;
    }
  }
  return out.endsWith("-") ? out.slice(0, -1) : out;
}

function compactPath(p: string | undefined, maxLen = 24): string {
  if (!p) return "N/A";
  const prefix = "compiler/.../";
  const cleaned = p.startsWith(prefix) ? p.slice(prefix.length) : p;
  if (cleaned.length <= maxLen) return cleaned;
  const parts = cleaned.split("/");
  if (parts.length >= 2) {
    const tail = parts.slice(-2).join("/");
    if (tail.length <= maxLen) return tail;
    const base = parts[parts.length - 1] ?? cleaned;
    return base.length <= maxLen ? base : `${base.slice(0, maxLen - 1)}…`;
  }
  return `${cleaned.slice(0, maxLen - 1)}…`;
}

function runCodemapRaw(repoDir: string, args: string[]): string {
  return execFileSync(CODEMAP_BIN, args, {
    cwd: repoDir,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });
}

function collectLiveReceipt(repoDir: string): ReceiptData {
  const t0 = performance.now();
  const map: unknown = JSON.parse(runCodemapRaw(repoDir, ["map", "--limit", "5", "--json"]));
  if (!validateRepoMap(map)) {
    throw new Error(`codemap map --json: ${ajv.errorsText(validateRepoMap.errors)}`);
  }
  const diag: unknown = JSON.parse(runCodemapRaw(repoDir, ["diagnostics", "--json"]));
  if (!validateDiagnostics(diag)) {
    throw new Error(`codemap diagnostics --json: ${ajv.errorsText(validateDiagnostics.errors)}`);
  }
  const owners: unknown = JSON.parse(runCodemapRaw(repoDir, ["owners", "--json"]));
  if (!validateOwnership(owners)) {
    throw new Error(`codemap owners --json: ${ajv.errorsText(validateOwnership.errors)}`);
  }
  const topHub = map.files[0];
  let topImpact: ImpactOutputSchema | null = null;
  if (topHub) {
    try {
      const impact: unknown = JSON.parse(runCodemapRaw(repoDir, ["impact", topHub.path, "--json"]));
      topImpact = validateImpact(impact) ? impact : null;
    } catch {
      topImpact = null;
    }
  }
  const queryMs = Math.round(performance.now() - t0);

  const langs = Array.from(new Set(map.files.map((f) => f.lang).filter((l) => l.length > 0)))
    .slice(0, 3)
    .map((l) => l.toUpperCase());

  const hubs: ReceiptHub[] = map.files.slice(0, 5).map((f, i) => ({
    rank: i + 1,
    path: f.path,
    importers: f.importers,
    transitive: f.transitive_dependents,
  }));

  const topCoupling = owners.couplings[0] ?? null;
  const resolvedDir = resolve(repoDir);
  const repoName = basename(resolvedDir);
  let slug = slugify(repoName);
  let repoLabel = repoName;
  if (resolvedDir === REPO_ROOT || repoName === "ast-codemap") {
    slug = "ast-codemap";
    repoLabel = "jmclaughlin724/ast-codemap";
  } else if (resolvedDir === REACT_CORPUS) {
    slug = "facebook-react";
    repoLabel = "facebook/react";
  }

  return {
    slug,
    repoLabel,
    subtitle: "Live local SQLite X-Ray",
    stats: [
      { label: "AST FILES", value: String(map.indexed_files) },
      { label: "TRACKED", value: String(owners.files.length || map.indexed_files) },
      { label: "QUERY TIME", value: `${String(queryMs)} ms` },
      { label: "LANGUAGES", value: langs.length > 0 ? langs.join(" · ") : "POLYGLOT" },
    ],
    hubs,
    hotspot: topHub
      ? {
          path: topHub.path,
          dependents: topImpact ? topImpact.total_dependents : topHub.transitive_dependents,
          tests: topImpact ? topImpact.tests.length : 0,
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
      codeowners: owners.codeowners_file ? "Detected" : "100% Local",
    },
  };
}

function formatAsciiReceipt(r: ReceiptData): string {
  const inner = 72;
  const hr = "─".repeat(inner + 2);
  const row = (s: string): string => `│ ${s.slice(0, inner).padEnd(inner)} │`;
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
    row(`AST-CODEMAP REPO X-RAY RECEIPT · ${r.repoLabel}`),
    `├${hr}┤`,
    row(statRow1),
    row(statRow2),
    `├${hr}┤`,
    row("TOP 5 PAGERANK ARCHITECTURAL HUBS"),
    ...r.hubs.map((h) =>
      row(
        `  #${String(h.rank)} ${h.path} (${String(h.importers)} direct · ${String(h.transitive)} reach)`,
      ),
    ),
    `├${hr}┤`,
  ];
  if (r.hotspot) {
    lines.push(
      row(
        `HOTSPOT: ${r.hotspot.path} -> ${String(r.hotspot.dependents)} deps · ${String(r.hotspot.tests)} tests`,
      ),
    );
  }
  if (r.coupling) {
    lines.push(
      row(`CO-CHANGE: ${r.coupling.a} <-> ${r.coupling.b} (${String(r.coupling.degree)}%)`),
    );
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
          container({
            style: { display: "flex", alignItems: "center", gap: 16 },
            children: [
              image({ src: LOGO_URI, width: 44, height: 44 }),
              text(r.repoLabel, {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: 38,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
            ],
          }),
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
                          text(compactPath(h.path, 22), {
                            color: PALETTE.ink,
                            fontFamily: MONO,
                            fontSize: 19,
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
                  text(compactPath(r.hotspot?.path, 24), {
                    color: PALETTE.ink,
                    fontFamily: MONO,
                    fontSize: 22,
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
                      ? `${basename(r.coupling.a)} <-> ${basename(r.coupling.b)}`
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
                      : r.health.codeowners,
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
          text("github.com/jmclaughlin724/ast-codemap", {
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
  const args = process.argv.slice(2);
  const fonts = await googleFonts([
    { name: "Hanken Grotesk", weight: [400, 500, 600, 700] },
    { name: "IBM Plex Mono", weight: [400, 500, 600] },
  ]);

  const allPresets = args.includes("--all-presets");
  const presetIdx = args.indexOf("--preset");
  if (presetIdx !== -1 && args[presetIdx + 1] !== "react") {
    throw new Error(`Unknown --preset ${String(args[presetIdx + 1])}; the only preset is "react".`);
  }
  if (allPresets || presetIdx !== -1) {
    if (!existsSync(join(REACT_CORPUS, ".git"))) {
      throw new Error(
        `Missing ${join(REACT_CORPUS, ".git")} — run \`cargo run --release --example agent_vs_codemap\` to clone the pinned facebook/react corpus.`,
      );
    }
    if (allPresets) {
      await emitReceipt(fonts, collectLiveReceipt(REPO_ROOT));
    }
    await emitReceipt(fonts, collectLiveReceipt(REACT_CORPUS));
    return;
  }

  const targetDir = args[0] ? resolve(args[0]) : REPO_ROOT;
  await emitReceipt(fonts, collectLiveReceipt(targetDir));
}

main().catch((err: unknown) => {
  console.error(err);
  process.exit(1);
});
