use std::collections::{HashMap, HashSet, VecDeque};

use petgraph::graph::{DiGraph, NodeIndex};

use super::{Edge, Graph, TransitiveViolation, merge_nonzero_min};
use crate::{facts::ImportKind, repo::Config};

impl Graph {
    pub fn transitive_boundary_violations(&self, config: &Config) -> Vec<TransitiveViolation> {
        transitive_violations_on(&self.paths, &self.out, config)
    }

    pub fn new_transitive_boundary_violations_with_overlay(
        &self,
        config: &Config,
        overlay_edges: &HashMap<String, Vec<(String, ImportKind, u32)>>,
        removed: &HashSet<String>,
    ) -> Vec<TransitiveViolation> {
        if !config.has_transitive_boundaries() || overlay_edges.is_empty() {
            return Vec::new();
        }
        let mut all_paths = self.paths.clone();
        let mut index = self.index.clone();
        for (src, targets) in overlay_edges {
            if !index.contains_key(src) {
                let idx = all_paths.len();
                all_paths.push(src.clone());
                index.insert(src.clone(), idx);
            }
            for (target, _, _) in targets {
                if !index.contains_key(target) {
                    let idx = all_paths.len();
                    all_paths.push(target.clone());
                    index.insert(target.clone(), idx);
                }
            }
        }
        let mut out: Vec<Vec<Edge>> = vec![Vec::new(); all_paths.len()];
        for (from_idx, edges) in self.out.iter().enumerate() {
            let src_path = &self.paths[from_idx];
            if overlay_edges.contains_key(src_path) || removed.contains(src_path) {
                continue;
            }
            for e in edges {
                if removed.contains(&self.paths[e.to]) {
                    continue;
                }
                out[from_idx].push(*e);
            }
        }
        for (src, targets) in overlay_edges {
            let Some(&from_idx) = index.get(src) else {
                continue;
            };
            let mut local: Vec<Edge> = Vec::new();
            for (target, kind, line) in targets {
                if removed.contains(target) {
                    continue;
                }
                let Some(&to_idx) = index.get(target) else {
                    continue;
                };
                if from_idx == to_idx {
                    continue;
                }
                let runtime = !kind.is_type_only();
                local.push(Edge {
                    from: from_idx,
                    to: to_idx,
                    load_time: kind.is_load_time(),
                    runtime,
                    propagates: kind.propagates(),
                    line: *line,
                    runtime_line: if runtime { *line } else { 0 },
                    weight: 1.0,
                });
            }
            local.sort_by_key(|a| a.to);
            local.dedup_by(|later, kept| {
                let same = later.to == kept.to;
                if same {
                    kept.load_time |= later.load_time;
                    kept.runtime |= later.runtime;
                    kept.propagates |= later.propagates;
                    kept.line = merge_nonzero_min(kept.line, later.line);
                    kept.runtime_line = merge_nonzero_min(kept.runtime_line, later.runtime_line);
                    kept.weight += later.weight;
                }
                same
            });
            local.sort_by(|a, b| all_paths[a.to].cmp(&all_paths[b.to]));
            out[from_idx] = local;
        }
        let before: HashSet<(String, String, String)> = self
            .transitive_boundary_violations(config)
            .into_iter()
            .map(|v| (v.rule, v.from, v.to))
            .collect();
        transitive_violations_on(&all_paths, &out, config)
            .into_iter()
            .filter(|v| {
                !before.contains(&(v.rule.clone(), v.from.clone(), v.to.clone()))
                    && v.chain.iter().any(|p| overlay_edges.contains_key(p))
            })
            .collect()
    }

    pub fn new_cycles_with_overlay(
        &self,
        overlay_load_edges: &HashMap<String, Vec<String>>,
    ) -> Vec<Vec<String>> {
        if overlay_load_edges.values().all(Vec::is_empty) {
            return Vec::new();
        }
        let mut all_paths = self.paths.clone();
        let mut index = self.index.clone();
        for (src, targets) in overlay_load_edges {
            if !index.contains_key(src) {
                let idx = all_paths.len();
                all_paths.push(src.clone());
                index.insert(src.clone(), idx);
            }
            for target in targets {
                if !index.contains_key(target) {
                    let idx = all_paths.len();
                    all_paths.push(target.clone());
                    index.insert(target.clone(), idx);
                }
            }
        }
        let mut g: DiGraph<(), ()> = DiGraph::with_capacity(all_paths.len(), 0);
        let nodes: Vec<NodeIndex> = (0..all_paths.len()).map(|_| g.add_node(())).collect();
        for (from_idx, edges) in self.out.iter().enumerate() {
            if overlay_load_edges.contains_key(&self.paths[from_idx]) {
                continue;
            }
            for e in edges.iter().filter(|e| e.load_time) {
                g.add_edge(nodes[e.from], nodes[e.to], ());
            }
        }
        for (src, targets) in overlay_load_edges {
            let Some(&from_idx) = index.get(src) else {
                continue;
            };
            for target in targets {
                let Some(&to_idx) = index.get(target) else {
                    continue;
                };
                if from_idx != to_idx {
                    g.add_edge(nodes[from_idx], nodes[to_idx], ());
                }
            }
        }
        let before: HashSet<Vec<String>> = self.cycles().into_iter().collect();
        let mut introduced: Vec<Vec<String>> = petgraph::algo::tarjan_scc(&g)
            .into_iter()
            .filter(|scc| scc.len() > 1)
            .map(|scc| {
                let mut c: Vec<String> = scc
                    .into_iter()
                    .map(|n| all_paths[n.index()].clone())
                    .collect();
                c.sort();
                c
            })
            .filter(|cycle| {
                cycle.iter().any(|p| overlay_load_edges.contains_key(p)) && !before.contains(cycle)
            })
            .collect();
        introduced.sort();
        introduced
    }
}

fn build_reverse_adj(n: usize, out: &[Vec<Edge>], runtime_only: bool) -> Vec<Vec<usize>> {
    let mut rev = vec![Vec::new(); n];
    for edges in out {
        for e in edges {
            if runtime_only && !e.runtime {
                continue;
            }
            rev[e.to].push(e.from);
        }
    }
    rev
}

fn transitive_violations_on(
    paths: &[String],
    out: &[Vec<Edge>],
    config: &Config,
) -> Vec<TransitiveViolation> {
    if !config.has_transitive_boundaries() || paths.is_empty() {
        return Vec::new();
    }
    let n = paths.len();
    let mut rev_all: Option<Vec<Vec<usize>>> = None;
    let mut rev_runtime: Option<Vec<Vec<usize>>> = None;
    let mut violations = Vec::new();

    for rule in config.transitive_boundaries() {
        let from_nodes: Vec<usize> = (0..n).filter(|&i| rule.from.is_match(&paths[i])).collect();
        let mut deny_mask = vec![false; n];
        let mut deny_nodes = Vec::new();
        for (i, path) in paths.iter().enumerate() {
            if rule.deny.is_match(path) {
                deny_mask[i] = true;
                deny_nodes.push(i);
            }
        }
        if from_nodes.is_empty() || deny_nodes.is_empty() {
            continue;
        }
        let rev = if rule.ignore_type_only {
            rev_runtime.get_or_insert_with(|| build_reverse_adj(n, out, true))
        } else {
            rev_all.get_or_insert_with(|| build_reverse_adj(n, out, false))
        };
        let mut can_reach_deny = vec![false; n];
        let mut rev_queue = VecDeque::with_capacity(deny_nodes.len());
        for &d in &deny_nodes {
            can_reach_deny[d] = true;
            rev_queue.push_back(d);
        }
        while let Some(u) = rev_queue.pop_front() {
            for &prev in &rev[u] {
                if !can_reach_deny[prev] {
                    can_reach_deny[prev] = true;
                    rev_queue.push_back(prev);
                }
            }
        }
        for start in from_nodes {
            if !can_reach_deny[start] {
                continue;
            }
            let mut visited = vec![false; n];
            let mut parent: Vec<Option<usize>> = vec![None; n];
            let mut first_line: Vec<u32> = vec![0; n];
            visited[start] = true;
            let mut queue = VecDeque::new();
            queue.push_back(start);
            while let Some(u) = queue.pop_front() {
                for e in &out[u] {
                    if rule.ignore_type_only && !e.runtime {
                        continue;
                    }
                    let next = e.to;
                    if !can_reach_deny[next] || visited[next] {
                        continue;
                    }
                    visited[next] = true;
                    parent[next] = Some(u);
                    first_line[next] = if u == start {
                        if rule.ignore_type_only && e.runtime_line > 0 {
                            e.runtime_line
                        } else {
                            e.line.max(1)
                        }
                    } else {
                        first_line[u]
                    };
                    if deny_mask[next] {
                        if u != start {
                            let mut chain_nodes = vec![next];
                            let mut cur = next;
                            while let Some(prev) = parent[cur] {
                                chain_nodes.push(prev);
                                cur = prev;
                            }
                            chain_nodes.reverse();
                            let chain: Vec<String> = chain_nodes
                                .into_iter()
                                .map(|idx| paths[idx].clone())
                                .collect();
                            violations.push(TransitiveViolation {
                                rule: rule.name.to_string(),
                                from: paths[start].clone(),
                                to: paths[next].clone(),
                                line: first_line[next].max(1),
                                chain,
                            });
                        }
                    } else {
                        queue.push_back(next);
                    }
                }
            }
        }
    }
    violations.sort();
    violations
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use anyhow::{Result, bail};

    use crate::{
        facts::ImportKind,
        graph::{Edge, Graph, Reached, TransitiveViolation},
        repo::Config,
    };

    fn graph(paths: &[&str], edges: &[Edge]) -> Graph {
        let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
        let generated = vec![false; paths.len()];
        let index = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (p.clone(), i))
            .collect();
        Graph::from_parts(
            paths,
            generated,
            index,
            edges.to_vec(),
            HashSet::new(),
            HashMap::new(),
            HashMap::new(),
        )
    }

    fn edge(from: usize, to: usize, load_time: bool) -> Edge {
        Edge {
            from,
            to,
            load_time,
            runtime: load_time,
            propagates: true,
            line: 1,
            runtime_line: if load_time { 1 } else { 0 },
            weight: 1.0,
        }
    }

    #[test]
    fn pagerank_matches_closed_form_two_node_case() -> Result<()> {
        let r =
            graph(&["a", "b"], &[edge(0, 1, true)]).rank(&[], &Config::recommended().pagerank)?;
        if (r[0] - 0.5 / 1.425).abs() >= 1e-5 {
            bail!("unexpected rank: {r:?}");
        }
        if (r.iter().sum::<f64>() - 1.0).abs() >= 1e-9 {
            bail!("ranks did not sum to 1: {r:?}");
        }
        Ok(())
    }

    #[test]
    fn weighted_pagerank_favors_heavier_edges() -> Result<()> {
        let g = graph(
            &["app", "heavy", "light"],
            &[
                Edge {
                    from: 0,
                    to: 1,
                    load_time: true,
                    runtime: true,
                    propagates: true,
                    line: 1,
                    runtime_line: 1,
                    weight: 5.0,
                },
                Edge {
                    from: 0,
                    to: 2,
                    load_time: false,
                    runtime: false,
                    propagates: true,
                    line: 2,
                    runtime_line: 0,
                    weight: 0.5,
                },
            ],
        );
        let r = g.rank(&[], &Config::recommended().pagerank)?;
        if r[1] <= r[2] {
            bail!("expected heavier edge to rank higher: {r:?}");
        }
        Ok(())
    }

    #[test]
    fn personalization_moves_rank_toward_focus() -> Result<()> {
        let g = graph(&["a", "b", "c", "d"], &[edge(0, 2, true), edge(1, 3, true)]);
        let uniform = g.rank(&[], &Config::recommended().pagerank)?;
        if (uniform[2] - uniform[3]).abs() >= 1e-9 {
            bail!("expected symmetric uniform ranks: {uniform:?}");
        }
        let focused = g.rank(&[0], &Config::recommended().pagerank)?;
        if focused[2] <= focused[3] {
            bail!("expected focused node target to rank higher: {focused:?}");
        }
        Ok(())
    }

    #[test]
    fn cycles_ignore_non_load_time_edges() -> Result<()> {
        let g = graph(
            &["a", "b", "c", "d"],
            &[
                edge(0, 1, true),
                edge(1, 0, true),
                edge(2, 3, true),
                edge(3, 2, false),
            ],
        );
        if g.cycles() != vec![vec!["a".to_string(), "b".to_string()]] {
            bail!("unexpected cycles: {:?}", g.cycles());
        }
        Ok(())
    }

    #[test]
    fn duplicate_edges_merge_and_keep_load_time() -> Result<()> {
        let g = graph(
            &["a", "b"],
            &[edge(0, 1, false), edge(0, 1, true), edge(1, 0, true)],
        );
        if g.out[0].len() != 1 || !g.out[0][0].load_time || g.cycles().len() != 1 {
            bail!("duplicate edges did not merge cleanly");
        }
        Ok(())
    }

    #[test]
    fn reverse_reachability_reports_depths_and_skips_non_propagating_mod_edges() -> Result<()> {
        let g = graph(
            &["leaf", "lib", "caller"],
            &[
                Edge {
                    from: 1,
                    to: 0,
                    load_time: false,
                    runtime: true,
                    propagates: false,
                    line: 1,
                    runtime_line: 1,
                    weight: 0.25,
                },
                edge(2, 1, true),
            ],
        );
        if !g.reverse_reachable(&[0]).is_empty() {
            bail!("non-propagating mod edge leaked reachability");
        }
        if g.reverse_reachable(&[1]) != vec![Reached { node: 2, depth: 1 }] {
            bail!(
                "unexpected reverse_reachable: {:?}",
                g.reverse_reachable(&[1])
            );
        }
        Ok(())
    }

    #[test]
    fn pure_barrel_filters_disjoint_symbol_consumers() -> Result<()> {
        let paths = ["a.ts", "b.ts", "index.ts", "uses_a.ts", "uses_b.ts"]
            .map(String::from)
            .to_vec();
        let index: HashMap<String, usize> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (p.clone(), i))
            .collect();
        let edges = vec![
            edge(2, 0, true),
            edge(2, 1, true),
            edge(3, 2, true),
            edge(4, 2, true),
        ];
        let g = Graph::from_parts(
            paths,
            vec![false; 5],
            index,
            edges,
            HashSet::from([2]),
            HashMap::from([
                ((2, 0), HashSet::from(["A".to_string()])),
                ((2, 1), HashSet::from(["B".to_string()])),
            ]),
            HashMap::from([
                ((3, 2), HashSet::from(["A".to_string()])),
                ((4, 2), HashSet::from(["B".to_string()])),
            ]),
        );
        let mut r = g.reverse_reachable(&[0]);
        r.sort();
        if r != vec![Reached { node: 2, depth: 1 }, Reached { node: 3, depth: 2 }] {
            bail!("unexpected barrel reachability: {r:?}");
        }
        Ok(())
    }

    #[test]
    fn pure_barrel_reached_from_two_origins_checks_each_origin() -> Result<()> {
        let paths = ["seed.ts", "a.ts", "b.ts", "index.ts", "uses_b.ts"]
            .map(String::from)
            .to_vec();
        let index: HashMap<String, usize> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (p.clone(), i))
            .collect();
        let edges = vec![
            edge(1, 0, true),
            edge(2, 0, true),
            edge(3, 1, true),
            edge(3, 2, true),
            edge(4, 3, true),
        ];
        let g = Graph::from_parts(
            paths,
            vec![false; 5],
            index,
            edges,
            HashSet::from([3]),
            HashMap::from([
                ((3, 1), HashSet::from(["A".to_string()])),
                ((3, 2), HashSet::from(["*".to_string()])),
            ]),
            HashMap::from([((4, 3), HashSet::from(["B".to_string()]))]),
        );
        let mut r = g.reverse_reachable(&[0]);
        r.sort();
        let expected = vec![
            Reached { node: 1, depth: 1 },
            Reached { node: 2, depth: 1 },
            Reached { node: 3, depth: 2 },
            Reached { node: 4, depth: 3 },
        ];
        if r != expected {
            bail!("a barrel reached from two origins lost the second origin: {r:?}");
        }
        Ok(())
    }

    #[test]
    fn transitive_boundaries_respect_ignore_type_only_and_overlay() -> Result<()> {
        let paths = [
            "src/components/list-up/panel.tsx",
            "src/engines/list-up.ts",
            "src/engines/metrics-trid-governance.ts",
            "src/views/portal/view.tsx",
        ]
        .map(String::from)
        .to_vec();
        let index: HashMap<String, usize> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (p.clone(), i))
            .collect();
        let cfg = Config::parse(
            std::path::Path::new(".codemap.toml"),
            concat!(
                "[[boundaries]]\n",
                "name = \"portal-isolated\"\n",
                "from = [\"src/views/portal/**\"]\n",
                "deny = [\"src/engines/metrics-trid-governance*\"]\n",
                "transitive = true\n",
                "ignore_type_only = true\n",
            ),
        )?;
        let g_type_only = Graph::from_parts(
            paths.clone(),
            vec![false; paths.len()],
            index.clone(),
            vec![
                Edge {
                    from: 3,
                    to: 0,
                    load_time: true,
                    runtime: true,
                    propagates: true,
                    line: 4,
                    runtime_line: 4,
                    weight: 1.0,
                },
                Edge {
                    from: 0,
                    to: 1,
                    load_time: true,
                    runtime: true,
                    propagates: true,
                    line: 2,
                    runtime_line: 2,
                    weight: 1.0,
                },
                Edge {
                    from: 1,
                    to: 2,
                    load_time: false,
                    runtime: false,
                    propagates: true,
                    line: 1,
                    runtime_line: 0,
                    weight: 0.5,
                },
            ],
            HashSet::new(),
            HashMap::new(),
            HashMap::new(),
        );
        if !g_type_only.transitive_boundary_violations(&cfg).is_empty() {
            bail!("type-only hop should not trigger ignore_type_only transitive boundary");
        }
        let overlay = HashMap::from([(
            "src/engines/list-up.ts".to_string(),
            vec![(
                "src/engines/metrics-trid-governance.ts".to_string(),
                ImportKind::Static,
                9,
            )],
        )]);
        let introduced = g_type_only.new_transitive_boundary_violations_with_overlay(
            &cfg,
            &overlay,
            &HashSet::new(),
        );
        let expected_chain = vec![
            "src/views/portal/view.tsx".to_string(),
            "src/components/list-up/panel.tsx".to_string(),
            "src/engines/list-up.ts".to_string(),
            "src/engines/metrics-trid-governance.ts".to_string(),
        ];
        if introduced
            != vec![TransitiveViolation {
                rule: "portal-isolated".to_string(),
                from: "src/views/portal/view.tsx".to_string(),
                to: "src/engines/metrics-trid-governance.ts".to_string(),
                line: 4,
                chain: expected_chain,
            }]
        {
            bail!("unexpected transitive overlay violations: {introduced:?}");
        }
        Ok(())
    }
}
