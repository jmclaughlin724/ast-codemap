//! The file import graph: cycles (petgraph's Tarjan SCC), reverse reachability for impact (with
//! Rust `mod` containment exclusion and pure-barrel symbol filtering), and weighted personalized
//! PageRank.
//!
//! PageRank follows networkx `pagerank` (`weight='weight'`, dangling mass spread by the
//! personalization vector, convergence when the L1 change is below N * tol) with the `[pagerank]`
//! values from `.codemap.toml`.

use std::collections::{HashMap, HashSet, VecDeque, hash_map::Entry};

use anyhow::{Result, bail};
use petgraph::graph::{DiGraph, NodeIndex};
use rusqlite::Connection;

use crate::{repo::PageRankConfig, store::ImportKind};

/// A deduplicated file-to-file import.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    /// True when any import between `from` and `to` executes at module load time.
    pub load_time: bool,
    /// False only when every edge between `from` and `to` is a Rust `mod` containment declaration.
    pub propagates: bool,
    /// Weighted edge strength for PageRank (load-time/use symbols = 1.0 each, type-only = 0.5).
    pub weight: f64,
}

/// A file found by [`Graph::reverse_reachable`], `depth` import steps from the nearest seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Reached {
    pub node: usize,
    pub depth: u32,
}

pub struct Graph {
    pub paths: Vec<String>,
    /// True for files marked `linguist-generated` or `linguist-vendored`.
    pub generated: Vec<bool>,
    index: HashMap<String, usize>,
    /// `out[u]` = the edges from `u`.
    out: Vec<Vec<Edge>>,
    /// `rev[v]` = all nodes with any edge `u -> v`.
    rev: Vec<Vec<usize>>,
    /// `rev_prop[v]` = nodes with a propagating dependency edge `u -> v` (excludes `mod`-only).
    rev_prop: Vec<Vec<usize>>,
    /// Nodes that define no local non-module symbols and only re-export from other files.
    pure_barrels: HashSet<usize>,
    /// For a barrel `b -> target`: symbols that `b` re-exports from `target` (`"*"` = wildcard).
    barrel_reexports: HashMap<(usize, usize), HashSet<String>>,
    /// For an importer `u -> v`: symbols that `u` requests from `v` (`"*"` = wildcard/opaque).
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
        // One read transaction, so the three queries see one snapshot of the index while another
        // process writes (sqlite.org/isolation.html). It only reads, so dropping it ends it.
        let snapshot = conn.unchecked_transaction()?;
        let mut paths: Vec<String> = Vec::new();
        let mut generated: Vec<bool> = Vec::new();
        let mut file_ids: Vec<i64> = Vec::new();
        {
            let mut stmt = snapshot.prepare(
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

        // Files that have non-module symbol definitions are not pure re-export barrels.
        let mut has_local_defs: HashSet<usize> = HashSet::new();
        {
            let mut stmt =
                snapshot.prepare("SELECT DISTINCT file_id FROM symbols WHERE kind != 'module'")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                if let Some(&node) = id_to_node.get(&r.get::<_, i64>(0)?) {
                    has_local_defs.insert(node);
                }
            }
        }

        let mut stmt = snapshot.prepare(
            "SELECT s.path, i.target, i.kind, i.weight, i.symbols
             FROM imports i JOIN files s ON s.id = i.src
             WHERE i.target IS NOT NULL",
        )?;
        let mut edges: Vec<Edge> = Vec::new();
        let mut barrel_reexports: HashMap<(usize, usize), HashSet<String>> = HashMap::new();
        let mut imported_symbols: HashMap<(usize, usize), HashSet<String>> = HashMap::new();
        let mut has_reexport_out: HashSet<usize> = HashSet::new();

        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let from_path: String = r.get(0)?;
            let to_path: String = r.get(1)?;
            let kind: ImportKind = r.get(2)?;
            let raw_weight: u32 = r.get(3)?;
            let syms_raw: String = r.get(4)?;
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
            let propagates = kind != ImportKind::Mod;
            edges.push(Edge {
                from,
                to,
                load_time: kind.is_load_time(),
                propagates,
                weight,
            });
            let syms = parse_symbols(&syms_raw);
            if kind == ImportKind::ReExport {
                has_reexport_out.insert(from);
                let entry = barrel_reexports.entry((from, to)).or_default();
                if syms.is_empty() {
                    entry.insert("*".to_string());
                } else {
                    entry.extend(syms.iter().cloned());
                }
            }
            if propagates {
                let entry = imported_symbols.entry((from, to)).or_default();
                if syms.is_empty() {
                    entry.insert("*".to_string());
                } else {
                    entry.extend(syms);
                }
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
                kept.propagates |= later.propagates;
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

    /// True when an edit reaching pure barrel `barrel` from `origin` should propagate to `consumer`.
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

    /// Every file that transitively depends on one of `seeds`, with its BFS depth (seeds excluded).
    /// Traverses only propagating dependency edges (excluding Rust `mod`-only containment) and
    /// skips unrelated consumers across pure re-export barrels when symbol sets are disjoint.
    ///
    /// A pure barrel re-exports a different symbol set from each file, so it is expanded once for
    /// every reached file it re-exports from, not only for the first one the search reaches.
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

    /// Weighted personalized PageRank. `focus` empty means uniform personalization.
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

#[cfg(test)]
mod tests {
    use super::*;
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
            propagates: true,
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
                    propagates: true,
                    weight: 5.0,
                },
                Edge {
                    from: 0,
                    to: 2,
                    load_time: false,
                    propagates: true,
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
                    propagates: false,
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
            edge(2, 0, true), // index -> a
            edge(2, 1, true), // index -> b
            edge(3, 2, true), // uses_a -> index
            edge(4, 2, true), // uses_b -> index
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

    /// The `HIR/index.ts` case in `facebook/react`: the barrel re-exports from two dependents of
    /// the seed, and the consumer uses only what the second one re-exports.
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
            edge(1, 0, true), // a -> seed
            edge(2, 0, true), // b -> seed
            edge(3, 1, true), // index -> a
            edge(3, 2, true), // index -> b
            edge(4, 3, true), // uses_b -> index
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
}
