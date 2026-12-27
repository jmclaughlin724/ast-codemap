use crate::support::Fixture;
use crate::support::codemap_bin;
use crate::support::typescript;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::history::Strength;
use codemap::owners::Owned;
use codemap::render::CoupledPair;
use codemap::render::FileContext;
use codemap::render::Impact;
use codemap::render::Ownership;
use codemap::render::ProjectInfo;
use codemap::render::RepoMap;
use codemap::render::SymbolHits;

use std::process::Command;
use tempfile::TempDir;

#[test]
fn extraction_boundaries_require_resolved_edges_and_checked_reports() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write(".codemap.toml", include_str!("../../.codemap.toml"))?;
    f.write(
        "Cargo.toml",
        "[package]\nname='boundary_fixture'\nversion='0.1.0'\nedition='2024'\n",
    )?;
    f.write(
        "src/lib.rs",
        "pub mod facts; pub mod lang; pub mod analysis;",
    )?;
    f.write("src/facts.rs", "pub struct Fact;")?;
    f.write("src/analysis.rs", "pub mod rules;")?;
    f.write("src/analysis/rules.rs", "pub struct Rule;")?;
    for (name, target, allowed) in [
        ("facts::Fact", "src/facts.rs", true),
        ("analysis::rules::Rule", "src/analysis/rules.rs", false),
    ] {
        f.write("src/lang.rs", &format!("use crate::{name};\n"))?;
        let ctx: FileContext = f.json(&["context", "src/lang.rs"])?;
        assert!(crate::support::imports_of(&ctx).contains(&target));
        let report: codemap::render::Diagnostics = f.json(&["diagnostics"])?;
        assert!(report.page.coverage_complete && !report.truncated);
        assert_eq!(report.boundary_violations.is_empty(), allowed);
        if !allowed {
            assert_eq!(
                report.boundary_violations[0].rule,
                "extractors-no-orchestration"
            );
        }
        let checked = f.codemap(&["check", "--json", "src/lang.rs"], "")?;
        assert_eq!(checked.status.success(), allowed);
    }
    Ok(())
}

#[test]
fn impact_selection_expands_directories_without_crossing_boundaries() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write("src/nested/value.ts", "export const v = 1;\n")?;
    f.write("src-2/other.ts", "export const other = 1;\n")?;
    f.write(
        "caller.ts",
        "import { v } from './src/nested/value'; export const x = v;\n",
    )?;
    let root = f.root()?;
    std::os::unix::fs::symlink(root.join("src"), root.join("link"))?;
    let tree: Impact = f.json(&["impact", "./src/", "src/nested"])?;
    assert_eq!(tree.changed, ["src/nested/value.ts"]);
    assert_eq!(tree.direct_dependents, 1);
    assert!(tree.changed_not_indexed.is_empty());
    let absolute = root.join("src");
    let same: Impact = f.json(&["impact", absolute.to_str().ok_or_else(|| anyhow!("path"))?])?;
    assert_eq!(tree, same);
    assert_eq!(tree, f.json::<Impact>(&["impact", "src/nested/value.ts"])?);
    let mixed: Impact = f.json(&["impact", "src", "missing.ts"])?;
    assert_eq!(mixed.changed_not_indexed, ["missing.ts"]);
    assert_eq!(mixed.total_dependents, 1);
    assert!(!mixed.selection_complete);
    assert!(tree.selection_complete);
    assert!(
        String::from_utf8(f.codemap(&["impact", "missing.ts"], "")?.stdout)?
            .contains("incomplete impact")
    );
    let link: Impact = f.json(&["impact", "link"])?;
    assert_eq!(link.changed, ["link"]);
    for alias in ["SRC", "src/nested/VALUE.ts"] {
        let result: Impact = f.json(&["impact", alias])?;
        if root.join(alias).try_exists()? {
            assert_eq!(result, tree, "{alias}");
        } else {
            assert!(!result.selection_complete);
        }
    }
    if !root.join("src/nested/VALUE.ts").try_exists()? {
        f.write("src/nested/VALUE.ts", "export const otherValue = 2;")?;
        let other: Impact = f.json(&["impact", "src/nested/VALUE.ts"])?;
        assert_eq!(other.changed, ["src/nested/VALUE.ts"]);
        assert_eq!(other.total_dependents, 0);
    }
    let unused: Impact = f.json(&["impact", "src-2"])?;
    assert_eq!(unused.total_dependents, 0);
    assert!(unused.changed_not_indexed.is_empty());
    assert!(!f.codemap(&["impact", "../outside"], "")?.status.success());
    Ok(())
}

#[test]
fn impact_selection_completeness_precedes_pagination() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    for i in 0..100 {
        f.write(&format!("tree/file-{i:03}.ts"), "export const value = 1;")?;
    }
    for (path, complete) in [("tree/file-000.ts", true), ("z-missing.ts", false)] {
        let page: Impact = f.json(&["impact", "tree", path, "--max-chars", "1100"])?;
        assert!(page.truncated);
        assert_eq!(page.selection_complete, complete);
    }
    Ok(())
}

#[test]
fn cohesion_span_evidence_is_deterministic_and_excludes_non_implementation() -> Result<()> {
    let f = Fixture::new()?;
    f.write(".gitattributes", "generated.js linguist-generated\n")?;
    let body = "    n += 1;\n".repeat(105);
    let js = format!("export function grow(n) {{\n{body}    return n;\n}}");
    f.write(
        "generated.js",
        &js.replace("grow", "generated").replace("+=", "-="),
    )?;
    f.write(
        "fixtures/mock.js",
        &js.replace("grow", "mock").replace("+=", "*="),
    )?;
    f.write("main.js", &js)?;
    f.write(
        "typed.ts",
        &js.replace("function grow(n)", "const typed = (n: number) =>")
            .replace("+=", "^="),
    )?;
    f.write("module.py", &format!("def bump(n):\n{body}    return n\n"))?;
    f.write(
        "module.go",
        &format!("package main\nfunc Next(n int) int {{\n{body}return n\n}}\n"),
    )?;
    f.write("src/lib.rs", &format!("fn step(mut n: usize) -> usize {{\n{}n\n}}\n#[cfg(test)]\nmod tests {{ fn hidden() {{\n{} }} }}\n", body.repeat(5), "    assert!(true);\n".repeat(110)))?;
    f.init()?;
    let args = [
        "check",
        "main.js",
        "typed.ts",
        "module.py",
        "module.go",
        "src/lib.rs",
        "generated.js",
        "fixtures/mock.js",
    ];
    let first: serde_json::Value = f.json(&args)?;
    let second: serde_json::Value = f.json(&args)?;
    let summary = first["summary"]
        .as_str()
        .ok_or_else(|| anyhow!("missing summary"))?;
    if first != second
        || first["ok"] != true
        || ["grow:", "typed:", "bump:", "Next:", "step:", "review: "]
            .iter()
            .any(|text| !summary.contains(text))
        || [
            "generated.js",
            "fixtures/mock.js",
            "hidden:",
            "separate public surfaces",
        ]
        .iter()
        .any(|text| summary.contains(text))
    {
        bail!("unexpected language evidence: {first} {second}");
    }
    Ok(())
}

#[test]
fn cohesion_filters_new_generated_sources_and_inline_rust_tests() -> Result<()> {
    use codemap::hooks::policy::ProposedFileArg;
    let f = Fixture::new()?;
    f.write(
        ".gitattributes",
        "generated/** linguist-generated\nvendor/** linguist-vendored=true\n",
    )?;
    f.init()?;
    let body = "    n += 1;\n".repeat(101);
    let edits = [
        ProposedFileArg::Write {
            path: "generated/api.js".into(),
            content: format!("export function computed(n) {{\n{body}return n;\n}}"),
        },
        ProposedFileArg::Write {
            path: "vendor/library.py".into(),
            content: format!("def library(n):\n{body}    return n\n"),
        },
        ProposedFileArg::Write {
            path: "generated-local/hand.rs".into(),
            content: format!(
                "#[test]\nfn isolated() {{ let mut n = 0;\n{body}}}\nstruct Checks;\n#[cfg(test)]\nimpl Checks {{ fn scoped() {{ let mut n = 0;\n{body}}} }}\n#[cfg(not(test))]\nfn genuine(mut n: usize) -> usize {{\n{body}n\n}}"
            ),
        },
    ];
    let out = f.codemap(
        &["check", "--json", "--stdin-json"],
        &serde_json::to_string(&edits)?,
    )?;
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let summary = report["summary"]
        .as_str()
        .ok_or_else(|| anyhow!("missing summary"))?;
    if !out.status.success()
        || report["ok"] != true
        || !summary.contains("genuine:")
        || ["computed:", "library:", "isolated:", "scoped:"]
            .iter()
            .any(|name| summary.contains(name))
    {
        bail!("incorrect proposed implementation scope: {report}");
    }
    Ok(())
}

#[test]
fn cohesion_distinguishes_restricted_rust_moves_from_public_expansion() -> Result<()> {
    let f = Fixture::new()?;
    let source = "fn conversion(input: usize) -> usize { input.saturating_add(5) * 100 }";
    f.write("src/lib.rs", source)?;
    f.init()?;
    for (visibility, review) in [("pub(super)", false), ("pub", true)] {
        let edits = [
            codemap::hooks::policy::ProposedFileArg::Write {
                path: "src/lib.rs".into(),
                content: "mod units;".into(),
            },
            codemap::hooks::policy::ProposedFileArg::Write {
                path: "src/units.rs".into(),
                content: format!("{visibility} {source}"),
            },
        ];
        let output = f.codemap(
            &["check", "--json", "--stdin-json"],
            &serde_json::to_string(&edits)?,
        )?;
        let report: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        let summary = report["summary"]
            .as_str()
            .ok_or_else(|| anyhow!("missing summary"))?;
        if !output.status.success()
            || report["ok"] != true
            || summary.contains("review public visibility of conversion") != review
        {
            bail!("wrong visibility evidence for {visibility}: {report}");
        }
    }
    Ok(())
}

#[test]
fn cohesion_uses_resolved_state_and_distinct_consumers_without_veto() -> Result<()> {
    let f = Fixture::new()?;
    f.write("util.ts", "export const padding = 2;")?;
    f.write("left.ts", "import { left } from './api'; left();")?;
    f.write("right.ts", "import { right } from './api'; right();")?;
    f.write(
        "api.ts",
        "export function left() { return 1 } export function right() { return 2 }",
    )?;
    f.init()?;
    for (source, separate) in [
        (
            "export function left() { return 1 } export function right() { return 2 }",
            true,
        ),
        (
            "import { padding } from './util'; export function left() { return padding + 1 } export function right() { return padding - 1 }",
            true,
        ),
        (
            "let count = 0; export function left() { return ++count } export function right() { return count }",
            false,
        ),
        (
            "export function left() { return missing() } export function right() { return 2 }",
            false,
        ),
        (
            "export function left() { return 1 } export function right() { return left() + 2 }",
            false,
        ),
        (
            "export function left() { return 1 } export function right(left: number) { return left + 2 }",
            true,
        ),
    ] {
        let request = serde_json::to_string(&[codemap::hooks::policy::ProposedFileArg::Write {
            path: "api.ts".into(),
            content: source.into(),
        }])?;
        let result = f.codemap(&["check", "--json", "--stdin-json"], &request)?;
        let report: serde_json::Value = serde_json::from_slice(&result.stdout)?;
        let summary = report["summary"]
            .as_str()
            .ok_or_else(|| anyhow!("missing summary"))?;
        if !result.status.success()
            || report["ok"] != true
            || summary.contains("separate public surfaces") != separate
            || (separate && (!summary.contains("left.ts") || !summary.contains("right.ts")))
        {
            bail!("incorrect cohesion evidence for {source}: {report}");
        }
    }
    Ok(())
}

#[test]
fn cohesion_uses_proposed_callers_instead_of_stale_imports() -> Result<()> {
    use codemap::hooks::policy::ProposedFileArg;
    let f = Fixture::new()?;
    let api = "export function left() { return 1 } export function right() { return 2 }";
    f.write("api.js", api)?;
    f.write("left.js", "import {left} from './api'; left();")?;
    f.write("right.js", "import {right} from './api'; right();")?;
    f.init()?;
    for (caller, separate) in [
        (None, false),
        (
            Some("import {left,right} from './api'; left(); right();"),
            false,
        ),
        (Some("import {right} from './api'; right();"), true),
    ] {
        let mut edits = vec![
            ProposedFileArg::Write {
                path: "api.js".into(),
                content: api.into(),
            },
            ProposedFileArg::Delete {
                path: "right.js".into(),
                content: (),
            },
        ];
        if let Some(content) = caller {
            edits.push(ProposedFileArg::Write {
                path: "replacement.js".into(),
                content: content.into(),
            });
        }
        let out = f.codemap(
            &["check", "--json", "--stdin-json"],
            &serde_json::to_string(&edits)?,
        )?;
        let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        let summary = report["summary"]
            .as_str()
            .ok_or_else(|| anyhow!("missing summary"))?;
        if !out.status.success()
            || report["ok"] != true
            || summary.contains("separate public surfaces") != separate
            || summary.contains("right.js")
            || (separate && !summary.contains("replacement.js"))
        {
            bail!("stale proposed consumers: {report}");
        }
    }
    Ok(())
}

#[test]
fn cohesion_checks_unchanged_provider_when_only_consumers_change() -> Result<()> {
    use codemap::hooks::policy::ProposedFileArg;
    let f = Fixture::new()?;
    f.write(".gitattributes", "generated/** linguist-generated\n")?;
    f.write(
        "api.js",
        "export function left() { return 1 } export function right() { return 2 }",
    )?;
    f.write("first.js", "import {left} from './api'; left();")?;
    f.init()?;
    for (dir, expected) in [
        ("generated", false),
        ("fixtures", false),
        ("__tests__", false),
        ("fixtures-next", true),
        ("__tests__-next", true),
        ("generated-local", true),
    ] {
        let path = format!("{dir}/second.js");
        let edit = ProposedFileArg::Write {
            path: path.clone(),
            content: "import {right} from '../api'; right();".into(),
        };
        let out = f.codemap(
            &["check", "--json", "--stdin-json"],
            &serde_json::to_string(&[edit])?,
        )?;
        let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        let summary = report["summary"]
            .as_str()
            .ok_or_else(|| anyhow!("missing summary"))?;
        if !out.status.success()
            || report["ok"] != true
            || report["checked_paths"] != serde_json::json!([path])
            || summary.contains("separate public surfaces") != expected
            || (expected
                && !["api.js", "first.js", &path]
                    .iter()
                    .all(|s| summary.contains(s)))
        {
            bail!("incorrect provider evidence for {dir}: {report}");
        }
    }
    Ok(())
}

#[test]
fn file_context_reports_dependents_tests_owners_and_generated_files() -> Result<()> {
    let f = typescript()?;
    let c: FileContext = f.json(&["context", "src/a.ts"])?;
    let dependents: Vec<&str> = c.dependents.iter().map(|d| d.path.as_str()).collect();
    if dependents != vec!["src/a.test.ts", "src/b.ts"] {
        bail!("unexpected dependents: {dependents:?}");
    }
    if c.tests != vec!["src/a.test.ts".to_string()] {
        bail!("unexpected tests: {:?}", c.tests);
    }
    if c.package.as_deref() != Some("package.json") {
        bail!("unexpected package: {:?}", c.package);
    }
    if c.generated {
        bail!("src/a.ts must not be marked generated");
    }
    if c.codeowners
        != Some(Owned {
            owners: vec!["@org/all".to_string()],
            pattern: "*".to_string(),
        })
    {
        bail!("unexpected codeowners: {:?}", c.codeowners);
    }
    if c.main_developer.as_ref().map(|m| m.name.as_str()) != Some("Ada") {
        bail!("unexpected main_developer: {:?}", c.main_developer);
    }

    let db: FileContext = f.json(&["context", "src/db/query.ts"])?;
    if db.codeowners
        != Some(Owned {
            owners: vec!["@org/db".to_string()],
            pattern: "/src/db/".to_string(),
        })
    {
        bail!("unexpected db codeowners: {:?}", db.codeowners);
    }

    let generated: FileContext = f.json(&["context", "src/gen/schema.ts"])?;
    if !generated.generated {
        bail!("src/gen/schema.ts must be marked generated");
    }
    let map: RepoMap = f.json(&["map"])?;
    if map.files.iter().any(|m| m.path == "src/gen/schema.ts") {
        bail!("generated files must stay out of the map: {:?}", map.files);
    }
    Ok(())
}

#[test]
fn repo_map_cuts_the_first_skeleton_to_fit_a_small_budget() -> Result<()> {
    let f = typescript()?;
    let mut full: RepoMap = f.json(&["map", "--max-chars", "1000000"])?;
    let first = full
        .files
        .first()
        .ok_or_else(|| anyhow!("empty full repo map"))?;
    let first_path = first.path.clone();
    let first_skel = first.skeleton.clone();
    if first_skel.lines().count() < 2 {
        bail!("fixture: top file needs a multi-line skeleton, got: {first_skel:?}");
    }
    let first_json_len = serde_json::to_string(first)?.len();
    full.files.clear();
    let limited: RepoMap = f.json(&["map", "--limit", "1"])?;
    full.page.next_cursor = Some(
        limited
            .page
            .next_cursor
            .ok_or_else(|| anyhow!("missing continuation for ranked files"))?,
    );
    let header = serde_json::to_string(&full)?.len();
    let budget = header + first_json_len - 1;
    let map: RepoMap = f.json(&["map", "--max-chars", &budget.to_string()])?;
    if map.files.len() != 1 {
        bail!("expected 1 file, got {}", map.files.len());
    }
    if map.files[0].path != first_path {
        bail!("expected top path {first_path}, got {}", map.files[0].path);
    }
    if !map.files[0].truncated {
        bail!("expected truncated=true");
    }
    if !first_skel.starts_with(&map.files[0].skeleton) {
        bail!("truncated skeleton must be a prefix of the full skeleton");
    }
    if serde_json::to_string(&map)?.len() > budget {
        bail!("serialized map exceeds budget {budget}");
    }
    if map.omitted_files + 1 != map.indexed_files {
        bail!(
            "omitted ({}) + 1 != indexed ({})",
            map.omitted_files,
            map.indexed_files
        );
    }
    Ok(())
}

#[test]
fn ownership_reports_code_maat_coupling() -> Result<()> {
    let f = typescript()?;
    for i in 0..5 {
        f.write(
            "src/a.ts",
            &format!(
                "import {{ b }} from \"./b\";\nexport const a = (): number => b + {i};\nexport function twice(): number {{\n  return a() * 2;\n}}\n"
            ),
        )?;
        f.write(
            "src/b.ts",
            &format!(
                "import {{ a }} from \"./a\";\nexport const b = {i};\nexport function useA(): number {{\n  return a();\n}}\n"
            ),
        )?;
        f.commit_all("Ada", &format!("change {i}"))?;
    }
    f.write("src/db/query.ts", "export const query = 2;\n")?;
    f.commit_all("Bob", "db")?;
    let o: Ownership = f.json(&["owners"])?;
    if o.couplings
        != vec![CoupledPair {
            a: "src/a.ts".to_string(),
            b: "src/b.ts".to_string(),
            strength: Strength {
                degree: 100,
                shared_revisions: 6,
                average_revisions: 6,
            },
        }]
    {
        bail!("unexpected couplings: {:?}", o.couplings);
    }
    let db: FileContext = f.json(&["context", "src/db/query.ts"])?;
    if db.revisions != 2 {
        bail!("expected 2 revisions, got {}", db.revisions);
    }
    let dev = db
        .main_developer
        .ok_or_else(|| anyhow!("missing main_developer"))?;
    if dev.revisions != 1 || dev.total_revisions != 2 {
        bail!("unexpected main_developer: {dev:?}");
    }
    Ok(())
}

#[test]
fn project_info_reads_manifest_runner_and_scripts() -> Result<()> {
    let f = typescript()?;
    let p: ProjectInfo = f.json(&["project"])?;
    let m = p
        .manifests
        .first()
        .ok_or_else(|| anyhow!("missing manifests[0]"))?;
    if m.path != "package.json"
        || m.name.as_deref() != Some("fixture")
        || m.runner.as_deref() != Some("pnpm")
        || m.scripts.first().map(|s| s.name.as_str()) != Some("test")
        || m.entry_points != vec!["exports .".to_string(), "exports ./db".to_string()]
        || m.error.is_some()
    {
        bail!("unexpected manifest: {m:?}");
    }
    if p.git.branch.as_deref() != Some("main") {
        bail!("unexpected git branch: {:?}", p.git.branch);
    }
    Ok(())
}

#[test]
fn an_unreadable_manifest_is_reported_on_its_own_entry() -> Result<()> {
    let f = typescript()?;
    f.write("pkg/package.json", "{ not json")?;
    f.commit_all("Ada", "broken manifest")?;
    let p: ProjectInfo = f.json(&["project"])?;
    let broken = p
        .manifests
        .iter()
        .find(|m| m.path == "pkg/package.json")
        .ok_or_else(|| anyhow!("missing pkg/package.json entry"))?;
    if !broken
        .error
        .as_deref()
        .unwrap_or_default()
        .contains("parsing pkg/package.json")
    {
        bail!("unexpected broken manifest entry: {broken:?}");
    }
    if p.manifests.first().and_then(|m| m.name.as_deref()) != Some("fixture") {
        bail!("unexpected root manifest: {:?}", p.manifests.first());
    }
    Ok(())
}

#[test]
fn a_bin_field_the_reader_refuses_is_the_manifest_error() -> Result<()> {
    let f = Fixture::new()?;
    f.write("package.json", r#"{"bin":"cli.js"}"#)?;
    f.write("cli.js", "export const run = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let proj: ProjectInfo = f.json(&["project"])?;
    let npm = proj
        .manifests
        .iter()
        .find(|m| m.path == "package.json")
        .ok_or_else(|| anyhow!("missing package.json manifest: {:?}", proj.manifests))?;
    if !npm
        .error
        .as_deref()
        .is_some_and(|e| e.starts_with("reading the bin field of package.json"))
    {
        bail!("expected the bin error: {npm:?}");
    }
    Ok(())
}

#[test]
fn repo_map_focus_filters_files_and_bounds_giant_skeletons() -> Result<()> {
    let f = Fixture::new()?;
    let big_types: String = (0..120)
        .map(|i| {
            format!(
                "export type BigRecord{i} = {{ fieldA: string; fieldB: number; index: {i} }};\n"
            )
        })
        .collect();
    f.write("packages/other/shared.ts", "export const shared = 1;\n")?;
    f.write("packages/core/src/big.ts", &big_types)?;
    f.write(
        "packages/core/src/mid.ts",
        "import { shared } from '../../other/shared';\nimport type { BigRecord0 } from './big';\nexport const mid = (x: BigRecord0) => [x, shared];\n",
    )?;
    f.write(
        "packages/core/src/leaf.ts",
        "import { mid } from './mid';\nimport type { BigRecord1 } from './big';\nexport const leaf = (x: BigRecord1) => [x, mid];\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let map: RepoMap = f.json(&[
        "map",
        "--focus",
        "packages/core/src",
        "--limit",
        "3",
        "--max-chars",
        "8000",
    ])?;
    if map.files.len() != 3 {
        bail!("all 3 in-focus files must fit: {:?}", map.files);
    }
    if !map
        .files
        .iter()
        .all(|m| m.path.starts_with("packages/core/src/"))
    {
        bail!(
            "focus must filter out packages/other/shared.ts: {:?}",
            map.files
        );
    }
    let big = map
        .files
        .iter()
        .find(|m| m.path == "packages/core/src/big.ts")
        .ok_or_else(|| anyhow!("missing big.ts"))?;
    if !big.truncated || big.importers != 2 || big.transitive_dependents != 2 {
        bail!("unexpected big.ts entry: {big:?}");
    }
    Ok(())
}

#[test]
fn symbol_search_filters_exported_and_path_prefix_and_excludes_require_bindings() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "pkg/a/env.js",
        "const depEnv = require('./other');\nfunction privateEnv() { return depEnv; }\nfunction PublicEnv() {}\nmodule.exports = { PublicEnv };\n",
    )?;
    f.write("pkg/a/other.js", "module.exports = 1;\n")?;
    f.write(
        "pkg/b/env.ts",
        "export class BetaEnv {}\nconst localBetaEnv = 1;\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let all: SymbolHits = f.json(&["symbols", "Env"])?;
    if all.hits.iter().any(|h| h.name == "depEnv") {
        bail!("require binding must be excluded: {:?}", all.hits);
    }
    if all.total_hits != 4 {
        bail!("expected 4 hits, got {}", all.total_hits);
    }

    let exp: SymbolHits = f.json(&["symbols", "Env", "--exported-only"])?;
    if exp.total_hits != 2 || !exp.hits.iter().all(|h| h.exported) {
        bail!("unexpected exported hits: {exp:?}");
    }

    let scoped: SymbolHits = f.json(&[
        "symbols",
        "Env",
        "--path-prefix",
        "pkg/b",
        "--exported-only",
    ])?;
    if scoped.total_hits != 1 || scoped.hits.first().map(|h| h.name.as_str()) != Some("BetaEnv") {
        bail!("unexpected scoped hits: {scoped:?}");
    }
    Ok(())
}

#[test]
fn queries_refuse_filters_they_cannot_apply() -> Result<()> {
    let f = typescript()?;
    for args in [
        vec!["symbols", "a", "--path-prefix", "../x"],
        vec!["owners", "../x"],
        vec!["diagnostics", "../x"],
        vec!["map", "--focus", "../x"],
    ] {
        let out = f.codemap(&args, "")?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.success() || !stderr.contains("../x is not a path inside") {
            bail!(
                "codemap {args:?} must refuse ../x, got {}: {stderr}",
                out.status
            );
        }
    }
    let root = f.root()?;
    let root = root
        .to_str()
        .ok_or_else(|| anyhow!("the fixture root is not UTF-8"))?;
    let whole: SymbolHits = f.json(&["symbols", "a"])?;
    for prefix in [".", root] {
        let same: SymbolHits = f.json(&["symbols", "a", "--path-prefix", prefix])?;
        if same.total_hits != whole.total_hits {
            bail!(
                "--path-prefix {prefix} must mean the whole work tree: {} hits, not {}",
                same.total_hits,
                whole.total_hits
            );
        }
    }
    let impact = f.codemap(&["impact", "--base", "HEAD", "src/a.ts"], "")?;
    let stderr = String::from_utf8_lossy(&impact.stderr);
    if impact.status.success() || !stderr.contains("applies only without paths") {
        bail!("impact must refuse --base with paths: {stderr}");
    }
    let kind = f.codemap(&["symbols", "a", "--kind", "widget"], "")?;
    let stderr = String::from_utf8_lossy(&kind.stderr);
    if kind.status.success()
        || !stderr.contains("namespace")
        || stderr.contains("materialized_view")
    {
        bail!("--kind must refuse an unknown kind and list live kinds only: {stderr}");
    }
    let functions: SymbolHits = f.json(&["symbols", "twice", "--kind", "function"])?;
    if functions.total_hits != 1 {
        bail!("--kind function must find twice: {functions:?}");
    }
    Ok(())
}

#[test]
fn cli_reports_setup_for_an_unconfigured_non_git_directory() -> Result<()> {
    let f = Fixture::new()?;
    let elsewhere = TempDir::new()?;
    let path_str = elsewhere
        .path()
        .to_str()
        .ok_or_else(|| anyhow!("non-utf8 tempdir"))?;
    let out = f.codemap(&["--root", path_str, "map"], "")?;
    if out.status.code() != Some(1) {
        bail!("expected exit code 1, got {:?}", out.status.code());
    }
    let error = String::from_utf8_lossy(&out.stderr);
    if !error.contains("codemap init --local")
        || !error.contains("`codemap init`")
        || elsewhere.path().join(".codemap").try_exists()?
    {
        bail!("unexpected setup guidance: {error}");
    }
    Ok(())
}

#[test]
fn direct_dependents_matches_importers_and_never_exceeds_transitive() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    f.write("src/lib.rs", "pub mod child;\npub mod consumer;\n")?;
    f.write("src/child.rs", "pub fn answer() -> u32 { 42 }\n")?;
    f.write(
        "src/consumer.rs",
        "use crate::child::answer;\npub fn run() -> u32 { answer() }\n",
    )?;
    f.init()?;

    let map: RepoMap = f.json(&["map", "--limit", "50", "--max-chars", "100000"])?;
    for mf in &map.files {
        let ctx: FileContext = f.json(&["context", &mf.path])?;
        let imp: Impact = f.json(&["impact", &mf.path])?;
        if ctx.direct_dependents != mf.importers {
            bail!(
                "{}: file_context.direct_dependents ({}) != repo_map.importers ({})",
                mf.path,
                ctx.direct_dependents,
                mf.importers
            );
        }
        if ctx.direct_dependents > ctx.transitive_dependents {
            bail!(
                "{}: direct_dependents ({}) > transitive_dependents ({})",
                mf.path,
                ctx.direct_dependents,
                ctx.transitive_dependents
            );
        }
        if ctx.transitive_dependents != imp.total_dependents {
            bail!(
                "{}: file_context.transitive_dependents ({}) != impact.total_dependents ({})",
                mf.path,
                ctx.transitive_dependents,
                imp.total_dependents
            );
        }
    }

    let child_ctx: FileContext = f.json(&["context", "src/child.rs"])?;
    if child_ctx.direct_dependents != 1 || child_ctx.transitive_dependents != 1 {
        bail!(
            "src/child.rs must count only propagating consumer (not mod declaration): direct={}, transitive={}",
            child_ctx.direct_dependents,
            child_ctx.transitive_dependents
        );
    }

    let repo_root = std::env::current_dir()?;
    let gen_out = Command::new(codemap_bin())
        .current_dir(repo_root)
        .args(["context", "src/generated.rs", "--json"])
        .output()?;
    if !gen_out.status.success() {
        bail!(
            "self-repo context failed: {}",
            String::from_utf8_lossy(&gen_out.stderr)
        );
    }
    let gen_ctx: FileContext = serde_json::from_slice(&gen_out.stdout)?;
    if gen_ctx.direct_dependents > gen_ctx.transitive_dependents {
        bail!(
            "self-repo src/generated.rs direct_dependents ({}) > transitive_dependents ({})",
            gen_ctx.direct_dependents,
            gen_ctx.transitive_dependents
        );
    }
    Ok(())
}

#[test]
fn file_context_tests_excludes_unimported_same_stem_test_and_schema_matches() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/foo.ts", "export const value = 1;\n")?;
    f.write(
        "src/foo.test.ts",
        "import { test } from 'node:test';\ntest('unlinked', () => {});\n",
    )?;
    f.write(
        "src/linked.test.ts",
        "import { test } from 'node:test';\nimport { value } from './foo';\ntest('linked', () => { void value; });\n",
    )?;
    f.init()?;
    let ctx: FileContext = f.json(&["context", "src/foo.ts"])?;
    if ctx.tests.iter().any(|t| t == "src/foo.test.ts") {
        bail!(
            "unimported same-stem src/foo.test.ts must not appear in tests: {:?}",
            ctx.tests
        );
    }
    if !ctx.tests.iter().any(|t| t == "src/linked.test.ts") {
        bail!(
            "importing test src/linked.test.ts must appear in tests: {:?}",
            ctx.tests
        );
    }
    let schema = std::fs::read_to_string(
        std::env::current_dir()?.join("docs/_generated/tools/file_context.output.schema.json"),
    )?;
    if schema.contains("same stem") {
        bail!("file_context.output.schema.json still claims same-stem test matching");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn cli_survives_deleted_process_cwd_with_absolute_root() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.commit_all("Ada", "init")?;
    f.init()?;
    let repo_root = f.root()?;
    let doomed = TempDir::new()?;
    let doomed_path = doomed.path().join("ephemeral");
    std::fs::create_dir_all(&doomed_path)?;
    let mut cmd = Command::new("sh");
    f.isolate(&mut cmd);
    let out = cmd
        .arg("-c")
        .arg("cd \"$1\" && rmdir \"$1\" && \"$2\" map --root \"$3\" --json")
        .arg("sh")
        .arg(&doomed_path)
        .arg(codemap_bin())
        .arg(&repo_root)
        .output()?;
    if !out.status.success() {
        bail!(
            "codemap map with absolute --root failed under deleted cwd: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let map: RepoMap = serde_json::from_slice(&out.stdout)?;
    if map.files.is_empty() {
        bail!("expected indexed files from codemap map");
    }
    Ok(())
}

#[test]
fn diagnostics_preserve_coverage_and_exact_counts_across_pages() -> Result<()> {
    use codemap::render::Diagnostics;
    let f = Fixture::new()?;
    f.init()?;
    f.write("tsconfig.json", r#"{"extends":"./missing.json"}"#)?;
    f.write("owner.ts", "export const source = 1;\n")?;
    std::fs::write(f.root()?.join("broken.ts"), [255, 254, 0])?;
    for i in 0..80 {
        f.write(&format!("page{i}.ts"), "export * from './owner';\n")?;
    }
    let all: Diagnostics = f.json(&["diagnostics"])?;
    if all.truncated
        || all.page.coverage_complete
        || all.page.unparsed_count != 1
        || all.indirections.len() != 80
        || !all
            .page
            .index_notes
            .iter()
            .any(|n| n.contains("missing.json"))
    {
        bail!("wrong full diagnostics: {all:?}");
    }
    let mut page: Diagnostics = f.json(&["diagnostics", "--max-chars", "2500"])?;
    let mut entries = Vec::new();
    let mut unparsed = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    loop {
        if !page.truncated
            || page.page.coverage_complete
            || page.page.index_notes != all.page.index_notes
            || page.page.unparsed_count != 1
            || page.page.totals.get("indirections") != Some(&80)
            || page.page.omitted.get("indirections") != Some(&(80 - page.indirections.len()))
            || page.page.required_max_chars.is_some()
            || serde_json::to_string(&page)?.chars().count() > 2500
        {
            bail!("bad diagnostic page: {page:?}");
        }
        entries.extend(page.indirections);
        unparsed.extend(page.unparsed_files);
        let Some(cursor) = page.page.next_cursor else {
            break;
        };
        if !seen.insert(cursor.clone()) || entries.len() > all.indirections.len() {
            bail!("non-progressing diagnostic cursor");
        }
        page = f.json(&["diagnostics", "--max-chars", "2500", "--cursor", &cursor])?;
    }
    if seen.is_empty() || entries != all.indirections || unparsed != all.unparsed_files {
        bail!("lost or repeated diagnostics");
    }
    let symbols: SymbolHits = f.json(&["symbols", "unmatched"])?;
    if symbols.truncated
        || symbols.page.coverage_complete
        || symbols.page.index_notes != all.page.index_notes
    {
        bail!("negative search hid index limitations: {symbols:?}");
    }
    Ok(())
}

#[test]
fn oversized_manifest_reports_retry_budget_without_a_loop() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    let command = "x".repeat(30000);
    f.write(
        "package.json",
        &format!(r#"{{"scripts":{{"build":"{command}"}}}}"#),
    )?;
    let small: ProjectInfo = f.json(&["project", "--max-chars", "2000"])?;
    if !small.truncated
        || !small.page.coverage_complete
        || !small.manifests.is_empty()
        || small.page.next_cursor.is_some()
        || small.page.totals.get("manifests") != Some(&1)
        || small.page.omitted.get("manifests") != Some(&1)
    {
        bail!("oversized manifest vanished: {small:?}");
    }
    let required = small
        .page
        .required_max_chars
        .ok_or_else(|| anyhow!("no retry budget"))?;
    let retry: ProjectInfo = f.json(&["project", "--max-chars", &required.to_string()])?;
    if retry
        .manifests
        .first()
        .and_then(|m| m.scripts.first())
        .map(|s| &s.command)
        != Some(&command)
    {
        bail!("retry did not return full manifest");
    }
    Ok(())
}

#[test]
fn check_base_compares_immutable_commit_history_and_fails_closed() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write(
        "src/base.ts",
        "export function computeTotal(values: number[]): number {\n  let sum = 0;\n  for (const v of values) {\n    sum += v;\n  }\n  return sum;\n}\n",
    )?;
    f.write("src/removed.ts", "export const removedValue = 1;\n")?;
    f.write(
        "src/caller.ts",
        "import { removedValue } from './removed';\nexport const used = removedValue;\n",
    )?;
    f.commit_all("Ada", "base")?;
    let base_sha = String::from_utf8(
        std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(f.root()?)
            .output()?
            .stdout,
    )?
    .trim()
    .to_owned();

    f.write(
        "src/dup.ts",
        "export function computeClone(values: number[]): number {\n  let sum = 0;\n  for (const v of values) {\n    sum += v;\n  }\n  return sum;\n}\n",
    )?;
    std::fs::remove_file(f.root()?.join("src/removed.ts"))?;
    f.commit_all("Ada", "introduce clone and delete imported module")?;

    let clean_check = f.codemap(&["check", "--json"], "")?;
    let clean_report: serde_json::Value = serde_json::from_slice(&clean_check.stdout)?;
    if !clean_check.status.success() || clean_report["ok"] != true {
        bail!("clean working tree check without --base should pass: {clean_report}");
    }

    let base_check = f.codemap(&["check", "--base", &base_sha, "--json"], "")?;
    let base_report: serde_json::Value = serde_json::from_slice(&base_check.stdout)?;
    let diags = base_report["diagnostics"]
        .as_array()
        .ok_or_else(|| anyhow!("missing diagnostics array"))?;
    let has_clone = diags.iter().any(|d| {
        d["code"] == "codemap/duplicate-body"
            && d["source"] == "codemap"
            && d["message"]
                .as_str()
                .is_some_and(|m| m.contains("computeClone"))
    });
    let has_broken_caller = diags.iter().any(|d| {
        d["code"] == "codemap/unresolved-import"
            && d["message"]
                .as_str()
                .is_some_and(|m| m.contains("./removed"))
    });
    if base_check.status.success() || base_report["ok"] != false || !has_clone || !has_broken_caller
    {
        bail!("--base missed clone or broken caller: {base_report}");
    }

    for invalid_args in [
        vec!["check", "--base", ""],
        vec![
            "check",
            "--base",
            "0000000000000000000000000000000000000000",
        ],
        vec!["check", "--base", &base_sha, "src/dup.ts"],
    ] {
        let out = f.codemap(&invalid_args, "")?;
        if out.status.success() {
            bail!("invalid --base invocation should fail closed: {invalid_args:?}");
        }
    }
    Ok(())
}
