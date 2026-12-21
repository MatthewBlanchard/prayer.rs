//! Two-leg fuel quotes for delivery planning. All legs use one fleet snapshot.
use crate::PrayerState;
use prayer_runtime::{
    navigation::{
        fuel::{estimated_burn, FuelLeg, FuelNetwork},
        resolve_navigation_target,
    },
    read_context::{ExecutionReadContext, ExecutionRuntimeState, WorldReadState},
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FuelQuoteRequest {
    pub pilot: String,
    pub lanes: Vec<crate::RouteQuery>,
    #[serde(default)]
    pub wormholes: bool,
}
#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FuelQuote {
    pub approach: FuelLeg,
    pub loaded: FuelLeg,
}
pub fn quote(snapshot: &PrayerState, request: FuelQuoteRequest) -> Vec<Option<FuelQuote>> {
    let unavailable = || vec![None; request.lanes.len()];
    let Ok(entry) = snapshot.bot(request.pilot) else {
        return unavailable();
    };
    let bot = &entry.state;
    let data = &snapshot.world.state;
    let Some(burn) = estimated_burn(bot, &data.catalog) else {
        return unavailable();
    };
    let Some(origin) = bot.location.system_id.as_deref() else {
        return unavailable();
    };
    let world = WorldReadState {
        galaxy: data.galaxy.clone(),
        ..Default::default()
    };
    let runtime = ExecutionRuntimeState::default();
    let state = ExecutionReadContext {
        bot,
        world: &world,
        runtime: &runtime,
    };
    let mut network = FuelNetwork::new(&state, burn, bot.max_fuel);
    if request.wormholes { network.enable_wormholes(); }
    let mut approaches = HashMap::new();
    let targets: HashMap<_, _> = request
        .lanes
        .iter()
        .flat_map(|q| [&q.from, &q.to])
        .map(|k| (k, ()))
        .collect::<HashMap<_, _>>()
        .into_keys()
        .filter_map(|k| Some((k.clone(), resolve_navigation_target(&state, k)?)))
        .collect();
    request
        .lanes
        .iter()
        .map(|q| {
            let a = targets.get(&q.from)?;
            let b = targets.get(&q.to)?;
            let approach = approaches
                .entry(&q.from)
                .or_insert_with(|| {
                    network.plan(
                        origin,
                        bot.location.poi_id.as_deref(),
                        bot.fuel,
                        &a.system,
                        a.poi.as_deref(),
                        &[],
                    )
                })
                .as_ref()?
                .clone();
            let loaded = network.plan(
                &a.system,
                a.poi.as_deref(),
                approach.arrival_fuel,
                &b.system,
                b.poi.as_deref(),
                &[],
            )?;
            Some(FuelQuote { approach, loaded })
        })
        .collect()
}
