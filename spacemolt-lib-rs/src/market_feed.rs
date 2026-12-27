//! Public order books on one authenticated socket, isolated from the local
//! owner cache (which also participates in trading authorization).
use super::*;
use crate::commands::{MarketItemBook, SpacemoltMarketSubscribeMarketParams};
use crate::state::MarketItem;
use tokio::sync::watch;

#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MarketFeed {
    pub epoch: String,
    pub cursor: u64,
    pub pending: usize,
    /// Requested books currently serving a docked station watcher.
    pub shared_bases: Vec<String>,
    pub failed: HashMap<String, String>,
    pub books: Vec<PublicBook>,
}

#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublicBook {
    pub base_id: String,
    pub tick: i64,
    pub items: Vec<MarketItemBook>,
}

pub(super) struct Feed {
    epoch: String,
    cache: HashMap<String, Arc<Mutex<MarketCache>>>,
    changed: HashMap<String, u64>,
    failed: HashMap<String, (Instant, String)>,
    revision: watch::Sender<u64>,
    seeding: Option<(String, bool)>,
    gate: Arc<tokio::sync::Mutex<()>>,
    next: Instant,
    pub(super) location: u64,
}
impl Default for Feed {
    fn default() -> Self {
        Self {
            epoch: Uuid::new_v4().to_string(),
            cache: HashMap::new(),
            changed: HashMap::new(),
            failed: HashMap::new(),
            revision: watch::channel(0).0,
            seeding: None,
            gate: Default::default(),
            next: Instant::now(),
            location: 0,
        }
    }
}
impl Feed {
    fn bump(&mut self, base: String) {
        let n = *self.revision.borrow() + 1;
        self.changed.insert(base, n);
        self.revision.send_replace(n);
    }

    pub(super) fn update(&mut self, u: NotificationMarketUpdate) {
        if u.tick < 0 {
            return;
        }
        if let Some((base, dirty)) = &mut self.seeding {
            if base == &u.base_id {
                *dirty = true;
            }
        }
        let Some(cache) = self.cache.get(&u.base_id) else {
            return;
        };
        let mut cache = cache.lock().expect("market");
        if u.tick < cache.book(&u.base_id).expect("seeded").tick {
            return;
        }
        let base = u.base_id.clone();
        cache.apply_update(u);
        drop(cache);
        self.bump(base);
    }

    fn missing(&self, base: &str) -> bool {
        !self.changed.contains_key(base)
            && self
                .failed
                .get(base)
                .is_none_or(|(until, _)| Instant::now() >= *until)
    }

    fn read(&self, bases: &[String], after: u64) -> MarketFeed {
        let mut out = MarketFeed {
            epoch: self.epoch.clone(),
            cursor: *self.revision.borrow(),
            pending: 0,
            shared_bases: bases
                .iter()
                .filter(|id| self.cache.get(*id).is_some_and(|c| Arc::weak_count(c) > 0))
                .cloned()
                .collect(),
            failed: HashMap::new(),
            books: vec![],
        };
        for id in bases {
            if self.missing(id) {
                out.pending += 1;
            } else if let Some((_, code)) = self.failed.get(id) {
                out.failed.insert(id.clone(), code.clone());
            } else if self.changed[id] > after {
                let cache = self.cache[id].lock().expect("market");
                let b = cache.book(id).expect("seeded book");
                out.books.push(PublicBook {
                    base_id: id.clone(),
                    tick: b.tick,
                    items: b
                        .items
                        .values()
                        .filter_map(|item| {
                            let (MarketItem::Snapshot(i) | MarketItem::Update(i)) = item;
                            (!i.buy_orders.is_empty() || !i.sell_orders.is_empty())
                                .then(|| i.clone())
                        })
                        .collect(),
                });
            }
        }
        out
    }
}

impl AccountInner {
    pub(super) fn shared_book(&self, base: &str) -> Option<Arc<Mutex<MarketCache>>> {
        let (id, cache) = self.shared_market.as_ref()?;
        (id == base).then(|| cache.upgrade()).flatten()
    }

    pub(super) fn has_market_coverage(&self, base: &str) -> bool {
        (self.market_seed_generation == Some(self.generation)
            && self.market_subscribed
            && self.subscribed_market_base_id.as_deref() == Some(base))
            || self.shared_book(base).is_some()
    }

    fn feed_ready(&self, player: &str) -> bool {
        self.authenticated
            && self.pending_auth.is_none()
            && !self.reconnecting
            && self.socket.is_some()
            && self.last_closed != self.socket_epoch
            && self.player_id() == Some(player)
            && location_string(self, "docked_at").is_some_and(|b| !b.is_empty())
    }
}

impl Account {
    /// Only successfully seeded books on a live socket qualify.
    pub fn covers_market(&self, base: &str) -> bool {
        let a = self.inner.lock().expect("account");
        a.feed.cache.contains_key(base) && a.player_id().is_some_and(|p| a.feed_ready(p))
    }

    pub fn shares_market(&self, base: &str) -> bool {
        self.inner
            .lock()
            .expect("account")
            .shared_book(base)
            .is_some()
    }

    /// A weak reference expires with the source epoch and cannot keep an abandoned connection alive.
    pub async fn prefer_market_feed(
        &self,
        base: &str,
        source: &Account,
    ) -> Result<(), ClientError> {
        let weak = {
            let a = source.inner.lock().expect("account");
            if !a.player_id().is_some_and(|p| a.feed_ready(p)) {
                return Err(identity_changed());
            }
            Arc::downgrade(a.feed.cache.get(base).ok_or_else(identity_changed)?)
        };
        let ticket = {
            let mut a = self.inner.lock().expect("account");
            if location_string(&a, "docked_at").as_deref() != Some(base) || weak.strong_count() == 0
            {
                return Err(identity_changed());
            }
            if !a.market_subscribed || a.subscribed_market_base_id.as_deref() != Some(base) {
                a.shared_market = Some((base.to_owned(), weak));
                return Ok(());
            }
            a.begin_subscription(true)
        };
        // Never cancel the observer's own wire subscription, or unrelated bases.
        if !self.same_handle(source) {
            self.commands()
                .spacemolt_market()
                .unsubscribe_market(Some(
                    crate::commands::SpacemoltMarketUnsubscribeMarketParams {
                        base_id: Some(base.to_owned()),
                    },
                ))
                .await?;
        }
        let mut a = self.inner.lock().expect("account");
        if !a.valid_subscription(true, ticket, false) {
            return Err(identity_changed());
        }
        a.shared_market = Some((base.to_owned(), weak));
        a.market_cache.drop(base);
        a.market_subscribed = false;
        a.subscribed_market_base_id = None;
        a.market_seed_generation = None;
        Ok(())
    }

    /// Reconcile one missing subscription per call. Repeat with the returned
    /// epoch/cursor to follow changes. A new connection always starts empty.
    pub async fn market_feed(
        &self,
        player: &str,
        bases: &[String],
        epoch: &str,
        after: u64,
        wait: Duration,
    ) -> Result<MarketFeed, ClientError> {
        let gate = self.inner.lock().expect("account").feed.gate.clone();
        let guard = gate.lock().await;
        let (session, cursor, seed, mut rx) = {
            let mut a = self.inner.lock().expect("account");
            if !a.feed_ready(player) {
                return Err(identity_changed());
            }
            if a.feed.location != a.cache.location_epoch {
                a.feed = Feed {
                    location: a.cache.location_epoch,
                    ..Default::default()
                };
            }
            // Adopt a live subscription at our own dock without sending a
            // second subscribe. The local watcher can then release its cache.
            if let Some(id) = a.subscribed_market_base_id.clone() {
                if bases.contains(&id)
                    && a.market_seed_generation == Some(a.generation)
                    && a.market_cache.book(&id).is_some()
                    && !a.feed.cache.contains_key(&id)
                {
                    let cache = a.market_cache.clone();
                    a.feed.cache.insert(id.clone(), Arc::new(Mutex::new(cache)));
                    a.feed.failed.remove(&id);
                    a.feed.bump(id);
                }
            }
            let f = &mut a.feed;
            let cursor = if f.epoch == epoch && after <= *f.revision.borrow() {
                after
            } else {
                0
            };
            let seed = bases.iter().find(|id| f.missing(id)).cloned();
            if let Some(id) = &seed {
                if Instant::now() < f.next {
                    return Ok(f.read(bases, cursor));
                }
                f.next = Instant::now() + Duration::from_millis(500);
                f.seeding = Some((id.clone(), false));
            }
            (f.epoch.clone(), cursor, seed, f.revision.subscribe())
        };
        if let Some(id) = seed {
            let result = self
                .without_rate_limit_retries()
                .commands()
                .spacemolt_market()
                .subscribe_market(Some(SpacemoltMarketSubscribeMarketParams {
                    base_id: Some(id.clone()),
                }))
                .await;
            let mut a = self.inner.lock().expect("account");
            if !a.feed_ready(player) || a.feed.epoch != session {
                return Err(identity_changed());
            }
            let f = &mut a.feed;
            // A snapshot has no tick. Never overwrite a racing change with it.
            if f.seeding.take() != Some((id.clone(), false)) {
                return Ok(f.read(bases, cursor));
            }
            match result {
                Ok(r) => {
                    let snapshot = r.into_typed().map_err(|_| identity_changed())?;
                    if snapshot.base_id != id {
                        return Err(identity_changed());
                    }
                    let mut cache = MarketCache::default();
                    cache.seed(snapshot);
                    f.cache.insert(id.clone(), Arc::new(Mutex::new(cache)));
                    f.failed.remove(&id);
                    f.bump(id);
                }
                Err(e) => {
                    let (code, backoff) = match &e {
                        ClientError::Server(err) => (err.code.as_str(), err.retry_after()),
                        _ => ("unavailable", None),
                    };
                    let delay =
                        if matches!(code, "no_market" | "base_not_found" | "service_restricted") {
                            600
                        } else {
                            30
                        };
                    if code == "rate_limited" {
                        f.next = Instant::now()
                            + backoff
                                .unwrap_or(Duration::from_secs(5))
                                .min(Duration::from_secs(3600));
                    }
                    f.failed.insert(
                        id,
                        (Instant::now() + Duration::from_secs(delay), code.into()),
                    );
                }
            }
            return Ok(f.read(bases, cursor));
        }
        drop(guard);
        if session == epoch && *rx.borrow() == after {
            let _ = tokio::time::timeout(wait, rx.changed()).await;
        }
        let a = self.inner.lock().expect("account");
        if !a.feed_ready(player) || a.feed.epoch != session {
            return Err(identity_changed());
        }
        Ok(a.feed.read(bases, cursor))
    }
}
