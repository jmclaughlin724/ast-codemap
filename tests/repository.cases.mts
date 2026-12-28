import { deepStrictEqual, ok, strictEqual, throws } from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { existsSync, globSync, lstatSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { test } from "node:test";
import { parseArgs } from "node:util";
import { parseDocument } from "yaml";
import rootPackage from "../package.json" with { type: "json" };
import schemaPackage from "../schemas/package.json" with { type: "json" };

import { ajv2020, ajvDraft07, validateAgentPlugin } from "../schema-validation.mts";
import claudePlugins from "../.claude-plugin/marketplace.json" with { type: "json" };
import codexPlugins from "../.agents/plugins/marketplace.json" with { type: "json" };
import antigravityMcp from "../antigravity/ast-codemap/mcp_config.json" with { type: "json" };
import codexMcp from "../codex/ast-codemap/mcp.json" with { type: "json" };
import mcp from "../schemas/manifests/agent-plugins-mcp.schema.json" with { type: "json" };
import antigravityPlugin from "../schemas/manifests/antigravity-plugin.schema.json" with { type: "json" };
import glama from "../schemas/manifests/glama-server.schema.json" with { type: "json" };

const shellScope = {
  any: [{ kind: "subshell" }, { kind: "command_substitution" }, { kind: "process_substitution" }],
};
const npmCalls = JSON.stringify({
  id: "npm-commands",
  language: "Bash",
  severity: "info",
  rule: {
    any: [
      { kind: "ERROR" },
      { ...shellScope, pattern: "$SCOPE" },
      {
        kind: "command",
        has: { field: "name", pattern: "$BIN" },
        all: [
          { any: [{ pattern: "$FIRST $$$ARGS" }, { pattern: "$FIRST" }] },
          {
            any: [
              {
                inside: {
                  stopBy: shellScope,
                  not: {
                    any: [
                      shellScope,
                      { kind: "program" },
                      { kind: "list", pattern: "$LEFT && $RIGHT" },
                    ],
                  },
                  pattern: "$UNSAFE",
                },
              },
              { pattern: "$SIMPLE" },
            ],
          },
        ],
      },
    ],
  },
});

function decodeBashWord(raw: string): string | undefined {
  let out = "";
  let mode: "none" | "single" | "double" = "none";
  if (raw.startsWith("~") && (raw.length === 1 || raw.startsWith("~/"))) return undefined;
  for (let i = 0; i < raw.length; i += 1) {
    const ch = raw[i];
    if (ch === undefined) return undefined;
    if (mode === "single") {
      if (ch === "'") {
        mode = "none";
      } else {
        out += ch;
      }
      continue;
    }
    if (mode === "double") {
      if (ch === '"') {
        mode = "none";
        continue;
      }
      if (ch === "$" || ch === "`") return undefined;
      if (ch === "\\") {
        const next = raw[i + 1];
        if (next === undefined) return undefined;
        i += 1;
        if (next === "\n") continue;
        if (next === '"' || next === "\\" || next === "$" || next === "`") {
          out += next;
        } else {
          out += `\\${next}`;
        }
        continue;
      }
      out += ch;
      continue;
    }
    if (ch === "'") {
      mode = "single";
      continue;
    }
    if (ch === '"') {
      mode = "double";
      continue;
    }
    if (ch === "$" || ch === "`" || ch === "*" || ch === "?" || ch === "[") return undefined;
    if (ch === "\\") {
      const next = raw[i + 1];
      if (next === undefined) return undefined;
      i += 1;
      if (next !== "\n") out += next;
      continue;
    }
    out += ch;
  }
  return mode === "none" ? out : undefined;
}

function rawText(node: unknown): string {
  ok(node && typeof node === "object" && "text" in node && typeof node.text === "string");
  return node.text;
}

function shellCommand(words: (string | undefined)[], context: string) {
  let command = words.shift();
  while (
    command === "env" ||
    command?.endsWith("/env") ||
    command === "command" ||
    command === "exec"
  ) {
    if (command === "command" && words[0] === "-p") words.shift();
    if (command === "command" && (words[0] === "-v" || words[0] === "-V")) return undefined;
    if (command === "env" || command.endsWith("/env")) {
      if (words[0] === "-i" || words[0] === "--ignore-environment") words.shift();
      if (words[0] === "--") words.shift();
      while (words[0]?.includes("=") && !words[0].startsWith("-")) words.shift();
    }
    if (words[0] === "--") words.shift();
    command = words.shift();
    ok(
      typeof command === "string" &&
        !command.startsWith("-") &&
        !command.includes("$") &&
        !command.includes("`"),
      `Unsupported wrapper in ${context}`,
    );
  }
  return command;
}

function isShellInterpreter(command: string) {
  return (
    command === "sh" ||
    command === "bash" ||
    command === "dash" ||
    command === "zsh" ||
    command.endsWith("/sh") ||
    command.endsWith("/bash") ||
    command.endsWith("/dash") ||
    command.endsWith("/zsh")
  );
}

function extractShellPayload(args: (string | undefined)[], context: string) {
  let hasCommandFlag = false;
  let i = 0;
  while (i < args.length) {
    const arg = args[i];
    if (arg === "--") {
      i += 1;
      break;
    }
    if (
      typeof arg !== "string" ||
      arg.length <= 1 ||
      (!arg.startsWith("-") && !arg.startsWith("+"))
    )
      break;
    if (
      arg === "--norc" ||
      arg === "--noprofile" ||
      arg === "--posix" ||
      arg === "--login" ||
      arg === "--restricted" ||
      arg === "--verbose" ||
      arg === "--noediting"
    ) {
      i += 1;
      continue;
    }
    if (
      arg === "-o" ||
      arg === "+o" ||
      arg === "-O" ||
      arg === "+O" ||
      arg === "--rcfile" ||
      arg === "--init-file"
    ) {
      ok(typeof args[i + 1] === "string", `Dynamic shell option in ${context}`);
      i += 2;
      continue;
    }
    ok(!arg.startsWith("--"), `Unsupported shell option ${arg} in ${context}`);
    const flags = arg.slice(1);
    let consumesNext = false;
    for (let idx = 0; idx < flags.length; idx += 1) {
      const flag = flags[idx];
      ok(
        flag !== undefined && "abefhkmnptuvxBCEHPTlicsoO".includes(flag),
        `Unsupported shell option ${arg} in ${context}`,
      );
      if (arg.startsWith("-") && flag === "c") hasCommandFlag = true;
      if (flag === "s" && !hasCommandFlag) ok(false, `Unsupported shell stdin in ${context}`);
      if (flag === "o" || flag === "O") {
        ok(idx + 1 === flags.length, `Unsupported shell option ${arg} in ${context}`);
        consumesNext = true;
      }
    }
    if (consumesNext) {
      ok(typeof args[i + 1] === "string", `Dynamic shell option in ${context}`);
      i += 2;
    } else {
      i += 1;
    }
  }
  ok(hasCommandFlag, `Unsupported shell invocation in ${context}`);
  const payload = args[i];
  ok(typeof payload === "string", `Dynamic shell -c payload in ${context}`);
  return payload;
}

function checkNpm(args: (string | undefined)[], directory: string, context: string) {
  const npmArgs: string[] = [];
  for (const arg of args) {
    if (arg === "--") break;
    ok(typeof arg === "string", `Dynamic npm argument in ${context}`);
    npmArgs.push(arg);
  }
  const { positionals, values } = parseArgs({
    args: npmArgs,
    allowPositionals: true,
    options: {
      prefix: { type: "string", multiple: true },
      silent: { type: "boolean", short: "s" },
      loglevel: { type: "string" },
      "no-save": { type: "boolean" },
    },
  });
  const [verb, name] = positionals;
  const prefix = values.prefix?.[0] ?? ".";
  ok(
    (values.prefix?.length ?? 0) <= 1 && staticDirectory(prefix),
    `Unresolved package directory in ${context}`,
  );
  const location = relative(process.cwd(), resolve(directory, prefix));
  const owner = location === "schemas" ? schemaPackage : location === "" ? rootPackage : undefined;
  ok(owner, `Unknown package directory in ${context}`);
  if (verb === "ci" || verb === "install") return;
  ok(verb === "run" || verb === "run-script", `Unsupported npm command in ${context}`);
  ok(name && Object.hasOwn(owner.scripts, name), `Undeclared npm script in ${context}`);
}

function staticDirectory(value: string) {
  return value.length > 0 && !value.includes("$") && !value.includes("`") && !value.startsWith("~");
}

function checkCommands(
  source: string,
  input: string,
  directory: string | undefined,
  depth = 0,
): string | undefined {
  ok(depth <= 8, `Excessive nested shell depth in ${source}`);
  try {
    execFileSync("/bin/bash", ["--noprofile", "--norc", "-n"], { input, env: {}, stdio: "pipe" });
  } catch (cause) {
    throw new Error(`Invalid shell unit: ${source}`, { cause });
  }
  const matches: unknown = JSON.parse(
    execFileSync(
      "node_modules/.bin/ast-grep",
      ["scan", "--stdin", "--inline-rules", npmCalls, "--json=compact"],
      { input, encoding: "utf8" },
    ),
  );
  ok(Array.isArray(matches), source);
  const scopes: { end: number; directory: string | undefined }[] = [
    {
      end: Infinity,
      directory: directory !== undefined && staticDirectory(directory) ? directory : undefined,
    },
  ];
  for (const match of matches) {
    const item: unknown = match;
    ok(
      item && typeof item === "object" && "metaVariables" in item && "range" in item,
      `${source}: unresolved shell syntax`,
    );
    const { range, metaVariables: meta } = item;
    ok(range && typeof range === "object" && "byteOffset" in range, source);
    const bounds = range.byteOffset;
    ok(
      bounds &&
        typeof bounds === "object" &&
        "start" in bounds &&
        typeof bounds.start === "number" &&
        "end" in bounds &&
        typeof bounds.end === "number",
      source,
    );
    while (bounds.start >= (scopes.at(-1)?.end ?? Infinity)) scopes.pop();
    const scope = scopes.at(-1);
    ok(scope && bounds.end <= scope.end, source);
    ok(meta && typeof meta === "object" && "single" in meta && "multi" in meta, source);
    const { single, multi } = meta;
    ok(single && typeof single === "object" && multi && typeof multi === "object", source);
    if ("SCOPE" in single) {
      scopes.push({ end: bounds.end, directory: scope.directory });
      continue;
    }
    const context = `${source}: ${rawText(item)}`;
    ok("BIN" in single && "FIRST" in single, context);
    const rawWords = [rawText(single.FIRST)];
    if ("ARGS" in multi) {
      ok(Array.isArray(multi.ARGS), context);
      rawWords.push(...multi.ARGS.map(rawText));
    }
    const index = rawWords.indexOf(rawText(single.BIN));
    ok(index >= 0, `Unresolved command in ${context}`);
    const args = rawWords.slice(index).map(decodeBashWord);
    const command = shellCommand(args, context);
    if (command === "npm" || command?.endsWith("/npm")) {
      ok(scope.directory, `Unresolved package directory in ${context}`);
      checkNpm(args, scope.directory, context);
    }
    if (command && isShellInterpreter(command)) {
      const payload = extractShellPayload(args, context);
      checkCommands(`${context} (-c)`, payload, scope.directory, depth + 1);
    }
    if (command === "eval") {
      ok(args.length > 0, `Empty eval in ${context}`);
      const parts: string[] = [];
      for (const arg of args) {
        ok(typeof arg === "string", `Dynamic eval payload in ${context}`);
        parts.push(arg);
      }
      const nextDir = checkCommands(
        `${context} (eval)`,
        parts.join(" "),
        scope.directory,
        depth + 1,
      );
      scope.directory = !("UNSAFE" in single) ? nextDir : undefined;
    }
    if (command === "cd" || command === "pushd" || command === "popd") {
      if (args[0] === "--") args.shift();
      const [target] = args;
      scope.directory =
        scope.directory &&
        command === "cd" &&
        !("UNSAFE" in single) &&
        args.length === 1 &&
        typeof target === "string" &&
        staticDirectory(target) &&
        !target.startsWith("-")
          ? resolve(scope.directory, target)
          : undefined;
    }
  }
  return scopes[0]?.directory;
}

function workflowMap(value: unknown, path: string): Map<unknown, unknown> {
  ok(value instanceof Map, path);
  return value;
}

function runDefaults(owner: Map<unknown, unknown>, path: string) {
  if (!owner.has("defaults")) return undefined;
  const defaults = workflowMap(owner.get("defaults"), path);
  return workflowMap(defaults.get("run"), path);
}

function checkWorkflow(path: string, source: string) {
  const doc = parseDocument(source);
  deepStrictEqual(doc.errors, [], path);
  const workflow = workflowMap(doc.toJS({ mapAsMap: true }), path);
  const defaults = runDefaults(workflow, path);
  for (const [id, entry] of workflowMap(workflow.get("jobs"), path)) {
    const job = workflowMap(entry, path);
    if (job.has("uses")) continue;
    const overrides = runDefaults(job, path);
    const steps = job.get("steps");
    ok(Array.isArray(steps), path);
    for (const [index, item] of steps.entries()) {
      const label = `${path}: ${String(id)} step ${index + 1}`;
      const step = workflowMap(item, label);
      const uses = step.get("uses");
      if (typeof uses === "string" && uses.startsWith("taiki-e/install-action@")) {
        const tools = workflowMap(step.get("with"), label).get("tool");
        ok(
          typeof tools === "string" &&
            tools.split(",").every((spec) => {
              const [name = "", version = ""] = spec.split("@");
              return (
                spec.split("@").length === 2 &&
                name.length > 0 &&
                version.length > 0 &&
                version !== "latest"
              );
            }),
          `Unpinned install-action tool in ${label}`,
        );
      }
      if (!step.has("run")) continue;
      const body = step.get("run");
      const dir =
        step.get("working-directory") ??
        overrides?.get("working-directory") ??
        defaults?.get("working-directory") ??
        ".";
      const command =
        step.get("shell") ?? overrides?.get("shell") ?? defaults?.get("shell") ?? "bash";
      ok(command === "bash" || command === "sh", `Unsupported shell in ${label}`);
      ok(typeof body === "string" && typeof dir === "string" && dir.length > 0, label);
      checkCommands(label, body, dir);
    }
  }
}

void test("workflows, Git hooks and package scripts only run declared npm commands", () => {
  const workflows = globSync(".github/workflows/*.{yml,yaml}");
  ok(workflows.length > 0);
  for (const path of workflows) checkWorkflow(path, readFileSync(path, "utf8"));
  for (const path of [".githooks/pre-commit", ".githooks/pre-push"])
    checkCommands(path, readFileSync(path, "utf8"), ".");
  for (const path of [
    ".githooks/pre-commit",
    ".githooks/pre-push",
    "antigravity/ast-codemap/scripts/codemap",
    "claude/ast-codemap/scripts/codemap",
    "codex/ast-codemap/scripts/codemap",
    "hermes/ast-codemap/scripts/codemap",
  ]) {
    const source = readFileSync(path, "utf8");
    ok(source.startsWith("#!/bin/sh\n"), `${path}: expected #!/bin/sh shebang`);
    execFileSync("/bin/sh", ["-n"], { input: source, env: {}, stdio: "pipe" });
  }
  for (const [dir, pkg] of Object.entries({ ".": rootPackage, schemas: schemaPackage })) {
    for (const [name, body] of Object.entries(pkg.scripts))
      checkCommands(`${dir}/package.json: ${name}`, body, dir);
  }
  const ci = workflowMap(
    parseDocument(readFileSync(".github/workflows/ci.yml", "utf8")).toJS({ mapAsMap: true }),
    ".github/workflows/ci.yml",
  );
  const lintSteps = workflowMap(
    workflowMap(ci.get("jobs"), ".github/workflows/ci.yml").get("workflow_lint"),
    "workflow_lint",
  ).get("steps");
  ok(Array.isArray(lintSteps));
  const shellStep = lintSteps
    .map((entry: unknown): Map<unknown, unknown> => workflowMap(entry, "workflow_lint"))
    .find((step) => step.get("name") === "shellcheck");
  strictEqual(shellStep?.get("run"), rootPackage.scripts["check:shell"]);
});

void test("npm run-script honors step, job, workflow and explicit package scopes", () => {
  const fixture = `defaults: &defaults {run: {working-directory: schemas}}
jobs:
  one:
    steps:
      - run: npm run generate
      - run: npm --prefix .. run-script --silent lint
  two:
    defaults: {run: {working-directory: .}}
    steps:
      - run: npm run lint -- --prefix schemas
      - run: npm --prefix=./schemas run-script generate
      - run: npm run-script generate
        working-directory: ./schemas
  three:
    defaults: *defaults
    steps:
      - run: npm run --prefix=.. lint
      - run: npm run-script 'generate'`;
  checkWorkflow("fixture", fixture);
  throws(() => checkWorkflow("fixture", fixture.replace("npm run generate", "npm run lint")), {
    code: "ERR_ASSERTION",
  });
  throws(
    () =>
      checkWorkflow(
        "fixture",
        fixture.replace("working-directory: ./schemas", "working-directory: $unknown"),
      ),
    { code: "ERR_ASSERTION" },
  );
  checkCommands("fixture", 'echo "npm run missing"', ".");
  for (const invalid of [
    "npm run generate",
    "npm run --silent check:repository",
    "npm --prefix schemas run lint",
    'npm run "$unknown"',
    'npm --prefix "$unknown" run lint',
    "cd schemas && npm run lint",
  ]) {
    throws(() => checkCommands("fixture", invalid, "."), { code: "ERR_ASSERTION" });
  }
  throws(
    () =>
      checkWorkflow("fixture", 'jobs: {sample: {steps: [{run: "if true; then"}, {run: "fi"}]}}'),
    { message: "Invalid shell unit: fixture: sample step 1" },
  );
  throws(() => checkWorkflow("fixture", "jobs: ["), { code: "ERR_ASSERTION" });
  for (const tool of ["shellcheck", "shellcheck@latest", "zizmor@1.33.1,shellcheck"]) {
    throws(
      () =>
        checkWorkflow(
          "fixture",
          `jobs: {lint: {steps: [{uses: taiki-e/install-action@v2.91.7, with: {tool: "${tool}"}}]}}`,
        ),
      { code: "ERR_ASSERTION" },
    );
  }
});

void test("npm wrappers resolve the command, not its printed arguments", () => {
  checkWorkflow(
    "fixture",
    `jobs:
  wrapped:
    steps:
      - run: |
          command -v npm
          command -V npm
          env echo npm run absent
          command npmx run absent
          printf 'exec npm run absent'
          # command npm run absent
          command -- env MODE=test npm --prefix="schemas" run generate
          env -- npm run lint -- --prefix schemas
          /usr/bin/env -i MODE=test npm run-script --prefix schemas generate
          command -p npm run lint
          exec npm --prefix schemas run-script generate
          bash -c "command npm run lint"
          bash -eo pipefail -c 'npm --prefix schemas run generate'
          bash -eo pipefail -c 'printf "%s" '"'"'ok'"'"' && npm run lint'`,
  );
  for (const command of [
    "env MODE=test npm run missing",
    "command npm --prefix schemas run lint",
    "exec npm run generate",
    'command env MODE="one two" npm run-script missing',
    "MODE=test npm run missing",
    'env npm --prefix "$where" run lint',
    "env -C schemas npm run lint",
    "env -S 'npm run missing'",
    "exec npm run-script",
    "exec npm --prefix=schemas --prefix=. run lint",
    'exec "$runner" run lint',
    "command npm exec missing",
    "env MODE=test /usr/bin/npm run missing",
    "command npm --prefix='schemas' run-script lint",
    'bash -c "npm run retired-probe"',
    'env sh -c "npm run retired-probe"',
    'bash -eo pipefail -c "npm run retired-probe"',
    'bash -lc "npm run retired-probe"',
    'eval "npm run retired-probe"',
    'bash -c "$dynamic"',
    "sh script.sh",
  ])
    throws(() => checkCommands("fixture", command, "."), { code: "ERR_ASSERTION" }, command);
});

void test("npm directory changes stay within the Bash scope", () => {
  checkWorkflow(
    "fixture",
    `jobs:
  scoped:
    steps:
      - run: |
          (cd schemas && npm run generate)
          (cd "$fixture" && unrelated init)
          printf 'é %s' "$(cd schemas && npm run generate)"
          npm run lint
          (cd schemas && (cd .. && command npm run lint) && npm run generate)
          bash -c 'cd schemas && npm run generate' && npm run lint
          npm run lint
      - run: cd schemas && env MODE=test npm --prefix .. run lint
      - run: npm run lint`,
  );
  for (const command of [
    "(cd schemas && npm run lint)",
    "(cd schemas && npm run generate); npm run generate",
    "cd schemas && command npm run lint",
    'cd "$where" && npm run generate',
    "pushd schemas; npm run generate",
    "if true; then cd schemas; fi; npm run generate",
    "cd schemas || npm run generate",
    'bash -c "cd schemas && npm run lint"',
    '(cd schemas && bash -c "npm run lint")',
  ])
    throws(() => checkCommands("fixture", command, "."), { code: "ERR_ASSERTION" }, command);
});

function json(path: string): unknown {
  return JSON.parse(readFileSync(path, "utf8"));
}

void test("the pinned Claude SDK strictly validates the plugin and marketplace", (t) => {
  const home = mkdtempSync(join(tmpdir(), "codemap-validation-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const env = {
    PATH: process.env["PATH"],
    HOME: home,
    CLAUDE_CONFIG_DIR: join(home, "claude"),
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
  };
  const platform = `@anthropic-ai/claude-agent-sdk-${process.platform}-${process.arch}`;
  const executable = fileURLToPath(
    new URL("./claude", import.meta.resolve(`${platform}/package.json`)),
  );
  const options = { env, timeout: 60000 };
  execFileSync(
    executable,
    ["plugin", "validate", "--strict", "--profile", "directory", "claude/ast-codemap"],
    options,
  );
  execFileSync(
    executable,
    ["plugin", "validate", "--strict", ".claude-plugin/marketplace.json"],
    options,
  );
});

void test("host and registry manifests satisfy their published schemas", () => {
  const validators = new Map([
    ["plugin.json", validateAgentPlugin],
    ["codex/ast-codemap/plugin.json", validateAgentPlugin],
    ["glama.json", ajvDraft07.compile(glama)],
    ["antigravity/ast-codemap/plugin.json", ajv2020.compile(antigravityPlugin)],
    ["mcp.json", ajv2020.compile(mcp)],
  ]);
  for (const [path, validate] of validators)
    ok(validate(json(path)), `${path}: ${JSON.stringify(validate.errors)}`);
});

void test("both marketplaces pin the commit of the release that Homebrew installs", () => {
  const formula = readFileSync("Formula/ast-codemap.rb", "utf8");
  const [, arm = "", intel = ""] = formula.split("/releases/download/");
  const [ref = ""] = arm.split("/", 1);
  strictEqual(intel.split("/", 1)[0], ref);
  const sha = execFileSync("git", ["rev-parse", "--verify", `refs/tags/${ref}^{commit}`], {
    encoding: "utf8",
  }).trim();
  const url = "https://github.com/jmclaughlin724/ast-codemap.git";
  deepStrictEqual(
    claudePlugins.plugins.map((plugin) => plugin.source),
    [{ source: "git-subdir", url, path: "claude/ast-codemap", ref, sha }],
  );
  deepStrictEqual(
    codexPlugins.plugins.map((plugin) => plugin.source),
    [{ source: "git-subdir", url, path: "./codex/ast-codemap", ref, sha }],
  );
});

void test("packaged MCP servers agree", () => {
  const { type, ...server } = codexMcp.mcpServers["ast-codemap"];
  deepStrictEqual(type, "stdio");
  deepStrictEqual(antigravityMcp.mcpServers, { "ast-codemap": server });
});

void test("self-contained plugins ship the same launcher, skill and icons", () => {
  const canonical = readFileSync("skills/ast-codemap/SKILL.md");
  const launcher = readFileSync("claude/ast-codemap/scripts/codemap");
  for (const host of ["claude", "codex", "antigravity", "hermes"]) {
    const folder = join(host, "ast-codemap");
    const path = join(folder, "scripts/codemap");
    deepStrictEqual(readFileSync(path), launcher, path);
    deepStrictEqual(readFileSync(join(folder, "skills/ast-codemap/SKILL.md")), canonical, folder);
  }
  for (const [src, copy] of new Map([
    ["claude/ast-codemap/.claude-plugin/icon.png", "assets/icon.png"],
    ["codex/ast-codemap/assets/icon.png", "assets/icon.png"],
    ["antigravity/ast-codemap/assets/logo.svg", "assets/logo.svg"],
  ]))
    deepStrictEqual(readFileSync(src), readFileSync(copy), src);
});

function splitSkill(path: string) {
  const raw = readFileSync(path, "utf8");
  ok(raw.startsWith("---\n"), `${path}: expected YAML frontmatter`);
  const end = raw.indexOf("\n---\n", 4);
  ok(end > 4, `${path}: missing closing frontmatter delimiter`);
  const doc = parseDocument(raw.slice(4, end));
  deepStrictEqual(doc.errors, [], path);
  return {
    frontmatter: workflowMap(doc.toJS({ mapAsMap: true }), path),
    body: raw.slice(end + "\n---\n".length),
  };
}

void test("project release skill stays synchronized across hosts without symlinks", () => {
  for (const path of [
    ".claude/skills/release",
    ".claude/skills/release/SKILL.md",
    ".agents/skills/release",
    ".agents/skills/release/SKILL.md",
    ".agents/skills/release/agents",
    ".agents/skills/release/agents/openai.yaml",
  ]) {
    strictEqual(lstatSync(path).isSymbolicLink(), false, `${path}: must not be a symlink`);
  }
  const claudeSkill = splitSkill(".claude/skills/release/SKILL.md");
  const agentsSkill = splitSkill(".agents/skills/release/SKILL.md");
  strictEqual(claudeSkill.frontmatter.get("name"), "release");
  strictEqual(claudeSkill.frontmatter.get("disable-model-invocation"), true);
  const description = claudeSkill.frontmatter.get("description");
  ok(typeof description === "string" && description.length > 0);
  strictEqual(agentsSkill.frontmatter.get("name"), "release");
  strictEqual(agentsSkill.frontmatter.get("disable-model-invocation"), undefined);
  strictEqual(
    agentsSkill.frontmatter.get("description"),
    `Manual workflow — invoke only when explicitly requested by the user. ${description}`,
  );
  strictEqual(agentsSkill.body, claudeSkill.body);
  const openaiDoc = parseDocument(
    readFileSync(".agents/skills/release/agents/openai.yaml", "utf8"),
  );
  deepStrictEqual(openaiDoc.errors, []);
  const openaiConfig = workflowMap(
    openaiDoc.toJS({ mapAsMap: true }),
    ".agents/skills/release/agents/openai.yaml",
  );
  const policy = workflowMap(
    openaiConfig.get("policy"),
    ".agents/skills/release/agents/openai.yaml",
  );
  strictEqual(policy.get("allow_implicit_invocation"), false);
});

void test("project rules project valid Antigravity glob-string frontmatter and links without symlinks", () => {
  for (const name of ["docs.md", "hooks.md", "release.md", "rust.md"]) {
    const path = join(".agents", "rules", name);
    strictEqual(lstatSync(path).isSymbolicLink(), false, `${path}: must not be a symlink`);
    const raw = readFileSync(path, "utf8");
    ok(Buffer.byteLength(raw, "utf8") <= 24_000, `${path}: exceeds 24,000 byte Antigravity cap`);
    const rule = splitSkill(path);
    strictEqual(rule.frontmatter.get("trigger"), "glob", `${path}: expected trigger: glob`);
    const description = rule.frontmatter.get("description");
    ok(
      typeof description === "string" && description.trim().length > 0,
      `${path}: expected non-empty description string`,
    );
    const globs = rule.frontmatter.get("globs");
    ok(
      typeof globs === "string" && globs.trim().length > 0,
      `${path}: Antigravity globs must be a comma-separated string, not a YAML sequence`,
    );
    for (const entry of globs.split(",")) {
      ok(entry.trim().length > 0, `${path}: empty glob entry in ${globs}`);
    }
    let cursor = 0;
    while (true) {
      const open = rule.body.indexOf("](", cursor);
      if (open === -1) break;
      const close = rule.body.indexOf(")", open + 2);
      ok(close !== -1, `${path}: unterminated markdown link`);
      const target = rule.body.slice(open + 2, close).trim();
      cursor = close + 1;
      if (target.startsWith("http://") || target.startsWith("https://")) continue;
      const hash = target.indexOf("#");
      const relPart = hash === -1 ? target : target.slice(0, hash);
      if (relPart.length === 0) continue;
      const resolved = resolve(dirname(path), relPart);
      ok(existsSync(resolved), `${path}: broken relative link ${target}`);
    }
  }
});
