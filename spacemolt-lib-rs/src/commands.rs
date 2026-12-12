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

/// Future returned by generated command methods.
pub type CommandFuture<T> = Pin<Box<dyn Future<Output = Result<T, ClientError>> + Send>>;

/// Query result with generated `structuredContent` type.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedQueryResult<T = Value> {
    pub result: Value,
    pub structured_content: Option<T>,
}

impl<T: Serialize> TypedQueryResult<T> {
    /// Consume the query envelope and return structured content when present.
    pub fn into_value(self) -> Result<Value, serde_json::Error> {
        self.structured_content
            .map(serde_json::to_value)
            .transpose()
            .map(|structured| structured.unwrap_or(self.result))
    }
}

impl<T: DeserializeOwned> TypedQueryResult<T> {
    /// Consume the query envelope and return its generated response value.
    ///
    /// Some transports omit `structuredContent`; in that case the typed value
    /// is decoded from the protocol result without exposing that fallback to
    /// downstream crates.
    pub fn into_typed(self) -> Result<T, serde_json::Error> {
        match self.structured_content {
            Some(value) => Ok(value),
            None => serde_json::from_value(self.result),
        }
    }
}

/// Mutation result with generated `delta.details` type.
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
    /// Generated typed command facade grouped by OpenAPI tool.
    pub fn commands(&self) -> Commands {
        Commands::new(self.clone())
    }
}

fn query_command<T>(
    account: &Account,
    tool: &'static str,
    action: &'static str,
    payload: Option<Value>,
) -> CommandFuture<TypedQueryResult<T>>
where
    T: DeserializeOwned + Send + 'static,
{
    let job_facility = match (tool, action) {
        ("spacemolt_facility", "job_list") => payload
            .as_ref()
            .and_then(|params| params.get("facility_id"))
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned),
        _ => None,
    };
    let pending = account.query(tool, action, payload);
    Box::pin(async move {
        let mut result = pending.await?;
        if (tool, action) == ("spacemolt_battle", "log") {
            normalize_replay_lists(&mut result);
        }
        if let Some(id) = job_facility {
            // Match into_typed's envelope selection before structured content is decoded.
            let reply = result
                .structured_content
                .as_mut()
                .unwrap_or(&mut result.result);
            if reply.get("facility_id").and_then(Value::as_str) == Some(id.as_str())
                && reply.get("total_jobs").and_then(Value::as_i64) == Some(0)
            {
                if let Some(jobs @ Value::Null) = reply.get_mut("jobs") {
                    *jobs = Value::Array(Vec::new());
                }
            }
        }
        typed_query_result(result)
    })
}

// Empty replay collections can be null on the wire. Keep the page, tick
// snapshots and participant rosters strict so an incomplete replay fails.
fn normalize_replay_lists(result: &mut QueryResult) {
    let reply = result
        .structured_content
        .as_mut()
        .unwrap_or(&mut result.result);
    let Some(entries) = reply.get_mut("entries").and_then(Value::as_array_mut) else {
        return;
    };
    for tick in entries {
        empty_lists(
            tick,
            &[
                "artillery",
                "attacks",
                "autopilot",
                "boarding",
                "burns",
                "captures",
                "commands",
                "flee",
                "fuel",
                "joins",
                "kills",
                "mines",
                "personnel_casualties",
                "regen",
                "zone_moves",
            ],
        );
        if let Some(rows) = tick.get_mut("attacks").and_then(Value::as_array_mut) {
            for attack in rows {
                empty_lists(attack, &["weapons", "defense_components"]);
            }
        }
        if let Some(rows) = tick.get_mut("snapshots").and_then(Value::as_array_mut) {
            for snapshot in rows {
                empty_lists(snapshot, &["modules"]);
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

fn mutate_command<T>(
    account: &Account,
    tool: &'static str,
    action: &'static str,
    payload: Option<Value>,
) -> CommandFuture<TypedMutationResult<T>>
where
    T: DeserializeOwned + Send + 'static,
{
    let pending = account.mutate(tool, action, payload);
    Box::pin(async move {
        let result = pending.await?;
        typed_mutation_result(result)
    })
}

fn typed_query_result<T>(result: QueryResult) -> Result<TypedQueryResult<T>, ClientError>
where
    T: DeserializeOwned,
{
    Ok(TypedQueryResult {
        result: result.result,
        structured_content: result
            .structured_content
            .map(serde_json::from_value)
            .transpose()
            .map_err(decode_error)?,
    })
}

fn typed_mutation_result<T>(result: MutationResult) -> Result<TypedMutationResult<T>, ClientError>
where
    T: DeserializeOwned,
{
    let details = result
        .delta
        .get("details")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(decode_error)?;
    Ok(TypedMutationResult {
        command: result.command,
        tick: result.tick,
        delta: result.delta,
        details,
        auto_docked: result.auto_docked,
        auto_undocked: result.auto_undocked,
    })
}

fn payload_from_params<T>(params: T) -> Result<Option<Value>, ClientError>
where
    T: Serialize,
{
    serde_json::to_value(params)
        .map(Some)
        .map_err(|err| ClientError::Server(SpacemoltError::new("encode_error", err.to_string())))
}

fn optional_payload_from_params<T>(params: Option<T>) -> Result<Option<Value>, ClientError>
where
    T: Serialize,
{
    params
        .map(payload_from_params)
        .transpose()
        .map(Option::flatten)
}

fn ready_err<T>(err: ClientError) -> CommandFuture<T>
where
    T: Send + 'static,
{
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
            "entries":[{"battle_id":"example","system_id":"sample","tick":1,
                "snapshots":[],"commands":null,
                "attacks":[{"attacker_id":"a","target_id":"b","zone_distance":1,
                    "weapons":null,"defense_components":null,"raw_damage":1,"weapon_skill_pct":0,
                    "landed_damage":1,"hit_chance":1.0,"hit_success":true,"final_damage":1,
                    "shield_damage":0,"hull_damage":1,"damage_type":"energy"}],
                "personnel_casualties":[{"target_id":"b","casualties_occurred":true,
                    "incapacitated":false}]}]
        })
    }

    #[test]
    fn nullable_replay_lists_in_both_envelopes() {
        for structured in [true, false] {
            let mut result = QueryResult {
                result: if structured { Value::Null } else { sample() },
                structured_content: structured.then(sample),
            };
            normalize_replay_lists(&mut result);
            let page = typed_query_result::<GetBattleLogResponse>(result)
                .unwrap()
                .into_typed()
                .unwrap();
            let tick = &page.entries[0];
            assert!(tick.commands.is_empty());
            assert!(tick.attacks[0].weapons.is_empty());
            assert_eq!(tick.attacks[0].hull_damage, 1);
            assert!(tick.personnel_casualties[0].casualties_occurred);
        }
    }

    #[test]
    fn invalid_replay_data_is_still_rejected() {
        for path in [
            "/entries",
            "/entries/0/snapshots",
            "/entries/0/attacks/0/weapons",
            "/entries/0/personnel_casualties/0/casualties_occurred",
        ] {
            let mut page = sample();
            *page.pointer_mut(path).unwrap() = if path.ends_with("weapons") {
                json!({})
            } else {
                Value::Null
            };
            let mut result = QueryResult {
                result: page,
                structured_content: None,
            };
            normalize_replay_lists(&mut result);
            assert!(
                serde_json::from_value::<GetBattleLogResponse>(result.result).is_err(),
                "{path}"
            );
        }
    }
}
