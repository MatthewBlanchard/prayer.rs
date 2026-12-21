//! Per-pilot combat drivers and observation. Only explicitly configured pilots are watched.
use crate::{BotHandle, SdkError};
use chrono::Utc;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use spacemolt_lib_rs::{commands as sm, schema as game, ClientError};
use std::{collections::VecDeque, sync::Arc, time::Duration};
use tokio::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CombatMode { #[default] Off, Shadow, Live }

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CombatConfig { pub mode: CombatMode, pub policy: serde_json::Value }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum CombatDecision { Hold, Brace, Flee, Fire, Advance, Reload { weapon_id: String, ammo_id: String }, Target(String) }

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct CombatStatus {
    pub config: CombatConfig,
    pub battle: Option<game::GetBattleStatusResponse>,
    pub pending: Option<CombatDecision>,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct CombatTraceEntry {
    pub at: String,
    pub battle_id: Option<String>,
    pub mode: CombatMode,
    pub decision: CombatDecision,
    pub reason: String,
    pub outcome: String,
    pub stance: Option<String>,
    pub target: Option<String>,
    pub can_escape: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ArenaFightRequest { pub challenge_id: String }

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ArenaDuelRequest { pub opponent_id: String }

/// Observations only. The application selects a command and supplies its trace reason.
#[derive(Clone, Debug, Serialize)]
pub struct CombatFrame {
    pub pilot_id: String,
    pub battle: game::GetBattleStatusResponse,
    pub policy: serde_json::Value,
    pub weapons: Vec<Weapon>,
    pub ammunition: Vec<Ammunition>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Weapon {
    pub id: Option<String>,
    pub family: Option<String>,
    pub rounds: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Ammunition {
    pub id: String,
    pub family: Option<String>,
    pub base_value: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CombatResponse {
    pub decision: CombatDecision,
    pub reason: String,
}

pub(crate) fn equipment(bot: &prayer_state::BotState, catalog: &prayer_state::CatalogData) -> (Vec<Weapon>, Vec<Ammunition>) {
    let weapons = bot.modules.iter().filter(|m| m.slot.as_deref() == Some("weapon"))
        .map(|m| Weapon { id: m.module_id.clone(), family: m.ammo_type.clone(), rounds: m.current_ammo }).collect();
    let ammunition = bot.cargo.iter().filter(|(_, &q)| q > 0).filter_map(|(id, _)| {
        let game::CatalogDumpItemsItem::Item(item) = catalog.items.get(id)? else { return None };
        let effect = item.effect.as_ref()?;
        (effect.type_ == "ammo").then(|| Ammunition {
            id: id.clone(), family: effect.subtype.clone(), base_value: item.base_value,
        })
    }).collect();
    (weapons, ammunition)
}

async fn ask_driver<F, Fut>(driver: &F, frame: CombatFrame) -> CombatResponse
where F: Fn(CombatFrame) -> Fut, Fut: std::future::Future<Output = CombatResponse> {
    tokio::time::timeout(Duration::from_secs(5), driver(frame)).await.unwrap_or_else(|_| CombatResponse {
        decision: CombatDecision::Hold, reason: "driver_timeout".into(),
    })
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct HuntContacts { pub poi_id: String, pub pirates: Vec<game::PirateInfo>, pub creatures: Vec<game::CreatureInfo> }

#[derive(Default)]
pub(crate) struct Controller {
    pub status: CombatStatus,
    trace: VecDeque<CombatTraceEntry>,
    generation: u64,
    last_sent: Option<(String, CombatDecision, Option<String>)>,
    gate: Arc<Mutex<()>>,
}

impl Controller {
    fn record(&mut self, entry: CombatTraceEntry) {
        if self.trace.len() >= 128 { self.trace.pop_front(); }
        self.trace.push_back(entry);
    }
}

impl BotHandle {
    async fn combat_account(&self) -> Result<spacemolt_lib_rs::Account, SdkError> {
        self.inner.service.spacemolt_account(self.inner.id.into_uuid()).await
    }

    /// Ask SpaceMolt for a fresh POI-local list, without issuing a scan mutation.
    pub async fn hunt_contacts(&self) -> Result<HuntContacts, SdkError> {
        let r = self.combat_account().await?.commands().spacemolt().get_nearby().await?.into_typed()?;
        Ok(HuntContacts { poi_id: r.poi_id, pirates: r.pirates, creatures: r.creatures })
    }

    pub async fn combat_status(&self) -> Result<CombatStatus, SdkError> {
        Ok(self.inner.service.get_session(self.inner.id.into_uuid()).await?.lock().await.combat.status.clone())
    }

    pub async fn combat_trace(&self) -> Result<Vec<CombatTraceEntry>, SdkError> {
        Ok(self.inner.service.get_session(self.inner.id.into_uuid()).await?.lock().await.combat.trace.iter().cloned().collect())
    }

    /// Bind an application driver to this configuration generation. Repeated identical
    /// configurations are idempotent. Change the policy descriptor to replace a driver.
    /// Called once per observed battle tick, including in shadow mode. No session lock
    /// is held during evaluation. Do not reconfigure from the callback.
    pub async fn configure_combat<F, Fut>(&self, config: CombatConfig, driver: F) -> Result<CombatStatus, SdkError>
    where
        F: Fn(CombatFrame) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = CombatResponse> + Send,
    {
        if self.inner.service.is_shutting_down() { return Err(SdkError::ShutdownInProgress); }
        let (service, id) = (&self.inner.service, self.inner.id.into_uuid());
        let session = service.get_session(id).await?;
        let gate = session.lock().await.combat.gate.clone();
        let _guard = gate.lock().await;
        let mut s = session.lock().await;
        if config == s.combat.status.config { return Ok(s.combat.status.clone()); }
        s.combat.generation += 1;
        let generation = s.combat.generation;
        s.combat.status.config = config.clone();
        s.combat.status.last_error = None;
        s.combat.last_sent = None;
        if config.mode == CombatMode::Off {
            s.combat.status.battle = None;
            let bot = s.bot_state_mut();
            (bot.in_battle, bot.combat_target, bot.combat_stance) = (false, None, None);
            s.state_version += 1;
            service.note_session_changed(id);
        } else {
            let weak = Arc::downgrade(service);
            service.spawn_background(async move {
                loop {
                    let Some(service) = weak.upgrade() else { break };
                    if service.is_shutting_down() { break; }
                    match service.combat_tick(id, generation, &driver).await {
                        Ok(false) | Err(SdkError::SessionNotFound) => break,
                        Err(e) => if let Ok(sess) = service.get_session(id).await {
                            let mut s = sess.lock().await;
                            if s.combat.generation != generation { break; }
                            s.combat.status.last_error = Some(e.to_string());
                        },
                        _ => {}
                    }
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            });
        }
        Ok(s.combat.status.clone())
    }

    pub async fn arena_challenges(&self) -> Result<game::ArenaChallengesResponse, SdkError> {
        self.combat_account().await?.commands().spacemolt_arena().challenges().await?.into_typed().map_err(decode)
    }

    pub async fn arena_status(&self) -> Result<game::ArenaStatusResponse, SdkError> {
        self.combat_account().await?.commands().spacemolt_arena().status().await?.into_typed().map_err(decode)
    }

    /// Challenge another hosted pilot and accept only the matching one-on-one invitation.
    pub async fn arena_duel(&self, opponent: &BotHandle) -> Result<game::ArenaAcceptResponse, SdkError> {
        if self.inner.service.is_shutting_down() { return Err(SdkError::ShutdownInProgress); }
        static DUELS: Mutex<()> = Mutex::const_new(());
        let _guard = DUELS.lock().await;
        let (left, right) = (self.host_state().await?, opponent.host_state().await?);
        let (Some(challenger), Some(target)) = (left.state.player.id.as_deref(), right.state.player.id.as_deref()) else {
            return Err(SdkError::BadRequest("both pilots must be identified".into()));
        };
        if challenger == target { return Err(SdkError::BadRequest("duel requires two distinct pilots".into())); }
        let (a, b) = tokio::try_join!(self.arena_status(), opponent.arena_status())?;
        if !a.at_arena || !b.at_arena || a.battle_id.is_some() || b.battle_id.is_some()
            || left.state.location.poi_id != right.state.location.poi_id || a.incoming.is_some() || b.outgoing.is_some()
        {
            return Err(SdkError::BadRequest("both pilots must be available at the same arena".into()));
        }
        let (account, receiver) = (self.combat_account().await?, opponent.combat_account().await?);
        let challenge_id = match (a.outgoing, b.incoming) {
            (None, None) => account.commands().spacemolt_arena()
                .challenge(sm::SpacemoltArenaChallengeParams { id: target.into(), max_side_size: Some(1) }).await?
                .details.ok_or_else(|| SdkError::Command("missing issued challenge".into()))?.challenge_id,
            (Some(sent), Some(recv)) if sent.opponent_id == target && sent.max_side_size == 1 && expected_invitation(&recv, &sent.challenge_id, challenger) => sent.challenge_id,
            _ => return Err(SdkError::BadRequest("a pilot already has a different pending invitation".into())),
        };
        if !opponent.arena_status().await?.incoming.is_some_and(|i| expected_invitation(&i, &challenge_id, challenger)) {
            return Err(SdkError::Command("expected solo invitation missing".into()));
        }
        receiver.commands().spacemolt_arena().accept().await?.details.ok_or_else(|| SdkError::Command("missing duel result".into()))
    }

    pub async fn arena_fight(&self, request: ArenaFightRequest) -> Result<game::ArenaFightResponse, SdkError> {
        if self.inner.service.is_shutting_down() { return Err(SdkError::ShutdownInProgress); }
        self.combat_account().await?.commands().spacemolt_arena()
            .fight(sm::SpacemoltArenaFightParams { id: request.challenge_id }).await?
            .details.ok_or_else(|| SdkError::Command("arena fight returned no match details".into()))
    }

    pub async fn battle_log(&self, id: String) -> Result<game::GetBattleLogResponse, SdkError> {
        self.battle_log_page(id, None, None).await
    }

    async fn battle_log_page(&self, id: String, tick_start: Option<i64>, limit: Option<i64>) -> Result<game::GetBattleLogResponse, SdkError> {
        self.combat_account().await?.commands().spacemolt_battle()
            .log(sm::SpacemoltBattleLogParams { id, limit, tick_start, tick_end: None }).await?.into_typed().map_err(decode)
    }

    /// Download an immutable completed replay, including matches longer than the default page.
    pub async fn complete_battle_log(&self, id: String) -> Result<game::GetBattleLogResponse, SdkError> {
        let mut replay = self.battle_log_page(id.clone(), None, Some(200)).await?;
        if replay.status != "completed" { return Err(SdkError::BadRequest("full replay requires a completed battle".into())); }
        while replay.has_more {
            let next = replay.entries.last().and_then(|e| e.tick.checked_add(1)).ok_or_else(|| SdkError::Command("missing next replay tick".into()))?;
            let page = self.battle_log_page(id.clone(), Some(next), Some(200)).await?;
            if page.battle_id != id || page.entries.first().is_none_or(|e| e.tick < next) {
                return Err(SdkError::Command("upstream returned an overlapping or empty replay page".into()));
            }
            replay.entries.extend(page.entries);
            replay.has_more = page.has_more;
        }
        Ok(replay)
    }

    pub async fn battle_summary(&self, id: String) -> Result<game::BattleSummaryResponse, SdkError> {
        self.combat_account().await?.commands().spacemolt_battle()
            .summary(sm::SpacemoltBattleSummaryParams { id }).await?.into_typed().map_err(decode)
    }
}

fn expected_invitation(invite: &game::ArenaChallengeInfo, id: &str, challenger: &str) -> bool {
    invite.challenge_id == id && invite.opponent_id == challenger && invite.max_side_size == 1
}

fn decode(e: serde_json::Error) -> SdkError { SdkError::Command(e.to_string()) }

impl crate::service::RuntimeService {
    async fn combat_tick<F, Fut>(&self, id: uuid::Uuid, generation: u64, driver: &F) -> Result<bool, SdkError>
    where F: Fn(CombatFrame) -> Fut + Sync, Fut: std::future::Future<Output = CombatResponse> + Send {
        let session = self.get_session(id).await?;
        let gate = session.lock().await.combat.gate.clone();
        let _guard = gate.lock().await;
        let (config, pilot_id) = {
            let s = session.lock().await;
            if s.combat.generation != generation { return Ok(false); }
            (s.combat.status.config.clone(), s.actor.observed.player.id.clone().unwrap_or_default())
        };
        let account = self.spacemolt_account(id).await?;
        let commands = account.commands().spacemolt_battle();
        let battle = match commands.status().await {
            Ok(r) => Some(r.into_typed().map_err(decode)?).filter(|b| b.is_participant),
            Err(ClientError::Server(e)) if matches!(e.code.as_str(), "not_in_battle" | "no_battle" | "battle_not_found") => None,
            Err(e) => return Err(e.into()),
        };
        let mut s = session.lock().await;
        let prev = s.combat.status.battle.as_ref().map(|b| b.battle_id.clone());
        let own = battle.as_ref().and_then(|b| b.participants.iter().find(|p| p.player_id == pilot_id));
        let (stance, target) = (own.and_then(|p| p.stance.clone()), own.and_then(|p| p.target_id.clone()));
        let bot = s.bot_state_mut();
        if (bot.in_battle, &bot.combat_stance, &bot.combat_target) != (battle.is_some(), &stance, &target) {
            (bot.in_battle, bot.combat_stance, bot.combat_target) = (battle.is_some(), stance.clone(), target.clone());
            s.state_version += 1;
            self.note_session_changed(id);
        }
        s.combat.status.battle = battle.clone();
        s.combat.status.last_error = None;
        let Some(b) = battle else {
            s.combat.last_sent = None;
            if prev.is_some() {
                s.combat.record(CombatTraceEntry {
                    at: Utc::now().to_rfc3339(), battle_id: prev, mode: config.mode,
                    decision: CombatDecision::Hold, reason: "battle_ended".into(), outcome: "released".into(),
                    stance, target, can_escape: None,
                });
            }
            return Ok(true);
        };
        let (weapons, ammunition) = self.combat_equipment(&s.actor.observed);
        drop(s);
        let frame = CombatFrame {
            pilot_id: pilot_id.clone(), battle: b.clone(), policy: config.policy, weapons, ammunition,
        };
        let CombatResponse { decision, reason } = ask_driver(driver, frame).await;
        let mut s = session.lock().await;
        if self.is_shutting_down() || s.combat.generation != generation { return Ok(false); }
        let zone = b.participants.iter().find(|p| p.player_id == pilot_id).and_then(|p| p.zone.clone());
        let key = (b.battle_id.clone(), decision.clone(), zone);
        let entry = CombatTraceEntry {
            at: Utc::now().to_rfc3339(), battle_id: Some(b.battle_id), mode: config.mode,
            decision: decision.clone(), reason, outcome: String::new(),
            stance, target, can_escape: b.combat_state.map(|s| s.can_escape),
        };
        if config.mode == CombatMode::Shadow || decision == CombatDecision::Hold || s.combat.last_sent.as_ref() == Some(&key) {
            if decision == CombatDecision::Hold { s.combat.last_sent = None; }
            let outcome = if config.mode == CombatMode::Shadow { "shadow" } else if decision == CombatDecision::Hold { "hold" } else { "await_confirmation" };
            s.combat.record(CombatTraceEntry { outcome: outcome.into(), ..entry });
            return Ok(true);
        }
        s.combat.status.pending = Some(decision.clone());
        drop(s);
        let result = match decision {
            CombatDecision::Reload { weapon_id, ammo_id } => commands.reload(Some(sm::SpacemoltBattleReloadParams { weapons: None, id: Some(weapon_id), target: Some(ammo_id) })).await.map(|_| ()),
            CombatDecision::Advance => commands.advance().await.map(|_| ()),
            CombatDecision::Target(id) => commands.target(sm::SpacemoltBattleTargetParams { id }).await.map(|_| ()),
            CombatDecision::Hold => unreachable!(),
            stance => {
                let id = match stance { CombatDecision::Brace => "brace", CombatDecision::Flee => "flee", CombatDecision::Fire => "fire", _ => unreachable!() };
                commands.stance(sm::SpacemoltBattleStanceParams { id: id.into(), target: None, marines: None, intent: None }).await.map(|_| ())
            }
        };
        let mut s = session.lock().await;
        s.combat.status.pending = None;
        let outcome = match result {
            Ok(_) => { s.combat.last_sent = Some(key); "acknowledged".into() }
            Err(e) => { s.combat.status.last_error = Some(e.to_string()); e.to_string() }
        };
        s.combat.record(CombatTraceEntry { outcome, ..entry });
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn encounter() -> game::GetBattleStatusResponse {
        serde_json::from_value(json!({"battle_id":"arena-1","system_id":"sol","is_participant":true,
            "participants":[{"player_id":"me","username":"Pilot","auto_pilot":false,"side_id":1,"stance":"fire"},
            {"player_id":"npc","username":"Drone","auto_pilot":true,"side_id":2,"zone_distance":2}],
            "combat_state":{"can_escape":false,"effective_speed":2,"em_disrupted":false,"flee_counter":0,"incapacitated":false,"intercepted":false,"intercepting":false,"max_weapon_reach":1,"warp_disrupted":true,"webbed":false}
        })).unwrap()
    }

    #[test]
    fn only_accept_the_expected_solo_invitation() {
        let mut invite: game::ArenaChallengeInfo = serde_json::from_value(json!({
            "challenge_id":"issued","expires_tick":100,"max_side_size":1,"opponent_id":"ours","opponent_name":"pilot","poi_id":"arena"
        })).unwrap();
        assert!(expected_invitation(&invite, "issued", "ours"));
        assert!(!expected_invitation(&invite, "other", "ours") && !expected_invitation(&invite, "issued", "stranger"));
        invite.max_side_size = 0;
        assert!(!expected_invitation(&invite, "issued", "ours"));
    }

    #[tokio::test]
    async fn application_receives_observation_and_owns_decision() {
        let frame = CombatFrame {
            pilot_id: "me".into(), battle: encounter(), policy: json!({"version": 2}),
            weapons: vec![], ammunition: vec![],
        };
        let result = ask_driver(&|f: CombatFrame| async move {
            assert_eq!(f.policy["version"], 2);
            assert_eq!(f.battle.battle_id, "arena-1");
            CombatResponse { decision: CombatDecision::Brace, reason: "example".into() }
        }, frame).await;
        assert_eq!(result.decision, CombatDecision::Brace);
        assert_eq!(result.reason, "example");
    }
}
