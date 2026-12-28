mod overlay;

use std::collections::{HashMap, HashSet, VecDeque, hash_map::Entry};

use anyhow::{Result, bail};
use petgraph::graph::{DiGraph, NodeIndex};
use rusqlite::Connection;

use crate::{
    facts::{ImportKind, IndirectionKind},
    repo::PageRankConfig,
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
