use super::{Analysis, findings::CanonicalOwner};
use crate::facts::SymbolKind;
use anyhow::{Result, anyhow};
use std::collections::BTreeSet;

impl Analysis<'_> {
    pub(super) fn enrich(
        &self,
        path: String,
        line: u32,
        name: String,
        kind: SymbolKind,
        signature: String,
    ) -> Result<CanonicalOwner> {
        let (direct_dependents, pagerank, tests) = match self.graph.node(&path) {
            Some(node) => {
                let reach = self.graph.reverse_reachable(&[node]);
                let mut tests: BTreeSet<String> = reach
                    .iter()
                    .map(|r| self.graph.paths[r.node].clone())
                    .filter(|p| self.known_tests.contains(p))
                    .collect();
                if self.known_tests.contains(&path) {
                    tests.insert(path.clone());
                }
                let ranks = self.pagerank.get_or_init(|| {
                    self.graph
                        .rank(&[], self.pagerank_config)
                        .map_err(|error| format!("{error:#}"))
                });
                let rank = match ranks {
                    Ok(ranks) => ranks.get(node).copied().unwrap_or(0.0),
                    Err(error) => return Err(anyhow!(error.clone())),
                };
                (
                    self.graph.direct_importer_count(&path),
                    rank,
                    tests.into_iter().collect(),
                )
            }
            None => (0, 0.0, Vec::new()),
        };
        let codeowners = self
            .codeowners
            .as_ref()
            .and_then(|c| c.owners_of(&path))
            .map(|o| o.owners);
        Ok(CanonicalOwner {
            path,
            line,
            name,
            kind,
            signature,
            direct_dependents,
            pagerank,
            tests,
            codeowners,
        })
    }
}

pub(super) fn generated_first(
    mut generated: Vec<CanonicalOwner>,
    mut written: Vec<CanonicalOwner>,
) -> Vec<CanonicalOwner> {
    rank_owners(&mut generated);
    rank_owners(&mut written);
    generated.append(&mut written);
    generated
}

pub(super) fn rank_owners(owners: &mut [CanonicalOwner]) {
    owners.sort_by(|a, b| {
        b.direct_dependents
            .cmp(&a.direct_dependents)
            .then_with(|| b.pagerank.total_cmp(&a.pagerank))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
    });
}
