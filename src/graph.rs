use std::collections::{HashMap, HashSet, VecDeque, hash_map::Entry};

use anyhow::{Result, bail};
use petgraph::graph::{DiGraph, NodeIndex};
use rusqlite::Connection;

use crate::{
    facts::{ImportKind, IndirectionKind},
    repo::{Config, PageRankConfig},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub load_time: bool,
    pub runtime: bool,
    pub propagates: bool,
    pub line: u32,
    pub runtime_line: u32,
    pub weight: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TransitiveViolation {
    pub rule: String,
    pub from: String,
    pub to: String,
    pub line: u32,
    pub chain: Vec<String>,
}

fn merge_nonzero_min(a: u32, b: u32) -> u32 {
    match (a, b) {
        (0, x) | (x, 0) => x,
        (x, y) => x.min(y),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Reached {
    pub node: usize,
    pub depth: u32,
}

pub struct Graph {
    pub paths: Vec<String>,
    pub generated: Vec<bool>,
    index: HashMap<String, usize>,
    out: Vec<Vec<Edge>>,
    rev: Vec<Vec<usize>>,
    rev_prop: Vec<Vec<usize>>,
    pure_barrels: HashSet<usize>,
    barrel_reexports: HashMap<(usize, usize), HashSet<String>>,
    imported_symbols: HashMap<(usize, usize), HashSet<String>>,
}

fn parse_symbols(raw: &str) -> HashSet<String> {
    raw.lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

impl Graph {
    pub fn load(conn: &Connection) -> Result<Graph> {
        let _snapshot = if conn.is_autocommit() {
            Some(conn.unchecked_transaction()?)
        } else {
            None
        };
        let mut paths: Vec<String> = Vec::new();
        let mut generated: Vec<bool> = Vec::new();
        let mut file_ids: Vec<i64> = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT id, path, generated FROM files
                 WHERE lang IS NOT NULL
                    OR EXISTS (SELECT 1 FROM imports i WHERE i.target = files.path)
                 ORDER BY path",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                file_ids.push(r.get(0)?);
                paths.push(r.get(1)?);
                generated.push(r.get(2)?);
            }
        }
        let index: HashMap<String, usize> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (p.clone(), i))
            .collect();
        let id_to_node: HashMap<i64, usize> = file_ids
            .iter()
            .enumerate()
            .map(|(node, &id)| (id, node))
            .collect();

        let mut has_local_defs: HashSet<usize> = HashSet::new();
        {
            let mut stmt =
                conn.prepare("SELECT DISTINCT file_id FROM symbols WHERE kind != 'module'")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                if let Some(&node) = id_to_node.get(&r.get::<_, i64>(0)?) {
                    has_local_defs.insert(node);
                }
            }
        }

        let mut stmt = conn.prepare(
            "SELECT s.path, i.target, i.kind, i.weight, i.symbols, i.line,
                    CASE WHEN i.kind = ?1 THEN (
                        SELECT json_group_array(x.name) FROM indirections x
                        WHERE x.file_id = i.src AND x.specifier = i.specifier AND x.kind = ?2
                    ) END
             FROM imports i JOIN files s ON s.id = i.src
             WHERE i.target IS NOT NULL",
        )?;
        let mut edges: Vec<Edge> = Vec::new();
        let mut barrel_reexports: HashMap<(usize, usize), HashSet<String>> = HashMap::new();
        let mut imported_symbols: HashMap<(usize, usize), HashSet<String>> = HashMap::new();
        let mut has_reexport_out: HashSet<usize> = HashSet::new();

        let mut rows = stmt.query((
            ImportKind::ReExport,
            <&str>::from(IndirectionKind::ReExport),
        ))?;
        while let Some(r) = rows.next()? {
            let from_path: String = r.get(0)?;
            let to_path: String = r.get(1)?;
            let kind: ImportKind = r.get(2)?;
            let raw_weight: u32 = r.get(3)?;
            let syms_raw: String = r.get(4)?;
            let line: u32 = r.get(5)?;
            let (Some(&from), Some(&to)) = (index.get(&from_path), index.get(&to_path)) else {
                continue;
            };
            if from == to {
                continue;
            }
            let base = f64::from(raw_weight.max(1));
            let weight = match kind {
                ImportKind::Type | ImportKind::PythonType => 0.5 * base,
                ImportKind::Mod => 0.25,
                _ => base,
            };
            let propagates = kind.propagates();
            let runtime = !kind.is_type_only();
            let runtime_line = if runtime { line } else { 0 };
            edges.push(Edge {
                from,
                to,
                load_time: kind.is_load_time(),
                runtime,
                propagates,
                line,
                runtime_line,
                weight,
            });
            let mut consumed = parse_symbols(&syms_raw);
            if kind == ImportKind::ReExport {
                has_reexport_out.insert(from);
                if consumed.is_empty() {
                    consumed.insert("*".to_string());
                }
                barrel_reexports
                    .entry((from, to))
                    .or_default()
                    .extend(consumed);
                consumed = serde_json::from_str(&r.get::<_, String>(6)?)?;
            }
            if propagates {
                if consumed.is_empty() {
                    consumed.insert("*".to_string());
                }
                imported_symbols
                    .entry((from, to))
                    .or_default()
                    .extend(consumed);
            }
        }

        let pure_barrels: HashSet<usize> = has_reexport_out
            .into_iter()
            .filter(|n| !has_local_defs.contains(n))
            .collect();

        Ok(Graph::from_parts(
            paths,
            generated,
            index,
            edges,
            pure_barrels,
            barrel_reexports,
            imported_symbols,
        ))
    }

    fn from_parts(
        paths: Vec<String>,
        generated: Vec<bool>,
        index: HashMap<String, usize>,
        mut edges: Vec<Edge>,
        pure_barrels: HashSet<usize>,
        barrel_reexports: HashMap<(usize, usize), HashSet<String>>,
        imported_symbols: HashMap<(usize, usize), HashSet<String>>,
    ) -> Graph {
        edges.sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.to.cmp(&b.to)));
        edges.dedup_by(|later, kept| {
            let same = later.from == kept.from && later.to == kept.to;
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
        let mut out = vec![Vec::new(); paths.len()];
        let mut rev = vec![Vec::new(); paths.len()];
        let mut rev_prop = vec![Vec::new(); paths.len()];
        for e in edges {
            out[e.from].push(e);
            rev[e.to].push(e.from);
            if e.propagates {
                rev_prop[e.to].push(e.from);
            }
        }
        Graph {
            paths,
            generated,
            index,
            out,
            rev,
            rev_prop,
            pure_barrels,
            barrel_reexports,
            imported_symbols,
        }
    }

    pub fn node(&self, path: &str) -> Option<usize> {
        self.index.get(path).copied()
    }

    pub fn len(&self) -> usize {
        self.paths.len()
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub fn dependents_of(&self, node: usize) -> &[usize] {
        &self.rev[node]
    }

    pub fn propagating_dependents_of(&self, node: usize) -> &[usize] {
        &self.rev_prop[node]
    }

    pub fn dependencies_of(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        self.out[node].iter().map(|e| e.to)
    }

    pub fn cycles(&self) -> Vec<Vec<String>> {
        let mut g: DiGraph<(), ()> = DiGraph::with_capacity(self.len(), 0);
        let nodes: Vec<NodeIndex> = (0..self.len()).map(|_| g.add_node(())).collect();
        for e in self.out.iter().flatten().filter(|e| e.load_time) {
            g.add_edge(nodes[e.from], nodes[e.to], ());
        }
        let mut cycles: Vec<Vec<String>> = petgraph::algo::tarjan_scc(&g)
            .into_iter()
            .filter(|scc| scc.len() > 1)
            .map(|scc| {
                let mut c: Vec<String> = scc
                    .into_iter()
                    .map(|n| self.paths[n.index()].clone())
                    .collect();
                c.sort();
                c
            })
            .collect();
        cycles.sort();
        cycles
    }

    pub fn direct_importer_count(&self, path: &str) -> usize {
        self.node(path).map_or(0, |node| self.rev_prop[node].len())
    }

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

    fn barrel_propagates(&self, origin: usize, barrel: usize, consumer: usize) -> bool {
        if !self.pure_barrels.contains(&barrel) {
            return true;
        }
        let Some(reexported) = self.barrel_reexports.get(&(barrel, origin)) else {
            return true;
        };
        if reexported.is_empty() || reexported.contains("*") {
            return true;
        }
        let Some(consumed) = self.imported_symbols.get(&(consumer, barrel)) else {
            return true;
        };
        if consumed.is_empty() || consumed.contains("*") {
            return true;
        }
        reexported.iter().any(|s| consumed.contains(s))
    }

    pub fn reverse_reachable(&self, seeds: &[usize]) -> Vec<Reached> {
        let mut depths: HashMap<usize, u32> = seeds.iter().map(|&node| (node, 0)).collect();
        let mut expanded: HashSet<(usize, Option<usize>)> = HashSet::new();
        let mut queue: VecDeque<(Reached, Option<usize>)> = seeds
            .iter()
            .map(|&node| (Reached { node, depth: 0 }, None))
            .collect();
        let mut out = Vec::new();
        while let Some((r, prev)) = queue.pop_front() {
            if !expanded.insert((r.node, prev)) {
                continue;
            }
            for &next_node in &self.rev_prop[r.node] {
                if let Some(origin) = prev
                    && !self.barrel_propagates(origin, r.node, next_node)
                {
                    continue;
                }
                match depths.entry(next_node) {
                    Entry::Vacant(slot) => {
                        let next = Reached {
                            node: next_node,
                            depth: r.depth + 1,
                        };
                        slot.insert(next.depth);
                        out.push(next);
                        queue.push_back((next, Some(r.node)));
                    }
                    Entry::Occupied(slot) => {
                        if self.pure_barrels.contains(&next_node) {
                            let reached = Reached {
                                node: next_node,
                                depth: *slot.get(),
                            };
                            queue.push_back((reached, Some(r.node)));
                        }
                    }
                }
            }
        }
        out
    }

    pub fn rank(&self, focus: &[usize], cfg: &PageRankConfig) -> Result<Vec<f64>> {
        let n = self.len();
        if n == 0 {
            return Ok(Vec::new());
        }
        let nf = f64::from(u32::try_from(n)?);
        let p: Vec<f64> = if focus.is_empty() {
            vec![1.0 / nf; n]
        } else {
            let set: HashSet<usize> = focus.iter().copied().collect();
            let w = 1.0 / f64::from(u32::try_from(set.len())?);
            (0..n)
                .map(|i| if set.contains(&i) { w } else { 0.0 })
                .collect()
        };
        let mut x = vec![1.0 / nf; n];
        let out_weights: Vec<f64> = self
            .out
            .iter()
            .map(|outs| outs.iter().map(|e| e.weight).sum())
            .collect();
        let dangling: Vec<usize> = (0..n).filter(|&u| out_weights[u] <= 0.0).collect();
        for _ in 0..cfg.max_iter {
            let last = x;
            x = vec![0.0; n];
            let dangle: f64 = cfg.alpha * dangling.iter().map(|&u| last[u]).sum::<f64>();
            for (u, outs) in self.out.iter().enumerate() {
                let total_w = out_weights[u];
                if total_w <= 0.0 {
                    continue;
                }
                let mass = cfg.alpha * last[u] / total_w;
                for e in outs {
                    x[e.to] += mass * e.weight;
                }
            }
            for (i, xi) in x.iter_mut().enumerate() {
                *xi += dangle * p[i] + (1.0 - cfg.alpha) * p[i];
            }
            let err: f64 = x.iter().zip(&last).map(|(a, b)| (a - b).abs()).sum();
            if err < nf * cfg.tol {
                return Ok(x);
            }
        }
        bail!("PageRank did not converge in {} iterations", cfg.max_iter)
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

    use super::{Edge, Graph, Reached, TransitiveViolation};
    use crate::facts::ImportKind;
    use crate::repo::Config;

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
