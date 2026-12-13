import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { REPO_ROOT } from "./generated-inputs.mts";
import { validateNetworkxPageRank } from "./validators.mts";

const ORACLE_SCRIPT = join(REPO_ROOT, "scripts", "pagerank-oracle.py");
const BENCH_PYTHON = join(REPO_ROOT, "target", "bench", "venv", "bin", "python");

function findPythonWithNetworkx(): string | null {
  const candidates = existsSync(BENCH_PYTHON) ? [BENCH_PYTHON, "python3"] : ["python3"];
  for (const python of candidates) {
    const check = spawnSync(python, ["-c", "import networkx"], { encoding: "utf8" });
    if (check.error === undefined && check.status === 0) {
      return python;
    }
  }
  return null;
}

void test("pagerank-oracle.py decodes typed requests, maps empty personalization to None, and rejects invalid payloads", () => {
  const probe = [
    "import importlib.util, json, sys",
    "spec = importlib.util.spec_from_file_location('pagerank_oracle', sys.argv[1])",
    "mod = importlib.util.module_from_spec(spec)",
    "spec.loader.exec_module(mod)",
    "req_empty = mod.decode_request({'nodes': ['a.ts', 'b.ts'], 'edges': [['a.ts', 'b.ts', 1.0]], 'personalization': [], 'alpha': 0.85, 'max_iter': 100, 'tol': 1e-6})",
    "req_seeded = mod.decode_request({'nodes': ['a.ts', 'b.ts'], 'edges': [['a.ts', 'b.ts', 1]], 'personalization': ['a.ts'], 'alpha': 0.85, 'max_iter': 100, 'tol': 1e-6})",
    "bad_errors = []",
    "for payload in [",
    "    [],",
    "    {'nodes': ['a.ts']},",
    "    {'nodes': ['a.ts'], 'edges': [['a.ts', 'b.ts', True]], 'personalization': [], 'alpha': 0.85, 'max_iter': 100, 'tol': 1e-6},",
    "    {'nodes': ['a.ts'], 'edges': [], 'personalization': [], 'alpha': 0.85, 'max_iter': True, 'tol': 1e-6},",
    "]:",
    "    try:",
    "        mod.decode_request(payload)",
    "    except ValueError as exc:",
    "        bad_errors.append(str(exc))",
    "print(json.dumps({",
    "    'empty_pers': mod.build_personalization(req_empty),",
    "    'seeded_pers': mod.build_personalization(req_seeded),",
    "    'bad_count': len(bad_errors),",
    "}))",
  ].join("\n");

  const result = spawnSync("python3", ["-B", "-c", probe, ORACLE_SCRIPT], { encoding: "utf8" });
  assert.equal(result.error, undefined);
  assert.equal(result.status, 0, result.stderr);
  const parsed: unknown = JSON.parse(result.stdout);
  assert.deepEqual(parsed, {
    empty_pers: null,
    seeded_pers: { "a.ts": 1.0 },
    bad_count: 4,
  });

  const nxPython = findPythonWithNetworkx();
  if (nxPython !== null) {
    const emptyPersRun = spawnSync(nxPython, [ORACLE_SCRIPT], {
      input: JSON.stringify({
        nodes: ["a.ts", "b.ts"],
        edges: [["a.ts", "b.ts", 1]],
        personalization: [],
        alpha: 0.85,
        max_iter: 100,
        tol: 1e-6,
      }),
      encoding: "utf8",
    });
    assert.equal(emptyPersRun.error, undefined);
    assert.equal(emptyPersRun.status, 0, emptyPersRun.stderr);
    const out: unknown = JSON.parse(emptyPersRun.stdout);
    assert.equal(validateNetworkxPageRank(out), true);
  }
});
