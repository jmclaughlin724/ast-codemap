pub(crate) mod cohesion;
mod duplicates;
pub(crate) mod findings;
pub(crate) mod imports;
pub(crate) mod indirections;
mod overlay;
mod ownership;
pub(crate) mod proposed;
pub(crate) mod working_tree;

use crate::{
    graph::Graph,
    owners::CodeOwners,
    repo::{self, Lang, Repo},
};
use anyhow::Result;
use rusqlite::Connection;
use std::{collections::HashSet, sync::OnceLock};

struct Analysis<'a> {
    graph: Graph,
    pagerank: OnceLock<std::result::Result<Vec<f64>, String>>,
    pagerank_config: &'a repo::PageRankConfig,
    codeowners: Option<CodeOwners>,
    known_tests: HashSet<String>,
}

impl<'a> Analysis<'a> {
    fn load(repo: &'a Repo, conn: &Connection) -> Result<Self> {
        Ok(Self {
            graph: Graph::load(conn)?,
            pagerank: OnceLock::new(),
            pagerank_config: &repo.config.pagerank,
            codeowners: CodeOwners::load(&repo.root)?,
            known_tests: known_test_paths_from_db(conn)?,
        })
    }
}

fn known_test_paths_from_db(conn: &Connection) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT path,has_tests FROM files")?;
    let mut rows = stmt.query([])?;
    let mut paths = HashSet::new();
    while let Some(row) = rows.next()? {
        let path: String = row.get(0)?;
        if row.get::<_, bool>(1)? || is_dedicated_test_path(&path) {
            paths.insert(path);
        }
    }
    Ok(paths)
}

fn is_dedicated_test_path(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    if lower.starts_with("tests/")
        || lower.starts_with("test/")
        || lower.starts_with("benches/")
        || lower.starts_with("examples/")
        || lower.starts_with("fuzz/")
        || lower.contains("/__tests__/")
        || lower.contains("/tests/")
        || lower.contains("/fixtures/")
    {
        return true;
    }
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    file.contains(".test.")
        || file.contains(".spec.")
        || file.contains(".cases.")
        || file.ends_with("_test.go")
        || file.ends_with("_test.py")
        || file.starts_with("test_") && file.ends_with(".py")
}

fn is_js_lang(lang: Option<Lang>) -> bool {
    matches!(lang, Some(Lang::TypeScript | Lang::JavaScript))
}
