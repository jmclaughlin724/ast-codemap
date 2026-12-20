use crate::support::Fixture;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::render::BoundaryViolation;
use codemap::render::Diagnostics;
use codemap::render::FileContext;
use codemap::render::Impact;
use codemap::render::ProjectInfo;
use codemap::render::SymbolHits;
use codemap::render::UnresolvedImport;
use std::path::Path;

#[test]
fn go_exports_follow_identifier_case() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.mod", "module example.com/fixture\n\ngo 1.22\n")?;
    f.write(
        "main.go",
        "package main\n\nfunc Exported() {}\n\nfunc local() {}\n\nfunc main() { local() }\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let hits: SymbolHits = f.json(&["symbols", "Exported"])?;
    if hits.hits.first().map(|h| h.exported) != Some(true) {
        bail!("expected Exported to be exported: {:?}", hits.hits);
    }
    let hits: SymbolHits = f.json(&["symbols", "local"])?;
    if hits.hits.first().map(|h| h.exported) != Some(false) {
        bail!("expected local to be non-exported: {:?}", hits.hits);
    }
    Ok(())
}

#[test]
fn go_imports_cycles_boundaries_tests_and_manifest_metadata() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.mod", "module example.com/app\n\ngo 1.23\n")?;
    f.write(
        "cmd/app/main.go",
        "package main\n\nimport (\n\t\"fmt\"\n\t\"example.com/app/internal/auth\"\n\t\"example.com/app/internal/missing\"\n)\n\nfunc main() { fmt.Println(auth.Check()) }\n",
    )?;
    f.write(
        "internal/auth/token.go",
        "package auth\n\nimport \"example.com/app/internal/db\"\n\nfunc Check() bool { return db.Ok() }\n",
    )?;
    f.write(
        "internal/auth/token_test.go",
        "package auth\n\nimport \"testing\"\n\nfunc TestCheck(t *testing.T) { Check() }\n",
    )?;
    f.write(
        "internal/db/db.go",
        "package db\n\nfunc Ok() bool { return true }\n",
    )?;
    f.init()?;
    let cfg = std::fs::read_to_string(f.repo.path().join(".codemap.toml"))?;
    f.write(
        ".codemap.toml",
        &format!(
            "{}\n[[boundaries]]\nname = \"auth-no-db\"\nfrom = [\"internal/auth/**\"]\ndeny = [\"internal/db/**\"]\n",
            cfg.replace("boundaries = []\n", "")
        ),
    )?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if d.boundary_violations
        != vec![BoundaryViolation {
            rule: "auth-no-db".to_string(),
            from: "internal/auth/token.go".to_string(),
            to: "internal/db/db.go".to_string(),
            line: 3,
            chain: Vec::new(),
        }]
    {
        bail!(
            "unexpected go boundary violations: {:?}",
            d.boundary_violations
        );
    }
    if d.unresolved_imports
        != vec![UnresolvedImport {
            path: "cmd/app/main.go".to_string(),
            specifier: "example.com/app/internal/missing".to_string(),
            line: 6,
        }]
    {
        bail!(
            "unexpected go unresolved imports: {:?}",
            d.unresolved_imports
        );
    }

    let imp: Impact = f.json(&["impact", "internal/db/db.go"])?;
    if !imp
        .tests
        .contains(&"internal/auth/token_test.go".to_string())
    {
        bail!("missing token_test.go in {:?}", imp.tests);
    }
    let proj: ProjectInfo = f.json(&["project"])?;
    let manifest = proj
        .manifests
        .first()
        .ok_or_else(|| anyhow!("missing go.mod manifest"))?;
    if manifest.name.as_deref() != Some("example.com/app") {
        bail!("unexpected go mod name: {:?}", manifest.name);
    }
    if manifest.entry_points != vec!["main: cmd/app".to_string()] {
        bail!("unexpected go main package: {:?}", manifest.entry_points);
    }
    Ok(())
}

#[test]
fn a_go_test_function_outside_a_test_file_is_package_code() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.mod", "module example.com/app\n\ngo 1.23\n")?;
    f.write(
        "main.go",
        "package main\n\nimport \"example.com/app/db\"\n\nfunc main() { db.Open() }\n",
    )?;
    f.write(
        "db/db.go",
        "package db\n\nfunc Open() {}\n\n// TestConnection checks a live connection; it is not a Go test.\nfunc TestConnection() bool { return true }\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if !d.unresolved_imports.is_empty() {
        bail!("unexpected unresolved imports: {:?}", d.unresolved_imports);
    }
    let ctx: FileContext = f.json(&["context", "main.go"])?;
    if !ctx.imports.iter().any(|i| i.path == "db/db.go") {
        bail!("main.go must import db/db.go: {:?}", ctx.imports);
    }
    Ok(())
}

#[test]
fn a_go_mod_that_does_not_parse_is_an_index_note() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.mod", "module\n")?;
    f.write("main.go", "package main\n\nfunc main() {}\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if !d
        .page
        .index_notes
        .iter()
        .any(|n| n.starts_with("go.mod files that could not be read") && n.contains("go.mod: "))
    {
        bail!("expected a note for go.mod: {:?}", d.page.index_notes);
    }
    Ok(())
}

#[test]
fn go_work_behavior_matches_project_info_documentation() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.work", "go 1.24\n\nuse ./app\n")?;
    f.write("app/go.mod", "module example.com/app\n\ngo 1.24\n")?;
    f.write("app/main.go", "package main\nfunc main() {}\n")?;
    f.init()?;
    let info: ProjectInfo = f.json(&["project"])?;
    let work = info
        .manifests
        .iter()
        .find(|m| m.path == "go.work")
        .ok_or_else(|| {
            anyhow!(
                "expected go.work in project manifests: {:?}",
                info.manifests
            )
        })?;
    if work.error.is_some() || work.members != vec!["app".to_string()] {
        bail!("expected go.work to parse with members [\"app\"]: {work:?}");
    }
    if !info
        .manifests
        .iter()
        .any(|m| m.path == "app/go.mod" && m.error.is_none())
    {
        bail!("expected app/go.mod to parse cleanly: {:?}", info.manifests);
    }
    let doc = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/_generated/tools/_project_info.md"),
    )?;
    if !doc.contains("go.work") {
        bail!("_project_info.md must advertise supported go.work: {doc}");
    }
    Ok(())
}

#[test]
fn go_work_use_and_replace_decide_workspace_import_targets() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "go.work",
        "go 1.24\n\nuse (\n\t./app\n\t./lib\n)\n\nreplace example.com/shared => ./lib_v2\n",
    )?;
    f.write(
        "app/go.mod",
        "module example.com/app\n\ngo 1.24\n\nreplace example.com/shared => ../lib_v1\n",
    )?;
    f.write(
        "app/main.go",
        "package main\n\nimport (\n\t\"example.com/lib/util\"\n\t\"example.com/shared/api\"\n\t\"example.com/unused/pkg\"\n)\n\nfunc main() {\n\tutil.Run()\n\tapi.Call()\n\tpkg.Ignored()\n}\n",
    )?;
    f.write("lib/go.mod", "module example.com/lib\n\ngo 1.24\n")?;
    f.write("lib/util/util.go", "package util\n\nfunc Run() {}\n")?;
    f.write("lib_v1/go.mod", "module example.com/shared\n\ngo 1.24\n")?;
    f.write("lib_v1/api/api.go", "package api\n\nfunc Call() {}\n")?;
    f.write("lib_v2/go.mod", "module example.com/shared\n\ngo 1.24\n")?;
    f.write("lib_v2/api/api.go", "package api\n\nfunc Call() {}\n")?;
    f.write("unused/go.mod", "module example.com/unused\n\ngo 1.24\n")?;
    f.write("unused/pkg/pkg.go", "package pkg\n\nfunc Ignored() {}\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let ctx: FileContext = f.json(&["context", "app/main.go"])?;
    if !ctx.imports.iter().any(|i| i.path == "lib/util/util.go") {
        bail!(
            "expected go.work use module edge to lib/util/util.go: {:?}",
            ctx.imports
        );
    }
    if !ctx.imports.iter().any(|i| i.path == "lib_v2/api/api.go") {
        bail!(
            "expected go.work replace edge to lib_v2/api/api.go: {:?}",
            ctx.imports
        );
    }
    if ctx.imports.iter().any(|i| i.path == "lib_v1/api/api.go") {
        bail!(
            "go.work replace must override go.mod replace to lib_v1: {:?}",
            ctx.imports
        );
    }
    if ctx.imports.iter().any(|i| i.path == "unused/pkg/pkg.go") {
        bail!(
            "module omitted from go.work use must not resolve as a workspace module: {:?}",
            ctx.imports
        );
    }
    if !ctx
        .external_imports
        .iter()
        .any(|ext| ext == "example.com/unused/pkg")
    {
        bail!(
            "module omitted from go.work use must be external: {:?}",
            ctx.external_imports
        );
    }

    let broken = Fixture::new()?;
    broken.write("go.work", "use (\n")?;
    broken.write("app/go.mod", "module example.com/app\n\ngo 1.24\n")?;
    broken.write("app/main.go", "package main\n\nfunc main() {}\n")?;
    broken.init()?;
    broken.commit_all("Ada", "initial")?;
    let diag: Diagnostics = broken.json(&["diagnostics"])?;
    if !diag
        .page
        .index_notes
        .iter()
        .any(|n| n.starts_with("go.work files that could not be read") && n.contains("go.work: "))
    {
        bail!(
            "expected unreadable go.work index note: {:?}",
            diag.page.index_notes
        );
    }
    Ok(())
}

#[test]
fn go_test_detection_uses_filename_suffix() -> Result<()> {
    let f = Fixture::new()?;
    f.write("go.mod", "module example.com/demo\n\ngo 1.24\n")?;
    f.write(
        "pkg/core/core.go",
        "package core\nfunc Value() int { return 1 }\n",
    )?;
    f.write(
        "pkg/prod/fake.go",
        "package prod\nimport (\n    \"testing\"\n    \"example.com/demo/pkg/core\"\n)\nfunc TestNotATestFile(t *testing.T) { _ = core.Value() }\n",
    )?;
    f.write(
        "pkg/real/real_test.go",
        "package real\nimport (\n    \"testing\"\n    \"example.com/demo/pkg/core\"\n)\nfunc TestReal(t *testing.T) { _ = core.Value() }\n",
    )?;
    f.init()?;
    let ctx: FileContext = f.json(&["context", "pkg/core/core.go"])?;
    if ctx.tests != vec!["pkg/real/real_test.go".to_string()] {
        bail!(
            "Go test detection must rely on *_test.go filename suffix, got {:?}",
            ctx.tests
        );
    }
    Ok(())
}
