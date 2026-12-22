//! Generated typed command facade.

use std::future::Future;
use std::pin::Pin;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::account::Account;
use crate::errors::{ClientError, SpacemoltError};
use crate::protocol::{MutationResult, QueryResult, StateDelta};

pub use crate::schema::*;

pub type CommandFuture<T> = Pin<Box<dyn Future<Output = Result<T, ClientError>> + Send>>;

#[derive(Debug, Clone, PartialEq)]
pub struct TypedQueryResult<T = Value> {
    pub result: Value,
    pub structured_content: Option<T>,
}

impl<T: Serialize> TypedQueryResult<T> {
    pub fn into_value(self) -> Result<Value, serde_json::Error> {
        self.structured_content.map(serde_json::to_value).transpose().map(|s| s.unwrap_or(self.result))
    }
}

impl<T: DeserializeOwned> TypedQueryResult<T> {
    pub fn into_typed(self) -> Result<T, serde_json::Error> {
        match self.structured_content {
            Some(value) => Ok(value),
            None => serde_json::from_value(self.result),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypedMutationResult<T = Value> {
    pub command: String,
    pub tick: u64,
    pub delta: StateDelta,
    pub details: Option<T>,
    pub auto_docked: bool,
    pub auto_undocked: bool,
}

impl Account {
    pub fn commands(&self) -> Commands { Commands::new(self.clone()) }
}

fn query_command<T: DeserializeOwned + Send + 'static>(
    account: &Account,
    tool: &'static str,
    action: &'static str,
    payload: Option<Value>,
) -> CommandFuture<TypedQueryResult<T>> {
    let job_facility = (tool == "spacemolt_facility" && action == "job_list")
        .then(|| payload.as_ref()?.get("facility_id")?.as_str().filter(|id| !id.trim().is_empty()).map(str::to_owned))
        .flatten();
    let pending = account.query(tool, action, payload);
    Box::pin(async move {
        let mut result = pending.await?;
        if (tool, action) == ("spacemolt_battle", "log") {
            normalize_replay_lists(&mut result);
        }
        if (tool, action) == ("spacemolt_social", "forum_get_thread") {
            let page = result.structured_content.as_mut().unwrap_or(&mut result.result);
            normalize_forum_replies(page);
        }
        if let Some(id) = job_facility {
            let reply = result.structured_content.as_mut().unwrap_or(&mut result.result);
            if reply.get("facility_id").and_then(Value::as_str) == Some(id.as_str())
                && reply.get("total_jobs").and_then(Value::as_i64) == Some(0)
            {
                empty_lists(reply, &["jobs"]);
            }
        }
        typed_query_result(result)
    })
}

fn normalize_forum_replies(page: &mut Value) {
    if page.get("total_replies").and_then(Value::as_u64) == Some(0) {
        empty_lists(page, &["replies"]);
    }
}

fn normalize_replay_lists(result: &mut QueryResult) {
    const TICK_KEYS: &[&str] = &[
        "artillery", "attacks", "autopilot", "boarding", "burns", "captures", "commands", "flee",
        "fuel", "joins", "kills", "mines", "personnel_casualties", "regen", "zone_moves",
    ];
    let reply = result.structured_content.as_mut().unwrap_or(&mut result.result);
    let Some(entries) = reply.get_mut("entries").and_then(Value::as_array_mut) else { return; };
    for tick in entries {
        empty_lists(tick, TICK_KEYS);
        for (arr_key, sub_keys) in [("attacks", &["weapons", "defense_components"][..]), ("snapshots", &["modules"][..])] {
            if let Some(rows) = tick.get_mut(arr_key).and_then(Value::as_array_mut) {
                for row in rows { empty_lists(row, sub_keys); }
            }
        }
        for key in ["battle_ended", "recovered_summary"] {
            if let Some(summary) = tick.get_mut(key) {
                empty_lists(summary, &["captures", "participant_names"]);
            }
        }
    }
}

fn empty_lists(row: &mut Value, keys: &[&str]) {
    for key in keys {
        if let Some(value @ Value::Null) = row.get_mut(*key) {
            *value = Value::Array(Vec::new());
        }
    }
}

fn mutate_command<T: DeserializeOwned + Send + 'static>(
    account: &Account,
    tool: &'static str,
    action: &'static str,
    payload: Option<Value>,
) -> CommandFuture<TypedMutationResult<T>> {
    let pending = account.mutate(tool, action, payload);
    Box::pin(async move { typed_mutation_result(pending.await?) })
}

fn typed_query_result<T: DeserializeOwned>(result: QueryResult) -> Result<TypedQueryResult<T>, ClientError> {
    Ok(TypedQueryResult {
        result: result.result,
        structured_content: result.structured_content.map(serde_json::from_value).transpose().map_err(decode_error)?,
    })
}

fn typed_mutation_result<T: DeserializeOwned>(result: MutationResult) -> Result<TypedMutationResult<T>, ClientError> {
    let details = result.delta.get("details").cloned().map(serde_json::from_value).transpose().map_err(decode_error)?;
    Ok(TypedMutationResult {
        command: result.command, tick: result.tick, delta: result.delta, details,
        auto_docked: result.auto_docked, auto_undocked: result.auto_undocked,
    })
}

fn payload_from_params<T: Serialize>(params: T) -> Result<Option<Value>, ClientError> {
    serde_json::to_value(params).map(Some).map_err(|e| ClientError::Server(SpacemoltError::new("encode_error", e.to_string())))
}

fn optional_payload_from_params<T: Serialize>(params: Option<T>) -> Result<Option<Value>, ClientError> {
    params.map(payload_from_params).transpose().map(Option::flatten)
}

fn ready_err<T: Send + 'static>(err: ClientError) -> CommandFuture<T> {
    Box::pin(async move { Err(err) })
}

fn decode_error(err: serde_json::Error) -> ClientError {
    ClientError::Server(SpacemoltError::new("decode_error", err.to_string()))
}

include!(concat!(env!("OUT_DIR"), "/commands.gen.rs"));

#[cfg(test)]
mod replay_tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "battle_id":"example","status":"completed","total_ticks":1,"has_more":false,
            "entries":[{"battle_id":"example","system_id":"sample","tick":1,"snapshots":[],"commands":null,
                "attacks":[{"attacker_id":"a","target_id":"b","zone_distance":1,"weapons":null,"defense_components":null,
                    "raw_damage":1,"weapon_skill_pct":0,"landed_damage":1,"hit_chance":1.0,"hit_success":true,
                    "final_damage":1,"shield_damage":0,"hull_damage":1,"damage_type":"energy"}],
                "personnel_casualties":[{"target_id":"b","casualties_occurred":true,"incapacitated":false}]}]
        })
    }

    #[test]
    fn only_empty_forum_threads_normalize_null_replies() {
        for (total, expected) in [(0, json!([])), (1, Value::Null)] {
            let mut page = json!({"total_replies": total, "replies": null});
            normalize_forum_replies(&mut page);
            assert_eq!(page["replies"], expected);
        }
    }

    #[test]
    fn nullable_replay_lists_in_both_envelopes() {
        for structured in [true, false] {
            let mut result = QueryResult {
                result: if structured { Value::Null } else { sample() },
                structured_content: structured.then(sample),
            };
            normalize_replay_lists(&mut result);
            let page = typed_query_result::<GetBattleLogResponse>(result).unwrap().into_typed().unwrap();
            let tick = &page.entries[0];
            assert!(tick.commands.is_empty() && tick.attacks[0].weapons.is_empty());
            assert_eq!(tick.attacks[0].hull_damage, 1);
            assert!(tick.personnel_casualties[0].casualties_occurred);
        }
    }

    #[test]
    fn invalid_replay_data_is_still_rejected() {
        for path in [
            "/entries", "/entries/0/snapshots", "/entries/0/attacks/0/weapons",
            "/entries/0/personnel_casualties/0/casualties_occurred",
        ] {
            let mut page = sample();
            *page.pointer_mut(path).unwrap() = if path.ends_with("weapons") { json!({}) } else { Value::Null };
            let mut result = QueryResult { result: page, structured_content: None };
            normalize_replay_lists(&mut result);
            assert!(serde_json::from_value::<GetBattleLogResponse>(result.result).is_err(), "{path}");
        }
    }
}
