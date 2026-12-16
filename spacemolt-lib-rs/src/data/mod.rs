//! Bulk HTTP data caches backed by generated OpenAPI DTOs.

use std::collections::HashMap;

use async_trait::async_trait;
use serde_json::Value;

use crate::schema::{
    CachedCatalog, CatalogDumpItemsItem, CatalogRecipe, CatalogShip, FacilityDefinition, MapData,
    MapDataSystem, SkillDefinition,
};

pub type MarketOrder = crate::schema::OrderLevel;
pub type WreckCargoItem = crate::schema::ShipCargoItem;
pub type WreckModule = crate::schema::LootedModule;
pub use crate::schema::MobileBaseLocation;

pub async fn load_mobile_base_location(
    http_base_url: &str,
    http: &dyn DataHttpClient,
) -> Result<MobileBaseLocation, String> {
    let value = http.get_json(&format!("{}/wheres-mobile-base", http_base_url.trim_end_matches('/'))).await?;
    serde_json::from_value(value).map_err(|err| format!("mobile base location returned invalid JSON: {err}"))
}

#[async_trait]
pub trait DataHttpClient: Send + Sync {
    async fn get_json(&self, url: &str) -> Result<Value, String>;
}

#[derive(Debug, Clone, Default)]
pub struct ReqwestDataHttpClient {
    client: reqwest::Client,
}

#[async_trait]
impl DataHttpClient for ReqwestDataHttpClient {
    async fn get_json(&self, url: &str) -> Result<Value, String> {
        let resp = self
            .client
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|err| format!("GET {url} failed: {err}"))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("GET {url} -> {status}: {}", resp.text().await.unwrap_or_default()));
        }
        resp.json::<Value>().await.map_err(|err| format!("GET {url} returned invalid JSON: {err}"))
    }
}

#[derive(Debug, Clone)]
pub struct CatalogCache {
    version: String,
    ships: Vec<CatalogShip>,
    items: Vec<CatalogDumpItemsItem>,
    recipes: Vec<CatalogRecipe>,
    skills: Vec<SkillDefinition>,
    facilities: Vec<FacilityDefinition>,
    ship_index: HashMap<String, usize>,
    item_index: HashMap<String, usize>,
    recipe_index: HashMap<String, usize>,
    skill_index: HashMap<String, usize>,
    facility_index: HashMap<String, usize>,
}

impl CatalogCache {
    pub fn new(catalog: Value) -> Result<Self, String> {
        let catalog: CachedCatalog = serde_path_to_error::deserialize(adapt_public_catalog_dump(catalog)?)
            .map_err(|err| format!("catalog returned invalid data at {}: {}", err.path(), err.inner()))?;
        Ok(Self {
            ship_index: index_ids(catalog.ships.iter().map(|e| e.id.as_str())),
            item_index: index_ids(catalog.items.iter().map(CatalogDumpItemsItem::id)),
            recipe_index: index_ids(catalog.recipes.iter().map(|e| e.id.as_str())),
            skill_index: index_ids(catalog.skills.iter().map(|e| e.id.as_str())),
            facility_index: index_ids(catalog.facilities.iter().map(|e| e.id.as_str())),
            version: catalog.version,
            ships: catalog.ships,
            items: catalog.items,
            recipes: catalog.recipes,
            skills: catalog.skills,
            facilities: catalog.facilities,
        })
    }

    pub async fn load(http_base_url: &str, http: &dyn DataHttpClient) -> Result<Self, String> {
        Self::new(http.get_json(&format!("{}/api/catalog.json", http_base_url.trim_end_matches('/'))).await?)
    }

    pub fn version(&self) -> &str { &self.version }
    pub fn ship(&self, id: &str) -> Option<&CatalogShip> { self.ship_index.get(id).map(|&i| &self.ships[i]) }
    pub fn item(&self, id: &str) -> Option<&CatalogDumpItemsItem> { self.item_index.get(id).map(|&i| &self.items[i]) }
    pub fn recipe(&self, id: &str) -> Option<&CatalogRecipe> { self.recipe_index.get(id).map(|&i| &self.recipes[i]) }
    pub fn skill(&self, id: &str) -> Option<&SkillDefinition> { self.skill_index.get(id).map(|&i| &self.skills[i]) }
    pub fn facility(&self, id: &str) -> Option<&FacilityDefinition> { self.facility_index.get(id).map(|&i| &self.facilities[i]) }
    pub fn ships(&self) -> &[CatalogShip] { &self.ships }
    pub fn items(&self) -> &[CatalogDumpItemsItem] { &self.items }
    pub fn recipes(&self) -> &[CatalogRecipe] { &self.recipes }
    pub fn skills(&self) -> &[SkillDefinition] { &self.skills }
    pub fn facilities(&self) -> &[FacilityDefinition] { &self.facilities }
}

fn adapt_public_catalog_dump(mut catalog: Value) -> Result<Value, String> {
    let Some(ships) = catalog.get_mut("ships").and_then(Value::as_array_mut) else { return Ok(catalog); };
    for (ship_idx, ship) in ships.iter_mut().enumerate() {
        let Some(materials @ Value::Array(_)) = ship.get_mut("build_materials") else { continue; };
        let Value::Array(rows) = materials else { unreachable!() };
        let mut by_item = serde_json::Map::with_capacity(rows.len());
        for (row_idx, row) in rows.iter().enumerate() {
            let item_id = row.get("item_id").and_then(Value::as_str).filter(|v| !v.is_empty())
                .ok_or_else(|| format!("catalog ships[{ship_idx}].build_materials[{row_idx}] has no item_id"))?;
            let quantity = row.get("quantity").and_then(Value::as_i64)
                .ok_or_else(|| format!("catalog ships[{ship_idx}].build_materials[{row_idx}] has no integer quantity"))?;
            if by_item.insert(item_id.to_string(), Value::from(quantity)).is_some() {
                return Err(format!("catalog ships[{ship_idx}].build_materials contains duplicate item {item_id}"));
            }
        }
        *materials = Value::Object(by_item);
    }
    Ok(catalog)
}

#[derive(Debug, Clone)]
pub struct MapCache {
    map: MapData,
    system_index: HashMap<String, usize>,
}

impl MapCache {
    pub fn new(mut map: Value) -> Result<Self, String> {
        if let Some(m) = map.as_object_mut() { m.entry("gates").or_insert_with(|| Value::Array(vec![])); }
        let map: MapData = serde_json::from_value(map).map_err(|err| format!("map returned invalid data: {err}"))?;
        let system_index = index_ids(map.systems.iter().map(|e| e.id.as_str()));
        Ok(Self { map, system_index })
    }

    pub async fn load(http_base_url: &str, http: &dyn DataHttpClient) -> Result<Self, String> {
        Self::new(http.get_json(&format!("{}/api/map", http_base_url.trim_end_matches('/'))).await?)
    }

    pub fn system(&self, id: &str) -> Option<&MapDataSystem> { self.system_index.get(id).map(|&i| &self.map.systems[i]) }
    pub fn systems(&self) -> &[MapDataSystem] { &self.map.systems }
    pub fn empires(&self) -> &HashMap<String, String> { &self.map.empires }
    pub fn data(&self) -> &MapData { &self.map }
}

fn index_ids<'a>(ids: impl Iterator<Item = &'a str>) -> HashMap<String, usize> {
    ids.enumerate().map(|(i, id)| (id.to_owned(), i)).collect()
}

pub fn http_base_from_ws(ws_url: &str) -> String {
    let rest = ws_url.strip_prefix("wss://").or_else(|| ws_url.strip_prefix("ws://")).unwrap_or(ws_url);
    let authority = rest.split('/').next().unwrap_or(rest);
    let scheme = if ws_url.starts_with("wss://") { "https" } else { "http" };
    format!("{scheme}://{authority}")
}
