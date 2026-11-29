//! GitHub CODEOWNERS, per "About code owners":
//!
//! * the first of `.github/CODEOWNERS`, `CODEOWNERS`, `docs/CODEOWNERS` is used;
//! * the last matching pattern wins, and a pattern with no owners leaves its files unowned;
//! * `#` starts a comment (also after the owners); `!` negation, `[ ]` ranges, and `\#` escapes
//!   are not supported, and lines using them are skipped as errors;
//! * patterns follow gitignore rules (matched with the `ignore` crate's gitignore matcher), except
//!   that a pattern whose last segment has a wildcard owns matching files only, not the contents
//!   of matching directories: `docs/*` owns `docs/a.md` but not `docs/build-app/b.md`.
//!
//! The rules are compiled into two gitignore matchers, one per way of matching, so a lookup costs
//! one matcher pass per path component rather than one per rule. A gitignore matcher reports the
//! last pattern that matches (git-scm.com/docs/gitignore: "a later line overrides an earlier one"),
//! and of the two matchers' answers the rule written later wins.

use std::{collections::HashMap, path::Path};

use anyhow::{Context, Result};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::Serialize;

pub const LOCATIONS: [&str; 3] = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];

/// "CODEOWNERS files must be under 3 MB in size. A CODEOWNERS file over this limit will not be
/// loaded" (GitHub docs, "CODEOWNERS file size"). Read as 3 MiB.
pub const MAX_BYTES: u64 = 3 * 1024 * 1024;

struct Rule {
    pattern: String,
    owners: Vec<String>,
}

/// The rules matched one way, as one gitignore matcher.
struct Group {
    matcher: Gitignore,
    /// Pattern text (the matched glob's `original()`) → index of the last rule with that pattern.
    rule_of: HashMap<String, usize>,
}

impl Group {
    fn empty() -> Group {
        Group {
            matcher: Gitignore::empty(),
            rule_of: HashMap::new(),
        }
    }
}

/// A [`Group`] while its patterns are added.
struct GroupBuilder {
    builder: GitignoreBuilder,
    rule_of: HashMap<String, usize>,
}

impl GroupBuilder {
    fn new() -> GroupBuilder {
        GroupBuilder {
            builder: GitignoreBuilder::new("/"),
            rule_of: HashMap::new(),
        }
    }

    fn build(self, file: &str, errors: &mut Vec<OwnersError>) -> Group {
        match self.builder.build() {
            Ok(matcher) => Group {
                matcher,
                rule_of: self.rule_of,
            },
            Err(e) => {
                errors.push(OwnersError {
                    file: file.to_string(),
                    line: 0,
                    message: format!("compiling the patterns: {e}"),
                });
                Group::empty()
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct OwnersError {
    pub file: String,
    pub line: usize,
    pub message: String,
}

pub struct CodeOwners {
    pub file: String,
    rules: Vec<Rule>,
    /// Patterns whose last segment has `*` or `?`: matched against the file itself.
    files_only: Group,
    /// Every other pattern: matched against the file and the directories that contain it.
    with_parents: Group,
    pub errors: Vec<OwnersError>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct Owned {
    /// Owners of the file; empty when the last matching rule names none.
    pub owners: Vec<String>,
    /// The CODEOWNERS pattern that decided it.
    pub pattern: String,
}

/// Cut a `#` comment that starts the line or follows whitespace.
fn strip_comment(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    let cut = bytes
        .iter()
        .enumerate()
        .find(|&(i, &b)| b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()))
        .map(|(i, _)| i);
    cut.and_then(|i| raw.get(..i)).unwrap_or(raw)
}

impl CodeOwners {
    pub fn load(root: &Path) -> Result<Option<CodeOwners>> {
        for rel in LOCATIONS {
            let path = root.join(rel);
            let size = match std::fs::metadata(&path) {
                Ok(m) => m.len(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e).with_context(|| format!("reading {rel}")),
            };
            if size >= MAX_BYTES {
                return Ok(Some(CodeOwners {
                    file: rel.to_string(),
                    rules: Vec::new(),
                    files_only: Group::empty(),
                    with_parents: Group::empty(),
                    errors: vec![OwnersError {
                        file: rel.to_string(),
                        line: 0,
                        message: format!(
                            "{size} bytes; GitHub does not load CODEOWNERS files of 3 MB or more"
                        ),
                    }],
                }));
            }
            let text = std::fs::read_to_string(&path).with_context(|| format!("reading {rel}"))?;
            return Ok(Some(CodeOwners::parse(rel, &text)));
        }
        Ok(None)
    }

    pub fn parse(file: &str, text: &str) -> CodeOwners {
        let mut rules = Vec::new();
        let mut errors = Vec::new();
        let mut files_only = GroupBuilder::new();
        let mut with_parents = GroupBuilder::new();
        for (i, raw) in text.lines().enumerate() {
            let line = strip_comment(raw).trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split_whitespace();
            let Some(pattern) = parts.next() else {
                continue;
            };
            let owners: Vec<String> = parts.map(str::to_string).collect();
            let error = |message: &str| OwnersError {
                file: file.to_string(),
                line: i + 1,
                message: message.to_string(),
            };
            if pattern.starts_with('!') {
                errors.push(error("negation with `!` is not supported in CODEOWNERS"));
                continue;
            }
            if pattern.contains('[') || pattern.contains(']') {
                errors.push(error(
                    "character ranges with `[ ]` are not supported in CODEOWNERS",
                ));
                continue;
            }
            if pattern.starts_with("\\#") {
                errors.push(error(
                    "escaping `#` with `\\` is not supported in CODEOWNERS",
                ));
                continue;
            }
            let last = pattern
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or(pattern);
            let group = if last.contains('*') || last.contains('?') {
                &mut files_only
            } else {
                &mut with_parents
            };
            if let Err(e) = group.builder.add_line(None, pattern) {
                errors.push(error(&format!("invalid pattern: {e}")));
                continue;
            }
            group.rule_of.insert(pattern.to_string(), rules.len());
            rules.push(Rule {
                pattern: pattern.to_string(),
                owners,
            });
        }
        let files_only = files_only.build(file, &mut errors);
        let with_parents = with_parents.build(file, &mut errors);
        CodeOwners {
            file: file.to_string(),
            rules,
            files_only,
            with_parents,
            errors,
        }
    }

    /// Owners of a work-tree relative file path, or `None` when no rule matches.
    pub fn owners_of(&self, path: &str) -> Option<Owned> {
        let abs = Path::new("/").join(path);
        let rule_index =
            |group: &Group, m: ignore::Match<&ignore::gitignore::Glob>| -> Option<usize> {
                m.is_ignore()
                    .then(|| {
                        m.inner()
                            .and_then(|g| group.rule_of.get(g.original()).copied())
                    })
                    .flatten()
            };
        let files_only = rule_index(
            &self.files_only,
            self.files_only.matcher.matched(&abs, false),
        );
        let with_parents = rule_index(
            &self.with_parents,
            self.with_parents
                .matcher
                .matched_path_or_any_parents(&abs, false),
        );
        let rule = &self.rules[files_only.max(with_parents)?];
        Some(Owned {
            owners: rule.owners.clone(),
            pattern: rule.pattern.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example CODEOWNERS file from GitHub's "About code owners", with the paths its comments
    /// say each rule covers.
    const GITHUB_EXAMPLE: &str = "\
# This is a comment.
*       @global-owner1 @global-owner2
*.js    @js-owner #This is an inline comment.
*.go docs@example.com
*.txt @octo-org/octocats
/build/logs/ @doctocat
docs/* docs@example.com
apps/ @octocat
/docs/ @doctocat
/scripts/ @doctocat @octocat
**/logs @octocat
/apps/ @octocat
/apps/github
";

    fn owners(co: &CodeOwners, path: &str) -> Vec<String> {
        co.owners_of(path).map(|o| o.owners).unwrap_or_default()
    }

    #[test]
    fn github_documented_examples() {
        let co = CodeOwners::parse(".github/CODEOWNERS", GITHUB_EXAMPLE);
        assert!(co.errors.is_empty(), "{:?}", co.errors);
        assert_eq!(
            owners(&co, "README.md"),
            ["@global-owner1", "@global-owner2"]
        );
        assert_eq!(owners(&co, "src/a/b.js"), ["@js-owner"]);
        assert_eq!(owners(&co, "main.go"), ["docs@example.com"]);
        assert_eq!(owners(&co, "notes/x.txt"), ["@octo-org/octocats"]);
        // `/docs/` comes after `docs/*`, so it wins for files directly under docs/.
        assert_eq!(owners(&co, "docs/getting-started.md"), ["@doctocat"]);
        assert_eq!(
            owners(&co, "docs/build-app/troubleshooting.md"),
            ["@doctocat"]
        );
        assert_eq!(owners(&co, "scripts/deploy.sh"), ["@doctocat", "@octocat"]);
        assert_eq!(owners(&co, "deeply/nested/logs/a.txt"), ["@octocat"]);
        assert_eq!(
            owners(&co, "build/logs/a.log"),
            ["@octocat"],
            "**/logs comes after /build/logs/"
        );
        assert_eq!(owners(&co, "lib/apps/x.rb"), ["@octocat"]);
        assert_eq!(owners(&co, "apps/web/x.rb"), ["@octocat"]);
        // `/apps/github` with no owners leaves that subdirectory unowned.
        assert!(owners(&co, "apps/github/x.rb").is_empty());
        assert_eq!(
            co.owners_of("apps/github/x.rb").unwrap().pattern,
            "/apps/github"
        );
    }

    #[test]
    fn trailing_wildcard_does_not_own_nested_files() {
        let co = CodeOwners::parse("CODEOWNERS", "docs/* docs@example.com\n");
        assert_eq!(owners(&co, "docs/getting-started.md"), ["docs@example.com"]);
        assert!(co.owners_of("docs/build-app/troubleshooting.md").is_none());
    }

    #[test]
    fn later_owner_overrides_subdirectory() {
        let co = CodeOwners::parse("CODEOWNERS", "/apps/ @octocat\n/apps/github @doctocat\n");
        assert_eq!(owners(&co, "apps/github/x"), ["@doctocat"]);
        assert_eq!(owners(&co, "apps/web/x"), ["@octocat"]);
    }

    #[test]
    fn the_later_rule_wins_across_both_kinds_of_pattern() {
        // `docs/*` is matched against the file only, `/docs/` against the file and its parents.
        let co = CodeOwners::parse("CODEOWNERS", "/docs/ @dir\ndocs/* @files\n");
        assert_eq!(owners(&co, "docs/a.md"), ["@files"]);
        assert_eq!(owners(&co, "docs/deep/b.md"), ["@dir"]);
        let co = CodeOwners::parse("CODEOWNERS", "docs/* @files\n/docs/ @dir\n");
        assert_eq!(owners(&co, "docs/a.md"), ["@dir"]);
        // The same pattern twice: the later line decides.
        let co = CodeOwners::parse("CODEOWNERS", "*.rs @first\n*.rs @second\n");
        assert_eq!(owners(&co, "src/lib.rs"), ["@second"]);
    }

    #[test]
    fn paths_are_case_sensitive() {
        // "CODEOWNERS paths are case sensitive, because GitHub uses a case sensitive file system."
        let co = CodeOwners::parse("CODEOWNERS", "/Docs/ @docs\n");
        assert!(co.owners_of("docs/a.md").is_none());
        assert_eq!(owners(&co, "Docs/a.md"), ["@docs"]);
    }

    #[test]
    fn files_of_3_mb_or_more_are_not_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let mut text = "* @a\n".to_string();
        text.push_str(&"#".repeat(usize::try_from(MAX_BYTES).unwrap()));
        std::fs::write(dir.path().join("CODEOWNERS"), text).unwrap();
        let co = CodeOwners::load(dir.path()).unwrap().unwrap();
        assert!(co.owners_of("a.rs").is_none());
        assert_eq!(co.errors.len(), 1, "{:?}", co.errors);
    }

    #[test]
    fn unsupported_syntax_is_reported_and_skipped() {
        let co = CodeOwners::parse("CODEOWNERS", "* @a\n!x.js @b\n[ab].md @c\n\\#x @d\n");
        assert_eq!(
            co.errors.iter().map(|e| e.line).collect::<Vec<_>>(),
            vec![2, 3, 4]
        );
        assert_eq!(owners(&co, "x.js"), ["@a"]);
    }
}
