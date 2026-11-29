//! Repository discovery, the index location, `.codemap.toml`, and shared path/language types.

use std::{
    fmt,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::Deserialize;

/// A git work tree that codemap indexes.
pub struct Repo {
    /// Canonical work-tree root.
    pub root: PathBuf,
    /// The work tree's git directory (`.git`, or `.git/worktrees/<name>` for linked work trees).
    pub git_dir: PathBuf,
    /// SQLite index file for this work tree, under the platform cache directory.
    pub db_path: PathBuf,
    pub config: Config,
}

impl Repo {
    /// Find the git work tree containing `start`. Returns `Ok(None)` when `start` is not inside one,
    /// so hook handlers can stay silent outside repositories.
    pub fn discover(start: &Path) -> Result<Option<Repo>> {
        use gix::discover::upwards::Error as Up;
        if let Err(e) = gix::discover::upwards(start) {
            let none = matches!(
                e.downcast_any_ref::<Up>(),
                Some(
                    Up::NoGitRepository { .. }
                        | Up::NoGitRepositoryWithinCeiling { .. }
                        | Up::NoGitRepositoryWithinFs { .. }
                )
            );
            if none {
                return Ok(None);
            }
            return Err(e)
                .with_context(|| format!("discovering a git repository from {}", start.display()));
        }
        let repo = gix::discover(start)
            .with_context(|| format!("opening the git repository at {}", start.display()))?;
        let Some(workdir) = repo.workdir() else {
            return Ok(None);
        };
        let root = std::fs::canonicalize(workdir)
            .with_context(|| format!("resolving {}", workdir.display()))?;
        let git_dir = std::fs::canonicalize(repo.git_dir())
            .with_context(|| format!("resolving {}", repo.git_dir().display()))?;
        let db_path = index_path(&root)?;
        let config = Config::load(&root)?;
        Ok(Some(Repo {
            root,
            git_dir,
            db_path,
            config,
        }))
    }

    /// Repo-relative `/`-separated path for an absolute path inside the work tree.
    /// The file itself may not exist (new or deleted files), so only its parent is canonicalized.
    pub fn relative(&self, abs: &Path) -> Option<String> {
        let parent = abs.parent()?;
        let name = abs.file_name()?;
        let canonical = std::fs::canonicalize(parent).ok()?.join(name);
        let rel = canonical.strip_prefix(&self.root).ok()?;
        rel_string(rel)
    }

    pub fn open_git(&self) -> Result<gix::Repository> {
        gix::open(&self.git_dir).with_context(|| format!("opening {}", self.git_dir.display()))
    }
}

/// `/`-joined UTF-8 form of a relative path; `None` when a component is not valid UTF-8.
pub fn rel_string(rel: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn index_path(root: &Path) -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "codemap")
        .ok_or_else(|| anyhow!("no home directory to place the codemap cache in"))?;
    let cache = dirs.cache_dir();
    std::fs::create_dir_all(cache).with_context(|| format!("creating {}", cache.display()))?;
    let key = blake3::hash(root.as_os_str().as_encoded_bytes()).to_hex();
    let short = key.get(..16).unwrap_or(key.as_str());
    Ok(cache.join(format!(
        "index-v{}-{short}.sqlite3",
        crate::store::SCHEMA_VERSION
    )))
}

/// Source languages codemap extracts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    TypeScript,
    JavaScript,
    Rust,
    Python,
    Go,
}

impl Lang {
    pub fn from_path(path: &Path) -> Option<Lang> {
        let ext = path.extension()?.to_str()?;
        Some(match ext {
            "ts" | "tsx" | "mts" | "cts" => Lang::TypeScript,
            "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
            "rs" => Lang::Rust,
            "py" | "pyi" => Lang::Python,
            "go" => Lang::Go,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Lang::TypeScript => "typescript",
            Lang::JavaScript => "javascript",
            Lang::Rust => "rust",
            Lang::Python => "python",
            Lang::Go => "go",
        }
    }

    pub fn parse(s: &str) -> Option<Lang> {
        [
            Lang::TypeScript,
            Lang::JavaScript,
            Lang::Rust,
            Lang::Python,
            Lang::Go,
        ]
        .into_iter()
        .find(|l| l.as_str() == s)
    }
}

impl fmt::Display for Lang {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Test-file conventions documented by each ecosystem's default test discovery:
/// Jest `testMatch` / Vitest `include` (`*.test.*`, `*.spec.*`, `__tests__/`), pytest
/// (`test_*.py`, `*_test.py`), Go (`*_test.go`), and Cargo integration tests (`tests/`).
pub fn is_test_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let in_dir = |d: &str| path.starts_with(&format!("{d}/")) || path.contains(&format!("/{d}/"));
    let stem = name.split('.').next().unwrap_or(name);
    match Lang::from_path(Path::new(name)) {
        Some(Lang::TypeScript | Lang::JavaScript) => {
            name.contains(".test.") || name.contains(".spec.") || in_dir("__tests__")
        }
        Some(Lang::Python) => stem.starts_with("test_") || stem.ends_with("_test"),
        Some(Lang::Go) => name.ends_with("_test.go"),
        Some(Lang::Rust) => in_dir("tests"),
        None => false,
    }
}

/// `.codemap.toml` at the work-tree root. Every key is optional; unknown keys are an error.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    /// Glob patterns (gitignore-style, relative to the root) to leave out of the index.
    pub exclude: Vec<String>,
    pub boundaries: Vec<BoundaryRule>,
    pub coupling: Coupling,
    pub history: HistoryConfig,
    pub session_start: SessionStartConfig,
    #[serde(skip)]
    compiled: Vec<CompiledBoundary>,
    #[serde(skip)]
    excluded_authors: Option<GlobSet>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundaryRule {
    pub name: String,
    /// Files the rule applies to.
    pub from: Vec<String>,
    /// Files those files must not import.
    pub deny: Vec<String>,
}

/// Logical-coupling thresholds. Defaults are code-maat's documented defaults
/// (`--min-revs 5 --min-shared-revs 5 --min-coupling 30 --max-coupling 100 --max-changeset-size 30`).
#[derive(Debug, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(deny_unknown_fields, default)]
pub struct Coupling {
    pub min_revs: u32,
    pub min_shared_revs: u32,
    pub min_coupling: u32,
    pub max_coupling: u32,
    pub max_changeset_size: u32,
}

impl Default for Coupling {
    fn default() -> Self {
        Coupling {
            min_revs: 5,
            min_shared_revs: 5,
            min_coupling: 30,
            max_coupling: 100,
            max_changeset_size: 30,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HistoryConfig {
    /// Glob patterns matched against `Name <email>` (after .mailmap) for commits to leave out.
    pub exclude_authors: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SessionStartConfig {
    /// How many most-depended-on files the SessionStart context lists.
    pub hubs: usize,
}

impl Default for SessionStartConfig {
    fn default() -> Self {
        SessionStartConfig { hubs: 10 }
    }
}

#[derive(Debug)]
struct CompiledBoundary {
    name: String,
    from: GlobSet,
    deny: GlobSet,
}

fn globset(patterns: &[String]) -> Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        b.add(
            GlobBuilder::new(p)
                .literal_separator(true)
                .build()
                .with_context(|| format!("invalid glob {p:?} in .codemap.toml"))?,
        );
    }
    Ok(b.build()?)
}

impl Config {
    pub fn load(root: &Path) -> Result<Config> {
        let path = root.join(".codemap.toml");
        let mut config = match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str::<Config>(&text)
                .with_context(|| format!("parsing {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        config.compiled = config
            .boundaries
            .iter()
            .map(|r| {
                Ok(CompiledBoundary {
                    name: r.name.clone(),
                    from: globset(&r.from)?,
                    deny: globset(&r.deny)?,
                })
            })
            .collect::<Result<_>>()?;
        if !config.history.exclude_authors.is_empty() {
            config.excluded_authors = Some(globset(&config.history.exclude_authors)?);
        }
        Ok(config)
    }

    /// Names of the boundary rules that forbid `from` importing `to`.
    pub fn violated_rules(&self, from: &str, to: &str) -> Vec<&str> {
        self.compiled
            .iter()
            .filter(|r| r.from.is_match(from) && r.deny.is_match(to))
            .map(|r| r.name.as_str())
            .collect()
    }

    pub fn author_excluded(&self, identity: &str) -> bool {
        self.excluded_authors
            .as_ref()
            .is_some_and(|g| g.is_match(identity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conventions() {
        assert!(is_test_path("src/ui/card.test.ts"));
        assert!(is_test_path("src/__tests__/card.ts"));
        assert!(is_test_path("pkg/test_models.py"));
        assert!(is_test_path("pkg/models_test.py"));
        assert!(is_test_path("cmd/main_test.go"));
        assert!(is_test_path("tests/cli.rs"));
        assert!(is_test_path("crates/a/tests/it.rs"));
        assert!(!is_test_path("src/ui/card.ts"));
        assert!(!is_test_path("src/contest.py"));
        assert!(!is_test_path("src/lib.rs"));
    }

    #[test]
    fn config_rejects_unknown_keys() {
        let err = toml::from_str::<Config>("hub = 3").unwrap_err();
        assert!(err.to_string().contains("unknown field"), "{err}");
    }

    #[test]
    fn boundary_globs_do_not_cross_directories_with_single_star() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".codemap.toml"),
            "[[boundaries]]\nname = \"ui-no-db\"\nfrom = [\"src/ui/*\"]\ndeny = [\"src/db/**\"]\n",
        )
        .unwrap();
        let c = Config::load(dir.path()).unwrap();
        assert_eq!(
            c.violated_rules("src/ui/card.ts", "src/db/client.ts"),
            vec!["ui-no-db"]
        );
        assert!(
            c.violated_rules("src/ui/nested/card.ts", "src/db/client.ts")
                .is_empty()
        );
        assert!(
            c.violated_rules("src/ui/card.ts", "src/api/client.ts")
                .is_empty()
        );
    }
}
