//! Bounded status reads for idle sessions. Only the per-reader gate spans
//! the socket await. In particular, an action can claim this lane at any time.
use super::*;
use crate::{FreshError, FreshState};
use spacemolt_lib_rs::state::StateCache;

static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
const COOLDOWN: Duration = Duration::from_secs(10);

pub(super) struct IdleRead {
    started: Instant,
    completed: Option<Published>,
}

struct Published {
    finished: Instant,
    account: Account,
    generation: u64,
    revision: u64,
    receipt: FreshState,
}

impl RuntimeService {
    fn idle_generation(&self, id: Uuid, s: &SessionHandle, bot: &str) -> Result<u64, FreshError> {
        let queue = s.engine.scheduler_snapshot();
        if self.is_shutting_down()
            || !s.has_state
            || s.bot_id.as_ref().map(|b| b.as_str()) != Some(bot)
            || s.actor.observed.player.id.as_deref() != Some(bot)
            || s.dispatch.is_some()
            || s.hold.is_some()
            || s.pending_write.is_some()
            || s.active_movement_id.is_some()
            || s.restored_runner.is_some()
            || s.actor.observed.location.in_transit == Some(true)
            || s.actor.observed.in_battle
            || s.combat.status.battle.is_some()
            || self.active_script_runs.lock().contains_key(&id)
            || queue.halted
            || queue.claim.is_some()
            || queue.running.is_some()
            || !queue.pending.is_empty()
            || queue.interrupt.is_some()
            || !queue.interrupt_pending.is_empty()
        {
            return Err(FreshError::Conflict);
        }
        Ok(queue.generation)
    }

    pub(crate) async fn fresh_idle(&self, id: Uuid, bot: &str) -> Result<FreshState, FreshError> {
        use FreshError::*;
        let entered = Instant::now();
        let slot = self.get_session(id).await.map_err(|_| Conflict)?;
        let gate = slot.lock().await.fresh_read.clone();
        let mut last = gate.lock().await;
        let (account, generation, version, revision) = {
            let s = slot.lock().await;
            let _admission = s.admission.try_lock().map_err(|_| Conflict)?;
            let generation = self.idle_generation(id, &s, bot)?;
            let account = s
                .spacemolt_account
                .clone()
                .filter(Account::ready)
                .ok_or(Unavailable)?;
            let revision = account.state().revision();
            if let Some(previous) = last.as_ref() {
                if let Some(read) = &previous.completed {
                    if entered <= read.finished
                        && read.generation == generation
                        && account.same_handle(&read.account)
                        && read.revision == revision
                        && s.state_version == read.receipt.state_version
                        && read.receipt.bot_id == bot
                    {
                        return Ok(read.receipt.clone());
                    }
                }
                if previous.started.elapsed() < COOLDOWN {
                    return Err(Throttled);
                }
            }
            (account, generation, s.state_version, revision)
        };
        let _permit = LIMIT.try_acquire().map_err(|_| Throttled)?;
        let attempt = last.insert(IdleRead {
            started: Instant::now(),
            completed: None,
        });
        let read = account.read_idle_status().await.map_err(|_| Unavailable)?;
        let mut s = slot.lock().await;
        let _admission = s.admission.clone().try_lock_owned().map_err(|_| Conflict)?;
        if self.idle_generation(id, &s, bot)? != generation
            || s.state_version != version
            || !s
                .spacemolt_account
                .as_ref()
                .is_some_and(|a| a.same_handle(&account))
            || !self
                .sessions
                .read()
                .get(&id)
                .is_some_and(|active| Arc::ptr_eq(active, &slot))
            || account.state().revision() != revision
        {
            return Err(Conflict);
        }
        let core = account.commit_idle_status(read, bot).ok_or(Conflict)?;
        let observed_at = core
            .freshness(spacemolt_lib_rs::protocol::StateSection::Player)
            .and_then(|info| info.fresh_at)
            .ok_or(Conflict)?
            .into();
        self.publish_cached_core(id, &mut s, &core);
        let receipt = FreshState {
            bot_id: bot.to_owned(),
            observed_at,
            state_version: s.state_version,
        };
        attempt.completed = Some(Published {
            finished: Instant::now(),
            account,
            generation,
            revision: core.revision(),
            receipt: receipt.clone(),
        });
        Ok(receipt)
    }

    // Updating core state must not erase local accounting or imply that the
    // station, passenger and ship lists have been fetched again.
    pub(super) async fn publish_cached_actor(&self, id: Uuid) {
        let Ok(slot) = self.get_session(id).await else {
            return;
        };
        let mut session = slot.lock().await;
        let Some(account) = session.spacemolt_account.as_ref().filter(|a| a.ready()) else {
            return;
        };
        let core = account.state();
        if !Self::usable_core(&core) {
            return;
        }
        self.publish_cached_core(id, &mut session, &core);
    }

    pub(crate) fn usable_core(state: &StateCache) -> bool {
        matches!(state.player(), Ok(Some(_)))
            && matches!(state.ship(), Ok(Some(_)))
            && matches!(state.location(), Ok(Some(_)))
            && state.cargo().is_ok()
            && state.modules().is_ok()
            && state.missions().is_ok()
            && state.skills().is_ok()
    }

    pub(crate) fn core_time(state: &StateCache) -> Option<DateTime<Utc>> {
        use spacemolt_lib_rs::protocol::StateSection::*;
        [Player, Ship, Location, Cargo]
            .into_iter()
            .filter_map(|k| state.freshness(k)?.fresh_at)
            .max()
            .map(Into::into)
    }

    fn publish_cached_core(&self, id: Uuid, s: &mut SessionHandle, core: &StateCache) {
        let mut bot = crate::spacemolt_projection::project_account_state(core).bot;
        let previous = &s.actor.observed;
        bot.last_mined = previous.last_mined.clone();
        bot.last_stored = previous.last_stored.clone();
        bot.script_mined_by_item = previous.script_mined_by_item.clone();
        bot.script_stored_by_item = previous.script_stored_by_item.clone();
        bot.mission_complete = previous.mission_complete.clone();
        bot.own_buy_orders = previous.own_buy_orders.clone();
        bot.own_sell_orders = previous.own_sell_orders.clone();
        if bot.location.system_id == previous.location.system_id
            && bot.location.poi_id == previous.location.poi_id
        {
            bot.observation_nearby = previous.observation_nearby.clone();
        }
        let changed_ship = previous.ship.id != bot.ship.id;
        if !changed_ship {
            bot.passengers = previous.passengers.clone();
        }
        if s.bot_id.is_none() {
            s.bot_id = bot.player.id.as_deref().map(BotId::from);
        }
        knowledge::apply_live_state_inner(
            s,
            bot,
            &self.knowledge_state.snapshot(),
            false,
            false,
            changed_ship,
            false,
            false,
        );
        s.actor.observation.observed_at_utc = Self::core_time(core);
        s.actor.observation.projection = Self::source_projection(core);
        s.touch_state();
        self.cache_session_summary(id, &Self::summary_from_session(id, s));
        self.note_session_changed(id);
    }
}
