use crate::support::Fixture;
use crate::support::codemap_bin;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::render::Dep;
use codemap::render::Diagnostics;
use codemap::render::FileContext;
use codemap::render::Impact;
use codemap::render::RepoMap;
use codemap::render::SymbolHits;

use std::process::Command;

#[test]
fn cargo_target_membership_refreshes_across_restarts() -> Result<()> {
    use codemap::render::ProjectInfo;
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = 'auto'\nversion = '0.1.0'\nedition = '2024'\n",
    )?;
    f.init()?;
    let project = || f.json::<ProjectInfo>(&["project"]);
    let unavailable = project()?;
    assert!(!unavailable.page.coverage_complete);
    f.write("src/lib.rs", "pub fn library() {}")?;
    let initial = project()?;
    assert!(
        initial.page.coverage_complete,
        "{:?}",
        initial.page.index_notes
    );
    let targets = |extra: bool| -> Result<()> {
        let current = project()?;
        let entries = &current.manifests[0].entry_points;
        assert!(entries.iter().any(|s| s.contains("src/lib.rs")));
        for path in ["src/bin/tool.rs", "tests/suite.rs"] {
            assert_eq!(
                entries.iter().any(|s| s.contains(path)),
                extra,
                "{entries:?}"
            );
        }
        f.json::<crate::support::IndexOutput>(&["index", "--full"])?;
        assert_eq!(project()?.manifests, current.manifests);
        Ok(())
    };
    targets(false)?;
    f.write("src/bin/tool.rs", "fn main() {}")?;
    f.write("tests/suite.rs", "#[test] fn test() {}")?;
    targets(true)?;
    for path in ["src/bin/tool.rs", "tests/suite.rs"] {
        std::fs::remove_file(f.root()?.join(path))?;
    }
    targets(false)
}

#[test]
fn rust_recursion_reports_incomplete_and_recovers() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = 'fixture'\nversion = '0.1.0'\nedition = '2024'\n",
    )?;
    f.write("src/lib.rs", "#[cfg(unix)]\nmod child;")?;
    f.write(
        "src/child.rs",
        "#[cfg(not(unix))]\n#[path = \"lib.rs\"]\nmod alternate;",
    )?;
    let report: Diagnostics = f.json(&["diagnostics"])?;
    assert!(!report.page.coverage_complete);
    assert!(
        report
            .page
            .index_notes
            .iter()
            .any(|s| s.contains("recursive module alternate") && s.contains("child.rs"))
    );
    f.write("src/child.rs", "pub fn valid() {}")?;
    assert!(
        f.json::<Diagnostics>(&["diagnostics"])?
            .page
            .coverage_complete
    );
    Ok(())
}

#[test]
fn rust_inline_modules_place_their_file_modules_and_scope_super() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write(
        "src/lib.rs",
        "pub mod lang {\n    pub mod js;\n}\npub mod store;\n",
    )?;
    f.write(
        "src/lang/js.rs",
        "use crate::store::Store;\npub fn parse(_: Store) {}\n",
    )?;
    f.write(
        "src/store.rs",
        "pub struct Store;\n#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let js: FileContext = f.json(&["context", "src/lang/js.rs"])?;
    if !js.dependents.is_empty() || js.direct_dependents != 0 {
        bail!(
            "mod-only declaration must not inflate propagating js dependents: {:?}",
            js.dependents
        );
    }
    if js.imports
        != vec![Dep {
            path: "src/store.rs".to_string(),
            kind: "use".to_string(),
            line: 1,
        }]
    {
        bail!("unexpected js imports: {:?}", js.imports);
    }
    let lib: FileContext = f.json(&["context", "src/lib.rs"])?;
    if !lib
        .imports
        .iter()
        .any(|d| d.path == "src/lang/js.rs" && d.kind == "mod" && d.line == 2)
    {
        bail!(
            "expected lib.rs to declare mod src/lang/js.rs: {:?}",
            lib.imports
        );
    }
    if !lib.dependents.is_empty() {
        bail!(
            "`use super::*` in store.rs inline tests must not target lib.rs: {:?}",
            lib.dependents
        );
    }
    Ok(())
}

#[test]
fn rust_module_tree_and_use_edges() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("src/lib.rs", "mod util;\npub use util::helper;\n")?;
    f.write("src/util.rs", "pub fn helper() {}\nfn private() {}\n")?;
    f.write(
        "src/main.rs",
        "use fixture::helper;\nfn main() {\n    helper();\n}\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let util: FileContext = f.json(&["context", "src/util.rs"])?;
    if !util
        .dependents
        .iter()
        .any(|d| d.path == "src/lib.rs" && d.kind == "use")
    {
        bail!("missing propagating use dependent: {:?}", util.dependents);
    }
    let lib: FileContext = f.json(&["context", "src/lib.rs"])?;
    if !lib
        .imports
        .iter()
        .any(|d| d.path == "src/util.rs" && d.kind == "mod")
    {
        bail!(
            "missing mod edge from src/lib.rs to src/util.rs: {:?}",
            lib.imports
        );
    }
    let main: FileContext = f.json(&["context", "src/main.rs"])?;
    let imports: Vec<&str> = main.imports.iter().map(|d| d.path.as_str()).collect();
    if imports != vec!["src/lib.rs"] {
        bail!("unexpected main imports: {imports:?}");
    }
    let hits: SymbolHits = f.json(&["symbols", "helper"])?;
    if hits.hits.first().map(|h| (h.path.as_str(), h.exported)) != Some(("src/util.rs", true)) {
        bail!("unexpected helper hits: {:?}", hits.hits);
    }
    let private: SymbolHits = f.json(&["symbols", "private"])?;
    if private.hits.first().map(|h| h.exported) != Some(false) {
        bail!("unexpected private hits: {:?}", private.hits);
    }
    Ok(())
}

#[test]
fn rust_mod_edges_do_not_inflate_impact_and_inline_tests_are_reported() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write(
        "src/lib.rs",
        "pub struct RootErr;\npub mod leaf;\npub mod caller;\n",
    )?;
    f.write(
        "src/leaf.rs",
        "pub fn leaf() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn ok() { super::leaf(); }\n}\n",
    )?;
    f.write(
        "src/caller.rs",
        "use crate::RootErr;\npub fn make() -> RootErr { RootErr }\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let imp: Impact = f.json(&["impact", "src/leaf.rs"])?;
    if !imp.dependents.is_empty() {
        bail!(
            "mod leaf must not pull caller.rs into leaf.rs impact: {:?}",
            imp.dependents
        );
    }
    if imp.tests != vec!["src/leaf.rs".to_string()] {
        bail!("unexpected inline tests: {:?}", imp.tests);
    }
    Ok(())
}

#[test]
fn rust_inline_test_symbols_stay_searchable_without_becoming_policy_owners() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("src/lib.rs", "pub mod owner;\npub mod tested;\n")?;
    f.write(
        "src/owner.rs",
        "pub fn cloned(value: i64) -> i64 { value * 3 + value / 2 + 42 }\n",
    )?;
    let tested = "#[cfg(test)]\nmod tests {\n    pub fn inline_only(value: i64) -> i64 { value * 5 + value / 2 + 19 }\n    pub fn cloned(value: i64) -> i64 { value * 3 + value / 2 + 42 }\n}\n";
    f.write("src/tested.rs", tested)?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let hits: SymbolHits = f.json(&["symbols", "inline_only", "--exported-only"])?;
    if hits.total_hits != 1
        || hits
            .hits
            .first()
            .map(|hit| (hit.path.as_str(), hit.exported))
            != Some(("src/tested.rs", true))
    {
        bail!("inline test symbol lost its exported search metadata: {hits:?}");
    }
    let conn = rusqlite::Connection::open(f.repo.path().join(format!(
        ".codemap/index-v{}.sqlite3",
        codemap::store::SCHEMA_VERSION
    )))?;
    let stored: (bool, bool, bool) = conn.query_row(
        "SELECT s.exported, s.test_only, length(s.body_hash) > 0
         FROM symbols s JOIN files f ON f.id = s.file_id
         WHERE f.path = 'src/tested.rs' AND s.name = 'inline_only'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if stored != (true, true, true) {
        bail!("unexpected inline test symbol storage: {stored:?}");
    }

    let allowed = f.codemap(
        &["--json", "check", "--stdin-json"],
        &serde_json::to_string(&serde_json::json!([{
            "path": "src/inline_copy.rs",
            "content": "pub fn inline_only(value: i64) -> i64 { value * 5 + value / 2 + 19 }\n"
        }]))?,
    )?;
    if !allowed.status.success() {
        bail!(
            "test-only symbol became an overlay owner: {}{}",
            String::from_utf8_lossy(&allowed.stdout),
            String::from_utf8_lossy(&allowed.stderr)
        );
    }

    let production_and_tests = format!(
        "pub fn cloned(value: i64) -> i64 {{ value * 3 + value / 2 + 42 }}\npub fn clone_body(value: i64) -> i64 {{ value * 3 + value / 2 + 42 }}\n{tested}"
    );
    let deny_report = |out: &std::process::Output| -> Result<serde_json::Value> {
        if out.status.success() {
            bail!("production clone was not denied: {out:?}");
        }
        let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        let diagnostics = report["diagnostics"]
            .as_array()
            .ok_or_else(|| anyhow!("missing diagnostics: {report}"))?;
        let text = serde_json::to_string(diagnostics)?;
        if !text.contains("codemap/duplicate-symbol") || !text.contains("codemap/duplicate-body") {
            bail!("production clone missed name or body finding: {report}");
        }
        for diagnostic in diagnostics {
            let related = diagnostic["relatedInformation"]
                .as_array()
                .ok_or_else(|| anyhow!("missing related owners: {report}"))?;
            for owner in related {
                let uri = owner["location"]["uri"]
                    .as_str()
                    .ok_or_else(|| anyhow!("missing owner URI: {report}"))?;
                if !uri.ends_with("src/owner.rs") {
                    bail!("inline test symbol leaked into owners: {report}");
                }
            }
        }
        Ok(report)
    };
    let proposed = f.codemap(
        &["--json", "check", "--stdin-json"],
        &serde_json::to_string(&serde_json::json!([{
            "path": "src/tested.rs",
            "content": &production_and_tests
        }]))?,
    )?;
    deny_report(&proposed)?;

    f.write("src/tested.rs", &production_and_tests)?;
    let working = f.codemap(&["--json", "check", "src/tested.rs"], "")?;
    deny_report(&working)?;
    Ok(())
}

#[test]
fn rust_imports_through_a_module_that_only_uses_the_name_are_denied() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("src/lib.rs", "pub mod billing;\npub mod money;\n")?;
    f.write("src/money.rs", "pub struct Cents(pub i64);\n")?;
    f.write(
        "src/billing.rs",
        concat!(
            "use crate::money::Cents;\n",
            "use crate::money::Cents as Amount;\n",
            "pub mod invoice;\n",
            "pub fn total(c: &Cents, a: &Amount) -> i64 {\n",
            "    c.0 + a.0\n",
            "}\n",
        ),
    )?;
    f.write(
        "src/billing/invoice.rs",
        "use super::Cents;\npub fn zero() -> Cents {\n    Cents(0)\n}\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    let found: Vec<(&str, u32, &str, &str, &[String])> = d
        .indirect_imports
        .iter()
        .map(|x| {
            (
                x.path.as_str(),
                x.line,
                x.name.as_str(),
                x.target.as_str(),
                x.declared_in.as_slice(),
            )
        })
        .collect();
    let owner = ["src/money.rs:1".to_string()];
    if found
        != [(
            "src/billing/invoice.rs",
            1,
            "Cents",
            "src/billing.rs",
            owner.as_slice(),
        )]
    {
        bail!("diagnostics must list the non-owner use: {found:?}");
    }

    let on_disk = f.codemap(&["--json", "check", "src/billing/invoice.rs"], "")?;
    let text = String::from_utf8_lossy(&on_disk.stdout);
    if on_disk.status.success()
        || !text.contains("codemap/indirect-import")
        || !text.contains("src/money.rs:1")
    {
        bail!("codemap check must deny the non-owner use and name src/money.rs:1: {text}");
    }

    let propose = |content: &str| -> Result<std::process::Output> {
        f.codemap(
            &["--json", "check", "--stdin-json"],
            &serde_json::to_string(&serde_json::json!([{
                "path": "src/billing/invoice.rs",
                "content": content
            }]))?,
        )
    };
    let aliased = propose("use super::Amount;\npub fn zero() -> Amount {\n    Amount(0)\n}\n")?;
    let text = String::from_utf8_lossy(&aliased.stdout);
    if aliased.status.success() || !text.contains("codemap/indirect-import") {
        bail!("a use of a renamed binding must be denied: {text}");
    }
    let direct = propose("use crate::money::Cents;\npub fn zero() -> Cents {\n    Cents(0)\n}\n")?;
    if !direct.status.success() {
        bail!(
            "a use from the declaring module must pass: {}",
            String::from_utf8_lossy(&direct.stdout)
        );
    }
    Ok(())
}

#[test]
fn rust_inline_mod_free_functions_are_functions_not_methods() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write(
        "src/lib.rs",
        "pub fn top_free() {}\npub mod inner {\n    pub fn mod_free() {}\n    pub struct Item;\n    impl Item {\n        pub fn impl_method(&self) {}\n    }\n    pub trait TraitItem {\n        fn trait_method(&self) {}\n    }\n}\n",
    )?;
    f.init()?;
    let hits: SymbolHits = f.json(&["symbols", "_"])?;
    for (name, want_kind) in [
        ("top_free", "function"),
        ("mod_free", "function"),
        ("impl_method", "method"),
        ("trait_method", "method"),
    ] {
        let found = hits
            .hits
            .iter()
            .find(|h| h.name == name)
            .ok_or_else(|| anyhow!("missing symbol {name} in {:?}", hits.hits))?;
        if found.kind != want_kind {
            bail!(
                "{name} must be classified as {want_kind}, got {}",
                found.kind
            );
        }
    }
    let repo_root = std::env::current_dir()?;
    let self_out = Command::new(codemap_bin())
        .current_dir(repo_root)
        .args(["symbols", "lines_map_offsets", "--json"])
        .output()?;
    if !self_out.status.success() {
        bail!(
            "self-repo symbol lookup failed: {}",
            String::from_utf8_lossy(&self_out.stderr)
        );
    }
    let self_hits: SymbolHits = serde_json::from_slice(&self_out.stdout)?;
    let lmo = self_hits
        .hits
        .iter()
        .find(|h| h.name == "lines_map_offsets")
        .ok_or_else(|| anyhow!("lines_map_offsets missing from self repo"))?;
    if lmo.kind != "function" {
        bail!("lines_map_offsets must be a function, got {}", lmo.kind);
    }
    Ok(())
}

#[test]
fn rust_macro_export_and_inline_mod_skeleton_match_spec() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write(
        "src/lib.rs",
        "#[macro_export]\nmacro_rules! pub_mac { () => {}; }\nmacro_rules! priv_mac { () => {}; }\npub mod inline_m {\n    pub fn nested_fn() {}\n}\n",
    )?;
    f.init()?;
    let ctx: FileContext = f.json(&["context", "src/lib.rs"])?;
    let pub_mac = ctx
        .symbols
        .iter()
        .find(|s| s.name == "pub_mac")
        .ok_or_else(|| anyhow!("missing pub_mac"))?;
    let priv_mac = ctx
        .symbols
        .iter()
        .find(|s| s.name == "priv_mac")
        .ok_or_else(|| anyhow!("missing priv_mac"))?;
    if !pub_mac.exported || priv_mac.exported {
        bail!(
            "unexpected macro export flags: pub_mac={}, priv_mac={}",
            pub_mac.exported,
            priv_mac.exported
        );
    }
    let map: RepoMap = f.json(&["map"])?;
    let lib = map
        .files
        .iter()
        .find(|m| m.path == "src/lib.rs")
        .ok_or_else(|| anyhow!("missing src/lib.rs in map"))?;
    if !lib.skeleton.contains("pub_mac") || !lib.skeleton.contains("pub mod inline_m") {
        bail!(
            "expected exported macro and inline mod header in skeleton: {}",
            lib.skeleton
        );
    }
    if lib.skeleton.contains("nested_fn") {
        bail!(
            "nested inline mod items must stay excluded from top-level skeleton: {}",
            lib.skeleton
        );
    }
    Ok(())
}

#[test]
fn rust_inline_module_path_attribute_resolves_nested_mods() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("src/lib.rs", "mod a;\n")?;
    f.write("src/a/mod.rs", "mod b;\n")?;
    f.write(
        "src/a/b.rs",
        "#[path = \"thread_files\"]\nmod thread {\n    #[path = \"tls.rs\"]\n    mod local_data;\n    mod plain_child;\n}\n",
    )?;
    f.write("src/a/thread_files/tls.rs", "pub fn tls() {}\n")?;
    f.write("src/a/thread_files/plain_child.rs", "pub fn child() {}\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let ctx: FileContext = f.json(&["context", "src/a/b.rs"])?;
    for want in [
        "src/a/thread_files/tls.rs",
        "src/a/thread_files/plain_child.rs",
    ] {
        if !ctx.imports.iter().any(|i| i.path == want) {
            bail!(
                "expected inline #[path] mod edge to {want}: {:?}",
                ctx.imports
            );
        }
    }
    Ok(())
}
