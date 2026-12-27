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
    cache: MarketCache,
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
            cache: MarketCache::default(),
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
        let Some(book) = self.cache.book(&u.base_id) else {
            return;
        };
        if u.tick < book.tick {
            return;
        }
        let base = u.base_id.clone();
        self.cache.apply_update(u);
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
            failed: HashMap::new(),
            books: vec![],
        };
        for id in bases {
            if self.missing(id) {
                out.pending += 1;
            } else if let Some((_, code)) = self.failed.get(id) {
                out.failed.insert(id.clone(), code.clone());
            } else if self.changed[id] > after {
                let b = self.cache.book(id).expect("seeded book");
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
                    f.cache.seed(snapshot);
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
