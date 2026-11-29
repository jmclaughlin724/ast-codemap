//! The file import graph: cycles (petgraph's Tarjan SCC), reverse reachability for impact, and
//! ranking by personalized PageRank.
//!
//! PageRank follows networkx `pagerank` (alpha 0.85, max_iter 100, tol 1e-6, dangling mass spread
//! by the personalization vector, convergence when the L1 change is below N * tol). It is a power
//! iteration over the edge list because petgraph's `page_rank` is O(n·|V|²·|E|).

use std::collections::{HashMap, HashSet, VecDeque};

use anyhow::{Result, bail};
use petgraph::graph::{DiGraph, NodeIndex};
use rusqlite::Connection;

use crate::store::ImportKind;

pub struct Graph {
    pub paths: Vec<String>,
    index: HashMap<String, usize>,
    /// `out[u]` = files `u` imports (deduplicated), with whether any such edge is load-time.
    out: Vec<Vec<(usize, bool)>>,
    rev: Vec<Vec<usize>>,
}

pub const ALPHA: f64 = 0.85;
pub const MAX_ITER: usize = 100;
pub const TOL: f64 = 1e-6;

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
        let mut edges: HashMap<(usize, usize), bool> = HashMap::new();
        let mut stmt = conn.prepare("SELECT s.path, i.target, i.kind FROM imports i JOIN files s ON s.id = i.src WHERE i.target IS NOT NULL")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, ImportKind>(2)?,
            ))
        })?;
        for row in rows {
            let (src, dst, kind) = row?;
            if let (Some(&u), Some(&v)) = (index.get(&src), index.get(&dst))
                && u != v
            {
                *edges.entry((u, v)).or_default() |= kind.is_load_time();
            }
        }
        let mut out = vec![Vec::new(); paths.len()];
        let mut rev = vec![Vec::new(); paths.len()];
        let mut sorted: Vec<_> = edges.into_iter().collect();
        sorted.sort();
        for ((u, v), load) in sorted {
            out[u].push((v, load));
            rev[v].push(u);
        }
        Ok(Graph {
            paths,
            index,
            out,
            rev,
        })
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
        self.out[node].iter().map(|(v, _)| *v)
    }

    /// Import cycles over load-time edges (type-only imports, `import()`, and Rust module edges
    /// do not form load-order cycles). Each cycle is sorted; cycles are sorted by first path.
    pub fn cycles(&self) -> Vec<Vec<String>> {
        let mut g: DiGraph<(), ()> = DiGraph::with_capacity(self.len(), 0);
        let nodes: Vec<NodeIndex> = (0..self.len()).map(|_| g.add_node(())).collect();
        for (u, outs) in self.out.iter().enumerate() {
            for &(v, load) in outs {
                if load {
                    g.add_edge(nodes[u], nodes[v], ());
                }
            }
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
    pub fn reverse_reachable(&self, seeds: &[usize]) -> Vec<(usize, u32)> {
        let mut seen: HashSet<usize> = seeds.iter().copied().collect();
        let mut queue: VecDeque<(usize, u32)> = seeds.iter().map(|&s| (s, 0)).collect();
        let mut out = Vec::new();
        while let Some((n, d)) = queue.pop_front() {
            for &p in &self.rev[n] {
                if seen.insert(p) {
                    out.push((p, d + 1));
                    queue.push_back((p, d + 1));
                }
            }
        }
        out
    }

    /// Personalized PageRank. `focus` empty means uniform personalization.
    pub fn rank(&self, focus: &[usize]) -> Result<Vec<f64>> {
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
        for _ in 0..MAX_ITER {
            let last = x;
            x = vec![0.0; n];
            let dangle: f64 = ALPHA * dangling.iter().map(|&u| last[u]).sum::<f64>();
            for (u, outs) in self.out.iter().enumerate() {
                if outs.is_empty() {
                    continue;
                }
                let share = ALPHA * last[u] / f64::from(u32::try_from(outs.len())?);
                for &(v, _) in outs {
                    x[v] += share;
                }
            }
            for (i, xi) in x.iter_mut().enumerate() {
                *xi += dangle * p[i] + (1.0 - ALPHA) * p[i];
            }
            let err: f64 = x.iter().zip(&last).map(|(a, b)| (a - b).abs()).sum();
            if err < nf * TOL {
                return Ok(x);
            }
        }
        bail!("PageRank did not converge in {MAX_ITER} iterations")
    }
}

#[cfg(test)]
pub(crate) fn from_edges(paths: &[&str], edges: &[(usize, usize, bool)]) -> Graph {
    let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
    let index = paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.clone(), i))
        .collect();
    let mut out = vec![Vec::new(); paths.len()];
    let mut rev = vec![Vec::new(); paths.len()];
    for &(u, v, load) in edges {
        out[u].push((v, load));
        rev[v].push(u);
    }
    Graph {
        paths,
        index,
        out,
        rev,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pagerank_matches_closed_form_two_node_case() {
        // A -> B, B dangling, uniform personalization:
        // x_A = 0.15/2 + 0.85 * x_B / 2, x_A + x_B = 1  =>  x_A = 0.5 / 1.425.
        let g = from_edges(&["a", "b"], &[(0, 1, true)]);
        let r = g.rank(&[]).unwrap();
        assert!((r[0] - 0.5 / 1.425).abs() < 1e-5, "{r:?}");
        assert!((r.iter().sum::<f64>() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn personalization_moves_rank_toward_focus() {
        // a -> c, b -> d: focusing on a ranks c above d.
        let g = from_edges(&["a", "b", "c", "d"], &[(0, 2, true), (1, 3, true)]);
        let uniform = g.rank(&[]).unwrap();
        assert!((uniform[2] - uniform[3]).abs() < 1e-9);
        let focused = g.rank(&[0]).unwrap();
        assert!(focused[2] > focused[3], "{focused:?}");
    }

    #[test]
    fn cycles_ignore_non_load_time_edges() {
        let g = from_edges(
            &["a", "b", "c", "d"],
            &[(0, 1, true), (1, 0, true), (2, 3, true), (3, 2, false)],
        );
        assert_eq!(g.cycles(), vec![vec!["a".to_string(), "b".to_string()]]);
    }

    #[test]
    fn reverse_reachability_reports_depths() {
        let g = from_edges(
            &["lib", "mid", "top", "other"],
            &[(1, 0, true), (2, 1, true)],
        );
        let mut r = g.reverse_reachable(&[0]);
        r.sort();
        assert_eq!(r, vec![(1, 1), (2, 2)]);
    }
}
