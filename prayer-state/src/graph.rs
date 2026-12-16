//! Precomputed all-pairs shortest paths over the galaxy jump graph.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};

const UNREACHABLE: u32 = u32::MAX;

/// Dense all-pairs shortest-path table built from a galaxy adjacency list.
#[derive(Debug, Clone)]
pub struct RouteTable {
    nodes: Vec<String>,
    index: HashMap<String, u32>,
    dist: Vec<u32>,
    cost: Vec<u32>,
    first_hop: Vec<u32>,
    naked_first_hop: Vec<u32>,
}

impl RouteTable {
    pub fn build(connections: &HashMap<String, Vec<String>>) -> Self {
        Self::build_with_penalties(connections, &HashSet::new())
    }

    /// Build routes where entering a penalized system costs two jumps.
    pub fn build_with_penalties(
        connections: &HashMap<String, Vec<String>>,
        penalized_systems: &HashSet<String>,
    ) -> Self {
        let mut raw: Vec<&str> = connections.keys().map(String::as_str)
            .chain(connections.values().flatten().map(String::as_str))
            .collect();
        raw.sort_unstable();
        raw.dedup();
        let nodes: Vec<String> = raw.into_iter().map(str::to_string).collect();
        let index: HashMap<String, u32> = nodes.iter().enumerate()
            .map(|(i, node)| (node.clone(), i as u32))
            .collect();

        let n = nodes.len();
        let mut adjacency = vec![Vec::new(); n];
        for (system, neighbors) in connections {
            let mut targets: Vec<u32> = neighbors.iter()
                .filter_map(|nb| index.get(nb).copied())
                .collect();
            targets.sort_unstable();
            targets.dedup();
            adjacency[index[system] as usize] = targets;
        }

        let (mut dist, mut cost) = (vec![UNREACHABLE; n * n], vec![UNREACHABLE; n * n]);
        let (mut first_hop, mut naked_first_hop) = (vec![UNREACHABLE; n * n], vec![UNREACHABLE; n * n]);
        let (mut queue, mut heap) = (VecDeque::new(), BinaryHeap::new());

        for src in 0..n {
            let row = src * n;
            dist[row + src] = 0;
            queue.clear();
            queue.push_back(src as u32);
            while let Some(cur) = queue.pop_front() {
                for &nb in &adjacency[cur as usize] {
                    let cell = row + nb as usize;
                    if dist[cell] != UNREACHABLE { continue; }
                    dist[cell] = dist[row + cur as usize] + 1;
                    naked_first_hop[cell] = if cur as usize == src { nb } else { naked_first_hop[row + cur as usize] };
                    queue.push_back(nb);
                }
            }

            cost[row + src] = 0;
            heap.clear();
            heap.push(Reverse((0_u32, src as u32)));
            while let Some(Reverse((cur_cost, cur))) = heap.pop() {
                if cur_cost != cost[row + cur as usize] { continue; }
                for &nb in &adjacency[cur as usize] {
                    let hop = if penalized_systems.contains(&nodes[nb as usize]) { 2 } else { 1 };
                    let next = cur_cost.saturating_add(hop);
                    let cell = row + nb as usize;
                    if next >= cost[cell] { continue; }
                    cost[cell] = next;
                    first_hop[cell] = if cur as usize == src { nb } else { first_hop[row + cur as usize] };
                    heap.push(Reverse((next, nb)));
                }
            }
        }

        Self { nodes, index, dist, cost, first_hop, naked_first_hop }
    }

    /// Return all systems within `max_hops` naked jumps of the given systems.
    pub fn systems_within_hops(
        connections: &HashMap<String, Vec<String>>,
        origins: &HashSet<String>,
        max_hops: usize,
    ) -> HashSet<String> {
        if origins.is_empty() { return HashSet::new(); }
        let naked = Self::build(connections);
        naked.nodes.iter()
            .filter(|sys| origins.iter().any(|o| naked.hop_distance(o, sys).is_some_and(|d| d <= max_hops)))
            .cloned()
            .collect()
    }

    fn pair(&self, start: &str, target: &str) -> Option<(usize, usize)> {
        Some((*self.index.get(start)? as usize, *self.index.get(target)? as usize))
    }

    fn metric(&self, table: &[u32], start: &str, target: &str) -> Option<usize> {
        if start == target { return Some(0); }
        let (s, t) = self.pair(start, target)?;
        let v = table[s * self.nodes.len() + t];
        (v != UNREACHABLE).then_some(v as usize)
    }

    pub fn hop_distance(&self, start: &str, target: &str) -> Option<usize> {
        self.metric(&self.dist, start, target)
    }

    pub fn path_cost(&self, start: &str, target: &str) -> Option<usize> {
        self.metric(&self.cost, start, target)
    }

    pub fn next_hop_toward(&self, start: &str, target: &str) -> Option<String> {
        if start == target { return None; }
        let (s, t) = self.pair(start, target)?;
        let hop = self.first_hop[s * self.nodes.len() + t];
        (hop != UNREACHABLE).then(|| self.nodes[hop as usize].clone())
    }

    pub fn path_hops(&self, start: &str, target: &str) -> Option<Vec<String>> {
        self.path_hops_with_table(start, target, &self.cost, &self.first_hop)
    }

    pub fn naked_path_hops(&self, start: &str, target: &str) -> Option<Vec<String>> {
        self.path_hops_with_table(start, target, &self.dist, &self.naked_first_hop)
    }

    fn path_hops_with_table(
        &self,
        start: &str,
        target: &str,
        reachable: &[u32],
        first_hop: &[u32],
    ) -> Option<Vec<String>> {
        if start == target { return Some(Vec::new()); }
        let (mut cur, target) = self.pair(start, target)?;
        let n = self.nodes.len();
        if reachable[cur * n + target] == UNREACHABLE { return None; }
        let mut path = Vec::new();
        while cur != target {
            let hop = first_hop[cur * n + target] as usize;
            path.push(self.nodes[hop].clone());
            cur = hop;
        }
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strs(xs: &[&str]) -> Vec<String> { xs.iter().map(|s| (*s).into()).collect() }
    fn graph(edges: &[(&str, &[&str])]) -> HashMap<String, Vec<String>> {
        edges.iter().map(|(k, vs)| ((*k).into(), strs(vs))).collect()
    }
    fn line_graph() -> HashMap<String, Vec<String>> {
        graph(&[("sol", &["alpha"]), ("alpha", &["sol", "beta"]), ("beta", &["alpha"])])
    }

    #[test]
    fn path_hops_returns_hop_sequence() {
        assert_eq!(RouteTable::build(&line_graph()).path_hops("sol", "beta"), Some(strs(&["alpha", "beta"])));
    }

    #[test]
    fn next_hop_toward_returns_first_hop() {
        let table = RouteTable::build(&line_graph());
        assert_eq!(table.next_hop_toward("sol", "beta"), Some("alpha".into()));
        assert_eq!(table.next_hop_toward("sol", "sol"), None);
    }

    #[test]
    fn hop_distance_counts_edges() {
        let table = RouteTable::build(&line_graph());
        assert_eq!(table.hop_distance("sol", "sol"), Some(0));
        assert_eq!(table.hop_distance("sol", "beta"), Some(2));
        assert_eq!(table.hop_distance("beta", "sol"), Some(2));
    }

    #[test]
    fn disconnected_target_returns_none() {
        let table = RouteTable::build(&graph(&[("sol", &["alpha"]), ("alpha", &["sol"]), ("beta", &[])]));
        assert_eq!(table.path_hops("sol", "beta"), None);
        assert_eq!(table.hop_distance("sol", "beta"), None);
        assert_eq!(table.next_hop_toward("sol", "beta"), None);
    }

    #[test]
    fn start_equals_target_returns_empty_path() {
        assert_eq!(RouteTable::build(&line_graph()).path_hops("sol", "sol"), Some(Vec::new()));
    }

    #[test]
    fn unknown_node_returns_none() {
        let table = RouteTable::build(&HashMap::new());
        assert_eq!(table.path_hops("sol", "nowhere"), None);
        assert_eq!(table.hop_distance("sol", "nowhere"), None);
        assert_eq!(table.hop_distance("sol", "sol"), Some(0));
    }

    #[test]
    fn equal_length_routes_resolve_to_sorted_first_hop() {
        let g = graph(&[("sol", &["b", "a"]), ("a", &["sol", "c"]), ("b", &["sol", "c"]), ("c", &["a", "b"])]);
        assert_eq!(RouteTable::build(&g).path_hops("sol", "c"), Some(strs(&["a", "c"])));
    }

    #[test]
    fn weighted_routes_avoid_penalized_systems() {
        let g = graph(&[
            ("sol", &["bad1", "good"]),
            ("bad1", &["sol", "bad2"]),
            ("bad2", &["bad1", "target"]),
            ("good", &["sol", "mid"]),
            ("mid", &["good", "safe"]),
            ("safe", &["mid", "target"]),
            ("target", &["bad2", "safe"]),
        ]);
        let penalties: HashSet<String> = strs(&["bad1", "bad2", "target"]).into_iter().collect();
        let table = RouteTable::build_with_penalties(&g, &penalties);
        assert_eq!(table.hop_distance("sol", "target"), Some(3));
        assert_eq!(table.path_cost("sol", "target"), Some(5));
        assert_eq!(table.naked_path_hops("sol", "target"), Some(strs(&["bad1", "bad2", "target"])));
        assert_eq!(table.path_hops("sol", "target"), Some(strs(&["good", "mid", "safe", "target"])));
    }

    #[test]
    fn systems_within_hops_uses_naked_distance() {
        let systems = RouteTable::systems_within_hops(&line_graph(), &HashSet::from(["sol".into()]), 1);
        assert!(systems.contains("sol") && systems.contains("alpha") && !systems.contains("beta"));
    }

    #[test]
    fn directed_connections_are_respected() {
        let table = RouteTable::build(&graph(&[("sol", &["alpha"])]));
        assert_eq!(table.hop_distance("sol", "alpha"), Some(1));
        assert_eq!(table.hop_distance("alpha", "sol"), None);
    }
}
