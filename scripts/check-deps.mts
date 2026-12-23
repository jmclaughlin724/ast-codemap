#!/usr/bin/env oxnode
import { parse } from "@astrojs/compiler/sync";
import type { RootNode } from "@astrojs/compiler/types";
import { is } from "@astrojs/compiler/utils";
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

export function extractAstroScriptSrcs(root: RootNode): string[] {
  const results: string[] = [];
  const nodes = root.children.toReversed();
  while (nodes.length > 0) {
    const node = nodes.pop();
    if (node === undefined) throw new Error("Missing Astro node");
    if (is.element(node) && node.name === "script") {
      for (const attribute of node.attributes) {
        if (attribute.name === "src") {
          if (attribute.kind !== "quoted")
            throw new Error("Cannot resolve a dynamic Astro script source");
          results.push(attribute.value);
        }
      }
    }
    if (is.parent(node)) nodes.push(...node.children.toReversed());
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

const oxcgen = join(REPO_ROOT, "node_modules", ".bin", "oxcgen");

function runOxcgenInspect(args: string[], stdinText?: string): OxcgenInspectionResponse {
  const raw = execFileSync(oxcgen, ["inspect", ...args], {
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

  const version = rootPkg.devDependencies?.["oxcgen"];
  const reported = execFileSync(oxcgen, ["--version"], { encoding: "utf8" }).trim();
  if (!version || reported !== `oxcgen ${version} (native-rust)`) {
    throw new Error(`Expected the pinned Oxcgen release at ${oxcgen}, received ${reported}`);
  }
  const selection = runOxcgenInspect(["scripts/measurement-lookups.ts"]);
  const roots = new Set(
    selection.programs.flatMap((program) => program.roots).map(normalizeTarget),
  );
  if (roots.size === 0) throw new Error("Oxcgen returned no program roots");
  const report = runOxcgenInspect([...roots].toSorted());
  const checked = new Set(
    report.coverage.filter((file) => file.checked).map((file) => normalizeTarget(file.path)),
  );
  const missing = [...roots].filter((file) => !checked.has(file));
  const failures = report.diagnostics.filter(
    (item) => item.rule === "oxcgen/incomplete-module-graph" || item.severity === "error",
  );
  if (missing.length > 0 || failures.length > 0) {
    throw new Error(
      `Incomplete Oxcgen dependency graph: ${missing.join(", ")} ${failures.map((item) => item.message).join("\n")}`,
    );
  }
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
    const { ast, diagnostics } = parse(src, undefined);
    if (diagnostics.length > 0)
      throw new Error(`${rel}: ${diagnostics.map(({ text }) => text).join("\n")}`);
    const frontmatter = ast.children.find(is.frontmatter)?.value;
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
    for (const scriptSrc of extractAstroScriptSrcs(ast)) {
      if (scriptSrc.startsWith(".")) {
        const target = normalizeTarget(resolve(join(REPO_ROOT, dirname(rel)), scriptSrc));
        addEdge(resolvedEdges, rel, target);
      }
    }
  }

  const programFiles = execFileSync(
    join(REPO_ROOT, "node_modules", ".bin", "tsrs"),
    ["-p", ".", "--listFilesOnly"],
    { cwd: REPO_ROOT, encoding: "utf8", maxBuffer: MAX_OUTPUT_BYTES },
  )
    .trim()
    .split("\n");
  if (programFiles.length === 0 || programFiles[0] === "") throw new Error("tsrs listed no inputs");
  const binLookup = new Map<string, string[]>();
  const peerDepsLookup = new Map<string, string[]>();
  for (const dep of declaredDeps) {
    const manifestPath = join(REPO_ROOT, "node_modules", dep, "package.json");
    if (!existsSync(manifestPath)) {
      continue;
    }
    const manifest = readManifest(manifestPath);
    binLookup.set(dep, manifestBinNames(dep, manifest));
    if (
      dep.startsWith("@types/") &&
      programFiles.some((path) => path.startsWith(dirname(manifestPath) + "/"))
    ) {
      usedExternalPkgs.add(dep);
    }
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
      for (const peer of activePeerDependencies(
        subManifest,
        depOwnDeps,
        (p) =>
          subpathUsesOptionalPeer(subDep, p, usedExternalSpecifiers) ||
          programFiles.some((path) => path.startsWith(join(REPO_ROOT, "node_modules", p) + "/")),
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
