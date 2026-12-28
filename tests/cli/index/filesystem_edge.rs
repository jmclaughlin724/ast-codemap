use crate::support::Fixture;
use crate::support::IndexOutput;
use crate::support::imports_of;
use crate::support::two_commits_of_src_and_docs;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::claude_code_hooks::PostToolUseHookInput;
use codemap::render::Diagnostics;
use codemap::render::FileContext;
use codemap::render::ProjectInfo;
use codemap::render::RepoMap;
use codemap::render::SymbolHits;
use codemap::render::UnparsedFile;
use std::path::Path;
use std::process::Command;

#[test]
fn non_git_work_tree_indexes_checks_and_reports_empty_git_state() -> Result<()> {
    let f = Fixture::new()?;
    std::fs::remove_dir_all(f.repo.path().join(".git"))?;
    f.write(".gitignore", "src/ignored.ts\n")?;
    f.write("src/ignored.ts", "export const ignored = 1;\n")?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.init()?;
    let index: serde_json::Value = f.json(&["index"])?;
    if index["index"]["files"] != 1 || index["history"]["commits"] != 0 {
        bail!("unexpected non-git index: {index:?}");
    }
    let project: serde_json::Value = f.json(&["project"])?;
    if project["git"]["branch"] != serde_json::Value::Null
        || project["git"]["head"] != serde_json::Value::Null
        || project["git"]["changed_files"] != serde_json::json!([])
    {
        bail!("unexpected non-git project state: {project}");
    }
    f.write(
        "src/a.ts",
        "import { missing } from './missing';\nexport const a = missing;\n",
    )?;
    let check = f.codemap(&["check", "--json", "src/a.ts"], "")?;
    if check.status.success()
        || !String::from_utf8_lossy(&check.stdout).contains("codemap/unresolved-import")
    {
        bail!("non-git check missed unresolved import: {check:?}");
    }
    let diagnostics: serde_json::Value = f.json(&["diagnostics"])?;
    if diagnostics["unresolved_imports"][0]["specifier"] != "./missing" {
        bail!("non-git diagnostics missed unresolved import: {diagnostics}");
    }
    Ok(())
}

#[test]
fn unparsed_tree_sitter_files_are_reported_while_empty_files_stay_parsed() -> Result<()> {
    let f = Fixture::new()?;
    f.write("pkg/__init__.py", "")?;
    f.write("bad.rs", "pub fn (((\n")?;
    f.write("bad.py", "def (((\n")?;
    f.write("bad.go", "package p\nfunc (((\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if d.unparsed_files
        != vec![
            UnparsedFile {
                path: "bad.go".to_string(),
                reason: "syntax error".to_string(),
            },
            UnparsedFile {
                path: "bad.py".to_string(),
                reason: "syntax error".to_string(),
            },
            UnparsedFile {
                path: "bad.rs".to_string(),
                reason: "syntax error".to_string(),
            },
        ]
    {
        bail!("unexpected unparsed_files: {:?}", d.unparsed_files);
    }
    Ok(())
}

#[test]
fn unparsed_files_are_reported_in_diagnostics() -> Result<()> {
    let f = Fixture::new()?;
    f.write("good.ts", "export const ok = 1;\n")?;
    f.write("bad.ts", "export function (((\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if d.unparsed_files
        != vec![UnparsedFile {
            path: "bad.ts".to_string(),
            reason: "syntax error".to_string(),
        }]
    {
        bail!("unexpected unparsed_files: {:?}", d.unparsed_files);
    }
    let m: RepoMap = f.json(&["map"])?;
    if m.unparsed_files != 1 {
        bail!("expected 1 unparsed file in map, got {}", m.unparsed_files);
    }
    Ok(())
}

#[test]
fn hidden_files_are_indexed_and_git_internals_are_not() -> Result<()> {
    let f = Fixture::new()?;
    f.write(".github/workflows/ci.yml", "on: push\n")?;
    f.write(".oxlintrc.json", "{}\n")?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    for path in [".github/workflows/ci.yml", ".oxlintrc.json"] {
        let ctx: FileContext = f.json(&["context", path])?;
        if ctx.path != path || ctx.lang.is_some() {
            bail!("{path} must be indexed as a non-AST file: {ctx:?}");
        }
    }
    let listed = f
        .isolate(&mut Command::new("git"))
        .args(["ls-files", "--cached", "--others", "--exclude-standard"])
        .output()?;
    if !listed.status.success() {
        bail!("git ls-files: {}", String::from_utf8_lossy(&listed.stderr));
    }
    let git_files = String::from_utf8(listed.stdout)?.lines().count();
    let out = f.codemap(&["--json", "index"], "")?;
    if !out.status.success() {
        bail!("codemap index: {}", String::from_utf8_lossy(&out.stderr));
    }
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let tracked = report["index"]["tracked_files"]
        .as_u64()
        .ok_or_else(|| anyhow!("no index.tracked_files in {report}"))?;
    if usize::try_from(tracked)? != git_files {
        bail!("the index tracks {tracked} files, git lists {git_files}");
    }
    Ok(())
}

#[test]
fn paths_that_are_not_utf8_are_rejected_before_indexing() -> Result<()> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let invalid = std::path::Path::new(OsStr::from_bytes(b"src/bad\xff.ts"));
    if codemap::repo::rel_string(invalid).is_some()
        || codemap::repo::rel_string(std::path::Path::new("src/good.ts")).as_deref()
            != Some("src/good.ts")
    {
        bail!("unexpected UTF-8 path handling");
    }
    Ok(())
}

#[test]
fn a_large_source_file_is_parsed_to_its_last_line() -> Result<()> {
    const LINES: usize = 60_000;
    let f = Fixture::new()?;
    let mut text = String::new();
    for i in 0..LINES {
        text.push_str(&format!("export const value{i} = {i};\n"));
    }
    text.push_str("export function lastSymbolInTheLargeFile() {\n  return 1;\n}\n");
    f.write("src/large.ts", &text)?;
    f.write(
        "src/use.ts",
        "import { value1 } from \"./large\";\nexport const used = value1;\n",
    )?;
    f.commit_all("Ada", "large")?;
    f.init()?;
    let _: IndexOutput = f.json(&["index"])?;
    let hits: SymbolHits = f.json(&["symbols", "lastSymbolInTheLargeFile"])?;
    let last_line = u32::try_from(LINES + 1)?;
    let found: Vec<(&str, u32)> = hits
        .hits
        .iter()
        .map(|hit| (hit.path.as_str(), hit.line))
        .collect();
    if found != [("src/large.ts", last_line)] {
        bail!("the last function must be found at src/large.ts:{last_line}, got {found:?}");
    }
    let large: FileContext = f.json(&["context", "src/large.ts"])?;
    if !large.parsed || large.direct_dependents != 1 {
        bail!(
            "src/large.ts must be parsed with one dependent, got parsed {} and {} dependents",
            large.parsed,
            large.direct_dependents
        );
    }
    Ok(())
}

#[test]
fn every_symbol_kind_variant_is_emitted_by_an_extractor() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write(
        "src/lib.rs",
        "pub struct SymStruct;\npub union SymUnion { a: u32, b: f32 }\npub enum SymEnum { A }\npub type SymType = u32;\npub trait SymTrait { fn sym_trait_m(&self) {} }\npub mod sym_mod { pub fn sym_free_fn() {} }\n#[macro_export]\nmacro_rules! sym_macro { () => {}; }\nimpl SymStruct { pub fn sym_impl_m(&self) {} }\n",
    )?;
    f.write(
        "src/app.ts",
        "export namespace SymNs { export const symV = 1; }\nexport interface SymIface { x: number }\nexport class SymClass { symRun() {} }\nexport enum SymTsEnum { X }\nexport type SymTsType = string;\nexport function symTsFn() {}\nexport const symVar = 42;\n",
    )?;
    f.write(
        "src/mod.py",
        "SYM_CONST = 1\nclass SymPyClass:\n    def sym_py_method(self):\n        pass\ndef sym_py_fn():\n    pass\n",
    )?;
    f.write("go.mod", "module example.com/demo\n\ngo 1.24\n")?;
    f.write(
        "main.go",
        "package main\ntype SymGoStruct struct{}\ntype SymGoIface interface{}\ntype SymGoAlias int\nfunc (SymGoStruct) SymGoMethod() {}\nfunc SymGoFunc() {}\n",
    )?;
    f.init()?;
    let idx = f.codemap(&["index"], "")?;
    if !idx.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&idx.stderr));
    }

    let mut emitted = std::collections::BTreeSet::new();
    for kind in <codemap::facts::SymbolKind as strum::VariantNames>::VARIANTS {
        let hits: SymbolHits = f.json(&["symbols", "sym", "--kind", kind])?;
        if !hits.hits.is_empty() {
            emitted.insert(*kind);
        }
    }
    let missing: Vec<&str> = <codemap::facts::SymbolKind as strum::VariantNames>::VARIANTS
        .iter()
        .copied()
        .filter(|kind| !emitted.contains(kind))
        .collect();
    if !missing.is_empty() {
        bail!("SymbolKind variants never emitted by any extractor: {missing:?}");
    }

    let schema_path =
        std::env::current_dir()?.join("docs/_generated/tools/symbol_search.input.schema.json");
    let schema_text = std::fs::read_to_string(&schema_path)?;
    for kind in <codemap::facts::SymbolKind as strum::VariantNames>::VARIANTS {
        let needle = format!("\"{kind}\"");
        if !schema_text.contains(&needle) {
            bail!("symbol_search.input.schema.json missing SymbolKind variant {kind}");
        }
    }
    Ok(())
}

#[test]
fn incomplete_discovery_never_publishes_a_removal() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/entry.ts", "import './provider';\n")?;
    f.write("src/provider.ts", "export const provider = 1;\n")?;
    f.init()?;
    let original: FileContext = f.json(&["context", "src/provider.ts"])?;
    assert_eq!(original.direct_dependents, 1);
    let repo = codemap::repo::Repo::require(&f.root()?)?;
    for invalid in [b"\xff\nprovider.ts\n".as_slice(), b"{broken\nprovider.ts\n"] {
        std::fs::write(repo.root.join("src/.ignore"), invalid)?;
        for args in [&["diagnostics", "--json"][..], &["index", "--full"]] {
            let output = f.codemap(args, "")?;
            let error = String::from_utf8(output.stderr)?;
            if output.status.success() || !error.contains(".ignore") {
                bail!("{args:?} accepted an incomplete ignore file: {error}");
            }
            let snapshot = codemap::store::Store::open_snapshot(&repo.db_path)?;
            let edges: i64 = snapshot.conn().query_row(
                "SELECT count(*) FROM imports i JOIN files f ON i.target = f.path WHERE f.path = 'src/provider.ts'",
                [], |r| r.get(0),
            )?;
            assert_eq!(edges, 1);
        }
    }
    f.write("src/.ignore", "provider.ts\n")?;
    let report: IndexOutput = f.json(&["index"])?;
    assert_eq!(report.index.removed, 1);
    f.write("src/.ignore", "")?;
    let restored: FileContext = f.json(&["context", "src/provider.ts"])?;
    assert_eq!(restored.direct_dependents, 1);
    std::fs::remove_file(repo.root.join("src/provider.ts"))?;
    let report: IndexOutput = f.json(&["index"])?;
    assert_eq!(report.index.removed, 1);
    Ok(())
}

fn verify_ignore_source(f: &Fixture, root: &Path, rules: &Path, source: &str) -> Result<()> {
    let path = root.join(source);
    std::fs::write(&path, "export const kept = 1;\n")?;
    f.init_in(root)?;
    let _: IndexOutput = f.json_in(root, &["index"])?;
    let db = codemap::repo::Repo::require(root)?.db_path;
    let indexed = || -> Result<bool> {
        let snapshot = codemap::store::Store::open_snapshot(&db)?;
        Ok(snapshot.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE path=?1)",
            [source],
            |row| row.get(0),
        )?)
    };
    assert!(indexed()?);
    for bytes in [b"\xff\nkept.ts\n".as_slice(), b"{invalid\nkept.ts\n"] {
        std::fs::write(rules, bytes)?;
        for args in [&["diagnostics", "--json"][..], &["index", "--full"]] {
            let output = f.codemap_in(root, args, "")?;
            if output.status.success()
                || !String::from_utf8(output.stderr)?.contains(&rules.display().to_string())
            {
                bail!(
                    "incomplete ignore source accepted or not identified: {}",
                    rules.display()
                );
            }
            assert!(indexed()?);
        }
    }
    std::fs::write(rules, "kept.ts\n")?;
    f.json_in::<IndexOutput>(root, &["index"])?;
    assert!(!indexed()?);
    std::fs::write(rules, "")?;
    f.json_in::<IndexOutput>(root, &["index"])?;
    assert!(indexed()?);
    Ok(())
}

#[test]
fn inventory_parent_rules_must_be_complete() -> Result<()> {
    let f = Fixture::new()?;
    let parent = dunce::canonicalize(f.home.path())?;
    let root = parent.join("nested");
    std::fs::create_dir(&root)?;
    f.git_in(&root, "Ada", &["init", "-q"])?;
    verify_ignore_source(&f, &root, &parent.join(".ignore"), "kept.ts")
}

#[test]
fn inventory_global_rules_must_be_complete() -> Result<()> {
    let f = Fixture::new()?;
    let home = dunce::canonicalize(f.home.path())?;
    let rules = home.join("excludes");
    std::fs::write(
        home.join("empty.gitconfig"),
        format!("[core]\n  excludesFile = {}\n", rules.display()),
    )?;
    verify_ignore_source(&f, &f.root()?, &rules, "kept.ts")
}

#[test]
fn inventory_nested_excludes_must_be_complete() -> Result<()> {
    let f = Fixture::new()?;
    let nested = f.root()?.join("nested");
    std::fs::create_dir(&nested)?;
    f.git_in(&nested, "Ada", &["init", "-q"])?;
    verify_ignore_source(
        &f,
        &f.root()?,
        &nested.join(".git/info/exclude"),
        "nested/kept.ts",
    )
}

#[test]
fn inventory_linked_excludes_must_be_complete() -> Result<()> {
    let f = Fixture::new()?;
    two_commits_of_src_and_docs(&f)?;
    let linked = dunce::canonicalize(f.home.path())?.join("linked");
    f.git_as(
        "Ada",
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked",
            &linked.display().to_string(),
        ],
    )?;
    verify_ignore_source(&f, &linked, &f.root()?.join(".git/info/exclude"), "kept.ts")
}

#[test]
fn inventory_relink_follows_shadowing_and_fallbacks() -> Result<()> {
    for previous in ["value.js", "value/index.ts"] {
        let f = Fixture::new()?;
        f.write("entry.ts", "import './value';")?;
        f.write(previous, "export const fallback = 1;")?;
        f.write(
            ".codemap.toml",
            "[[boundaries]]\nname = 'restricted'\nfrom = ['entry.ts']\ndeny = ['value.ts']\n",
        )?;
        let db = codemap::repo::Repo::require(&f.root()?)?.db_path;
        let pending = || -> Result<bool> {
            let snapshot = codemap::store::Store::open_snapshot(&db)?;
            Ok(
                codemap::store::get_meta(snapshot.conn(), "pending_findings")?
                    .is_some_and(|s| s.contains("entry.ts") && s.contains("restricted")),
            )
        };
        assert_eq!(imports_of(&f.json(&["context", "entry.ts"])?), [previous]);
        assert!(!pending()?);
        f.write("value.ts", "export const nearer = 2;")?;
        assert_eq!(imports_of(&f.json(&["context", "entry.ts"])?), ["value.ts"]);
        assert!(pending()?);
        assert_eq!(
            f.json::<FileContext>(&["context", previous])?
                .direct_dependents,
            0
        );
        f.json::<IndexOutput>(&["index", "--full"])?;
        assert_eq!(imports_of(&f.json(&["context", "entry.ts"])?), ["value.ts"]);
        assert!(pending()?);
        std::fs::remove_file(f.root()?.join("value.ts"))?;
        assert_eq!(imports_of(&f.json(&["context", "entry.ts"])?), [previous]);
        assert!(!pending()?);
    }
    Ok(())
}

#[test]
fn inventory_relink_unchanged_pending_sources_do_not_require_writes() -> Result<()> {
    let f = Fixture::new()?;
    f.write("entry.ts", "export const ready = 1;")?;
    f.init()?;
    f.json::<IndexOutput>(&["index"])?;
    f.write("entry.ts", "import './missing';")?;
    f.json::<IndexOutput>(&["index"])?;
    let db = codemap::repo::Repo::require(&f.root()?)?.db_path;
    let store = codemap::store::Store::open(&db)?;
    assert!(codemap::store::get_meta(store.conn(), "pending_findings")?.is_some());
    store.conn().execute_batch("CREATE TRIGGER reject_touch BEFORE UPDATE ON files BEGIN SELECT RAISE(ABORT, 'unchanged file written'); END;")?;
    assert_eq!(
        f.json::<Diagnostics>(&["diagnostics"])?
            .unresolved_imports
            .len(),
        1
    );
    Ok(())
}

fn replace_with_same_stamp(path: &Path, bytes: &str) -> Result<()> {
    let before = std::fs::metadata(path)?;
    std::fs::write(path, bytes)?;
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_modified(before.modified()?)?;
    let after = std::fs::metadata(path)?;
    assert_eq!(
        (before.len(), before.modified()?),
        (after.len(), after.modified()?)
    );
    Ok(())
}

#[test]
fn inventory_relink_reconciles_same_stamp_repairs_and_recurrence() -> Result<()> {
    let f = Fixture::new()?;
    let root = f.root()?;
    let config = |name: &str| {
        serde_json::json!({"compilerOptions":{"paths":{"@lib":[format!("./{name}.ts")]}}})
            .to_string()
    };
    let path = root.join("tsconfig.json");
    f.write("tsconfig.json", &config("old"))?;
    f.write("new.ts", "export const fresh = 1;")?;
    f.write("entry.ts", "export const original = 1;")?;
    f.init()?;
    f.json::<IndexOutput>(&["index"])?;
    let db = codemap::repo::Repo::require(&root)?.db_path;
    let evidence = |file: &str| -> Result<(bool, bool)> {
        let view = codemap::store::Store::open_snapshot(&db)?;
        let contains = |key| -> Result<bool> {
            Ok(codemap::store::get_meta(view.conn(), key)?.is_some_and(|json| json.contains(file)))
        };
        Ok((contains("pending_findings")?, contains("finding_receipts")?))
    };
    let deliver = |file: &str, contents: &str, id: &str| -> Result<()> {
        f.write(file, contents)?;
        let session = if file == "other.ts" {
            "independent"
        } else {
            "relink"
        };
        let input: PostToolUseHookInput = serde_json::from_value(serde_json::json!({
            "session_id":session, "transcript_path":"/t", "cwd":root, "hook_event_name":"PostToolUse",
            "tool_name":"Write", "tool_input":{"file_path":root.join(file),"content":contents},
            "tool_response":{}, "tool_use_id":id
        }))?;
        let response = f.claude_hook("post-edit", &input)?;
        assert!(serde_json::to_string(&response)?.contains(file));
        assert_eq!(evidence(file)?, (true, true));
        Ok(())
    };
    let opaque = |session: &str| -> Result<String> {
        let input: PostToolUseHookInput = serde_json::from_value(serde_json::json!({
            "session_id":session, "transcript_path":"/t", "cwd":root, "hook_event_name":"PostToolUse",
            "tool_name":"Bash", "tool_input":{"command":"sh ./generate"},
            "tool_response":{}, "tool_use_id":"opaque"
        }))?;
        Ok(serde_json::to_string(&f.claude_hook("post-edit", &input)?)?)
    };
    deliver("other.ts", "import './absent';", "independent")?;
    deliver("entry.ts", "import '@lib';", "introduced")?;
    assert_eq!(opaque("relink")?, "null");
    let store = codemap::store::Store::open(&db)?;
    let delivered = || -> Result<Vec<(String, String)>> {
        Ok(store.conn().prepare("SELECT session_id, path FROM hook_seen WHERE path GLOB '/finding/*' ORDER BY session_id, path")?.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    };
    let prior = delivered()?;
    assert!(prior.iter().any(|(_, key)| key.contains("entry.ts")));
    store.conn().execute_batch("CREATE TRIGGER reject_retirement BEFORE DELETE ON hook_seen WHEN OLD.path GLOB '/finding/*' BEGIN SELECT RAISE(ABORT, 'interrupted retirement'); END;")?;
    replace_with_same_stamp(&path, &config("new"))?;
    let failed = f.codemap(&["index"], "")?;
    assert!(!failed.status.success());
    assert!(String::from_utf8(failed.stderr)?.contains("interrupted retirement"));
    assert_eq!(delivered()?, prior);
    assert_eq!(evidence("entry.ts")?, (true, true));
    store
        .conn()
        .execute_batch("DROP TRIGGER reject_retirement")?;
    for args in [&["index"][..], &["index", "--full"]] {
        replace_with_same_stamp(&path, &config("new"))?;
        f.json::<IndexOutput>(args)?;
        assert_eq!(evidence("entry.ts")?, (false, false));
        assert_eq!(evidence("other.ts")?, (true, true));
        let report: Diagnostics = f.json(&["diagnostics"])?;
        assert_eq!(report.unresolved_imports.len(), 1);
        assert_eq!(report.unresolved_imports[0].path, "other.ts");
        replace_with_same_stamp(&path, &config("old"))?;
        f.json::<IndexOutput>(args)?;
        assert_eq!(evidence("entry.ts")?, (true, false));
        assert_eq!(evidence("other.ts")?, (true, true));
        assert_eq!(
            f.json::<Diagnostics>(&["diagnostics"])?
                .unresolved_imports
                .len(),
            2
        );
        let recurrence = opaque("relink")?;
        assert!(
            recurrence.contains("@lib"),
            "reintroduced finding was hidden: {recurrence}"
        );
        assert!(!recurrence.contains("./absent"));
        assert_eq!(opaque("relink")?, "null");
        deliver("entry.ts", "import '@lib';", "recurrence")?;
    }
    Ok(())
}

#[test]
fn inventory_verifies_identical_stamps_for_source_and_configuration() -> Result<()> {
    let f = Fixture::new()?;
    f.write("entry.ts", "import './one';\n")?;
    f.write("one.ts", "export const one = 1;")?;
    f.write("two.ts", "export const two = 2;")?;
    f.write("alias.ts", "import '@lib';\n")?;
    let config = |name: &str| {
        serde_json::json!({"compilerOptions":{"baseUrl":".","paths":{"@lib":[name]}}}).to_string()
    };
    f.write("tsconfig.json", &config("one.ts"))?;
    f.init()?;
    let root = f.root()?;
    for file in ["entry.ts", "alias.ts"] {
        let ctx: FileContext = f.json(&["context", file])?;
        assert_eq!(imports_of(&ctx), ["one.ts"]);
    }
    for (file, bytes) in [
        ("entry.ts", "import './two';\n".to_string()),
        ("tsconfig.json", config("two.ts")),
    ] {
        replace_with_same_stamp(&root.join(file), &bytes)?;
    }
    for file in ["entry.ts", "alias.ts"] {
        let ctx: FileContext = f.json(&["context", file])?;
        assert_eq!(imports_of(&ctx), ["two.ts"]);
    }
    assert_eq!(f.json::<IndexOutput>(&["index"])?.index.extracted, 0);
    Ok(())
}

#[test]
fn project_reports_effective_policy_from_nested_paths_and_refuses_invalid_shared_policy()
-> Result<()> {
    let f = Fixture::new()?;
    f.write("src/a.ts", "export const a = 1;")?;
    let root = f.root()?;
    let nested = root.join("src");
    let init = f.codemap_in(&nested, &["init", "--local"], "")?;
    let private: ProjectInfo = f.json_in(&nested, &["project"])?;
    if !init.status.success()
        || private.config_path != root.join(".codemap/config.toml").display().to_string()
        || !private.readiness_reason.contains("Private")
        || root.join(".codemap.toml").try_exists()?
    {
        bail!("wrong private policy: {private:?}");
    }
    f.git_as("Ada", &["check-ignore", "-q", ".codemap/config.toml"])?;
    f.write(".codemap.toml", "exclude = [\"src/**\"]\n")?;
    let shared: ProjectInfo = f.json_in(&nested, &["project"])?;
    if shared.config_path != root.join(".codemap.toml").display().to_string()
        || !shared.readiness_reason.contains("precedence")
        || !shared.languages.is_empty()
    {
        bail!("wrong shared policy: {shared:?}");
    }
    f.write(".codemap.toml", "invalid = [")?;
    let invalid = f.codemap_in(&nested, &["project", "--json"], "")?;
    if invalid.status.success()
        || !invalid.stdout.is_empty()
        || !String::from_utf8_lossy(&invalid.stderr).contains("invalid configuration at")
    {
        bail!("invalid shared policy fell back to private: {invalid:?}");
    }
    std::fs::remove_file(root.join(".codemap.toml"))?;
    std::os::unix::fs::symlink("absent.toml", root.join(".codemap.toml"))?;
    let dangling = f.codemap_in(&nested, &["project", "--json"], "")?;
    if dangling.status.success()
        || !dangling.stdout.is_empty()
        || !String::from_utf8_lossy(&dangling.stderr).contains(".codemap.toml")
    {
        bail!("unreadable shared policy fell back to private: {dangling:?}");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn index_and_proposals_report_unresolvable_filesystem_inputs() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write("readable.ts", "export const value = 1;")?;
    fixture.init()?;
    let root = fixture.root()?;
    let cycle = root.join("loop");
    std::os::unix::fs::symlink(&cycle, &cycle)?;
    let check = fixture.codemap(&["check", "--json", "loop/file.ts"], "")?;
    if check.status.success() || !String::from_utf8(check.stderr)?.contains("resolving") {
        bail!("a path resolution error looked like an omitted target");
    }
    std::fs::remove_file(&cycle)?;
    let attributes = root.join(".gitattributes");
    std::os::unix::fs::symlink(&attributes, &attributes)?;
    let index = fixture.codemap(&["index", "--json"], "")?;
    if index.status.success() || !String::from_utf8(index.stderr)?.contains(".gitattributes") {
        bail!("unreadable attributes were treated as absent");
    }
    std::fs::remove_file(attributes)?;
    fixture.json::<IndexOutput>(&["index"])?;
    Ok(())
}
