//! Per-pilot combat policy and observation. Only explicitly configured pilots are watched.
use crate::{BotHandle, SdkError};
use chrono::Utc;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use spacemolt_lib_rs::{commands as sm, schema as game, ClientError};
use std::{collections::VecDeque, sync::Arc, time::Duration};
use tokio::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CombatMode {
    #[default]
    Off,
    Shadow,
    Live,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CombatPolicy {
    #[default]
    HaulerEscape,
    ArenaFighter,
    /// Restricted to one freshly selected non-player opponent.
    PveHunter {
        target_id: String,
        minimum_hull_percent: i64,
    },
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CombatConfig {
    pub mode: CombatMode,
    pub policy: CombatPolicy,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum CombatDecision {
    Hold,
    Brace,
    Flee,
    Fire,
    Advance,
    Reload { weapon_id: String, ammo_id: String },
    Target(String),
}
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
pub struct ArenaFightRequest {
    pub challenge_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ArenaDuelRequest {
    pub opponent_id: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WeaponReadiness {
    Unknown,
    Ready,
    Empty,
    Reload { weapon_id: String, ammo_id: String },
}

pub(crate) fn weapon_readiness(
    bot: &prayer_state::BotState,
    catalog: &prayer_state::CatalogData,
) -> WeaponReadiness {
    let mut weapons = bot
        .modules
        .iter()
        .filter(|m| m.slot.as_deref() == Some("weapon"))
        .peekable();
    if weapons.peek().is_none() {
        return WeaponReadiness::Unknown;
    }
    let mut refill = None;
    for module in weapons {
        let (Some(family), Some(0), Some(weapon)) =
            (&module.ammo_type, module.current_ammo, &module.module_id)
        else {
            return WeaponReadiness::Ready;
        };
        if let Some(ammo) = bot
            .cargo
            .iter()
            .filter(|(_, qty)| **qty > 0)
            .filter_map(|(id, _)| {
                let game::CatalogDumpItemsItem::Item(item) = catalog.items.get(id)? else {
                    return None;
                };
                let effect = item.effect.as_ref()?;
                (effect.type_ == "ammo" && effect.subtype.as_ref() == Some(family)).then_some(item)
            })
            .min_by_key(|item| (item.base_value, &item.id))
        {
            refill.get_or_insert_with(|| WeaponReadiness::Reload {
                weapon_id: weapon.clone(),
                ammo_id: ammo.id.clone(),
            });
        }
    }
    refill.unwrap_or(WeaponReadiness::Empty)
}

/// Priority selector. Each branch either yields a decision or falls through to the next.
pub fn decide(
    policy: CombatPolicy,
    battle: &game::GetBattleStatusResponse,
    pilot_id: &str,
    weapons: &WeaponReadiness,
) -> (CombatDecision, &'static str) {
    use CombatDecision::*;
    let Some(me) = battle
        .participants
        .iter()
        .find(|p| p.player_id == pilot_id && battle.is_participant)
    else {
        return (Hold, "no_own_participant");
    };
    if battle
        .combat_state
        .as_ref()
        .is_some_and(|s| s.incapacitated)
    {
        return (Hold, "incapacitated");
    }
    match policy {
        CombatPolicy::HaulerEscape => {
            let Some(state) = &battle.combat_state else {
                return (Hold, "unknown_escape_state");
            };
            match (state.can_escape, me.stance.as_deref()) {
                (true, Some("flee")) | (false, Some("brace")) => (Hold, "stance_confirmed"),
                (true, _) => (Flee, "escape_available"),
                (false, _) => (Brace, "escape_blocked"),
            }
        }
        CombatPolicy::PveHunter {
            target_id,
            minimum_hull_percent,
        } => {
            // Never enter the arena fallback selector with an unverified or mixed encounter.
            let mut enemies = battle
                .participants
                .iter()
                .filter(|p| p.side_id != me.side_id && p.hull_pct != Some(0));
            let exact = enemies.next().is_some_and(|p| {
                !target_id.is_empty()
                    && p.player_id == target_id
                    && p.is_npc == Some(true)
                    && matches!(p.kind.as_deref(), Some("pirate" | "creature"))
            }) && enemies.next().is_none();
            let retreat = if !exact {
                Some("unexpected_encounter")
            } else if !me
                .hull_pct
                .is_some_and(|v| (minimum_hull_percent..=100).contains(&v))
            {
                Some("hull_reserve")
            } else if matches!(weapons, WeaponReadiness::Unknown | WeaponReadiness::Empty) {
                Some("cannot_continue")
            } else if battle.combat_state.is_none() {
                Some("unknown_combat_state")
            } else {
                None
            };
            if let Some(reason) = retreat {
                let action = if battle.combat_state.is_none() {
                    Brace
                } else {
                    decide(CombatPolicy::HaulerEscape, battle, pilot_id, weapons).0
                };
                return (action, reason);
            }
            decide(CombatPolicy::ArenaFighter, battle, pilot_id, weapons)
        }
        CombatPolicy::ArenaFighter => {
            match weapons {
                WeaponReadiness::Reload { weapon_id, ammo_id } => {
                    return (
                        Reload {
                            weapon_id: weapon_id.clone(),
                            ammo_id: ammo_id.clone(),
                        },
                        "reload_empty_weapon",
                    )
                }
                WeaponReadiness::Empty => {
                    return (
                        if me.stance.as_deref() == Some("brace") {
                            Hold
                        } else {
                            Brace
                        },
                        "no_compatible_ammunition",
                    )
                }
                _ => {}
            }

            let enemy = |p: &&game::BattleParticipant| {
                p.side_id != me.side_id && p.hull_pct != Some(0) && !p.player_id.is_empty()
            };
            let opponents = battle.participants.iter().filter(enemy);
            if !opponents
                .clone()
                .any(|p| Some(&p.player_id) == me.target_id.as_ref())
            {
                return match opponents
                    .min_by_key(|p| (p.zone_distance.unwrap_or(i64::MAX), &p.player_id))
                {
                    Some(p) => (Target(p.player_id.clone()), "select_opponent"),
                    None => (Hold, "await_opponent"),
                };
            }
            if let Some(range) = battle
                .combat_state
                .as_ref()
                .map(|state| state.max_weapon_reach)
            {
                let distance = battle
                    .participants
                    .iter()
                    .find(|p| Some(&p.player_id) == me.target_id.as_ref())
                    .and_then(|p| p.zone_distance);
                if distance.is_some_and(|distance| distance > range)
                    && me.zone.as_deref() != Some("engaged")
                {
                    return (Advance, "outside_weapon_reach");
                }
            }
            if me.stance.as_deref() == Some("fire") {
                (Hold, "fire_stance_confirmed")
            } else {
                (Fire, "engage_target")
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct HuntContacts {
    pub poi_id: String,
    pub pirates: Vec<game::PirateInfo>,
    pub creatures: Vec<game::CreatureInfo>,
}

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
        if self.trace.len() >= 128 {
            self.trace.pop_front();
        }
        self.trace.push_back(entry);
    }
}

impl BotHandle {
    /// Ask SpaceMolt for a fresh POI-local list, without issuing a scan mutation.
    pub async fn hunt_contacts(&self) -> Result<HuntContacts, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let reply = account
            .commands()
            .spacemolt()
            .get_nearby()
            .await?
            .into_typed()?;
        Ok(HuntContacts {
            poi_id: reply.poi_id,
            pirates: reply.pirates,
            creatures: reply.creatures,
        })
    }

    pub async fn combat_status(&self) -> Result<CombatStatus, SdkError> {
        let session = self
            .inner
            .service
            .get_session(self.inner.id.into_uuid())
            .await?;
        let status = session.lock().await.combat.status.clone();
        Ok(status)
    }
    pub async fn combat_trace(&self) -> Result<Vec<CombatTraceEntry>, SdkError> {
        let session = self
            .inner
            .service
            .get_session(self.inner.id.into_uuid())
            .await?;
        let trace = session.lock().await.combat.trace.iter().cloned().collect();
        Ok(trace)
    }
    pub async fn configure_combat(&self, config: CombatConfig) -> Result<CombatStatus, SdkError> {
        if self.inner.service.is_shutting_down() {
            return Err(SdkError::ShutdownInProgress);
        }
        let service = &self.inner.service;
        let id = self.inner.id.into_uuid();
        let session = service.get_session(id).await?;
        let gate = session.lock().await.combat.gate.clone();
        let _guard = gate.lock().await;
        let mut s = session.lock().await;
        if matches!(&config.policy, CombatPolicy::PveHunter { target_id, minimum_hull_percent } if target_id.trim().is_empty() || !(1..=100).contains(minimum_hull_percent))
        {
            return Err(SdkError::BadRequest("PvE requires a target ID".into()));
        }
        if config == s.combat.status.config {
            return Ok(s.combat.status.clone());
        }
        s.combat.generation += 1;
        let generation = s.combat.generation;
        s.combat.status.config = config.clone();
        s.combat.status.last_error = None;
        s.combat.last_sent = None;
        if config.mode == CombatMode::Off {
            s.combat.status.battle = None;
            let bot = s.bot_state_mut();
            bot.in_battle = false;
            bot.combat_target = None;
            bot.combat_stance = None;
            s.state_version += 1;
            service.note_session_changed(id);
        } else {
            let weak = Arc::downgrade(service);
            service.spawn_background(async move {
                loop {
                    let Some(service) = weak.upgrade() else { break };
                    if service.is_shutting_down() {
                        break;
                    }
                    match service.combat_tick(id, generation).await {
                        Ok(false) | Err(SdkError::SessionNotFound) => break,
                        Err(e) => {
                            if let Ok(session) = service.get_session(id).await {
                                let mut s = session.lock().await;
                                if s.combat.generation != generation {
                                    break;
                                }
                                s.combat.status.last_error = Some(e.to_string());
                            }
                        }
                        _ => {}
                    }
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            });
        }
        Ok(s.combat.status.clone())
    }
    pub async fn arena_challenges(&self) -> Result<game::ArenaChallengesResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        account
            .commands()
            .spacemolt_arena()
            .challenges()
            .await?
            .into_typed()
            .map_err(decode)
    }
    pub async fn arena_status(&self) -> Result<game::ArenaStatusResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        account
            .commands()
            .spacemolt_arena()
            .status()
            .await?
            .into_typed()
            .map_err(decode)
    }
    /// Challenge another hosted pilot and accept only the matching one-on-one invitation.
    pub async fn arena_duel(
        &self,
        opponent: &BotHandle,
    ) -> Result<game::ArenaAcceptResponse, SdkError> {
        if self.inner.service.is_shutting_down() {
            return Err(SdkError::ShutdownInProgress);
        }
        static DUELS: Mutex<()> = Mutex::const_new(());
        let _guard = DUELS.lock().await;
        let left = self.host_state().await?;
        let right = opponent.host_state().await?;
        let (Some(challenger), Some(target)) = (
            left.state.player.id.as_deref(),
            right.state.player.id.as_deref(),
        ) else {
            return Err(SdkError::BadRequest(
                "both pilots must be identified".into(),
            ));
        };
        if challenger == target {
            return Err(SdkError::BadRequest(
                "duel requires two distinct pilots".into(),
            ));
        }
        let (a, b) = tokio::try_join!(self.arena_status(), opponent.arena_status())?;
        if !a.at_arena
            || !b.at_arena
            || a.battle_id.is_some()
            || b.battle_id.is_some()
            || left.state.location.poi_id != right.state.location.poi_id
            || a.incoming.is_some()
            || b.outgoing.is_some()
        {
            return Err(SdkError::BadRequest(
                "both pilots must be available at the same arena".into(),
            ));
        }
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        let receiver = opponent
            .inner
            .service
            .spacemolt_account(opponent.inner.id.into_uuid())
            .await?;
        let challenge_id = match (a.outgoing, b.incoming) {
            (None, None) => {
                account
                    .commands()
                    .spacemolt_arena()
                    .challenge(sm::SpacemoltArenaChallengeParams {
                        id: target.into(),
                        max_side_size: Some(1),
                    })
                    .await?
                    .details
                    .ok_or_else(|| SdkError::Command("missing issued challenge".into()))?
                    .challenge_id
            }
            (Some(sent), Some(received))
                if sent.opponent_id == target
                    && sent.max_side_size == 1
                    && expected_invitation(&received, &sent.challenge_id, challenger) =>
            {
                sent.challenge_id
            }
            _ => {
                return Err(SdkError::BadRequest(
                    "a pilot already has a different pending invitation".into(),
                ))
            }
        };
        let incoming = opponent.arena_status().await?.incoming;
        if !incoming.is_some_and(|i| expected_invitation(&i, &challenge_id, challenger)) {
            return Err(SdkError::Command("expected solo invitation missing".into()));
        }
        receiver
            .commands()
            .spacemolt_arena()
            .accept()
            .await?
            .details
            .ok_or_else(|| SdkError::Command("missing duel result".into()))
    }
    pub async fn arena_fight(
        &self,
        request: ArenaFightRequest,
    ) -> Result<game::ArenaFightResponse, SdkError> {
        if self.inner.service.is_shutting_down() {
            return Err(SdkError::ShutdownInProgress);
        }
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        account
            .commands()
            .spacemolt_arena()
            .fight(sm::SpacemoltArenaFightParams {
                id: request.challenge_id,
            })
            .await?
            .details
            .ok_or_else(|| SdkError::Command("arena fight returned no match details".into()))
    }
    pub async fn battle_log(&self, id: String) -> Result<game::GetBattleLogResponse, SdkError> {
        self.battle_log_page(id, None, None).await
    }

    async fn battle_log_page(
        &self,
        id: String,
        tick_start: Option<i64>,
        limit: Option<i64>,
    ) -> Result<game::GetBattleLogResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        account
            .commands()
            .spacemolt_battle()
            .log(sm::SpacemoltBattleLogParams {
                id,
                limit,
                tick_start,
                tick_end: None,
            })
            .await?
            .into_typed()
            .map_err(decode)
    }
    /// Download an immutable completed replay, including matches longer than the default page.
    pub async fn complete_battle_log(
        &self,
        id: String,
    ) -> Result<game::GetBattleLogResponse, SdkError> {
        let mut replay = self.battle_log_page(id.clone(), None, Some(200)).await?;
        if replay.status != "completed" {
            return Err(SdkError::BadRequest(
                "full replay requires a completed battle".into(),
            ));
        }
        while replay.has_more {
            let next = replay
                .entries
                .last()
                .and_then(|e| e.tick.checked_add(1))
                .ok_or_else(|| SdkError::Command("missing next replay tick".into()))?;
            let page = self
                .battle_log_page(id.clone(), Some(next), Some(200))
                .await?;
            if page.battle_id != id || page.entries.first().is_none_or(|e| e.tick < next) {
                return Err(SdkError::Command(
                    "upstream returned an overlapping or empty replay page".into(),
                ));
            }
            replay.entries.extend(page.entries);
            replay.has_more = page.has_more;
        }
        Ok(replay)
    }
    pub async fn battle_summary(
        &self,
        id: String,
    ) -> Result<game::BattleSummaryResponse, SdkError> {
        let account = self
            .inner
            .service
            .spacemolt_account(self.inner.id.into_uuid())
            .await?;
        account
            .commands()
            .spacemolt_battle()
            .summary(sm::SpacemoltBattleSummaryParams { id })
            .await?
            .into_typed()
            .map_err(decode)
    }
}

fn expected_invitation(invite: &game::ArenaChallengeInfo, id: &str, challenger: &str) -> bool {
    invite.challenge_id == id && invite.opponent_id == challenger && invite.max_side_size == 1
}

fn decode(e: serde_json::Error) -> SdkError {
    SdkError::Command(e.to_string())
}

impl crate::service::RuntimeService {
    async fn combat_tick(&self, id: uuid::Uuid, generation: u64) -> Result<bool, SdkError> {
        let session = self.get_session(id).await?;
        let gate = session.lock().await.combat.gate.clone();
        let _guard = gate.lock().await;
        let (config, pilot_id) = {
            let s = session.lock().await;
            if s.combat.generation != generation {
                return Ok(false);
            }
            (
                s.combat.status.config.clone(),
                s.actor.observed.player.id.clone().unwrap_or_default(),
            )
        };
        let account = self.spacemolt_account(id).await?;
        let commands = account.commands().spacemolt_battle();
        let battle = match commands.status().await {
            Ok(r) => Some(r.into_typed().map_err(decode)?).filter(|b| b.is_participant),
            Err(ClientError::Server(e))
                if matches!(
                    e.code.as_str(),
                    "not_in_battle" | "no_battle" | "battle_not_found"
                ) =>
            {
                None
            }
            Err(e) => return Err(e.into()),
        };
        let mut s = session.lock().await;
        let prev = s.combat.status.battle.as_ref().map(|b| b.battle_id.clone());
        let own = battle
            .as_ref()
            .and_then(|b| b.participants.iter().find(|p| p.player_id == pilot_id));
        let stance = own.and_then(|p| p.stance.clone());
        let target = own.and_then(|p| p.target_id.clone());
        let bot = s.bot_state_mut();
        if (bot.in_battle, &bot.combat_stance, &bot.combat_target)
            != (battle.is_some(), &stance, &target)
        {
            bot.in_battle = battle.is_some();
            bot.combat_stance = stance.clone();
            bot.combat_target = target.clone();
            s.state_version += 1;
            self.note_session_changed(id);
        }
        s.combat.status.battle = battle.clone();
        s.combat.status.last_error = None;
        let Some(b) = battle else {
            s.combat.last_sent = None;
            if prev.is_some() {
                s.combat.record(CombatTraceEntry {
                    at: Utc::now().to_rfc3339(),
                    battle_id: prev,
                    mode: config.mode,
                    decision: CombatDecision::Hold,
                    reason: "battle_ended".into(),
                    outcome: "released".into(),
                    stance,
                    target,
                    can_escape: None,
                })
            }
            return Ok(true);
        };
        let weapons = self.combat_weapon_readiness(&s.actor.observed);
        let (decision, reason) = decide(config.policy, &b, &pilot_id, &weapons);
        let zone = b
            .participants
            .iter()
            .find(|p| p.player_id == pilot_id)
            .and_then(|p| p.zone.clone());
        let key = (b.battle_id.clone(), decision.clone(), zone);
        let entry = CombatTraceEntry {
            at: Utc::now().to_rfc3339(),
            battle_id: Some(b.battle_id),
            mode: config.mode,
            decision: decision.clone(),
            reason: reason.into(),
            outcome: String::new(),
            stance,
            target,
            can_escape: b.combat_state.map(|s| s.can_escape),
        };
        if config.mode == CombatMode::Shadow
            || decision == CombatDecision::Hold
            || s.combat.last_sent.as_ref() == Some(&key)
        {
            if decision == CombatDecision::Hold {
                s.combat.last_sent = None
            }
            let outcome = if config.mode == CombatMode::Shadow {
                "shadow"
            } else if decision == CombatDecision::Hold {
                "hold"
            } else {
                "await_confirmation"
            };
            s.combat.record(CombatTraceEntry {
                outcome: outcome.into(),
                ..entry
            });
            return Ok(true);
        }
        s.combat.status.pending = Some(decision.clone());
        drop(s);
        let result = match decision {
            CombatDecision::Reload { weapon_id, ammo_id } => commands
                .reload(Some(sm::SpacemoltBattleReloadParams {
                    weapons: None,
                    id: Some(weapon_id),
                    target: Some(ammo_id),
                }))
                .await
                .map(|_| ()),
            CombatDecision::Advance => commands.advance().await.map(|_| ()),
            CombatDecision::Target(id) => commands
                .target(sm::SpacemoltBattleTargetParams { id })
                .await
                .map(|_| ()),
            CombatDecision::Hold => unreachable!(),
            stance => {
                let value = match stance {
                    CombatDecision::Brace => "brace",
                    CombatDecision::Flee => "flee",
                    CombatDecision::Fire => "fire",
                    _ => unreachable!(),
                };
                commands
                    .stance(sm::SpacemoltBattleStanceParams {
                        id: value.into(),
                        target: None,
                        marines: None,
                        intent: None,
                    })
                    .await
                    .map(|_| ())
            }
        };
        let mut s = session.lock().await;
        s.combat.status.pending = None;
        let outcome = match result {
            Ok(_) => {
                s.combat.last_sent = Some(key);
                "acknowledged".into()
            }
            Err(e) => {
                s.combat.status.last_error = Some(e.to_string());
                e.to_string()
            }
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
    fn hunt_stays_on_the_single_npc_and_retreats_from_changes() {
        let mut b = encounter();
        b.participants[0].hull_pct = Some(100);
        b.participants[1].kind = Some("pirate".into());
        b.participants[1].is_npc = Some(true);
        let evaluate = |b: &_| {
            decide(
                CombatPolicy::PveHunter {
                    target_id: "npc".into(),
                    minimum_hull_percent: 80,
                },
                b,
                "me",
                &WeaponReadiness::Ready,
            )
            .0
        };
        assert_eq!(evaluate(&b), CombatDecision::Target("npc".into()));
        b.participants[1].kind = Some("player".into());
        assert_eq!(evaluate(&b), CombatDecision::Brace);
        b.combat_state.as_mut().unwrap().can_escape = true;
        b.participants[1].kind = Some("creature".into());
        b.participants[1].is_npc = None;
        assert_eq!(evaluate(&b), CombatDecision::Flee);
        b.participants[1].is_npc = Some(true);
        b.participants[0].hull_pct = Some(70);
        assert_eq!(evaluate(&b), CombatDecision::Flee);
        b.participants[0].hull_pct = Some(100);
        let mut other = b.participants[1].clone();
        other.player_id = "other".into();
        b.participants.push(other);
        assert_eq!(evaluate(&b), CombatDecision::Flee);
        b.participants.remove(1);
        assert_eq!(evaluate(&b), CombatDecision::Flee);
    }

    #[test]
    fn only_accept_the_expected_solo_invitation() {
        let mut invite: game::ArenaChallengeInfo = serde_json::from_value(json!({
            "challenge_id":"issued","expires_tick":100,"max_side_size":1,"opponent_id":"ours","opponent_name":"pilot","poi_id":"arena"
        })).unwrap();
        assert!(expected_invitation(&invite, "issued", "ours"));
        assert!(!expected_invitation(&invite, "other", "ours"));
        assert!(!expected_invitation(&invite, "issued", "stranger"));
        invite.max_side_size = 0;
        assert!(!expected_invitation(&invite, "issued", "ours"));
    }

    #[test]
    fn hauler_replays_disruption_brace_then_escape() {
        let mut b = encounter();
        let evaluate =
            |b: &_| decide(CombatPolicy::HaulerEscape, b, "me", &WeaponReadiness::Ready).0;
        assert_eq!(evaluate(&b), CombatDecision::Brace);
        b.participants[0].stance = Some("brace".into());
        assert_eq!(evaluate(&b), CombatDecision::Hold);
        let tactical = b.combat_state.as_mut().unwrap();
        tactical.warp_disrupted = false;
        tactical.can_escape = true;
        assert_eq!(evaluate(&b), CombatDecision::Flee);
        b.is_participant = false;
        assert_eq!(evaluate(&b), CombatDecision::Hold);
    }

    #[test]
    fn empty_magazines_choose_compatible_cargo_or_brace() {
        let mut bot = prayer_state::BotState::default();
        bot.modules = Arc::new(vec![serde_json::from_value(
            json!({"slot":"weapon","module_id":"gun","ammo_type":"autocannon","current_ammo":0}),
        )
        .unwrap()]);
        let mut catalog = prayer_state::CatalogData::default();
        let ammo=serde_json::from_value(json!({"id":"rounds","name":"Rounds","description":"Rounds","category":"ammo","effect":{"type":"ammo","subtype":"autocannon"},"base_value":6,"size":1,"stackable":true,"tradeable":true})).unwrap();
        catalog.items.insert("rounds".into(), ammo);
        let b = encounter();
        let status = weapon_readiness(&bot, &catalog);
        assert_eq!(
            decide(CombatPolicy::ArenaFighter, &b, "me", &status).0,
            CombatDecision::Brace
        );
        Arc::make_mut(&mut bot.cargo).insert("rounds".into(), 1);
        let status = weapon_readiness(&bot, &catalog);
        assert_eq!(
            decide(CombatPolicy::ArenaFighter, &b, "me", &status).0,
            CombatDecision::Reload {
                weapon_id: "gun".into(),
                ammo_id: "rounds".into()
            }
        );
    }

    #[test]
    fn fighter_selects_opponent_closes_range_and_holds_fire_stance() {
        let mut b = encounter();
        let evaluate =
            |b: &_| decide(CombatPolicy::ArenaFighter, b, "me", &WeaponReadiness::Ready).0;
        assert_eq!(evaluate(&b), CombatDecision::Target("npc".into()));
        b.participants[0].target_id = Some("npc".into());
        assert_eq!(evaluate(&b), CombatDecision::Advance);
        b.participants[1].zone_distance = Some(1);
        assert_eq!(evaluate(&b), CombatDecision::Hold);
        b.participants[0].stance = Some("brace".into());
        assert_eq!(evaluate(&b), CombatDecision::Fire);
    }
}
