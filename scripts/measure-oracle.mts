#!/usr/bin/env oxnode

import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, realpathSync, writeFileSync } from "node:fs";
import { basename, dirname, extname, isAbsolute, join, relative, sep } from "node:path";
import { format } from "oxfmt";
import { typescriptVersion, version } from "tsrs";
import {
  ModifierFlags,
  getCombinedModifierFlags,
  isArrowFunction,
  isCallExpression,
  isClassDeclaration,
  isElementAccessExpression,
  isEnumDeclaration,
  isFunctionDeclaration,
  isFunctionExpression,
  isGetAccessorDeclaration,
  isIdentifier,
  isInterfaceDeclaration,
  isMethodDeclaration,
  isModuleDeclaration,
  isOmittedExpression,
  isParenthesizedExpression,
  isPropertyAccessExpression,
  isPropertyDeclaration,
  isSetAccessorDeclaration,
  isStringLiteral,
  isStringLiteralLikeNode,
  isTypeAliasDeclaration,
  isVariableStatement,
  skipTrivia,
} from "tsrs/ast";
import type {
  ArrayBindingElement,
  BindingName,
  ClassDeclaration,
  Expression,
  Identifier,
  ModuleDeclaration,
  Node,
  SourceFile,
  StringLiteralLikeNode,
} from "tsrs/ast";
import { serverFS } from "tsrs/fs";
import { API, ModuleKind, flattenDiagnosticMessage } from "tsrs/sync";
import type { CompilerOptions } from "tsrs/sync";
import type { ImpactOutput } from "../docs/_generated/types/impact.output.schema.ts";
import { codemapVersion, contextOf, diagnosticsOf, indexFull } from "./codemap-queries.mts";
import {
  MAX_OUTPUT_BYTES,
  REACT_CORPUS,
  REPO_ROOT,
  readCodemapConfig,
  readVisualWidgets,
} from "./generated-inputs.mts";
import { ORACLE_FLOORS } from "./oracle-floors.mts";
import {
  LOAD_TIME_KINDS,
  compare,
  edgeWeight,
  gateMetrics,
  mapPooled,
  pooled,
  referenceKind,
  sampleBySha256,
  scoreMetrics,
  stronglyConnected,
} from "./oracle-graph.mts";
import type { OracleReference } from "./oracle-graph.mts";
import type {
  OracleComparison,
  OracleConfigDiagnostic,
  OracleHub,
  OracleReport,
  OracleSymbolQuery,
  OracleTargetSample,
  OracleTestPackage,
} from "./report-types.ts";
import {
  ajv2020,
  validateImpact,
  validateNetworkxPageRank,
  validateOracleReport,
  validateRepoMap,
  validateSymbolSearch,
} from "./validators.mts";

const CORPUS = realpathSync(REACT_CORPUS);
const CODEMAP = join(REPO_ROOT, "scripts", "codemap");
const MAX_CHARS = String(MAX_OUTPUT_BYTES);
const CONTEXT_CONCURRENCY = 8;
const SAMPLE_SIZE = 24;
const PAGERANK_PYTHON = join(REPO_ROOT, "target", "bench", "venv", "bin", "python");
if (!existsSync(PAGERANK_PYTHON)) {
  throw new Error(
    `${PAGERANK_PYTHON} is missing; run \`python3 -m venv target/bench/venv && target/bench/venv/bin/python -m pip install -r scripts/oracle-requirements.txt\``,
  );
}
const OUT_FILE = join(REPO_ROOT, "docs", "_generated", "oracle-measurements.json");
const WIDGETS = readVisualWidgets();
const TARGET = WIDGETS.blast_radius.path;
const HUB_FOCUS = WIDGETS.hubs.focus;
const HUB_LIMIT = WIDGETS.hubs.limit;
const SYMBOL_QUERIES = WIDGETS.symbols.map((lookup) => lookup.query);
const TARGET_STEM = basename(TARGET, extname(TARGET));
const TARGET_SCOPE_END = TARGET.indexOf("/");
if (TARGET_SCOPE_END < 1) {
  throw new Error(`${TARGET} has no top-level directory to scope a search to`);
}
const TARGET_SCOPE = TARGET.slice(0, TARGET_SCOPE_END);

for (const workspaceRoot of [CORPUS, join(CORPUS, "compiler")]) {
  if (!existsSync(join(workspaceRoot, "node_modules"))) {
    throw new Error(
      `${workspaceRoot} has no node_modules; run \`npx yarn@1.22.22 install --frozen-lockfile --ignore-scripts --non-interactive\` there first`,
    );
  }
}

function corpusPath(absolutePath: string): string | undefined {
  const rel = relative(CORPUS, absolutePath);
  if (isAbsolute(rel) || rel === ".." || rel.startsWith(`..${sep}`)) {
    return undefined;
  }
  return rel.split(sep).join("/");
}

const insideCorpus = (path: string): boolean => corpusPath(path) !== undefined;

function findUpInCorpus(directory: string, fileName: string): string | undefined {
  let current = directory;
  while (insideCorpus(current)) {
    const candidate = join(current, fileName);
    if (existsSync(candidate)) {
      return candidate;
    }
    const parent = dirname(current);
    if (parent === current) {
      break;
    }
    current = parent;
  }
  return undefined;
}

function isGlobalAugmentation(statement: ModuleDeclaration, sourceFile: SourceFile): boolean {
  const lastModifier = statement.modifiers?.at(-1);
  const afterModifiers =
    lastModifier === undefined ? statement.getStart(sourceFile) : lastModifier.end;
  return skipTrivia(sourceFile.text, afterModifiers) === statement.name.getStart(sourceFile);
}

function extraRequireSpecifiers(
  sourceFile: SourceFile,
  seenStarts: Set<number>,
): StringLiteralLikeNode[] {
  const found: StringLiteralLikeNode[] = [];
  const visit = (node: Node): void => {
    if (
      isCallExpression(node) &&
      isIdentifier(node.expression) &&
      node.expression.text === "require" &&
      node.arguments.length === 1
    ) {
      const argument = node.arguments[0];
      if (
        argument !== undefined &&
        isStringLiteralLikeNode(argument) &&
        !seenStarts.has(argument.getStart(sourceFile))
      ) {
        found.push(argument);
      }
    }
    node.forEachChild(visit);
  };
  sourceFile.forEachChild(visit);
  return found;
}

function isRequireInitializer(initializer: Expression): boolean {
  if (
    isPropertyAccessExpression(initializer) ||
    isElementAccessExpression(initializer) ||
    isParenthesizedExpression(initializer)
  ) {
    return isRequireInitializer(initializer.expression);
  }
  return (
    isCallExpression(initializer) &&
    isIdentifier(initializer.expression) &&
    initializer.expression.text === "require" &&
    initializer.arguments.length === 1 &&
    initializer.arguments.every((argument) => isStringLiteralLikeNode(argument))
  );
}

function bindingIdentifiers(name: BindingName): Identifier[] {
  if (isIdentifier(name)) {
    return [name];
  }
  const elements: readonly ArrayBindingElement[] = name.elements;
  return elements.flatMap((element) =>
    isOmittedExpression(element) || element.name === undefined
      ? []
      : bindingIdentifiers(element.name),
  );
}

function declarationsOf(path: string, sourceFile: SourceFile): [string, string][] {
  const topLevel = new Map<string, Identifier>();
  const classes: ClassDeclaration[] = [];
  for (const statement of sourceFile.statements) {
    const names: Identifier[] = [];
    if (
      isFunctionDeclaration(statement) ||
      isClassDeclaration(statement) ||
      isInterfaceDeclaration(statement) ||
      isTypeAliasDeclaration(statement) ||
      isEnumDeclaration(statement)
    ) {
      if (statement.name !== undefined) {
        names.push(statement.name);
      }
    } else if (
      isModuleDeclaration(statement) &&
      isIdentifier(statement.name) &&
      !isGlobalAugmentation(statement, sourceFile)
    ) {
      names.push(statement.name);
    } else if (isVariableStatement(statement)) {
      for (const declaration of statement.declarationList.declarations) {
        if (
          declaration.initializer === undefined ||
          !isRequireInitializer(declaration.initializer)
        ) {
          names.push(...bindingIdentifiers(declaration.name));
        }
      }
    }
    for (const name of names) {
      if (!topLevel.has(name.text)) {
        topLevel.set(name.text, name);
      }
    }
    if (isClassDeclaration(statement)) {
      classes.push(statement);
    }
  }
  const out: [string, string][] = [];
  for (const [name, node] of topLevel) {
    const line = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
    out.push([`${path}:${line}`, name]);
  }
  for (const classDeclaration of classes) {
    for (const member of classDeclaration.members) {
      const callable =
        isMethodDeclaration(member) ||
        isGetAccessorDeclaration(member) ||
        isSetAccessorDeclaration(member) ||
        (isPropertyDeclaration(member) &&
          member.initializer !== undefined &&
          (isArrowFunction(member.initializer) || isFunctionExpression(member.initializer)));
      if (
        callable &&
        (getCombinedModifierFlags(member) & ModifierFlags.Private) === 0 &&
        member.name !== undefined &&
        (isIdentifier(member.name) || isStringLiteral(member.name))
      ) {
        const line = sourceFile.getLineAndCharacterOfPosition(member.getStart(sourceFile)).line + 1;
        out.push([`${path}:${line}`, member.name.text]);
      }
    }
  }
  return out;
}

function importersOf(path: string): Set<string> {
  const direct = importers.get(path);
  if (direct === undefined) {
    throw new Error(`${path} is not a tracked source file of ${CORPUS}`);
  }
  return direct;
}

function dependentsOf(
  start: string,
  follows: (importer: string) => boolean = () => true,
): Set<string> {
  const reached = new Set<string>([start]);
  const queue = [start];
  for (const current of queue) {
    for (const importer of importersOf(current)) {
      if (!reached.has(importer) && follows(importer)) {
        reached.add(importer);
        queue.push(importer);
      }
    }
  }
  reached.delete(start);
  return reached;
}

function lineKeys(source: string, pairs: [string, string][]): Set<string> {
  for (const [key, group] of Map.groupBy(pairs, ([lineKey]) => lineKey)) {
    const names = new Set(group.map(([, name]) => name));
    if (names.size > 1) {
      throw new Error(
        `${source} has ${[...names].join(", ")} on ${key}; a path:line item merges them`,
      );
    }
  }
  return new Set(pairs.map(([key]) => key));
}

function impactOf(path: string): ImpactOutput {
  const impact: unknown = JSON.parse(
    execFileSync(CODEMAP, ["impact", path, "--root", CORPUS, "--json", "--max-chars", MAX_CHARS], {
      encoding: "utf8",
      maxBuffer: MAX_OUTPUT_BYTES,
    }),
  );
  if (!validateImpact(impact)) {
    throw new Error(
      `codemap impact --json fails its output schema: ${ajv2020.errorsText(validateImpact.errors)}`,
    );
  }
  return impact;
}

function packageDirOf(path: string): string {
  const packageJson = findUpInCorpus(dirname(join(CORPUS, path)), "package.json");
  const packageDir = packageJson === undefined ? undefined : corpusPath(dirname(packageJson));
  if (packageDir === undefined) {
    throw new Error(`${path} has no package.json inside ${CORPUS}`);
  }
  return packageDir;
}

interface JestListing {
  version: string | null;
  listed: Set<string>;
}

const jestListings = new Map<string, JestListing>();

function jestListing(packageDir: string): JestListing {
  const known = jestListings.get(packageDir);
  if (known !== undefined) {
    return known;
  }
  const cwd = join(CORPUS, packageDir);
  const jest = join(cwd, "node_modules", ".bin", "jest");
  const listing: JestListing = { version: null, listed: new Set<string>() };
  if (existsSync(jest)) {
    listing.version = execFileSync(jest, ["--version"], { cwd, encoding: "utf8" }).trim();
    for (const line of execFileSync(jest, ["--listTests"], {
      cwd,
      encoding: "utf8",
      maxBuffer: MAX_OUTPUT_BYTES,
    }).split("\n")) {
      if (line === "") {
        continue;
      }
      const listedPath = corpusPath(line);
      if (listedPath === undefined) {
        throw new Error(
          `jest --listTests in ${packageDir} printed a path outside the corpus: ${line}`,
        );
      }
      listing.listed.add(listedPath);
    }
  }
  jestListings.set(packageDir, listing);
  return listing;
}

function jestListedAmong(files: Iterable<string>): Set<string> {
  return new Set([...files].filter((file) => jestListing(packageDirOf(file)).listed.has(file)));
}

const tracked = execFileSync("git", ["-C", CORPUS, "ls-files", "-z"], {
  encoding: "utf8",
  maxBuffer: MAX_OUTPUT_BYTES,
})
  .split("\0")
  .filter((path) => path !== "");
const corpusCommit = execFileSync("git", ["-C", CORPUS, "rev-parse", "HEAD"], {
  encoding: "utf8",
}).trim();

const PROBE_DIR = "/__tsrs_ext_probe__";
const uniqueCorpusExtensions = [
  ...new Set(tracked.map((path) => extname(path)).filter((extension) => extension !== "")),
].toSorted();
const probeFileNames = uniqueCorpusExtensions.map(
  (extension, index) => `f${String(index)}${extension}`,
);
const extensionByProbePath = new Map<string, string>(
  probeFileNames.map((fileName, index) => [
    `${PROBE_DIR}/${fileName}`,
    uniqueCorpusExtensions[index] ?? "",
  ]),
);

const optionsByConfig = new Map<string, CompilerOptions>();
const configDiagnostics: OracleConfigDiagnostic[] = [];
const scriptFiles = new Set<string>();
const sourceFiles = new Set<string>();
const declarations: [string, string][] = [];
const references = new Map<string, OracleReference[]>();
let scriptExtensions: string[] = [];
let importReferences = 0;
let unresolvedReferences = 0;

const tsrsApi = new API({
  cwd: CORPUS,
  fs: {
    directoryExists: (directory) =>
      directory === PROBE_DIR ? true : insideCorpus(directory) ? serverFS.useOS : false,
    fileExists: (file) =>
      extensionByProbePath.has(file) ? true : insideCorpus(file) ? serverFS.useOS : false,
    getAccessibleEntries: (directory) =>
      directory === PROBE_DIR
        ? { files: probeFileNames, directories: [], symlinks: undefined }
        : insideCorpus(directory)
          ? serverFS.useOS
          : { files: [], directories: [], symlinks: undefined },
    readFile: (file) => (insideCorpus(file) ? serverFS.useOS : undefined),
    realpath: (path) => (path.startsWith(PROBE_DIR) ? serverFS.identity : serverFS.useOS),
    stat: (path) => (insideCorpus(path) ? serverFS.useOS : undefined),
    writeFile: () => serverFS.noop,
    removeFile: () => serverFS.noop,
  },
});

try {
  const probeParsed = tsrsApi.parseJsonConfigFileContent(
    { compilerOptions: { allowJs: true }, include: ["*"] },
    { configDirectory: PROBE_DIR },
  );
  scriptExtensions = probeParsed.fileNames
    .flatMap((fileName) => {
      const extension = extensionByProbePath.get(fileName);
      return extension === undefined || extension === "" ? [] : [extension];
    })
    .toSorted();
  const scriptExtensionSet = new Set(scriptExtensions);

  const filesByConfig = new Map<string, string[]>();
  const configByDirectory = new Map<string, string | undefined>();
  const NO_CONFIG_KEY = "";
  for (const path of tracked) {
    if (!scriptExtensionSet.has(extname(path))) {
      continue;
    }
    const absolutePath = join(CORPUS, path);
    const dir = dirname(absolutePath);
    let configPath: string | undefined;
    if (configByDirectory.has(dir)) {
      configPath = configByDirectory.get(dir);
    } else {
      configPath = findUpInCorpus(dir, "tsconfig.json");
      configByDirectory.set(dir, configPath);
    }
    const groupKey = configPath ?? NO_CONFIG_KEY;
    const group = filesByConfig.get(groupKey) ?? [];
    group.push(absolutePath);
    filesByConfig.set(groupKey, group);
  }

  const groupEntries = [...filesByConfig.entries()];
  for (const [configKey] of groupEntries) {
    if (configKey === NO_CONFIG_KEY) {
      continue;
    }
    const configRel = corpusPath(configKey);
    if (configRel === undefined) {
      continue;
    }
    const parsed = tsrsApi.parseConfigFile(configKey);
    for (const diagnostic of parsed.errors) {
      configDiagnostics.push({
        tsconfig: configRel,
        code: diagnostic.code,
        message: flattenDiagnosticMessage(diagnostic, "\n")
          .replaceAll(`${CORPUS}/`, "")
          .replaceAll(CORPUS, "."),
      });
    }
    optionsByConfig.set(configKey, parsed.options);
  }

  const snapshot = tsrsApi.createSnapshot({
    createPrograms: groupEntries.map(([configKey, groupFiles]) => ({
      rootFiles: groupFiles,
      compilerOptions: {
        ...optionsByConfig.get(configKey),
        allowJs: true,
        noEmit: true,
      },
    })),
  });

  try {
    for (let index = 0; index < groupEntries.length; index += 1) {
      const entry = groupEntries[index];
      const program = snapshot.operation.createdPrograms[index];
      if (entry === undefined || program === undefined) {
        continue;
      }
      const [configKey, groupFiles] = entry;
      const resolver = tsrsApi.createModuleResolver({
        ...optionsByConfig.get(configKey),
        allowJs: true,
      });
      try {
        for (const absolutePath of groupFiles) {
          const path = corpusPath(absolutePath);
          if (path === undefined) {
            continue;
          }
          const sourceFile = program.getSourceFile(absolutePath);
          if (sourceFile === undefined) {
            throw new Error(`tsrs program did not load ${path}`);
          }
          scriptFiles.add(path);
          declarations.push(...declarationsOf(path, sourceFile));
          if (sourceFile.isDeclarationFile) {
            continue;
          }
          sourceFiles.add(path);
          const fileReferences: OracleReference[] = [];
          const seenStarts = new Set<number>();
          for (const usage of sourceFile.imports) {
            if (!isStringLiteralLikeNode(usage)) {
              continue;
            }
            seenStarts.add(usage.getStart(sourceFile));
            importReferences += 1;
            const resolved = program.getResolvedModuleFromModuleSpecifier(usage, absolutePath);
            if (resolved === undefined) {
              unresolvedReferences += 1;
            }
            fileReferences.push({
              ...referenceKind(usage),
              specifier: usage.text,
              line: sourceFile.getLineAndCharacterOfPosition(usage.getStart(sourceFile)).line + 1,
              resolved: resolved !== undefined,
              target: resolved === undefined ? undefined : corpusPath(resolved.resolvedFileName),
            });
          }
          for (const usage of extraRequireSpecifiers(sourceFile, seenStarts)) {
            importReferences += 1;
            const resolved = resolver.resolveModuleName(
              usage.text,
              dirname(absolutePath),
              ModuleKind.CommonJS,
            ).resolvedModule;
            if (resolved === undefined) {
              unresolvedReferences += 1;
            }
            fileReferences.push({
              ...referenceKind(usage),
              specifier: usage.text,
              line: sourceFile.getLineAndCharacterOfPosition(usage.getStart(sourceFile)).line + 1,
              resolved: resolved !== undefined,
              target: resolved === undefined ? undefined : corpusPath(resolved.resolvedFileName),
            });
          }
          references.set(path, fileReferences);
        }
      } finally {
        resolver.dispose();
      }
    }
  } finally {
    snapshot.dispose();
  }
} finally {
  tsrsApi.close();
}

const importers = new Map<string, Set<string>>(
  [...sourceFiles].map((path) => [path, new Set<string>()]),
);
let externalReferences = 0;
let internalEdges = 0;
for (const [importer, fileReferences] of references) {
  for (const { resolved, target } of fileReferences) {
    if (!resolved) {
      continue;
    }
    if (target === undefined || !sourceFiles.has(target)) {
      externalReferences += 1;
    } else if (target !== importer) {
      const direct = importersOf(target);
      if (!direct.has(importer)) {
        direct.add(importer);
        internalEdges += 1;
      }
    }
  }
}
const oracleDependents = dependentsOf(TARGET);
function gitGrep(corpus: string, args: readonly string[]): string {
  const result = spawnSync("git", ["-C", corpus, ...args], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  });
  if (result.error !== undefined) {
    throw new Error(`git ${args.join(" ")} failed to spawn: ${result.error.message}`, {
      cause: result.error,
    });
  }
  if (result.status === 1) {
    return "";
  }
  if (result.status !== 0) {
    throw new Error(`git ${args.join(" ")} failed (${String(result.status)}): ${result.stderr}`);
  }
  return result.stdout;
}

const oracleDirect = importersOf(TARGET);

indexFull(CORPUS);

const impact = impactOf(TARGET);
if (impact.truncated) {
  throw new Error(`codemap impact truncated its lists for ${TARGET}`);
}
const grepRepoArgs = ["grep", "-l", "-z", "-F", TARGET_STEM];
const grepScopedArgs = [...grepRepoArgs, "--", TARGET_SCOPE];
const grepRepo = new Set(
  gitGrep(CORPUS, grepRepoArgs)
    .split("\0")
    .filter((path) => path !== "" && path !== TARGET),
);
const grepScoped = new Set(
  gitGrep(CORPUS, grepScopedArgs)
    .split("\0")
    .filter((path) => path !== "" && path !== TARGET),
);
const dependentBaselines = (oracle: Set<string>): OracleComparison[] => [
  compare(`git ${grepRepoArgs.join(" ")}, the target left out`, oracle, grepRepo),
  compare(`git ${grepScopedArgs.join(" ")}, the target left out`, oracle, grepScoped),
];

const packageOf = new Map<string, string>(
  [...oracleDependents].map((dependent) => [dependent, packageDirOf(dependent)]),
);
const oracleTests = jestListedAmong(oracleDependents);
const testPackages: OracleTestPackage[] = [...new Set(packageOf.values())]
  .toSorted()
  .map((packageDir) => {
    const listing = jestListing(packageDir);
    return {
      package_dir: packageDir,
      jest_version: listing.version,
      listed_tests: listing.listed.size,
      oracle_dependents: [...packageOf.values()].filter((dir) => dir === packageDir).length,
    };
  });
const stemFolded = TARGET_STEM.toLowerCase();
const testBaselines: OracleComparison[] = [
  compare(
    `git ls-files: paths containing "${stemFolded}" and "test" or "spec", case-insensitive`,
    oracleTests,
    new Set(
      tracked.filter((path) => {
        const folded = path.toLowerCase();
        return folded.includes(stemFolded) && (folded.includes("test") || folded.includes("spec"));
      }),
    ),
  ),
  compare(
    `git ${grepScopedArgs.join(" ")}: paths containing "test" or "spec", case-insensitive`,
    oracleTests,
    new Set(
      [...grepScoped].filter((path) => {
        const folded = path.toLowerCase();
        return folded.includes("test") || folded.includes("spec");
      }),
    ),
  ),
];

const scriptPathspecs = scriptExtensions.map((extension) => `*${extension}`);
const symbolQueries: OracleSymbolQuery[] = [];
for (const query of SYMBOL_QUERIES) {
  const hits: unknown = JSON.parse(
    execFileSync(CODEMAP, ["symbols", query, "--root", CORPUS, "--json"], {
      encoding: "utf8",
      maxBuffer: MAX_OUTPUT_BYTES,
    }),
  );
  if (!validateSymbolSearch(hits)) {
    throw new Error(
      `codemap symbols --json fails its output schema: ${ajv2020.errorsText(validateSymbolSearch.errors)}`,
    );
  }
  if (hits.truncated || hits.total_hits !== hits.hits.length) {
    throw new Error(
      `codemap symbols ${query} returned ${hits.hits.length} of ${hits.total_hits} hits`,
    );
  }
  const folded = query.toLowerCase();
  const oracle = lineKeys(
    "the oracle",
    declarations.filter(([, name]) => name.toLowerCase().includes(folded)),
  );
  const codemap = lineKeys(
    `codemap symbols ${query}`,
    hits.hits
      .filter((hit) => scriptFiles.has(hit.path))
      .map((hit): [string, string] => [`${hit.path}:${hit.line}`, hit.name]),
  );
  const grepArgs = ["grep", "-n", "-z", "-F", query, "--", ...scriptPathspecs];
  const grepped = new Set<string>();
  for (const line of gitGrep(CORPUS, grepArgs).split("\n")) {
    if (line === "") {
      continue;
    }
    const fields = line.split("\0");
    const [path, lineNumber] = fields;
    if (
      fields.length !== 3 ||
      path === undefined ||
      lineNumber === undefined ||
      !scriptFiles.has(path)
    ) {
      throw new Error(
        `git ${grepArgs.join(" ")} printed a line that is not path, line and text of an oracle file: ${line}`,
      );
    }
    grepped.add(`${path}:${lineNumber}`);
  }
  symbolQueries.push({
    query,
    declarations: {
      oracle_items: [...oracle].toSorted(),
      codemap: compare(`codemap symbols ${query} --json`, oracle, codemap),
      baselines: [compare(`git ${grepArgs.join(" ")}`, oracle, grepped)],
    },
    grep_lines: gitGrep(CORPUS, ["grep", "-n", "-F", query])
      .split("\n")
      .filter((line) => line !== "").length,
    codemap_outside_oracle_scope: hits.hits
      .filter((hit) => !scriptFiles.has(hit.path))
      .map((hit) => `${hit.path}:${hit.line}:${hit.name}`)
      .toSorted(),
    false_negatives_in_unparsed_files: [],
  });
}

const map: unknown = JSON.parse(
  execFileSync(
    CODEMAP,
    ["map", "--focus", HUB_FOCUS, "--limit", String(HUB_LIMIT), "--root", CORPUS, "--json"],
    { encoding: "utf8", maxBuffer: MAX_OUTPUT_BYTES },
  ),
);
if (!validateRepoMap(map)) {
  throw new Error(
    `codemap map --json fails its output schema: ${ajv2020.errorsText(validateRepoMap.errors)}`,
  );
}
if (map.files.length !== HUB_LIMIT) {
  throw new Error(`codemap map returned ${map.files.length} of ${HUB_LIMIT} files`);
}
const hubRows: OracleHub[] = map.files.map((file) => ({
  path: file.path,
  codemap_importers: file.importers,
  oracle_importers: importersOf(file.path).size,
  codemap_transitive_dependents: file.transitive_dependents,
  oracle_transitive_dependents: dependentsOf(file.path).size,
}));
const oracleRanking: OracleHub[] = [...sourceFiles]
  .filter((path) => path.startsWith(`${HUB_FOCUS}/`))
  .toSorted()
  .toSorted((a, b) => importersOf(b).size - importersOf(a).size)
  .slice(0, HUB_LIMIT)
  .map((path) => {
    const counts = impactOf(path);
    return {
      path,
      codemap_importers: counts.direct_dependents,
      oracle_importers: importersOf(path).size,
      codemap_transitive_dependents: counts.total_dependents,
      oracle_transitive_dependents: dependentsOf(path).size,
    };
  });
if (oracleRanking.length !== HUB_LIMIT) {
  throw new Error(
    `the oracle has ${oracleRanking.length} of ${HUB_LIMIT} source files under ${HUB_FOCUS}`,
  );
}
const rankedPaths = new Set(oracleRanking.map((hub) => hub.path));

const edgeKey = (importer: string, target: string): string => `${importer} -> ${target}`;
const oracleEdges = new Set(
  [...importers].flatMap(([target, direct]) =>
    [...direct].map((importer) => edgeKey(importer, target)),
  ),
);
const contexts = await mapPooled([...sourceFiles].toSorted(), CONTEXT_CONCURRENCY, (path) =>
  contextOf(CORPUS, path),
);
const unparsedSources = new Map(
  contexts
    .filter((context) => !context.parsed)
    .map((context) => [context.path, context.unparsed_reason ?? "unknown"]),
);
for (const lookup of symbolQueries) {
  lookup.false_negatives_in_unparsed_files =
    lookup.declarations.codemap.false_negative_items.filter((item) =>
      unparsedSources.has(item.slice(0, item.lastIndexOf(":"))),
    );
}
const codemapEdges = new Set(
  contexts.flatMap((context) =>
    context.imports
      .filter((dependency) => sourceFiles.has(dependency.path) && dependency.path !== context.path)
      .map((dependency) => edgeKey(context.path, dependency.path)),
  ),
);

const sampledTargets = sampleBySha256(
  [...sourceFiles].filter((path) => importersOf(path).size > 0),
  SAMPLE_SIZE,
);
const targetSamples: OracleTargetSample[] = sampledTargets.map((target) => {
  const sampleImpact = impactOf(target);
  if (sampleImpact.truncated) {
    throw new Error(`codemap impact truncated its lists for ${target}`);
  }
  const dependents = dependentsOf(target);
  const codemapDependents = new Set(sampleImpact.dependents.map((dependent) => dependent.path));
  return {
    target,
    transitive_dependents: compare(
      `codemap impact ${target} --json: dependents`,
      dependents,
      codemapDependents,
    ),
    transitive_dependents_parsed_importers: compare(
      `codemap impact ${target} --json: dependents, against the oracle's dependents through importers codemap parsed`,
      dependentsOf(target, (importer) => !unparsedSources.has(importer)),
      codemapDependents,
    ),
    direct_importers: compare(
      `codemap impact ${target} --json: dependents at depth 1`,
      importersOf(target),
      new Set(
        sampleImpact.dependents
          .filter((dependent) => dependent.depth === 1)
          .map((dependent) => dependent.path),
      ),
    ),
    covering_tests: compare(
      `codemap impact ${target} --json: tests`,
      jestListedAmong(dependents),
      new Set(sampleImpact.tests),
    ),
  };
});

const pagerankConfig = readCodemapConfig(join(CORPUS, ".codemap.toml")).pagerank;
if (
  pagerankConfig?.alpha === undefined ||
  pagerankConfig.max_iter === undefined ||
  pagerankConfig.tol === undefined
) {
  throw new Error(
    `${CORPUS}/.codemap.toml states no [pagerank] alpha, max_iter and tol; write it with codemap init`,
  );
}
const pagerankAlpha = pagerankConfig.alpha;
const pagerankMaxIter = pagerankConfig.max_iter;
const pagerankTol = pagerankConfig.tol;
const weightsFrom = new Map<string, Map<string, number>>();
for (const [importer, fileReferences] of references) {
  for (const reference of fileReferences) {
    const target = reference.target;
    if (target === undefined || target === importer || !scriptFiles.has(target)) {
      continue;
    }
    const weights = weightsFrom.get(importer) ?? new Map<string, number>();
    weights.set(target, (weights.get(target) ?? 0) + edgeWeight(reference));
    weightsFrom.set(importer, weights);
  }
}
const rankNodes = [...scriptFiles].toSorted();
const networkx: unknown = JSON.parse(
  execFileSync(PAGERANK_PYTHON, ["-I", join(REPO_ROOT, "scripts", "pagerank-oracle.py")], {
    input: JSON.stringify({
      nodes: rankNodes,
      edges: [...weightsFrom].flatMap(([importer, weights]) =>
        [...weights].map(([target, weight]) => [importer, target, weight]),
      ),
      personalization: rankNodes.filter((path) => path.startsWith(`${HUB_FOCUS}/`)),
      alpha: pagerankAlpha,
      max_iter: pagerankMaxIter,
      tol: pagerankTol,
    }),
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  }),
);
if (!validateNetworkxPageRank(networkx)) {
  throw new Error(
    `scripts/pagerank-oracle.py printed output that fails its schema: ${ajv2020.errorsText(validateNetworkxPageRank.errors)}`,
  );
}
const networkxTop = networkx.ranks
  .filter((ranked) => ranked.path.startsWith(`${HUB_FOCUS}/`))
  .toSorted((a, b) => b.score - a.score || a.path.localeCompare(b.path))
  .slice(0, HUB_LIMIT);
const codemapTop = map.files.map((file) => ({ path: file.path, score: file.rank }));

const diagnosticsOutput = diagnosticsOf(CORPUS);
const loadTimeTargets = new Map<string, Set<string>>();
for (const [importer, fileReferences] of references) {
  for (const reference of fileReferences) {
    const target = reference.target;
    if (
      target !== undefined &&
      target !== importer &&
      sourceFiles.has(target) &&
      LOAD_TIME_KINDS.includes(reference.kind)
    ) {
      const targets = loadTimeTargets.get(importer) ?? new Set<string>();
      targets.add(target);
      loadTimeTargets.set(importer, targets);
    }
  }
}
const oracleCycles = stronglyConnected([...sourceFiles].toSorted(), (node) =>
  [...(loadTimeTargets.get(node) ?? [])].toSorted(),
);
const codemapCycles = diagnosticsOutput.import_cycles.filter((cycle) =>
  cycle.some((path) => sourceFiles.has(path)),
);
const trackedPaths = new Set(tracked);
const isRelative = (specifier: string): boolean =>
  specifier === "." ||
  specifier === ".." ||
  specifier.startsWith("./") ||
  specifier.startsWith("../") ||
  specifier.startsWith("/");
const unresolvedKey = (path: string, specifier: string): string => `${path}: ${specifier}`;
const oracleUnresolved = new Set(
  [...references].flatMap(([importer, fileReferences]) =>
    fileReferences
      .filter(
        (reference) =>
          isRelative(reference.specifier) &&
          (reference.target === undefined || !trackedPaths.has(reference.target)),
      )
      .map((reference) => unresolvedKey(importer, reference.specifier)),
  ),
);
const codemapUnresolved = diagnosticsOutput.unresolved_imports.filter(
  (unresolved) => sourceFiles.has(unresolved.path) && isRelative(unresolved.specifier),
);

const report: OracleReport = {
  generated_at: new Date().toISOString(),
  corpus_root: relative(REPO_ROOT, CORPUS).split(sep).join("/"),
  corpus_commit: corpusCommit,
  typescript_version: `${typescriptVersion} (tsrs ${version})`,
  codemap_version: codemapVersion(),
  graph: {
    tracked_files: tracked.length,
    source_files: sourceFiles.size,
    declaration_files: scriptFiles.size - sourceFiles.size,
    tsconfig_files: optionsByConfig.size,
    import_references: importReferences,
    internal_edges: internalEdges,
    external_references: externalReferences,
    unresolved_references: unresolvedReferences,
  },
  config_diagnostics: configDiagnostics,
  target: TARGET,
  transitive_dependents: {
    oracle_items: [...oracleDependents].toSorted(),
    codemap: compare(
      `codemap impact ${TARGET} --json: dependents`,
      oracleDependents,
      new Set(impact.dependents.map((dependent) => dependent.path)),
    ),
    baselines: dependentBaselines(oracleDependents),
  },
  direct_importers: {
    oracle_items: [...oracleDirect].toSorted(),
    codemap: compare(
      `codemap impact ${TARGET} --json: dependents at depth 1`,
      oracleDirect,
      new Set(
        impact.dependents
          .filter((dependent) => dependent.depth === 1)
          .map((dependent) => dependent.path),
      ),
    ),
    baselines: dependentBaselines(oracleDirect),
  },
  test_packages: testPackages,
  covering_tests: {
    oracle_items: [...oracleTests].toSorted(),
    codemap: compare(`codemap impact ${TARGET} --json: tests`, oracleTests, new Set(impact.tests)),
    baselines: testBaselines,
  },
  symbols: symbolQueries,
  hubs: {
    focus: HUB_FOCUS,
    limit: HUB_LIMIT,
    oracle_ranking: oracleRanking,
    codemap: compare(
      `codemap map --focus ${HUB_FOCUS} --limit ${HUB_LIMIT} --json`,
      rankedPaths,
      new Set(hubRows.map((hub) => hub.path)),
    ),
    baselines: [
      compare(
        `git ls-files -- ${HUB_FOCUS}: .ts and .js files outside __tests__ whose path contains "index" or "entrypoint", case-insensitive`,
        rankedPaths,
        new Set(
          tracked.filter((path) => {
            const folded = path.toLowerCase();
            return (
              path.startsWith(`${HUB_FOCUS}/`) &&
              !path.includes("/__tests__/") &&
              (path.endsWith(".ts") || path.endsWith(".js")) &&
              (folded.includes("index") || folded.includes("entrypoint"))
            );
          }),
        ),
      ),
    ],
    rows: hubRows,
  },
  codemap_unparsed_files: [...unparsedSources]
    .map(([path, reason]) => `${path} (${reason})`)
    .toSorted(),
  edges: compare(
    "codemap context <file> --json: imports between oracle source files",
    oracleEdges,
    codemapEdges,
  ),
  edges_parsed_importers: compare(
    "codemap context <file> --json: imports between oracle source files, against the oracle's edges from importers codemap parsed",
    new Set(
      [...oracleEdges].filter((edge) => !unparsedSources.has(edge.slice(0, edge.indexOf(" -> ")))),
    ),
    codemapEdges,
  ),
  sampled_targets: {
    selection: `the ${String(SAMPLE_SIZE)} oracle source files with at least one importer whose path has the lowest SHA-256`,
    targets: targetSamples,
    transitive_dependents: pooled(targetSamples.map((sample) => sample.transitive_dependents)),
    transitive_dependents_parsed_importers: pooled(
      targetSamples.map((sample) => sample.transitive_dependents_parsed_importers),
    ),
    direct_importers: pooled(targetSamples.map((sample) => sample.direct_importers)),
    covering_tests: pooled(targetSamples.map((sample) => sample.covering_tests)),
  },
  pagerank: {
    focus: HUB_FOCUS,
    limit: HUB_LIMIT,
    networkx_version: networkx.networkx_version,
    alpha: pagerankAlpha,
    max_iter: pagerankMaxIter,
    tol: pagerankTol,
    oracle_ranking: networkxTop,
    codemap_ranking: codemapTop,
    codemap: compare(
      `codemap map --focus ${HUB_FOCUS} --limit ${String(HUB_LIMIT)} --json`,
      new Set(networkxTop.map((ranked) => ranked.path)),
      new Set(codemapTop.map((ranked) => ranked.path)),
    ),
  },
  diagnostics: {
    oracle_cycles: oracleCycles.length,
    codemap_cycles: codemapCycles.length,
    cycle_files: compare(
      "codemap diagnostics --json: files in import_cycles",
      new Set(oracleCycles.flat()),
      new Set(codemapCycles.flat().filter((path) => sourceFiles.has(path))),
    ),
    unresolved_relative_imports: compare(
      "codemap diagnostics --json: unresolved_imports with a relative specifier",
      oracleUnresolved,
      new Set(
        codemapUnresolved.map((unresolved) => unresolvedKey(unresolved.path, unresolved.specifier)),
      ),
    ),
    codemap_unresolved_other: diagnosticsOutput.unresolved_imports
      .filter(
        (unresolved) => !sourceFiles.has(unresolved.path) || !isRelative(unresolved.specifier),
      )
      .map((unresolved) => unresolvedKey(unresolved.path, unresolved.specifier))
      .toSorted(),
  },
  gates: [],
};
report.gates = gateMetrics(
  ORACLE_FLOORS,
  new Map([
    ...scoreMetrics("edges", report.edges),
    ...scoreMetrics("edges_parsed_importers", report.edges_parsed_importers),
    ...scoreMetrics(
      "sampled.transitive_dependents_parsed_importers",
      report.sampled_targets.transitive_dependents_parsed_importers,
    ),
    ...scoreMetrics("target.transitive_dependents", report.transitive_dependents.codemap),
    ...scoreMetrics("target.direct_importers", report.direct_importers.codemap),
    ...scoreMetrics("target.covering_tests", report.covering_tests.codemap),
    ...scoreMetrics("sampled.transitive_dependents", report.sampled_targets.transitive_dependents),
    ...scoreMetrics("sampled.direct_importers", report.sampled_targets.direct_importers),
    ...scoreMetrics("sampled.covering_tests", report.sampled_targets.covering_tests),
    ...report.symbols.flatMap((lookup) =>
      scoreMetrics(`symbols.${lookup.query}`, lookup.declarations.codemap),
    ),
    ...scoreMetrics("pagerank.top", report.pagerank.codemap),
    ...scoreMetrics("diagnostics.cycle_files", report.diagnostics.cycle_files),
    ...scoreMetrics(
      "diagnostics.unresolved_relative_imports",
      report.diagnostics.unresolved_relative_imports,
    ),
  ]),
);
if (!validateOracleReport(report)) {
  throw new Error(
    `oracle report fails its schema: ${ajv2020.errorsText(validateOracleReport.errors)}`,
  );
}
const formatted = await format(OUT_FILE, JSON.stringify(report));
if (formatted.errors.length > 0) {
  throw new Error(`oxfmt could not format ${OUT_FILE}: ${JSON.stringify(formatted.errors)}`);
}
writeFileSync(OUT_FILE, formatted.code);
console.log(`wrote ${OUT_FILE}`);
const failedGates = report.gates.filter((gate) => !gate.passed);
for (const gate of failedGates) {
  console.error(
    `oracle gate ${gate.metric}: measured ${String(gate.measured)}, floor ${gate.floor === null ? "none recorded in scripts/oracle-floors.mts" : String(gate.floor)}`,
  );
}
if (failedGates.length > 0) {
  process.exitCode = 1;
}
