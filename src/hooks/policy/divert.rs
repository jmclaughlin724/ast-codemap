use std::{collections::HashMap, io::ErrorKind, path::Path};

use anyhow::{Context, Result};
use tower_lsp_server::gen_lsp_types::Diagnostic;

use crate::{
    analysis::findings::{CanonicalOwner, FindingKind, ProposedFinding},
    hooks::{CONTEXT_LIMIT, bounded, joined},
    lsp::{DiagnosticRelatedTarget, build_diagnostic},
    repo::Repo,
};

fn read_optional_source(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::InvalidData) => Ok(None),
        Err(err) => Err(err).with_context(|| format!("reading {}", path.display())),
    }
}

pub(super) fn findings_to_lsp_diagnostics(
    repo: &Repo,
    findings: &[ProposedFinding],
    proposed_texts: &HashMap<String, String>,
) -> Result<Vec<Diagnostic>> {
    let mut out = Vec::with_capacity(findings.len());
    for finding in findings {
        let text_owned = if proposed_texts.contains_key(&finding.path) {
            None
        } else {
            read_optional_source(&repo.root.join(&finding.path))?
        };
        let text = proposed_texts
            .get(&finding.path)
            .map(String::as_str)
            .or(text_owned.as_deref());
        let related: Vec<DiagnosticRelatedTarget> = finding
            .related_owners()
            .iter()
            .map(|o| DiagnosticRelatedTarget {
                path: repo.root.join(&o.path),
                line: o.line,
                message: format_owner_related(o),
            })
            .collect();
        let data = match &finding.kind {
            FindingKind::Boundary { chain, .. } if !chain.is_empty() => serde_json::json!({
                "path": finding.path,
                "line": finding.line,
                "rule": finding.rule_code(),
                "chain": chain,
            }),
            _ => serde_json::json!({
                "path": finding.path,
                "line": finding.line,
                "rule": finding.rule_code(),
            }),
        };
        out.push(build_diagnostic(
            text,
            finding.line,
            finding.rule_code(),
            finding.message(),
            related,
            Some(data),
        ));
    }
    Ok(out)
}

fn format_owner_related(owner: &CanonicalOwner) -> String {
    let mut parts = vec![format!(
        "canonical owner {}:{} ({} `{}`, {} direct dependents)",
        owner.path, owner.line, owner.kind, owner.signature, owner.direct_dependents
    )];
    if !owner.tests.is_empty() {
        parts.push(format!("tests: {}", joined(&owner.tests, 120)));
    }
    if let Some(co) = &owner.codeowners
        && !co.is_empty()
    {
        parts.push(format!("CODEOWNERS: {}", co.join(" ")));
    }
    parts.join("; ")
}

pub(super) fn format_divert_context(findings: &[ProposedFinding]) -> Option<String> {
    let mut lines = Vec::new();
    for finding in findings {
        match &finding.kind {
            FindingKind::DuplicateSymbol { name, kind, owners }
            | FindingKind::DuplicateBody { name, kind, owners } => {
                if !owners.is_empty() {
                    lines.push(format!(
                        "Divert for {kind} `{name}` proposed in {}:{} — reuse or extend an existing owner instead of creating a duplicate:",
                        finding.path, finding.line
                    ));
                    for owner in owners.iter().take(3) {
                        lines.push(format!("- {}", format_owner_related(owner)));
                    }
                }
            }
            FindingKind::SingleOwner {
                rule,
                owner,
                name,
                kind,
                owners,
            } => {
                lines.push(format!(
                    "Divert for single_owner rule {rule:?} on {kind} `{name}` in {}:{} — place or extend it under `{owner}`.",
                    finding.path, finding.line
                ));
                for existing in owners.iter().take(3) {
                    lines.push(format!("- {}", format_owner_related(existing)));
                }
            }
            FindingKind::Boundary {
                rule,
                target,
                chain,
            } => {
                if chain.is_empty() {
                    lines.push(format!(
                        "Boundary rule {rule:?} forbids {} from importing {target}; route through an allowed layer or existing public facade.",
                        finding.path
                    ));
                } else {
                    lines.push(format!(
                        "Transitive boundary rule {rule:?} forbids {} from reaching {target} via {}; break the runtime import chain or use `import type` if only types are needed.",
                        finding.path,
                        chain.join(" -> ")
                    ));
                }
            }
            FindingKind::Cycle { cycle } => {
                lines.push(format!(
                    "Load-time import cycle detected ({}); break the cycle by extracting shared types or moving the dependency to an existing lower layer.",
                    cycle.join(" -> ")
                ));
            }
            FindingKind::IndirectImport {
                name,
                target,
                owners,
            } => {
                lines.push(format!(
                    "Divert for `{name}` imported through {target} in {}:{} — import it by name from the module that declares it:",
                    finding.path, finding.line
                ));
                for owner in owners.iter().take(3) {
                    lines.push(format!("- {}", format_owner_related(owner)));
                }
            }
            FindingKind::PassThroughWrapper {
                name,
                callee,
                target,
            } => {
                lines.push(format!(
                    "Divert for `{name}` in {}:{} — it only forwards its parameters to `{callee}`; delete it and have callers import `{callee}` from {target}.",
                    finding.path, finding.line
                ));
            }
            FindingKind::UnresolvedImport { .. }
            | FindingKind::ParseError { .. }
            | FindingKind::TypeAssertion { .. } => {}
            FindingKind::Alias { owners, .. } => {
                for owner in owners {
                    lines.push(format!("- {}", format_owner_related(owner)));
                }
            }
            FindingKind::ReExport {
                name,
                specifier,
                owners,
            } => {
                lines.push(format!(
                    "Divert for the re-export of `{name}` from `{specifier}` in {}:{} — delete it, and import each item by name from its declaring module in every file that uses it:",
                    finding.path, finding.line
                ));
                for owner in owners.iter().take(3) {
                    lines.push(format!("- {}", format_owner_related(owner)));
                }
            }
            FindingKind::GlobImport { specifier, owners } => {
                lines.push(format!(
                    "Divert for the glob import of `{specifier}` in {}:{} — replace it with a named import of each item the file uses, from the module that declares it:",
                    finding.path, finding.line
                ));
                for owner in owners.iter().take(3) {
                    lines.push(format!("- {}", format_owner_related(owner)));
                }
            }
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(bounded(lines, CONTEXT_LIMIT))
}

pub(super) fn format_findings_summary(header: &str, findings: &[ProposedFinding]) -> String {
    let lines = findings
        .iter()
        .map(|f| format!("- [{}] {}", f.rule_code(), f.message()));
    bounded(
        std::iter::once(header.to_string()).chain(lines),
        CONTEXT_LIMIT,
    )
}
