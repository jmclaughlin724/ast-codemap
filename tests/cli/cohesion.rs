use crate::support::{Fixture, imports_of};
use anyhow::{Result, anyhow, bail};
use codemap::hooks::policy::ProposedFileArg;
use codemap::render::{Diagnostics, FileContext, SymbolHits};
use std::collections::BTreeSet;
use std::process::Command;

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
        assert!(imports_of(&ctx).contains(&target));
        let report: Diagnostics = f.json(&["diagnostics"])?;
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
            ProposedFileArg::Write {
                path: "src/lib.rs".into(),
                content: "mod units;".into(),
            },
            ProposedFileArg::Write {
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
        let request = serde_json::to_string(&[ProposedFileArg::Write {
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
fn diagnostics_preserve_coverage_and_exact_counts_across_pages() -> Result<()> {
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
    let mut seen = BTreeSet::new();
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
        Command::new("git")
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
