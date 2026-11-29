//! The file import graph: cycles (petgraph's Tarjan SCC), reverse reachability for impact, and
//! ranking by personalized PageRank.
//!
//! PageRank follows networkx `pagerank` (dangling mass spread by the personalization vector,
//! convergence when the L1 change is below N * tol) with the `[pagerank]` values from
//! `.codemap.toml`. It is a power iteration over the edge list because petgraph's `page_rank` is
//! O(n·|V|²·|E|).

use std::collections::{HashMap, HashSet, VecDeque};

use anyhow::{Result, bail};
use petgraph::graph::{DiGraph, NodeIndex};
use rusqlite::Connection;

use crate::{repo::PageRankConfig, store::ImportKind};

/// A deduplicated file-to-file import; `load_time` when any import between the two is load-time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub load_time: bool,
}

/// A file found by [`Graph::reverse_reachable`], `depth` import steps from the nearest seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Reached {
    pub node: usize,
    pub depth: u32,
}

pub struct Graph {
    pub paths: Vec<String>,
    index: HashMap<String, usize>,
    /// `out[u]` = the edges from `u`.
    out: Vec<Vec<Edge>>,
    rev: Vec<Vec<usize>>,
}

impl Graph {
    pub fn load(conn: &Connection) -> Result<Graph> {
        let paths: Vec<String> = conn
            .prepare("SELECT path FROM files ORDER BY path")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let index: HashMap<String, usize> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (p.clone(), i))
            .collect();
        let mut stmt = conn.prepare("SELECT s.path, i.target, i.kind FROM imports i JOIN files s ON s.id = i.src WHERE i.target IS NOT NULL")?;
        let mut edges: Vec<Edge> = Vec::new();
        for edge in stmt.query_map([], |r| {
            let from = index.get(&r.get::<_, String>(0)?).copied();
            let to = index.get(&r.get::<_, String>(1)?).copied();
            let load_time = r.get::<_, ImportKind>(2)?.is_load_time();
            Ok(from.zip(to).map(|(from, to)| Edge {
                from,
                to,
                load_time,
            }))
        })? {
            edges.extend(edge?.filter(|e| e.from != e.to));
        }
        Ok(Graph::from_edges(paths, index, edges))
    }

    fn from_edges(
        paths: Vec<String>,
        index: HashMap<String, usize>,
        mut edges: Vec<Edge>,
    ) -> Graph {
        // Sorted with `load_time: true` last for each pair, so the kept (first) edge absorbs it.
        edges.sort();
        edges.dedup_by(|later, kept| {
            let same = later.from == kept.from && later.to == kept.to;
            kept.load_time |= same && later.load_time;
            same
        });
        let mut out = vec![Vec::new(); paths.len()];
        let mut rev = vec![Vec::new(); paths.len()];
        for e in edges {
            out[e.from].push(e);
            rev[e.to].push(e.from);
        }
        Graph {
            paths,
            index,
            out,
            rev,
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

    pub fn dependencies_of(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        self.out[node].iter().map(|e| e.to)
    }

    /// Import cycles over load-time edges (type-only imports, `import()`, and Rust module edges
    /// do not form load-order cycles). Each cycle is sorted; cycles are sorted by first path.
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

    /// Every file that transitively imports one of `seeds`, with its BFS depth (seeds excluded).
    pub fn reverse_reachable(&self, seeds: &[usize]) -> Vec<Reached> {
        let mut seen: HashSet<usize> = seeds.iter().copied().collect();
        let mut queue: VecDeque<Reached> = seeds
            .iter()
            .map(|&node| Reached { node, depth: 0 })
            .collect();
        let mut out = Vec::new();
        while let Some(r) = queue.pop_front() {
            for &node in &self.rev[r.node] {
                if seen.insert(node) {
                    let next = Reached {
                        node,
                        depth: r.depth + 1,
                    };
                    out.push(next);
                    queue.push_back(next);
                }
            }
        }
        out
    }

    /// Personalized PageRank. `focus` empty means uniform personalization.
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
        let dangling: Vec<usize> = (0..n).filter(|&u| self.out[u].is_empty()).collect();
        for _ in 0..cfg.max_iter {
            let last = x;
            x = vec![0.0; n];
            let dangle: f64 = cfg.alpha * dangling.iter().map(|&u| last[u]).sum::<f64>();
            for (u, outs) in self.out.iter().enumerate() {
                if outs.is_empty() {
                    continue;
                }
                let share = cfg.alpha * last[u] / f64::from(u32::try_from(outs.len())?);
                for e in outs {
                    x[e.to] += share;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::Config;

    fn graph(paths: &[&str], edges: &[Edge]) -> Graph {
        let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
        let index = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (p.clone(), i))
            .collect();
        Graph::from_edges(paths, index, edges.to_vec())
    }

    fn edge(from: usize, to: usize, load_time: bool) -> Edge {
        Edge {
            from,
            to,
            load_time,
        }
    }

    fn rank(g: &Graph, focus: &[usize]) -> Vec<f64> {
        g.rank(focus, &Config::recommended().pagerank).unwrap()
    }

    #[test]
    fn pagerank_matches_closed_form_two_node_case() {
        // A -> B, B dangling, uniform personalization:
        // x_A = 0.15/2 + 0.85 * x_B / 2, x_A + x_B = 1  =>  x_A = 0.5 / 1.425.
        let r = rank(&graph(&["a", "b"], &[edge(0, 1, true)]), &[]);
        assert!((r[0] - 0.5 / 1.425).abs() < 1e-5, "{r:?}");
        assert!((r.iter().sum::<f64>() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn personalization_moves_rank_toward_focus() {
        // a -> c, b -> d: focusing on a ranks c above d.
        let g = graph(&["a", "b", "c", "d"], &[edge(0, 2, true), edge(1, 3, true)]);
        let uniform = rank(&g, &[]);
        assert!((uniform[2] - uniform[3]).abs() < 1e-9);
        let focused = rank(&g, &[0]);
        assert!(focused[2] > focused[3], "{focused:?}");
    }

    #[test]
    fn cycles_ignore_non_load_time_edges() {
        let g = graph(
            &["a", "b", "c", "d"],
            &[
                edge(0, 1, true),
                edge(1, 0, true),
                edge(2, 3, true),
                edge(3, 2, false),
            ],
        );
        assert_eq!(g.cycles(), vec![vec!["a".to_string(), "b".to_string()]]);
    }

    #[test]
    fn duplicate_edges_merge_and_keep_load_time() {
        let g = graph(
            &["a", "b"],
            &[edge(0, 1, false), edge(0, 1, true), edge(1, 0, true)],
        );
        assert_eq!(g.out[0], vec![edge(0, 1, true)]);
        assert_eq!(g.cycles().len(), 1);
    }

    #[test]
    fn reverse_reachability_reports_depths() {
        let g = graph(
            &["lib", "mid", "top", "other"],
            &[edge(1, 0, true), edge(2, 1, true)],
        );
        let mut r = g.reverse_reachable(&[0]);
        r.sort();
        assert_eq!(
            r,
            vec![Reached { node: 1, depth: 1 }, Reached { node: 2, depth: 2 }]
        );
    }
}
