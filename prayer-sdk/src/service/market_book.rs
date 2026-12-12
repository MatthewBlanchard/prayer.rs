use super::*;
use crate::{MarketBookRequest, WatchedMarketBook};
use SdkError::MarketOwnerUnavailable;

impl RuntimeService {
    // Never invoke the subscription resolver here. It can elect a replacement.
    // Keep validation and dispatch synchronous, releasing all locks before I/O.
    fn with_market_owner<T>(
        &self,
        request: &MarketBookRequest,
        inspect: impl FnOnce(Uuid, &SessionHandle, &Account, &str, u64, u64) -> Result<T, SdkError>,
    ) -> Result<T, SdkError> {
        if self.is_shutting_down() {
            return Err(SdkError::ShutdownInProgress);
        }
        let watchers = self
            .market_watchers
            .try_lock()
            .ok_or(MarketOwnerUnavailable)?;
        let id = *watchers
            .get(&request.poi_id)
            .ok_or(MarketOwnerUnavailable)?;
        let sessions = self.sessions.try_read().ok_or(MarketOwnerUnavailable)?;
        let session = sessions
            .get(&id)
            .ok_or(MarketOwnerUnavailable)?
            .try_lock()
            .map_err(|_| MarketOwnerUnavailable)?;
        let runs = self
            .active_script_runs
            .try_lock()
            .ok_or(MarketOwnerUnavailable)?;
        let bot = session
            .bot_id
            .as_ref()
            .ok_or(MarketOwnerUnavailable)?
            .as_str();
        let observed = &session.actor.observed;
        let scheduler = session.engine.scheduler_snapshot();
        if !request
            .eligible_bot_ids
            .iter()
            .any(|candidate| candidate == bot)
            || !session.has_state
            || observed.player.id.as_deref() != Some(bot)
            || observed.location.poi_id.as_ref() != Some(&request.poi_id)
            || observed.location.docked_at.as_ref() != Some(&request.base_id)
            || observed.location.in_transit == Some(true)
            || runs.contains_key(&id)
            || session.active_movement_id.is_some()
            || session.engine.active_command_state().is_some()
            || matches!(
                session
                    .script_execution
                    .as_ref()
                    .map(|script| &script.state),
                Some(ScriptExecutionStateDto::Running { .. })
            )
            || scheduler.claim.is_some()
            || scheduler.running.is_some()
            || !scheduler.pending.is_empty()
            || scheduler.interrupt.is_some()
            || !scheduler.interrupt_pending.is_empty()
        {
            return Err(MarketOwnerUnavailable);
        }
        let account = session
            .spacemolt_account
            .as_ref()
            .ok_or(MarketOwnerUnavailable)?;
        let generation = account
            .watched_market_generation(bot, &request.poi_id, &request.base_id)
            .ok_or(MarketOwnerUnavailable)?;
        inspect(id, &session, account, bot, generation, scheduler.generation)
    }

    pub async fn watched_market_book(
        &self,
        request: &MarketBookRequest,
    ) -> Result<WatchedMarketBook, SdkError> {
        if request.eligible_bot_ids.is_empty()
            || [&request.poi_id, &request.base_id, &request.item_id]
                .into_iter()
                .chain(&request.eligible_bot_ids)
                .any(|s| s.is_empty() || s.trim() != s)
        {
            return Err(SdkError::BadRequest(
                "exact station, item and eligible bot IDs required".into(),
            ));
        }
        let (owner, handle, _permit, pending) =
            self.with_market_owner(request, |id, session, account, bot, generation, lane| {
                let permit = session
                    .market_read_lock
                    .clone()
                    .try_lock_owned()
                    .map_err(|_| MarketOwnerUnavailable)?;
                let pending = account.view_market_once(
                    bot,
                    &request.poi_id,
                    &request.base_id,
                    generation,
                    &request.item_id,
                );
                Ok((
                    (id, bot.to_owned(), generation, lane),
                    account.clone(),
                    permit,
                    pending,
                ))
            })?;
        // Preserve upstream failures (especially backoff) even if ownership changed.
        let result = match pending.await {
            Err(spacemolt_lib_rs::ClientError::Server(error))
                if error.code == "market_owner_unavailable" =>
            {
                return Err(MarketOwnerUnavailable)
            }
            Err(spacemolt_lib_rs::ClientError::Server(error)) if error.code == "decode_error" => {
                return Err(SdkError::InvalidMarketBook)
            }
            result => result?,
        };
        let book = result
            .into_typed()
            .map_err(|_| SdkError::InvalidMarketBook)?;
        self.with_market_owner(request, |id, _, account, bot, generation, lane| {
            if !account.same_handle(&handle) || owner != (id, bot.to_owned(), generation, lane) {
                return Err(MarketOwnerUnavailable);
            }
            if book.action != "view_market"
                || book.base_id != request.base_id
                || book.incremental == Some(true)
                || book.current_tick < 0
                || book.items.len() > 1
                || book
                    .items
                    .iter()
                    .any(|item| item.item_id != request.item_id)
            {
                return Err(SdkError::InvalidMarketBook);
            }
            Ok(WatchedMarketBook {
                poi_id: request.poi_id.clone(),
                bot_id: bot.into(),
                book,
            })
        })
    }
}
