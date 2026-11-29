//! Python file edges from `ruff analyze graph`, which resolves imports with ruff's own module
//! resolution (`src` roots, namespace packages) and prints a JSON map of file to imported files.
//! It runs twice, with the `analyze.type-checking-imports` setting on and off
//! (docs.astral.sh/ruff/settings/#analyze_type-checking-imports): imports only the first run
//! reports sit under `if TYPE_CHECKING:` and do not execute when the module loads.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail};

use crate::repo::rel_string;

/// Work-tree relative file → work-tree relative files it imports.
pub type FileMap = BTreeMap<String, Vec<String>>;

pub struct Edges {
    /// Imports with `analyze.type-checking-imports = true`.
    pub all: FileMap,
    /// Imports with `analyze.type-checking-imports = false`: the ones that run at load time.
    pub load_time: FileMap,
}

pub enum Outcome {
    Edges(Edges),
    NotInstalled,
}

/// Run `ruff analyze graph` in `root`, for the given work-tree relative files or the whole tree.
pub fn graph(root: &Path, files: Option<&[String]>) -> Result<Outcome> {
    let Some(all) = run(root, files, true)? else {
        return Ok(Outcome::NotInstalled);
    };
    let Some(load_time) = run(root, files, false)? else {
        return Ok(Outcome::NotInstalled);
    };
    Ok(Outcome::Edges(Edges { all, load_time }))
}

/// One `ruff analyze graph` run; `None` when ruff is not on PATH.
fn run(
    root: &Path,
    files: Option<&[String]>,
    type_checking_imports: bool,
) -> Result<Option<FileMap>> {
    let mut cmd = Command::new("ruff");
    cmd.args(["analyze", "graph", "--config"])
        .arg(format!(
            "analyze.type-checking-imports = {type_checking_imports}"
        ))
        .current_dir(root)
        .stdin(Stdio::null());
    for f in files.unwrap_or_default() {
        // `./` keeps a file name from being read as an option.
        cmd.arg(Path::new(".").join(f));
    }
    let out = match cmd.output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).context("running ruff analyze graph"),
    };
    if !out.status.success() {
        bail!(
            "ruff analyze graph exited with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let raw: FileMap =
        serde_json::from_slice(&out.stdout).context("parsing ruff analyze graph output")?;
    Ok(Some(normalize(root, raw)))
}

fn rel(root: &Path, p: &str) -> Option<String> {
    let path = PathBuf::from(p);
    let path = if path.is_absolute() {
        path.strip_prefix(root).ok()?.to_path_buf()
    } else {
        path
    };
    rel_string(&path)
}

fn normalize(root: &Path, raw: FileMap) -> FileMap {
    raw.into_iter()
        .filter_map(|(src, deps)| {
            let src = rel(root, &src)?;
            let mut deps: Vec<String> = deps
                .iter()
                .filter_map(|d| rel(root, d))
                .filter(|d| *d != src)
                .collect();
            deps.sort();
            deps.dedup();
            Some((src, deps))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_relative_and_absolute_paths() {
        let raw = BTreeMap::from([
            (
                "./pkg/a.py".to_string(),
                vec![
                    "pkg/b.py".to_string(),
                    "/repo/pkg/c.py".to_string(),
                    "/elsewhere/x.py".to_string(),
                ],
            ),
            ("/repo/pkg/b.py".to_string(), vec![]),
        ]);
        let got = normalize(Path::new("/repo"), raw);
        assert_eq!(
            got["pkg/a.py"],
            vec!["pkg/b.py".to_string(), "pkg/c.py".to_string()]
        );
        assert!(got["pkg/b.py"].is_empty());
    }
}
