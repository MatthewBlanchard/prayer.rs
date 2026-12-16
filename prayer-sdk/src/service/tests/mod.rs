mod cache_updates;
mod fresh_idle;
mod intel;
mod market_book;
mod script_runs;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use crate::state_mapping::map_commander_session_state;
use chrono::Utc;
use prayer_runtime::engine::{
    AgentSightingData, GalaxyData, MarketData, MarketOrder, MissionData, RuntimeEngine,
    SalvageData, SpaceLootInfo, StationMarketData,
};
use prayer_runtime::knowledge::WorldRuntimeMetadata;
use prayer_runtime::operation_failure::OperationFailure;
use prayer_runtime::snapshot::{
    AgentsObservation, BotObservation, StateObservation, WorldObservation, WRECKS_REFRESH_TTL,
};
use prayer_runtime::{BotState, CatalogData};
use serde_json::{json, Value};
use spacemolt_lib_rs::errors::ConnectionClosedError;
use spacemolt_lib_rs::protocol::{InboundFrame, RawFrame};
use spacemolt_lib_rs::schema::{
    FacilityDefinition, OwnedShipInfo, PassengerView, V2GameStateLocation, V2GameStatePlayer,
    WaitingPassengerView,
};
use spacemolt_lib_rs::transport::socket::{
    BoxedConnect, SocketCallbacks, SocketFactory, SocketHandle,
};
use uuid::Uuid;

use super::{
    apply_live_state, apply_live_state_inner, apply_mobile_capital_location,
    canonical_catalog_from_cache, commission_related_api_action, craft_enqueue_response_text,
    crafting_queue_related_api_action, execution_state, execution_state_with_metadata,
    facility_snapshot_fresh, facility_types_from_catalog, market_related_api_action,
    merge_knowledge_state, merge_knowledge_state_if_changed,
    merge_knowledge_state_if_changed_with_metadata, mission_related_api_action,
    parse_runtime_sessions_value, player_station_storage_key, preserve_craft_enqueue_as_queue,
    replace_pending_knowledge_snapshot, should_refresh_owned_ships, storage_market_prices,
    switch_ship_already_active_error, switch_ship_related_api_action,
    unload_all_no_passengers_error, world_knowledge_persisted_eq, world_read_state,
    KnowledgePersistence, KnowledgePersistenceRequest, PersistedWorldKnowledgeV4,
    PersistenceTelemetry, PoiFacilitiesSnapshot, RuntimeService, SessionHandle, WorldState,
    CANONICAL_CATALOG_ROOTS, FACILITY_POI_SNAPSHOT_TTL_SECS, KNOWLEDGE_SCHEMA_VERSION,
    MOBILE_BASE_POI_ID, SESSION_SCHEMA_VERSION,
};

fn kv<V>(k: &str, v: V) -> HashMap<String, V> {
    HashMap::from([(k.to_string(), v)])
}

fn order(price_each: i64, quantity: i64) -> MarketOrder {
    MarketOrder { price_each, quantity, source: None, my_quantity: None }
}

fn loot(id: &str, poi_id: &str) -> SpaceLootInfo {
    SpaceLootInfo { id: id.into(), poi_id: poi_id.into(), ..Default::default() }
}

fn bot_at(system_id: Option<&str>, poi_id: Option<&str>, docked_at: Option<&str>) -> BotState {
    BotState {
        location: V2GameStateLocation {
            system_id: system_id.map(str::to_string),
            poi_id: poi_id.map(str::to_string),
            docked_at: docked_at.map(str::to_string),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn bot_player(
    id: Option<&str>,
    username: Option<&str>,
    faction_id: Option<&str>,
    poi_id: Option<&str>,
    docked_at: Option<&str>,
) -> BotState {
    BotState {
        player: V2GameStatePlayer {
            id: id.map(str::to_string),
            username: username.map(str::to_string),
            faction_id: faction_id.map(str::to_string),
            ..Default::default()
        },
        ..bot_at(None, poi_id, docked_at)
    }
}

fn test_catalog_item(id: &str, name: &str, size: i64) -> spacemolt_lib_rs::schema::CatalogDumpItemsItem {
    spacemolt_lib_rs::schema::CatalogDumpItemsItem::Item(serde_json::from_value(json!({
        "id": id, "name": name, "description": name, "category": "test",
        "base_value": 0, "size": size, "stackable": true, "tradeable": true, "region_lock": []
    })).expect("valid item"))
}

fn test_facility(id: &str, name: &str) -> FacilityDefinition {
    serde_json::from_value(json!({
        "id": id, "name": name, "description": name, "category": "test",
        "level": 0, "always_on": false, "build_cost": 0, "build_time": 0, "labor_cost": 0
    })).expect("valid facility definition")
}

fn test_observation(bot: BotState, world: WorldObservation) -> StateObservation {
    StateObservation {
        status_system: bot.location.system_id.clone(),
        status_poi: bot.location.poi_id.clone(),
        bot: BotObservation { state: bot },
        world,
        ..StateObservation::default()
    }
}

fn market_obs(poi: &str, price: i64, observed_at_unix: i64) -> StateObservation {
    test_observation(
        BotState::default(),
        WorldObservation {
            market: Arc::new(MarketData {
                station_markets: kv(poi, station_snapshot_at(price, observed_at_unix)),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
}

fn persisted_world_json(state: WorldState) -> Value {
    serde_json::to_value(PersistedWorldKnowledgeV4 {
        knowledge_schema_version: KNOWLEDGE_SCHEMA_VERSION,
        state,
    }).expect("serialize persisted knowledge")
}

fn server_error(code: &str, message: &str) -> OperationFailure {
    OperationFailure::Client(spacemolt_lib_rs::ClientError::Server(
        spacemolt_lib_rs::SpacemoltError::new(code, message),
    ))
}

fn ok_list_ships(ship_id: &str, class_id: &str) -> Value {
    json!({"active_ship_class": class_id, "active_ship_id": ship_id, "count": 1,
        "ships": [{"ship_id": ship_id, "class_id": class_id, "is_active": true}]})
}

fn scout_state() -> Value {
    json!({
        "player": {"id": "player_1", "username": "Scout", "credits": 44},
        "ship": {"fuel": 90, "max_fuel": 100},
        "location": {"system_id": "sol", "poi_id": "earth_station", "docked_at": "earth_station"}
    })
}

fn test_account(id: &str) -> spacemolt_lib_rs::Account {
    spacemolt_lib_rs::Account::new(spacemolt_lib_rs::AccountOptions {
        id: Some(id.to_string()),
        seed_state: false,
        ..Default::default()
    })
}

fn isolated_service() -> RuntimeService {
    let path = std::env::temp_dir().join(Uuid::new_v4().to_string());
    RuntimeService::with_spacemolt_client(
        Arc::new(spacemolt_lib_rs::SpacemoltClient::default()),
        "ws://mock".into(),
        crate::RuntimeServiceOptions {
            knowledge_state_path: path.join("knowledge.json"),
            session_state_path: path.join("sessions.json"),
            ..Default::default()
        },
    )
}

async fn attach_account(service: &RuntimeService, id: Uuid, account: spacemolt_lib_rs::Account) {
    service.get_session(id).await.expect("session").lock().await.spacemolt_account = Some(account);
}

async fn dock_session(service: &RuntimeService, id: Uuid, poi: &str) {
    let session = service.get_session(id).await.expect("session");
    let mut s = session.lock().await;
    s.bot_state_mut().location.poi_id = Some(poi.to_string());
    s.bot_state_mut().location.docked_at = Some(poi.to_string());
}

fn catalog_root_type_schema_from_value(value: &Value) -> Value {
    let root_keys: Vec<_> = value
        .as_object()
        .map(|o| o.keys().cloned().collect::<BTreeSet<_>>())
        .unwrap_or_default()
        .into_iter()
        .collect();
    let (mut root_counts, mut schemas) = (serde_json::Map::new(), serde_json::Map::new());
    for root in CANONICAL_CATALOG_ROOTS {
        let entries = value.get(*root).and_then(Value::as_array).cloned().unwrap_or_default();
        root_counts.insert(root.to_string(), Value::from(entries.len()));
        schemas.insert(root.to_string(), Value::Object(catalog_entry_schema(&entries)));
    }
    json!({
        "source_version": value.get("version").and_then(Value::as_str).unwrap_or(""),
        "root_counts": root_counts, "root_keys": root_keys, "schemas": schemas
    })
}

fn catalog_entry_schema(entries: &[Value]) -> serde_json::Map<String, Value> {
    let mut fields: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for object in entries.iter().filter_map(Value::as_object) {
        for (key, value) in object {
            fields.entry(key.clone()).or_default().insert(catalog_schema_type(value));
        }
    }
    fields
        .into_iter()
        .map(|(k, ts)| (k, Value::Array(ts.into_iter().map(Value::String).collect())))
        .collect()
}

fn catalog_schema_type(value: &Value) -> String {
    let tag = |v: &Value| match v {
        Value::Array(_) => "array",
        Value::Object(_) => "object",
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
    };
    match value {
        Value::Array(items) => {
            let inner: Vec<_> = items.iter().map(tag).collect::<BTreeSet<_>>().into_iter().collect();
            format!("array<{}>", inner.join("|"))
        }
        other => tag(other).to_string(),
    }
}

#[derive(Clone, Default)]
struct TestSocketFactory {
    sockets: Arc<StdMutex<Vec<TestSocket>>>,
}

impl TestSocketFactory {
    fn latest(&self) -> TestSocket {
        self.sockets.lock().expect("sockets").last().expect("socket").clone()
    }
}

impl SocketFactory for TestSocketFactory {
    fn connect(&self, url: String, callbacks: SocketCallbacks) -> BoxedConnect {
        let socket = TestSocket::new(url, callbacks);
        self.sockets.lock().expect("sockets").push(socket.clone());
        Box::pin(async move { Ok(Arc::new(socket) as Arc<dyn SocketHandle>) })
    }
}

#[derive(Clone)]
struct TestSocket {
    inner: Arc<TestSocketInner>,
}

struct TestSocketInner {
    _url: String,
    sent: StdMutex<Vec<InboundFrame>>,
    delayed: StdMutex<Option<Arc<dyn SocketHandle>>>,
    callbacks: SocketCallbacks,
    closed: StdMutex<bool>,
}

fn raw_frame(kind: &str, request_id: Option<String>, payload: Value) -> RawFrame {
    RawFrame { kind: kind.into(), request_id, payload: Some(payload) }
}

impl TestSocket {
    fn new(url: String, callbacks: SocketCallbacks) -> Self {
        Self {
            inner: Arc::new(TestSocketInner {
                _url: url,
                sent: StdMutex::new(Vec::new()),
                delayed: StdMutex::default(),
                callbacks,
                closed: StdMutex::new(false),
            }),
        }
    }

    fn server_send(&self, frame: RawFrame) {
        self.inner.callbacks.frame(frame);
    }

    fn send_frame(&self, kind: &str, request_id: Option<String>, payload: Value) {
        self.server_send(raw_frame(kind, request_id, payload));
    }

    fn send_ok(&self, request_id: Option<String>, content: Value) {
        self.send_frame("result", request_id, json!({"result": "ok", "structuredContent": content}));
    }

    fn send_err(&self, request_id: Option<String>, payload: Value) {
        self.send_frame("error", request_id, payload);
    }

    fn send_action_result(&self, request_id: Option<String>, payload: Value) {
        self.send_frame("action_result", request_id, payload);
    }

    fn send_logged_in(&self, state: Value) {
        self.send_frame("logged_in", None, state);
    }

    fn sent(&self) -> Vec<InboundFrame> {
        self.inner.sent.lock().expect("sent").clone()
    }

    fn action_count(&self, action: &str) -> usize {
        self.sent().iter().filter(|f| f.action == action).count()
    }

    async fn wait_for_action(&self, action: &str) -> InboundFrame {
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Some(frame) = self.sent().into_iter().find(|f| f.action == action) {
                    return frame;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {action}"))
    }
}

impl SocketHandle for TestSocket {
    fn send(&self, frame: InboundFrame) -> Result<(), ConnectionClosedError> {
        if *self.inner.closed.lock().expect("closed") {
            return Err(ConnectionClosedError::new("cannot send on a closed socket", None, None));
        }
        self.inner.sent.lock().expect("sent").push(frame);
        Ok(())
    }

    fn send_scoped(
        &self,
        frame: InboundFrame,
        scope: spacemolt_lib_rs::ScopedQuery,
    ) -> Result<(), ConnectionClosedError> {
        if let Some(writer) = self.inner.delayed.lock().unwrap().as_ref() {
            return writer.send_scoped(frame, scope);
        }
        self.send(frame)
    }

    fn close(&self) {
        *self.inner.closed.lock().expect("closed") = true;
    }
}

fn test_welcome_payload() -> Value {
    json!({
        "version": "test", "release_date": "2026-07-09", "release_notes": [],
        "tick_rate": 1, "current_tick": 1, "server_time": 1,
        "game_info": "test", "website": "https://example.test", "help_text": "test", "terms": "test"
    })
}

async fn seeded_test_account(state: Value) -> spacemolt_lib_rs::Account {
    seeded_test_account_with_id(None, state).await
}

async fn seeded_test_account_with_id(id: Option<String>, state: Value) -> spacemolt_lib_rs::Account {
    seeded_test_account_with_socket(id, state).await.0
}

async fn seeded_test_account_with_socket(
    id: Option<String>,
    state: Value,
) -> (spacemolt_lib_rs::Account, TestSocket) {
    let factory = Arc::new(TestSocketFactory::default());
    let account = spacemolt_lib_rs::Account::with_socket_factory(
        spacemolt_lib_rs::AccountOptions {
            url: "ws://mock/ws/v2".into(),
            id,
            seed_state: true,
            query_timeout_ms: 250,
            mutation_timeout_ms: 250,
            fast_mutation_timeout_ms: 250,
            ..Default::default()
        },
        factory.clone(),
    );
    account.connect().await.expect("connect");
    let socket = factory.latest();
    socket.send_frame("welcome", None, test_welcome_payload());
    account.wait_for_welcome().await.expect("welcome");
    socket.send_logged_in(state);
    (account, socket)
}

#[tokio::test]
async fn registration_returns_the_connected_bot_after_one_write() {
    let factory = Arc::new(TestSocketFactory::default());
    let origin = "http://registration.invalid";
    let options = crate::PrayerSdkOptions::from_client_options(
        crate::SpacemoltClientOptions {
            socket_factory: Some(factory.clone()),
            seed_state: false,
            ..crate::SpacemoltClientOptions::from_origin(origin)
        },
        origin,
    );
    let directory = std::env::temp_dir().join(format!("prayer-registration-{}", Uuid::new_v4()));
    let sdk = crate::PrayerSdk::new(options.with_state_directory(&directory));

    let serve = async {
        while factory.sockets.lock().expect("sockets").is_empty() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let socket = factory.latest();
        socket.send_frame("welcome", None, test_welcome_payload());
        socket.wait_for_action("register").await;
        socket.send_frame("registered", None, json!({"player_id": "registration-id", "password": "generated-password"}));
        socket.send_logged_in(json!({
            "player": {"id": "connected-player", "username": "Scout"},
            "ship": {"class_id": "shuttle"},
            "location": {"system_id": "sol", "poi_id": "deep_space"}
        }));
        let mut handled = 1;
        loop {
            for frame in socket.sent().into_iter().skip(handled) {
                handled += 1;
                socket.send_err(frame.request_id, json!({"code": "unavailable", "message": "no fixture data"}));
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    let registration = sdk.register_bot("Scout".into(), "solarian".into(), "test-code".into());
    let (bot, result) = tokio::select! {
        result = registration => result.expect("register bot"),
        () = serve => unreachable!(),
        () = tokio::time::sleep(Duration::from_secs(5)) => panic!("registration timed out"),
    };

    assert_eq!(result.player_id, "registration-id");
    assert_eq!(result.password, "generated-password");
    assert_eq!(bot.id(), "connected-player");
    let found = sdk.bot("connected-player").await.expect("canonical lookup");
    assert_eq!(found.inner.id, bot.inner.id);
    assert_eq!(found.state().await.expect("bot state").connection, prayer_state::BotConnectionState::Connected);
    let writes: usize = factory.sockets.lock().expect("sockets").iter().map(|s| s.action_count("register")).sum();
    assert_eq!(writes, 1);
    sdk.shutdown().await.expect("shutdown");
    std::fs::remove_dir_all(directory).expect("remove test state");
}

#[tokio::test]
async fn new_session_starts_without_spacemolt_account() {
    let service = RuntimeService::new();
    let id = service.create_session();
    assert!(service.get_session(id).await.expect("session").lock().await.spacemolt_account.is_none());
}

#[tokio::test]
async fn install_connected_owned_accounts_creates_runtime_sessions() {
    let service = RuntimeService::new();
    service
        .install_connected_owned_spacemolt_accounts(vec![test_account("Scout")], "https://game.spacemolt.com".into())
        .await
        .expect("install accounts");
    let sessions = service.list_sessions().await;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].label, "Scout");
    let handle = service.get_session(Uuid::parse_str(&sessions[0].id).expect("id")).await.expect("session");
    let session = handle.lock().await;
    assert!(session.spacemolt_account.is_some());
    assert_eq!(session.spacemolt_account_selector.as_deref(), Some("Scout"));
    assert_eq!(session.spacemolt_base_url.as_deref(), Some("https://game.spacemolt.com"));
}

#[tokio::test]
async fn attached_account_is_roster_visible_before_refresh() {
    let service = RuntimeService::new();
    let (created, installed) = service
        .attach_connected_owned_spacemolt_accounts(
            vec![test_account("Immediate Scout")],
            "https://game.spacemolt.com".into(),
        )
        .await
        .expect("attach account");
    let roster = service.commander_roster_snapshot().await;
    assert_eq!((created, installed.len()), (1, 1));
    assert_eq!(roster["sessions"].as_array().expect("sessions").len(), 1);
    assert_eq!(roster["sessions"][0]["playerName"], "Immediate Scout");
    assert!(!service.get_session(installed[0]).await.expect("session").lock().await.has_state, "refresh must remain queued work");
}

#[tokio::test]
async fn install_connected_owned_accounts_attaches_to_existing_runtime_session() {
    let service = RuntimeService::new();
    let id = service.create_session_with_label(Some("Scout".into())).expect("session");
    let account = seeded_test_account_with_id(Some("Scout".into()), scout_state()).await;
    let created = service
        .install_connected_owned_spacemolt_accounts(vec![account], "https://game.spacemolt.com".into())
        .await
        .expect("install accounts");
    assert_eq!(created, 0);
    {
        let handle = service.get_session(id).await.expect("session");
        let s = handle.lock().await;
        assert!(s.spacemolt_account.is_some());
        assert_eq!(s.spacemolt_account_selector.as_deref(), Some("Scout"));
        assert_eq!(s.spacemolt_base_url.as_deref(), Some("https://game.spacemolt.com"));
    }
    let snapshot = service.engine_snapshot_response(id).await.expect("snapshot");
    assert_eq!(snapshot.username.as_deref(), Some("Scout"));
    assert_eq!(snapshot.latest_system.as_deref(), Some("sol"));
    assert_eq!(snapshot.latest_poi.as_deref(), Some("earth_station"));
}

#[tokio::test]
async fn install_connected_owned_accounts_matches_existing_session_by_username() {
    let service = RuntimeService::new();
    let id = service.create_session_with_label(Some("Scout".into())).expect("session");
    let account = seeded_test_account_with_id(Some("player_1".into()), scout_state()).await;
    let created = service
        .install_connected_owned_spacemolt_accounts(vec![account], "https://game.spacemolt.com".into())
        .await
        .expect("install accounts");
    assert_eq!((created, service.list_sessions().await.len()), (0, 1));
    {
        let handle = service.get_session(id).await.expect("session");
        let s = handle.lock().await;
        assert!(s.spacemolt_account.is_some());
        assert_eq!(s.spacemolt_account_selector.as_deref(), Some("player_1"));
    }
    let snapshot = service.engine_snapshot_response(id).await.expect("snapshot");
    assert_eq!(snapshot.username.as_deref(), Some("Scout"));
    assert_eq!(snapshot.latest_system.as_deref(), Some("sol"));
    assert_eq!(snapshot.latest_poi.as_deref(), Some("earth_station"));
}

#[tokio::test]
async fn session_account_access_requires_connected_account() {
    let service = RuntimeService::new();
    let id = service.create_session();
    let err = service.spacemolt_account(id).await.expect_err("missing account should fail");
    assert!(err.to_string().contains("SpaceMolt account is not connected"));
}

#[tokio::test]
async fn refresh_state_uses_account_cache_when_account_is_connected() {
    let service = RuntimeService::new();
    let id = service.create_session();
    attach_account(&service, id, seeded_test_account(scout_state()).await).await;
    service.refresh_state(id).await.expect("refresh");
    let snapshot = service.engine_snapshot_response(id).await.expect("snapshot");
    assert_eq!(snapshot.username.as_deref(), Some("Scout"));
    assert_eq!(snapshot.latest_system.as_deref(), Some("sol"));
}

#[tokio::test]
async fn initial_refresh_hydrates_owned_ships_from_list_ships() {
    let service = Arc::new(RuntimeService::new());
    let id = service.create_session();
    let (account, socket) = seeded_test_account_with_socket(
        Some("player_1".into()),
        json!({
            "player": {"id": "player_1", "username": "Scout", "credits": 44},
            "ship": {"id": "ship_1", "fuel": 90, "max_fuel": 100},
            "location": {"system_id": "sol", "poi_id": "deep_space"}
        }),
    ).await;
    attach_account(&service, id, account).await;
    let refresh_service = Arc::clone(&service);
    let refresh = tokio::spawn(async move { refresh_service.refresh_state(id).await });
    let request = socket.wait_for_action("list_ships").await;
    socket.send_ok(request.request_id, json!({
        "active_ship_class": "runner", "active_ship_id": "ship_1", "count": 2,
        "ships": [
            {"ship_id": "ship_1", "class_id": "runner", "is_active": true},
            {"ship_id": "ship_2", "class_id": "hauler", "is_active": false}
        ]
    }));
    refresh.await.expect("refresh task").expect("refresh");
    let handle = service.get_session(id).await.expect("session");
    let ships = &handle.lock().await.actor.observed.owned_ship_details;
    assert_eq!(ships.len(), 2);
    assert_eq!((ships[0].ship_id.as_str(), ships[1].ship_id.as_str()), ("ship_1", "ship_2"));
}

#[tokio::test]
async fn session_summary_includes_latest_location_after_refresh() {
    let service = RuntimeService::new();
    let id = service.create_session();
    attach_account(&service, id, seeded_test_account(scout_state()).await).await;
    service.refresh_state(id).await.expect("refresh");
    let cached = service.session_summary_cache.lock().get(&id).cloned().expect("cached summary");
    assert_eq!(cached.latest_system.as_deref(), Some("sol"));
    assert_eq!(cached.latest_poi.as_deref(), Some("earth_station"));
    let summaries = service.list_sessions().await;
    let summary = summaries.iter().find(|r| r.id == id.to_string()).expect("summary");
    let value = serde_json::to_value(summary).expect("summary json");
    assert_eq!((&value["latestSystem"], &value["latestPoi"]), (&json!("sol"), &json!("earth_station")));
}

#[test]
fn persisted_session_stores_spacemolt_selector_without_credentials() {
    let id = Uuid::new_v4();
    let value = json!({
        "session_schema_version": SESSION_SCHEMA_VERSION,
        "sessions": [{
            "id": id, "label": "Scout",
            "created_utc": "2026-07-09T00:00:00Z", "last_updated_utc": "2026-07-09T00:00:00Z",
            "execution": RuntimeEngine::default().execution_checkpoint().expect("checkpoint"),
            "spacemolt_account_selector": "scout", "spacemolt_base_url": "https://game.spacemolt.com"
        }]
    });
    let records = parse_runtime_sessions_value(value).expect("records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].spacemolt_account_selector.as_deref(), Some("scout"));
    assert_eq!(records[0].spacemolt_base_url.as_deref(), Some("https://game.spacemolt.com"));
}

#[test]
fn storage_market_prices_use_median_buy_sell_and_credit_fallback() {
    let market = MarketData {
        station_markets: HashMap::from([
            ("station_a".into(), StationMarketData {
                buy_orders: kv("iron", vec![order(10, 100)]),
                sell_orders: kv("iron", vec![order(14, 100)]),
                ..Default::default()
            }),
            ("station_b".into(), StationMarketData {
                buy_orders: kv("iron", vec![order(20, 1)]),
                ..Default::default()
            }),
        ]),
        ..Default::default()
    };
    let prices = storage_market_prices(&market);
    assert_eq!((prices["iron"].median_buy_price, prices["iron"].median_sell_price), (Some(15.0), Some(14.0)));
    assert_eq!((prices["credits"].median_buy_price, prices["credits"].median_sell_price), (Some(1.0), Some(1.0)));
}

#[test]
fn storage_market_prices_include_buy_only_markets() {
    let market = MarketData {
        station_markets: kv("station_a", StationMarketData {
            buy_orders: kv("iron", vec![order(10, 100)]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let prices = storage_market_prices(&market);
    assert_eq!((prices["iron"].median_buy_price, prices["iron"].median_sell_price), (Some(10.0), None));
    assert_eq!((prices["credits"].median_buy_price, prices["credits"].median_sell_price), (Some(1.0), Some(1.0)));
}

#[test]
fn startup_restore_has_no_prayer_side_sleep() {
    let source = include_str!("../../service.rs");
    let env_knob = ["PRAYER", "_STARTUP", "_SESSION", "_HYDRATION", "_DELAY", "_MS"].concat();
    let helper = ["startup", "_session", "_hydration", "_delay"].concat();
    assert!(!source.contains(&env_knob));
    assert!(!source.contains(&helper));
}

#[test]
fn mobile_capital_agent_sightings_use_host_system() {
    let mut knowledge = WorldState::default();
    let mut metadata = WorldRuntimeMetadata::default();
    let mut galaxy = GalaxyData::default();
    assert!(apply_mobile_capital_location(&mut galaxy, "frontier_alpha"));
    knowledge.galaxy = Arc::new(galaxy);
    assert!(merge_knowledge_state_if_changed_with_metadata(&mut knowledge, &mut metadata, &StateObservation {
        agents: Some(AgentsObservation {
            system_id: MOBILE_BASE_POI_ID.into(),
            observed_at_unix: 1_000,
            agents: vec![sighting("MarketBot", MOBILE_BASE_POI_ID, 1_000)],
        }),
        agents_fetched: true,
        status_system: Some("frontier_alpha".into()),
        ..Default::default()
    }));
    assert_eq!(knowledge.agent_sightings["p_MarketBot"].last_seen_system, "frontier_alpha");
    assert!(metadata.agents_fetched_at_by_system.contains_key("frontier_alpha"));
    assert!(!metadata.agents_fetched_at_by_system.contains_key(MOBILE_BASE_POI_ID));
}

#[test]
fn refreshed_catalog_replaces_stale_item_ids() {
    let mut knowledge = WorldState {
        catalog: Arc::new(CatalogData {
            items: kv("copper_piping", test_catalog_item("copper_piping", "Copper Piping", 1)),
            version: Some("0.376.0".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let observation = StateObservation {
        catalog: Some(CatalogData {
            version: Some("0.377.0".into()),
            items: kv("copper_wiring", test_catalog_item("copper_wiring", "Copper Wiring", 1)),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(merge_knowledge_state_if_changed(&mut knowledge, &observation));
    let catalog = knowledge.catalog.as_ref();
    assert!(catalog.items.contains_key("copper_wiring"));
    assert!(!catalog.items.contains_key("copper_piping"));
    assert_eq!(catalog.version.as_deref(), Some("0.377.0"));
}

#[test]
fn facility_snapshot_freshness_uses_twenty_four_hour_ttl() {
    let now = Utc::now().timestamp();
    let snap = |t| PoiFacilitiesSnapshot { observed_at_unix: t, current: None, faction_current: None };
    assert!(facility_snapshot_fresh(&snap(now - FACILITY_POI_SNAPSHOT_TTL_SECS + 1), now));
    assert!(!facility_snapshot_fresh(&snap(now - FACILITY_POI_SNAPSHOT_TTL_SECS), now));
}

#[test]
fn faction_snapshots_are_persisted_world_knowledge() {
    let mut with_faction = WorldState::default();
    with_faction.faction_by_session.insert("session_a".into(), prayer_state::FactionSnapshotData {
        id: "faction_example".into(), name: "Example Guild".into(), tag: "EXG".into(),
        leader_id: "pilot_1".into(), leader_username: "pilot_one".into(), member_count: 1,
        treasury: Some(42_000), is_member: true, description: String::new(),
        primary_color: "#112233".into(), secondary_color: "#445566".into(),
        members: Vec::new(), roles: Vec::new(),
    });
    assert!(!world_knowledge_persisted_eq(&WorldState::default(), &with_faction));
    let serialized = serde_json::to_vec(&with_faction).expect("serialize world state");
    let restored: WorldState = serde_json::from_slice(&serialized).expect("deserialize world state");
    assert_eq!(restored.faction_by_session, with_faction.faction_by_session);
    let mut legacy = serde_json::to_value(&with_faction).expect("world state json");
    legacy.as_object_mut().unwrap().remove("faction_by_session");
    let legacy_restored: WorldState = serde_json::from_value(legacy).expect("deserialize legacy world state");
    assert!(legacy_restored.faction_by_session.is_empty());
}

#[test]
fn facility_snapshots_are_persisted_world_knowledge() {
    let mut with_facilities = WorldState::default();
    with_facilities.facilities_by_poi.insert(
        "poi_station_a".into(),
        PoiFacilitiesSnapshot { observed_at_unix: 1_000, current: None, faction_current: None },
    );
    assert!(!world_knowledge_persisted_eq(&WorldState::default(), &with_facilities));
}

#[test]
fn knowledge_persistence_pending_slot_keeps_only_newest_version() {
    let req = |knowledge_version| KnowledgePersistenceRequest {
        snapshot: Arc::new(WorldState { knowledge_version, ..Default::default() }),
        context: "test",
    };
    let mut pending = None;
    assert!(replace_pending_knowledge_snapshot(&mut pending, req(2)));
    assert!(!replace_pending_knowledge_snapshot(&mut pending, req(1)));
    assert_eq!(pending.as_ref().map(|r| r.snapshot.knowledge_version), Some(2));
    assert!(replace_pending_knowledge_snapshot(&mut pending, req(3)));
    assert_eq!(pending.as_ref().map(|r| r.snapshot.knowledge_version), Some(3));
}

#[test]
fn knowledge_persistence_worker_never_replaces_newer_file_with_older_snapshot() {
    let dir = std::env::temp_dir().join(format!("prayerrs-knowledge-persistence-test-{}", Uuid::new_v4()));
    let path = dir.join("knowledge-state.json");
    let persistence = KnowledgePersistence::start(path.clone(), Arc::new(PersistenceTelemetry::default()), None);
    let snapshot = |knowledge_version| WorldState { knowledge_version, ..Default::default() };

    persistence.publish(snapshot(2), "newer test snapshot");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Ok(bytes) = std::fs::read(&path) {
            let persisted: PersistedWorldKnowledgeV4 = serde_json::from_slice(&bytes).expect("persisted knowledge JSON");
            if persisted.state.knowledge_version == 2 { break; }
        }
        assert!(Instant::now() < deadline, "timed out waiting for knowledge snapshot");
        std::thread::sleep(Duration::from_millis(10));
    }

    persistence.publish(snapshot(1), "late older test snapshot");
    std::thread::sleep(Duration::from_millis(100));
    let persisted: PersistedWorldKnowledgeV4 =
        serde_json::from_slice(&std::fs::read(&path).expect("persisted knowledge file")).expect("persisted knowledge JSON");
    assert_eq!(persisted.state.knowledge_version, 2);
    drop(persistence);
    std::fs::remove_dir_all(dir).expect("remove persistence test directory");
}

#[test]
fn facility_types_are_projected_from_shared_galaxy_catalog() {
    let catalog = CatalogData {
        facilities: kv("faction_storage", FacilityDefinition {
            category: "faction".into(), level: 1, build_cost: 5000,
            ..test_facility("faction_storage", "Faction Storage")
        }),
        ..Default::default()
    };
    let types = facility_types_from_catalog(&catalog);
    assert_eq!(types.len(), 1);
    assert_eq!((types[0].id.as_str(), types[0].name.as_str(), types[0].level, types[0].build_cost),
        ("faction_storage", "Faction Storage", 1, 5000));
}

#[test]
fn canonical_catalog_parser_keys_top_level_arrays_by_id() {
    let ship: spacemolt_lib_rs::schema::CatalogShip = serde_json::from_value(json!({
        "id": "scout", "name": "Scout", "description": "Scout", "class": "scout",
        "price": 0, "tier": 1, "scale": 1, "base_hull": 1, "base_shield": 1,
        "base_shield_recharge": 1, "base_armor": 1, "base_speed": 1, "base_fuel": 1,
        "cargo_capacity": 1, "cpu_capacity": 1, "power_capacity": 1,
        "weapon_slots": 0, "defense_slots": 0, "utility_slots": 0, "shipyard_tier": 1, "build_time": 1
    })).expect("valid ship class");
    let recipe: spacemolt_lib_rs::schema::CatalogRecipe = serde_json::from_value(json!({
        "id": "smelt_steel_plate", "name": "Smelt Steel Plate", "description": "Smelt Steel Plate",
        "category": "test", "inputs": [], "outputs": [], "produced_by_facility_ids": [], "crafting_time": 1
    })).expect("valid recipe");
    let skill: spacemolt_lib_rs::schema::SkillDefinition = serde_json::from_value(json!({
        "id": "mining", "name": "Mining", "description": "Mining",
        "category": "test", "max_level": 1, "xp_per_level": [1]
    })).expect("valid skill");
    let value = json!({
        "version": "0.450.2", "achievements": [], "faction_achievements": [],
        "hidden_achievement_count": 0, "hidden_faction_achievement_count": 0,
        "items": [test_catalog_item("steel_plate", "Steel Plate", 1)],
        "ships": [ship], "recipes": [recipe], "facilities": [test_facility("workshop", "Workshop")], "skills": [skill]
    });
    let cache = spacemolt_lib_rs::data::CatalogCache::new(value).expect("typed catalog cache");
    let catalog = canonical_catalog_from_cache(&cache).expect("canonical catalog");
    assert_eq!(catalog.version.as_deref(), Some("0.450.2"));
    assert_eq!(catalog.items["steel_plate"].name(), "Steel Plate");
    assert_eq!(catalog.ships["scout"].name, "Scout");
    assert_eq!(catalog.recipes["smelt_steel_plate"].name, "Smelt Steel Plate");
    assert_eq!(catalog.facilities["workshop"].name, "Workshop");
    assert_eq!(catalog.skills["mining"].name, "Mining");
}

#[test]
fn catalog_root_schema_snapshot_covers_all_required_roots() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../prayer-api/testdata/catalog_schema/root_type_schemas.json"
    )).expect("schema snapshot");
    let root_keys: BTreeSet<_> = schema["root_keys"].as_array().expect("root keys").iter().filter_map(Value::as_str).collect();
    assert_eq!(root_keys, BTreeSet::from(["facilities", "items", "recipes", "ships", "skills", "version"]));
    for root in CANONICAL_CATALOG_ROOTS {
        assert!(schema["root_counts"][*root].as_u64().unwrap_or_default() > 0, "expected non-empty root count for {root}");
        assert!(
            schema["schemas"][*root]["id"].as_array().is_some_and(|ts| ts.iter().any(|v| v == "string")),
            "expected {root} schema to include string id"
        );
    }
}

#[test]
fn catalog_root_schema_snapshot_matches_source_when_provided() {
    let Some(source_path) = option_env!("PRAYER_CATALOG_SCHEMA_SOURCE").map(std::path::PathBuf::from) else {
        return;
    };
    let catalog: Value = serde_json::from_str(&std::fs::read_to_string(&source_path).expect("read catalog schema source"))
        .expect("parse catalog schema source");
    let expected: Value = serde_json::from_str(include_str!(
        "../../../../prayer-api/testdata/catalog_schema/root_type_schemas.json"
    )).expect("schema snapshot");
    assert_eq!(
        catalog_root_type_schema_from_value(&catalog), expected,
        "catalog schema source differed from checked-in snapshot: {}", source_path.display()
    );
}

#[test]
fn facility_types_read_build_material_arrays_from_catalog() {
    let catalog = CatalogData {
        facilities: kv("workshop", FacilityDefinition {
            category: "production".into(),
            build_materials: serde_json::from_value(json!([
                {"item_id": "steel_plate", "quantity": 20},
                {"item_id": "circuit_board", "quantity": 4}
            ])).expect("valid build materials"),
            ..test_facility("workshop", "Workshop")
        }),
        ..Default::default()
    };
    let types = facility_types_from_catalog(&catalog);
    assert_eq!(types.len(), 1);
    assert!(types[0].build_materials.iter().any(|i| i.item_id == "steel_plate" && i.quantity == 20));
    assert!(types[0].build_materials.iter().any(|i| i.item_id == "circuit_board" && i.quantity == 4));
}

#[test]
fn map_freshness_does_not_bump_knowledge_version() {
    let observation = StateObservation { map_fetched: true, ..Default::default() };
    let (mut knowledge, mut metadata) = (WorldState::default(), WorldRuntimeMetadata::default());
    assert!(!merge_knowledge_state_if_changed_with_metadata(&mut knowledge, &mut metadata, &observation));
    assert_eq!(knowledge.knowledge_version, 0);
    assert!(metadata.map_fetched_at.is_some());
}

fn sighting(username: &str, system: &str, unix: i64) -> AgentSightingData {
    AgentSightingData {
        contact: spacemolt_lib_rs::schema::NearbyPlayer {
            player_id: format!("p_{username}"),
            username: username.into(),
            ..AgentSightingData::default().contact
        },
        last_seen_system: system.into(),
        first_seen_unix: unix,
        last_seen_unix: unix,
        times_seen: 1,
    }
}

fn agents_observation(agents: Vec<AgentSightingData>, unix: i64) -> StateObservation {
    let system_id = agents.first().map(|a| a.last_seen_system.clone()).unwrap_or_default();
    StateObservation {
        agents: Some(AgentsObservation { system_id, observed_at_unix: unix, agents }),
        ..Default::default()
    }
}

#[test]
fn agent_sightings_accumulate_without_version_churn() {
    let mut knowledge = WorldState::default();
    assert!(merge_knowledge_state_if_changed(&mut knowledge, &agents_observation(vec![sighting("OreRustler", "sol", 1_000)], 1_000)));
    assert_eq!(knowledge.agent_sightings["p_OreRustler"].times_seen, 1);

    assert!(!merge_knowledge_state_if_changed(&mut knowledge, &agents_observation(vec![sighting("OreRustler", "sol", 1_060)], 1_060)));
    assert_eq!(knowledge.agent_sightings["p_OreRustler"].last_seen_unix, 1_000);

    assert!(merge_knowledge_state_if_changed(&mut knowledge, &agents_observation(vec![sighting("OreRustler", "alpha", 1_120)], 1_120)));
    let stored = &knowledge.agent_sightings["p_OreRustler"];
    assert_eq!((stored.last_seen_system.as_str(), stored.first_seen_unix, stored.last_seen_unix, stored.times_seen), ("alpha", 1_000, 1_120, 2));

    assert!(merge_knowledge_state_if_changed(&mut knowledge, &agents_observation(vec![sighting("OreRustler", "alpha", 1_420)], 1_420)));
    let stored = &knowledge.agent_sightings["p_OreRustler"];
    assert_eq!((stored.last_seen_unix, stored.times_seen), (1_420, 3));
}

#[tokio::test]
async fn faction_garage_watchers_skip_non_selected_sessions() {
    let service = RuntimeService::default();
    let first = service.create_session_with_label(Some("Garage Alpha".into())).expect("first");
    let second = service.create_session_with_label(Some("Garage Beta".into())).expect("second");
    for id in [first, second] {
        service.get_session(id).await.expect("session").lock().await.bot_state_mut().player.faction_id = Some("fac_traders".into());
    }
    service.reconcile_refresh_watchers().await;
    let watcher = *service.faction_garage_watchers_by_key.lock().get("fac_traders").expect("faction garage watcher");
    assert!([first, second].contains(&watcher));
}

#[tokio::test]
async fn market_watchers_keep_one_session_per_station_until_it_leaves() {
    let service = RuntimeService::default();
    let first = service.create_session_with_label(Some("Market Alpha".into())).expect("first");
    let second = service.create_session_with_label(Some("Market Beta".into())).expect("second");
    for id in [first, second] {
        dock_session(&service, id, "grand_exchange").await;
    }
    service.reconcile_refresh_watchers().await;
    let watcher = *service.market_watchers.lock().get("grand_exchange").expect("market watcher");
    let non_watcher = if watcher == first { second } else { first };
    assert!([first, second].contains(&watcher));
    {
        let handle = service.get_session(watcher).await.expect("watcher session");
        let mut s = handle.lock().await;
        s.bot_state_mut().location.poi_id = None;
        s.bot_state_mut().location.docked_at = None;
    }
    service.reconcile_refresh_watchers().await;
    assert_eq!(service.market_watchers.lock().get("grand_exchange").copied(), Some(non_watcher));
}

#[tokio::test]
async fn observation_watchers_keep_one_connected_session_per_poi() {
    let service = RuntimeService::default();
    let state = |u: &str, poi: &str| json!({"player": {"id": format!("player_{u}"), "username": u}, "location": {"system_id": "sol", "poi_id": poi}});
    let mut ids = Vec::new();
    for (label, id_str, user, poi) in [
        ("Observation Alpha", "alpha", "Alpha", "earth_orbit"),
        ("Observation Beta", "beta", "Beta", "earth_orbit"),
        ("Observation Gamma", "gamma", "Gamma", "mars_orbit"),
    ] {
        let sid = service.create_session_with_label(Some(label.into())).expect("session");
        let (acc, _sock) = seeded_test_account_with_socket(Some(id_str.into()), state(user, poi)).await;
        attach_account(&service, sid, acc).await;
        ids.push(sid);
    }
    let [first, second, third] = [ids[0], ids[1], ids[2]];
    let owner = service.observation_subscription_owner_for_poi("earth_orbit").await.expect("owner");
    assert_eq!(owner, first.min(second));
    assert_eq!(service.observation_subscription_owner_for_poi("mars_orbit").await, Some(third));
    service.get_session(owner).await.expect("owner").lock().await.spacemolt_account = None;
    assert_eq!(
        service.observation_subscription_owner_for_poi("earth_orbit").await,
        Some(if owner == first { second } else { first })
    );
}

#[tokio::test]
async fn market_subscription_refresh_uses_one_account_per_station() {
    let service = Arc::new(RuntimeService::default());
    let state = |u: &str| json!({
        "player": {"id": format!("player_{u}"), "username": u, "credits": 44},
        "ship": {"fuel": 90, "max_fuel": 100},
        "location": {"system_id": "sol", "poi_id": "grand_exchange_poi", "docked_at": "grand_exchange"}
    });
    let mut peers = Vec::new();
    for (label, key, user) in [("Market Alpha", "alpha", "Alpha"), ("Market Beta", "beta", "Beta")] {
        let sid = service.create_session_with_label(Some(label.into())).expect("session");
        let (acc, sock) = seeded_test_account_with_socket(Some(key.into()), state(user)).await;
        attach_account(&service, sid, acc.clone()).await;
        peers.push((sid, acc, sock));
    }
    peers.sort_by_key(|p| p.0);
    let [(owner, owner_account, owner_socket), (non_owner, non_owner_account, non_owner_socket)] =
        peers.try_into().ok().unwrap();

    let owner_svc = Arc::clone(&service);
    let owner_refresh = tokio::spawn(async move { owner_svc.refresh_state(owner).await });
    let request = owner_socket.wait_for_action("subscribe_market").await;
    owner_socket.send_ok(request.request_id, json!({
        "action": "subscribe_market", "base_id": "grand_exchange", "base_name": "Grand Exchange",
        "items": [{"item_id": "iron_ore", "sell_orders": [{"price_each": 12, "quantity": 3}], "buy_orders": [{"price_each": 10, "quantity": 4}]}]
    }));
    owner_refresh.await.expect("owner refresh task").expect("owner refresh");
    assert!(owner_account.market_subscribed());

    service.reconcile_refresh_watchers().await;
    let non_owner_svc = Arc::clone(&service);
    let non_owner_refresh = tokio::spawn(async move { non_owner_svc.refresh_state(non_owner).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(non_owner_socket.action_count("subscribe_market"), 0, "non-owner must not issue subscribe_market");
    non_owner_refresh.abort();
    assert!(!non_owner_account.market_subscribed());
    assert!(service.knowledge_state.read().station_markets.contains_key("grand_exchange_poi"));
}

#[tokio::test]
async fn market_watcher_reconcile_prunes_unoccupied_station_snapshots() {
    let service = RuntimeService::default();
    let sid = service.create_session_with_label(Some("Market Alpha".into())).expect("session");
    dock_session(&service, sid, "grand_exchange").await;
    {
        let mut k = service.knowledge_state.write();
        k.station_markets.insert("grand_exchange".into(), station_snapshot_at(10, 1_000));
        k.station_markets.insert("mobile_capital".into(), station_snapshot_at(20, 1_000));
    }
    service.reconcile_refresh_watchers().await;
    let k = service.knowledge_state.read();
    assert!(k.station_markets.contains_key("grand_exchange"));
    assert!(!k.station_markets.contains_key("mobile_capital"));
}

#[tokio::test]
async fn refresh_reconcile_prunes_unoccupied_station_passenger_boards() {
    let service = RuntimeService::default();
    let sid = service.create_session_with_label(Some("Passenger Alpha".into())).expect("session");
    dock_session(&service, sid, "grand_exchange").await;
    {
        let mut k = service.knowledge_state.write();
        k.station_passengers.insert("grand_exchange".into(), passenger_board("grand_exchange", "Ada"));
        k.station_passengers.insert("mobile_capital".into(), passenger_board("mobile_capital", "Grace"));
        service.knowledge_metadata.write().station_passengers_fetched_at_by_station.insert("mobile_capital".into(), Instant::now());
    }
    service.reconcile_refresh_watchers().await;
    let k = service.knowledge_state.read();
    assert!(k.station_passengers.contains_key("grand_exchange"));
    assert!(!k.station_passengers.contains_key("mobile_capital"));
    assert!(!service.knowledge_metadata.read().station_passengers_fetched_at_by_station.contains_key("mobile_capital"));
}

#[test]
fn command_action_classifiers_require_tool_and_action() {
    assert!(mission_related_api_action("spacemolt", "accept_mission"));
    assert!(mission_related_api_action("spacemolt", "complete_mission"));
    assert!(!mission_related_api_action("spacemolt_market", "accept_mission"));
    assert!(crafting_queue_related_api_action("spacemolt", "craft"));
    assert!(!crafting_queue_related_api_action("spacemolt_storage", "craft"));
    assert!(market_related_api_action("spacemolt_market", "create_buy_order"));
    assert!(market_related_api_action("spacemolt_market", "create_sell_order"));
    assert!(market_related_api_action("spacemolt_market", "cancel_order"));
    assert!(!market_related_api_action("spacemolt", "cancel_order"));
    assert!(commission_related_api_action("spacemolt_ship", "commission_ship"));
    assert!(commission_related_api_action("spacemolt_ship", "cancel_commission"));
    assert!(!commission_related_api_action("spacemolt", "commission_ship"));
}

#[test]
fn switch_ship_classifier_marks_switch_ship_only() {
    let cmd = |action: &str| prayer_actions::ResolvedAction {
        action: action.into(),
        args: vec![prayer_actions::ActionArg::ShipId("ship_abc123".into())],
        source_line: None,
    };
    let switch = cmd("switch_ship");
    assert!(switch_ship_related_api_action(&switch, "spacemolt_ship", "switch_ship"));
    assert!(!switch_ship_related_api_action(&switch, "spacemolt_storage", "deposit"));
    assert!(!switch_ship_related_api_action(&cmd("transfer"), "spacemolt_ship", "switch_ship"));
}

#[test]
fn switch_ship_already_active_error_matches_exact_api_rejection() {
    assert!(switch_ship_already_active_error(&server_error("already_active", "That is already your active ship.")));
    assert!(!switch_ship_already_active_error(&server_error("not_here", "ship is not here")));
    assert!(!switch_ship_already_active_error(&OperationFailure::Policy("already_active: That is already your active ship.".into())));
}

#[test]
fn unload_all_no_passengers_error_matches_exact_api_rejection() {
    let error = server_error("no_passengers", "You have no passengers aboard to unload.");
    let all = json!({"id": "all"});
    let named = json!({"id": "Ada"});
    assert!(unload_all_no_passengers_error("spacemolt", "unload_passenger", Some(&all), &error));
    assert!(!unload_all_no_passengers_error("spacemolt", "unload_passenger", Some(&named), &error));
    assert!(!unload_all_no_passengers_error("spacemolt", "load_passenger", Some(&all), &error));
}

#[test]
fn craft_enqueue_response_is_preserved_as_raw_queue_entry() {
    let response = json!({
        "result": "Crafting queued: 1 run(s) of Refine Steel at Iron Refinery, making 2x Steel Plate (job 50209e8fa8068147fd28ca632328f913)."
    });
    let message = craft_enqueue_response_text(&response).expect("enqueue message");
    let mut state = BotState::default();
    preserve_craft_enqueue_as_queue(&mut state, &message);
    assert_eq!(state.crafting_queue.len(), 1);
    assert!(state.crafting_queue[0].raw_text.as_deref().is_some_and(|t| t.contains("50209e8fa8068147fd28ca632328f913")));
    assert_eq!(state.crafting_queue[0].source.as_deref(), Some("craft_enqueue"));
}

fn station_snapshot_at(price: i64, observed_at_unix: i64) -> StationMarketData {
    StationMarketData {
        buy_orders: kv("iron", vec![order(price, 10)]),
        observed_at_unix: Some(observed_at_unix),
        ..Default::default()
    }
}

fn passenger_board(station_id: &str, passenger_name: &str) -> prayer_state::PassengerState {
    prayer_state::PassengerState {
        station: station_id.into(),
        waiting_count: Some(1),
        aboard_count: Some(99),
        waiting: Arc::new(vec![WaitingPassengerView {
            bio: String::new(), citizen_id: format!("passenger-{passenger_name}"),
            citizenship: String::new(), class: "economy".into(), name: passenger_name.into(),
            destination: "vega_terminal".into(), destination_name: String::new(),
            destination_system: None, destination_access_denied: None, estimated_fare: None,
        }]),
        ..Default::default()
    }
}

fn old_station_snapshot(price: i64) -> StationMarketData {
    station_snapshot_at(price, Utc::now().timestamp().saturating_sub(3_600))
}

fn salvage_snapshot(lootable: SpaceLootInfo, observed_at_unix: i64) -> SalvageData {
    SalvageData {
        visible_lootables: vec![lootable],
        last_seen_poi: Some("poi_station_a".into()),
        last_seen_system: Some("sol".into()),
        observed_at_unix: Some(observed_at_unix),
        ..Default::default()
    }
}

#[test]
fn market_knowledge_is_process_local_versioned_and_not_persisted() {
    let mut knowledge = WorldState::default();
    assert!(merge_knowledge_state_if_changed(&mut knowledge, &market_obs("poi_station_a", 10, 1_000)));
    assert_eq!(knowledge.knowledge_version, 1);
    assert_eq!(knowledge.station_markets["poi_station_a"].buy_orders["iron"][0].price_each, 10);

    assert!(!merge_knowledge_state_if_changed(&mut knowledge, &market_obs("poi_station_a", 10, 1_060)));
    assert_eq!(knowledge.knowledge_version, 1);
    assert_eq!(knowledge.station_markets["poi_station_a"].observed_at_unix, Some(1_060));
    assert!(persisted_world_json(knowledge).pointer("/state/station_markets").is_none());
}

#[test]
fn changed_market_depth_bumps_knowledge_version() {
    let mut knowledge = WorldState::default();
    assert!(merge_knowledge_state_if_changed(&mut knowledge, &market_obs("poi_station_a", 10, 1_000)));
    assert_eq!(knowledge.knowledge_version, 1);
    assert!(merge_knowledge_state_if_changed(&mut knowledge, &market_obs("poi_station_a", 11, 1_001)));
    assert_eq!(knowledge.knowledge_version, 2);
}

#[test]
fn passenger_board_knowledge_is_process_local_and_not_persisted() {
    let (mut knowledge, mut metadata) = (WorldState::default(), WorldRuntimeMetadata::default());
    let observation = StateObservation {
        docked_passengers_fetched: true,
        world: WorldObservation { passengers: passenger_board("poi_station_a", "Ada"), ..Default::default() },
        ..Default::default()
    };
    assert!(!merge_knowledge_state_if_changed_with_metadata(&mut knowledge, &mut metadata, &observation));
    assert_eq!(knowledge.knowledge_version, 0);
    assert_eq!(knowledge.station_passengers["poi_station_a"].waiting[0].name, "Ada");
    assert!(metadata.station_passengers_fetched_at_by_station.contains_key("poi_station_a"));
    let serialized = persisted_world_json(knowledge);
    assert!(serialized.pointer("/state/station_passengers").is_none());
    assert!(serialized.pointer("/state/station_passengers_fetched_at_by_station").is_none());
}

#[test]
fn passenger_board_knowledge_uses_current_poi_over_display_station_name() {
    let mut knowledge = WorldState::default();
    let observation = StateObservation {
        docked_passengers_fetched: true,
        ..test_observation(
            bot_at(None, Some("grand_exchange"), None),
            WorldObservation { passengers: passenger_board("Grand Exchange Station", "Ada"), ..Default::default() },
        )
    };
    merge_knowledge_state(&mut knowledge, &observation);
    assert!(knowledge.station_passengers.contains_key("grand_exchange"));
    assert!(!knowledge.station_passengers.contains_key("Grand Exchange Station"));
    let composed = execution_state(&knowledge, &bot_at(None, Some("grand_exchange"), None));
    assert_eq!(composed.world.station_passengers.station, "grand_exchange");
    assert_eq!(composed.world.station_passengers.waiting[0].name, "Ada");
}

#[test]
fn salvage_knowledge_is_process_local_and_not_persisted() {
    let (mut knowledge, mut metadata) = (WorldState::default(), WorldRuntimeMetadata::default());
    let observation = StateObservation {
        wrecks_fetched: true,
        world: WorldObservation { salvage: Arc::new(salvage_snapshot(loot("wreck_a", "poi_station_a"), 1_000)), ..Default::default() },
        ..Default::default()
    };
    assert!(!merge_knowledge_state_if_changed_with_metadata(&mut knowledge, &mut metadata, &observation));
    assert_eq!(knowledge.knowledge_version, 0);
    assert_eq!(knowledge.salvage_by_poi["poi_station_a"].visible_lootables[0].id, "wreck_a");
    assert!(metadata.wrecks_fetched_at_by_poi.contains_key("poi_station_a"));
    let serialized = persisted_world_json(knowledge);
    assert!(serialized.pointer("/state/salvage_by_poi").is_none());
    assert!(serialized.pointer("/state/wrecks_fetched_at_by_poi").is_none());
}

fn faction_storage_obs(faction: &str, poi: &str, items: HashMap<String, i64>, fetched: bool) -> StateObservation {
    StateObservation {
        docked_faction_storage_fetched: fetched,
        ..test_observation(
            bot_player(None, None, Some(faction), Some(poi), None),
            WorldObservation { faction_storage: Arc::new(items), ..Default::default() },
        )
    }
}

#[test]
fn storage_knowledge_persists_player_station_observations() {
    let (mut knowledge, mut metadata) = (WorldState::default(), WorldRuntimeMetadata::default());
    let observation = StateObservation {
        docked_storage_fetched: true,
        ..test_observation(
            bot_player(None, Some("miner"), None, Some("poi_station_a"), None),
            WorldObservation { storage: Arc::new(kv("poi_station_a", kv("ore", 5))), ..Default::default() },
        )
    };
    assert!(merge_knowledge_state_if_changed_with_metadata(&mut knowledge, &mut metadata, &observation));
    assert_eq!(knowledge.storage_by_player["miner"]["poi_station_a"]["ore"], 5);
    assert!(metadata.storage_fetched_at_by_key.contains_key(&player_station_storage_key("miner", "poi_station_a")));

    let empty = test_observation(
        bot_player(None, Some("miner"), None, None, None),
        WorldObservation { storage: Arc::new(kv("poi_station_a", HashMap::new())), ..Default::default() },
    );
    assert!(merge_knowledge_state_if_changed(&mut knowledge, &empty));
    assert!(knowledge.storage_by_player["miner"]["poi_station_a"].is_empty());
}

#[test]
fn storage_knowledge_persists_empty_faction_station_observations() {
    let mut knowledge = WorldState::default();
    assert!(merge_knowledge_state_if_changed(&mut knowledge, &faction_storage_obs("fac_traders", "poi_station_a", kv("ore", 5), true)));
    assert_eq!(knowledge.faction_storage_by_faction_poi["fac_traders"]["poi_station_a"]["ore"], 5);
    assert!(merge_knowledge_state_if_changed(&mut knowledge, &faction_storage_obs("fac_traders", "poi_station_a", HashMap::new(), true)));
    assert!(knowledge.faction_storage_by_faction_poi["fac_traders"]["poi_station_a"].is_empty());
}

#[test]
fn faction_storage_view_items_include_root_and_bucket_items() {
    let response: spacemolt_lib_rs::schema::StorageResponse = serde_json::from_value(json!({
        "action": "view_faction_storage", "base_id": "station_alpha", "credits": 0,
        "faction_id": "fac_traders", "faction_name": "Traders", "faction_tag": "TRDR",
        "hint": "", "recent_activity": [],
        "items": [
            {"item_id": "iron_ore", "name": "Iron Ore", "quantity": 5, "size": 1},
            {"item_id": "water", "name": "Water", "quantity": 3, "size": 1}
        ],
        "buckets": [{
            "cap_per_item": 1000, "package_cap": 1000, "id": "crafting", "name": "Crafting",
            "items": [
                {"item_id": "iron_ore", "name": "Iron Ore", "quantity": 7, "size": 1},
                {"item_id": "copper_ore", "name": "Copper Ore", "quantity": 11, "size": 1}
            ]
        }]
    })).expect("typed faction storage response");
    let items = super::faction_storage_items_from_view_response(&response);
    assert_eq!((items["iron_ore"], items["water"], items["copper_ore"]), (12, 3, 11));
}

#[test]
fn faction_storage_refresh_uses_docked_station_id_and_poi_watcher_key() {
    let service = RuntimeService::default();
    let id = Uuid::new_v4();
    let state = bot_player(None, None, Some("fac_traders"), Some("poi_station_a"), Some("base_station_a"));
    service.faction_storage_watchers_by_key.lock().insert("fac_traders@poi_station_a".into(), id);
    assert_eq!(service.faction_storage_refresh_target(id, &state), Some(("fac_traders".into(), "base_station_a".into())));
}

#[test]
fn storage_knowledge_does_not_stamp_unfetched_faction_storage_onto_current_poi() {
    let mut knowledge = WorldState::default();
    assert!(merge_knowledge_state_if_changed(&mut knowledge, &faction_storage_obs("fac_traders", "unknown_edge_waystation", kv("ore", 5), true)));
    merge_knowledge_state_if_changed(&mut knowledge, &faction_storage_obs("fac_traders", "alpha_extraction_zone", kv("ore", 5), false));
    assert!(knowledge.faction_storage_by_faction_poi["fac_traders"].contains_key("unknown_edge_waystation"));
    assert!(!knowledge.faction_storage_by_faction_poi["fac_traders"].contains_key("alpha_extraction_zone"));
}

#[tokio::test]
async fn commander_storage_snapshot_seeds_connected_account_id_for_personal_storage() {
    let service = RuntimeService::new();
    let id = service.create_session_with_label(Some("Scout".into())).expect("session");
    let account = seeded_test_account_with_id(Some("player_1".into()), json!({
        "player": {"username": "Scout", "credits": 44},
        "location": {"system_id": "sol", "poi_id": "earth_station", "docked_at": "earth_station"}
    })).await;
    let created = service
        .install_connected_owned_spacemolt_accounts(vec![account], "https://game.spacemolt.com".into())
        .await
        .expect("install accounts");
    assert_eq!(created, 0);
    service.knowledge_state.write().storage_by_player = kv("player_1", kv("poi_station_a", kv("ore", 5)));
    {
        let handle = service.get_session(id).await.expect("session");
        let s = handle.lock().await;
        assert_eq!(s.actor.observed.player.username.as_deref(), Some("Scout"));
        assert_eq!(s.actor.observed.player.id, None);
    }
    let snapshot = service.commander_storage_snapshot().await.expect("storage snapshot");
    let row = snapshot.rows.iter().find(|r| r.source_kind == "personal" && r.item_id == "ore").expect("personal ore row");
    assert_eq!((row.quantity, row.owner_id.as_deref(), row.owner_name.as_str()), (5, Some("player_1"), "Scout"));
}

#[test]
fn execution_state_overlays_matching_player_storage_only() {
    let knowledge = WorldState {
        storage_by_player: HashMap::from([
            ("miner".into(), kv("poi_station_a", kv("ore", 5))),
            ("other".into(), kv("poi_station_b", kv("ore", 99))),
        ]),
        faction_storage_by_faction_poi: kv("miners_guild", kv("poi_station_c", kv("fuel", 7))),
        ..Default::default()
    };
    let live = bot_player(None, Some("miner"), Some("miners_guild"), Some("poi_station_c"), None);
    let composed = execution_state(&knowledge, &live);
    assert_eq!(composed.world.storage["poi_station_a"]["ore"], 5);
    assert!(!composed.world.storage.contains_key("poi_station_c"));
    assert!(!composed.world.storage.contains_key("poi_station_b"));
    assert_eq!(composed.world.faction_storage.as_ref().expect("known faction storage")["fuel"], 7);
}

#[test]
fn execution_state_distinguishes_missing_from_empty_faction_storage() {
    let live = bot_player(None, None, Some("miners_guild"), Some("poi_station_c"), None);
    assert!(execution_state(&WorldState::default(), &live).world.faction_storage.is_none());
    let knowledge = WorldState {
        faction_storage_by_faction_poi: kv("miners_guild", kv("poi_station_c", HashMap::new())),
        ..Default::default()
    };
    assert!(execution_state(&knowledge, &live).world.faction_storage.as_ref().is_some_and(|s| s.is_empty()));
}

#[test]
fn execution_state_checks_all_player_storage_identities() {
    let knowledge = WorldState {
        storage_by_player: kv("Scout", kv("poi_station_a", kv("ore", 5))),
        ..Default::default()
    };
    let live = bot_player(Some("player_1"), Some("Scout"), None, None, None);
    assert_eq!(execution_state(&knowledge, &live).world.storage["poi_station_a"]["ore"], 5);
}

#[test]
fn execution_state_overlays_shared_station_markets() {
    let knowledge = WorldState {
        station_markets: HashMap::from([
            ("poi_station_a".into(), station_snapshot_at(10, 1_000)),
            ("poi_station_b".into(), station_snapshot_at(20, 2_000)),
            ("stale_station".into(), old_station_snapshot(99)),
        ]),
        ..Default::default()
    };
    let markets = &execution_state(&knowledge, &BotState::default()).world.market.station_markets;
    assert_eq!(markets["poi_station_a"].buy_orders["iron"][0].price_each, 10);
    assert_eq!(markets["poi_station_b"].buy_orders["iron"][0].price_each, 20);
    assert_eq!(markets["stale_station"].buy_orders["iron"][0].price_each, 99);
}

#[test]
fn execution_state_overlays_current_station_passengers() {
    let knowledge = WorldState {
        station_passengers: HashMap::from([
            ("poi_station_a".into(), passenger_board("poi_station_a", "Ada")),
            ("poi_station_b".into(), passenger_board("poi_station_b", "Grace")),
        ]),
        ..Default::default()
    };
    let live = BotState {
        passengers: prayer_state::ActorPassengerState {
            aboard_count: Some(1),
            aboard: Arc::new(vec![PassengerView {
                base_fare: 0, berth_class: None, bio: String::new(), citizen_id: "already-aboard".into(),
                class: "economy".into(), connecting: None, destination: String::new(),
                destination_name: String::new(), destination_system: None,
                name: "Already Aboard".into(), speed_bonus: None, ticks_remaining: 0,
            }]),
            ..Default::default()
        },
        ..bot_at(None, Some("poi_station_a"), None)
    };
    let composed = execution_state(&knowledge, &live);
    assert_eq!(composed.bot.passengers.aboard_count, Some(1));
    assert_eq!(composed.bot.passengers.aboard[0].name, "Already Aboard");
    assert_eq!(composed.world.station_passengers.station, "poi_station_a");
    assert_eq!(composed.world.station_passengers.waiting_count, Some(1));
    assert_eq!(composed.world.station_passengers.waiting[0].name, "Ada");
}

#[test]
fn execution_state_rebuilds_market_and_salvage_from_knowledge() {
    let lootable = loot("wreck_a", "poi_station_a");
    let knowledge = WorldState {
        shipyard_listing_ids: vec!["ship_listing_a".into()],
        station_markets: kv("poi_station_a", station_snapshot_at(10, 1_000)),
        salvage_by_poi: kv("poi_station_a", salvage_snapshot(lootable.clone(), 1_000)),
        ..Default::default()
    };
    let metadata = WorldRuntimeMetadata { wrecks_fetched_at_by_poi: kv("poi_station_a", Instant::now()), ..Default::default() };
    let composed = execution_state_with_metadata(&knowledge, &metadata, &bot_at(None, Some("poi_station_a"), Some("docked")));
    assert_eq!(composed.world.market.shipyard_listings, vec!["ship_listing_a".to_string()]);
    assert!(!composed.world.market.station_markets.contains_key("session_station"));
    assert_eq!(composed.world.market.buy_orders["iron"][0].price_each, 10);
    assert_eq!(composed.world.salvage.visible_lootables, vec![lootable]);
}

#[test]
fn execution_state_drops_stale_salvage_after_ttl() {
    let knowledge = WorldState {
        salvage_by_poi: kv("poi_station_a", salvage_snapshot(loot("wreck_a", "poi_station_a"), 1_000)),
        ..Default::default()
    };
    let metadata = WorldRuntimeMetadata {
        wrecks_fetched_at_by_poi: kv("poi_station_a", Instant::now() - WRECKS_REFRESH_TTL - Duration::from_secs(1)),
        ..Default::default()
    };
    let salvage = &execution_state_with_metadata(&knowledge, &metadata, &bot_at(None, Some("poi_station_a"), None)).world.salvage;
    assert!(salvage.visible_lootables.is_empty());
    assert!(salvage.lootables_by_poi.is_empty());
    assert!(salvage.last_seen_poi.is_none());
    assert!(salvage.observed_at_unix.is_none());
}

#[test]
fn execution_state_uses_remembered_current_station_books() {
    let knowledge = WorldState { station_markets: kv("poi_station_a", old_station_snapshot(99)), ..Default::default() };
    let market = &execution_state(&knowledge, &bot_at(None, Some("poi_station_a"), Some("docked"))).world.market;
    assert_eq!(market.station_markets["poi_station_a"].buy_orders["iron"][0].price_each, 99);
    assert_eq!(market.buy_orders["iron"][0].price_each, 99);
}

#[test]
fn bot_state_cannot_retain_shared_market_and_salvage() {
    let mut session = SessionHandle::new("test".into());
    let knowledge = WorldState {
        shipyard_listing_ids: vec!["ship_listing_a".into()],
        station_markets: kv("poi_station_a", station_snapshot_at(10, 1_000)),
        salvage_by_poi: kv("poi_station_a", salvage_snapshot(loot("wreck_a", "poi_station_a"), 1_000)),
        ..Default::default()
    };
    apply_live_state(&mut session, bot_at(None, Some("poi_station_a"), Some("docked")), &knowledge);
    let retained = serde_json::to_value(&session.actor.observed).expect("serialize actor");
    for forbidden in [
        "market", "salvage", "galaxy", "storage", "faction_storage",
        "faction_garage", "wildlife_by_poi", "system_agents", "managed_players",
    ] {
        assert!(retained.get(forbidden).is_none(), "actor retained {forbidden}");
    }
    let metadata = WorldRuntimeMetadata { wrecks_fetched_at_by_poi: kv("poi_station_a", Instant::now()), ..Default::default() };
    let projected = execution_state_with_metadata(&knowledge, &metadata, session.actor.observed.as_ref());
    assert_eq!(projected.world.market.buy_orders["iron"][0].price_each, 10);
    assert_eq!(projected.world.salvage.visible_lootables[0].id, "wreck_a");
}

#[test]
fn actor_snapshot_is_at_least_half_smaller_than_shared_world_input() {
    let world = WorldState {
        station_markets: (0..100).map(|i| (format!("station-{i}"), station_snapshot_at(i + 1, 1_000 + i))).collect(),
        wildlife_by_poi: (0..100).map(|i| (format!("poi-{i}"), prayer_state::WildlifePoiSnapshotData::default())).collect(),
        managed_players: (0..100).map(|i| format!("bot-{i}")).collect(),
        ..Default::default()
    };
    let input_bytes = serde_json::to_vec(&world).expect("input json").len();
    let mut session = SessionHandle::new("memory-gate".into());
    apply_live_state(&mut session, BotState::default(), &world);
    let actor_bytes = serde_json::to_vec(&session.actor.observed).expect("actor json").len();
    assert!(actor_bytes.saturating_mul(2) <= input_bytes, "actor={actor_bytes} input={input_bytes}");
}

#[test]
#[ignore = "memory scaling benchmark; run explicitly with --ignored --nocapture"]
fn benchmark_shared_world_at_1_10_50_100_sessions() {
    let knowledge = WorldState {
        station_markets: (0..500).map(|i| (format!("station-{i}"), station_snapshot_at(i + 1, 10_000 + i))).collect(),
        ..Default::default()
    };
    let shared_bytes = serde_json::to_vec(&knowledge.station_markets).expect("knowledge json").len();
    for count in [1usize, 10, 50, 100] {
        let started = Instant::now();
        let mut sessions = Vec::with_capacity(count);
        for i in 0..count {
            let mut session = SessionHandle::new(format!("bot-{i}"));
            let mut live = bot_at(Some("system-0"), Some(&format!("station-{}", i % 500)), Some("docked"));
            live.player.id = Some(format!("player-{i}"));
            live.player.username = Some(format!("bot-{i}"));
            apply_live_state(&mut session, live, &knowledge);
            sessions.push(session);
        }
        let actor_bytes: usize = sessions.iter().map(|s| serde_json::to_vec(&s.actor.observed).expect("actor json").len()).sum();
        let projection_started = Instant::now();
        for session in &sessions {
            let world = world_read_state(&knowledge, &session.actor.observed);
            std::hint::black_box(map_commander_session_state(&session.actor.observed, &world).expect("commander projection"));
        }
        eprintln!(
            "sessions={count} shared_bytes={shared_bytes} actor_bytes={actor_bytes} build_ms={} projection_ms={}",
            started.elapsed().as_millis(), projection_started.elapsed().as_millis(),
        );
    }
}

#[test]
fn apply_live_state_does_not_retain_shared_storage() {
    let mut session = SessionHandle::new("test".into());
    let knowledge = WorldState::default();
    for _ in 0..3 {
        apply_live_state(&mut session, BotState::default(), &knowledge);
        assert!(serde_json::to_value(&session.actor.observed).unwrap().get("storage").is_none());
    }
}

#[test]
fn partial_side_fetch_does_not_clear_core_status() {
    let mut session = SessionHandle::new("test".into());
    let knowledge = WorldState::default();
    apply_live_state(&mut session, BotState {
        fuel_pct: 95, fuel: 95, max_fuel: 100, cargo_pct: 10, cargo_used: 7, cargo_capacity: 70,
        cargo: Arc::new(kv("ore", 7)),
        player: V2GameStatePlayer { username: Some("Pike Market Bot 25".into()), id: Some("player_25".into()), credits: Some(42_000), ..Default::default() },
        ship: prayer_runtime::engine::ShipState { id: Some("ship_25".into()), class_id: Some("hauler".into()), ..Default::default() },
        installed_modules: Arc::new(vec!["cargo_rack".into()]),
        ..bot_at(Some("dheneb"), Some("station_a"), Some("docked"))
    }, &knowledge);
    apply_live_state_inner(&mut session, BotState {
        passengers: prayer_state::ActorPassengerState::from(&passenger_board("station_a", "Ada")),
        ..Default::default()
    }, &knowledge, false, false, false, true, true);
    let obs = &session.actor.observed;
    assert_eq!(obs.location.system_id.as_deref(), Some("dheneb"));
    assert_eq!(obs.location.poi_id.as_deref(), Some("station_a"));
    assert!(obs.location.docked_at.is_some());
    assert_eq!((obs.fuel, obs.max_fuel, obs.cargo_used, obs.cargo_capacity, obs.cargo["ore"]), (95, 100, 7, 70, 7));
    assert_eq!((obs.player.credits, obs.ship.id.as_deref()), (Some(42_000), Some("ship_25")));
    assert_eq!(obs.installed_modules.as_ref(), &vec!["cargo_rack".to_string()]);
    assert_eq!(obs.location.system_id.as_deref(), Some("dheneb"));
}

#[test]
fn apply_live_state_carries_station_mission_board_forward() {
    let mut session = SessionHandle::new("test".into());
    let knowledge = WorldState::default();
    apply_live_state(&mut session, BotState {
        missions: Arc::new(MissionData {
            available: vec!["mission_1".into()],
            available_details: vec![serde_json::from_value(json!({
                "mission_id": "mission_1", "title": "First Haul", "description": "",
                "difficulty": 1, "expires_in_ticks": 100, "type": "delivery", "rewards": {"credits": 0}
            })).expect("mission fixture")],
            ..Default::default()
        }),
        ..bot_at(None, Some("poi_station_a"), Some("docked"))
    }, &knowledge);

    apply_live_state(&mut session, bot_at(None, Some("poi_station_a"), Some("docked")), &knowledge);
    assert_eq!(session.actor.observed.missions.available, vec!["mission_1".to_string()]);
    assert_eq!(session.actor.observed.missions.available_details[0].title, "First Haul");
    assert_eq!(session.actor.observed.missions.available.len(), 1);

    apply_live_state(&mut session, bot_at(None, Some("poi_station_b"), Some("docked")), &knowledge);
    assert!(session.actor.observed.missions.available.is_empty());
    assert!(session.actor.observed.missions.available_details.is_empty());
}

#[test]
fn apply_live_state_carries_owned_ship_details_forward() {
    let mut session = SessionHandle::new("test".into());
    let knowledge = WorldState::default();
    let ship_info = |id: &str, class_id: &str, loc: &str, is_active: bool| -> OwnedShipInfo {
        serde_json::from_value(json!({"ship_id": id, "class_id": class_id, "location": loc, "is_active": is_active}))
            .expect("owned ship info")
    };
    apply_live_state(&mut session, BotState {
        owned_ship_details: Arc::new(vec![
            ship_info("ship_1", "viper", "Active ship", true),
            ship_info("ship_2", "prayer", "Stored at Station", false),
        ]),
        ..Default::default()
    }, &knowledge);
    apply_live_state(&mut session, BotState {
        ship: prayer_runtime::engine::ShipState { id: Some("ship_2".into()), ..Default::default() },
        ..Default::default()
    }, &knowledge);
    let obs = &session.actor.observed;
    assert_eq!(obs.owned_ship_ids().collect::<Vec<_>>(), vec!["ship_2", "ship_1"]);
    assert_eq!(obs.owned_ship_details[0].class_id, "prayer");
    assert!(obs.owned_ship_details[0].is_active);
    assert!(!obs.owned_ship_details[1].is_active);
    assert_eq!(obs.owned_ship_details.len(), 2);
}

#[test]
fn owned_ships_refresh_initially_and_when_dock_changes() {
    assert!(should_refresh_owned_ships(false, false, None, None));
    assert!(should_refresh_owned_ships(true, false, None, None));
    assert!(should_refresh_owned_ships(true, true, None, Some("base_a")));
    assert!(should_refresh_owned_ships(true, true, Some("base_a"), Some("base_b")));
    assert!(!should_refresh_owned_ships(true, true, Some("base_a"), Some("base_a")));
    assert!(!should_refresh_owned_ships(true, true, Some("base_a"), None));
}

#[tokio::test]
async fn state_snapshot_omits_shared_market_memory() {
    let service = RuntimeService::default();
    let id = service.create_session();
    {
        let handle = service.get_session(id).await.expect("session");
        let mut s = handle.lock().await;
        apply_live_state(&mut s, bot_at(Some("sol"), Some("poi_station_a"), Some("docked")), &WorldState::default());
        s.touch_state();
    }
    service.knowledge_state.write().station_markets.insert("poi_station_a".into(), station_snapshot_at(10, 2_000));
    let world = service.commander_state_snapshot().await.expect("snapshot").world.expect("world");
    assert!(serde_json::to_value(&world.galaxy).expect("serialize galaxy").get("market").is_none());
}

#[tokio::test]
async fn commander_state_snapshot_omits_only_sessions_without_required_position() {
    let service = RuntimeService::default();
    let valid_id = service.create_session_with_label(Some("Valid".into())).expect("valid");
    let invalid_id = service.create_session_with_label(Some("Invalid".into())).expect("invalid");
    for (sid, state) in [
        (valid_id, bot_at(Some("sol"), Some("earth_station"), Some("docked"))),
        (invalid_id, BotState::default()),
    ] {
        let handle = service.get_session(sid).await.expect("session");
        let mut s = handle.lock().await;
        apply_live_state(&mut s, state, &WorldState::default());
        s.touch_state();
    }
    let response = service.commander_state_snapshot().await.expect("snapshot");
    assert!(response.sessions.iter().find(|s| s.player_name == "Valid").expect("valid").state.is_some());
    assert!(response.sessions.iter().find(|s| s.player_name == "Invalid").expect("invalid").state.is_none());
    assert!(response.world.is_some());
}

#[tokio::test]
async fn commander_session_delta_uses_global_sequence_and_emits_tombstones() {
    let service = RuntimeService::default();
    let gideon = service.create_session_with_label(Some("Gideon".into())).expect("Gideon");
    let mara = service.create_session_with_label(Some("Mara".into())).expect("Mara");
    let baseline = service.commander_session_state_delta(0).await.expect("baseline");
    let baseline_version = baseline["stateVersion"].as_u64().expect("version");
    assert_eq!(baseline["sessions"].as_array().expect("sessions").len(), 2);

    service.get_session(gideon).await.expect("session").lock().await.touch_state();
    service.note_session_changed(gideon);
    let delta = service.commander_session_state_delta(baseline_version).await.expect("delta");
    let sessions = delta["sessions"].as_array().expect("sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["playerName"], "Gideon");

    let before_remove = delta["stateVersion"].as_u64().expect("version");
    service.sessions.write().remove(&mara);
    service.note_session_removed(mara, "Mara".into());
    let removal = service.commander_session_state_delta(before_remove).await.expect("removal");
    assert_eq!(removal["removedSessionHandles"], json!(["Mara"]));
}

#[tokio::test]
async fn one_session_delta_scales_with_changed_session_not_fleet() {
    let service = RuntimeService::default();
    let ids: Vec<_> = (0..50)
        .map(|i| service.create_session_with_label(Some(format!("Fleet {i:02}"))).expect("session"))
        .collect();
    let baseline = service.commander_session_state_delta(0).await.expect("baseline");
    let baseline_version = baseline["stateVersion"].as_u64().expect("version");
    let baseline_bytes = serde_json::to_vec(&baseline).expect("baseline bytes").len();

    let changed_id = ids[17];
    {
        let handle = service.get_session(changed_id).await.expect("session");
        let mut s = handle.lock().await;
        s.push_status("changed session only");
        s.touch_state();
    }
    service.note_session_changed(changed_id);
    let delta_started = Instant::now();
    let delta = service.commander_session_state_delta(baseline_version).await.expect("delta");
    let delta_ms = delta_started.elapsed().as_millis();
    let delta_bytes = serde_json::to_vec(&delta).expect("delta bytes").len();
    assert_eq!(delta["sessions"].as_array().expect("sessions").len(), 1);
    assert!(delta.get("world").is_none());
    assert!(delta.get("social").is_none());
    assert!(delta_bytes < baseline_bytes / 10);
    assert!(delta_bytes < 500_000);
    assert!(delta_ms < 250, "delta composition took {delta_ms}ms");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commander_knowledge_projection_does_not_reenter_knowledge_lock() {
    let service = Arc::new(RuntimeService::default());
    let s1 = Arc::clone(&service);
    let reader = tokio::spawn(async move {
        for _ in 0..10 {
            s1.commander_knowledge_snapshot().await.expect("knowledge snapshot");
            tokio::task::yield_now().await;
        }
    });
    let s2 = Arc::clone(&service);
    let writer = tokio::spawn(async move {
        for _ in 0..10 {
            let next = s2.knowledge_state.read().knowledge_version.saturating_add(1);
            s2.knowledge_state.write().knowledge_version = next;
            tokio::task::yield_now().await;
        }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        reader.await.expect("reader task");
        writer.await.expect("writer task");
    }).await.expect("knowledge projection deadlocked");
}

#[tokio::test]
async fn state_snapshot_serializes_shared_facility_catalog() {
    let service = RuntimeService::default();
    let id = service.create_session();
    {
        let handle = service.get_session(id).await.expect("session");
        let mut s = handle.lock().await;
        apply_live_state(&mut s, bot_at(Some("sol"), Some("poi_station_a"), Some("docked")), &WorldState::default());
        s.touch_state();
    }
    service.knowledge_state.write().catalog = Arc::new(CatalogData {
        facilities: kv("faction_workshop", FacilityDefinition {
            category: "faction".into(), level: 1, ..test_facility("faction_workshop", "Faction Workshop")
        }),
        ..Default::default()
    });
    let world = service.commander_state_snapshot().await.expect("snapshot").world.expect("world");
    let workshop = world.galaxy.catalog.facilities_by_id.get("faction_workshop").expect("facility catalog entry");
    assert_eq!((workshop.name.as_str(), workshop.id.as_str(), workshop.level), ("Faction Workshop", "faction_workshop", 1));
}

async fn submit_go_action(service: &RuntimeService, id: Uuid, target: &str) {
    let run = prayer_actions::RunId(format!("test-go-{target}-{}", Uuid::new_v4()));
    let claim = service.try_acquire_action_lane(id, run.clone()).await.expect("acquire action lane");
    service.submit_action_batch(id, &claim, crate::action_envelopes(&run, vec![prayer_actions::Action::Go {
        destination: prayer_actions::GoTarget::Identifier(target.into()),
    }])).await.expect("submit go action");
}

#[tokio::test]
async fn script_runner_registry_rejects_duplicate_execute() {
    let service = RuntimeService::new();
    let id = service.create_session();
    submit_go_action(&service, id, "alpha").await;
    let run_guard = service.begin_script_run(id, "startup restore").await.expect("begin runner");
    let err = service.execute_registered_script_run(id, "api execute", true).await.expect_err("duplicate execute should fail");
    assert!(matches!(err, crate::SdkError::BadRequest(_)));
    assert!(err.to_string().contains("startup restore"));
    drop(run_guard);
    drop(service.begin_script_run(id, "api execute").await.expect("runner can be reacquired after finish"));
}

#[tokio::test]
async fn action_runner_registry_reuses_an_active_action_runner() {
    let service = Arc::new(RuntimeService::new());
    let id = service.create_session();
    let run_guard = service.begin_script_run(id, "sdk action run").await.expect("begin action runner");
    service.ensure_action_runner(id, "sdk action run").await.expect("active action runner should be reusable");
    assert!(service.script_run_info(id).await.is_some());
    drop(run_guard);
}

#[tokio::test]
async fn script_runner_guard_releases_on_drop() {
    let service = RuntimeService::new();
    let id = service.create_session();
    let run_guard = service.begin_script_run(id, "api execute").await.expect("begin runner");
    assert!(service.script_run_info(id).await.is_some());
    drop(run_guard);
    assert!(service.script_run_info(id).await.is_none());
}

#[tokio::test]
async fn engine_snapshot_reports_active_script_runner() {
    let service = RuntimeService::new();
    let id = service.create_session();
    let run_guard = service.begin_script_run(id, "startup restore").await.expect("begin runner");
    let snapshot = service.engine_snapshot_response(id).await.expect("engine snapshot");
    assert!(snapshot.script_running);
    assert_eq!(snapshot.script_runner.expect("runner info").origin, "startup restore");
    drop(run_guard);
}

#[tokio::test]
async fn engine_snapshot_does_not_report_checkpoint_as_running_without_runner() {
    let service = RuntimeService::new();
    let id = service.create_session();
    submit_go_action(&service, id, "alpha").await;
    service.get_session(id).await.expect("session").lock().await
        .engine.decide_next(prayer_runtime::read_context::ExecutionReadContext::default()).expect("decide next").expect("command");
    let snapshot = service.engine_snapshot_response(id).await.expect("engine snapshot");
    assert!(!snapshot.script_running);
    assert!(snapshot.script_runner.is_none());
}

#[tokio::test]
async fn disconnected_restored_sessions_are_preserved() {
    let service = RuntimeService::new();
    let connected = service.create_session_with_label(Some("Connected".into())).expect("connected");
    let disconnected = service.create_session_with_label(Some("Ghost".into())).expect("disconnected");
    attach_account(&service, connected, test_account("Connected")).await;
    assert!(service.sessions.read().contains_key(&disconnected));
    assert!(service.get_session(connected).await.is_ok());
    assert!(service.get_session(disconnected).await.is_ok());
    assert!(service.session_labels.read().contains_key("Ghost"));
}

#[tokio::test]
async fn create_and_list_sessions() {
    let service = RuntimeService::new();
    let (id1, id2) = (service.create_session(), service.create_session());
    let ids: Vec<_> = service.list_sessions().await.into_iter().map(|s| s.id).collect();
    assert!(ids.contains(&id1.to_string()));
    assert!(ids.contains(&id2.to_string()));
}

#[tokio::test]
async fn session_summary_returns_not_found_for_unknown_id() {
    let service = RuntimeService::new();
    let err = service.session_summary(&Uuid::new_v4().to_string()).await.expect_err("expected not found");
    assert!(matches!(err, crate::SdkError::SessionNotFound));
}

#[tokio::test]
async fn halt_clears_execution_without_latching_the_scheduler() {
    let service = RuntimeService::new();
    let id = service.create_session();
    submit_go_action(&service, id, "alpha").await;
    service.halt(id, None).await.expect("halt");
    assert!(!service.snapshot(id).await.expect("snapshot").is_halted);
    let scheduler = service.scheduler_snapshot(id).await.expect("scheduler snapshot");
    assert!(scheduler.claim.is_none() && scheduler.running.is_none() && scheduler.pending.is_empty());
    submit_go_action(&service, id, "beta").await;
    assert!(!service.snapshot(id).await.expect("replacement snapshot").is_halted);
}

#[tokio::test]
async fn checkpoint_restore_preserves_explicit_poi() {
    let service = RuntimeService::new();
    let (id, id2) = (service.create_session(), service.create_session());
    for (sid, sys) in [(id, "alpha"), (id2, "beta")] {
        let mut live = bot_at(Some(sys), None, None);
        live.fuel_pct = 100;
        let handle = service.get_session(sid).await.expect("session");
        apply_live_state(&mut *handle.lock().await, live, &WorldState::default());
    }
    submit_go_action(&service, id, "alpha").await;
    let cp = service.execution_checkpoint(id).await.expect("checkpoint");
    service.restore_execution_checkpoint(id2, cp).await.expect("restore");
    let handle = service.get_session(id2).await.expect("session");
    let mut s = handle.lock().await;
    let bot = Arc::clone(&s.actor.observed);
    let world = world_read_state(&WorldState::default(), &bot);
    let runtime = prayer_runtime::read_context::ExecutionRuntimeState::default();
    let cmd = s.engine.decide_next(prayer_runtime::read_context::ExecutionReadContext { bot: &bot, world: &world, runtime: &runtime })
        .expect("decide").expect("cmd");
    assert_eq!(cmd.args_as_strings(), vec!["alpha".to_string()]);
}

#[tokio::test]
async fn drain_events_clears_after_first_call() {
    let service = RuntimeService::new();
    let id = service.create_session();
    submit_go_action(&service, id, "alpha").await;
    service.get_session(id).await.expect("session").lock().await
        .engine.decide_next(prayer_runtime::read_context::ExecutionReadContext::default()).expect("decide");
    assert!(!service.drain_events(id).await.expect("drain").is_empty());
    assert!(service.drain_events(id).await.expect("drain 2").is_empty());
}

#[tokio::test]
async fn delayed_wallet_lean_response_and_newer_mutation_win() {
    let (account, socket) = seeded_test_account_with_socket(
        None, json!({"player": {"id": "p", "username": "Scout", "credits": 44}}),
    ).await;
    let query = tokio::spawn(account.refresh_cargo());
    let req = socket.wait_for_action("get_cargo").await;
    socket.send_ok(req.request_id, json!({"items": [], "credits": 31}));
    query.await.unwrap().unwrap();
    assert_eq!(account.credits(), Some(31));
    assert_eq!(account.player().unwrap().username.as_deref(), Some("Scout"));

    account.observe_exchange_fill(15);
    let reader = account.clone();
    let pending = tokio::spawn(async move { reader.reconcile_wallet().await });
    let req = socket.wait_for_action("get_player").await;
    socket.send_action_result(None, json!({"command": "buy", "tick": 17, "result": {"credits": 24, "details": {"credits": 777, "total_cost": 7}}}));
    socket.send_ok(req.request_id, json!({"player": {"id": "p", "credits": 56}}));
    pending.await.unwrap().unwrap();
    assert_eq!(account.credits(), Some(24));
    assert_eq!(account.player().unwrap().username.as_deref(), Some("Scout"));
    account.observe_exchange_fill(15);
    account.reconcile_wallet().await.unwrap();
    assert_eq!(socket.action_count("get_player"), 1);
}

#[tokio::test]
async fn delayed_wallet_refresh_projects_late_payment() {
    let service = Arc::new(RuntimeService::new());
    let id = service.create_session();
    let (account, socket) = seeded_test_account_with_socket(None, json!({
        "player": {"id": "p", "username": "Scout", "credits": 44}, "location": {"system_id": "sol"}
    })).await;
    attach_account(&service, id, account).await;
    service.refresh_state(id).await.unwrap();
    let session = service.get_session(id).await.unwrap();
    assert_eq!(session.lock().await.actor.observed.player.credits, Some(44));
    socket.send_frame("exchange_fill", None, json!({"total": 45}));
    let host = Arc::clone(&service);
    let pending = tokio::spawn(async move { host.refresh_state(id).await });
    let query = socket.wait_for_action("get_player").await;
    socket.send_ok(query.request_id, json!({"player": {"id": "p", "username": "Scout", "credits": 89}}));
    pending.await.unwrap().unwrap();
    assert_eq!(session.lock().await.actor.observed.player.credits, Some(89));
}
