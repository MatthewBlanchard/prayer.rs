use serde_json::{json, Map, Value};

fn json_ref(schema: &str) -> Value {
    json!({"content": {"application/json": {"schema": {"$ref": format!("#/components/schemas/{schema}")}}}})
}

fn resp(description: &str, schema: &str) -> Value {
    let mut v = json_ref(schema);
    v["description"] = json!(description);
    v
}

fn req_body(schema: &str, required: bool) -> Value {
    let mut v = json_ref(schema);
    v["required"] = json!(required);
    v
}

pub fn openapi_v1() -> Value {
    let errors: Map<String, Value> = [
        ("400", "Invalid request"), ("401", "Unauthorized"), ("404", "Resource not found"),
        ("409", "Conflict"), ("422", "Validation failed"), ("503", "Temporarily unavailable"),
    ].into_iter().map(|(c, d)| (c.into(), resp(d, "ErrorEnvelope"))).collect();

    let get_op = |id: &str, summary: &str, out: &str| json!({
        "operationId": id, "summary": summary, "responses": {"200": resp("Success", out)}
    });
    let post_op = |id: &str, summary: &str, req: &str, out: &str, extra_err: &[(&str, &str)]| {
        let mut r = errors.clone();
        for &(c, d) in extra_err { r.insert(c.into(), resp(d, "ErrorEnvelope")); }
        r.insert("200".into(), resp("Success", out));
        json!({"operationId": id, "summary": summary, "parameters": [], "requestBody": req_body(req, true), "responses": r})
    };

    let state_params: Vec<Value> = [
        ("fleet_version", "integer"), ("world_version", "integer"), ("map_version", "integer"),
        ("resources_version", "integer"), ("wildlife_version", "integer"), ("markets_version", "integer"),
        ("storage_version", "integer"), ("facilities_version", "integer"), ("observations_version", "integer"),
        ("communications_version", "integer"), ("factions_version", "integer"), ("catalog_version", "string"),
        ("fleet_delta", "boolean"), ("chat_delta", "boolean"), ("map_delta", "boolean"),
    ].into_iter().map(|(n, t)| json!({"name": n, "in": "query", "schema": {"type": t}})).collect();

    let mut fresh = get_op("getFreshState", "Publish an idle account status by exact bot ID", "FreshState");
    for (c, d) in [("409", "Bot busy or changed during read"), ("429", "Refresh limited"),
                   ("503", "Refresh unavailable"), ("504", "Refresh timed out")] {
        fresh["responses"][c] = json!({"description": d});
    }
    let mut start_run_resps = errors.clone();
    start_run_resps.insert("202".into(), resp("Accepted", "ActionRunResponse"));

    let mut paths: Map<String, Value> = [
        ("/api/v1/meta", json!({"get": get_op("getMeta", "Read API capabilities", "Meta")})),
        ("/api/v1/state", json!({"get": {
            "operationId": "getState",
            "summary": "Read conditionally versioned fleet, world, and catalog state",
            "parameters": state_params,
            "responses": {"200": resp("Success", "StateResponse")},
        }})),
        ("/api/v1/markets/feed", json!({"post": post_op("marketFeed", "Follow public order books for a docked bot", "MarketFeedRequest", "MarketFeed", &[])})),
        ("/api/v1/freight/page", json!({"post": post_op("freightPage", "Read galaxy freight by age, oldest first", "FreightPageRequest", "ShippingListResponse", &[])})),
        ("/api/v1/passengers/board", json!({"post": post_op("passengerBoard", "Read passenger demand at a charted station", "PassengerBoardRequest", "StationPassengersResponse", &[])})),
        ("/api/v1/markets/book", json!({"post": post_op(
            "getWatchedMarketBook", "Read one item from an idle subscribed owner",
            "MarketBookRequest", "WatchedMarketBook",
            &[("429", "Upstream rate limit"), ("502", "Invalid item book")],
        )})),
        ("/api/v1/routes", json!({"post": post_op("selectRoutes", "Select authoritative cached galaxy routes", "RouteBatchRequest", "RouteBatchResponse", &[])})),
        ("/api/v1/routes/fuel", json!({"post": post_op("quoteFuelRoutes", "Quote approach and loaded fuel stops for one pilot", "FuelQuoteRequest", "FuelQuoteList", &[])})),
        ("/api/v1/fleet/fuel", json!({"get": get_op("getFleetFuel", "Read cached fleet fuel levels", "FleetFuelReadings")})),
        ("/api/v1/bots", json!({"get": get_op("listBots", "List bots", "BotList")})),
        ("/api/v1/bots/register", json!({"post": post_op("registerBot", "Register a new SpaceMolt bot", "RegisterBotRequest", "RegisterBotResponse", &[])})),
        ("/api/v1/bots/{botId}", json!({"get": get_op("getBot", "Resolve a bot", "BotSummary")})),
        ("/api/v1/bots/{botId}/fresh-state", json!({"get": fresh})),
        ("/api/v1/bots/{botId}/queue", json!({"get": get_op("getBotQueue", "Read bot queue", "QueueResponse")})),
        ("/api/v1/bots/{botId}/queue/normal", json!({"get": get_op("getBotNormalQueue", "Read the bot normal queue", "QueueLane")})),
        ("/api/v1/bots/{botId}/halt", json!({"post": {
            "operationId": "haltBot", "summary": "Halt bot execution",
            "requestBody": req_body("CancelRequest", false),
            "responses": {"204": {"description": "Halted"}},
        }})),
        ("/api/v1/bots/{botId}/action-runs", json!({"post": {
            "operationId": "startActionRun", "summary": "Submit typed action run",
            "requestBody": req_body("ActionRunRequest", true),
            "responses": start_run_resps,
        }})),
        ("/api/v1/bots/{botId}/action-runs/{runId}", json!({"get": get_op("getActionRun", "Read typed action run", "ActionRunResponse")})),
        ("/api/v1/bots/{botId}/action-runs/{runId}/cancel", json!({"post": {
            "operationId": "cancelActionRun", "summary": "Cancel typed action run",
            "requestBody": req_body("CancelRequest", false),
            "responses": {"200": resp("Success", "ActionRunResponse")},
        }})),
    ].into_iter().map(|(k, v)| (k.into(), v)).collect();

    for (path, item) in &mut paths {
        let params: Vec<Value> = path.split('{').skip(1)
            .filter_map(|p| p.split_once('}').map(|(n, _)| n))
            .map(|n| json!({"name": n, "in": "path", "required": true, "schema": {"type": "string"}}))
            .collect();
        if !params.is_empty() {
            item.as_object_mut().expect("path item object").insert("parameters".into(), Value::Array(params));
        }
    }

    json!({
        "openapi": "3.1.0",
        "info": {"title": "Prayer Bot API", "version": "1.0.0"},
        "servers": [{"url": "http://127.0.0.1:7777"}],
        "paths": paths,
        "components": {"securitySchemes": {"bearerAuth": {"type": "http", "scheme": "bearer"}}, "schemas": schemas()}
    })
}

fn schemas() -> Value {
    use crate::contracts::*;
    use std::collections::HashMap;
    let mut map = Map::new();
    macro_rules! add { ($($ty:ty => $name:literal),* $(,)?) => { $(insert_schema::<$ty>(&mut map, $name);)* }; }
    add!(
        prayer_state::BotState => "BotState",
        V1MetaResponse => "Meta",
        prayer_sdk::MarketFeedRequest => "MarketFeedRequest",
        prayer_sdk::MarketFeed => "MarketFeed",
        prayer_sdk::FreightPageRequest => "FreightPageRequest",
        prayer_sdk::ShippingListResponse => "ShippingListResponse",
        prayer_sdk::PassengerBoardRequest => "PassengerBoardRequest",
        prayer_sdk::StationPassengersResponse => "StationPassengersResponse",
        prayer_sdk::MarketBookRequest => "MarketBookRequest",
        prayer_sdk::WatchedMarketBook => "WatchedMarketBook",
        prayer_sdk::fuel_routes::FuelQuoteRequest => "FuelQuoteRequest",
        Vec<Option<prayer_sdk::fuel_routes::FuelQuote>> => "FuelQuoteList",
        Vec<prayer_state::FleetFuelReading> => "FleetFuelReadings",
        RouteBatchRequest => "RouteBatchRequest",
        RouteBatchResponse => "RouteBatchResponse",
        prayer_sdk::FreshState => "FreshState",
        V1BotSummary => "BotSummary",
        Vec<V1BotSummary> => "BotList",
        RegisterBotRequest => "RegisterBotRequest",
        RegisterBotResponse => "RegisterBotResponse",
        V1CancelRequest => "CancelRequest",
        V1ErrorEnvelope => "ErrorEnvelope",
        V1ActionRunRequest => "ActionRunRequest",
        V1ActionRunResponse => "ActionRunResponse",
        V1QueueResponse => "QueueResponse",
        prayer_sdk::QueueLaneSnapshot => "QueueLane",
        crate::v1::V1StateResponse => "StateResponse",
        HashMap<String, prayer_state::StationMarketData> => "StationMarkets",
        HashMap<String, HashMap<String, HashMap<String, i64>>> => "StorageByOwner",
    );
    Value::Object(map)
}

fn insert_schema<T: schemars::JsonSchema>(schemas: &mut Map<String, Value>, public_name: &str) {
    let root = schemars::schema_for!(T);
    let mut schema = serde_json::to_value(root.schema).expect("serialize DTO schema");
    rewrite_definition_refs(&mut schema);
    schemas.insert(public_name.to_owned(), schema);
    for (name, def) in root.definitions {
        let mut def = serde_json::to_value(def).expect("serialize DTO definition");
        rewrite_definition_refs(&mut def);
        schemas.insert(public_schema_name(&name).to_owned(), def);
    }
}

fn rewrite_definition_refs(value: &mut Value) {
    match value {
        Value::Object(obj) => {
            if let Some(Value::String(r)) = obj.get_mut("$ref") {
                if let Some(name) = r.strip_prefix("#/definitions/") {
                    *r = format!("#/components/schemas/{}", public_schema_name(name));
                }
            }
            obj.values_mut().for_each(rewrite_definition_refs);
        }
        Value::Array(arr) => arr.iter_mut().for_each(rewrite_definition_refs),
        _ => {}
    }
}

fn public_schema_name(name: &str) -> &str {
    match name {
        "FleetActiveRoute" => "ActiveRoute",
        "OwnedShipInfo" => "OwnedShipDetail",
        "RuntimeGalaxyCatalogDto" => "GalaxyCatalog",
        "RuntimeGalaxyMapSnapshotDto" => "GalaxyMap",
        "RuntimeGalaxyResourcesDto" => "GalaxyResources",
        "RuntimeGalaxyWildlifeDto" => "GalaxyWildlife",
        "V1StateVersions" => "StateVersions",
        "V1StationMarketDelta" => "StationMarketDelta",
        "V1WorldState" => "WorldState",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit_refs(value: &Value, refs: &mut Vec<String>) {
        match value {
            Value::Object(obj) => {
                if let Some(Value::String(r)) = obj.get("$ref") { refs.push(r.clone()); }
                obj.values().for_each(|c| visit_refs(c, refs));
            }
            Value::Array(arr) => arr.iter().for_each(|c| visit_refs(c, refs)),
            _ => {}
        }
    }

    #[test]
    fn every_component_reference_resolves_and_structured_schemas_are_typed() {
        let doc = openapi_v1();
        let schemas = doc["components"]["schemas"].as_object().unwrap();
        let mut refs = Vec::new();
        visit_refs(&doc["paths"], &mut refs);
        visit_refs(&doc["components"], &mut refs);
        for r in refs {
            let name = r.strip_prefix("#/components/schemas/").unwrap_or_else(|| panic!("non-component ref: {r}"));
            assert!(schemas.contains_key(name), "missing schema component {name}");
        }
        for (name, schema) in schemas {
            let untyped = schema == &json!({})
                || (schema.get("type") == Some(&json!("object"))
                    && schema.get("properties").is_none()
                    && schema.get("additionalProperties").is_none());
            assert!(!untyped, "structured public schema {name} is an untyped object");
        }
    }

    #[test]
    fn schema_is_openapi_31_and_covers_every_v1_route() {
        let s = openapi_v1();
        assert_eq!(s["openapi"], "3.1.0");
        assert_eq!(s["paths"].as_object().unwrap().len(), 19);
        assert_eq!(s["paths"]["/api/v1/routes/fuel"]["post"]["operationId"], "quoteFuelRoutes");
        assert_eq!(s["paths"]["/api/v1/fleet/fuel"]["get"]["operationId"], "getFleetFuel");
        assert_eq!(s["paths"]["/api/v1/bots/{botId}/fresh-state"]["get"]["operationId"], "getFreshState");
        assert_eq!(s["paths"]["/api/v1/markets/book"]["post"]["operationId"], "getWatchedMarketBook");
    }

    #[test]
    fn committed_schema_matches_generator() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("openapi/prayer-v1.json");
        let committed: Value = serde_json::from_slice(&std::fs::read(path).expect("committed OpenAPI")).unwrap();
        assert_eq!(committed, openapi_v1());
    }

    #[test]
    fn fleet_state_is_a_typed_wire_contract() {
        let schemas = &openapi_v1()["components"]["schemas"];
        assert_eq!(schemas["FleetEntry"]["properties"]["state"]["$ref"], "#/components/schemas/BotState");
        assert_eq!(schemas["BotState"]["properties"]["owned_ship_details"]["items"]["$ref"], "#/components/schemas/OwnedShipDetail");
        assert!(schemas["BotState"]["properties"].get("ownedShips").is_none());
    }

    #[test]
    fn typed_run_serialization_matches_discriminated_openapi_contracts() {
        let run = crate::contracts::V1RunIdentity { progress: None, run_id: "run-1".into(), bot_id: "bot-1".into(), run_version: 2 };
        let action = serde_json::to_value(crate::contracts::V1ActionRunResponse::Failed {
            run,
            outcome: prayer_sdk::ActionRunOutcome::Failed { action_index: 0, message: "boom".into() },
        }).unwrap();
        assert_eq!(action["status"], "failed");
        assert_eq!(action["outcome"]["status"], "failed");
        assert_eq!(action["outcome"]["action_index"], 0);
        assert!(openapi_v1()["components"]["schemas"]["ActionRunResponse"]["oneOf"].is_array());
    }
}
