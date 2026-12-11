import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { HOOK_EVENTS } from "@anthropic-ai/claude-agent-sdk";
import { format } from "oxfmt";
import { identifier } from "./naming/identifier.mts";

const HOOKS_DIR = import.meta.dirname;
const REGISTRY = "registry.generated.mts";

const { values } = parseArgs({
  options: {
    check: { type: "boolean", default: false },
    "write-settings": { type: "boolean", default: false },
  },
  strict: true,
});

function actionFiles(event: string): string[] {
  return readdirSync(join(HOOKS_DIR, event))
    .filter(
      (file) =>
        file.endsWith(".mts") &&
        file !== "index.mts" &&
        !file.endsWith(".cases.mts") &&
        !file.endsWith(".generated.mts"),
    )
    .map((file) => file.slice(0, -".mts".length))
    .toSorted();
}

function eventFolders(): string[] {
  const folders = readdirSync(HOOKS_DIR)
    .filter((entry) => statSync(join(HOOKS_DIR, entry)).isDirectory())
    .filter((entry) => entry.charAt(0) !== entry.charAt(0).toLowerCase())
    .toSorted();
  const unknown = folders.filter((folder) => !HOOK_EVENTS.some((event) => event === folder));
  if (unknown.length > 0) {
    throw new Error(
      `${unknown.join(", ")}: not a Claude Code hook event (the SDK's HOOK_EVENTS); rename the folder to its event.`,
    );
  }
  return folders;
}

async function registryText(): Promise<string> {
  const events = eventFolders();
  const seen = new Map<string, string>();
  for (const event of events) {
    for (const file of actionFiles(event)) {
      const other = seen.get(identifier(file));
      if (other !== undefined) {
        throw new Error(
          `${event}/${file}.mts and ${other} export the same name; give one action another name.`,
        );
      }
      seen.set(identifier(file), `${event}/${file}.mts`);
    }
  }
  const imports = events.flatMap((event) =>
    actionFiles(event).map(
      (file) => `import { ${identifier(file)} } from "./${event}/${file}.mts";`,
    ),
  );
  const entries = events.map(
    (event) =>
      `{ event: ${JSON.stringify(event)}, actions: [${actionFiles(event)
        .map((file) => identifier(file))
        .join(", ")}] },`,
  );
  const text = [...imports, "", "export const EVENTS = [", ...entries, "];", ""].join("\n");
  const formatted = await format(REGISTRY, text);
  if (formatted.errors.length > 0) {
    throw new Error(`oxfmt could not format ${REGISTRY}: ${JSON.stringify(formatted.errors)}`);
  }
  return formatted.code;
}

const path = join(HOOKS_DIR, REGISTRY);
const registry = await registryText();
const current = existsSync(path) ? readFileSync(path, "utf8") : undefined;
if (values.check) {
  if (current !== registry) {
    process.stderr.write(
      `.claude/hooks/${REGISTRY} differs from the event folders; run \`npm run hooks:generate\`.\n`,
    );
    process.exit(1);
  }
} else if (current !== registry) {
  writeFileSync(path, registry, "utf8");
}

const flags = [
  ...(values.check ? ["--check"] : []),
  ...(values["write-settings"] ? ["--write-settings"] : []),
];
execFileSync(process.execPath, [join(HOOKS_DIR, "render.mts"), ...flags], { stdio: "inherit" });
