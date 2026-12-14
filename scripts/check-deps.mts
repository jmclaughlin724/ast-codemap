#!/usr/bin/env oxnode
import { execFileSync } from "node:child_process";
import { existsSync, globSync, readFileSync } from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type {
  ModuleEdge,
  OxcgenInspectionResponse,
} from "../docs/_generated/types/oxcgen-inspect.schema.ts";
import { REPO_ROOT } from "./generated-inputs.mts";
import type { NpmPackageManifest } from "./report-types.ts";
import {
  ajvDraft07,
  validateNpmPackageManifest,
  validateOxcgenInspectReport,
} from "./validators.mts";

const MAX_OUTPUT_BYTES = 64 * 1024 * 1024;

export interface DependencyAuditInput {
  declaredDeps: string[];
  usedExternalPkgs: string[];
  usedNodeBuiltins: boolean;
  binLookup: Map<string, string[]>;
  peerDepsLookup: Map<string, string[]>;
  scriptCorpus: string;
  programRoots: string[];
  entryRoots: string[];
  resolvedEdges: Map<string, string[]>;
  schemasDeclaredDeps?: string[];
  schemasBinLookup?: Map<string, string[]>;
  schemasScriptCorpus?: string;
}

export function extractAstroFrontmatter(source: string): string | undefined {
  let start = 0;
  if (source.startsWith("---\n")) {
    start = 4;
  } else if (source.startsWith("---\r\n")) {
    start = 5;
  } else {
    return undefined;
  }
  const end = source.indexOf("\n---", start);
  if (end < 0) {
    return undefined;
  }
  return source.slice(start, end);
}

export function extractAstroScriptSrcs(source: string): string[] {
  const results: string[] = [];
  let cursor = 0;
  while (cursor < source.length) {
    const open = source.indexOf("<script", cursor);
    if (open < 0) {
      break;
    }
    const close = source.indexOf(">", open);
    if (close < 0) {
      break;
    }
    const tag = source.slice(open, close);
    const srcIdx = tag.indexOf("src=");
    if (srcIdx >= 0) {
      const quote = tag[srcIdx + 4];
      if (quote === '"' || quote === "'") {
        const valueEnd = tag.indexOf(quote, srcIdx + 5);
        if (valueEnd > srcIdx + 5) {
          results.push(tag.slice(srcIdx + 5, valueEnd));
        }
      }
    }
    cursor = close + 1;
  }
  return results;
}

export function checkDependencyHygiene(input: DependencyAuditInput): string[] {
  const issues: string[] = [];
  const declared = new Set(input.declaredDeps);
  const used = new Set(input.usedExternalPkgs);
  if (input.usedNodeBuiltins) {
    used.add("@types/node");
  }
  for (const dep of declared) {
    const bins = input.binLookup.get(dep) ?? [];
    if (bins.some((binName) => input.scriptCorpus.includes(binName))) {
      used.add(dep);
    }
  }
  for (const dep of used) {
    const peers = input.peerDepsLookup.get(dep) ?? [];
    for (const peer of peers) {
      if (declared.has(peer)) {
        used.add(peer);
      }
    }
  }
  for (const dep of [...declared].toSorted()) {
    if (!used.has(dep)) {
      issues.push(`unused package.json dependency: ${dep}`);
    }
  }
  for (const dep of [...used].toSorted()) {
    if (!declared.has(dep)) {
      issues.push(`unlisted external import not declared in package.json: ${dep}`);
    }
  }

  const reachable = new Set<string>();
  const queue = [...input.entryRoots];
  while (queue.length > 0) {
    const current = queue.pop();
    if (current === undefined || reachable.has(current)) {
      continue;
    }
    reachable.add(current);
    for (const target of input.resolvedEdges.get(current) ?? []) {
      if (!reachable.has(target)) {
        queue.push(target);
      }
    }
  }
  for (const file of [...input.programRoots].toSorted()) {
    if (!reachable.has(file)) {
      issues.push(`unreachable TypeScript module (not imported from any entry): ${file}`);
    }
  }
  if (input.schemasDeclaredDeps !== undefined) {
    const schemasCorpus = input.schemasScriptCorpus ?? "";
    const schemasBins = input.schemasBinLookup ?? new Map<string, string[]>();
    for (const dep of [...input.schemasDeclaredDeps].toSorted()) {
      if (dep === "typescript") {
        issues.push("schemas/package.json must not declare typescript");
        continue;
      }
      const bins = schemasBins.get(dep) ?? [];
      const referenced =
        schemasCorpus.includes(dep) || bins.some((binName) => schemasCorpus.includes(binName));
      if (!referenced) {
        issues.push(`unused schemas/package.json dependency: ${dep}`);
      }
    }
  }
  return issues;
}

function readManifest(filePath: string): NpmPackageManifest {
  const parsed: unknown = JSON.parse(readFileSync(filePath, "utf8"));
  if (!validateNpmPackageManifest(parsed)) {
    throw new Error(
      `${filePath} failed NpmPackageManifest schema: ${ajvDraft07.errorsText(validateNpmPackageManifest.errors)}`,
    );
  }
  return parsed;
}

function runOxcgenInspect(args: string[], stdinText?: string): OxcgenInspectionResponse {
  const raw = execFileSync("npx", ["oxcgen", "inspect", ...args], {
    cwd: REPO_ROOT,
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
    ...(stdinText === undefined ? {} : { input: stdinText }),
  });
  const parsed: unknown = JSON.parse(raw);
  if (!validateOxcgenInspectReport(parsed)) {
    throw new Error(
      `oxcgen inspect output failed schema: ${ajvDraft07.errorsText(validateOxcgenInspectReport.errors)}`,
    );
  }
  return parsed;
}

function normalizeTarget(rawTarget: string): string {
  const abs = rawTarget.startsWith("/") ? rawTarget : resolve(REPO_ROOT, rawTarget);
  return relative(REPO_ROOT, abs).replaceAll("\\", "/");
}

function addEdge(edges: Map<string, string[]>, importer: string, target: string): void {
  const existing = edges.get(importer);
  if (existing === undefined) {
    edges.set(importer, [target]);
    return;
  }
  if (!existing.includes(target)) {
    existing.push(target);
  }
}

function collectModuleEdges(
  modules: ModuleEdge[],
  usedExternalPkgs: Set<string>,
  usedExternalSpecifiers: Set<string>,
  resolvedEdges: Map<string, string[]>,
  importerOverride?: string,
): boolean {
  let sawNodeBuiltin = false;
  for (const mod of modules) {
    const importer = importerOverride ?? mod.importer;
    if (importer.startsWith("node_modules/")) {
      continue;
    }
    if (typeof mod.specifier === "string" && mod.specifier.startsWith("node:")) {
      sawNodeBuiltin = true;
    }
    if (mod.resolution === "external" && typeof mod.packageName === "string") {
      usedExternalPkgs.add(mod.packageName);
      if (typeof mod.specifier === "string") {
        usedExternalSpecifiers.add(mod.specifier);
      }
    } else if (mod.resolution === "resolved" && typeof mod.target === "string") {
      addEdge(resolvedEdges, importer, normalizeTarget(mod.target));
    }
  }
  return sawNodeBuiltin;
}

function subpathUsesOptionalPeer(
  pkg: string,
  peer: string,
  usedExternalSpecifiers: Set<string>,
): boolean {
  const prefix = `${pkg}/`;
  for (const specifier of usedExternalSpecifiers) {
    if (!specifier.startsWith(prefix)) {
      continue;
    }
    const subpath = specifier.slice(prefix.length);
    for (const root of ["src", "dist"]) {
      const dir = join(REPO_ROOT, "node_modules", pkg, root, subpath);
      if (!existsSync(dir)) {
        continue;
      }
      for (const rel of globSync("**/*.{ts,mts,js,mjs}", { cwd: dir })) {
        const text = readFileSync(join(dir, rel), "utf8");
        if (text.includes(`"${peer}"`) || text.includes(`'${peer}'`)) {
          return true;
        }
      }
    }
  }
  return false;
}

export function activePeerDependencies(
  manifest: NpmPackageManifest,
  parentDependencies: Set<string>,
  optionalPeerActive: (peer: string) => boolean,
): string[] {
  const active: string[] = [];
  for (const peer of Object.keys(manifest.peerDependencies ?? {})) {
    const isOptional = manifest.peerDependenciesMeta?.[peer]?.optional === true;
    if (!isOptional || parentDependencies.has(peer) || optionalPeerActive(peer)) {
      active.push(peer);
    }
  }
  return active;
}

function manifestBinNames(dep: string, manifest: NpmPackageManifest): string[] {
  if (typeof manifest.bin === "string") {
    const parts = dep.split("/");
    const last = parts[parts.length - 1];
    return last === undefined ? [] : [last];
  }
  if (manifest.bin !== undefined) {
    return Object.keys(manifest.bin);
  }
  return [];
}

function main(): void {
  const rootPkg = readManifest(join(REPO_ROOT, "package.json"));
  const schemasPkg = readManifest(join(REPO_ROOT, "schemas/package.json"));
  const declaredDeps = [
    ...Object.keys(rootPkg.dependencies ?? {}),
    ...Object.keys(rootPkg.devDependencies ?? {}),
  ];

  const report = runOxcgenInspect(["scripts/measurement-lookups.ts"]);
  const usedExternalPkgs = new Set<string>();
  const usedExternalSpecifiers = new Set<string>();
  const resolvedEdges = new Map<string, string[]>();
  let usedNodeBuiltins = collectModuleEdges(
    report.modules,
    usedExternalPkgs,
    usedExternalSpecifiers,
    resolvedEdges,
  );

  const astroFiles = globSync("components/*.astro", { cwd: REPO_ROOT }).toSorted();
  for (const rel of astroFiles) {
    const src = readFileSync(join(REPO_ROOT, rel), "utf8");
    const frontmatter = extractAstroFrontmatter(src);
    if (frontmatter !== undefined) {
      const astroReport = runOxcgenInspect([`${rel}.ts`, "--stdin"], frontmatter);
      if (
        collectModuleEdges(
          astroReport.runtimeModules,
          usedExternalPkgs,
          usedExternalSpecifiers,
          resolvedEdges,
          rel,
        )
      ) {
        usedNodeBuiltins = true;
      }
    }
    for (const scriptSrc of extractAstroScriptSrcs(src)) {
      if (scriptSrc.startsWith(".")) {
        const target = normalizeTarget(resolve(join(REPO_ROOT, dirname(rel)), scriptSrc));
        addEdge(resolvedEdges, rel, target);
      }
    }
  }

  const binLookup = new Map<string, string[]>();
  const peerDepsLookup = new Map<string, string[]>();
  for (const dep of declaredDeps) {
    const manifestPath = join(REPO_ROOT, "node_modules", dep, "package.json");
    if (!existsSync(manifestPath)) {
      continue;
    }
    const manifest = readManifest(manifestPath);
    binLookup.set(dep, manifestBinNames(dep, manifest));
    const depOwnDeps = new Set<string>(Object.keys(manifest.dependencies ?? {}));
    const peers = new Set<string>(
      activePeerDependencies(manifest, depOwnDeps, (peer) =>
        subpathUsesOptionalPeer(dep, peer, usedExternalSpecifiers),
      ),
    );
    for (const subDep of depOwnDeps) {
      const subPath = join(REPO_ROOT, "node_modules", subDep, "package.json");
      if (!existsSync(subPath)) {
        continue;
      }
      const subManifest = readManifest(subPath);
      for (const peer of activePeerDependencies(subManifest, depOwnDeps, (p) =>
        subpathUsesOptionalPeer(subDep, p, usedExternalSpecifiers),
      )) {
        peers.add(peer);
      }
    }
    peerDepsLookup.set(dep, [...peers]);
  }

  const schemasDeclaredDeps = [
    ...Object.keys(schemasPkg.dependencies ?? {}),
    ...Object.keys(schemasPkg.devDependencies ?? {}),
  ];
  const schemasBinLookup = new Map<string, string[]>();
  for (const dep of schemasDeclaredDeps) {
    const manifestPath = join(REPO_ROOT, "schemas", "node_modules", dep, "package.json");
    if (existsSync(manifestPath)) {
      schemasBinLookup.set(dep, manifestBinNames(dep, readManifest(manifestPath)));
    }
  }
  const schemasScriptCorpus = Object.values(schemasPkg.scripts ?? {}).join("\n");

  const workflowFiles = globSync(".github/workflows/*.yml", { cwd: REPO_ROOT }).toSorted();
  const hookFiles = globSync(".claude/hooks/**/*.mts", { cwd: REPO_ROOT }).toSorted();
  const scriptCorpus = [
    ...Object.values(rootPkg.scripts ?? {}),
    ...Object.values(schemasPkg.scripts ?? {}),
    ...workflowFiles.map((rel) => readFileSync(join(REPO_ROOT, rel), "utf8")),
    ...hookFiles.map((rel) => readFileSync(join(REPO_ROOT, rel), "utf8")),
    readFileSync(join(REPO_ROOT, "AGENTS.md"), "utf8"),
  ].join("\n");

  const scriptCommandText = [
    ...Object.values(rootPkg.scripts ?? {}),
    ...Object.values(schemasPkg.scripts ?? {}),
  ].join("\n");

  const programRoots = report.programs
    .flatMap((program) => program.roots)
    .map((abs) => normalizeTarget(abs))
    .filter((rel) => !rel.startsWith("docs/_generated/"));

  const entryRoots = new Set<string>(astroFiles);
  for (const rel of programRoots) {
    if (
      rel === "blume.config.ts" ||
      rel === "components.ts" ||
      rel === ".claude/hooks/PostToolUse/index.mts" ||
      rel === ".claude/hooks/Stop/index.mts" ||
      rel === ".claude/hooks/antigravity/index.mts" ||
      rel === ".claude/hooks/render.mts" ||
      rel.endsWith(".cases.mts") ||
      scriptCommandText.includes(rel) ||
      scriptCommandText.includes(basename(rel))
    ) {
      entryRoots.add(rel);
    }
  }

  const issues = checkDependencyHygiene({
    declaredDeps,
    usedExternalPkgs: [...usedExternalPkgs],
    usedNodeBuiltins,
    binLookup,
    peerDepsLookup,
    scriptCorpus,
    programRoots,
    entryRoots: [...entryRoots],
    resolvedEdges,
    schemasDeclaredDeps,
    schemasBinLookup,
    schemasScriptCorpus,
  });

  if (issues.length > 0) {
    throw new Error(`Oxcgen dependency/module audit failed:\n- ${issues.join("\n- ")}`);
  }
  console.log(
    `✓ Oxcgen dependency and module-reachability check passed (${String(declaredDeps.length)} packages, ${String(programRoots.length)} TS/MTS modules, ${String(astroFiles.length)} Astro components)`,
  );
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  main();
}
