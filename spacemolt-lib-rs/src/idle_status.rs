//! A deferred status read lets the caller recheck local scheduling before
//! publishing. An intervening login, wallet change or delta invalidates it.
use super::*;

pub struct IdleStatus {
    account: Account,
    identity: PlayerIdentityVersion,
    epoch: u64,
    revision: u64,
    wallet: u64,
    raw: Value,
    received: std::time::SystemTime,
}

impl AccountInner {
    fn status_idle(&self) -> bool {
        self.authenticated
            && !self.reconnecting
            && self.socket.is_some()
            && self.last_closed != self.socket_epoch
            && self.pending_auth.is_none()
            && self.mutation_slot.available_permits() == 1
            && self.correlator.is_idle()
            && !self.cache.has_pending_action()
            && self
                .cache
                .location()
                .ok()
                .flatten()
                .is_some_and(|l| l.in_transit != Some(true))
    }
}

impl Account {
    /// Read once without publishing, waiting for another mutation, or retrying.
    pub async fn read_idle_status(&self) -> Result<IdleStatus, ClientError> {
        let mut scoped = self.clone();
        scoped.opts.max_rate_limit_retries = 0;
        let (identity, epoch, revision, wallet) = {
            let inner = self.inner.lock().expect("account");
            if !inner.status_idle() {
                return Err(identity_changed());
            }
            (
                PlayerIdentityVersion {
                    connection: inner.generation,
                    player: inner.cache.identity_version,
                },
                inner.socket_epoch,
                inner.cache.revision(),
                inner.wallet.revision,
            )
        };
        scoped.query_identity = Some(identity);
        // Keep the raw JSON until presence has been checked. The generated
        // type defaults an omitted cargo list to an empty one.
        let reply = scoped.query("spacemolt", "get_status", None).await?;
        let received = std::time::SystemTime::now();
        let raw = reply.structured_content.unwrap_or(reply.result);
        let status: crate::schema::V2GameState =
            serde_json::from_value(raw.clone()).map_err(|_| identity_changed())?;
        let location = status.location.ok_or_else(identity_changed)?;
        if !raw["cargo"].is_array()
            || !status.queue.is_some_and(|q| !q.has_pending)
            || status.riding.is_some()
            || location.in_transit == Some(true)
            || location.transit_type.is_some()
            || location.transit_arrival_tick.is_some()
            || location.transit_dest_system_id.is_some()
            || location.transit_dest_poi_id.is_some()
            || location.system_id.trim().is_empty()
            || location.poi_id.trim().is_empty()
            || raw.get("tick").is_some_and(|t| !t.is_u64())
            || raw
                .get("credits")
                .is_some_and(|v| *v != raw["player"]["credits"])
            || raw["in_battle"] == true
            || raw["player"]["in_battle"] == true
        {
            return Err(identity_changed());
        }
        Ok(IdleStatus {
            account: self.clone(),
            identity,
            epoch,
            revision,
            wallet,
            raw,
            received,
        })
    }

    /// Apply the five core sections together to the same idle account. The
    /// owner publishes the returned snapshot directly, without a second read.
    pub fn commit_idle_status(&self, read: IdleStatus, player: &str) -> Option<StateCache> {
        if !self.same_handle(&read.account) {
            return None;
        }
        let mut inner = self.inner.lock().expect("account");
        let ship = inner.cache.ship().ok()??.id?;
        if !inner.status_idle()
            || !read.identity.matches(&inner)
            || read.epoch != inner.socket_epoch
            || read.wallet != inner.wallet.revision
            || read.revision != inner.cache.revision()
            || player.trim().is_empty()
            || ship.trim().is_empty()
            || read.raw["player"]["id"] != player
            || read.raw["ship"]["id"] != ship
            || inner.cache.player().ok()??.id.as_deref() != Some(player)
            || !inner.matches_player(&read.raw)
        {
            return None;
        }
        let candidate = inner.cache.with_idle_core(&read.raw, read.received)?;
        inner.cache = candidate;
        inner.wallet.revision = inner.wallet.revision.wrapping_add(1);
        inner.wallet.pending = false;
        apply_silent_subscription_drops(&mut inner);
        Some(inner.cache.clone())
    }
}
