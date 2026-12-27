use crate::facts::SymbolKind;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CanonicalOwner {
    pub path: String,
    pub line: u32,
    pub name: String,
    pub kind: SymbolKind,
    pub signature: String,
    pub direct_dependents: usize,
    pub pagerank: f64,
    pub tests: Vec<String>,
    pub codeowners: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FindingKind {
    Alias {
        name: String,
        specifier: String,
        owners: Vec<CanonicalOwner>,
    },
    TypeAssertion {
        name: String,
    },
    ParseError {
        reason: String,
    },
    UnresolvedImport {
        specifier: String,
    },
    Boundary {
        rule: String,
        target: String,
        chain: Vec<String>,
    },
    Cycle {
        cycle: Vec<String>,
    },
    DuplicateSymbol {
        name: String,
        kind: SymbolKind,
        owners: Vec<CanonicalOwner>,
    },
    DuplicateBody {
        name: String,
        kind: SymbolKind,
        owners: Vec<CanonicalOwner>,
    },
    SingleOwner {
        rule: String,
        owner: String,
        name: String,
        kind: SymbolKind,
        owners: Vec<CanonicalOwner>,
    },
    IndirectImport {
        name: String,
        target: String,
        owners: Vec<CanonicalOwner>,
    },
    PassThroughWrapper {
        name: String,
        callee: String,
        target: String,
    },
    ReExport {
        name: String,
        specifier: String,
        owners: Vec<CanonicalOwner>,
    },
    GlobImport {
        specifier: String,
        owners: Vec<CanonicalOwner>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProposedFinding {
    pub path: String,
    pub line: u32,
    pub kind: FindingKind,
}

impl ProposedFinding {
    pub fn rule_code(&self) -> &'static str {
        match &self.kind {
            FindingKind::Alias { .. } => "codemap/alias",
            FindingKind::TypeAssertion { .. } => "codemap/type-assertion",
            FindingKind::ParseError { .. } => "codemap/parse-error",
            FindingKind::UnresolvedImport { .. } => "codemap/unresolved-import",
            FindingKind::Boundary { .. } => "codemap/boundary",
            FindingKind::Cycle { .. } => "codemap/cycle",
            FindingKind::DuplicateSymbol { .. } => "codemap/duplicate-symbol",
            FindingKind::DuplicateBody { .. } => "codemap/duplicate-body",
            FindingKind::SingleOwner { .. } => "codemap/single-owner",
            FindingKind::IndirectImport { .. } => "codemap/indirect-import",
            FindingKind::PassThroughWrapper { .. } => "codemap/pass-through-wrapper",
            FindingKind::ReExport { .. } => "codemap/re-export",
            FindingKind::GlobImport { .. } => "codemap/glob-import",
        }
    }

    pub fn identity(&self) -> String {
        let rule = self.rule_code();
        let path = &self.path;
        match &self.kind {
            FindingKind::ParseError { reason } => format!("{rule}|{path}|{reason}"),
            FindingKind::UnresolvedImport { specifier } => format!("{rule}|{path}|{specifier}"),
            FindingKind::Boundary {
                rule: name, target, ..
            } => format!("{rule}|{path}|{name}|{target}"),
            FindingKind::Cycle { cycle } => {
                let mut paths = cycle.clone();
                paths.sort();
                format!("{rule}|{}", paths.join("|"))
            }
            FindingKind::DuplicateSymbol { name, kind, .. }
            | FindingKind::DuplicateBody { name, kind, .. } => {
                format!("{rule}|{path}|{name}|{kind:?}")
            }
            FindingKind::SingleOwner {
                rule: rule_name,
                owner,
                name,
                kind,
                ..
            } => format!("{rule}|{path}|{rule_name}|{owner}|{name}|{kind:?}"),
            FindingKind::IndirectImport { name, target, .. } => {
                format!("{rule}|{path}|{name}|{target}")
            }
            FindingKind::PassThroughWrapper {
                name,
                callee,
                target,
            } => format!("{rule}|{path}|{name}|{callee}|{target}"),
            FindingKind::TypeAssertion { name } => format!("{rule}|{path}|{name}"),
            FindingKind::Alias {
                name, specifier, ..
            }
            | FindingKind::ReExport {
                name, specifier, ..
            } => format!("{rule}|{path}|{name}|{specifier}"),
            FindingKind::GlobImport { specifier, .. } => format!("{rule}|{path}|{specifier}"),
        }
    }

    pub fn message(&self) -> String {
        match &self.kind {
            FindingKind::Alias { name, .. } => format!(
                "{}:{}: use `{name}` directly without introducing an alias",
                self.path, self.line
            ),
            FindingKind::TypeAssertion { name } => format!(
                "{}:{}: remove the {name} and narrow the value through a checked operation",
                self.path, self.line
            ),
            FindingKind::ParseError { reason } => {
                format!("{}:{}: syntax/parse error: {reason}", self.path, self.line)
            }
            FindingKind::UnresolvedImport { specifier } => format!(
                "{}:{}: import {specifier:?} does not resolve to a file",
                self.path, self.line
            ),
            FindingKind::Boundary {
                rule,
                target,
                chain,
            } => {
                if chain.is_empty() {
                    format!(
                        "{}:{}: importing {target} breaks .codemap.toml boundary rule {rule:?}",
                        self.path, self.line
                    )
                } else {
                    format!(
                        "{}:{}: transitively importing {target} breaks .codemap.toml boundary rule {rule:?} ({})",
                        self.path,
                        self.line,
                        chain.join(" -> ")
                    )
                }
            }
            FindingKind::Cycle { cycle } => format!(
                "{}:{}: introduces load-time import cycle: {}",
                self.path,
                self.line,
                cycle.join(" -> ")
            ),
            FindingKind::DuplicateSymbol { name, kind, owners } => {
                let first = owners.first().map(|o| {
                    format!(
                        "{}:{} (`{}`, {} direct dependents)",
                        o.path, o.line, o.signature, o.direct_dependents
                    )
                });
                match first {
                    Some(target) => format!(
                        "{}:{}: exported {kind} `{name}` duplicates canonical owner at {target}; import or extend the existing owner instead",
                        self.path, self.line
                    ),
                    None => format!(
                        "{}:{}: exported {kind} `{name}` duplicates an existing declaration",
                        self.path, self.line
                    ),
                }
            }
            FindingKind::DuplicateBody { name, kind, owners } => {
                let first = owners.first().map(|o| {
                    format!(
                        "{}:{} (`{}` / `{}`, {} direct dependents)",
                        o.path, o.line, o.name, o.signature, o.direct_dependents
                    )
                });
                match first {
                    Some(target) => format!(
                        "{}:{}: {kind} `{name}` duplicates the normalized implementation of {target}; reuse the existing owner instead",
                        self.path, self.line
                    ),
                    None => format!(
                        "{}:{}: {kind} `{name}` duplicates an existing implementation",
                        self.path, self.line
                    ),
                }
            }
            FindingKind::SingleOwner {
                rule,
                owner,
                name,
                kind,
                ..
            } => format!(
                "{}:{}: exported {kind} `{name}` violates single_owner rule {rule:?}; move or extend it under `{owner}`",
                self.path, self.line
            ),
            FindingKind::IndirectImport {
                name,
                target,
                owners,
            } => match owners.first() {
                Some(owner) => format!(
                    "{}:{}: `{name}` is imported from `{target}`, which does not declare it; import it directly from `{}:{}`",
                    self.path, self.line, owner.path, owner.line
                ),
                None => format!(
                    "{}:{}: `{name}` is imported from `{target}`, which does not declare it; import it from its declaring module",
                    self.path, self.line
                ),
            },
            FindingKind::PassThroughWrapper {
                name,
                callee,
                target,
            } => format!(
                "{}:{}: exported `{name}` only forwards its parameters to `{callee}` from `{target}`; delete the wrapper and call `{callee}` from `{target}` directly",
                self.path, self.line
            ),
            FindingKind::ReExport {
                name,
                specifier,
                owners,
            } => {
                let item = if name == "*" {
                    "every export".to_string()
                } else {
                    format!("`{name}`")
                };
                match owners.first() {
                    Some(owner) => format!(
                        "{}:{}: re-exports {item} of `{specifier}`; delete the re-export and import each item by name from its declaring module `{}:{}` where it is used",
                        self.path, self.line, owner.path, owner.line
                    ),
                    None => format!(
                        "{}:{}: re-exports {item} of `{specifier}`; delete the re-export and import each item by name from `{specifier}` where it is used",
                        self.path, self.line
                    ),
                }
            }
            FindingKind::GlobImport { specifier, owners } => match owners.first() {
                Some(owner) => format!(
                    "{}:{}: glob-imports `{specifier}`; import each used item by name from its declaring module `{}`",
                    self.path, self.line, owner.path
                ),
                None => format!(
                    "{}:{}: glob-imports `{specifier}`; import each used item by name from `{specifier}`",
                    self.path, self.line
                ),
            },
        }
    }

    pub fn related_owners(&self) -> &[CanonicalOwner] {
        match &self.kind {
            FindingKind::DuplicateSymbol { owners, .. }
            | FindingKind::DuplicateBody { owners, .. }
            | FindingKind::SingleOwner { owners, .. }
            | FindingKind::IndirectImport { owners, .. }
            | FindingKind::Alias { owners, .. }
            | FindingKind::ReExport { owners, .. }
            | FindingKind::GlobImport { owners, .. } => owners,
            FindingKind::TypeAssertion { .. }
            | FindingKind::ParseError { .. }
            | FindingKind::UnresolvedImport { .. }
            | FindingKind::Boundary { .. }
            | FindingKind::Cycle { .. }
            | FindingKind::PassThroughWrapper { .. } => &[],
        }
    }
}

pub(crate) fn introduced_findings(
    before: Vec<ProposedFinding>,
    after: Vec<ProposedFinding>,
) -> Vec<ProposedFinding> {
    let mut remaining: HashMap<String, usize> = HashMap::new();
    for finding in before {
        *remaining.entry(finding.identity()).or_default() += 1;
    }
    let mut introduced = Vec::new();
    for finding in after {
        if let Some(count) = remaining.get_mut(&finding.identity())
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        introduced.push(finding);
    }
    introduced
}
