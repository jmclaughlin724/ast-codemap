export type DiagnosticSeverity = "error" | "warning" | "advice";

export interface OxcgenInspectionResponse {
  backend: string;
  coverage: TypedCoverageEntry[];
  diagnostics: Diagnostic[];
  documents: InspectionDocumentResult[];
  epoch: string;
  facts: NativeFact[];
  modules: ModuleEdge[];
  policyHash: string;
  programs: ProgramDetail[];
  reused: boolean;
  runtimeModules: ModuleEdge[];
  schemaVersion: number;
}
export interface TypedCoverageEntry {
  checked: boolean;
  config?: string | null;
  path: string;
  reason: string;
}
export interface Diagnostic {
  byteColumn?: number | null;
  column?: number | null;
  end?: number | null;
  help?: string | null;
  label?: string | null;
  line?: number | null;
  message: string;
  note?: string | null;
  path?: string | null;
  rule?: string | null;
  severity: DiagnosticSeverity;
  start?: number | null;
}
export interface InspectionDocumentResult {
  astNodes: InspectionAstNode[];
  comments?: EstreeComment[] | null;
  estree?: unknown;
  module?: EstreeModule | null;
  nextCursor: number;
  path: string;
  sourceHash?: string | null;
  truncated: boolean;
}
export interface InspectionAstNode {
  children: string[];
  end: number;
  id: string;
  oxcType: string;
  parent?: string | null;
  start: number;
}
export interface EstreeComment {
  end: number;
  start: number;
  type: string;
  value: string;
}
export interface EstreeModule {
  dynamicImports: EstreeDynamicImport[];
  hasModuleSyntax: boolean;
  importMetas: EstreeSpan[];
  staticExports: EstreeStaticExport[];
  staticImports: EstreeStaticImport[];
}
export interface EstreeDynamicImport {
  end: number;
  moduleRequest: EstreeSpan;
  start: number;
}
export interface EstreeSpan {
  end: number;
  start: number;
}
export interface EstreeStaticExport {
  end: number;
  entries: EstreeExportEntry[];
  start: number;
}
export interface EstreeExportEntry {
  end: number;
  exportName: EstreeNameKind;
  importName: EstreeNameKind;
  isType: boolean;
  localName: EstreeNameKind;
  moduleRequest?: EstreeValueSpan | null;
  start: number;
}
export interface EstreeNameKind {
  end?: number | null;
  kind: string;
  name?: string | null;
  start?: number | null;
}
export interface EstreeValueSpan {
  end: number;
  start: number;
  value: string;
}
export interface EstreeStaticImport {
  end: number;
  entries: EstreeImportEntry[];
  moduleRequest: EstreeValueSpan;
  start: number;
}
export interface EstreeImportEntry {
  importName: EstreeNameKind;
  isType: boolean;
  localName: EstreeValueSpan;
}
export interface NativeFact {
  any: boolean;
  end: number;
  kind: string;
  path: string;
  program: string;
  promise: boolean;
  queryId: string;
  runtimeUses: number;
  scope: string;
  sourceHash: string;
  start: number;
  status: string;
  type: string;
  typeUses: number;
  unknown: boolean;
}
export interface ModuleEdge {
  end: number;
  importer: string;
  kind: string;
  mode: string;
  packageName?: string;
  program: string;
  resolution: string;
  semantics: string;
  specifier?: string | null;
  start: number;
  target?: string | null;
}
export interface ProgramDetail {
  config: string;
  configHash: string;
  files: ProgramFile[];
  references: string[];
  roots: string[];
}
export interface ProgramFile {
  checked: boolean;
  class: string;
  path: string;
  reason: string;
}
