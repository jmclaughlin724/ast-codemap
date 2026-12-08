//! End-to-end tests of the built `codemap` binary (Cargo's `CARGO_BIN_EXE_<name>`) against small
//! git repositories created with the git CLI. Each test owns its repository and its HOME, so the
//! index lands in a temporary cache directory and no user or system git configuration applies.

use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::mpsc,
    time::Duration,
};

use serde_json::{Value, json};
use tempfile::TempDir;

struct Fixture {
    repo: TempDir,
    home: TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        let f = Fixture {
            repo: TempDir::new().unwrap(),
            home: TempDir::new().unwrap(),
        };
        std::fs::write(f.home.path().join("empty.gitconfig"), "").unwrap();
        f.git(&["init", "-q", "-b", "main"]);
        f
    }

    /// The work tree as codemap reports it (macOS temporary directories sit behind a symlink).
    fn root(&self) -> PathBuf {
        dunce::canonicalize(self.repo.path()).unwrap()
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.repo.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn isolate<'c>(&self, cmd: &'c mut Command) -> &'c mut Command {
        cmd.current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .env("USERPROFILE", self.home.path())
            .env_remove("XDG_CACHE_HOME")
            .env_remove("CLAUDE_PROJECT_DIR")
            .env_remove("CODEX_PROJECT_DIR")
            .env_remove("CODEMAP_PROJECT_DIR")
            .env_remove("PLUGIN_ROOT")
            .env(
                "GIT_CONFIG_GLOBAL",
                self.home.path().join("empty.gitconfig"),
            )
            .env("GIT_CONFIG_NOSYSTEM", "1")
    }

    fn git(&self, args: &[&str]) {
        self.git_as("Ada", args);
    }

    fn git_as(&self, author: &str, args: &[&str]) {
        let email = format!("{}@example.com", author.to_lowercase());
        let out = self
            .isolate(&mut Command::new("git"))
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .env("GIT_AUTHOR_NAME", author)
            .env("GIT_AUTHOR_EMAIL", &email)
            .env("GIT_COMMITTER_NAME", author)
            .env("GIT_COMMITTER_EMAIL", &email)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// `codemap init`: the required `.codemap.toml` with every setting at its recommended value.
    fn init(&self) {
        let out = self.codemap(&["init"], "");
        assert!(
            out.status.success(),
            "codemap init: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn commit_all(&self, author: &str, message: &str) {
        self.git_as(author, &["add", "-A"]);
        self.git_as(author, &["commit", "-q", "-m", message]);
    }

    fn codemap(&self, args: &[&str], stdin: &str) -> Output {
        let mut child = self
            .isolate(&mut Command::new(env!("CARGO_BIN_EXE_codemap")))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = self.codemap(&all, "");
        assert!(
            out.status.success(),
            "codemap {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// Runs a hook handler and returns its stdout, which is empty or one JSON object.
    fn hook(&self, action: &str, input: &Value) -> Option<Value> {
        let out = self.codemap(&["hook", action], &input.to_string());
        assert!(
            out.status.success(),
            "hook {action}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        (!out.stdout.is_empty()).then(|| serde_json::from_slice(&out.stdout).unwrap())
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect()
}

/// A TypeScript package with a load-time cycle (a <-> b), a type-only cycle (t1 <-> t2), a
/// boundary violation (ui -> db), an unresolved import, a test, a generated file, and CODEOWNERS.
fn typescript() -> Fixture {
    let f = Fixture::new();
    f.write(
        "package.json",
        r#"{"name":"fixture","packageManager":"pnpm@9.0.0","scripts":{"test":"vitest"},"exports":{".":"./src/a.ts","./db":"./src/db/query.ts"}}"#,
    );
    f.init();
    let config = std::fs::read_to_string(f.repo.path().join(".codemap.toml")).unwrap();
    f.write(
        ".codemap.toml",
        &format!(
            "{}\n[[boundaries]]\nname = \"ui-no-db\"\nfrom = [\"src/ui/**\"]\ndeny = [\"src/db/**\"]\n",
            config.replace("boundaries = []\n", "")
        ),
    );
    f.write(".gitattributes", "src/gen/** linguist-generated\n");
    f.write(".github/CODEOWNERS", "* @org/all\n/src/db/ @org/db\n");
    f.write("src/a.ts", "import { b } from \"./b\";\nexport const a = (): number => b;\nexport function twice(): number {\n  return a() * 2;\n}\n");
    f.write("src/b.ts", "import { a } from \"./a\";\nexport const b = 1;\nexport function useA(): number {\n  return a();\n}\n");
    f.write(
        "src/t1.ts",
        "import type { T2 } from \"./t2\";\nexport type T1 = { x: T2 };\n",
    );
    f.write(
        "src/t2.ts",
        "import type { T1 } from \"./t1\";\nexport type T2 = { y?: T1 };\n",
    );
    f.write("src/ui/view.ts", "import { query } from \"../db/query\";\nimport { gone } from \"./missing\";\nexport const view = [query, gone];\n");
    f.write("src/db/query.ts", "export const query = 1;\n");
    f.write("src/a.test.ts", "import { a } from \"./a\";\na();\n");
    f.write("src/gen/schema.ts", "export const schema = {};\n");
    f.commit_all("Ada", "initial");
    f
}

#[test]
fn typescript_diagnostics_distinguish_load_time_cycles_boundaries_and_unresolved_imports() {
    let f = typescript();
    let d = f.json(&["diagnostics"]);
    assert_eq!(
        d["import_cycles"],
        json!([["src/a.ts", "src/b.ts"]]),
        "type-only t1 <-> t2 is not a load-time cycle"
    );
    assert_eq!(
        d["boundary_violations"],
        json!([{"rule": "ui-no-db", "from": "src/ui/view.ts", "to": "src/db/query.ts", "line": 1}])
    );
    assert_eq!(
        d["unresolved_imports"],
        json!([{"path": "src/ui/view.ts", "specifier": "./missing", "line": 2}])
    );
    assert_eq!(d["codeowners_errors"], json!([]));
}

#[test]
fn file_context_reports_dependents_tests_owners_and_generated_files() {
    let f = typescript();
    let c = f.json(&["context", "src/a.ts"]);
    let dependents: Vec<&str> = c["dependents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert_eq!(dependents, ["src/a.test.ts", "src/b.ts"]);
    assert_eq!(strings(&c["tests"]), ["src/a.test.ts"]);
    assert_eq!(c["package"], "package.json");
    assert_eq!(c["generated"], false);
    assert_eq!(
        c["codeowners"],
        json!({"owners": ["@org/all"], "pattern": "*"})
    );
    assert_eq!(c["main_developer"]["name"], "Ada");

    let db = f.json(&["context", "src/db/query.ts"]);
    assert_eq!(
        db["codeowners"],
        json!({"owners": ["@org/db"], "pattern": "/src/db/"})
    );

    let generated = f.json(&["context", "src/gen/schema.ts"]);
    assert_eq!(generated["generated"], true);
    let map = f.json(&["map"]);
    assert!(
        map["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["path"] != "src/gen/schema.ts"),
        "generated files stay out of the map"
    );
}

#[test]
fn repo_map_cuts_the_first_skeleton_to_fit_a_small_budget() {
    let f = typescript();
    let mut full = f.json(&["map", "--max-chars", "1000000"]);
    let first = full["files"][0].clone();
    assert!(
        first["skeleton"].as_str().unwrap().lines().count() >= 2,
        "fixture: the top file needs a multi-line skeleton"
    );
    full["files"] = json!([]);
    let header = serde_json::to_string(&full).unwrap().len();
    // Room for the header and all but the last character of the top-ranked file.
    let budget = header + serde_json::to_string(&first).unwrap().len() - 1;
    let map = f.json(&["map", "--max-chars", &budget.to_string()]);
    let files = map["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], first["path"]);
    assert_eq!(files[0]["truncated"], true);
    assert!(
        first["skeleton"]
            .as_str()
            .unwrap()
            .starts_with(files[0]["skeleton"].as_str().unwrap())
    );
    assert!(serde_json::to_string(&map).unwrap().len() <= budget);
    assert_eq!(
        map["omitted_files"].as_u64().unwrap() + 1,
        map["indexed_files"].as_u64().unwrap()
    );
}

#[test]
fn ownership_reports_code_maat_coupling() {
    let f = typescript();
    // Five more commits that change a and b together (six shared revisions with the initial one)
    // and one by another author that changes only the database file.
    for i in 0..5 {
        f.write("src/a.ts", &format!("import {{ b }} from \"./b\";\nexport const a = (): number => b + {i};\nexport function twice(): number {{\n  return a() * 2;\n}}\n"));
        f.write("src/b.ts", &format!("import {{ a }} from \"./a\";\nexport const b = {i};\nexport function useA(): number {{\n  return a();\n}}\n"));
        f.commit_all("Ada", &format!("change {i}"));
    }
    f.write("src/db/query.ts", "export const query = 2;\n");
    f.commit_all("Bob", "db");
    let o = f.json(&["owners"]);
    assert_eq!(
        o["couplings"],
        json!([{"a": "src/a.ts", "b": "src/b.ts", "degree": 100, "shared_revisions": 6, "average_revisions": 6}])
    );
    let db = f.json(&["context", "src/db/query.ts"]);
    assert_eq!(db["revisions"], 2);
    assert_eq!(db["main_developer"]["revisions"], 1);
    assert_eq!(db["main_developer"]["total_revisions"], 2);
}

#[test]
fn project_info_reads_manifest_runner_and_scripts() {
    let f = typescript();
    let p = f.json(&["project"]);
    let m = &p["manifests"][0];
    assert_eq!(m["path"], "package.json");
    assert_eq!(m["name"], "fixture");
    assert_eq!(m["runner"], "pnpm");
    assert_eq!(m["scripts"][0]["name"], "test");
    // Subpath exports (SchemaStore `patternProperties`) parse; their keys are entry points.
    assert_eq!(m["entry_points"], json!(["exports .", "exports ./db"]));
    assert_eq!(m["error"], Value::Null);
    assert_eq!(p["git"]["branch"], "main");
}

#[test]
fn an_unreadable_manifest_is_reported_on_its_own_entry() {
    let f = typescript();
    f.write("pkg/package.json", "{ not json");
    f.commit_all("Ada", "broken manifest");
    let p = f.json(&["project"]);
    let broken = p["manifests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["path"] == "pkg/package.json")
        .unwrap();
    assert!(
        broken["error"]
            .as_str()
            .unwrap()
            .contains("parsing pkg/package.json"),
        "{broken}"
    );
    assert_eq!(p["manifests"][0]["name"], "fixture");
}

#[test]
fn init_writes_the_config_once_and_keeps_the_index_out_of_git() {
    let f = Fixture::new();
    f.init();
    let config = std::fs::read_to_string(f.repo.path().join(".codemap.toml")).unwrap();
    assert!(
        config.starts_with("#:schema ./.codemap/config.schema.json\n"),
        "{config}"
    );
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(f.repo.path().join(".codemap/config.schema.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        schema["properties"].as_object().unwrap().len(),
        7,
        "{schema}"
    );
    let again = f.codemap(&["init"], "");
    assert_eq!(again.status.code(), Some(1));
    f.json(&["index"]);
    assert!(f.repo.path().join(".codemap/index-v3.sqlite3").is_file());
    let status = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(f.repo.path())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&status.stdout),
        "?? .codemap.toml\n"
    );
}

#[test]
fn a_work_tree_without_config_is_an_error_for_the_cli_and_mcp_and_silent_for_hooks() {
    let f = Fixture::new();
    f.write("a.ts", "export const a = 1;\n");
    f.commit_all("Ada", "initial");
    let out = f.codemap(&["map"], "");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains(".codemap.toml not found; run `codemap init`")
    );
    let hook = f.hook(
        "session-start",
        &json!({"hook_event_name": "SessionStart", "session_id": "s1", "transcript_path": "/t", "cwd": f.root(), "source": "startup"}),
    );
    assert_eq!(hook, None);
    let responses = mcp_exchange(
        &f,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "cli-test", "version": "0"}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "diagnostics", "arguments": {}}}),
        ],
    );
    assert_eq!(responses[1]["result"]["isError"], true, "{}", responses[1]);
    assert!(
        responses[1]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("codemap init")
    );
}

/// The two SessionStart hooks (`session-start` and the async `history`) start together on a new
/// index. Neither may fail with SQLITE_BUSY while the other creates the schema.
#[test]
fn concurrent_session_start_hooks_share_a_new_index() {
    for _ in 0..20 {
        let f = typescript();
        let input = json!({"hook_event_name": "SessionStart", "session_id": "s1", "transcript_path": "/t", "cwd": f.root(), "source": "startup"}).to_string();
        let children: Vec<_> = ["session-start", "history"]
            .into_iter()
            .map(|action| {
                let mut child = f
                    .isolate(&mut Command::new(env!("CARGO_BIN_EXE_codemap")))
                    .args(["hook", action])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                child
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(input.as_bytes())
                    .unwrap();
                child
            })
            .collect();
        for child in children {
            let out = child.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn rust_inline_modules_place_their_file_modules_and_scope_super() {
    let f = Fixture::new();
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    f.write(
        "src/lib.rs",
        "pub mod lang {\n    pub mod js;\n}\npub mod store;\n",
    );
    f.write(
        "src/lang/js.rs",
        "use crate::store::Store;\npub fn parse(_: Store) {}\n",
    );
    f.write(
        "src/store.rs",
        "pub struct Store;\n#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
    );
    f.init();
    f.commit_all("Ada", "initial");
    let js = f.json(&["context", "src/lang/js.rs"]);
    assert_eq!(
        js["dependents"],
        json!([{"path": "src/lib.rs", "kind": "mod", "line": 2}])
    );
    assert_eq!(
        js["imports"],
        json!([{"path": "src/store.rs", "kind": "use", "line": 1}])
    );
    let lib = f.json(&["context", "src/lib.rs"]);
    let dependents: Vec<&str> = lib["dependents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert!(
        dependents.is_empty(),
        "`use super::*` in store.rs's inline tests module names store.rs: {dependents:?}"
    );
}

#[test]
fn rust_module_tree_and_use_edges() {
    let f = Fixture::new();
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    f.write("src/lib.rs", "mod util;\npub use util::helper;\n");
    f.write("src/util.rs", "pub fn helper() {}\nfn private() {}\n");
    f.write(
        "src/main.rs",
        "use fixture::helper;\nfn main() {\n    helper();\n}\n",
    );
    f.init();
    f.commit_all("Ada", "initial");
    let util = f.json(&["context", "src/util.rs"]);
    let dependents: Vec<(String, String)> = util["dependents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_string(),
                d["kind"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert!(
        dependents.contains(&("src/lib.rs".into(), "mod".into())),
        "{dependents:?}"
    );
    let main = f.json(&["context", "src/main.rs"]);
    let imports: Vec<&str> = main["imports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert_eq!(imports, ["src/lib.rs"]);
    let hits = f.json(&["symbols", "helper"]);
    assert_eq!(hits["hits"][0]["path"], "src/util.rs");
    assert_eq!(hits["hits"][0]["exported"], true);
    let private = f.json(&["symbols", "private"]);
    assert_eq!(private["hits"][0]["exported"], false);
}

#[test]
fn go_exports_follow_identifier_case() {
    let f = Fixture::new();
    f.write("go.mod", "module example.com/fixture\n\ngo 1.22\n");
    f.write(
        "main.go",
        "package main\n\nfunc Exported() {}\n\nfunc local() {}\n\nfunc main() { local() }\n",
    );
    f.init();
    f.commit_all("Ada", "initial");
    let hits = f.json(&["symbols", "Exported"]);
    assert_eq!(hits["hits"][0]["exported"], true);
    let hits = f.json(&["symbols", "local"]);
    assert_eq!(hits["hits"][0]["exported"], false);
}

/// Native Python import resolution (no `ruff` required on PATH): exact line numbers,
/// `if TYPE_CHECKING:` type-only classification, external imports, and broken relative imports.
#[test]
fn python_edges_native_without_ruff() {
    let f = Fixture::new();
    f.write(
        "pyproject.toml",
        "[project]\nname = \"fixture\"\nversion = \"0.1.0\"\n\n[tool.poe.tasks]\ntest = \"pytest\"\n",
    );
    f.write("pkg/__init__.py", "");
    f.write(
        "pkg/a.py",
        "import json\nfrom pkg import b\nfrom .missing import x\n\n\ndef run():\n    return b.value\n",
    );
    f.write("pkg/b.py", "value = 1\n");
    f.write(
        "pkg/test_a.py",
        "from pkg.a import run\n\n\ndef test_run():\n    assert run() == 1\n",
    );
    f.write("pkg/models.py", "from typing import TYPE_CHECKING\n\nfrom pkg import b\n\nif TYPE_CHECKING:\n    from pkg import views\n");
    f.write("pkg/views.py", "from pkg import models\n");
    f.write("pkg/left.py", "from pkg import right\n");
    f.write("pkg/right.py", "from pkg import left\n");
    f.init();
    f.commit_all("Ada", "initial");
    // Strip PATH so ruff cannot possibly be found, proving resolution is 100% native.
    let out = f
        .isolate(&mut Command::new(env!("CARGO_BIN_EXE_codemap")))
        .env("PATH", "")
        .args(["--json", "diagnostics"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let d: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(d["index_notes"], json!([]));
    assert_eq!(d["import_cycles"], json!([["pkg/left.py", "pkg/right.py"]]));
    assert_eq!(
        d["unresolved_imports"],
        json!([{"path": "pkg/a.py", "specifier": ".missing", "line": 3}])
    );

    let a = f.json(&["context", "pkg/a.py"]);
    assert_eq!(strings(&a["external_imports"]), ["json"]);
    assert_eq!(
        a["imports"],
        json!([{"path": "pkg/b.py", "kind": "python", "line": 2}])
    );

    let b = f.json(&["context", "pkg/b.py"]);
    let dependents: Vec<&str> = b["dependents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert!(dependents.contains(&"pkg/a.py"), "{dependents:?}");
    assert_eq!(strings(&b["tests"]), ["pkg/test_a.py"]);

    let views = f.json(&["context", "pkg/views.py"]);
    assert_eq!(
        views["dependents"],
        json!([{"path": "pkg/models.py", "kind": "python_type", "line": 6}])
    );

    let proj = f.json(&["project"]);
    assert_eq!(proj["manifests"][0]["scripts"][0]["name"], "test");
}

#[test]
fn go_imports_cycles_boundaries_tests_and_manifest_metadata() {
    let f = Fixture::new();
    f.write("go.mod", "module example.com/app\n\ngo 1.23\n");
    f.write(
        "cmd/app/main.go",
        "package main\n\nimport (\n\t\"fmt\"\n\t\"example.com/app/internal/auth\"\n\t\"example.com/app/internal/missing\"\n)\n\nfunc main() { fmt.Println(auth.Check()) }\n",
    );
    f.write(
        "internal/auth/token.go",
        "package auth\n\nimport \"example.com/app/internal/db\"\n\nfunc Check() bool { return db.Ok() }\n",
    );
    f.write(
        "internal/auth/token_test.go",
        "package auth\n\nimport \"testing\"\n\nfunc TestCheck(t *testing.T) { Check() }\n",
    );
    f.write(
        "internal/db/db.go",
        "package db\n\nfunc Ok() bool { return true }\n",
    );
    f.init();
    let cfg = std::fs::read_to_string(f.repo.path().join(".codemap.toml")).unwrap();
    f.write(
        ".codemap.toml",
        &format!(
            "{}\n[[boundaries]]\nname = \"auth-no-db\"\nfrom = [\"internal/auth/**\"]\ndeny = [\"internal/db/**\"]\n",
            cfg.replace("boundaries = []\n", "")
        ),
    );
    f.commit_all("Ada", "initial");

    let d = f.json(&["diagnostics"]);
    assert_eq!(
        d["boundary_violations"],
        json!([{"rule": "auth-no-db", "from": "internal/auth/token.go", "to": "internal/db/db.go", "line": 3}])
    );
    assert_eq!(
        d["unresolved_imports"],
        json!([{"path": "cmd/app/main.go", "specifier": "example.com/app/internal/missing", "line": 6}])
    );

    let imp = f.json(&["impact", "internal/db/db.go"]);
    assert!(
        strings(&imp["tests"]).contains(&"internal/auth/token_test.go".to_string()),
        "{imp}"
    );
    let proj = f.json(&["project"]);
    assert_eq!(proj["manifests"][0]["name"], "example.com/app");
    assert_eq!(
        proj["manifests"][0]["entry_points"],
        json!(["main: cmd/app"])
    );
}

#[test]
fn incremental_js_sync_and_mcp_stay_accurate_on_file_create_and_delete() {
    let f = Fixture::new();
    f.write("a.ts", "import { b } from './b';\nexport const a = b;\n");
    f.write("x.ts", "import { c } from './c';\nexport const x = c;\n");
    f.write("c.ts", "export const c = 1;\n");
    f.init();
    f.commit_all("Ada", "t0");

    let d0 = f.json(&["diagnostics"]);
    assert_eq!(
        d0["unresolved_imports"],
        json!([{"path": "a.ts", "specifier": "./b", "line": 1}])
    );

    // Create b.ts and delete c.ts without touching a.ts or x.ts.
    f.write("b.ts", "export const b = 2;\n");
    std::fs::remove_file(f.repo.path().join("c.ts")).unwrap();

    let d1 = f.json(&["diagnostics"]);
    assert_eq!(
        d1["unresolved_imports"],
        json!([{"path": "x.ts", "specifier": "./c", "line": 1}])
    );
    let b = f.json(&["context", "b.ts"]);
    assert_eq!(b["dependents"][0]["path"], "a.ts");
    let x = f.json(&["context", "x.ts"]);
    assert_eq!(x["imports"], json!([]));
    assert_eq!(
        x["unresolved_imports"],
        json!([{"path": "x.ts", "specifier": "./c", "line": 1}])
    );
}

#[test]
fn init_local_mode_and_partial_config_and_graceful_malformed_config_hooks() {
    let f = Fixture::new();
    f.write("a.ts", "export const a = 1;\n");
    f.commit_all("Ada", "initial");

    // Local gitignored config works without touching git status.
    let init_local = f.codemap(&["init", "--local"], "");
    assert!(init_local.status.success());
    assert!(f.repo.path().join(".codemap/config.toml").is_file());
    let status = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(f.repo.path())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&status.stdout), "");

    // Empty / partial config defaults omitted keys cleanly.
    f.write(".codemap/config.toml", "exclude = []\n");
    let map = f.json(&["map"]);
    assert_eq!(map["indexed_files"], 1);

    // Malformed config does not crash hooks with exit code 1; SessionStart surfaces the error.
    f.write(".codemap.toml", "not valid toml ===\n");
    let start = f
        .hook(
            "session-start",
            &json!({"hook_event_name": "SessionStart", "session_id": "s1", "transcript_path": "/t", "cwd": f.root(), "source": "startup"}),
        )
        .unwrap();
    assert!(
        start["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("configuration error")
    );
    let pre = f.hook(
        "pre-edit",
        &json!({"hook_event_name": "PreToolUse", "session_id": "s1", "transcript_path": "/t", "cwd": f.root(), "tool_name": "Edit",
                "tool_use_id": "u1", "tool_input": {"file_path": f.root().join("a.ts"), "old_string": "1", "new_string": "2"}}),
    );
    assert_eq!(pre, None);
}

#[test]
fn logical_coupling_includes_non_code_files_and_rename_preserves_history() {
    let f = Fixture::new();
    f.write("src/store.ts", "export const v = 0;\n");
    f.write("src/schema.sql", "-- v0\n");
    f.init();
    f.commit_all("Ada", "init");
    for i in 1..6 {
        f.write("src/store.ts", &format!("export const v = {i};\n"));
        f.write("src/schema.sql", &format!("-- v{i}\n"));
        f.commit_all("Ada", &format!("rev {i}"));
    }
    // Pure `git mv` by Bob must preserve Ada's 6 revisions and schema.sql coupling without
    // crowning Bob as main developer.
    f.git_as("Bob", &["mv", "src/store.ts", "src/db_store.ts"]);
    f.git_as("Bob", &["commit", "-q", "-m", "rename store"]);

    let ctx = f.json(&["context", "src/db_store.ts"]);
    assert_eq!(ctx["revisions"], 6);
    assert_eq!(ctx["main_developer"]["name"], "Ada");
    assert_eq!(ctx["main_developer"]["ownership"], 100);
    assert_eq!(ctx["co_changes"][0]["path"], "src/schema.sql");
    assert_eq!(ctx["co_changes"][0]["degree"], 100);
}

#[test]
fn rust_mod_edges_do_not_inflate_impact_and_inline_tests_are_reported() {
    let f = Fixture::new();
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    f.write(
        "src/lib.rs",
        "pub struct RootErr;\npub mod leaf;\npub mod caller;\n",
    );
    f.write(
        "src/leaf.rs",
        "pub fn leaf() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn ok() { super::leaf(); }\n}\n",
    );
    f.write(
        "src/caller.rs",
        "use crate::RootErr;\npub fn make() -> RootErr { RootErr }\n",
    );
    f.init();
    f.commit_all("Ada", "initial");

    let imp = f.json(&["impact", "src/leaf.rs"]);
    assert_eq!(
        imp["dependents"],
        json!([]),
        "`mod leaf;` in lib.rs must not pull caller.rs into leaf.rs impact: {imp}"
    );
    assert_eq!(strings(&imp["tests"]), ["src/leaf.rs"]);
}

#[test]
fn multi_dot_same_stem_tests_do_not_cross_match_siblings() {
    let f = Fixture::new();
    f.write("src/auth.service.ts", "export const svc = 1;\n");
    f.write("src/auth.service.spec.ts", "export const t1 = 1;\n");
    f.write("src/auth.controller.spec.ts", "export const t2 = 1;\n");
    f.init();
    f.commit_all("Ada", "initial");

    let c = f.json(&["context", "src/auth.service.ts"]);
    assert_eq!(strings(&c["tests"]), ["src/auth.service.spec.ts"]);
}

#[test]
fn sql_indexing_cross_language_embeds_and_non_code_ownership_context_hooks() {
    let f = Fixture::new();
    f.write(
        "Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    f.write("go.mod", "module example.com/app\n\ngo 1.23\n");
    f.write(
        "package.json",
        r#"{"name":"web","scripts":{"test":"vitest"}}"#,
    );
    f.write("package-lock.json", r#"{"lockfileVersion":3}"#);
    // Test GitHub CODEOWNERS last-match-wins across parent directory after narrower rule.
    f.write(
        ".github/CODEOWNERS",
        "* @org/all\nglossary.md @org/docs\n/docs/ @org/domain-owners\n/db/ @org/data\n",
    );
    f.write(
        "db/001_users.sql",
        "CREATE TABLE users (\n  id INTEGER PRIMARY KEY,\n  email TEXT NOT NULL\n);\n",
    );
    f.write(
        "db/002_active.sql",
        "CREATE VIEW active_users AS SELECT id, email FROM users;\n",
    );
    f.write("db/all.sql", "\\ir ./001_users.sql\n\\ir ./missing.sql\n");
    f.write(
        "src/lib.rs",
        "pub const SCHEMA: &str = include_str!(\"../db/001_users.sql\");\npub fn q() { let _ = sqlx::query_file!(\"db/002_active.sql\"); }\n",
    );
    f.write(
        "tests/db_test.rs",
        "use app::SCHEMA;\n#[test]\nfn has_schema() { assert!(!SCHEMA.is_empty()); }\n",
    );
    f.write("store/queries/q.sql", "SELECT * FROM users;\n");
    f.write(
        "store/embed.go",
        "package store\n\nimport _ \"embed\"\n\n//go:embed queries/*.sql\nvar Queries string\n",
    );
    f.write("web/config.json", r#"{"api":"v1"}"#);
    f.write(
        "web/app.ts",
        "import cfg from \"./config.json\";\nexport const api = cfg.api;\n",
    );
    f.write(
        "web/app.test.ts",
        "import { api } from \"./app\";\nexport const ok = api;\n",
    );
    f.write("docs/glossary.md", "# Glossary\n\nTerms.\n");
    f.write("tmp.log", "v0\n");
    f.init();
    f.commit_all("Ada", "initial");

    // Co-change tmp.log and docs/glossary.md 5 times, then add tmp.log to .gitignore:
    // gitignored tmp.log must disappear from couplings and co_changes.
    for i in 1..6 {
        f.write("docs/glossary.md", &format!("# Glossary v{i}\n"));
        f.write("tmp.log", &format!("v{i}\n"));
        f.commit_all("Ada", &format!("gloss {i}"));
    }
    f.write(".gitignore", "tmp.log\n");
    f.commit_all("Ada", "ignore tmp.log");

    // 1. SQL symbols & map ranking.
    let users_sym = f.json(&["symbols", "users"]);
    assert!(
        users_sym["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["path"] == "db/001_users.sql" && h["kind"] == "table"),
        "{users_sym}"
    );
    let view_sym = f.json(&["symbols", "active_users"]);
    assert!(
        view_sym["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["path"] == "db/002_active.sql" && h["kind"] == "view"),
        "{view_sym}"
    );
    let map = f.json(&["map", "--focus", "db"]);
    let db_files: Vec<&str> = map["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["path"].as_str().unwrap())
        .filter(|p| p.starts_with("db/"))
        .collect();
    assert_eq!(db_files[0], "db/001_users.sql", "{db_files:?}");
    let schema_skel = map["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["path"] == "db/001_users.sql")
        .unwrap()["skeleton"]
        .as_str()
        .unwrap();
    assert!(schema_skel.contains("email TEXT NOT NULL"), "{schema_skel}");

    // 2. Diagnostics reports missing \ir include and zero false unresolved imports for JSON/SQL.
    let diag = f.json(&["diagnostics"]);
    assert_eq!(
        diag["unresolved_imports"],
        json!([{"path": "db/all.sql", "specifier": "./missing.sql", "line": 2}]),
        "{diag}"
    );

    // 3. Non-code glossary context, CODEOWNERS ancestor precedence, and gitignored exclusion.
    let gloss = f.json(&["context", "docs/glossary.md"]);
    assert_eq!(gloss["lang"], Value::Null);
    assert_eq!(
        gloss["codeowners"],
        json!({"owners": ["@org/domain-owners"], "pattern": "/docs/"})
    );
    assert_eq!(gloss["main_developer"]["name"], "Ada");
    assert!(
        gloss["co_changes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["path"] != "tmp.log"),
        "gitignored tmp.log must not leak into co_changes: {gloss}"
    );

    // 4. `ownership` covers non-code docs, SQL, and marks lockfiles as generated by default.
    let owners_docs = f.json(&["owners", "docs"]);
    assert!(
        owners_docs["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| {
                entry["path"] == "docs/glossary.md"
                    && entry["codeowners"]["owners"] == json!(["@org/domain-owners"])
            }),
        "{owners_docs}"
    );
    let lock = f.json(&["context", "package-lock.json"]);
    assert_eq!(lock["generated"], true);

    // 5. Blast radius propagates from SQL -> SQL views/includes, Rust include_str!/sqlx + tests,
    //    Go //go:embed, and from JSON -> TS + TS tests.
    let sql_imp = f.json(&["impact", "db/001_users.sql"]);
    let sql_deps: Vec<&str> = sql_imp["dependents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    for expected in [
        "db/002_active.sql",
        "db/all.sql",
        "src/lib.rs",
        "store/queries/q.sql",
        "store/embed.go",
        "tests/db_test.rs",
    ] {
        assert!(
            sql_deps.contains(&expected),
            "missing {expected} in {sql_deps:?}"
        );
    }
    assert!(
        strings(&sql_imp["tests"]).contains(&"tests/db_test.rs".to_string()),
        "{sql_imp}"
    );

    let json_imp = f.json(&["impact", "web/config.json"]);
    let json_deps: Vec<&str> = json_imp["dependents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert!(json_deps.contains(&"web/app.ts"), "{json_deps:?}");
    assert!(
        strings(&json_imp["tests"]).contains(&"web/app.test.ts".to_string()),
        "{json_imp}"
    );

    // 6. Project info reports both `sql` language count and `other_files`.
    let proj = f.json(&["project"]);
    assert_eq!(proj["languages"]["sql"], 4, "{proj}");
    assert!(proj["other_files"].as_i64().unwrap() >= 3, "{proj}");

    // 7. PreEdit hook fires on both non-code glossary and SQL schema files.
    let root = f.root();
    let pre_gloss = f
        .hook(
            "pre-edit",
            &json!({"hook_event_name": "PreToolUse", "session_id": "s-noncode", "transcript_path": "/t", "cwd": root, "tool_name": "Edit",
                    "tool_use_id": "u1", "tool_input": {"file_path": root.join("docs/glossary.md"), "old_string": "a", "new_string": "b"}}),
        )
        .unwrap();
    assert!(
        pre_gloss["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("@org/domain-owners"),
        "{pre_gloss}"
    );
    let pre_sql = f
        .hook(
            "pre-edit",
            &json!({"hook_event_name": "PreToolUse", "session_id": "s-noncode", "transcript_path": "/t", "cwd": root, "tool_name": "Edit",
                    "tool_use_id": "u2", "tool_input": {"file_path": root.join("db/001_users.sql"), "old_string": "a", "new_string": "b"}}),
        )
        .unwrap();
    let sql_ctx = pre_sql["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(sql_ctx.contains("@org/data"), "{sql_ctx}");
    assert!(sql_ctx.contains("src/lib.rs"), "{sql_ctx}");
}

#[test]
fn unparsed_tree_sitter_files_are_reported_while_empty_files_stay_parsed() {
    let f = Fixture::new();
    f.write("pkg/__init__.py", "");
    f.write("bad.rs", "pub fn (((\n");
    f.write("bad.py", "def (((\n");
    f.write("bad.go", "package p\nfunc (((\n");
    f.init();
    f.commit_all("Ada", "initial");

    let d = f.json(&["diagnostics"]);
    assert_eq!(
        d["unparsed_files"],
        json!([
            {"path": "bad.go", "reason": "syntax error"},
            {"path": "bad.py", "reason": "syntax error"},
            {"path": "bad.rs", "reason": "syntax error"}
        ]),
        "{d}"
    );
}

#[test]
fn unparsed_files_are_reported_in_diagnostics() {
    let f = Fixture::new();
    f.write("good.ts", "export const ok = 1;\n");
    f.write("bad.ts", "export function (((\n");
    f.init();
    f.commit_all("Ada", "initial");

    let d = f.json(&["diagnostics"]);
    assert_eq!(
        d["unparsed_files"],
        json!([{"path": "bad.ts", "reason": "syntax error"}])
    );
    let m = f.json(&["map"]);
    assert_eq!(m["unparsed_files"], 1);
}

#[test]
fn session_start_hook_describes_the_repo_and_watches_its_configuration() {
    let f = typescript();
    let root = f.root();
    let out = f
        .hook("session-start", &json!({"hook_event_name": "SessionStart", "session_id": "s1", "transcript_path": "/t", "cwd": root, "source": "startup"}))
        .unwrap();
    let s = &out["hookSpecificOutput"];
    assert_eq!(s["hookEventName"], "SessionStart");
    let context = s["additionalContext"].as_str().unwrap();
    assert!(context.chars().count() <= 10_000);
    assert!(
        context.contains("codemap indexed 8 source files"),
        "{context}"
    );
    assert!(
        context
            .contains("Import cycles: 1. Boundary violations: 1. Unresolved relative imports: 1."),
        "{context}"
    );
    let watch: Vec<String> = strings(&s["watchPaths"])
        .into_iter()
        .map(|w| w.replace('\\', "/"))
        .collect();
    for rel in [
        ".git/HEAD",
        ".codemap.toml",
        ".github/CODEOWNERS",
        ".gitattributes",
        "package.json",
    ] {
        let expected = root.join(rel).display().to_string().replace('\\', "/");
        assert!(watch.contains(&expected), "{rel} not in {watch:?}");
    }
}

#[test]
fn pre_edit_hook_notes_each_file_once_per_session() {
    let f = typescript();
    let root = f.root();
    // In a session the SessionStart hooks build the index and history before any edit.
    f.json(&["index"]);
    let input = |session: &str| {
        json!({"hook_event_name": "PreToolUse", "session_id": session, "transcript_path": "/t", "cwd": root, "tool_name": "Edit",
               "tool_use_id": "u1", "tool_input": {"file_path": root.join("src/a.ts"), "old_string": "a", "new_string": "b"}})
    };
    let first = f.hook("pre-edit", &input("s1")).unwrap();
    assert_eq!(first["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    let context = first["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        context.starts_with("codemap context for src/a.ts:"),
        "{context}"
    );
    assert!(
        context.contains("tests that depend on it: src/a.test.ts"),
        "{context}"
    );
    assert_eq!(
        f.hook("pre-edit", &input("s1")),
        None,
        "second edit in the same session"
    );
    assert!(
        f.hook("pre-edit", &input("s2")).is_some(),
        "another session"
    );
    assert_eq!(f.hook("session-end", &json!({"hook_event_name": "SessionEnd", "session_id": "s1", "transcript_path": "/t", "cwd": root, "reason": "clear"})), None);
    assert!(
        f.hook("pre-edit", &input("s1")).is_some(),
        "after SessionEnd"
    );
}

#[test]
fn post_edit_hook_reports_only_problems_the_edit_introduced() {
    let f = typescript();
    let root = f.root();
    f.json(&["index"]);
    let input = json!({"hook_event_name": "PostToolUse", "session_id": "s1", "transcript_path": "/t", "cwd": root, "tool_name": "Write",
                       "tool_use_id": "u1", "tool_input": {"file_path": root.join("src/ui/view.ts"), "content": ""}, "tool_response": {}});
    f.write(
        "src/ui/view.ts",
        "import { query } from \"../db/query\";\nimport { gone } from \"./missing\";\nimport { n } from \"./nope\";\nexport const view = [query, gone, n];\n",
    );
    let out = f.hook("post-edit", &input).unwrap();
    assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PostToolUse");
    let context = out["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        context.contains("line 3: import \"./nope\" does not resolve"),
        "{context}"
    );
    assert!(
        !context.contains("./missing") && !context.contains("boundary"),
        "{context}"
    );
    assert_eq!(
        f.hook("post-edit", &input),
        None,
        "nothing new on a second run"
    );
}

#[test]
fn hooks_do_nothing_outside_a_git_work_tree() {
    let f = Fixture::new();
    let elsewhere = TempDir::new().unwrap();
    let out = f.hook(
        "session-start",
        &json!({"hook_event_name": "SessionStart", "session_id": "s1", "transcript_path": "/t", "cwd": elsewhere.path(), "source": "startup"}),
    );
    assert_eq!(out, None);
}

/// Sends newline-delimited JSON-RPC to `codemap mcp` (the MCP stdio transport) and returns the
/// responses in order. The exchange is bounded: on timeout the server is killed and reaped.
fn mcp_exchange(f: &Fixture, requests: &[Value]) -> Vec<Value> {
    let mut child = f
        .isolate(&mut Command::new(env!("CARGO_BIN_EXE_codemap")))
        .arg("mcp")
        .env("CLAUDE_PROJECT_DIR", f.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let requests = requests.to_vec();
    let (tx, rx) = mpsc::channel();
    let io = std::thread::spawn(move || {
        let mut responses = Vec::new();
        for request in requests {
            writeln!(stdin, "{request}").unwrap();
            stdin.flush().unwrap();
            if request.get("id").is_none() {
                continue;
            }
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            responses.push(serde_json::from_str::<Value>(&line).unwrap());
        }
        drop(stdin);
        tx.send(responses).unwrap();
    });
    let result = rx.recv_timeout(Duration::from_secs(120));
    if result.is_err() {
        child.kill().unwrap();
    }
    let status = child.wait().unwrap();
    io.join().unwrap();
    let responses = result.expect("MCP server did not answer within 120 s");
    assert!(status.success(), "codemap mcp exited with {status}");
    responses
}

#[test]
fn mcp_server_lists_read_only_tools_and_returns_structured_content() {
    let f = typescript();
    let responses = mcp_exchange(
        &f,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "cli-test", "version": "0"}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "diagnostics", "arguments": {}}}),
            json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "file_context", "arguments": {"path": "src/nowhere.ts"}}}),
        ],
    );
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "ast-codemap");
    assert!(
        responses[0]["result"]["instructions"]
            .as_str()
            .unwrap()
            .len()
            <= 4096
    );

    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "diagnostics",
            "file_context",
            "impact",
            "ownership",
            "project_info",
            "repo_map",
            "symbol_search"
        ]
    );
    for t in tools {
        assert_eq!(t["annotations"]["readOnlyHint"], true, "{}", t["name"]);
        assert_eq!(t["outputSchema"]["type"], "object", "{}", t["name"]);
    }

    let diagnostics = &responses[2]["result"];
    assert_ne!(diagnostics["isError"], true);
    assert_eq!(
        diagnostics["structuredContent"]["import_cycles"],
        json!([["src/a.ts", "src/b.ts"]])
    );
    let diag_text = diagnostics["content"][0]["text"].as_str().unwrap();
    assert!(
        diag_text.contains("import cycles:") && diag_text.contains("src/a.ts"),
        "MCP content[0].text must be compact readable text: {diag_text}"
    );
    assert!(
        diag_text.chars().count() <= 9_500,
        "MCP inline text must stay under 9500 chars"
    );
    assert!(
        responses[3]["result"]["isError"] == true,
        "{}",
        responses[3]
    );
}

#[test]
fn repo_map_focus_filters_files_and_bounds_giant_skeletons() {
    let f = Fixture::new();
    let big_types: String = (0..120)
        .map(|i| {
            format!(
                "export type BigRecord{i} = {{ fieldA: string; fieldB: number; index: {i} }};\n"
            )
        })
        .collect();
    f.write("packages/other/shared.ts", "export const shared = 1;\n");
    f.write("packages/core/src/big.ts", &big_types);
    f.write(
        "packages/core/src/mid.ts",
        "import { shared } from '../../other/shared';\nimport type { BigRecord0 } from './big';\nexport const mid = (x: BigRecord0) => [x, shared];\n",
    );
    f.write(
        "packages/core/src/leaf.ts",
        "import { mid } from './mid';\nimport type { BigRecord1 } from './big';\nexport const leaf = (x: BigRecord1) => [x, mid];\n",
    );
    f.init();
    f.commit_all("Ada", "initial");

    let map = f.json(&[
        "map",
        "--focus",
        "packages/core/src",
        "--limit",
        "3",
        "--max-chars",
        "8000",
    ]);
    let files = map["files"].as_array().unwrap();
    assert_eq!(
        files.len(),
        3,
        "all 3 in-focus files must fit despite giant big.ts skeleton: {map}"
    );
    assert!(
        files.iter().all(|m| m["path"]
            .as_str()
            .unwrap()
            .starts_with("packages/core/src/")),
        "focus must filter out packages/other/shared.ts: {map}"
    );
    let big = files
        .iter()
        .find(|m| m["path"] == "packages/core/src/big.ts")
        .unwrap();
    assert_eq!(
        big["truncated"], true,
        "giant skeleton must be fairly capped: {big}"
    );
    assert_eq!(
        big["importers"], 2,
        "MapFile must include direct importer counts: {big}"
    );
    assert_eq!(
        big["transitive_dependents"], 2,
        "MapFile must include transitive counts: {big}"
    );
}

#[test]
fn symbol_search_filters_exported_and_path_prefix_and_excludes_require_bindings() {
    let f = Fixture::new();
    f.write(
        "pkg/a/env.js",
        "const depEnv = require('./other');\nfunction privateEnv() { return depEnv; }\nfunction PublicEnv() {}\nmodule.exports = { PublicEnv };\n",
    );
    f.write("pkg/a/other.js", "module.exports = 1;\n");
    f.write(
        "pkg/b/env.ts",
        "export class BetaEnv {}\nconst localBetaEnv = 1;\n",
    );
    f.init();
    f.commit_all("Ada", "initial");

    let all = f.json(&["symbols", "Env"]);
    let names: Vec<&str> = all["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["name"].as_str().unwrap())
        .collect();
    assert!(
        !names.contains(&"depEnv"),
        "require binding must be excluded: {names:?}"
    );
    assert_eq!(all["total_hits"], 4, "{all}");

    let exp = f.json(&["symbols", "Env", "--exported-only"]);
    assert_eq!(exp["total_hits"], 2, "{exp}");
    assert!(
        exp["hits"]
            .as_array()
            .unwrap()
            .iter()
            .all(|h| h["exported"] == true)
    );

    let scoped = f.json(&[
        "symbols",
        "Env",
        "--path-prefix",
        "pkg/b",
        "--exported-only",
    ]);
    assert_eq!(scoped["total_hits"], 1, "{scoped}");
    assert_eq!(scoped["hits"][0]["name"], "BetaEnv");
}

#[test]
fn js_workspace_packages_resolve_without_node_modules_in_impact() {
    let f = Fixture::new();
    f.write(
        "packages/shared/package.json",
        r#"{"name":"@acme/shared","exports":{".":"./src/index.ts"}}"#,
    );
    f.write("packages/shared/src/index.ts", "export const token = 42;\n");
    f.write("packages/app/package.json", r#"{"name":"@acme/app"}"#);
    f.write(
        "packages/app/src/main.ts",
        "import { token } from '@acme/shared';\nexport const run = () => token;\n",
    );
    f.write(
        "packages/app/src/main.test.ts",
        "import { run } from './main';\nrun();\n",
    );
    f.init();
    f.commit_all("Ada", "initial");

    let imp = f.json(&["impact", "packages/shared/src/index.ts"]);
    assert_eq!(imp["total_dependents"], 2, "{imp}");
    assert_eq!(imp["direct_dependents"], 1, "{imp}");
    assert_eq!(imp["total_tests"], 1, "{imp}");
    assert_eq!(strings(&imp["tests"]), ["packages/app/src/main.test.ts"]);
}

#[test]
fn session_start_preserves_hubs_and_mcp_guidance_with_many_fixture_manifests() {
    let f = typescript();
    for i in 0..30 {
        f.write(
            &format!("fixtures/demo-{i:02}/package.json"),
            &format!(
                r#"{{"name":"demo-{i:02}","scripts":{{"build":"echo {i}","test":"echo {i}"}}}}"#
            ),
        );
    }
    f.commit_all("Ada", "add 30 fixture manifests");
    let root = f.root();
    let out = f
        .hook(
            "session-start",
            &json!({"hook_event_name": "SessionStart", "session_id": "s-fix", "transcript_path": "/t", "cwd": root, "source": "startup"}),
        )
        .unwrap();
    let ctx = out["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        ctx.chars().count() <= 2_400,
        "SessionStart must stay lean (<= 2400 chars), got {}: {ctx}",
        ctx.chars().count()
    );
    assert!(
        ctx.contains("Most depended-on files:"),
        "hubs must not be pushed out by fixture manifests: {ctx}"
    );
    assert!(
        ctx.contains("Import cycles: 1."),
        "diagnostics must not be pushed out: {ctx}"
    );
    assert!(
        ctx.contains("repo_map("),
        "MCP tool argument guide must be present: {ctx}"
    );
    assert!(
        ctx.contains("more manifests"),
        "omitted fixture manifests should be summarized: {ctx}"
    );
}

#[test]
fn cli_fails_outside_a_git_work_tree() {
    let f = Fixture::new();
    let elsewhere = TempDir::new().unwrap();
    let out = f.codemap(&["--root", elsewhere.path().to_str().unwrap(), "map"], "");
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("is not inside a git work tree"));
}

#[test]
fn codex_hook_adapter_matches_strict_codex_wire_format() {
    let f = typescript();
    let root = f.root();
    let run = |action: &str, payload: &Value| -> Option<Value> {
        let out = f.codemap(&["hook", "--agent", "codex", action], &payload.to_string());
        assert!(
            out.status.success(),
            "codex hook {action}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        if text.trim().is_empty() {
            None
        } else {
            Some(serde_json::from_str(&text).unwrap())
        }
    };

    let ss = run(
        "session-start",
        &json!({"hook_event_name": "SessionStart", "session_id": "thr_1", "transcript_path": null, "cwd": root, "source": "startup"}),
    )
    .unwrap();
    assert_eq!(ss["continue"], true);
    let hso = ss["hookSpecificOutput"].as_object().unwrap();
    assert_eq!(hso.get("hookEventName"), Some(&json!("SessionStart")));
    assert!(
        !hso.contains_key("watchPaths"),
        "Codex rejects unknown watchPaths field: {ss}"
    );
    assert!(
        hso["additionalContext"]
            .as_str()
            .unwrap()
            .contains("codemap indexed 8 source files")
    );

    let pre = run(
        "pre-edit",
        &json!({
            "hook_event_name": "PreToolUse",
            "session_id": "thr_1",
            "transcript_path": null,
            "cwd": root,
            "tool_name": "apply_patch",
            "tool_input": {"input": "*** Begin Patch\n*** Update File: src/db/query.ts\n@@\n*** End Patch\n"}
        }),
    )
    .unwrap();
    assert_eq!(pre["continue"], true);
    assert_eq!(pre["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    assert!(
        pre["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("src/db/query.ts")
    );

    f.write("src/a.ts", "import { missing } from './does-not-exist';\n");
    let post = run(
        "post-edit",
        &json!({
            "hook_event_name": "PostToolUse",
            "session_id": "thr_1",
            "cwd": root,
            "tool_name": "apply_patch",
            "tool_input": {"input": "*** Begin Patch\n*** Update File: src/a.ts\n*** End Patch"}
        }),
    )
    .unwrap();
    assert_eq!(post["continue"], true);
    assert_eq!(post["hookSpecificOutput"]["hookEventName"], "PostToolUse");
    assert!(
        post["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("./does-not-exist")
    );
}

#[test]
fn antigravity_hook_adapter_emits_inject_steps_and_json_noop() {
    let f = typescript();
    let root = f.root();
    let run = |action: &str, payload: &Value| -> Value {
        let out = f.codemap(
            &["hook", "--agent", "antigravity", action],
            &payload.to_string(),
        );
        assert!(
            out.status.success(),
            "antigravity hook {action}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("Antigravity hooks must always emit JSON")
    };

    let ss = run(
        "session-start",
        &json!({"conversationId": "conv-1", "workspacePaths": [root], "hookEventName": "SessionStart"}),
    );
    let msg = ss["injectSteps"][0]["systemMessage"]["systemMessage"]
        .as_str()
        .unwrap();
    assert!(msg.contains("codemap indexed 8 source files"), "{msg}");

    let post = run(
        "post-edit",
        &json!({
            "conversationId": "conv-1",
            "cwd": root,
            "hookEventName": "PostToolUse",
            "toolCall": {"id": "t1", "name": "edit_file", "args": {"Path": root.join("src/a.ts")}}
        }),
    );
    assert_eq!(post, json!({}));

    let elsewhere = TempDir::new().unwrap();
    let noop = run(
        "session-start",
        &json!({"conversationId": "conv-2", "cwd": elsewhere.path(), "hookEventName": "SessionStart"}),
    );
    assert_eq!(noop, json!({}));
}

#[test]
fn hermes_hook_adapter_deduplicates_session_context_and_reindexes() {
    let f = typescript();
    let root = f.root();
    let run = |action: &str, payload: &Value| -> Value {
        let out = f.codemap(&["hook", "--agent", "hermes", action], &payload.to_string());
        assert!(
            out.status.success(),
            "hermes hook {action}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("Hermes hooks must always emit JSON")
    };

    let payload =
        json!({"hook_event_name": "pre_llm_call", "session_id": "hermes-s1", "cwd": root});
    let first = run("session-start", &payload);
    assert!(
        first["context"]
            .as_str()
            .unwrap()
            .contains("codemap indexed 8 source files")
    );
    let second = run("session-start", &payload);
    assert_eq!(second, json!({}));

    let post = run(
        "post-edit",
        &json!({
            "hook_event_name": "post_tool_call",
            "session_id": "hermes-s1",
            "cwd": root,
            "tool_name": "write_file",
            "tool_input": {"path": "src/a.ts"}
        }),
    );
    assert_eq!(post, json!({}));
}

#[test]
fn mcp_requires_explicit_repo_when_spawned_inside_plugin_root() {
    let f = typescript();
    let root = f.root();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_codemap"));
    f.isolate(&mut cmd)
        .env("PLUGIN_ROOT", &root)
        .env_remove("CODEMAP_PROJECT_DIR")
        .env_remove("CODEX_PROJECT_DIR")
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "plugin-test", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "project_info", "arguments": {}}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "project_info", "arguments": {"repo": root}}}),
    ];
    for req in &requests {
        writeln!(stdin, "{req}").unwrap();
    }
    drop(stdin);
    let stdout = child.stdout.take().unwrap();
    let responses: Vec<Value> = BufReader::new(stdout)
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
        .collect();
    assert!(child.wait().unwrap().success());
    assert_eq!(responses[1]["result"]["isError"], true);
    assert!(
        responses[1]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("pass the workspace path in the `repo` argument"),
        "{}",
        responses[1]
    );
    assert_ne!(responses[2]["result"]["isError"], true, "{}", responses[2]);
}

/// The reference pages' generated inputs in `docs/_generated/`: the `.codemap.toml` JSON Schema,
/// each MCP tool's input and output schemas from `tools/list`, and the CLI reference from the
/// clap definition (clap-markdown). Fails when they are stale; `CODEMAP_UPDATE_DOCS=1 cargo test
/// --test cli docs_reference` rewrites them.
/// A generated reference file and the text it must hold.
struct Generated {
    path: PathBuf,
    text: String,
}

#[test]
fn docs_reference_is_current() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/_generated");
    let mut expected: Vec<Generated> = Vec::new();
    let f = Fixture::new();
    f.init();
    let schema =
        std::fs::read_to_string(f.repo.path().join(".codemap/config.schema.json")).unwrap();
    expected.push(Generated {
        path: dir.join("config.schema.json"),
        text: schema + "\n",
    });
    let responses = mcp_exchange(
        &f,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "docs", "version": "0"}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        ],
    );
    let pretty = |v: &Value| serde_json::to_string_pretty(v).unwrap() + "\n";
    for tool in responses[1]["result"]["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        let tools = dir.join("tools");
        expected.push(Generated {
            path: tools.join(format!("{name}.input.schema.json")),
            text: pretty(&tool["inputSchema"]),
        });
        expected.push(Generated {
            path: tools.join(format!("{name}.output.schema.json")),
            text: pretty(&tool["outputSchema"]),
        });
        expected.push(Generated {
            path: tools.join(format!("_{name}.md")),
            text: tool["description"].as_str().unwrap().to_string() + "\n",
        });
    }
    let cli = clap_markdown::help_markdown_custom::<codemap::cli::Cli>(
        &clap_markdown::MarkdownOptions::new()
            .title("codemap CLI reference".to_string())
            .show_footer(false),
    )
    .replacen("# codemap CLI reference\n\n", "", 1)
    .replace("\n###### ", "\n### ");
    expected.push(Generated {
        path: dir.join("_cli.md"),
        text: cli,
    });
    let update = std::env::var_os("CODEMAP_UPDATE_DOCS").is_some();
    let mut stale = Vec::new();
    for g in &expected {
        if std::fs::read_to_string(&g.path).ok().as_deref() != Some(g.text.as_str()) {
            if update {
                std::fs::create_dir_all(g.path.parent().unwrap()).unwrap();
                std::fs::write(&g.path, &g.text).unwrap();
            } else {
                stale.push(g.path.display().to_string());
            }
        }
    }
    assert!(
        stale.is_empty(),
        "stale docs reference files (rerun with CODEMAP_UPDATE_DOCS=1): {stale:?}"
    );
}

#[test]
fn plugin_manifests_and_versions_are_consistent() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let version = env!("CARGO_PKG_VERSION");

    for required in [
        "LICENSE",
        "README.md",
        "assets/logo.svg",
        "assets/icon.png",
        ".claude-plugin/icon.png",
        "scripts/codemap",
        "scripts/codemap.cmd",
        "scripts/codemap.ps1",
        "skills/ast-codemap/SKILL.md",
    ] {
        assert!(
            root.join(required).is_file(),
            "missing required file {required}"
        );
    }

    for icon in [".claude-plugin/icon.png", "assets/icon.png"] {
        let bytes = std::fs::read(root.join(icon)).unwrap();
        assert!(
            bytes.len() >= 24 && &bytes[..8] == b"\x89PNG\r\n\x1a\n",
            "{icon} must be a valid PNG"
        );
        let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
        let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
        assert_eq!(width, height, "{icon} must be square");
        assert!(
            (512..=2048).contains(&width),
            "{icon} dimensions {width}x{height} must be within 512..=2048"
        );
    }

    for versioned in [
        "plugin.json",
        "server.json",
        ".claude-plugin/plugin.json",
        ".codex-plugin/plugin.json",
        ".antigravity-plugin/plugin.json",
    ] {
        let raw = std::fs::read_to_string(root.join(versioned)).unwrap();
        let val: Value = serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("invalid JSON in {versioned}: {e}"));
        assert_eq!(
            val["version"].as_str(),
            Some(version),
            "{versioned} version must match Cargo.toml ({version})"
        );
    }

    let claude_mp: Value = serde_json::from_str(
        &std::fs::read_to_string(root.join(".claude-plugin/marketplace.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        claude_mp["plugins"][0]["version"].as_str(),
        Some(version),
        ".claude-plugin/marketplace.json plugin version must match Cargo.toml"
    );

    for json_file in [
        "mcp.json",
        ".mcp.json",
        "mcp_config.json",
        "glama.json",
        "hooks.json",
        "hooks/hooks.json",
        "hooks/codex-hooks.json",
        ".agents/plugins/marketplace.json",
    ] {
        let raw = std::fs::read_to_string(root.join(json_file)).unwrap();
        let _: Value = serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("invalid JSON in {json_file}: {e}"));
    }

    // Cargo.lock root package entry must stay synced with Cargo.toml so `--locked` succeeds in CI/release.
    let lock_raw = std::fs::read_to_string(root.join("Cargo.lock")).unwrap();
    let lock: toml::Value = toml::from_str(&lock_raw).expect("Cargo.lock must be valid TOML");
    let lock_ver = lock["package"]
        .as_array()
        .expect("Cargo.lock [[package]] array")
        .iter()
        .find(|p| p.get("name").and_then(toml::Value::as_str) == Some("ast-codemap"))
        .and_then(|p| p.get("version").and_then(toml::Value::as_str));
    assert_eq!(
        lock_ver,
        Some(version),
        "Cargo.lock ast-codemap version must match Cargo.toml ({version})"
    );

    // Astro header/footer fallback versions must match Cargo.toml.
    let expected_fallback = format!("return \"{version}\";");
    for astro in ["components/Logo.astro", "components/Footer.astro"] {
        let raw = std::fs::read_to_string(root.join(astro)).unwrap();
        assert!(
            raw.contains(&expected_fallback),
            "{astro} fallback version must contain `{expected_fallback}`"
        );
    }

    // Release changelog page must exist with valid version frontmatter and Blume SEO description length.
    let changelog_rel = format!("docs/changelog/v{}.mdx", version.replace('.', "-"));
    let changelog_raw = std::fs::read_to_string(root.join(&changelog_rel))
        .unwrap_or_else(|e| panic!("missing changelog {changelog_rel} for v{version}: {e}"));
    assert!(
        changelog_raw.contains(&format!("version: {version}")),
        "{changelog_rel} frontmatter must declare `version: {version}`"
    );
    let desc = changelog_raw
        .lines()
        .find_map(|l| l.strip_prefix("description:"))
        .map(|s| s.trim().trim_matches('"').trim_matches('\''))
        .unwrap_or_else(|| panic!("{changelog_rel} frontmatter missing description:"));
    assert!(
        (70..=155).contains(&desc.chars().count()),
        "{changelog_rel} description must be 70..=155 chars for blume audit (got {}): {desc}",
        desc.chars().count()
    );

    // Open Graph manifest and PNG cards must match Cargo.toml version and exact dimensions.
    let og_manifest_raw = std::fs::read_to_string(root.join("public/og/manifest.json"))
        .expect("missing public/og/manifest.json (run `npm run og`)");
    let og_manifest: Value = serde_json::from_str(&og_manifest_raw).unwrap();
    assert_eq!(
        og_manifest["version"].as_str(),
        Some(version),
        "public/og/manifest.json version must match Cargo.toml ({version}); re-run `npm run og`"
    );
    let cards = og_manifest["cards"]
        .as_array()
        .expect("public/og/manifest.json cards array");
    assert_eq!(cards.len(), 3, "expected 3 Open Graph cards in manifest");
    for card in cards {
        let file = card["file"].as_str().unwrap();
        let exp_w = u32::try_from(card["width"].as_u64().unwrap()).unwrap();
        let exp_h = u32::try_from(card["height"].as_u64().unwrap()).unwrap();
        let bytes = std::fs::read(root.join("public/og").join(file))
            .unwrap_or_else(|e| panic!("missing public/og/{file}: {e}"));
        assert!(
            bytes.len() >= 24 && &bytes[..8] == b"\x89PNG\r\n\x1a\n",
            "public/og/{file} must be a valid PNG"
        );
        let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
        let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
        assert_eq!(
            (width, height),
            (exp_w, exp_h),
            "public/og/{file} dimensions must be {exp_w}x{exp_h}"
        );
    }
}

fn fmt_with_commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn first_semver(s: &str) -> Option<String> {
    for raw in s.split(|c: char| !c.is_ascii_alphanumeric() && c != '.') {
        let trimmed = raw.trim_start_matches('v').trim_matches('.');
        let parts: Vec<&str> = trimmed.split('.').collect();
        if parts.len() == 3
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        {
            return Some(trimmed.to_string());
        }
    }
    None
}

#[test]
fn docs_and_diagrams_match_engine_capabilities() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let current_db = format!("index-v{}.sqlite3", codemap::store::SCHEMA_VERSION);

    for rel in [
        "README.md",
        "docs/configuration.mdx",
        "docs/how-it-works.mdx",
        "docs/benchmarks.mdx",
        "evals.yaml",
    ] {
        let raw = std::fs::read_to_string(root.join(rel)).unwrap();
        assert!(
            raw.contains(&current_db),
            "{rel} must reference current SQLite schema `{current_db}`"
        );
    }

    let mut active_files: Vec<PathBuf> = [
        "README.md",
        "blume.config.ts",
        "evals.yaml",
        "skills/ast-codemap/SKILL.md",
    ]
    .into_iter()
    .map(|p| root.join(p))
    .collect();
    for (dir, ext) in [
        ("components", "astro"),
        ("docs", "mdx"),
        ("docs/images", "svg"),
    ] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some(ext) {
                active_files.push(path);
            }
        }
    }

    for path in &active_files {
        let rel = path.strip_prefix(root).unwrap().display().to_string();
        let raw = std::fs::read_to_string(path).unwrap();
        for (idx, line) in raw.lines().enumerate() {
            let line_no = idx + 1;
            for old_ver in 1..codemap::store::SCHEMA_VERSION {
                assert!(
                    !line.contains(&format!("SQLite v{old_ver}")),
                    "{rel}:{line_no} references stale `SQLite v{old_ver}`: {line}"
                );
                let old_db = format!("index-v{old_ver}.sqlite3");
                if line.contains(&old_db) {
                    let lower = line.to_ascii_lowercase();
                    assert!(
                        line.contains(&current_db) || lower.contains("stale"),
                        "{rel}:{line_no} references stale `{old_db}` outside a cleanup note: {line}"
                    );
                }
            }
        }
    }

    // Every Lang variant in codemap::repo::Lang::ALL must appear in key docs and site metadata.
    for rel in [
        "README.md",
        "docs/index.mdx",
        "docs/how-it-works.mdx",
        "docs/usage-guide.mdx",
        "skills/ast-codemap/SKILL.md",
        "blume.config.ts",
        "components/VisualOverview.astro",
    ] {
        let raw = std::fs::read_to_string(root.join(rel)).unwrap();
        for &lang in codemap::repo::Lang::ALL {
            let name = lang.display_name();
            assert!(
                raw.contains(name),
                "{rel} is missing supported language `{name}` from codemap::repo::Lang::ALL"
            );
        }
    }

    // Benchmark JSON integrity and docs/benchmarks.mdx parity.
    let bench_raw =
        std::fs::read_to_string(root.join("docs/_generated/headless-agent-benchmarks.json"))
            .unwrap();
    let bench: Value = serde_json::from_str(&bench_raw).unwrap();
    let bench_mdx = std::fs::read_to_string(root.join("docs/benchmarks.mdx")).unwrap();

    for key in ["blast_radius", "package_map", "symbol_lookup"] {
        let tok = bench["payloads"][key]["codemap_tokens_o200k"]
            .as_u64()
            .unwrap_or(0);
        assert!(tok > 0, "payloads.{key}.codemap_tokens_o200k must be > 0");
        let formatted = fmt_with_commas(tok);
        assert!(
            bench_mdx.contains(&formatted),
            "docs/benchmarks.mdx missing payloads.{key}.codemap_tokens_o200k (`{formatted}`)"
        );
    }

    for agent_id in ["claude", "codex", "antigravity", "hermes"] {
        let ag = &bench["agents"][agent_id];
        let cli_ver = ag["cli_version"].as_str().unwrap_or_default();
        let semver = first_semver(cli_ver)
            .unwrap_or_else(|| panic!("no semver in agents.{agent_id}.cli_version: {cli_ver}"));
        assert!(
            bench_mdx.contains(&semver),
            "docs/benchmarks.mdx missing agents.{agent_id} CLI version `{semver}` (from `{cli_ver}`)"
        );
        for (task_name, task) in ag["tasks"].as_object().unwrap() {
            if task
                .get("quota_limited")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            for mode in ["default", "codemap"] {
                let run = &task[mode];
                let total = run["total_tokens"].as_u64().unwrap();
                let fresh = run["fresh_tokens"].as_u64().unwrap();
                assert!(
                    total >= fresh,
                    "agents.{agent_id}.{task_name}.{mode}: total ({total}) < fresh ({fresh})"
                );
                if let (Some(fi), Some(ci), Some(out)) = (
                    run.get("fresh_input_tokens").and_then(Value::as_u64),
                    run.get("cached_input_tokens").and_then(Value::as_u64),
                    run.get("output_tokens").and_then(Value::as_u64),
                ) {
                    assert_eq!(
                        fresh,
                        fi + out,
                        "agents.{agent_id}.{task_name}.{mode}: fresh_tokens != fresh_input + output"
                    );
                    assert_eq!(
                        total,
                        fresh + ci,
                        "agents.{agent_id}.{task_name}.{mode}: total_tokens != fresh + cached_input"
                    );
                }
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn launcher_downloads_and_verifies_prebuilt_release_archive() {
    use std::os::unix::fs::PermissionsExt;

    let target = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        other => panic!("unsupported unix test target: {other:?}"),
    };
    let version = env!("CARGO_PKG_VERSION");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));

    // Build a fake release directory with a real tar.gz archive and SHA256SUMS.
    let release_dir = TempDir::new().unwrap();
    let stage = release_dir.path().join(format!("codemap-{target}"));
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_codemap"), stage.join("codemap")).unwrap();
    let archive = format!("codemap-{target}.tar.gz");
    let tar = Command::new("tar")
        .current_dir(release_dir.path())
        .args(["-czf", &archive, &format!("codemap-{target}")])
        .output()
        .unwrap();
    assert!(
        tar.status.success(),
        "tar failed: {}",
        String::from_utf8_lossy(&tar.stderr)
    );

    let sha_out = Command::new("sh")
        .current_dir(release_dir.path())
        .args([
            "-c",
            &format!(
                "if command -v sha256sum >/dev/null 2>&1; then sha256sum '{archive}'; else shasum -a 256 '{archive}'; fi"
            ),
        ])
        .output()
        .unwrap();
    assert!(sha_out.status.success());
    let sums_path = release_dir.path().join("SHA256SUMS");
    std::fs::write(&sums_path, &sha_out.stdout).unwrap();

    // Stage an isolated plugin install with no target/ and no cargo/codemap on PATH.
    let plugin = TempDir::new().unwrap();
    let data = TempDir::new().unwrap();
    std::fs::create_dir_all(plugin.path().join("scripts")).unwrap();
    std::fs::copy(
        root.join("scripts/codemap"),
        plugin.path().join("scripts/codemap"),
    )
    .unwrap();
    std::fs::set_permissions(
        plugin.path().join("scripts/codemap"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    std::fs::copy(root.join("Cargo.toml"), plugin.path().join("Cargo.toml")).unwrap();

    let base_url = format!("file://{}", release_dir.path().display());
    let run_launcher = || {
        Command::new(plugin.path().join("scripts/codemap"))
            .arg("--version")
            .env("PATH", "/usr/bin:/bin")
            .env("PLUGIN_DATA", data.path())
            .env("CODEMAP_RELEASE_BASE_URL", &base_url)
            .env_remove("CODEMAP_NO_DOWNLOAD")
            .env_remove("CODEMAP_BUILD_FROM_SOURCE")
            .output()
            .unwrap()
    };

    let ok = run_launcher();
    assert!(
        ok.status.success(),
        "launcher download failed: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&ok.stdout).trim(),
        format!("codemap {version}")
    );
    assert!(
        data.path()
            .join(format!("bin/v{version}/codemap"))
            .is_file(),
        "launcher should cache downloaded binary under PLUGIN_DATA/bin/v{version}/codemap"
    );

    // Corrupt SHA256SUMS, wipe cached binary, and assert tampered archive is rejected.
    std::fs::remove_dir_all(data.path().join("bin")).unwrap();
    std::fs::write(&sums_path, format!("{}  {archive}\n", "0".repeat(64))).unwrap();
    let bad = run_launcher();
    assert!(
        !bad.status.success(),
        "launcher must reject archive with mismatched SHA-256"
    );
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("SHA-256 verification failed"),
        "expected SHA-256 error on stderr, got: {}",
        String::from_utf8_lossy(&bad.stderr)
    );
}
