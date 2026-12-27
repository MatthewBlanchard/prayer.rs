//! Directed, snapshot-local routing for clients able to approach and cross entrances.
use prayer_state::GalaxyData;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

#[derive(Clone, Copy)]
struct Edge<'a> {
    to: &'a str,
    entrance: Option<&'a str>,
}

#[derive(Clone, Copy)]
struct Label<'a> {
    cost: usize,
    jumps: usize,
    previous: &'a str,
    entrance: Option<&'a str>,
}

type Tree<'a> = HashMap<&'a str, Label<'a>>;

pub struct Passages<'a> {
    edges: HashMap<&'a str, Vec<Edge<'a>>>,
    penalties: HashSet<&'a str>,
    trees: HashMap<(&'a str, Option<&'a str>), Tree<'a>>,
}

impl<'a> Passages<'a> {
    pub fn new(galaxy: &'a GalaxyData, safe: bool) -> Self {
        let mut edges = HashMap::<&str, Vec<Edge>>::new();
        let mut penalties = HashSet::new();
        for (id, system) in &galaxy.system_records {
            if safe && system.is_stronghold {
                penalties.insert(id.as_str());
            }
            let list = edges.entry(id).or_default();
            for to in &system.connections {
                list.push(Edge { to, entrance: None });
            }
        }
        // Match the ordinary three-hop penalty zone, without extending it across portals.
        for _ in 0..3 {
            let more: Vec<_> = penalties
                .iter()
                .flat_map(|id| edges.get(id).into_iter().flatten().map(|e| e.to))
                .collect();
            penalties.extend(more);
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default().as_secs() as i64;
        for p in galaxy
            .poi_records
            .values()
            .filter(|p| p.is_routable_entrance() && galaxy.visible_poi(p, now))
        {
            let Some(system) = galaxy.system_records.get(&p.system_id) else {
                continue;
            };
            let Some(to) = p.wormhole_destination_id.as_deref() else {
                continue;
            };
            if p.last_observed_unix < system.last_surveyed_unix
                || !galaxy.system_records.contains_key(to)
            {
                continue;
            }
            edges.entry(&p.system_id).or_default().push(Edge {
                to,
                entrance: Some(&p.id),
            });
        }
        for list in edges.values_mut() {
            list.sort_by_key(|e| (e.to, e.entrance));
        }
        Self {
            edges,
            penalties,
            trees: HashMap::new(),
        }
    }

    fn tree(&mut self, from: &str, poi: Option<&str>) -> Option<&Tree<'a>> {
        let (&origin, outgoing) = self.edges.get_key_value(from)?;
        let at = outgoing
            .iter()
            .filter_map(|e| e.entrance)
            .find(|&id| Some(id) == poi);
        let tree = self.trees.entry((origin, at)).or_insert_with(|| {
            let mut labels = HashMap::from([(
                origin,
                Label {
                    cost: 0,
                    jumps: 0,
                    previous: origin,
                    entrance: None,
                },
            )]);
            let mut queue = BinaryHeap::from([Reverse((0, 0, origin))]);
            while let Some(Reverse((cost, jumps, here))) = queue.pop() {
                let best = labels[here];
                if (cost, jumps) != (best.cost, best.jumps) {
                    continue;
                }
                for edge in self.edges.get(here).into_iter().flatten() {
                    let approach =
                        edge.entrance.is_some() && !(here == origin && edge.entrance == at);
                    let next = cost
                        + 1
                        + usize::from(approach)
                        + usize::from(self.penalties.contains(edge.to));
                    if labels
                        .get(edge.to)
                        .is_some_and(|old| (old.cost, old.jumps) <= (next, jumps + 1))
                    {
                        continue;
                    }
                    labels.insert(
                        edge.to,
                        Label {
                            cost: next,
                            jumps: jumps + 1,
                            previous: here,
                            entrance: edge.entrance,
                        },
                    );
                    queue.push(Reverse((next, jumps + 1, edge.to)));
                }
            }
            labels
        });
        Some(tree)
    }

    /// Number of system changes and total cost, including local entrance approaches.
    pub fn distance(&mut self, from: &str, poi: Option<&str>, to: &str) -> Option<(usize, usize)> {
        let label = self.tree(from, poi)?.get(to)?;
        Some((label.jumps, label.cost))
    }

    /// Each hop names the arrival system and, for a crossing, the departure POI.
    pub fn path(
        &mut self,
        from: &str,
        poi: Option<&str>,
        to: &str,
    ) -> Option<Vec<(&'a str, Option<&'a str>)>> {
        let tree = self.tree(from, poi)?;
        let mut target = *tree.get_key_value(to)?.0;
        let mut path = Vec::new();
        while target != from {
            let label = tree[target];
            path.push((target, label.entrance));
            target = label.previous;
        }
        path.reverse();
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navigation::fuel::FuelNetwork;
    use crate::read_context::PlanningState;
    use prayer_state::{PoiInfoData, PoiKnowledge, SystemKnowledge};

    fn map() -> GalaxyData {
        let mut g = GalaxyData::default();
        for (id, neighbors) in [
            ("a", vec!["b"]),
            ("b", vec![]),
            ("c", vec!["d"]),
            ("d", vec![]),
        ] {
            g.system_records.insert(
                id.into(),
                SystemKnowledge {
                    id: id.into(),
                    connections: neighbors.into_iter().map(str::to_owned).collect(),
                    empire: Some("example".into()),
                    last_surveyed_unix: Some(10),
                    ..Default::default()
                },
            );
        }
        for (id, system, kind, exit) in [
            ("mouth", "b", "wormhole_entrance", Some("c")),
            ("pump", "d", "station", None),
        ] {
            g.poi_records.insert(
                id.into(),
                PoiKnowledge {
                    id: id.into(),
                    system_id: system.into(),
                    last_observed_unix: Some(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64),
                    info: PoiInfoData {
                        poi_type: kind.into(),
                        ..Default::default()
                    },
                    wormhole_destination_id: exit.map(str::to_owned),
                    ..Default::default()
                },
            );
        }
        g
    }

    #[test]
    fn paths_preserve_direction_and_identify_the_departure_entrance() {
        let mut g = map();
        let mut graph = Passages::new(&g, true);
        assert_eq!(
            graph.path("a", None, "d").unwrap(),
            [("b", None), ("c", Some("mouth")), ("d", None)]
        );
        assert_eq!(graph.distance("a", None, "d"), Some((3, 4)));
        assert_eq!(graph.distance("b", Some("mouth"), "c"), Some((1, 1)));
        assert_eq!(graph.distance("c", None, "b"), None);
        assert_eq!(g.hop_distance("b", "c"), None);
        g.system_records.get_mut("b").unwrap().last_surveyed_unix = Some(i64::MAX);
        assert!(Passages::new(&g, false).path("a", None, "d").is_none());
        for kind in ["wormhole_exit", "wormhole_collapsed"] {
            let poi = g.poi_records.get_mut("mouth").unwrap();
            poi.last_observed_unix = Some(12);
            poi.info.poi_type = kind.into();
            assert!(Passages::new(&g, false).path("a", None, "d").is_none());
        }
    }

    #[test]
    fn quote_includes_approach_crossing_and_onward_station_reserve() {
        let s = PlanningState {
            galaxy: map().into(),
            ..Default::default()
        };
        let mut net = FuelNetwork::new(&s, 2, 10);
        assert!(net.plan("a", None, 10, "c", None, &[]).is_none());
        net.enable_wormholes();
        let leg = net.plan("a", None, 10, "c", None, &[]).unwrap();
        assert_eq!((leg.jumps, leg.arrival_fuel), (2, 4));
        assert!(net.plan("a", None, 9, "c", None, &[]).is_none());
        assert_eq!(
            net.plan("b", Some("mouth"), 6, "d", Some("pump"), &[])
                .unwrap()
                .arrival_fuel,
            0
        );
        assert!(net.plan("d", Some("pump"), 10, "a", None, &[]).is_none());
    }
}
