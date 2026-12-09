//! GitHub CODEOWNERS, per "About code owners":
//!
//! * the first of `.github/CODEOWNERS`, `CODEOWNERS`, `docs/CODEOWNERS` is used;
//! * the last matching pattern wins, and a pattern with no owners leaves its files unowned;
//! * `#` starts a comment (also after the owners); `!` negation, `[ ]` ranges, and `\#` escapes
//!   are not supported, and lines using them are skipped as errors;
//! * `\ ` escapes spaces in file patterns, and every owner must be `@user`, `@org/team`, or an email;
//! * patterns follow gitignore rules (matched with the `ignore` crate's gitignore matcher), except
//!   that a non-directory pattern whose last segment has `*` or `?` (other than `**`) owns matching
//!   files only, not the contents of matching directories (`docs/*` owns `docs/a.md` but not
//!   `docs/build-app/b.md`, while `/packages/foo*/` owns everything under matching directories).

use std::{collections::HashMap, path::Path};

use anyhow::{Context, Result};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct OwnersError {
    pub file: String,
    pub line: usize,
    pub message: String,
}

pub struct CodeOwners {
    pub file: String,
    rules: Vec<Rule>,
    /// Patterns whose last segment has `*` or `?` (not ending with `/` or `**`): matched against the file only.
    files_only: Group,
    /// Every other pattern: matched against the file and the directories that contain it.
    with_parents: Group,
    pub errors: Vec<OwnersError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
pub struct Owned {
    /// Owners of the file; empty when the last matching rule names none.
    pub owners: Vec<String>,
    /// The CODEOWNERS pattern that decided it.
    pub pattern: String,
}

/// Cut a `#` comment that starts the line or follows unescaped whitespace.
fn strip_comment(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    let cut = bytes
        .iter()
        .enumerate()
        .find(|&(i, &b)| {
            b == b'#'
                && (i == 0
                    || (bytes[i - 1].is_ascii_whitespace() && (i < 2 || bytes[i - 2] != b'\\')))
        })
        .map(|(i, _)| i);
    cut.and_then(|i| raw.get(..i)).unwrap_or(raw)
}

/// Parse a CODEOWNERS line into `(pattern_for_matcher, display_pattern, owners)`, respecting
/// `\ `-escaped spaces in the pattern.
fn split_rule(line: &str) -> Option<(String, Vec<String>)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let mut pattern = String::new();
    let mut chars = trimmed.char_indices().peekable();
    let mut rest_start = trimmed.len();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\\'
            && let Some(&(_, next_ch)) = chars.peek()
            && next_ch == ' '
        {
            pattern.push(' ');
            chars.next();
            continue;
        }
        if ch.is_whitespace() {
            rest_start = idx;
            break;
        }
        pattern.push(ch);
    }
    if pattern.is_empty() {
        return None;
    }
    let owners: Vec<String> = trimmed[rest_start..]
        .split_whitespace()
        .map(str::to_string)
        .collect();
    Some((pattern, owners))
}

/// GitHub CODEOWNERS requires every owner to be `@username`, `@org/team`, or `local@domain`.
fn valid_owner(token: &str) -> bool {
    if let Some(handle) = token.strip_prefix('@') {
        if handle.is_empty() || handle.contains('@') {
            return false;
        }
        let valid_part = |p: &str| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        if let Some((org, team)) = handle.split_once('/') {
            !team.contains('/') && valid_part(org) && valid_part(team)
        } else {
            valid_part(handle)
        }
    } else if let Some((local, domain)) = token.split_once('@') {
        !local.is_empty() && !domain.is_empty() && !domain.contains('@') && domain.contains('.')
    } else {
        false
    }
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
            let Some((pattern, owners)) = split_rule(line) else {
                continue;
            };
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
            if let Some(bad) = owners.iter().find(|o| !valid_owner(o)) {
                errors.push(error(&format!(
                    "invalid owner {bad:?}; expected @user, @org/team, or email"
                )));
                continue;
            }
            let dir_only = pattern.ends_with('/');
            let last = pattern.rsplit('/').next().unwrap_or(&pattern);
            let group = if !dir_only && last != "**" && (last.contains('*') || last.contains('?')) {
                &mut files_only
            } else {
                &mut with_parents
            };
            if let Err(e) = group.builder.add_line(None, &pattern) {
                errors.push(error(&format!("invalid pattern: {e}")));
                continue;
            }
            group.rule_of.insert(pattern.clone(), rules.len());
            rules.push(Rule { pattern, owners });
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
        let mut best = rule_index(
            &self.files_only,
            self.files_only.matcher.matched(&abs, false),
        );
        best = best.max(rule_index(
            &self.with_parents,
            self.with_parents.matcher.matched(&abs, false),
        ));
        let mut cur = abs.as_path();
        while let Some(parent) = cur.parent() {
            if parent == Path::new("/") {
                break;
            }
            best = best.max(rule_index(
                &self.with_parents,
                self.with_parents.matcher.matched(parent, true),
            ));
            cur = parent;
        }
        let rule = &self.rules[best?];
        Some(Owned {
            owners: rule.owners.clone(),
            pattern: rule.pattern.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use anyhow::bail;

    use super::*;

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

    fn check_owners(co: &CodeOwners, path: &str, expected: &[&str]) -> Result<()> {
        let got = owners(co, path);
        if got != expected {
            bail!("owners({path:?}) = {got:?}, expected {expected:?}");
        }
        Ok(())
    }

    #[test]
    fn github_documented_examples() -> Result<()> {
        let co = CodeOwners::parse(".github/CODEOWNERS", GITHUB_EXAMPLE);
        if !co.errors.is_empty() {
            bail!("unexpected parse errors: {:?}", co.errors);
        }
        check_owners(&co, "README.md", &["@global-owner1", "@global-owner2"])?;
        check_owners(&co, "src/a/b.js", &["@js-owner"])?;
        check_owners(&co, "main.go", &["docs@example.com"])?;
        check_owners(&co, "notes/x.txt", &["@octo-org/octocats"])?;
        check_owners(&co, "docs/getting-started.md", &["@doctocat"])?;
        check_owners(&co, "docs/build-app/troubleshooting.md", &["@doctocat"])?;
        check_owners(&co, "scripts/deploy.sh", &["@doctocat", "@octocat"])?;
        check_owners(&co, "deeply/nested/logs/a.txt", &["@octocat"])?;
        check_owners(&co, "build/logs/a.log", &["@octocat"])?;
        check_owners(&co, "lib/apps/x.rb", &["@octocat"])?;
        check_owners(&co, "apps/web/x.rb", &["@octocat"])?;
        check_owners(&co, "apps/github/x.rb", &[])?;
        let Some(owned) = co.owners_of("apps/github/x.rb") else {
            bail!("missing rule match for apps/github/x.rb");
        };
        if owned.pattern != "/apps/github" {
            bail!("unexpected pattern: {}", owned.pattern);
        }
        Ok(())
    }

    #[test]
    fn trailing_wildcard_does_not_own_nested_files_but_dir_wildcard_does() -> Result<()> {
        let co = CodeOwners::parse(
            "CODEOWNERS",
            "docs/* docs@example.com\n/packages/foo*/ @org/foo\n",
        );
        if !co.errors.is_empty() {
            bail!("unexpected parse errors: {:?}", co.errors);
        }
        check_owners(&co, "docs/getting-started.md", &["docs@example.com"])?;
        if co.owners_of("docs/build-app/troubleshooting.md").is_some() {
            bail!("docs/* should not match nested file");
        }
        check_owners(&co, "packages/foobar/index.ts", &["@org/foo"])?;
        check_owners(&co, "packages/foobar/sub/a.ts", &["@org/foo"])?;
        Ok(())
    }

    #[test]
    fn escaped_spaces_and_owner_validation() -> Result<()> {
        let co = CodeOwners::parse(
            "CODEOWNERS",
            "docs/getting\\ started.md @docs\nmy folder/ @bad\n",
        );
        check_owners(&co, "docs/getting started.md", &["@docs"])?;
        if co.errors.len() != 1 || co.errors[0].line != 2 {
            bail!("unexpected errors: {:?}", co.errors);
        }
        Ok(())
    }

    #[test]
    fn later_owner_overrides_subdirectory() -> Result<()> {
        let co = CodeOwners::parse("CODEOWNERS", "/apps/ @octocat\n/apps/github @doctocat\n");
        check_owners(&co, "apps/github/x", &["@doctocat"])?;
        check_owners(&co, "apps/web/x", &["@octocat"])?;
        Ok(())
    }

    #[test]
    fn the_later_rule_wins_across_both_kinds_of_pattern() -> Result<()> {
        let co = CodeOwners::parse("CODEOWNERS", "/docs/ @dir\ndocs/* @files\n");
        check_owners(&co, "docs/a.md", &["@files"])?;
        check_owners(&co, "docs/deep/b.md", &["@dir"])?;
        let co = CodeOwners::parse("CODEOWNERS", "docs/* @files\n/docs/ @dir\n");
        check_owners(&co, "docs/a.md", &["@dir"])?;
        let co = CodeOwners::parse("CODEOWNERS", "*.rs @first\n*.rs @second\n");
        check_owners(&co, "src/lib.rs", &["@second"])?;
        Ok(())
    }

    #[test]
    fn paths_are_case_sensitive() -> Result<()> {
        let co = CodeOwners::parse("CODEOWNERS", "/Docs/ @docs\n");
        if co.owners_of("docs/a.md").is_some() {
            bail!("expected case-sensitive mismatch");
        }
        check_owners(&co, "Docs/a.md", &["@docs"])?;
        Ok(())
    }

    #[test]
    fn files_of_3_mb_or_more_are_not_loaded() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut text = "* @a\n".to_string();
        text.push_str(&"#".repeat(usize::try_from(MAX_BYTES)?));
        std::fs::write(dir.path().join("CODEOWNERS"), text)?;
        let Some(co) = CodeOwners::load(dir.path())? else {
            bail!("expected CODEOWNERS load result");
        };
        if co.owners_of("a.rs").is_some() || co.errors.len() != 1 {
            bail!("expected oversized CODEOWNERS error: {:?}", co.errors);
        }
        Ok(())
    }

    #[test]
    fn later_parent_directory_overrides_earlier_narrower_rule() -> Result<()> {
        let co = CodeOwners::parse("CODEOWNERS", "/a/b/ @child-team\n/a/ @parent-team\n");
        check_owners(&co, "a/b/file.ts", &["@parent-team"])?;

        let co = CodeOwners::parse("CODEOWNERS", "glossary.md @docs\n/server/ @backend\n");
        check_owners(&co, "server/glossary.md", &["@backend"])?;
        check_owners(&co, "docs/glossary.md", &["@docs"])?;

        let co = CodeOwners::parse("CODEOWNERS", "/server/ @backend\nglossary.md @docs\n");
        check_owners(&co, "server/glossary.md", &["@docs"])?;
        Ok(())
    }

    #[test]
    fn unsupported_syntax_is_reported_and_skipped() -> Result<()> {
        let co = CodeOwners::parse("CODEOWNERS", "* @a\n!x.js @b\n[ab].md @c\n\\#x @d\n");
        let lines: Vec<usize> = co.errors.iter().map(|e| e.line).collect();
        if lines != vec![2, 3, 4] {
            bail!("unexpected error lines: {lines:?}");
        }
        check_owners(&co, "x.js", &["@a"])?;
        Ok(())
    }
}
