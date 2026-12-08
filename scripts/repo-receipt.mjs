#!/usr/bin/env node
/**
 * Generate a shareable "Repo X-Ray Receipt" (both copy-pasteable Unicode ASCII
 * and a 1200×675 Runlit-styled PNG card) for any codemap-indexed git repository,
 * or for the pinned facebook/react benchmark corpus.
 *
 * Usage:
 *   npm run marketing:receipt                        # live run on this repo (ast-codemap)
 *   npm run marketing:receipt -- /path/to/repo       # live run on any initialized git repo
 *   npm run marketing:receipt -- --preset react      # pinned facebook/react showcase receipt
 *   npm run marketing:receipt -- --all-presets       # generate both ast-codemap + facebook/react
 */

import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { parse as parseToml } from "smol-toml";
import { render } from "takumi-js";
import { container, googleFonts, image, text } from "takumi-js/helpers";

const REPO_ROOT = resolve(import.meta.dirname, "..");
const OUT_DIR = join(REPO_ROOT, "marketing", "assets", "receipts");
const CODEMAP_BIN = join(REPO_ROOT, "scripts", "codemap");

const cargoPkg = parseToml(readFileSync(join(REPO_ROOT, "Cargo.toml"), "utf8")).package;
const VERSION = `v${cargoPkg.version}`;

const LOGO_URI = `data:image/svg+xml;base64,${Buffer.from(
  readFileSync(join(REPO_ROOT, "public", "logo.svg"), "utf8"),
  "utf8"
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

function slugify(name) {
  return name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

function compactPath(p, maxLen = 24) {
  if (!p) return "N/A";
  const cleaned = p.replace(/^compiler\/\.\.\.\//, "");
  if (cleaned.length <= maxLen) return cleaned;
  const parts = cleaned.split("/");
  if (parts.length >= 2) {
    const tail = parts.slice(-2).join("/");
    if (tail.length <= maxLen) return tail;
    const base = parts[parts.length - 1];
    return base.length <= maxLen ? base : `${base.slice(0, maxLen - 1)}…`;
  }
  return `${cleaned.slice(0, maxLen - 1)}…`;
}

function runCodemapJson(repoDir, args) {
  const raw = execFileSync(CODEMAP_BIN, args, {
    cwd: repoDir,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });
  return JSON.parse(raw);
}

function collectLiveReceipt(repoDir) {
  const t0 = performance.now();
  const map = runCodemapJson(repoDir, ["map", "--limit", "5", "--json"]);
  const diag = runCodemapJson(repoDir, ["diagnostics", "--json"]);
  const owners = runCodemapJson(repoDir, ["owners", "--json"]);
  const topHub = map.files?.[0];
  let topImpact = null;
  if (topHub?.path) {
    try {
      topImpact = runCodemapJson(repoDir, ["impact", topHub.path, "--json"]);
    } catch {
      topImpact = null;
    }
  }
  const queryMs = Math.round(performance.now() - t0);

  const langs = Array.from(
    new Set((map.files ?? []).map((f) => f.lang).filter(Boolean))
  )
    .slice(0, 3)
    .map((l) => l.toUpperCase());

  const hubs = (map.files ?? []).slice(0, 5).map((f, i) => ({
    rank: i + 1,
    path: f.path,
    importers: f.importers ?? 0,
    transitive: f.transitive_dependents ?? f.importers ?? 0,
  }));

  const topCoupling = (owners.couplings ?? [])[0] ?? null;
  const resolvedDir = resolve(repoDir);
  const repoName = basename(resolvedDir);
  const isSelfRepo = resolvedDir === REPO_ROOT || repoName === "ast-codemap";

  return {
    slug: isSelfRepo ? "ast-codemap" : slugify(repoName),
    repoLabel: isSelfRepo ? "jmclaughlin724/ast-codemap" : repoName,
    subtitle: `Live local SQLite v3 X-Ray · ${VERSION}`,
    stats: [
      { label: "AST FILES", value: String(map.indexed_files ?? 0) },
      { label: "TRACKED", value: String((owners.files ?? []).length || map.indexed_files || 0) },
      { label: "QUERY TIME", value: `${queryMs} ms` },
      { label: "LANGUAGES", value: langs.length ? langs.join(" · ") : "POLYGLOT" },
    ],
    hubs,
    hotspot: topHub
      ? {
          path: topHub.path,
          dependents: topImpact?.total_dependents ?? topHub.transitive_dependents ?? topHub.importers ?? 0,
          tests: (topImpact?.tests ?? []).length,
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
      cycles: (diag.import_cycles ?? []).length,
      boundaries: (diag.boundary_violations ?? []).length,
      unresolved: (diag.unresolved_imports ?? []).length,
      codeowners: owners.codeowners_file ? "Detected" : "100% Local",
    },
  };
}

function collectReactPresetReceipt() {
  return {
    slug: "facebook-react",
    repoLabel: "facebook/react",
    subtitle: `Pinned monorepo X-Ray · 12.0 MiB SQLite v3 · ${VERSION}`,
    stats: [
      { label: "AST FILES", value: "4,584" },
      { label: "AST EDGES", value: "8,380" },
      { label: "STAT SYNC", value: "36 ms" },
      { label: "LANGUAGES", value: "JS · TS · RS" },
    ],
    hubs: [
      { rank: 1, path: "compiler/.../HIR/HIR.ts", importers: 112, transitive: 141 },
      { rank: 2, path: "compiler/.../CompilerError.ts", importers: 94, transitive: 138 },
      { rank: 3, path: "compiler/.../Utils/Result.ts", importers: 71, transitive: 129 },
      { rank: 4, path: "compiler/.../HIR/SourceLocation.ts", importers: 68, transitive: 124 },
      { rank: 5, path: "compiler/.../HIR/Environment.ts", importers: 63, transitive: 118 },
    ],
    hotspot: {
      path: "compiler/.../Entrypoint/Pipeline.ts",
      dependents: 148,
      tests: 21,
    },
    coupling: {
      a: "Entrypoint/Pipeline.ts",
      b: "Entrypoint/Options.ts",
      degree: 78,
      shared: 14,
    },
    health: {
      cycles: 0,
      boundaries: 0,
      unresolved: 0,
      codeowners: "1,321 import type skipped",
    },
  };
}

function formatAsciiReceipt(r) {
  const inner = 72;
  const hr = "─".repeat(inner + 2);
  const row = (s) => `│ ${s.slice(0, inner).padEnd(inner)} │`;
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
    ...r.hubs.map((h) => row(`  #${h.rank} ${h.path} (${h.importers} direct · ${h.transitive} reach)`)),
    `├${hr}┤`,
  ];
  if (r.hotspot) {
    lines.push(row(`HOTSPOT: ${r.hotspot.path} -> ${r.hotspot.dependents} deps · ${r.hotspot.tests} tests`));
  }
  if (r.coupling) {
    lines.push(row(`CO-CHANGE: ${r.coupling.a} <-> ${r.coupling.b} (${r.coupling.degree}%)`));
  }
  lines.push(`├${hr}┤`);
  lines.push(
    row(`HEALTH: ${r.health.cycles} cycles · ${r.health.boundaries} boundary errs · ${r.health.unresolved} unresolved`)
  );
  lines.push(row("Generate yours: codemap init --local && codemap map"));
  lines.push(`└${hr}┘`);
  return lines.join("\n") + "\n";
}

function buildReceiptCard(r) {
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
      // Top ticket header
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
              container({
                style: { display: "flex", flexDirection: "column", gap: 2 },
                children: [
                  text(`REPO X-RAY RECEIPT · ${VERSION}`, {
                    color: PALETTE.brandBright,
                    fontFamily: MONO,
                    fontSize: 15,
                    fontWeight: 600,
                    letterSpacing: "0.08em",
                  }),
                  text(r.repoLabel, {
                    color: PALETTE.ink,
                    fontFamily: DISPLAY,
                    fontSize: 34,
                    fontWeight: 700,
                    letterSpacing: "-0.03em",
                  }),
                ],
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
                  ? "PASS · 0 CYCLES"
                  : `${r.health.cycles} CYCLES · ${r.health.boundaries} ERR`,
                {
                  color: healthy ? PALETTE.green : PALETTE.brandBright,
                  fontFamily: MONO,
                  fontSize: 16,
                  fontWeight: 600,
                }
              ),
            ],
          }),
        ],
      }),

      // 4-Stat Strip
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
              text(s.label, { color: PALETTE.dim, fontFamily: MONO, fontSize: 15, fontWeight: 600 }),
              text(s.value, { color: PALETTE.ink, fontFamily: MONO, fontSize: 26, fontWeight: 600 }),
            ],
          })
        ),
      }),

      // Middle 2-Column Body: PageRank Hubs + Risk/Coupling Diagnostics
      container({
        style: { display: "flex", gap: 18, flex: 1, marginTop: 16, marginBottom: 16 },
        children: [
          // Left: Top 5 PageRank Hubs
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
                          text(`#${h.rank}`, {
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
                      text(`${h.transitive} reach`, {
                        color: PALETTE.muted,
                        fontFamily: MONO,
                        fontSize: 17,
                        fontWeight: 500,
                      }),
                    ],
                  })
                ),
              }),
            ],
          }),

          // Right: Hotspot + Coupling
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
                      ? `${r.hotspot.dependents} deps · ${r.hotspot.tests} tests`
                      : "Run on indexed repo",
                    { color: PALETTE.green, fontFamily: MONO, fontSize: 20, fontWeight: 600 }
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
                      : "100% Local · 0 Cloud Bytes",
                    { color: PALETTE.ink, fontFamily: MONO, fontSize: 20, fontWeight: 600 }
                  ),
                  text(
                    r.coupling
                      ? `${r.coupling.degree}% coupled · ${r.coupling.shared} commits`
                      : r.health.codeowners,
                    { color: PALETTE.muted, fontFamily: MONO, fontSize: 18, fontWeight: 500 }
                  ),
                ],
              }),
            ],
          }),
        ],
      }),

      // Footer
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

async function emitReceipt(fonts, receipt) {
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

async function main() {
  const args = process.argv.slice(2);
  const fonts = await googleFonts([
    { name: "Hanken Grotesk", weight: [400, 500, 600, 700] },
    { name: "IBM Plex Mono", weight: [400, 500, 600] },
  ]);

  if (args.includes("--all-presets")) {
    await emitReceipt(fonts, collectLiveReceipt(REPO_ROOT));
    await emitReceipt(fonts, collectReactPresetReceipt());
    return;
  }

  const presetIdx = args.indexOf("--preset");
  if (presetIdx !== -1 && args[presetIdx + 1] === "react") {
    await emitReceipt(fonts, collectReactPresetReceipt());
    return;
  }

  const targetDir = args[0] ? resolve(args[0]) : REPO_ROOT;
  await emitReceipt(fonts, collectLiveReceipt(targetDir));
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
