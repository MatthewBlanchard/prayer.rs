use std::sync::{Arc, Mutex};
use async_trait::async_trait;
use serde_json::{json, Value};
use spacemolt_lib_rs::auth::MemoryCredentialStore;
use spacemolt_lib_rs::client::{SpacemoltClient, SpacemoltClientOptions};
use spacemolt_lib_rs::data::{http_base_from_ws, CatalogCache, DataHttpClient, MapCache};

fn catalog_json(version: &str, ships: Value, facilities: Value) -> Value {
    json!({
        "version": version, "achievements": [], "faction_achievements": [],
        "hidden_achievement_count": 0, "hidden_faction_achievement_count": 0,
        "ships": ships, "items": [], "skills": [], "recipes": [], "facilities": facilities
    })
}

#[derive(Default)]
struct MockDataHttp { calls: Mutex<Vec<String>> }

#[async_trait]
impl DataHttpClient for MockDataHttp {
    async fn get_json(&self, url: &str) -> Result<Value, String> {
        self.calls.lock().expect("calls").push(url.to_string());
        if url.ends_with("/api/catalog.json") { return Ok(catalog_json("0.452.0", json!([]), json!([]))); }
        if url.ends_with("/api/map") { return Ok(json!({ "systems": [], "empires": { "solarian": "#ffd700" } })); }
        Err(format!("unmatched GET {url}"))
    }
}

impl MockDataHttp {
    fn catalog_calls(&self) -> usize { self.calls.lock().expect("calls").iter().filter(|u| u.ends_with("/api/catalog.json")).count() }
}

#[test]
fn http_base_from_ws_derives_the_http_origin() {
    assert_eq!(http_base_from_ws("wss://game.spacemolt.com/ws/v2"), "https://game.spacemolt.com");
    assert_eq!(http_base_from_ws("ws://localhost:8080/ws/v2"), "http://localhost:8080");
}

#[test]
fn client_options_derive_both_endpoints_from_one_origin() {
    let s = SpacemoltClientOptions::from_origin("https://example.test/");
    assert_eq!((s.http_base_url.as_str(), s.url.as_str()), ("https://example.test", "wss://example.test/ws/v2"));
    let l = SpacemoltClientOptions::from_origin("http://localhost:8080");
    assert_eq!((l.http_base_url.as_str(), l.url.as_str()), ("http://localhost:8080", "ws://localhost:8080/ws/v2"));
}

#[test]
fn catalog_cache_normalizes_missing_sections() {
    let cache = CatalogCache::new(catalog_json("0.452.0", json!([]), json!([]))).expect("valid catalog");
    assert_eq!(cache.version(), "0.452.0");
    assert!(cache.ship("nope").is_none() && cache.item("nope").is_none() && cache.ships().is_empty() && cache.recipes().is_empty());
}

#[test]
fn catalog_cache_adapts_public_ship_build_material_rows() {
    let ships = json!([{ "id": "scout", "name": "Scout", "class": "Scout", "build_materials": [{ "item_id": "steel_plate", "quantity": 5 }, { "item_id": "copper_wiring", "quantity": 2 }] }]);
    let cache = CatalogCache::new(catalog_json("0.524.0", ships, json!([]))).expect("live shape");
    let m = &cache.ship("scout").expect("scout").build_materials;
    assert_eq!((m["steel_plate"], m["copper_wiring"]), (5, 2));
}

#[test]
fn catalog_cache_preserves_documented_ship_build_material_maps() {
    let ships = json!([{ "id": "scout", "name": "Scout", "class": "Scout", "build_materials": { "steel_plate": 5 } }]);
    let cache = CatalogCache::new(catalog_json("0.524.0", ships, json!([]))).expect("documented shape");
    assert_eq!(cache.ship("scout").expect("scout").build_materials["steel_plate"], 5);
}

#[test]
fn catalog_errors_include_the_failing_field_path() {
    let err = CatalogCache::new(catalog_json("0.452.0", json!([]), json!("not-an-array"))).expect_err("invalid");
    assert!(err.contains("facilities"), "{err}");
}

#[test]
fn map_cache_preserves_empires_and_normalizes_empty_systems() {
    let cache = MapCache::new(json!({ "systems": [], "empires": { "solarian": "#ffd700" } })).expect("valid map");
    assert!(cache.system("sol").is_none() && cache.systems().is_empty() && cache.empires()["solarian"] == "#ffd700");
}

#[tokio::test]
async fn client_catalog_and_map_fetch_once_and_can_force_reload() {
    let http = Arc::new(MockDataHttp::default());
    let client = SpacemoltClient::new(SpacemoltClientOptions { url: "wss://game.spacemolt.com/ws/v2".into(), data_http_client: Some(http.clone()), ..Default::default() }, MemoryCredentialStore::default());
    let (c1, c2) = (client.catalog(false).await.unwrap(), client.catalog(false).await.unwrap());
    assert!(Arc::ptr_eq(&c1, &c2) && c1.ships().is_empty() && http.catalog_calls() == 1);
    assert!(client.map(false).await.unwrap().systems().is_empty());
    let c3 = client.catalog(true).await.unwrap();
    assert!(!Arc::ptr_eq(&c1, &c3) && http.catalog_calls() == 2);
}

#[tokio::test]
async fn concurrent_initial_catalog_reads_are_single_flight() {
    let http = Arc::new(MockDataHttp::default());
    let client = SpacemoltClient::new(SpacemoltClientOptions { data_http_client: Some(http.clone()), ..Default::default() }, MemoryCredentialStore::default());
    let (a, b, c) = tokio::join!(client.catalog(false), client.catalog(false), client.catalog(false));
    let (a, b, c) = (a.unwrap(), b.unwrap(), c.unwrap());
    assert!(Arc::ptr_eq(&a, &b) && Arc::ptr_eq(&a, &c) && http.catalog_calls() == 1);
}

#[test]
fn published_status_and_observation_decode_into_the_cache() {
    use spacemolt_lib_rs::{schema, state::StateCache};
    let spec: Value = serde_json::from_str(include_str!("../../spacemolt-openapi.json")).unwrap();
    let example = |action: &str| spec["paths"][format!("/api/v2/spacemolt/{action}")]["post"]["responses"]["200"]["content"]["application/json"]["example"]["structuredContent"].clone();
    let status = example("get_status");
    serde_json::from_value::<schema::V2GameState>(status.clone()).unwrap();
    let mut cache = StateCache::default();
    cache.seed(&status);
    let _ = (cache.player().unwrap().unwrap(), cache.ship().unwrap().unwrap(), cache.location().unwrap().unwrap(), cache.skills().unwrap().unwrap(), cache.modules().unwrap().unwrap(), cache.cargo().unwrap().unwrap());
    serde_json::from_value::<schema::SubscribeObservationResponse>(example("subscribe_observation")).unwrap();
}
