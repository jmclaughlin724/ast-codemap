import { readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";

const ROW_ID_COLUMNS = new Set(["id", "file_id", "src"]);
const CHECKOUT_TIME_COLUMNS = new Set(["mtime_ns"]);
const SESSION_TABLES = new Set(["hook_seen", "sqlite_sequence"]);
const FULL_TEXT_PREFIX = "symbols_fts";
const CACHE_KEY_SUFFIX = "_fingerprint";

export function indexFile(root: string): string {
  const folder = join(root, ".codemap");
  const [newest] = readdirSync(folder)
    .filter((name) => name.startsWith("index-v") && name.endsWith(".sqlite3"))
    .map((name) => join(folder, name))
    .toSorted((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs);
  if (newest === undefined) {
    throw new Error(`${folder} holds no index-v*.sqlite3`);
  }
  return newest;
}

function portable(value: unknown, root: string): unknown {
  if (value instanceof Uint8Array) {
    return Buffer.from(value).toString("hex");
  }
  if (typeof value === "string") {
    return value.replaceAll(root, "<root>");
  }
  return value;
}

export function snapshot(root: string): Set<string> {
  const db = new DatabaseSync(indexFile(root), { readOnly: true });
  try {
    const rows = new Set<string>();
    const occurrences = new Map<string, number>();
    const tables = db
      .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
      .all()
      .map((row) => String(row["name"]))
      .filter((name) => !SESSION_TABLES.has(name) && !name.startsWith(FULL_TEXT_PREFIX));
    for (const table of tables) {
      const columns = db
        .prepare("SELECT name FROM pragma_table_info(?)")
        .all(table)
        .map((row) => String(row["name"]));
      const fileKey = columns.find((column) => column === "file_id" || column === "src");
      const kept = columns.filter(
        (column) => !ROW_ID_COLUMNS.has(column) && !CHECKOUT_TIME_COLUMNS.has(column),
      );
      const select = [
        ...(fileKey === undefined ? [] : ["f.path AS file_path"]),
        ...kept.map((column) => `t.${column}`),
      ].join(", ");
      const fileJoin = fileKey === undefined ? "" : ` JOIN files f ON f.id = t.${fileKey}`;
      for (const row of db.prepare(`SELECT ${select} FROM ${table} t${fileJoin}`).all()) {
        if (table === "meta" && String(row["key"]).endsWith(CACHE_KEY_SUFFIX)) {
          continue;
        }
        const key = `${table} ${JSON.stringify(
          Object.entries(row).map(([column, value]) => [column, portable(value, root)]),
        )}`;
        const seen = (occurrences.get(key) ?? 0) + 1;
        occurrences.set(key, seen);
        rows.add(seen === 1 ? key : `${key} #${String(seen)}`);
      }
    }
    return rows;
  } finally {
    db.close();
  }
}

export interface IndexedGraphSnapshot {
  unparsed: Map<string, string>;
  edgesBySource: Map<string, Set<string>>;
}

export function indexedGraph(root: string): IndexedGraphSnapshot {
  const db = new DatabaseSync(indexFile(root), { readOnly: true });
  try {
    const unparsed = new Map<string, string>();
    for (const row of db
      .prepare("SELECT path, unparsed_reason FROM files WHERE parsed = 0")
      .all()) {
      const path = row["path"];
      const reason = row["unparsed_reason"];
      if (typeof path === "string") {
        unparsed.set(path, typeof reason === "string" ? reason : "unknown");
      }
    }
    const edgesBySource = new Map<string, Set<string>>();
    for (const row of db
      .prepare(
        "SELECT s.path AS src, i.target AS target FROM imports i JOIN files s ON s.id = i.src JOIN files t ON t.path = i.target",
      )
      .all()) {
      const src = row["src"];
      const target = row["target"];
      if (typeof src === "string" && typeof target === "string") {
        const targets = edgesBySource.get(src) ?? new Set<string>();
        targets.add(target);
        edgesBySource.set(src, targets);
      }
    }
    return { unparsed, edgesBySource };
  } finally {
    db.close();
  }
}
