#!/usr/bin/env oxnode

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { format } from "oxfmt";
import { REPO_ROOT, asRecord, readDocVariables } from "./generated-inputs.mts";
import { HERMES_REVISION } from "./hermes-source.mts";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(
    `Upstream schema generator must execute from a .mts module, got ${import.meta.filename}`,
  );
}

const DRAFT_07 = "http://json-schema.org/draft-07/schema#";
const SCHEMAS_DIR = join(REPO_ROOT, "schemas");
const MANIFESTS_DIR = join(SCHEMAS_DIR, "manifests");
const AST_GREP_BIN = join(REPO_ROOT, "node_modules", ".bin", "ast-grep");
const DEFAULT_HYPERFINE_TAG = "v2.0.0";

function requireRecord(value: unknown, where: string): Map<string, unknown> {
  const rec = asRecord(value);
  if (rec === undefined) {
    throw new Error(`${where}: expected JSON object`);
  }
  return rec;
}

function requireString(value: unknown, where: string): string {
  if (typeof value !== "string") {
    throw new Error(`${where}: expected string`);
  }
  return value;
}

function requireStringArray(value: unknown, where: string): string[] {
  if (!Array.isArray(value)) {
    throw new Error(`${where}: expected array`);
  }
  const out: string[] = [];
  for (const item of value) {
    if (typeof item !== "string") {
      throw new Error(`${where}: expected string array element`);
    }
    out.push(item);
  }
  return out;
}

function fetchText(url: string): string {
  return execFileSync("curl", ["-fsSL", url], {
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
}

async function writeSchemaAt(dir: string, fileName: string, schema: unknown): Promise<void> {
  mkdirSync(dir, { recursive: true });
  const target = join(dir, fileName);
  const formatted = await format(target, JSON.stringify(schema, null, 2));
  if (formatted.errors.length > 0) {
    throw new Error(`oxfmt failed on ${target}: ${JSON.stringify(formatted.errors)}`);
  }
  writeFileSync(target, formatted.code, "utf8");
}

async function writeSchema(fileName: string, schema: unknown): Promise<void> {
  await writeSchemaAt(MANIFESTS_DIR, fileName, schema);
}

function stripUintFormats(node: unknown): unknown {
  if (Array.isArray(node)) {
    return node.map((item) => stripUintFormats(item));
  }
  const rec = asRecord(node);
  if (rec === undefined) {
    return node;
  }
  const hasMinimum = rec.has("minimum");
  const out: { [key: string]: unknown } = {};
  for (const [key, val] of rec) {
    if (key === "format" && hasMinimum && typeof val === "string" && val.startsWith("uint")) {
      continue;
    }
    out[key] = stripUintFormats(val);
  }
  return out;
}

async function generateOxcgenInspectSchema(): Promise<void> {
  const brokerPath = resolve(REPO_ROOT, "node_modules", "oxcgen", "schemas", "broker.schema.json");
  const broker = requireRecord(JSON.parse(readFileSync(brokerPath, "utf8")), brokerPath);
  const schemaUri = requireString(broker.get("$schema"), `${brokerPath}.$schema`);
  const defs = requireRecord(broker.get("definitions"), `${brokerPath}.definitions`);
  const rootName = "InspectionResponse";
  if (!defs.has(rootName)) {
    throw new Error(`${brokerPath} does not define #/definitions/${rootName}`);
  }
  const needed = new Set<string>([rootName]);
  const queue: string[] = [rootName];
  const visit = (node: unknown): void => {
    if (Array.isArray(node)) {
      for (const item of node) {
        visit(item);
      }
      return;
    }
    const rec = asRecord(node);
    if (rec === undefined) {
      return;
    }
    const ref = rec.get("$ref");
    if (typeof ref === "string" && ref.startsWith("#/definitions/")) {
      const target = ref.slice("#/definitions/".length);
      if (!defs.has(target)) {
        throw new Error(`${brokerPath} references missing definition ${target}`);
      }
      if (!needed.has(target)) {
        needed.add(target);
        queue.push(target);
      }
    }
    for (const val of rec.values()) {
      visit(val);
    }
  };
  while (queue.length > 0) {
    const current = queue.pop();
    if (current !== undefined) {
      visit(defs.get(current));
    }
  }
  const subDefs: { [name: string]: unknown } = {};
  for (const name of [...needed].toSorted()) {
    subDefs[name] = stripUintFormats(defs.get(name));
  }
  await writeSchema("oxcgen-inspect.schema.json", {
    $schema: schemaUri,
    title: "OxcgenInspectionResponse",
    $ref: `#/definitions/${rootName}`,
    definitions: subDefs,
  });
}

interface HermesOneshotAst {
  usageKeys: string[];
  auxCounters: string[];
  writeUsageReportKeys: string[];
  auxReportKeys: string[];
  auxTotalKeys: string[];
}

function parseHermesOneshot(source: string): HermesOneshotAst {
  const py = [
    "import ast, json, sys",
    "tree = ast.parse(sys.stdin.read())",
    "usage_keys = None",
    "aux_counters = None",
    "write_keys = set()",
    "aux_keys = set()",
    "aux_total_keys = set()",
    "def str_tuple(node):",
    "    if not isinstance(node, (ast.Tuple, ast.List)):",
    "        raise SystemExit('expected tuple/list')",
    "    out = []",
    "    for elt in node.elts:",
    "        if not isinstance(elt, ast.Constant) or not isinstance(elt.value, str):",
    "            raise SystemExit('expected string literal element')",
    "        out.append(elt.value)",
    "    return out",
    "for node in tree.body:",
    "    if isinstance(node, ast.Assign):",
    "        for target in node.targets:",
    "            if isinstance(target, ast.Name) and target.id == '_USAGE_KEYS':",
    "                usage_keys = str_tuple(node.value)",
    "            elif isinstance(target, ast.Name) and target.id == '_AUX_COUNTERS':",
    "                aux_counters = str_tuple(node.value)",
    "    elif isinstance(node, ast.FunctionDef) and node.name == '_write_usage_file':",
    "        for sub in ast.walk(node):",
    "            if isinstance(sub, ast.Assign):",
    "                for t in sub.targets:",
    "                    if isinstance(t, ast.Subscript) and isinstance(t.value, ast.Name) and t.value.id == 'report':",
    "                        if isinstance(t.slice, ast.Constant) and isinstance(t.slice.value, str):",
    "                            write_keys.add(t.slice.value)",
    "    elif isinstance(node, ast.FunctionDef) and node.name == '_auxiliary_report':",
    "        for sub in ast.walk(node):",
    "            if isinstance(sub, ast.Assign):",
    "                for t in sub.targets:",
    "                    if isinstance(t, ast.Subscript) and isinstance(t.value, ast.Name) and t.value.id == 'totals':",
    "                        if isinstance(t.slice, ast.Constant) and isinstance(t.slice.value, str):",
    "                            aux_keys.add(t.slice.value)",
    "                    elif isinstance(t, ast.Subscript) and isinstance(t.value, ast.Name) and t.value.id == 'report':",
    "                        if isinstance(t.slice, ast.Constant) and t.slice.value == 'auxiliary' and isinstance(sub.value, ast.Dict):",
    "                            for k in sub.value.keys:",
    "                                if isinstance(k, ast.Constant) and isinstance(k.value, str):",
    "                                    aux_keys.add(k.value)",
    "                        elif isinstance(t.slice, ast.Constant) and t.slice.value == 'total_including_auxiliary' and isinstance(sub.value, ast.Dict):",
    "                            for k in sub.value.keys:",
    "                                if isinstance(k, ast.Constant) and isinstance(k.value, str):",
    "                                    aux_total_keys.add(k.value)",
    "if usage_keys is None or aux_counters is None:",
    "    raise SystemExit('missing _USAGE_KEYS or _AUX_COUNTERS')",
    "print(json.dumps({'usageKeys': usage_keys, 'auxCounters': aux_counters, 'writeUsageReportKeys': sorted(write_keys), 'auxReportKeys': sorted(aux_keys), 'auxTotalKeys': sorted(aux_total_keys)}))",
  ].join("\n");
  const raw = execFileSync("python3", ["-c", py], {
    input: source,
    encoding: "utf8",
  });
  const rec = requireRecord(JSON.parse(raw), "hermes oneshot AST");
  return {
    usageKeys: requireStringArray(rec.get("usageKeys"), "usageKeys"),
    auxCounters: requireStringArray(rec.get("auxCounters"), "auxCounters"),
    writeUsageReportKeys: requireStringArray(
      rec.get("writeUsageReportKeys"),
      "writeUsageReportKeys",
    ),
    auxReportKeys: requireStringArray(rec.get("auxReportKeys"), "auxReportKeys"),
    auxTotalKeys: requireStringArray(rec.get("auxTotalKeys"), "auxTotalKeys"),
  };
}

function assertExactKeys(
  actual: readonly string[],
  expected: readonly string[],
  label: string,
): void {
  const actualSorted = [...actual].toSorted();
  const expectedSorted = [...expected].toSorted();
  if (JSON.stringify(actualSorted) !== JSON.stringify(expectedSorted)) {
    throw new Error(
      `${label} drifted upstream: expected [${expectedSorted.join(", ")}], got [${actualSorted.join(", ")}]`,
    );
  }
}

async function generateHermesUsageSchema(): Promise<void> {
  const tag = process.env["HERMES_TAG"] ?? HERMES_REVISION;
  const url = `https://raw.githubusercontent.com/NousResearch/hermes-agent/${tag}/hermes_cli/oneshot.py`;
  const extracted = parseHermesOneshot(fetchText(url));

  const usageFieldTypes = new Map<string, unknown>([
    ["estimated_cost_usd", { type: ["number", "null"] }],
    ["cost_status", { type: "string" }],
    ["cost_source", { type: "string" }],
    ["input_tokens", { type: "number" }],
    ["output_tokens", { type: "number" }],
    ["cache_read_tokens", { type: "number" }],
    ["cache_write_tokens", { type: "number" }],
    ["reasoning_tokens", { type: "number" }],
    ["total_tokens", { type: "number" }],
    ["api_calls", { type: "number" }],
    ["model", { type: "string" }],
    ["provider", { type: "string" }],
    ["session_id", { type: "string" }],
    ["completed", { type: "boolean" }],
    ["partial", { type: "boolean" }],
    ["interrupted", { type: "boolean" }],
    ["turn_exit_reason", { type: "string" }],
  ]);
  assertExactKeys(extracted.usageKeys, [...usageFieldTypes.keys()], "hermes _USAGE_KEYS");

  const auxCounterTypes = new Map<string, unknown>([
    ["api_calls", { type: "number" }],
    ["input_tokens", { type: "number" }],
    ["output_tokens", { type: "number" }],
    ["cache_read_tokens", { type: "number" }],
    ["cache_write_tokens", { type: "number" }],
    ["reasoning_tokens", { type: "number" }],
    ["estimated_cost_usd", { type: "number" }],
  ]);
  assertExactKeys(extracted.auxCounters, [...auxCounterTypes.keys()], "hermes _AUX_COUNTERS");
  assertExactKeys(
    extracted.writeUsageReportKeys,
    ["failed", "failure", "service_tier"],
    "hermes _write_usage_file keys",
  );
  assertExactKeys(
    extracted.auxReportKeys,
    ["by_task", "total_tokens"],
    "hermes _auxiliary_report keys",
  );
  assertExactKeys(
    extracted.auxTotalKeys,
    ["api_calls", "estimated_cost_usd", "total_tokens"],
    "hermes total_including_auxiliary keys",
  );

  const taskCounterProps: { [key: string]: unknown } = {};
  for (const key of extracted.auxCounters) {
    taskCounterProps[key] = auxCounterTypes.get(key);
  }
  const auxProps: { [key: string]: unknown } = {
    ...taskCounterProps,
    total_tokens: { type: "number" },
    by_task: {
      type: "object",
      additionalProperties: { $ref: "#/definitions/HermesAuxiliaryTaskCounters" },
    },
  };
  const rootProps: { [key: string]: unknown } = {};
  for (const key of extracted.usageKeys) {
    rootProps[key] = usageFieldTypes.get(key);
  }
  rootProps["failed"] = { type: "boolean" };
  rootProps["service_tier"] = { type: ["string", "null"] };
  rootProps["failure"] = { type: "string" };
  rootProps["auxiliary"] = { $ref: "#/definitions/HermesAuxiliaryUsage" };
  rootProps["total_including_auxiliary"] = { $ref: "#/definitions/HermesUsageTotal" };

  await writeSchema("hermes-usage.schema.json", {
    $schema: DRAFT_07,
    title: "HermesUsage",
    type: "object",
    additionalProperties: false,
    required: [...extracted.usageKeys, "failed", "service_tier"],
    properties: rootProps,
    definitions: {
      HermesAuxiliaryTaskCounters: {
        type: "object",
        additionalProperties: false,
        required: [...extracted.auxCounters],
        properties: taskCounterProps,
      },
      HermesAuxiliaryUsage: {
        type: "object",
        additionalProperties: false,
        required: [...extracted.auxCounters, "total_tokens", "by_task"],
        properties: auxProps,
      },
      HermesUsageTotal: {
        type: "object",
        additionalProperties: false,
        required: ["estimated_cost_usd", "total_tokens", "api_calls"],
        properties: {
          estimated_cost_usd: { type: ["number", "null"] },
          total_tokens: { type: "number" },
          api_calls: { type: "number" },
        },
      },
    },
  });
}

interface HermesToolsAndHooksAst {
  callIds: string[];
  writeFileProps: string[];
  patchProps: string[];
  hasPatchV4aParam: boolean;
  readFileProps: string[];
  searchFilesProps: string[];
  terminalProps: string[];
  executeCodeProps: string[];
  failClosedHooks: string[];
  boundedHooks: string[];
}

function parseHermesToolsAndHooks(
  filesToolSrc: string,
  terminalToolSrc: string,
  codeExecSrc: string,
  dispatchSrc: string,
  contextSrc: string,
): HermesToolsAndHooksAst {
  const py = [
    "import ast, json, sys",
    "payload = json.loads(sys.stdin.read())",
    "def dict_get(node, key):",
    "    if not isinstance(node, ast.Dict):",
    "        return None",
    "    for k, v in zip(node.keys, node.values):",
    "        if isinstance(k, ast.Constant) and k.value == key:",
    "            return v",
    "    return None",
    "def prop_keys(schema_dict):",
    "    params = dict_get(schema_dict, 'parameters')",
    "    props = dict_get(params, 'properties') if params is not None else None",
    "    if not isinstance(props, ast.Dict):",
    "        return []",
    "    out = []",
    "    for k in props.keys:",
    "        if isinstance(k, ast.Constant) and isinstance(k.value, str):",
    "            out.append(k.value)",
    "    return sorted(out)",
    "def find_assign_value(tree, name):",
    "    for node in tree.body:",
    "        if isinstance(node, ast.Assign):",
    "            for t in node.targets:",
    "                if isinstance(t, ast.Name) and t.id == name:",
    "                    return node.value",
    "        elif isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name) and node.target.id == name:",
    "            return node.value",
    "    return None",
    "def str_set(node):",
    "    if not isinstance(node, (ast.Set, ast.List, ast.Tuple)):",
    "        return []",
    "    return sorted(e.value for e in node.elts if isinstance(e, ast.Constant) and isinstance(e.value, str))",
    "files_tree = ast.parse(payload['files'])",
    "term_tree = ast.parse(payload['terminal'])",
    "code_tree = ast.parse(payload['code_exec'])",
    "disp_tree = ast.parse(payload['dispatch'])",
    "identity = next(n for n in ast.parse(payload['context']).body if isinstance(n, ast.ClassDef) and n.name == 'CallHookKwargs')",
    "call_ids = [n.target.id for n in identity.body if isinstance(n, ast.AnnAssign) and isinstance(n.target, ast.Name) and isinstance(n.annotation, ast.Name) and n.annotation.id == 'str']",
    "exec_props = []",
    "for node in code_tree.body:",
    "    if isinstance(node, ast.FunctionDef) and node.name == 'build_execute_code_schema':",
    "        for sub in ast.walk(node):",
    "            if isinstance(sub, ast.Return) and isinstance(sub.value, ast.Dict):",
    "                exec_props = prop_keys(sub.value)",
    "print(json.dumps({",
    "    'callIds': call_ids,",
    "    'writeFileProps': prop_keys(find_assign_value(files_tree, 'WRITE_FILE_SCHEMA')),",
    "    'patchProps': prop_keys(find_assign_value(files_tree, 'PATCH_SCHEMA')),",
    "    'hasPatchV4aParam': find_assign_value(files_tree, '_PATCH_V4A_PARAM') is not None,",
    "    'readFileProps': prop_keys(find_assign_value(files_tree, 'READ_FILE_SCHEMA')),",
    "    'searchFilesProps': prop_keys(find_assign_value(files_tree, 'SEARCH_FILES_SCHEMA')),",
    "    'terminalProps': prop_keys(find_assign_value(term_tree, 'TERMINAL_SCHEMA')),",
    "    'executeCodeProps': exec_props,",
    "    'failClosedHooks': str_set(find_assign_value(disp_tree, '_HOOK_TIMEOUT_FAIL_CLOSED_HOOKS')),",
    "    'boundedHooks': str_set(find_assign_value(disp_tree, '_HOOK_TIMEOUT_BOUNDED_HOOKS')),",
    "}))",
  ].join("\n");
  const raw = execFileSync("python3", ["-c", py], {
    input: JSON.stringify({
      files: filesToolSrc,
      terminal: terminalToolSrc,
      code_exec: codeExecSrc,
      dispatch: dispatchSrc,
      context: contextSrc,
    }),
    encoding: "utf8",
  });
  const rec = requireRecord(JSON.parse(raw), "hermes tools/hooks AST");
  const hasPatchV4aParam = rec.get("hasPatchV4aParam");
  if (typeof hasPatchV4aParam !== "boolean") {
    throw new Error("hermes AST: expected boolean hasPatchV4aParam");
  }
  return {
    callIds: requireStringArray(rec.get("callIds"), "callIds"),
    writeFileProps: requireStringArray(rec.get("writeFileProps"), "writeFileProps"),
    patchProps: requireStringArray(rec.get("patchProps"), "patchProps"),
    hasPatchV4aParam,
    readFileProps: requireStringArray(rec.get("readFileProps"), "readFileProps"),
    searchFilesProps: requireStringArray(rec.get("searchFilesProps"), "searchFilesProps"),
    terminalProps: requireStringArray(rec.get("terminalProps"), "terminalProps"),
    executeCodeProps: requireStringArray(rec.get("executeCodeProps"), "executeCodeProps"),
    failClosedHooks: requireStringArray(rec.get("failClosedHooks"), "failClosedHooks"),
    boundedHooks: requireStringArray(rec.get("boundedHooks"), "boundedHooks"),
  };
}

function assertContainsAll(
  actual: readonly string[],
  required: readonly string[],
  label: string,
): void {
  const actualSet = new Set(actual);
  const missing = required.filter((item) => !actualSet.has(item));
  if (missing.length > 0) {
    throw new Error(
      `${label} drifted upstream: missing [${missing.join(", ")}] from [${actual.join(", ")}]`,
    );
  }
}

async function generateHermesHooksSchema(): Promise<void> {
  const tag = process.env["HERMES_TAG"] ?? HERMES_REVISION;
  const base = `https://raw.githubusercontent.com/NousResearch/hermes-agent/${tag}`;
  const ast = parseHermesToolsAndHooks(
    fetchText(`${base}/tools/builtin/files/tool.py`),
    fetchText(`${base}/tools/terminal_tool.py`),
    fetchText(`${base}/tools/code_execution_tool.py`),
    fetchText(`${base}/hermes_cli/plugins_dispatch.py`),
    fetchText(`${base}/tools/context.py`),
  );

  assertContainsAll(
    ast.callIds,
    ["session_id", "task_id", "tool_call_id"],
    "hermes CallHookKwargs",
  );
  assertContainsAll(ast.writeFileProps, ["path", "content"], "hermes WRITE_FILE_SCHEMA");
  assertContainsAll(
    ast.patchProps,
    ["path", "old_string", "new_string", "replace_all"],
    "hermes PATCH_SCHEMA",
  );
  if (!ast.hasPatchV4aParam) {
    throw new Error("hermes tools/builtin/files/tool.py missing _PATCH_V4A_PARAM");
  }
  assertContainsAll(ast.readFileProps, ["path", "offset", "limit"], "hermes READ_FILE_SCHEMA");
  assertContainsAll(
    ast.searchFilesProps,
    ["pattern", "target", "path", "file_glob"],
    "hermes SEARCH_FILES_SCHEMA",
  );
  assertContainsAll(ast.terminalProps, ["command", "workdir"], "hermes TERMINAL_SCHEMA");
  assertContainsAll(ast.executeCodeProps, ["code", "reset"], "hermes EXECUTE_CODE_SCHEMA");
  assertContainsAll(ast.failClosedHooks, ["pre_tool_call"], "hermes fail-closed hooks");
  assertContainsAll(
    ast.boundedHooks,
    [
      "transform_tool_result",
      "pre_llm_call",
      "post_compaction",
      "on_session_start",
      "on_session_end",
    ],
    "hermes bounded hooks",
  );

  await writeSchemaAt(SCHEMAS_DIR, "hermes-hooks.schema.json", {
    $schema: DRAFT_07,
    definitions: {
      HermesWriteFileArgs: {
        type: "object",
        additionalProperties: true,
        required: ["path", "content"],
        properties: {
          path: { type: "string" },
          content: { type: "string" },
        },
      },
      HermesPatchArgs: {
        type: "object",
        additionalProperties: true,
        properties: {
          path: { type: "string" },
          old_string: { type: "string" },
          new_string: { type: "string" },
          replace_all: { type: "boolean" },
          patch: { type: "string" },
          mode: { type: "string" },
        },
      },
      HermesTerminalArgs: {
        type: "object",
        additionalProperties: true,
        required: ["command"],
        properties: {
          command: { type: "string" },
          workdir: { type: "string" },
        },
      },
      HermesExecuteCodeArgs: {
        type: "object",
        additionalProperties: true,
        required: ["code"],
        properties: {
          code: { type: "string" },
          reset: { type: "boolean" },
        },
      },
      HermesSearchFilesArgs: {
        type: "object",
        additionalProperties: true,
        properties: {
          pattern: { type: "string" },
          target: { type: "string" },
          path: { type: "string" },
          file_glob: { type: "string" },
        },
      },
      HermesDelegateTaskArgs: {
        type: "object",
        additionalProperties: true,
        properties: {
          goal: { type: "string" },
          context: { type: "string" },
          tasks: {
            type: "array",
            items: {
              type: "object",
              additionalProperties: true,
              properties: {
                goal: { type: "string" },
                context: { type: "string" },
              },
            },
          },
        },
      },
      HermesPreToolCallInput: {
        type: "object",
        additionalProperties: true,
        required: ["cwd", "tool_name", "args"],
        properties: {
          cwd: { type: "string" },
          ...Object.fromEntries(
            ast.callIds.map((key) => [key, Object.fromEntries([["type", "string"]])]),
          ),
          tool_name: { type: "string" },
          args: { type: "object", additionalProperties: true },
        },
      },
      HermesPreToolCallAction: {
        type: "string",
        enum: ["block"],
      },
      HermesPreToolCallOutput: {
        type: "object",
        additionalProperties: false,
        properties: {
          action: { $ref: "#/definitions/HermesPreToolCallAction" },
          message: { type: "string" },
          additional_context: { type: "string" },
        },
      },
      HermesPostToolCallInput: {
        type: "object",
        additionalProperties: true,
        required: ["cwd", "tool_name", "args"],
        properties: {
          cwd: { type: "string" },
          ...Object.fromEntries(
            ast.callIds.map((key) => [key, Object.fromEntries([["type", "string"]])]),
          ),
          tool_name: { type: "string" },
          args: { type: "object", additionalProperties: true },
          result: { type: "string" },
        },
      },
      HermesPostToolCallOutput: {
        type: "object",
        additionalProperties: false,
        properties: {
          additional_context: { type: "string" },
          block_reason: { type: "string" },
        },
      },
      HermesPreLlmCallInput: {
        type: "object",
        additionalProperties: true,
        required: ["cwd"],
        properties: {
          cwd: { type: "string" },
          session_id: { type: "string" },
          user_message: { type: "string" },
          is_first_turn: { type: "boolean" },
          in_delegated_child: { type: "boolean" },
        },
      },
      HermesPreLlmCallOutput: {
        type: "object",
        additionalProperties: false,
        properties: {
          context: { type: "string" },
        },
      },
      HermesSessionEventInput: {
        type: "object",
        additionalProperties: true,
        required: ["cwd"],
        properties: {
          cwd: { type: "string" },
          session_id: { type: "string" },
          event: { type: "string" },
        },
      },
      HermesSessionStartOutput: {
        type: "object",
        additionalProperties: false,
        properties: {
          content: { type: "string" },
        },
      },
    },
  });
}

interface RustField {
  name: string;
  type: string;
  attrs: string[];
}

interface RustStruct {
  name: string;
  attrs: string[];
  fields: RustField[];
}

function scanRustStructs(sources: readonly string[]): Map<string, RustStruct> {
  const inlineRules = [
    "id: field",
    "language: rust",
    "rule:",
    "  kind: field_declaration",
    "  inside:",
    "    kind: struct_item",
    "    stopBy: end",
    "    has:",
    "      field: name",
    "      pattern: $STRUCT",
    "  all:",
    "    - has:",
    "        field: name",
    "        pattern: $FIELD",
    "    - has:",
    "        field: type",
    "        pattern: $TYPE",
    "---",
    "id: struct_attr",
    "language: rust",
    "rule:",
    "  kind: attribute_item",
    "  precedes:",
    "    kind: struct_item",
    "    stopBy:",
    "      not:",
    "        any:",
    "          - kind: attribute_item",
    "          - kind: line_comment",
    "    has:",
    "      field: name",
    "      pattern: $STRUCT",
    "---",
    "id: field_attr",
    "language: rust",
    "rule:",
    "  kind: attribute_item",
    "  precedes:",
    "    kind: field_declaration",
    "    stopBy:",
    "      not:",
    "        any:",
    "          - kind: attribute_item",
    "          - kind: line_comment",
    "    has:",
    "      field: name",
    "      pattern: $FIELD",
    "  inside:",
    "    kind: struct_item",
    "    stopBy: end",
    "    has:",
    "      field: name",
    "      pattern: $STRUCT",
  ].join("\n");

  const structs = new Map<string, RustStruct>();
  const ensureStruct = (name: string): RustStruct => {
    let entry = structs.get(name);
    if (entry === undefined) {
      entry = { name, attrs: [], fields: [] };
      structs.set(name, entry);
    }
    return entry;
  };
  const fieldAttrs = new Map<string, string[]>();

  for (const source of sources) {
    const raw = execFileSync(
      AST_GREP_BIN,
      ["scan", "--inline-rules", inlineRules, "--stdin", "--json"],
      {
        input: source,
        encoding: "utf8",
        maxBuffer: 16 * 1024 * 1024,
      },
    );
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) {
      throw new Error("ast-grep scan --json did not return an array");
    }
    for (const item of parsed) {
      const rec = requireRecord(item, "ast-grep match");
      const ruleId = requireString(rec.get("ruleId"), "ast-grep ruleId");
      const text = requireString(rec.get("text"), "ast-grep text");
      const meta = requireRecord(rec.get("metaVariables"), "ast-grep metaVariables");
      const single = requireRecord(meta.get("single"), "ast-grep metaVariables.single");
      const structVar = requireRecord(single.get("STRUCT"), "ast-grep STRUCT");
      const structName = requireString(structVar.get("text"), "ast-grep STRUCT.text");
      if (ruleId === "struct_attr") {
        ensureStruct(structName).attrs.push(text);
      } else if (ruleId === "field_attr") {
        const fieldVar = requireRecord(single.get("FIELD"), "ast-grep FIELD");
        const fieldName = requireString(fieldVar.get("text"), "ast-grep FIELD.text");
        const key = `${structName}.${fieldName}`;
        const existing = fieldAttrs.get(key) ?? [];
        existing.push(text);
        fieldAttrs.set(key, existing);
      } else if (ruleId === "field") {
        const fieldVar = requireRecord(single.get("FIELD"), "ast-grep FIELD");
        const typeVar = requireRecord(single.get("TYPE"), "ast-grep TYPE");
        const fieldName = requireString(fieldVar.get("text"), "ast-grep FIELD.text");
        const fieldType = requireString(typeVar.get("text"), "ast-grep TYPE.text");
        ensureStruct(structName).fields.push({ name: fieldName, type: fieldType, attrs: [] });
      }
    }
  }
  for (const [structName, entry] of structs) {
    for (const field of entry.fields) {
      field.attrs = fieldAttrs.get(`${structName}.${field.name}`) ?? [];
    }
  }
  return structs;
}

function toCamelCase(snake: string): string {
  const parts = snake.split("_");
  const [first, ...rest] = parts;
  if (first === undefined) {
    return snake;
  }
  return (
    first +
    rest
      .map((part) => (part.length > 0 ? `${part[0]?.toUpperCase() ?? ""}${part.slice(1)}` : ""))
      .join("")
  );
}

function unwrapGeneric(rustType: string, wrapper: string): string | undefined {
  const prefix = `${wrapper}<`;
  if (rustType.startsWith(prefix) && rustType.endsWith(">")) {
    return rustType.slice(prefix.length, -1).trim();
  }
  return undefined;
}

function stripRustRef(rustType: string): string {
  if (rustType.startsWith("&'static ")) {
    return rustType.slice("&'static ".length).trim();
  }
  if (rustType.startsWith("&'a ")) {
    return rustType.slice("&'a ".length).trim();
  }
  if (rustType.startsWith("&")) {
    return rustType.slice(1).trim();
  }
  return rustType;
}

function stripRustLifetime(rustType: string): string {
  const lt = rustType.indexOf("<'");
  if (lt > 0 && rustType.endsWith(">")) {
    return rustType.slice(0, lt);
  }
  return rustType;
}

function rustTypeToSchema(
  rawType: string,
  knownDefs: ReadonlySet<string>,
  nullable: boolean,
): { [key: string]: unknown } {
  const unwrapped = stripRustRef(rawType.trim());
  const optionInner = unwrapGeneric(unwrapped, "Option");
  if (optionInner !== undefined) {
    return rustTypeToSchema(optionInner, knownDefs, nullable);
  }
  const vecInner = unwrapGeneric(unwrapped, "Vec");
  if (vecInner !== undefined) {
    const items = rustTypeToSchema(vecInner, knownDefs, false);
    return nullable
      ? { anyOf: [{ type: "array", items }, { type: "null" }] }
      : { type: "array", items };
  }
  const mapInner = unwrapGeneric(unwrapped, "BTreeMap");
  if (mapInner !== undefined) {
    const comma = mapInner.indexOf(",");
    if (comma < 0) {
      throw new Error(`Unexpected BTreeMap generic arguments: ${rawType}`);
    }
    const valType = mapInner.slice(comma + 1).trim();
    const additionalProperties = rustTypeToSchema(valType, knownDefs, false);
    return { type: "object", additionalProperties };
  }
  const base = stripRustLifetime(unwrapped);
  if (base === "String" || base === "str") {
    return { type: nullable ? ["string", "null"] : "string" };
  }
  if (base === "u32" || base === "usize" || base === "u64" || base === "i32") {
    return { type: nullable ? ["integer", "null"] : "integer" };
  }
  if (base === "f64" || base === "f32") {
    return { type: nullable ? ["number", "null"] : "number" };
  }
  if (base === "bool") {
    return { type: nullable ? ["boolean", "null"] : "boolean" };
  }
  if (knownDefs.has(base)) {
    const ref = { $ref: `#/definitions/${base}` };
    return nullable ? { anyOf: [ref, { type: "null" }] } : ref;
  }
  throw new Error(`Unsupported upstream Rust type "${rawType}"`);
}

function rustStructToSchema(
  struct: RustStruct,
  knownDefs: ReadonlySet<string>,
  allStructs: ReadonlyMap<string, RustStruct>,
  additionalProperties: boolean,
): { [key: string]: unknown } {
  const camelCase = struct.attrs.some((attr) => attr.includes('rename_all = "camelCase"'));
  const properties: { [key: string]: unknown } = {};
  const required: string[] = [];
  let allowAdditional = additionalProperties;

  const addFields = (target: RustStruct, targetCamelCase: boolean): void => {
    for (const field of target.fields) {
      if (
        field.attrs.some(
          (attr) => attr.includes("skip_serializing)") || attr.includes("skip_serializing,"),
        )
      ) {
        continue;
      }
      const isFlatten = field.attrs.some((attr) => attr.includes("flatten"));
      if (isFlatten) {
        const innerName = stripRustLifetime(stripRustRef(field.type));
        const flattened = allStructs.get(innerName);
        if (flattened !== undefined) {
          const flatCamel = flattened.attrs.some((attr) =>
            attr.includes('rename_all = "camelCase"'),
          );
          addFields(flattened, flatCamel);
        } else {
          allowAdditional = true;
        }
        continue;
      }
      const skipIf = field.attrs.some((attr) => attr.includes("skip_serializing_if"));
      const isOption = unwrapGeneric(stripRustRef(field.type), "Option") !== undefined;
      const propName = targetCamelCase ? toCamelCase(field.name) : field.name;
      properties[propName] = rustTypeToSchema(field.type, knownDefs, isOption && !skipIf);
      if (!skipIf) {
        required.push(propName);
      }
    }
  };

  addFields(struct, camelCase);
  return {
    type: "object",
    additionalProperties: allowAdditional,
    required,
    properties,
  };
}

function requireStruct(structs: ReadonlyMap<string, RustStruct>, name: string): RustStruct {
  const entry = structs.get(name);
  if (entry === undefined) {
    throw new Error(`Upstream Rust source missing struct ${name}`);
  }
  return entry;
}

async function generateCodexMarketplaceListSchema(): Promise<void> {
  const docVars = readDocVariables();
  const tag = process.env["CODEX_TAG"] ?? `rust-v${docVars.codex_sdk_version}`;
  const marketplaceSrc = fetchText(
    `https://raw.githubusercontent.com/openai/codex/${tag}/codex-rs/cli/src/marketplace_cmd.rs`,
  );
  const pluginSrc = fetchText(
    `https://raw.githubusercontent.com/openai/codex/${tag}/codex-rs/cli/src/plugin_cmd.rs`,
  );
  const structs = scanRustStructs([marketplaceSrc, pluginSrc]);
  const root = requireStruct(structs, "JsonMarketplaceListOutput");
  const entry = requireStruct(structs, "JsonMarketplaceListEntry");
  const source = requireStruct(structs, "JsonMarketplaceSource");
  const knownDefs = new Set(["JsonMarketplaceListEntry", "JsonMarketplaceSource"]);

  await writeSchema("codex-marketplace-list.schema.json", {
    $schema: DRAFT_07,
    title: "CodexMarketplaceList",
    ...rustStructToSchema(root, knownDefs, structs, false),
    definitions: {
      JsonMarketplaceListEntry: rustStructToSchema(entry, knownDefs, structs, false),
      JsonMarketplaceSource: rustStructToSchema(source, knownDefs, structs, false),
    },
  });
}

async function generateHyperfineExportSchema(): Promise<void> {
  const tag = process.env["HYPERFINE_TAG"] ?? DEFAULT_HYPERFINE_TAG;
  const jsonSrc = fetchText(
    `https://raw.githubusercontent.com/sharkdp/hyperfine/${tag}/src/export/json.rs`,
  );
  const metadataSrc = fetchText(
    `https://raw.githubusercontent.com/sharkdp/hyperfine/${tag}/src/export/json/metadata.rs`,
  );
  const resultSrc = fetchText(
    `https://raw.githubusercontent.com/sharkdp/hyperfine/${tag}/src/benchmark/benchmark_result.rs`,
  );
  const structs = scanRustStructs([jsonSrc, metadataSrc, resultSrc]);
  const root = requireStruct(structs, "HyperfineSummary");
  const metadata = requireStruct(structs, "Metadata");
  const platform = requireStruct(structs, "Platform");
  const benchResult = requireStruct(structs, "JsonBenchmarkResult");
  requireStruct(structs, "BenchmarkResult");
  const parameter = requireStruct(structs, "Parameter");
  const statSummary = requireStruct(structs, "StatisticalSummary");
  const knownDefs = new Set([
    "Metadata",
    "Platform",
    "JsonBenchmarkResult",
    "Parameter",
    "StatisticalSummary",
  ]);

  await writeSchema("hyperfine-export.schema.json", {
    $schema: DRAFT_07,
    title: "HyperfineExport",
    ...rustStructToSchema(root, knownDefs, structs, false),
    definitions: {
      Metadata: rustStructToSchema(metadata, knownDefs, structs, false),
      Platform: rustStructToSchema(platform, knownDefs, structs, false),
      JsonBenchmarkResult: rustStructToSchema(benchResult, knownDefs, structs, true),
      Parameter: rustStructToSchema(parameter, knownDefs, structs, false),
      StatisticalSummary: rustStructToSchema(statSummary, knownDefs, structs, false),
    },
  });
}

function rustDeclaration(
  input: string,
  kind: "struct_item" | "function_item" | "const_item",
  name: string,
) {
  const pattern =
    kind === "struct_item" ? { context: `struct ${name} {}`, selector: "type_identifier" } : name;
  const rule = JSON.stringify({
    id: "oxcgen-owner",
    language: "Rust",
    rule: { kind, has: { field: "name", pattern } },
  });
  const raw = execFileSync(AST_GREP_BIN, ["scan", "--inline-rules", rule, "--stdin", "--json"], {
    input,
    encoding: "utf8",
  });
  const matches: unknown = JSON.parse(raw);
  if (!Array.isArray(matches) || matches.length !== 1)
    throw new Error(`Expected one ${name} declaration`);
  const text = requireString(requireRecord(matches[0], name).get("text"), name);
  const start = input.indexOf(text);
  if (start < 0 || start !== input.lastIndexOf(text)) throw new Error(`Ambiguous ${name} source`);
  return { start, end: start + text.length };
}

function generateOxcgenPatch(): void {
  const version = readDocVariables().oxcgen_version;
  const cwd = process.env["OXCGEN_REPO"] ?? resolve(REPO_ROOT, "../oxcgen");
  const revision = execFileSync(
    "git",
    ["rev-parse", "--verify", `refs/tags/v${version}^{commit}`],
    { cwd, encoding: "utf8" },
  ).trim();
  const patch = execFileSync("git", ["show", `${revision}:crates/oxcgen-vfs/src/patch.rs`], {
    cwd,
    encoding: "utf8",
  });
  const license = execFileSync("git", ["show", `${revision}:LICENSE`], { cwd, encoding: "utf8" });
  const project = execFileSync("git", ["show", `${revision}:crates/oxcgen-engine/src/project.rs`], {
    cwd,
    encoding: "utf8",
  });
  const end = rustDeclaration(patch, "function_item", "fuzzy_find_and_replace_lf").end;
  const first = rustDeclaration(project, "function_item", "deserialize_present_option").start;
  const last = rustDeclaration(project, "struct_item", "PublishRequest").end;
  const broker = execFileSync("git", ["show", `${revision}:crates/oxcgen-cli/src/broker.rs`], {
    cwd,
    encoding: "utf8",
  });
  const vfs = execFileSync("git", ["show", `${revision}:crates/oxcgen-vfs/src/lib.rs`], {
    cwd,
    encoding: "utf8",
  });
  const publication = execFileSync(
    "git",
    ["show", `${revision}:crates/oxcgen-vfs/src/publication.rs`],
    { cwd, encoding: "utf8" },
  );
  const config = execFileSync("git", ["show", `${revision}:crates/oxcgen-engine/src/config.rs`], {
    cwd,
    encoding: "utf8",
  });
  const envelope = broker.slice(
    rustDeclaration(broker, "struct_item", "GenerateParams").end,
    rustDeclaration(broker, "struct_item", "PublishParams").end,
  );
  const pathSource = vfs.slice(
    rustDeclaration(vfs, "function_item", "normalize_canonical_spelling").start,
    rustDeclaration(vfs, "function_item", "confined_path").end,
  );
  const imports = JSON.stringify({
    id: "oxcgen-module",
    language: "Rust",
    rule: {
      any: [{ pattern: "tsrs_core::$MODULE::$FUNC" }, { pattern: "tsrs_vfs::$MODULE::$FUNC" }],
    },
    fix: "$MODULE::$FUNC",
  });
  const paths = execFileSync(AST_GREP_BIN, ["scan", "--inline-rules", imports, "--stdin", "-U"], {
    input: pathSource,
    encoding: "utf8",
  }).trimEnd();
  const hash = rustDeclaration(vfs, "function_item", "is_sha256_hex");
  const expected = rustDeclaration(publication, "function_item", "normalize_expected_map");
  const reserved = config.slice(
    rustDeclaration(config, "const_item", "OXCGEN_CONFIG_FILES").start,
    rustDeclaration(config, "const_item", "RESERVED_LAUNCHERS").end,
  );
  if (last <= first || !license.trim() || !paths || !envelope || !reserved)
    throw new Error("Invalid oxcgen patch input");
  const source =
    [
      patch.slice(0, end),
      project.slice(first, last),
      envelope,
      paths,
      vfs.slice(hash.start, hash.end),
      publication
        .slice(expected.start, expected.end)
        .replace("crate::protected_path", "protected_path"),
      reserved,
    ].join("\n\n") + "\n";
  const digest = createHash("sha256").update(source).digest("hex");
  writeFileSync(
    join(SCHEMAS_DIR, "oxcgen-patch.upstream"),
    `${version} ${revision} ${digest}\n${source}`,
  );
  writeFileSync(join(REPO_ROOT, "LICENSE-oxcgen"), license);
}

if (process.argv.length === 2) {
  await Promise.all([
    generateOxcgenInspectSchema(),
    generateHermesUsageSchema(),
    generateHermesHooksSchema(),
    generateCodexMarketplaceListSchema(),
    generateHyperfineExportSchema(),
  ]);
  console.log("✓ Generated 5 upstream schemas");
} else if (process.argv.length === 3 && process.argv[2] === "hermes-hooks") {
  await generateHermesHooksSchema();
  console.log("✓ Generated hermes-hooks.schema.json");
} else {
  if (process.argv.length !== 3 || process.argv[2] !== "oxcgen-patch")
    throw new Error("Usage: generate-upstream-schemas.mts [hermes-hooks|oxcgen-patch]");
  generateOxcgenPatch();
}
