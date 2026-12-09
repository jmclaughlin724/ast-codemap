#!/usr/bin/env oxnode
/**
 * Measures codemap's answers on the facebook/react corpus against an oracle that shares no code
 * with codemap. The TypeScript compiler API decides the import graph (`preProcessFile`,
 * `resolveModuleName`) and the declarations (its parser), and each package's own Jest decides which
 * files are tests (`jest --listTests`). The searches an agent runs without codemap (`git grep`,
 * `git ls-files`) are graded against the same oracle. Writes
 * `docs/_generated/oracle-measurements.json`, the one owner of every accuracy figure.
 *
 * TypeScript resolves a workspace package name only through the link the corpus's package manager
 * creates, so install both yarn workspaces of the corpus first, in `target/bench/react` and in
 * `target/bench/react/compiler`:
 *   npx yarn@1.22.22 install --frozen-lockfile --ignore-scripts --non-interactive
 *
 * Usage: npm run bench:oracle
 */

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { basename, dirname, extname, isAbsolute, join, relative, sep } from "node:path";
import { format } from "oxfmt";
import {
  Extension,
  ModifierFlags,
  NodeFlags,
  ScriptTarget,
  createSourceFile,
  findConfigFile,
  flattenDiagnosticMessageText,
  forEachChild,
  getCombinedModifierFlags,
  getDefaultCompilerOptions,
  getImpliedNodeFormatForFile,
  getModeForUsageLocation,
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
  isStringLiteralLike,
  isTypeAliasDeclaration,
  isVariableStatement,
  parseJsonSourceFileConfigFileContent,
  preProcessFile,
  readJsonConfigFile,
  resolveModuleName,
  sys,
  version,
} from "typescript";
import type {
  ArrayBindingElement,
  BindingName,
  ClassDeclaration,
  CompilerOptions,
  Expression,
  Identifier,
  Node,
  SourceFile,
  StringLiteralLike,
} from "typescript";
import {
  MAX_OUTPUT_BYTES,
  REACT_CORPUS,
  REPO_ROOT,
  readVisualWidgets,
} from "./generated-inputs.mts";
import type { ImpactOutput } from "../docs/_generated/types/impact.output.schema.ts";
import type {
  OracleComparison,
  OracleConfigDiagnostic,
  OracleHub,
  OracleReport,
  OracleSymbolQuery,
  OracleTestPackage,
} from "./report-types.ts";
import {
  ajv2020,
  validateImpact,
  validateOracleReport,
  validateRepoMap,
  validateSymbolSearch,
} from "./validators.mts";

// TypeScript reports each resolved file by its real path (`sys.realpath`).
const CORPUS = realpathSync(REACT_CORPUS);
const CODEMAP = join(REPO_ROOT, "scripts", "codemap");
const OUT_FILE = join(REPO_ROOT, "docs", "_generated", "oracle-measurements.json");
// The oracle measures the records examples/agent_vs_codemap.rs measured.
const WIDGETS = readVisualWidgets();
const TARGET = WIDGETS.blast_radius.path;
const HUB_FOCUS = WIDGETS.hubs.focus;
const HUB_LIMIT = WIDGETS.hubs.limit;
const SYMBOL_QUERIES = WIDGETS.symbols.map((lookup) => lookup.query);
// An agent without codemap searches for the target's file stem, across the corpus and within the
// target's top-level directory.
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

/** The corpus-relative `/` path of an absolute path, or undefined when it lies outside the corpus. */
function corpusPath(absolutePath: string): string | undefined {
  const rel = relative(CORPUS, absolutePath);
  if (isAbsolute(rel) || rel === ".." || rel.startsWith(`..${sep}`)) {
    return undefined;
  }
  return rel.split(sep).join("/");
}

/** The string literal whose token starts at `pos`, the position `preProcessFile` records. */
function literalAt(node: Node, pos: number, sourceFile: SourceFile): StringLiteralLike | undefined {
  if (isStringLiteralLike(node) && node.getStart(sourceFile) === pos) {
    return node;
  }
  return forEachChild(node, (child) =>
    child.pos <= pos && pos < child.end ? literalAt(child, pos, sourceFile) : undefined,
  );
}

/**
 * True for a CommonJS require binding's initializer: `require("x")` with one string literal,
 * read through property access, element access or parentheses.
 */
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
    initializer.arguments.every((argument) => isStringLiteralLike(argument))
  );
}

function bindingIdentifiers(name: BindingName): Identifier[] {
  if (isIdentifier(name)) {
    return [name];
  }
  const elements: readonly ArrayBindingElement[] = name.elements;
  return elements.flatMap((element) =>
    isOmittedExpression(element) ? [] : bindingIdentifiers(element.name),
  );
}

/**
 * The declarations of one file that codemap's symbol search covers (`src/lang/js.rs`, `extract`):
 * one per top-level binding name (functions, classes, interfaces, type aliases, enums,
 * namespaces, variables; not imports or CommonJS require bindings), and the non-private methods,
 * accessors and function-valued properties of top-level classes, as `[path:line, name]` pairs.
 */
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
      (statement.flags & NodeFlags.GlobalAugmentation) === 0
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

/** The source files that import `path` directly; fails for a path that is not an oracle source file. */
function importersOf(path: string): Set<string> {
  const direct = importers.get(path);
  if (direct === undefined) {
    throw new Error(`${path} is not a tracked source file of ${CORPUS}`);
  }
  return direct;
}

/** Every source file that reaches `start` over import edges, `start` excluded. */
function dependentsOf(start: string): Set<string> {
  const reached = new Set<string>([start]);
  const queue = [start];
  for (const current of queue) {
    for (const importer of importersOf(current)) {
      if (!reached.has(importer)) {
        reached.add(importer);
        queue.push(importer);
      }
    }
  }
  reached.delete(start);
  return reached;
}

/** `found`, produced by `candidate`, against the oracle's answer to the same question. */
function compare(candidate: string, oracle: Set<string>, found: Set<string>): OracleComparison {
  const truePositives = found.intersection(oracle).size;
  const falsePositiveItems = [...found.difference(oracle)].toSorted();
  const falseNegativeItems = [...oracle.difference(found)].toSorted();
  return {
    candidate,
    candidate_count: found.size,
    oracle_count: oracle.size,
    true_positives: truePositives,
    false_positives: falsePositiveItems.length,
    false_negatives: falseNegativeItems.length,
    precision: found.size === 0 ? null : truePositives / found.size,
    recall: oracle.size === 0 ? null : truePositives / oracle.size,
    false_positive_items: falsePositiveItems,
    false_negative_items: falseNegativeItems,
  };
}

/**
 * The `path:line` keys of `[path:line, name]` pairs from `source`. Fails when one line holds two
 * names, because one `path:line` item would then stand for two declarations.
 */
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

/** `codemap impact <path> --json`, validated against its output schema. */
function impactOf(path: string): ImpactOutput {
  const impact: unknown = JSON.parse(
    execFileSync(CODEMAP, ["impact", path, "--root", CORPUS, "--json"], {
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

const tracked = execFileSync("git", ["-C", CORPUS, "ls-files", "-z"], {
  encoding: "utf8",
  maxBuffer: MAX_OUTPUT_BYTES,
})
  .split("\0")
  .filter((path) => path !== "");
const corpusCommit = execFileSync("git", ["-C", CORPUS, "rev-parse", "HEAD"], {
  encoding: "utf8",
}).trim();

// TypeScript parses `.json` as JSON and keeps build state in `.tsbuildinfo`; every other
// `Extension` names a JS or TS file. `createSourceFile` would parse an unknown name as TS.
const scriptExtensions = Object.values(Extension).filter(
  (extension) => extension !== Extension.Json && extension !== Extension.TsBuildInfo,
);
const noConfigOptions: CompilerOptions = { ...getDefaultCompilerOptions(), allowJs: true };
const optionsByConfig = new Map<string, CompilerOptions>();
const optionsByDirectory = new Map<string, CompilerOptions>();
const configDiagnostics: OracleConfigDiagnostic[] = [];

/** The options of the nearest `tsconfig.json` inside the corpus, or TypeScript's defaults plus `allowJs`. */
function optionsFor(directory: string): CompilerOptions {
  const known = optionsByDirectory.get(directory);
  if (known !== undefined) {
    return known;
  }
  const configPath = findConfigFile(directory, sys.fileExists.bind(sys));
  const configRel = configPath === undefined ? undefined : corpusPath(configPath);
  let options = noConfigOptions;
  if (configPath !== undefined && configRel !== undefined) {
    const parsedBefore = optionsByConfig.get(configPath);
    if (parsedBefore === undefined) {
      const parsed = parseJsonSourceFileConfigFileContent(
        readJsonConfigFile(configPath, sys.readFile.bind(sys)),
        sys,
        dirname(configPath),
        undefined,
        configPath,
      );
      for (const diagnostic of parsed.errors) {
        configDiagnostics.push({
          tsconfig: configRel,
          code: diagnostic.code,
          message: flattenDiagnosticMessageText(diagnostic.messageText, "\n"),
        });
      }
      optionsByConfig.set(configPath, parsed.options);
      options = parsed.options;
    } else {
      options = parsedBefore;
    }
  }
  optionsByDirectory.set(directory, options);
  return options;
}

const scriptFiles = new Set<string>();
const sourceFiles = new Set<string>();
const declarations: [string, string][] = [];
const resolvedTargets = new Map<string, (string | undefined)[]>();
let importReferences = 0;
let unresolvedReferences = 0;

for (const path of tracked) {
  if (!scriptExtensions.some((extension) => path.endsWith(extension))) {
    continue;
  }
  const absolutePath = join(CORPUS, path);
  const text = readFileSync(absolutePath, "utf8");
  const options = optionsFor(dirname(absolutePath));
  const sourceFile = createSourceFile(
    absolutePath,
    text,
    {
      languageVersion: ScriptTarget.Latest,
      impliedNodeFormat: getImpliedNodeFormatForFile(absolutePath, undefined, sys, options),
    },
    true,
  );
  scriptFiles.add(path);
  declarations.push(...declarationsOf(path, sourceFile));
  if (sourceFile.isDeclarationFile) {
    continue;
  }
  sourceFiles.add(path);
  const targets: (string | undefined)[] = [];
  for (const reference of preProcessFile(text, true, true).importedFiles) {
    importReferences += 1;
    const usage = literalAt(sourceFile, reference.pos, sourceFile);
    if (usage === undefined) {
      throw new Error(
        `${path}: TypeScript's parser has no string literal at offset ${reference.pos}, where preProcessFile found "${reference.fileName}"`,
      );
    }
    const resolved = resolveModuleName(
      reference.fileName,
      absolutePath,
      options,
      sys,
      undefined,
      undefined,
      getModeForUsageLocation(sourceFile, usage, options),
    ).resolvedModule;
    if (resolved === undefined) {
      unresolvedReferences += 1;
    } else {
      targets.push(corpusPath(resolved.resolvedFileName));
    }
  }
  resolvedTargets.set(path, targets);
}

const importers = new Map<string, Set<string>>(
  [...sourceFiles].map((path) => [path, new Set<string>()]),
);
let externalReferences = 0;
let internalEdges = 0;
for (const [importer, targets] of resolvedTargets) {
  for (const target of targets) {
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
const oracleDirect = importersOf(TARGET);

// codemap keeps each file's import resolution until that file, a `package.json` or a tsconfig
// changes (`src/inventory.rs`, `sync_with_scan`); installing `node_modules` changes none of them,
// so only a rebuilt index reads the same installed corpus as the oracle.
execFileSync(CODEMAP, ["index", "--full", "--root", CORPUS], {
  stdio: ["ignore", "ignore", "inherit"],
});

// a. Blast radius, and the content searches an agent runs for it without codemap. The target
// matches its own stem, and no agent lists it as its own dependent, so the searches leave it out.
const impact = impactOf(TARGET);
if (impact.truncated) {
  throw new Error(`codemap impact truncated its lists for ${TARGET}`);
}
const grepRepoArgs = ["grep", "-l", "-z", "-F", TARGET_STEM];
const grepScopedArgs = [...grepRepoArgs, "--", TARGET_SCOPE];
const grepRepo = new Set(
  execFileSync("git", ["-C", CORPUS, ...grepRepoArgs], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  })
    .split("\0")
    .filter((path) => path !== "" && path !== TARGET),
);
const grepScoped = new Set(
  execFileSync("git", ["-C", CORPUS, ...grepScopedArgs], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  })
    .split("\0")
    .filter((path) => path !== "" && path !== TARGET),
);
const dependentBaselines = (oracle: Set<string>): OracleComparison[] => [
  compare(`git ${grepRepoArgs.join(" ")}, the target left out`, oracle, grepRepo),
  compare(`git ${grepScopedArgs.join(" ")}, the target left out`, oracle, grepScoped),
];

// b. Covering tests: each dependent's package decides with the Jest yarn linked for it.
const packageOf = new Map<string, string>();
for (const dependent of oracleDependents) {
  const packageJson = findConfigFile(
    dirname(join(CORPUS, dependent)),
    sys.fileExists.bind(sys),
    "package.json",
  );
  const packageDir = packageJson === undefined ? undefined : corpusPath(dirname(packageJson));
  if (packageDir === undefined) {
    throw new Error(`${dependent} has no package.json inside ${CORPUS}`);
  }
  packageOf.set(dependent, packageDir);
}
const testPackages: OracleTestPackage[] = [];
const oracleTests = new Set<string>();
for (const packageDir of [...new Set(packageOf.values())].toSorted()) {
  const dependents = [...packageOf]
    .filter(([, dir]) => dir === packageDir)
    .map(([dependent]) => dependent);
  const cwd = join(CORPUS, packageDir);
  const jest = join(cwd, "node_modules", ".bin", "jest");
  if (!existsSync(jest)) {
    testPackages.push({
      package_dir: packageDir,
      jest_version: null,
      listed_tests: 0,
      oracle_dependents: dependents.length,
    });
    continue;
  }
  const listed = new Set<string>();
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
    listed.add(listedPath);
  }
  for (const dependent of dependents) {
    if (listed.has(dependent)) {
      oracleTests.add(dependent);
    }
  }
  testPackages.push({
    package_dir: packageDir,
    jest_version: execFileSync(jest, ["--version"], { cwd, encoding: "utf8" }).trim(),
    listed_tests: listed.size,
    oracle_dependents: dependents.length,
  });
}
// The file-name search and the content search an agent runs for the tests without codemap.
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

// c. Symbol lookup, case-insensitive substring like codemap's FTS5 trigram index, and the
// `git grep -n` an agent runs for it without codemap, over the files the oracle parses.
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
  for (const line of execFileSync("git", ["-C", CORPUS, ...grepArgs], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  }).split("\n")) {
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
    grep_lines: execFileSync("git", ["-C", CORPUS, "grep", "-n", "-F", query], {
      encoding: "utf8",
      maxBuffer: MAX_OUTPUT_BYTES,
    })
      .split("\n")
      .filter((line) => line !== "").length,
    codemap_outside_oracle_scope: hits.hits
      .filter((hit) => !scriptFiles.has(hit.path))
      .map((hit) => `${hit.path}:${hit.line}:${hit.name}`)
      .toSorted(),
  });
}

// d. Hubs: codemap ranks the files under the focus by PageRank; the oracle ranks them by their
// direct importers.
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
// Sorting by path first breaks importer-count ties by path: `toSorted` is stable.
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

const report: OracleReport = {
  generated_at: new Date().toISOString(),
  corpus_root: relative(REPO_ROOT, CORPUS).split(sep).join("/"),
  corpus_commit: corpusCommit,
  typescript_version: version,
  codemap_version: execFileSync(CODEMAP, ["--version"], { encoding: "utf8" }).trim(),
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
        `git ls-files -- ${HUB_FOCUS}: ${Extension.Ts} and ${Extension.Js} files outside __tests__ whose path contains "index" or "entrypoint", case-insensitive`,
        rankedPaths,
        new Set(
          tracked.filter((path) => {
            const folded = path.toLowerCase();
            return (
              path.startsWith(`${HUB_FOCUS}/`) &&
              !path.includes("/__tests__/") &&
              (path.endsWith(Extension.Ts) || path.endsWith(Extension.Js)) &&
              (folded.includes("index") || folded.includes("entrypoint"))
            );
          }),
        ),
      ),
    ],
    rows: hubRows,
  },
};
if (!validateOracleReport(report)) {
  throw new Error(
    `oracle report fails its schema: ${ajv2020.errorsText(validateOracleReport.errors)}`,
  );
}
// Generated files are formatted by oxfmt, the repository's formatter.
const formatted = await format(OUT_FILE, JSON.stringify(report));
if (formatted.errors.length > 0) {
  throw new Error(`oxfmt could not format ${OUT_FILE}: ${JSON.stringify(formatted.errors)}`);
}
writeFileSync(OUT_FILE, formatted.code);
console.log(`wrote ${OUT_FILE}`);
