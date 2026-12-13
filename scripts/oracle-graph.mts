import { createHash } from "node:crypto";
import { extname } from "node:path";
import {
  SyntaxKind,
  formatSyntaxKind,
  isArrayLiteralExpression,
  isCallExpression,
  isExportDeclaration,
  isExternalModuleReference,
  isIdentifier,
  isImportDeclaration,
  isImportEqualsDeclaration,
  isImportTypeNode,
  isLiteralTypeNode,
  isModuleDeclaration,
  isNamedExports,
  isNamespaceImport,
  isStringLiteralLikeNode,
  skipTrivia,
} from "tsrs/ast";
import type { ModuleDeclaration, Node, SourceFile, StringLiteralLikeNode } from "tsrs/ast";
import { serverFS } from "tsrs/fs";
import { API } from "tsrs/sync";
import type {
  OracleComparison,
  OracleEdgeKind,
  OracleFloor,
  OracleGate,
  OraclePooled,
} from "./report-types.ts";

export interface OracleReferenceKind {
  kind: OracleEdgeKind;
  symbols: number;
}

export interface OracleReference extends OracleReferenceKind {
  specifier: string;
  line: number;
  resolved: boolean;
  target: string | undefined;
}

export const LOAD_TIME_KINDS: OracleEdgeKind[] = ["static", "re_export", "require"];

export function isGlobalAugmentation(
  statement: ModuleDeclaration,
  sourceFile: SourceFile,
): boolean {
  const lastModifier = statement.modifiers?.at(-1);
  const afterModifiers =
    lastModifier === undefined ? statement.getStart(sourceFile) : lastModifier.end;
  return skipTrivia(sourceFile.text, afterModifiers) === statement.name.getStart(sourceFile);
}

export function extraRequireSpecifiers(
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

export function discoverScriptExtensions(paths: readonly string[]): string[] {
  const probeDir = "/__tsrs_ext_probe__";
  const uniqueExtensions = [
    ...new Set(paths.map((path) => extname(path)).filter((extension) => extension !== "")),
  ].toSorted();
  if (uniqueExtensions.length === 0) {
    return [];
  }
  const probeFiles = uniqueExtensions.map((extension, index) => `f${String(index)}${extension}`);
  const extensionByProbePath = new Map<string, string>(
    probeFiles.map((fileName, index) => [`${probeDir}/${fileName}`, uniqueExtensions[index] ?? ""]),
  );
  const api = new API({
    cwd: probeDir,
    fs: {
      directoryExists: (directory) => directory === probeDir,
      fileExists: (file) => extensionByProbePath.has(file),
      getAccessibleEntries: (directory) =>
        directory === probeDir
          ? { files: probeFiles, directories: [], symlinks: undefined }
          : { files: [], directories: [], symlinks: undefined },
      readFile: () => undefined,
      realpath: () => serverFS.identity,
      stat: () => undefined,
      writeFile: () => serverFS.noop,
      removeFile: () => serverFS.noop,
    },
  });
  try {
    const parsed = api.parseJsonConfigFileContent(
      { compilerOptions: { allowJs: true }, include: ["*"] },
      { configDirectory: probeDir },
    );
    return parsed.fileNames
      .flatMap((fileName) => {
        const extension = extensionByProbePath.get(fileName);
        return extension === undefined || extension === "" ? [] : [extension];
      })
      .toSorted();
  } finally {
    api.close();
  }
}

export function referenceKind(literal: StringLiteralLikeNode): OracleReferenceKind {
  const parent = literal.parent;
  if (isImportDeclaration(parent)) {
    const clause = parent.importClause;
    if (clause === undefined) {
      return { kind: "static", symbols: 1 };
    }
    const named = clause.namedBindings;
    const namedCount =
      named === undefined ? 0 : isNamespaceImport(named) ? 1 : named.elements.length;
    const count = (clause.name === undefined ? 0 : 1) + namedCount;
    const typeOnly = clause.phaseModifier === SyntaxKind.TypeKeyword;
    return { kind: typeOnly ? "type" : "static", symbols: Math.max(count, 1) };
  }
  if (isExportDeclaration(parent)) {
    const clause = parent.exportClause;
    const count = clause !== undefined && isNamedExports(clause) ? clause.elements.length : 1;
    return { kind: parent.isTypeOnly ? "type" : "re_export", symbols: Math.max(count, 1) };
  }
  if (isExternalModuleReference(parent)) {
    const declaration = parent.parent;
    const typeOnly = isImportEqualsDeclaration(declaration) && declaration.isTypeOnly;
    return { kind: typeOnly ? "type" : "require", symbols: 1 };
  }
  if (isCallExpression(parent)) {
    return {
      kind: parent.expression.kind === SyntaxKind.ImportKeyword ? "dynamic" : "require",
      symbols: 1,
    };
  }
  if (isArrayLiteralExpression(parent) && isCallExpression(parent.parent)) {
    return { kind: "require", symbols: 1 };
  }
  if (
    (isLiteralTypeNode(parent) && isImportTypeNode(parent.parent)) ||
    isModuleDeclaration(parent)
  ) {
    return { kind: "type", symbols: 1 };
  }
  throw new Error(
    `no import kind for the module specifier "${literal.text}" under a ${formatSyntaxKind(parent.kind)} node`,
  );
}

export function edgeWeight(reference: OracleReferenceKind): number {
  return reference.kind === "type" ? 0.5 * reference.symbols : reference.symbols;
}

interface TarjanFrame {
  node: string;
  successors: Iterator<string>;
}

export function stronglyConnected(
  nodes: Iterable<string>,
  successors: (node: string) => Iterable<string>,
): string[][] {
  const index = new Map<string, number>();
  const lowlink = new Map<string, number>();
  const onStack = new Set<string>();
  const stack: string[] = [];
  const components: string[][] = [];
  let counter = 0;
  const visit = (node: string): TarjanFrame => {
    index.set(node, counter);
    lowlink.set(node, counter);
    counter += 1;
    stack.push(node);
    onStack.add(node);
    return { node, successors: successors(node)[Symbol.iterator]() };
  };
  const low = (node: string): number => {
    const value = lowlink.get(node);
    if (value === undefined) {
      throw new Error(`Tarjan visited ${node} without a lowlink`);
    }
    return value;
  };
  for (const root of nodes) {
    if (index.has(root)) {
      continue;
    }
    const frames: TarjanFrame[] = [visit(root)];
    for (let frame = frames.at(-1); frame !== undefined; frame = frames.at(-1)) {
      const step = frame.successors.next();
      if (step.done !== true) {
        const next = step.value;
        const nextIndex = index.get(next);
        if (nextIndex === undefined) {
          frames.push(visit(next));
        } else if (onStack.has(next)) {
          lowlink.set(frame.node, Math.min(low(frame.node), nextIndex));
        }
        continue;
      }
      frames.pop();
      const parent = frames.at(-1);
      if (parent !== undefined) {
        lowlink.set(parent.node, Math.min(low(parent.node), low(frame.node)));
      }
      if (low(frame.node) === index.get(frame.node)) {
        const component: string[] = [];
        for (let member = stack.pop(); member !== undefined; member = stack.pop()) {
          onStack.delete(member);
          component.push(member);
          if (member === frame.node) {
            break;
          }
        }
        if (component.length > 1) {
          components.push(component.toSorted());
        }
      }
    }
  }
  return components.toSorted((a, b) => (a[0] ?? "").localeCompare(b[0] ?? ""));
}

export function compare(
  candidate: string,
  oracle: Set<string>,
  found: Set<string>,
): OracleComparison {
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

export function pooled(comparisons: OracleComparison[]): OraclePooled {
  const truePositives = comparisons.reduce((sum, item) => sum + item.true_positives, 0);
  const falsePositives = comparisons.reduce((sum, item) => sum + item.false_positives, 0);
  const falseNegatives = comparisons.reduce((sum, item) => sum + item.false_negatives, 0);
  const found = truePositives + falsePositives;
  const expected = truePositives + falseNegatives;
  return {
    true_positives: truePositives,
    false_positives: falsePositives,
    false_negatives: falseNegatives,
    precision: found === 0 ? null : truePositives / found,
    recall: expected === 0 ? null : truePositives / expected,
  };
}

export async function mapPooled<T, R>(
  items: T[],
  limit: number,
  run: (item: T) => Promise<R>,
): Promise<R[]> {
  const results: R[] = [];
  let next = 0;
  const worker = async (): Promise<void> => {
    const position = next;
    next += 1;
    const item = items[position];
    if (position >= items.length || item === undefined) {
      return;
    }
    results[position] = await run(item);
    return worker();
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
  return results;
}

export function sampleBySha256(items: Iterable<string>, count: number): string[] {
  return [...items]
    .map((item): [string, string] => [createHash("sha256").update(item).digest("hex"), item])
    .toSorted(([a], [b]) => a.localeCompare(b))
    .slice(0, count)
    .map(([, item]) => item)
    .toSorted();
}

export function scoreMetrics(
  prefix: string,
  scores: { precision: number | null; recall: number | null },
): [string, number][] {
  return [
    [`${prefix}.precision`, scores.precision ?? 1],
    [`${prefix}.recall`, scores.recall ?? 1],
  ];
}

export function gateMetrics(floors: OracleFloor[], measured: Map<string, number>): OracleGate[] {
  const stale = floors.filter((floor) => !measured.has(floor.metric));
  if (stale.length > 0) {
    throw new Error(
      `oracle floors name metrics the oracle no longer measures: ${stale.map((floor) => floor.metric).join(", ")}`,
    );
  }
  return [...measured]
    .toSorted(([a], [b]) => a.localeCompare(b))
    .map(([metric, value]) => {
      const floor = floors.find((entry) => entry.metric === metric)?.floor ?? null;
      return { metric, measured: value, floor, passed: floor !== null && value >= floor };
    });
}
