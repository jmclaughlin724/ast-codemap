use crate::support::Fixture;
use crate::support::IndexOutput;
use crate::support::codemap_bin;
use crate::support::hook_input::claude_pre_edit;
use crate::support::imports_of;
use crate::support::two_commits_of_src_and_docs;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::claude_code_hooks::SyncHookJsonOutputHookSpecificOutput;
use codemap::owners::Owned;
use codemap::render::Diagnostics;
use codemap::render::FileContext;
use codemap::render::Impact;
use codemap::render::Ownership;
use codemap::render::ProjectInfo;
use codemap::render::SymbolHits;
use std::process::Command;
use std::process::Stdio;

#[test]
fn concurrent_history_updates_count_each_commit_once() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write("a.ts", "export const a = 0;\n")?;
    f.commit_all("Ada", "c0")?;
    f.json::<serde_json::Value>(&["index"])?;
    for i in 1..=120 {
        f.write("a.ts", &format!("export const a = {i};\n"))?;
        f.commit_all("Ada", &format!("c{i}"))?;
    }
    let mut children = Vec::new();
    for _ in 0..6 {
        children.push(
            f.isolate(&mut Command::new(codemap_bin()))
                .args(["--json", "owners"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?,
        );
    }
    for child in children {
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr));
        }
    }
    let owners: Ownership = f.json(&["owners"])?;
    let revisions = owners
        .files
        .iter()
        .find(|file| file.path == "a.ts")
        .map(|file| file.revisions);
    if revisions != Some(121) {
        bail!("a.ts has 121 commits, history counted {revisions:?}");
    }
    Ok(())
}

#[test]
fn history_inputs_follow_effective_mailmap() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src.ts", "export const value = 1;")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let owner = || -> Result<String> {
        let ctx: FileContext = f.json(&["context", "src.ts"])?;
        Ok(ctx
            .main_developer
            .ok_or_else(|| anyhow!("missing owner"))?
            .name)
    };
    assert_eq!(owner()?, "Ada");
    f.write(".mailmap", "Mapped <ada@example.com>\n")?;
    assert_eq!(owner()?, "Mapped");
    f.write(".mailmap", "Updated <ada@example.com>\n")?;
    f.commit_all("Ada", "change mapping")?;
    assert_eq!(owner()?, "Updated");
    f.json::<IndexOutput>(&["index", "--full"])?;
    assert_eq!(owner()?, "Updated");
    Ok(())
}

#[test]
fn history_inputs_follow_shallow_boundaries_under_stationary_head() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    for i in 0..7 {
        f.write("src.ts", &format!("export const value = {i};"))?;
        f.write("data.sql", &format!("-- {i}"))?;
        f.commit_all("Ada", &format!("rev {i}"))?;
    }
    let clone = f.home.path().join("shallow");
    let url = format!("file://{}", f.root()?.display());
    f.git_as(
        "Ada",
        &[
            "clone",
            "--depth=2",
            &url,
            clone.to_str().ok_or_else(|| anyhow!("path"))?,
        ],
    )?;
    let context = || f.json_in::<FileContext>(&clone, &["context", "src.ts"]);
    for (depth, args) in [(2, None), (5, Some("--deepen=3")), (7, Some("--unshallow"))] {
        if let Some(arg) = args {
            f.git_in(&clone, "Ada", &["fetch", arg])?;
        }
        let current = context()?;
        assert_eq!(current.revisions, depth);
        assert_eq!(
            current
                .page
                .index_notes
                .iter()
                .any(|s| s.contains("shallow")),
            depth != 7
        );
        f.json_in::<IndexOutput>(&clone, &["index", "--full"])?;
        let rebuilt = context()?;
        assert_eq!(current.revisions, rebuilt.revisions);
        assert_eq!(current.co_changes, rebuilt.co_changes);
        assert_eq!(current.main_developer, rebuilt.main_developer);
        assert_eq!(current.page.index_notes, rebuilt.page.index_notes);
    }
    Ok(())
}

#[test]
fn logical_coupling_includes_non_code_files_and_rename_preserves_history() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/store.ts", "export const v = 0;\n")?;
    f.write("src/schema.sql", "-- v0\n")?;
    f.init()?;
    f.commit_all("Ada", "init")?;
    for i in 1..6 {
        f.write("src/store.ts", &format!("export const v = {i};\n"))?;
        f.write("src/schema.sql", &format!("-- v{i}\n"))?;
        f.commit_all("Ada", &format!("rev {i}"))?;
    }
    f.git_as("Bob", &["mv", "src/store.ts", "src/db_store.ts"])?;
    f.git_as("Bob", &["commit", "-q", "-m", "rename store"])?;

    let ctx: FileContext = f.json(&["context", "src/db_store.ts"])?;
    if ctx.revisions != 6 {
        bail!("expected 6 revisions, got {}", ctx.revisions);
    }
    let dev = ctx
        .main_developer
        .ok_or_else(|| anyhow!("missing main_developer"))?;
    if dev.name != "Ada" || dev.ownership != 100 {
        bail!("unexpected main_developer: {dev:?}");
    }
    let top_co = ctx
        .co_changes
        .first()
        .ok_or_else(|| anyhow!("missing co_changes[0]"))?;
    if top_co.path != "src/schema.sql" || top_co.strength.degree != 100 {
        bail!("unexpected co_changes[0]: {top_co:?}");
    }
    Ok(())
}

#[test]
fn code_links_to_non_code_files_with_owners_context_and_hooks() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("go.mod", "module example.com/app\n\ngo 1.23\n")?;
    f.write(
        "package.json",
        r#"{"name":"web","scripts":{"test":"vitest"}}"#,
    )?;
    f.write("package-lock.json", r#"{"lockfileVersion":3}"#)?;
    f.write(
        ".gitattributes",
        "package-lock.json linguist-generated=true linguist-vendored=false\n",
    )?;
    f.write(
        ".github/CODEOWNERS",
        "* @org/all\nglossary.md @org/docs\n/docs/ @org/domain-owners\n/db/ @org/data\n",
    )?;
    f.write(
        "db/001_users.sql",
        "CREATE TABLE users (\n  id INTEGER PRIMARY KEY,\n  email TEXT NOT NULL\n);\n",
    )?;
    f.write(
        "db/002_active.sql",
        "CREATE VIEW active_users AS SELECT id, email FROM users;\n",
    )?;
    f.write("db/all.sql", "SELECT id FROM users;\n")?;
    f.write(
        "src/lib.rs",
        "pub const SCHEMA: &str = include_str!(\"../db/001_users.sql\");\npub fn q() { let _ = sqlx::query_file!(\"db/002_active.sql\"); }\n",
    )?;
    f.write(
        "tests/db_test.rs",
        "use app::SCHEMA;\n#[test]\nfn has_schema() { let _ = SCHEMA.len(); }\n",
    )?;
    f.write("store/queries/q.sql", "SELECT * FROM users;\n")?;
    f.write(
        "store/embed.go",
        "package store\n\nimport _ \"embed\"\n\n//go:embed queries/*.sql\nvar Queries string\n",
    )?;
    f.write("web/config.json", r#"{"api":"v1"}"#)?;
    f.write(
        "web/app.ts",
        "import cfg from \"./config.json\";\nexport const api = cfg.api;\n",
    )?;
    f.write(
        "web/app.test.ts",
        "import { api } from \"./app\";\ntest(\"api\", () => { void api; });\n",
    )?;
    f.write("docs/glossary.md", "# Glossary\n\nTerms.\n")?;
    f.write("tmp.log", "v0\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    for i in 1..6 {
        f.write("docs/glossary.md", &format!("# Glossary v{i}\n"))?;
        f.write("tmp.log", &format!("v{i}\n"))?;
        f.commit_all("Ada", &format!("gloss {i}"))?;
    }
    f.write(".gitignore", "tmp.log\n")?;
    f.commit_all("Ada", "ignore tmp.log")?;

    let users_sym: SymbolHits = f.json(&["symbols", "users"])?;
    if users_sym.hits.iter().any(|h| h.path.starts_with("db/")) {
        bail!(
            "codemap reads no symbols from .sql files: {:?}",
            users_sym.hits
        );
    }
    let schema: FileContext = f.json(&["context", "db/001_users.sql"])?;
    if schema.lang.is_some() {
        bail!("expected db/001_users.sql lang=None, got {:?}", schema.lang);
    }

    let diag: Diagnostics = f.json(&["diagnostics"])?;
    if !diag.unresolved_imports.is_empty() {
        bail!(
            "unexpected unresolved imports: {:?}",
            diag.unresolved_imports
        );
    }

    let gloss: FileContext = f.json(&["context", "docs/glossary.md"])?;
    if gloss.lang.is_some() {
        bail!("expected glossary lang=None, got {:?}", gloss.lang);
    }
    if gloss.codeowners
        != Some(Owned {
            owners: vec!["@org/domain-owners".to_string()],
            pattern: "/docs/".to_string(),
        })
    {
        bail!("unexpected glossary codeowners: {:?}", gloss.codeowners);
    }
    if gloss.main_developer.as_ref().map(|d| d.name.as_str()) != Some("Ada") {
        bail!(
            "unexpected glossary main_developer: {:?}",
            gloss.main_developer
        );
    }
    if gloss.co_changes.iter().any(|c| c.path == "tmp.log") {
        bail!(
            "gitignored tmp.log leaked into co_changes: {:?}",
            gloss.co_changes
        );
    }

    let owners_docs: Ownership = f.json(&["owners", "docs"])?;
    if !owners_docs.files.iter().any(|entry| {
        entry.path == "docs/glossary.md"
            && entry
                .codeowners
                .as_ref()
                .is_some_and(|co| co.owners == vec!["@org/domain-owners".to_string()])
    }) {
        bail!("missing glossary owner: {:?}", owners_docs.files);
    }
    let lock: FileContext = f.json(&["context", "package-lock.json"])?;
    if !lock.generated {
        bail!("package-lock.json must be marked generated via .gitattributes");
    }

    for (target, expected) in [
        (
            "db/001_users.sql",
            ["src/lib.rs", "tests/db_test.rs"].as_slice(),
        ),
        (
            "db/002_active.sql",
            ["src/lib.rs", "tests/db_test.rs"].as_slice(),
        ),
        ("store/queries/q.sql", ["store/embed.go"].as_slice()),
        ("db/all.sql", [].as_slice()),
    ] {
        let imp: Impact = f.json(&["impact", target])?;
        let deps: Vec<&str> = imp.dependents.iter().map(|d| d.path.as_str()).collect();
        if deps != expected {
            bail!("{target}: expected dependents {expected:?}, got {deps:?}");
        }
    }
    let sql_imp: Impact = f.json(&["impact", "db/001_users.sql"])?;
    if !sql_imp.tests.contains(&"tests/db_test.rs".to_string()) {
        bail!("missing tests/db_test.rs in {:?}", sql_imp.tests);
    }

    let json_imp: Impact = f.json(&["impact", "web/config.json"])?;
    if !json_imp.dependents.iter().any(|d| d.path == "web/app.ts") {
        bail!("missing web/app.ts in {:?}", json_imp.dependents);
    }
    if !json_imp.tests.contains(&"web/app.test.ts".to_string()) {
        bail!("missing web/app.test.ts in {:?}", json_imp.tests);
    }

    let proj: ProjectInfo = f.json(&["project"])?;
    if proj.languages.keys().any(|l| l == "sql") {
        bail!("sql is not a parsed language: {:?}", proj.languages);
    }
    if proj.other_files < 6 {
        bail!("expected >= 6 other_files, got {}", proj.other_files);
    }

    let root = f.root()?;
    let pre_gloss = f
        .claude_hook(
            "pre-edit",
            &claude_pre_edit(&root, "s-noncode", &root.join("docs/glossary.md"))?,
        )?
        .ok_or_else(|| anyhow!("missing pre_gloss"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(gloss_out)) =
        pre_gloss.hook_specific_output
    else {
        bail!("expected PreToolUse output for glossary: {pre_gloss:?}");
    };
    if !gloss_out
        .additional_context
        .as_deref()
        .unwrap_or_default()
        .contains("@org/domain-owners")
    {
        bail!("missing @org/domain-owners in {gloss_out:?}");
    }
    let pre_sql = f
        .claude_hook(
            "pre-edit",
            &claude_pre_edit(&root, "s-noncode", &root.join("db/001_users.sql"))?,
        )?
        .ok_or_else(|| anyhow!("missing pre_sql"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::PreToolUseHookSpecificOutput(sql_out)) =
        pre_sql.hook_specific_output
    else {
        bail!("expected PreToolUse output for sql: {pre_sql:?}");
    };
    let sql_ctx = sql_out.additional_context.as_deref().unwrap_or_default();
    if !sql_ctx.contains("@org/data") || !sql_ctx.contains("src/lib.rs") {
        bail!("unexpected sql_ctx: {sql_ctx}");
    }
    Ok(())
}

#[test]
fn a_sparse_checkout_indexes_its_checked_out_files_with_their_full_history() -> Result<()> {
    let f = Fixture::new()?;
    two_commits_of_src_and_docs(&f)?;
    let sparse = f.home.path().join("sparse");
    let origin = f.root()?.display().to_string();
    let target = sparse.display().to_string();
    f.git_in(
        f.home.path(),
        "Ada",
        &["clone", "-q", "--sparse", &origin, &target],
    )?;
    f.git_in(&sparse, "Ada", &["sparse-checkout", "set", "src"])?;
    if sparse.join("docs").exists() {
        bail!("the sparse checkout must leave docs/ out of the work tree");
    }
    f.init_in(&sparse)?;
    let _: IndexOutput = f.json_in(&sparse, &["index"])?;
    let context: FileContext = f.json_in(&sparse, &["context", "src/a.ts"])?;
    if context.revisions != 2 || imports_of(&context) != ["src/b.ts"] {
        bail!(
            "src/a.ts must keep 2 revisions and its import of src/b.ts, got {} and {:?}",
            context.revisions,
            imports_of(&context)
        );
    }
    let outside = f.codemap_in(&sparse, &["context", "docs/d.ts"], "")?;
    if outside.status.success() {
        bail!("a path outside the sparse checkout must not be in the index");
    }
    Ok(())
}

#[test]
fn a_linked_worktree_keeps_its_own_index_and_reads_the_shared_history() -> Result<()> {
    let f = Fixture::new()?;
    two_commits_of_src_and_docs(&f)?;
    let linked = f.home.path().join("linked");
    let target = linked.display().to_string();
    f.git_as("Ada", &["worktree", "add", "-q", "-b", "linked", &target])?;
    f.init_in(&linked)?;
    let _: IndexOutput = f.json_in(&linked, &["index"])?;
    let context: FileContext = f.json_in(&linked, &["context", "src/a.ts"])?;
    if context.revisions != 2 || imports_of(&context) != ["src/b.ts"] {
        bail!(
            "src/a.ts in the linked worktree must keep 2 revisions and its import of src/b.ts, got {} and {:?}",
            context.revisions,
            imports_of(&context)
        );
    }
    if !linked.join(".codemap").is_dir() || f.repo.path().join(".codemap").exists() {
        bail!("the linked worktree must hold its own index and the main work tree none");
    }
    Ok(())
}

#[test]
fn a_submodules_files_are_indexed_with_the_parent_work_tree() -> Result<()> {
    let f = Fixture::new()?;
    let lib = f.home.path().join("lib");
    std::fs::create_dir_all(&lib)?;
    f.git_in(&lib, "Ada", &["init", "-q", "-b", "main"])?;
    std::fs::write(lib.join("lib.ts"), "export const lib = 1;\n")?;
    f.git_in(&lib, "Ada", &["add", "-A"])?;
    f.git_in(&lib, "Ada", &["commit", "-q", "-m", "lib"])?;
    f.write(
        "src/a.ts",
        "import { lib } from \"../vendor/lib/lib\";\nexport const a = lib;\n",
    )?;
    f.commit_all("Ada", "app")?;
    let source = lib.display().to_string();
    f.git_as(
        "Ada",
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &source,
            "vendor/lib",
        ],
    )?;
    f.commit_all("Ada", "vendor lib")?;
    f.init()?;
    let _: IndexOutput = f.json(&["index"])?;
    let vendored: FileContext = f.json(&["context", "vendor/lib/lib.ts"])?;
    if !vendored.parsed || vendored.direct_dependents != 1 {
        bail!(
            "the submodule's lib.ts must be parsed with one dependent, got parsed {} and {} dependents",
            vendored.parsed,
            vendored.direct_dependents
        );
    }
    let app: FileContext = f.json(&["context", "src/a.ts"])?;
    if imports_of(&app) != ["vendor/lib/lib.ts"] {
        bail!(
            "src/a.ts must import the submodule's lib.ts, got {:?}",
            imports_of(&app)
        );
    }
    Ok(())
}

#[test]
fn inventory_full_rebuild_rolls_back_on_history_error() -> Result<()> {
    let f = Fixture::new()?;
    f.write("entry.ts", "export const before = 1;")?;
    f.commit_all("Ada", "initial")?;
    f.init()?;
    f.json::<IndexOutput>(&["index"])?;
    let db = codemap::repo::Repo::require(&f.root()?)?.db_path;
    let state = || -> Result<(String, i64, String)> {
        let snapshot = codemap::store::Store::open_snapshot(&db)?;
        Ok(snapshot.conn().query_row("SELECT name,(SELECT count(*) FROM file_revs), (SELECT integrity_check FROM pragma_integrity_check) FROM symbols", [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?)
    };
    let original = state()?;
    assert_eq!(original, ("before".into(), 1, "ok".into()));
    let store = codemap::store::Store::open(&db)?;
    store.conn().execute_batch("CREATE TRIGGER stop_history BEFORE INSERT ON file_revs BEGIN SELECT RAISE(ABORT,'interrupted history'); END;")?;
    f.write("entry.ts", "export const replacement = 2;")?;
    let output = f.codemap(&["index", "--full"], "")?;
    if output.status.success() || !String::from_utf8(output.stderr)?.contains("interrupted history")
    {
        bail!("history publication did not fail");
    }
    assert_eq!(state()?, original);
    store.conn().execute_batch("DROP TRIGGER stop_history")?;
    let report: IndexOutput = f.json(&["index", "--full"])?;
    assert!(report.history.rebuilt);
    assert_eq!(state()?, ("replacement".into(), 1, "ok".into()));
    Ok(())
}

#[test]
fn inventory_rebuild_recovers_invalid_history_head_without_erasing_session_state() -> Result<()> {
    let f = Fixture::new()?;
    f.write("entry.ts", "export const original = 1;")?;
    f.commit_all("Ada", "initial")?;
    f.init()?;
    f.json::<IndexOutput>(&["index"])?;
    let db = codemap::repo::Repo::require(&f.root()?)?.db_path;
    let mut store = codemap::store::Store::open(&db)?;
    let head = codemap::store::get_meta(store.conn(), "history_head")?;
    assert!(head.is_some());
    store.write(|tx| {
        codemap::store::set_meta(tx, "history_head", "invalid")?;
        codemap::store::set_meta(tx, "independent", "kept")
    })?;
    let incremental = f.codemap(&["index"], "")?;
    assert!(!incremental.status.success());
    assert!(String::from_utf8(incremental.stderr)?.contains("decoding stored history head"));
    let report: IndexOutput = f.json(&["index", "--full"])?;
    assert!(report.history.rebuilt);
    assert_eq!(report.history.commits, 1);
    let snapshot = codemap::store::Store::open_snapshot(&db)?;
    assert_eq!(
        codemap::store::get_meta(snapshot.conn(), "history_head")?,
        head
    );
    assert_eq!(
        codemap::store::get_meta(snapshot.conn(), "independent")?.as_deref(),
        Some("kept")
    );
    assert_eq!(codemap::history::revisions(snapshot.conn(), "entry.ts")?, 1);
    assert_eq!(f.json::<IndexOutput>(&["index"])?.history.commits, 0);
    Ok(())
}

#[test]
fn incremental_history_preserves_history_note_after_capped_build() -> Result<()> {
    let f = Fixture::new()?;
    f.write(".codemap.toml", "[history]\nmax_commits = 2\n")?;
    for i in 1..=4 {
        f.write("src/a.ts", &format!("export const a = {i};\n"))?;
        f.commit_all("Ada", &format!("c{i}"))?;
    }
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!(
            "sync --history failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let d1: Diagnostics = f.json(&["diagnostics"])?;
    if !d1
        .page
        .index_notes
        .iter()
        .any(|n| n.contains("history walk capped at 2 commits"))
    {
        bail!(
            "capped full build missing history_note: {:?}",
            d1.page.index_notes
        );
    }
    f.write("src/a.ts", "export const a = 5;\n")?;
    f.commit_all("Ada", "c5")?;
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!(
            "sync --history failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let d2: Diagnostics = f.json(&["diagnostics"])?;
    if !d2
        .page
        .index_notes
        .iter()
        .any(|n| n.contains("history walk capped at 2 commits"))
    {
        bail!(
            "incremental update erased capped history_note: {:?}",
            d2.page.index_notes
        );
    }
    Ok(())
}

#[test]
fn same_commit_rename_swap_and_chain_in_incremental_history() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/a.ts",
        "export const alpha = 'distinct-alpha-content-1111111111111111';\n",
    )?;
    f.write(
        "src/b.ts",
        "export const beta = 'distinct-beta-content-2222222222222222';\n",
    )?;
    f.commit_all("Ada", "c1")?;
    f.write(
        "src/b.ts",
        "export const beta = 'distinct-beta-content-2222222222222222';\nexport const b2 = 2;\n",
    )?;
    f.commit_all("Grace", "c2")?;
    f.write(
        "src/b.ts",
        "export const beta = 'distinct-beta-content-2222222222222222';\nexport const b2 = 2;\nexport const b3 = 3;\n",
    )?;
    f.commit_all("Grace", "c3")?;
    f.init()?;
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!(
            "sync --history failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    f.git_as("Linus", &["mv", "src/a.ts", "src/a_moved.ts"])?;
    f.git_as("Linus", &["mv", "src/b.ts", "src/b_moved.ts"])?;
    f.commit_all("Linus", "rename a and b together")?;
    let out = f.codemap(&["index"], "")?;
    if !out.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    let fc_a: FileContext = f.json(&["context", "src/a_moved.ts"])?;
    let fc_b: FileContext = f.json(&["context", "src/b_moved.ts"])?;
    if fc_a.main_developer.as_ref().map(|d| d.name.as_str()) != Some("Ada")
        || fc_b.main_developer.as_ref().map(|d| d.name.as_str()) != Some("Grace")
    {
        bail!(
            "incremental multi-rename corrupted ownership: a={:?} b={:?}",
            fc_a.main_developer,
            fc_b.main_developer
        );
    }
    Ok(())
}
