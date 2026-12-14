//! Fuel feasibility for charted routes and known refueling stations.
use super::{is_empire_station, is_unsafe_refuel_station, NavigationState};
use crate::{BotState, CatalogData};
use prayer_state::GalaxyData;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

pub fn estimated_burn(actor: &BotState, catalog: &CatalogData) -> Option<i64> {
    let scale = catalog.ships.get(actor.ship.class_id.as_deref()?)?.scale?;
    let speed = actor.ship.speed?;
    if scale <= 0 || speed <= 0 {
        return None;
    }
    // Speed already reflects the fit. Apply consumption modifiers separately,
    // without rounding the base before the two multiplicative skill discounts.
    let raw = (scale as f64).powf(1.5) * speed as f64;
    let efficiency = actor
        .installed_modules
        .iter()
        .filter_map(|id| match catalog.items.get(id)? {
            spacemolt_lib_rs::schema::CatalogDumpItemsItem::Module(m) => m.fuel_efficiency,
            _ => None,
        })
        .fold(0_i64, i64::saturating_add)
        .min(80);
    // This budget also covers local positioning and pre-approved itineraries.
    // Do not expand previously approved range on the strength of discounts.
    if efficiency >= 0 {
        return Some(raw.ceil() as i64);
    }
    let discount = |key: &str| {
        let bonus = actor
            .skills
            .iter()
            .filter_map(|(id, skill)| {
                let per_level = catalog.skills.get(id)?.bonus_per_level.get(key)?;
                Some(per_level.saturating_mul(skill.level?))
            })
            .fold(0_i64, i64::saturating_add);
        1.0 - bonus.clamp(0, 100) as f64 / 100.0
    };
    let fitted = raw
        * (1.0 - efficiency as f64 / 100.0)
        * discount("fuelConsumption")
        * discount("jumpFuel");
    Some(raw.max(fitted).ceil() as i64)
}

#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FuelLeg {
    pub jumps: usize,
    pub stops: Vec<String>,
    pub arrival_fuel: i64,
}

pub struct FuelNetwork<'a> {
    galaxy: &'a GalaxyData,
    stations: Vec<(String, String)>,
    distances: HashMap<(String, String), Option<usize>>,
    burn: i64,
    capacity: i64,
}

impl<'a> FuelNetwork<'a> {
    pub fn new(state: &'a impl NavigationState, burn: i64, capacity: i64) -> Self {
        let galaxy = state.galaxy();
        let mut stations = galaxy
            .poi_records
            .values()
            .filter(|p| {
                p.info.poi_type.eq_ignore_ascii_case("station")
                    && !is_unsafe_refuel_station(state, &p.id)
                    && p.info.fuel_reserve != Some(0)
                    && (is_empire_station(state, &p.id)
                        || p.info.fuel_reserve.is_some_and(|n| n > 0))
            })
            .map(|p| (p.system_id.clone(), p.id.clone()))
            .collect::<Vec<_>>();
        stations.sort();
        Self {
            galaxy,
            stations,
            distances: HashMap::new(),
            burn,
            capacity,
        }
    }

    fn jumps(&mut self, from: &str, to: &str) -> Option<usize> {
        if from == to {
            return Some(0);
        }
        let galaxy = self.galaxy;
        *self
            .distances
            .entry((from.into(), to.into()))
            .or_insert_with(|| galaxy.hop_distance(from, to))
    }

    // Budget one extra jump's burn for local travel to a POI. Re-evaluate on each movement.
    fn leg(
        &mut self,
        from: &str,
        poi: Option<&str>,
        to: &str,
        dest: Option<&str>,
    ) -> Option<(usize, i64)> {
        let jumps = self.jumps(from, to)?;
        let local = dest.is_some() && (from != to || poi != dest);
        Some((
            jumps,
            (jumps as i64 + i64::from(local)).checked_mul(self.burn)?,
        ))
    }

    // Exploration never buys fuel. Prefer a route with a known reachable
    // station. In a disconnected chart, reserve a return trip plus two hops.
    pub(crate) fn exploration_funded(
        &mut self,
        origin: &str,
        here: Option<&str>,
        fuel: i64,
        target: &str,
        dest: Option<&str>,
    ) -> bool {
        if self.burn <= 0 || self.capacity <= 0 || fuel < 0 || fuel > self.capacity {
            return false;
        }
        if let Some(plan) = self.plan(origin, here, fuel, target, dest, &[]) {
            return plan.stops.is_empty();
        }
        let Some((jumps, cost)) = self.leg(origin, here, target, dest) else {
            return false;
        };
        let Some(reserve) = self.burn.checked_mul(jumps as i64 + 2) else {
            return false;
        };
        if fuel - cost < (self.capacity / 4).max(reserve) {
            return false;
        }
        for i in 0..self.stations.len() {
            let system = self.stations[i].0.clone();
            if self.jumps(origin, &system).is_some() {
                return false;
            }
        }
        true
    }

    pub fn plan(
        &mut self,
        origin: &str,
        poi: Option<&str>,
        fuel: i64,
        target: &str,
        dest: Option<&str>,
        excluded: &[String],
    ) -> Option<FuelLeg> {
        if self.burn <= 0 || self.capacity <= 0 || fuel < 0 || fuel > self.capacity {
            return None;
        }
        if origin == target && (dest.is_none() || dest == poi) {
            return Some(FuelLeg {
                jumps: 0,
                stops: vec![],
                arrival_fuel: fuel,
            });
        }
        let stations: Vec<_> = self
            .stations
            .iter()
            .filter(|(_, id)| !excluded.contains(id))
            .cloned()
            .collect();
        let reserve = if stations
            .iter()
            .any(|(s, p)| s == target && Some(p.as_str()) == dest)
        {
            0
        } else {
            stations
                .iter()
                .filter_map(|(s, p)| self.leg(target, dest, s, Some(p)).map(|(_, f)| f))
                .min()?
        };
        let direct = self.leg(origin, poi, target, dest);
        if let Some((j, c)) = direct.filter(|(_, c)| {
            c.checked_add(reserve)
                .is_some_and(|required| fuel >= required)
        }) {
            return Some(FuelLeg {
                jumps: j,
                stops: vec![],
                arrival_fuel: fuel - c,
            });
        }
        // Dijkstra on refueling stops. A completed stop resets range; the state with
        // least travel work at a station dominates every later arrival there.
        let source = stations.len();
        let mut queue = BinaryHeap::from([Reverse((0usize, source))]);
        let mut labels = vec![(usize::MAX, source, 0usize); source + 1];
        labels[source] = (0, source, 0);
        let mut best: Option<(usize, usize, usize, i64)> = None;
        while let Some(Reverse((cost, i))) = queue.pop() {
            if cost != labels[i].0 || best.is_some_and(|b| cost >= b.0) {
                continue;
            }
            let (system, here, tank) = if i == source {
                (origin, poi, fuel)
            } else {
                (
                    stations[i].0.as_str(),
                    Some(stations[i].1.as_str()),
                    self.capacity,
                )
            };
            if let Some((n, c)) = self.leg(system, here, target, dest).filter(|(_, c)| {
                c.checked_add(reserve)
                    .is_some_and(|required| tank >= required)
            }) {
                let score = cost + n;
                if best.is_none_or(|b| score < b.0) {
                    best = Some((score, i, labels[i].2 + n, tank - c))
                }
            }
            for (k, (s, p)) in stations.iter().enumerate() {
                if k == i || (tank >= self.capacity && here == Some(p.as_str())) {
                    continue;
                }
                if let Some((n, _)) = self
                    .leg(system, here, s, Some(p))
                    .filter(|(_, c)| *c <= tank)
                {
                    let score = cost + n + 2; // docking and refueling stop allowance
                    if score < labels[k].0 {
                        labels[k] = (score, i, labels[i].2 + n);
                        queue.push(Reverse((score, k)))
                    }
                }
            }
        }
        let (_, mut i, jumps, arrival_fuel) = best?;
        let mut stops = vec![];
        while i != source {
            stops.push(stations[i].1.clone());
            i = labels[i].1
        }
        stops.reverse();
        Some(FuelLeg {
            jumps,
            stops,
            arrival_fuel,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read_context::PlanningState;
    use prayer_state::{PoiInfoData, PoiKnowledge, SystemKnowledge};
    #[test]
    fn fitted_burn_accounts_for_penalties_and_preserves_existing_reserves() {
        use serde_json::json;
        use spacemolt_lib_rs::schema::CatalogDumpItemsItem;
        let mut catalog = CatalogData::default();
        catalog.ships.insert(
            "ship".into(),
            serde_json::from_value(json!({
                "id":"ship","name":"Test","class":"test","scale":2
            }))
            .unwrap(),
        );
        catalog.items.insert(
            "booster".into(),
            CatalogDumpItemsItem::Module(
                serde_json::from_value(json!({
                    "id":"booster","type_id":"booster","name":"Booster","slot":"utility",
                    "type":"utility","base_value":1,"cpu_usage":1,"power_usage":1,
                    "description":"Test","size":1,"fuel_efficiency":-60
                }))
                .unwrap(),
            ),
        );
        catalog.skills.insert(
            "navigation".into(),
            serde_json::from_value(json!({
                "id":"navigation","category":"Ships","description":"Test","max_level":100,
                "name":"Navigation","xp_per_level":[],"bonus_per_level":{"jumpFuel":1,"fuelConsumption":1}
            }))
            .unwrap(),
        );
        let mut bot = BotState::default();
        bot.ship.class_id = Some("ship".into());
        bot.ship.speed = Some(8);
        assert_eq!(estimated_burn(&bot, &catalog), Some(23));
        bot.installed_modules = vec!["booster".into()].into();
        assert_eq!(estimated_burn(&bot, &catalog), Some(37));
        for (level, expected) in [(9, 30), (17, 25), (30, 23)] {
            std::sync::Arc::make_mut(&mut bot.skills).insert(
                "navigation".into(),
                serde_json::from_value(json!({"level":level})).unwrap(),
            );
            assert_eq!(estimated_burn(&bot, &catalog), Some(expected));
        }
        bot.ship.speed = None;
        assert_eq!(estimated_burn(&bot, &catalog), None);
    }

    #[test]
    fn chains_reachable_stops_and_prefers_the_forward_station() {
        let mut g = GalaxyData::default();
        for i in 0..8 {
            let sys = i.to_string();
            let neighbors = [i - 1, i + 1]
                .into_iter()
                .filter(|n| (0..8).contains(n))
                .map(|n| n.to_string())
                .collect();
            g.system_records.insert(
                sys.clone(),
                SystemKnowledge {
                    id: sys.clone(),
                    connections: neighbors,
                    empire: Some("solarian".into()),
                    ..Default::default()
                },
            );
            if [0, 2, 4, 6, 7].contains(&i) {
                let id = format!("pump{i}");
                g.poi_records.insert(
                    id.clone(),
                    PoiKnowledge {
                        id,
                        system_id: sys,
                        info: PoiInfoData {
                            poi_type: "station".into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                );
            }
        }
        let s = PlanningState {
            galaxy: g.into(),
            ..Default::default()
        };
        let mut net = FuelNetwork::new(&s, 2, 6);
        let route = net.plan("1", None, 4, "7", Some("pump7"), &[]).unwrap();
        assert_eq!(route.stops, ["pump2", "pump4", "pump6"]);
        assert_eq!(route.jumps, 6);
        // A supervisor estimate may be lower than the actual burn. The
        // same trip requiring three fuel stops must emit no operation.
        let mut low = s.clone();
        low.system = Some("1".into());
        low.tank = 4;
        low.jump_burn = Some(2);
        let action = prayer_actions::Action::DirectGo {
            poi: "pump7".into(),
            systems: (1..=7).map(|n| n.to_string()).collect(),
            reserve: 1,
            round_trip: false,
            dock: true,
        };
        let mut command = crate::orchestration::CommandPlanner::new(
            crate::resolve_action(action).unwrap(),
            None,
            Default::default(),
        );
        assert!(command.next(&low, None).is_err());
        assert!(net.plan("1", None, 3, "7", Some("pump7"), &[]).is_none());
        assert!(net
            .plan("1", None, 4, "7", Some("pump7"), &["pump4".into()])
            .is_none());
        assert!(net
            .plan("6", Some("pump6"), 4, "7", Some("pump7"), &[])
            .unwrap()
            .stops
            .is_empty());
    }
}
