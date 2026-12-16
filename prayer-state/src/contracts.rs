//! Shared HTTP request and response contracts for the Prayer API.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use spacemolt_lib_rs::schema as sm;

/// Canonical generated SpaceMolt facility response exposed without transport access.
pub type CanonicalFacilityResponse = sm::FacilityResponse;

macro_rules! camel_dtos {
    ($(pub struct $name:ident { $($(#[$fa:meta])* pub $f:ident : $t:ty),* $(,)? })*) => {$(
        #[derive(Debug, Clone, Serialize)]
        #[serde(rename_all = "camelCase")]
        pub struct $name { $($(#[$fa])* pub $f: $t,)* }
    )*};
}

macro_rules! schema_dtos {
    ($($(#[$sa:meta])* pub struct $name:ident { $($(#[$fa:meta])* pub $f:ident : $t:ty),* $(,)? })*) => {$(
        $(#[$sa])*
        #[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
        #[serde(rename_all = "camelCase")]
        pub struct $name { $($(#[$fa])* pub $f: $t,)* }
    )*};
}

schema_dtos! {
    /// POI resource DTO.
    pub struct RuntimePoiResourceInfoDto {
        /// Resource id.
        pub resource_id: String,
        /// Name.
        pub name: String,
        /// Richness text.
        pub richness_text: String,
        /// Richness numeric score.
        pub richness: Option<i64>,
        /// Remaining amount.
        pub remaining: Option<i64>,
        /// Remaining display text.
        pub remaining_display: String,
    }
    /// Runtime wildlife knowledge DTO.
    pub struct RuntimeGalaxyWildlifeDto {
        pub systems: Vec<RuntimeWildlifeSystemDto>,
        pub pois: Vec<RuntimeWildlifePoiDto>,
    }
    /// Wildlife observed in one system.
    pub struct RuntimeWildlifeSystemDto {
        pub system_id: String,
        pub creature_count: i64,
        pub species: Vec<RuntimeWildlifeSpeciesDto>,
        pub pois: Vec<String>,
        pub observed_at_unix: i64,
    }
    /// Wildlife species summary within one system.
    pub struct RuntimeWildlifeSpeciesDto {
        pub species: String,
        pub name: String,
        pub role: String,
        pub count: i64,
    }
    /// Wildlife observed at one POI.
    pub struct RuntimeWildlifePoiDto {
        pub system_id: String,
        pub poi_id: String,
        pub creature_count: i64,
        pub observed_at_unix: i64,
        pub creatures: Vec<RuntimeWildlifeCreatureDto>,
    }
    /// Visible wildlife creature.
    pub struct RuntimeWildlifeCreatureDto {
        pub creature_id: String,
        pub species: String,
        pub name: String,
        pub role: String,
        pub hull: i64,
        pub max_hull: i64,
        pub in_combat: bool,
        pub system_id: String,
        pub poi_id: String,
        pub observed_at_unix: i64,
    }
    /// Lightweight fleet observation.
    pub struct FleetFuelReading {
        pub bot_id: String,
        pub connected: bool,
        pub fuel_pct: i64,
    }
    /// Galaxy map snapshot DTO.
    pub struct RuntimeGalaxyMapSnapshotDto {
        /// Systems.
        pub systems: Vec<RuntimeGalaxySystemInfoDto>,
        /// Known POIs.
        pub known_pois: Vec<RuntimeGalaxyKnownPoiInfoDto>,
    }
    /// Galaxy system info DTO.
    pub struct RuntimeGalaxySystemInfoDto {
        /// System id.
        pub id: String,
        /// Last observed display name.
        pub name: Option<String>,
        /// Empire.
        pub empire: String,
        /// True when the map API marks this system as an empire stronghold.
        pub is_stronghold: bool,
        /// X coordinate.
        pub x: Option<f64>,
        /// Y coordinate.
        pub y: Option<f64>,
        /// Connections.
        pub connections: Vec<String>,
        pub poi_count: Option<usize>,
        pub pois_complete: bool,
        pub first_entered_unix: Option<i64>,
        pub last_entered_unix: Option<i64>,
        pub last_scanned_unix: Option<i64>,
        pub last_surveyed_unix: Option<i64>,
        pub bloom_status: Option<String>,
        pub bloom_intensity: Option<f64>,
        /// Unresolved signatures reported by the latest system survey.
        pub faint_signatures: Vec<serde_json::Value>,
        /// Wildlife summary reported by the latest system survey.
        pub wildlife: Vec<serde_json::Value>,
        /// System POIs.
        pub pois: Vec<RuntimeGalaxyPoiInfoDto>,
    }
    /// Galaxy POI info DTO.
    pub struct RuntimeGalaxyPoiInfoDto {
        /// POI id.
        pub id: String,
        /// X coordinate.
        pub x: Option<f64>,
        /// Y coordinate.
        pub y: Option<f64>,
    }
    /// Known POI DTO.
    pub struct RuntimeGalaxyKnownPoiInfoDto {
        /// Destination system ID observed on this entrance, if known.
        pub wormhole_destination_id: Option<String>,
        /// POI id.
        pub id: String,
        /// System id.
        pub system_id: String,
        /// Name.
        pub name: String,
        /// Type.
        pub r#type: String,
        /// X coordinate.
        pub x: Option<f64>,
        /// Y coordinate.
        pub y: Option<f64>,
        /// Base flag.
        pub has_base: bool,
        /// Base id.
        pub base_id: Option<String>,
        /// Base name.
        pub base_name: Option<String>,
        pub resources: Vec<RuntimePoiResourceInfoDto>,
        pub first_discovered_unix: Option<i64>,
        pub last_observed_unix: Option<i64>,
        pub first_visited_unix: Option<i64>,
        pub last_visited_unix: Option<i64>,
        /// Latest public pump quote from a direct station read. Absent means unknown.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub station_fuel: Option<RuntimeStationFuelDto>,
    }
    /// Public station pump quote. Check `observed_at_unix` before relying on it.
    pub struct RuntimeStationFuelDto {
        /// Base that sells the fuel.
        pub base_id: String,
        /// Base price per unit before tax.
        pub price: Option<i64>,
        /// Price per unit including tax. Never add tax again.
        pub price_all_in: Option<i64>,
        /// Tax per unit included in `price_all_in`.
        pub tax_per_unit: Option<i64>,
        /// Public pump fuel at observation time. Excludes faction bunkers.
        pub reserve: Option<i64>,
        /// Public pump capacity.
        pub capacity: Option<i64>,
        /// Whether the station listed a refuel service.
        pub refuel_service: bool,
        /// Observation time in Unix seconds.
        pub observed_at_unix: i64,
    }
    /// Runtime galaxy catalog DTO.
    pub struct RuntimeGalaxyCatalogDto {
        /// Items by id.
        pub items_by_id: HashMap<String, sm::CatalogDumpItemsItem>,
        /// Ships by id.
        pub ships_by_id: HashMap<String, sm::CatalogShip>,
        /// Recipes by id.
        pub recipes_by_id: HashMap<String, sm::CatalogRecipe>,
        /// Facility types by id.
        pub facilities_by_id: HashMap<String, sm::FacilityDefinition>,
        /// Skills by id.
        pub skills_by_id: HashMap<String, sm::SkillDefinition>,
    }
    /// Galaxy resources DTO.
    pub struct RuntimeGalaxyResourcesDto {
        /// Systems by resource.
        pub systems_by_resource: HashMap<String, Vec<String>>,
        /// POIs by resource.
        pub pois_by_resource: HashMap<String, Vec<String>>,
    }
}

camel_dtos! {
    pub struct RuntimeCommanderGalaxyStateDto {
        pub map: RuntimeGalaxyMapSnapshotDto,
        pub catalog: RuntimeGalaxyCatalogDto,
        pub resources: RuntimeGalaxyResourcesDto,
        pub wildlife: RuntimeGalaxyWildlifeDto,
        pub updated_at_utc: DateTime<Utc>,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StepResponse {
    pub executed: bool,
    pub command_action: Option<String>,
    pub command_args: Option<Vec<String>>,
    pub result_message: Option<String>,
    pub halted: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_after_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
