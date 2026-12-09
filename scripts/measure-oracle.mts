#!/usr/bin/env oxnode
/**
 * Measures codemap's answers on the facebook/react corpus against an oracle that shares no code
 * with codemap. The TypeScript compiler API decides the import graph (`preProcessFile`,
 * `resolveModuleName`) and the declarations (its parser), and each package's own Jest decides which
 * files are tests (`jest --listTests`). Writes `docs/_generated/oracle-measurements.json`.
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
import { dirname, isAbsolute, join, relative, sep } from "node:path";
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
const HUB_LIMIT = WIDGETS.hubs.hubs.length;
const SYMBOL_QUERIES = WIDGETS.symbols.map((lookup) => lookup.query);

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
 * accessors and function-valued properties of top-level classes. Keys are `path:line:name`.
 */
function declarationsOf(path: string, sourceFile: SourceFile): Map<string, string> {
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
  const out = new Map<string, string>();
  for (const [name, node] of topLevel) {
    const line = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
    out.set(`${path}:${line}:${name}`, name);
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
        out.set(`${path}:${line}:${member.name.text}`, member.name.text);
      }
    }
  }
  return out;
}

/** Every source file that reaches `start` over import edges, `start` excluded. */
function dependentsOf(start: string, importers: Map<string, Set<string>>): Set<string> {
  const reached = new Set<string>([start]);
  const queue = [start];
  for (const current of queue) {
    const direct = importers.get(current);
    if (direct === undefined) {
      continue;
    }
    for (const importer of direct) {
      if (!reached.has(importer)) {
        reached.add(importer);
        queue.push(importer);
      }
    }
  }
  reached.delete(start);
  return reached;
}

function compare(oracle: Set<string>, codemap: Set<string>): OracleComparison {
  const truePositives = codemap.intersection(oracle).size;
  const falsePositiveItems = [...codemap.difference(oracle)].toSorted();
  const falseNegativeItems = [...oracle.difference(codemap)].toSorted();
  return {
    oracle_count: oracle.size,
    codemap_count: codemap.size,
    true_positives: truePositives,
    false_positives: falsePositiveItems.length,
    false_negatives: falseNegativeItems.length,
    precision: codemap.size === 0 ? null : truePositives / codemap.size,
    recall: oracle.size === 0 ? null : truePositives / oracle.size,
    false_positive_items: falsePositiveItems,
    false_negative_items: falseNegativeItems,
  };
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
const declarations = new Map<string, string>();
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
  for (const [key, name] of declarationsOf(path, sourceFile)) {
    declarations.set(key, name);
  }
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

if (!sourceFiles.has(TARGET)) {
  throw new Error(`${TARGET} is not a tracked source file of ${CORPUS}`);
}

const importers = new Map<string, Set<string>>();
let externalReferences = 0;
let internalEdges = 0;
for (const [importer, targets] of resolvedTargets) {
  for (const target of targets) {
    if (target === undefined || !sourceFiles.has(target)) {
      externalReferences += 1;
    } else if (target !== importer) {
      const set = importers.get(target) ?? new Set<string>();
      if (!set.has(importer)) {
        set.add(importer);
        internalEdges += 1;
      }
      importers.set(target, set);
    }
  }
}

// codemap keeps each file's import resolution until that file, a `package.json` or a tsconfig
// changes (`src/inventory.rs`, `sync_with_scan`); installing `node_modules` changes none of them,
// so only a rebuilt index reads the same installed corpus as the oracle.
execFileSync(CODEMAP, ["index", "--full", "--root", CORPUS], {
  stdio: ["ignore", "ignore", "inherit"],
});

// a. Blast radius.
const impact: unknown = JSON.parse(
  execFileSync(CODEMAP, ["impact", TARGET, "--root", CORPUS, "--json"], {
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
  }),
);
if (!validateImpact(impact)) {
  throw new Error(
    `codemap impact --json fails its output schema: ${ajv2020.errorsText(validateImpact.errors)}`,
  );
}
if (impact.truncated) {
  throw new Error(`codemap impact truncated its lists for ${TARGET}`);
}
const oracleDependents = dependentsOf(TARGET, importers);
const oracleDirect = importers.get(TARGET) ?? new Set<string>();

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

// c. Symbol lookup, case-insensitive substring like codemap's FTS5 trigram index.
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
  const oracle = new Set<string>();
  for (const [key, name] of declarations) {
    if (name.toLowerCase().includes(folded)) {
      oracle.add(key);
    }
  }
  const inScope = new Set<string>();
  const outside = new Set<string>();
  for (const hit of hits.hits) {
    const key = `${hit.path}:${hit.line}:${hit.name}`;
    if (scriptFiles.has(hit.path)) {
      inScope.add(key);
    } else {
      outside.add(key);
    }
  }
  symbolQueries.push({
    query,
    comparison: compare(oracle, inScope),
    codemap_outside_oracle_scope: [...outside].toSorted(),
  });
}

// d. Hubs.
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
const hubs: OracleHub[] = map.files.map((file) => {
  if (!sourceFiles.has(file.path)) {
    throw new Error(`codemap hub ${file.path} is not an oracle source file`);
  }
  return {
    path: file.path,
    codemap_importers: file.importers,
    oracle_importers: importers.get(file.path)?.size ?? 0,
    codemap_transitive_dependents: file.transitive_dependents,
    oracle_transitive_dependents: dependentsOf(file.path, importers).size,
  };
});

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
  transitive_dependents: compare(
    oracleDependents,
    new Set(impact.dependents.map((dependent) => dependent.path)),
  ),
  direct_importers: compare(
    oracleDirect,
    new Set(
      impact.dependents
        .filter((dependent) => dependent.depth === 1)
        .map((dependent) => dependent.path),
    ),
  ),
  test_packages: testPackages,
  covering_tests: compare(oracleTests, new Set(impact.tests)),
  symbols: symbolQueries,
  hubs,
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
