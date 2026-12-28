use anyhow::{Result, anyhow, bail};
use ferralk_glob::{Pattern, PatternOptions};
use regex::Regex;
use serde::Deserialize;

use super::{
    JEST_DEFAULT_TEST_MATCH, JEST_DEFAULT_TEST_PATH_IGNORE, JestMatcher, JestRootConfig,
    PackageJest,
};
use crate::repo::join_rel;

impl JestRootConfig {
    pub fn defaults_for(root: String) -> JestRootConfig {
        JestRootConfig {
            root,
            ..JestRootConfig::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StringOrVec {
    One(String),
    Many(Vec<String>),
}

impl StringOrVec {
    fn into_vec(self) -> Vec<String> {
        match self {
            StringOrVec::One(s) => vec![s],
            StringOrVec::Many(v) => v,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawJestConfig {
    #[serde(default)]
    test_match: Option<Vec<String>>,
    #[serde(default)]
    test_regex: Option<StringOrVec>,
    #[serde(default)]
    roots: Option<Vec<String>>,
    #[serde(default)]
    test_path_ignore_patterns: Option<Vec<String>>,
}

impl RawJestConfig {
    fn into_root_config(self, root: &str) -> JestRootConfig {
        JestRootConfig {
            root: root.to_string(),
            test_match: self.test_match,
            test_regex: self.test_regex.map_or_else(Vec::new, StringOrVec::into_vec),
            roots: self.roots.unwrap_or_default(),
            test_path_ignore_patterns: self.test_path_ignore_patterns,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PackageJestField {
    Config(RawJestConfig),
    Path(String),
}

#[derive(Deserialize)]
struct PackageJsonJest {
    #[serde(default)]
    jest: Option<PackageJestField>,
}

pub(super) fn parse_jest_config_raw(root: &str, raw: &str) -> Result<JestRootConfig> {
    let parsed: RawJestConfig = serde_json::from_str(raw)?;
    Ok(parsed.into_root_config(root))
}

pub(super) fn parse_package_json_jest_raw(root: &str, raw: &str) -> Result<PackageJest> {
    let parsed: PackageJsonJest = serde_json::from_str(raw)?;
    Ok(match parsed.jest {
        None => PackageJest::None,
        Some(PackageJestField::Config(cfg)) => PackageJest::Config(cfg.into_root_config(root)),
        Some(PackageJestField::Path(path)) => PackageJest::ConfigPath(path),
    })
}

pub(super) struct CompiledJestGlob {
    pattern: Pattern,
    repo_relative: bool,
}

pub(super) enum JestSelector {
    Globs(Vec<CompiledJestGlob>),
    Regexes(Vec<Regex>),
}

fn dir_contains(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path == dir
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn expand_root_dir_for_regex(root: &str, pattern: &str) -> String {
    let replacement = if root.is_empty() {
        String::new()
    } else {
        format!("/{}", regex::escape(root))
    };
    pattern.replace("<rootDir>", &replacement)
}

fn compile_jest_glob(root: &str, raw: &str, opts: PatternOptions) -> Result<CompiledJestGlob> {
    if let Some(rest) = raw.strip_prefix("<rootDir>/") {
        if !rest.starts_with("../") && !rest.contains("/../") {
            let pattern = Pattern::compile(rest, opts)
                .map_err(|e| anyhow!("invalid Jest testMatch glob {raw:?}: {e}"))?;
            return Ok(CompiledJestGlob {
                pattern,
                repo_relative: false,
            });
        }
        let meta = rest
            .find(['*', '?', '[', '{', '(', '!', '@', '+'])
            .unwrap_or(rest.len());
        let split_at = rest[..meta].rfind('/').map_or(0, |i| i + 1);
        let (lit, tail) = rest.split_at(split_at);
        let base = join_rel(root, lit.trim_end_matches('/'))
            .ok_or_else(|| anyhow!("Jest testMatch glob {raw:?} escapes repository root"))?;
        let full = if base.is_empty() {
            tail.to_string()
        } else {
            format!("{base}/{tail}")
        };
        let pattern = Pattern::compile(&full, opts)
            .map_err(|e| anyhow!("invalid Jest testMatch glob {raw:?}: {e}"))?;
        return Ok(CompiledJestGlob {
            pattern,
            repo_relative: true,
        });
    }
    if raw.contains("<rootDir>") {
        let replaced = raw.replace("<rootDir>", root);
        let trimmed = replaced.trim_start_matches('/');
        let pattern = Pattern::compile(trimmed, opts)
            .map_err(|e| anyhow!("invalid Jest testMatch glob {raw:?}: {e}"))?;
        return Ok(CompiledJestGlob {
            pattern,
            repo_relative: true,
        });
    }
    let trimmed = raw.trim_start_matches('/');
    let pattern = Pattern::compile(trimmed, opts)
        .map_err(|e| anyhow!("invalid Jest testMatch glob {raw:?}: {e}"))?;
    Ok(CompiledJestGlob {
        pattern,
        repo_relative: false,
    })
}

impl JestMatcher {
    pub fn defaults() -> Result<JestMatcher> {
        JestMatcher::new(&JestRootConfig::defaults_for(String::new()))
    }

    pub fn new(config: &JestRootConfig) -> Result<JestMatcher> {
        if config.test_match.is_some() && !config.test_regex.is_empty() {
            bail!("Jest config cannot specify both testMatch and testRegex");
        }
        let opts = PatternOptions::walker().match_hidden(true);
        let selector = if !config.test_regex.is_empty() {
            let mut compiled = Vec::with_capacity(config.test_regex.len());
            for raw in &config.test_regex {
                let expanded = expand_root_dir_for_regex(&config.root, raw);
                compiled.push(
                    Regex::new(&expanded)
                        .map_err(|e| anyhow!("invalid Jest testRegex {raw:?}: {e}"))?,
                );
            }
            JestSelector::Regexes(compiled)
        } else {
            let globs: Vec<&str> = match &config.test_match {
                Some(custom) => custom.iter().map(String::as_str).collect(),
                None => JEST_DEFAULT_TEST_MATCH.to_vec(),
            };
            let mut compiled = Vec::with_capacity(globs.len());
            for raw in globs {
                compiled.push(compile_jest_glob(&config.root, raw, opts)?);
            }
            JestSelector::Globs(compiled)
        };
        let ignore_raw: Vec<&str> = match &config.test_path_ignore_patterns {
            Some(custom) => custom.iter().map(String::as_str).collect(),
            None => vec![JEST_DEFAULT_TEST_PATH_IGNORE],
        };
        let mut ignore = Vec::with_capacity(ignore_raw.len());
        for raw in ignore_raw {
            let expanded = expand_root_dir_for_regex(&config.root, raw);
            ignore.push(
                Regex::new(&expanded)
                    .map_err(|e| anyhow!("invalid Jest testPathIgnorePatterns {raw:?}: {e}"))?,
            );
        }
        let roots = if config.roots.is_empty() {
            vec![config.root.clone()]
        } else {
            let mut out = Vec::new();
            for entry in &config.roots {
                let rel_entry = entry.replace("<rootDir>", ".");
                if let Some(dir) = join_rel(&config.root, &rel_entry) {
                    out.push(dir);
                }
            }
            out
        };
        Ok(JestMatcher {
            root: config.root.clone(),
            roots,
            selector,
            ignore,
        })
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    pub fn covers_root(&self, rel: &str) -> bool {
        dir_contains(rel, &self.root)
    }

    pub fn covers_any_configured_root(&self, rel: &str) -> bool {
        self.roots.iter().any(|r| dir_contains(rel, r))
    }

    pub fn selects(&self, rel: &str) -> bool {
        if !self.covers_any_configured_root(rel) {
            return false;
        }
        let rooted = format!("/{rel}");
        if self.ignore.iter().any(|re| re.is_match(&rooted)) {
            return false;
        }
        match &self.selector {
            JestSelector::Regexes(res) => res.iter().any(|re| re.is_match(&rooted)),
            JestSelector::Globs(globs) => {
                let rel_to_root = if self.root.is_empty() {
                    Some(rel)
                } else {
                    rel.strip_prefix(&self.root)
                        .and_then(|rest| rest.strip_prefix('/'))
                };
                globs.iter().any(|g| {
                    if g.repo_relative {
                        g.pattern.is_match_glob_path(rel)
                    } else {
                        rel_to_root.is_some_and(|sub| g.pattern.is_match_glob_path(sub))
                    }
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use anyhow::{Result, bail};

    use crate::lang::js::{JestMatcher, JestRootConfig, jest_test_fn_names};

    #[test]
    fn jest_default_test_match_follows_the_documented_globs() -> Result<()> {
        let selected = [
            "pkg/__tests__/InvalidHooksRule-test.ts",
            "pkg/__tests__/utils/helper.js",
            "src/a.test.ts",
            "src/a.b.spec.tsx",
            "test.mjs",
            "src/spec.cts",
            "src/a.spectest.ts",
            "src/a.testspec.tsx",
            "spectest.js",
        ];
        let skipped = [
            "src/a.ts",
            "src/__tests__/notes.md",
            "src/latest.ts",
            "src/a.test.d.rs",
            "node_modules/x/__tests__/a.js",
            "src/a.tests.ts",
        ];
        let jest = JestMatcher::defaults()?;
        for path in selected {
            if !jest.selects(path) {
                bail!("Jest's default testMatch selects {path}");
            }
        }
        for path in skipped {
            if jest.selects(path) {
                bail!("Jest's default testMatch does not select {path}");
            }
        }
        let custom = JestMatcher::new(&JestRootConfig {
            root: "packages/app".to_string(),
            test_match: Some(vec!["<rootDir>/tests/**/*.check.ts".to_string()]),
            test_regex: Vec::new(),
            roots: vec!["<rootDir>/tests".to_string()],
            test_path_ignore_patterns: Some(vec!["/fixtures/".to_string()]),
        })?;
        if !custom.selects("packages/app/tests/a.check.ts") {
            bail!("custom testMatch must select packages/app/tests/a.check.ts");
        }
        if custom.selects("packages/app/tests/fixtures/a.check.ts")
            || custom.selects("packages/app/src/a.test.ts")
        {
            bail!("custom Jest config must enforce testPathIgnorePatterns and testMatch");
        }
        Ok(())
    }

    #[test]
    fn oxc_jest_test_fn_names_match_pinned_upstream_source() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let upstream = std::fs::read_to_string(root.join("schemas/oxc-linter-jest.upstream"))?;
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_rust::LANGUAGE.into())?;
        let tree = parser.parse(&upstream, None).ok_or_else(|| {
            anyhow::anyhow!("tree-sitter-rust failed to parse oxc-linter-jest.upstream")
        })?;
        let mut expected = Vec::new();
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            if node.kind() == "match_arm" {
                let text = upstream.get(node.byte_range()).unwrap_or_default();
                if (text.contains("JestGeneralFnKind::Describe")
                    || text.contains("JestGeneralFnKind::Test"))
                    && let Some(pat) = node.child_by_field_name("pattern")
                {
                    let mut pat_stack = vec![pat];
                    while let Some(p) = pat_stack.pop() {
                        if p.kind() == "string_literal" {
                            let raw = upstream.get(p.byte_range()).unwrap_or_default();
                            if let Some(s) = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"'))
                            {
                                expected.push(s.to_string());
                            }
                        } else {
                            let mut c = p.walk();
                            let children: Vec<_> = p.children(&mut c).collect();
                            for child in children.into_iter().rev() {
                                pat_stack.push(child);
                            }
                        }
                    }
                }
                continue;
            }
            let mut c = node.walk();
            let children: Vec<_> = node.children(&mut c).collect();
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        }
        expected.sort();
        let mut actual: Vec<String> = jest_test_fn_names()
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        actual.sort();
        if actual.is_empty() || actual != expected {
            bail!(
                "compiled Jest test fn names {actual:?} differ from schemas/oxc-linter-jest.upstream {expected:?}"
            );
        }
        Ok(())
    }
}
