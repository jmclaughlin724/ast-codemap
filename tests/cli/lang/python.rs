use crate::support::Fixture;
use crate::support::codemap_bin;
use anyhow::Result;
use anyhow::bail;
use codemap::render::Dep;
use codemap::render::Diagnostics;
use codemap::render::FileContext;
use codemap::render::ProjectInfo;
use codemap::render::UnresolvedImport;
use std::process::Command;

#[test]
fn python_imports_through_a_module_that_only_imports_the_name_are_denied() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "pyproject.toml",
        "[project]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    )?;
    f.write(
        "pkg/__init__.py",
        "import json\nfrom .core import Rate\nfrom .core import Rate as Ratio\n",
    )?;
    f.write("pkg/core.py", "class Rate:\n    pass\n")?;
    f.write("app.py", "from pkg import Rate\n")?;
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
    let owner = ["pkg/core.py:1".to_string()];
    if found != [("app.py", 1, "Rate", "pkg/__init__.py", owner.as_slice())] {
        bail!("diagnostics must list the non-owner import: {found:?}");
    }

    let on_disk = f.codemap(&["--json", "check", "app.py"], "")?;
    let text = String::from_utf8_lossy(&on_disk.stdout);
    if on_disk.status.success()
        || !text.contains("codemap/indirect-import")
        || !text.contains("pkg/core.py:1")
    {
        bail!("codemap check must deny the non-owner import and name pkg/core.py:1: {text}");
    }

    let propose = |content: &str| -> Result<std::process::Output> {
        f.codemap(
            &["--json", "check", "--stdin-json"],
            &serde_json::to_string(&serde_json::json!([{
                "path": "app.py",
                "content": content
            }]))?,
        )
    };
    for content in ["from pkg import Ratio\n", "from pkg import json\n"] {
        let out = propose(content)?;
        let text = String::from_utf8_lossy(&out.stdout);
        if out.status.success() || !text.contains("codemap/indirect-import") {
            bail!("{content:?} imports a name pkg only imports and must be denied: {text}");
        }
    }
    let direct = propose("from pkg.core import Rate\n")?;
    if !direct.status.success() {
        bail!(
            "an import from the declaring module must pass: {}",
            String::from_utf8_lossy(&direct.stdout)
        );
    }
    Ok(())
}

#[test]
fn python_edges_native_without_ruff() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "pyproject.toml",
        "[project]\nname = \"fixture\"\nversion = \"0.1.0\"\n\n[project.scripts]\nrun-app = \"pkg.a:run\"\n",
    )?;
    f.write("pkg/__init__.py", "")?;
    f.write(
        "pkg/a.py",
        "import json\nfrom pkg import b\nfrom .missing import x\n\n\ndef run():\n    return b.value\n",
    )?;
    f.write("pkg/b.py", "value = 1\n")?;
    f.write(
        "pkg/test_a.py",
        "from pkg.a import run\n\n\ndef test_run():\n    assert run() == 1\n",
    )?;
    f.write(
        "pkg/models.py",
        "from typing import TYPE_CHECKING\n\nfrom pkg import b\n\nif TYPE_CHECKING:\n    from pkg import views\n",
    )?;
    f.write("pkg/views.py", "from pkg import models\n")?;
    f.write("pkg/left.py", "from pkg import right\n")?;
    f.write("pkg/right.py", "from pkg import left\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let out = f
        .isolate(&mut Command::new(codemap_bin()))
        .env("PATH", "")
        .args(["--json", "diagnostics"])
        .output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr));
    }
    let d: Diagnostics = serde_json::from_slice(&out.stdout)?;
    if !d.page.index_notes.is_empty() {
        bail!("unexpected index_notes: {:?}", d.page.index_notes);
    }
    if d.import_cycles != vec![vec!["pkg/left.py".to_string(), "pkg/right.py".to_string()]] {
        bail!("unexpected import_cycles: {:?}", d.import_cycles);
    }
    if d.unresolved_imports
        != vec![UnresolvedImport {
            path: "pkg/a.py".to_string(),
            specifier: ".missing".to_string(),
            line: 3,
        }]
    {
        bail!("unexpected unresolved_imports: {:?}", d.unresolved_imports);
    }

    let a: FileContext = f.json(&["context", "pkg/a.py"])?;
    if a.external_imports != vec!["json".to_string()] {
        bail!("unexpected external_imports: {:?}", a.external_imports);
    }
    if a.imports
        != vec![Dep {
            path: "pkg/b.py".to_string(),
            kind: "python".to_string(),
            line: 2,
        }]
    {
        bail!("unexpected pkg/a.py imports: {:?}", a.imports);
    }

    let b: FileContext = f.json(&["context", "pkg/b.py"])?;
    if !b.dependents.iter().any(|dep| dep.path == "pkg/a.py") {
        bail!("missing pkg/a.py in {:?}", b.dependents);
    }
    if b.tests != vec!["pkg/test_a.py".to_string()] {
        bail!("unexpected tests: {:?}", b.tests);
    }

    let views: FileContext = f.json(&["context", "pkg/views.py"])?;
    if views.dependents
        != vec![Dep {
            path: "pkg/models.py".to_string(),
            kind: "python_type".to_string(),
            line: 6,
        }]
    {
        bail!("unexpected views dependents: {:?}", views.dependents);
    }

    let proj: ProjectInfo = f.json(&["project"])?;
    if proj.manifests.first().map(|m| m.entry_points.as_slice())
        != Some(&["run-app = pkg.a:run".to_string()])
    {
        bail!("unexpected PEP 621 project.scripts: {:?}", proj.manifests);
    }
    Ok(())
}
