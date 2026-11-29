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
        f.git(&["init", "-q", "-b", "main"]);
        f
    }

    /// The work tree as codemap reports it (macOS temporary directories sit behind a symlink).
    fn root(&self) -> PathBuf {
        self.repo.path().canonicalize().unwrap()
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.repo.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn isolate<'c>(&self, cmd: &'c mut Command) -> &'c mut Command {
        cmd.current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .env_remove("XDG_CACHE_HOME")
            .env_remove("CLAUDE_PROJECT_DIR")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
    }

    fn git(&self, args: &[&str]) {
        self.git_as("Ada", args);
    }

    fn git_as(&self, author: &str, args: &[&str]) {
        let email = format!("{}@example.com", author.to_lowercase());
        let out = self
            .isolate(&mut Command::new("git"))
            .args(["-c", "commit.gpgsign=false"])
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
    let budget = header + serde_json::to_string(&first).unwrap().len();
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
    assert_eq!(schema["required"].as_array().unwrap().len(), 6, "{schema}");
    let again = f.codemap(&["init"], "");
    assert_eq!(again.status.code(), Some(1));
    f.json(&["index"]);
    assert!(f.repo.path().join(".codemap/index-v1.sqlite3").is_file());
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

/// Needs `ruff` on PATH (decision 4: Python edges come from `ruff analyze graph`).
#[test]
fn python_edges_from_ruff() {
    let f = Fixture::new();
    f.write(
        "pyproject.toml",
        "[project]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    );
    f.write("pkg/__init__.py", "");
    f.write(
        "pkg/a.py",
        "from pkg import b\n\n\ndef run():\n    return b.value\n",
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
    let d = f.json(&["diagnostics"]);
    assert_eq!(d["index_notes"], json!([]), "ruff must be installed");
    let b = f.json(&["context", "pkg/b.py"]);
    let dependents: Vec<&str> = b["dependents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert!(dependents.contains(&"pkg/a.py"), "{dependents:?}");
    assert_eq!(strings(&b["tests"]), ["pkg/test_a.py"]);
    // models -> views only under `if TYPE_CHECKING:`, so models <-> views is not a load-time cycle.
    assert_eq!(d["import_cycles"], json!([["pkg/left.py", "pkg/right.py"]]));
    let views = f.json(&["context", "pkg/views.py"]);
    assert_eq!(
        views["dependents"],
        json!([{"path": "pkg/models.py", "kind": "python_type", "line": 0}])
    );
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
    let watch = strings(&s["watchPaths"]);
    for rel in [
        ".git/HEAD",
        ".codemap.toml",
        ".github/CODEOWNERS",
        ".gitattributes",
        "package.json",
    ] {
        assert!(
            watch.contains(&root.join(rel).display().to_string()),
            "{rel} not in {watch:?}"
        );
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
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "codemap");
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
    assert!(
        responses[3]["result"]["isError"] == true,
        "{}",
        responses[3]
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
    );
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
