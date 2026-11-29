//! Python file edges from `ruff analyze graph`, which resolves imports with ruff's own module
//! resolution (`src` roots, namespace packages) and prints a JSON map of file to imported files.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail};

use crate::repo::rel_string;

pub enum Outcome {
    /// Work-tree relative file → work-tree relative files it imports.
    Edges(BTreeMap<String, Vec<String>>),
    NotInstalled,
}

/// Run `ruff analyze graph` in `root`, for the given work-tree relative files or the whole tree.
pub fn graph(root: &Path, files: Option<&[String]>) -> Result<Outcome> {
    let mut cmd = Command::new("ruff");
    cmd.args(["analyze", "graph"])
        .current_dir(root)
        .stdin(Stdio::null());
    for f in files.unwrap_or_default() {
        // `./` keeps a file name from being read as an option.
        cmd.arg(Path::new(".").join(f));
    }
    let out = match cmd.output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Outcome::NotInstalled),
        Err(e) => return Err(e).context("running ruff analyze graph"),
    };
    if !out.status.success() {
        bail!(
            "ruff analyze graph exited with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let raw: BTreeMap<String, Vec<String>> =
        serde_json::from_slice(&out.stdout).context("parsing ruff analyze graph output")?;
    Ok(Outcome::Edges(normalize(root, raw)))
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

fn normalize(root: &Path, raw: BTreeMap<String, Vec<String>>) -> BTreeMap<String, Vec<String>> {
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
