import { equal, ok, throws } from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { matchesGlob } from "node:path";
import { test } from "node:test";
import { extractFrontmatter } from "@astrojs/markdown-remark";
import { parse } from "yaml";
import { validateAgentPlugin, validateNpmPackageManifest } from "../schema-validation.mts";

function indexText(path: string) {
  return execFileSync("git", ["cat-file", "blob", `:${path}`], {
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
}

function version(value: unknown) {
  ok(typeof value === "string" && value.split(".").length === 3, "Expected major.minor.patch");
  for (const part of value.split(".")) {
    const number = Number(part);
    ok(
      Number.isSafeInteger(number) && number >= 0 && String(number) === part,
      `Invalid version: ${value}`,
    );
  }
  return value;
}

function changelogOrder(path: string, current: string) {
  const release = version(path.slice("docs/changelog/v".length, -4).replaceAll("-", "."));
  equal(path, `docs/changelog/v${release.replaceAll(".", "-")}.mdx`);
  return release.localeCompare(current, "en", { numeric: true });
}

function checkEntry(path: string, text: string, current: string) {
  const header = extractFrontmatter(text);
  ok(header, `Missing frontmatter: ${path}`);
  const fields: unknown = parse(header);
  ok(fields && typeof fields === "object" && "type" in fields && fields.type === "changelog", path);
  ok(
    "date" in fields && typeof fields.date === "string" && Number.isFinite(Date.parse(fields.date)),
    path,
  );
  ok("description" in fields && typeof fields.description === "string", path);
  const length = Array.from(fields.description.trim()).length;
  ok(length >= 70 && length <= 155, `Expected 70–155 description characters: ${path}`);
  ok(
    "changelog" in fields &&
      fields.changelog &&
      typeof fields.changelog === "object" &&
      "version" in fields.changelog,
    path,
  );
  equal(path, `docs/changelog/v${version(fields.changelog.version).replaceAll(".", "-")}.mdx`);
  const order = changelogOrder(path, current);
  equal(
    "draft" in fields ? fields.draft : false,
    order > 0,
    `Only future versions must be drafts: ${path}`,
  );
  return order;
}

function checkChanges(
  paths: string[],
  current: string,
  tagged: boolean,
  read: (path: string) => string,
) {
  let qualifies = false;
  for (const path of paths) {
    if (!path.startsWith("docs/changelog/v") || !path.endsWith(".mdx")) continue;
    const order = checkEntry(path, read(path), current);
    if (order > 0 || (order === 0 && !tagged)) qualifies = true;
  }
  return qualifies;
}

function lockedPackages(path: string) {
  const lock: unknown = JSON.parse(indexText(path));
  ok(lock && typeof lock === "object" && "packages" in lock, path);
  const entries = lock.packages;
  ok(entries && typeof entries === "object" && !Array.isArray(entries), path);
  return new Map<string, unknown>(Object.entries(entries));
}

function checkVersions() {
  const root: unknown = JSON.parse(indexText("package.json"));
  const schemas: unknown = JSON.parse(indexText("schemas/package.json"));
  ok(validateNpmPackageManifest(root) && validateNpmPackageManifest(schemas));
  const benchmarks = indexText("docs/benchmarks.mdx");
  ok(benchmarks.includes("--output-format stream-json"));
  for (const command of Object.keys(root.scripts ?? {})) {
    if (command.startsWith("bench:")) ok(benchmarks.includes(command), command);
  }
  const docs = `${indexText("docs/integrations.mdx")}\n${indexText("docs/upstream-compatibility.mdx")}`;
  const sdk = "@anthropic-ai/claude-agent-sdk";
  equal(root.devDependencies?.[sdk], schemas.devDependencies?.[sdk], "Agent SDK pin mismatch");
  const rootLock = lockedPackages("package-lock.json");
  const schemaLock = lockedPackages("schemas/package-lock.json");
  for (const { key, name, manifest, lock } of [
    { key: "claude_sdk_version", name: sdk, manifest: root, lock: rootLock },
    { key: "claude_sdk_version", name: sdk, manifest: schemas, lock: schemaLock },
    { key: "codex_sdk_version", name: "@openai/codex-sdk", manifest: root, lock: rootLock },
    {
      key: "ts_json_schema_generator_version",
      name: "ts-json-schema-generator",
      manifest: schemas,
      lock: schemaLock,
    },
  ]) {
    const range: string | undefined = manifest.devDependencies?.[name];
    ok(range, name);
    const pin: string = range.startsWith("^") ? range.slice(1) : range;
    const resolved: unknown = lock.get(`node_modules/${name}`);
    ok(validateNpmPackageManifest(resolved), name);
    equal(resolved.version, pin, `Staged version mismatch: ${name}`);
    ok(
      docs.includes(`{{${key}}}`) && !docs.includes(`${name}@${pin}`),
      `Use the Blume variable {{${key}}}`,
    );
  }
}

void test("staged documentation matches the staged version and surviving files", () => {
  const paths = execFileSync("git", ["diff", "--cached", "--no-renames", "--name-only", "-z"], {
    encoding: "utf8",
  })
    .split("\0")
    .filter(Boolean);
  const files = new Set(
    execFileSync("git", ["ls-files", "--cached", "-z"], { encoding: "utf8" })
      .split("\0")
      .filter(Boolean),
  );
  const plugin: unknown = JSON.parse(indexText("plugin.json"));
  ok(validateAgentPlugin(plugin), "Invalid staged plugin manifest");
  const current = version(plugin.version);
  const tag = `v${current}`;
  const tagged = execFileSync("git", ["tag", "--list", tag], { encoding: "utf8" }).trim() === tag;
  const qualifies = checkChanges(
    paths.filter((path) => files.has(path)),
    current,
    tagged,
    indexText,
  );
  const triggers = [
    "src/",
    "claude/",
    "codex/",
    "antigravity/",
    "hermes/",
    "skills/",
    "schemas/",
    ".githooks/",
    ".github/workflows/",
  ];
  const required = new Set([
    "plugin.json",
    "mcp.json",
    "server.json",
    "Cargo.toml",
    ".codemap.toml",
  ]);
  const changed = paths.find(
    (path) => required.has(path) || triggers.some((prefix) => path.startsWith(prefix)),
  );
  if (changed)
    ok(
      qualifies,
      `${changed} needs a staged ${tagged ? "future draft" : "current or future"} changelog entry`,
    );
  const deleted = paths.filter((path) => !files.has(path));
  if (deleted.length) checkReferences(files, deleted, current, indexText);
  checkVersions();
});

function checkReferences(
  files: Iterable<string>,
  deleted: string[],
  current: string,
  read: (path: string) => string,
) {
  for (const path of files) {
    if (
      !["README.md", "blume.config.ts", "skills/ast-codemap/SKILL.md"].includes(path) &&
      !matchesGlob(path, "docs/*.mdx") &&
      !(matchesGlob(path, "docs/changelog/v*.mdx") && changelogOrder(path, current) >= 0)
    )
      continue;
    const text = read(path);
    for (const removed of deleted)
      ok(!text.includes(`\`${removed}\``), `${path} references deleted ${removed}`);
  }
}

void test("staged deletions invalidate active references, not historical notes or similar names", () => {
  const removed = ["src/old.rs"];
  const current = "1.0.0";
  const text = "See `src/old.rs`";
  for (const path of [
    "README.md",
    "docs/hooks.mdx",
    "docs/changelog/v1-0-0.mdx",
    "docs/changelog/v1-0-1.mdx",
  ]) {
    throws(() => checkReferences([path], removed, current, () => text));
  }
  checkReferences(["docs/changelog/v0-9-9.mdx"], removed, current, () => text);
  checkReferences(["docs/hooks.mdx"], removed, current, () => "See `src/old.rsx`");
});

void test("published versions require a later draft; malformed or mismatched entries fail", () => {
  const current = "1.0.9";
  const path = "docs/changelog/v1-0-9.mdx";
  const next = "docs/changelog/v1-0-10.mdx";
  const text = `---\ntype: changelog\ndate: 2026-12-22\ndescription: ${"a".repeat(70)}\nchangelog:\n  version: 1.0.9\n---`;
  const draft = text.replace(current, "1.0.10").replace("type:", "draft: true\ntype:");
  equal(
    checkChanges([path], current, false, () => text),
    true,
  );
  equal(
    checkChanges([path], current, true, () => text),
    false,
  );
  equal(
    checkChanges([next], current, true, () => draft),
    true,
  );
  throws(() => checkEntry(path, draft, current));
  throws(() => checkEntry(next, draft.replace("true", "false"), current));
  throws(() => checkEntry(path, text.replace("type:", "draft: true\ntype:"), current));
  throws(() => checkEntry(path, text.replace("aa", ""), current));
  throws(() => checkEntry(path, text.replace("---", ""), current));
  throws(() => version("1.0.01"));
});
