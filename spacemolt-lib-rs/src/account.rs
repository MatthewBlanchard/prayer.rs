//! A single authenticated SpaceMolt connection.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tokio::sync::{oneshot, Semaphore};
use tracing::{info, warn};
use uuid::Uuid;

use crate::actions::{find_action_parts, ActionKind};
use crate::auth::{mint_ws_token, AuthCredentials, ClerkHttpClient, ReqwestClerkHttpClient};
use crate::commands::{CommandFuture, Commands, SpacemoltFactionInfoParams, SpacemoltIntelQueryIntelParams, SpacemoltMarketViewMarketParams, TypedQueryResult};
use crate::errors::{
    retry_after_ms_from_close, ClientError, ConnectionClosedError, SpacemoltError,
    CLOSE_CODE_AUTH_TIMEOUT, CLOSE_CODE_SESSION_REPLACED,
};
use crate::events::{EventStream, ListenerId, TypedEmitter};
use crate::protocol::{
    InboundFrame, MutationAck, MutationResult, QueryResult, RawFrame, RegisteredPayload,
    StateSection, WelcomePayload,
};
use crate::schema::{
    FactionInfoResponse, IntelPage, MarketDepthResponse, NotificationMarketUpdate,
    NotificationObservationUpdate, NotificationRefueledBy, StorageResponse,
    SubscribeMarketResponse, SubscribeObservationResponse, V2GameStateCargoItem,
    V2GameStateLocation, V2GameStatePlayer, V2GameStateShip, V2GameStateSkillsValue,
};
use crate::state::{MarketBook, MarketCache, ObservationCache, ObservationView, StateCache};
use crate::transport::correlator::Correlator;
use crate::transport::socket::{SocketCallbacks, SocketFactory, SocketHandle, TokioWebSocketFactory};

#[path = "idle_status.rs"]
mod idle_status;
#[path = "market_feed.rs"]
mod market_feed;
pub use market_feed::{MarketFeed, PublicBook};
use market_feed::Feed;
pub use idle_status::IdleStatus;

/// Reconnect options for an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectOptions {
    pub max_retries: Option<u64>,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
}

impl Default for ReconnectOptions {
    fn default() -> Self { Self { max_retries: None, base_delay_ms: 1_000, max_delay_ms: 30_000 } }
}

/// Account construction options.
#[derive(Clone)]
pub struct AccountOptions {
    pub url: String,
    pub seed_state: bool,
    pub max_rate_limit_retries: u32,
    pub id: Option<String>,
    pub connect_timeout_ms: u64,
    pub query_timeout_ms: u64,
    pub mutation_timeout_ms: u64,
    pub fast_mutation_timeout_ms: u64,
    pub reconnect: Option<ReconnectOptions>,
    pub credentials: Option<AuthCredentials>,
    pub clerk_http_client: Option<Arc<dyn ClerkHttpClient>>,
}

impl Default for AccountOptions {
    fn default() -> Self {
        Self {
            url: "wss://game.spacemolt.com/ws/v2".to_string(),
            seed_state: true,
            max_rate_limit_retries: 5,
            id: None,
            connect_timeout_ms: 15_000,
            query_timeout_ms: 15_000,
            mutation_timeout_ms: 600_000,
            fast_mutation_timeout_ms: 180_000,
            reconnect: None,
            credentials: None,
            clerk_http_client: None,
        }
    }
}

type AccountFuture<T> = Pin<Box<dyn Future<Output = Result<T, ClientError>> + Send>>;
type StateChangeHandler = Arc<dyn Fn(&[StateSection]) + Send + Sync>;
type ReconnectedHandler = Arc<dyn Fn() + Send + Sync>;
type DisconnectedHandler = Arc<dyn Fn(ConnectionClosedError) + Send + Sync>;
type ReceiptSink = Arc<dyn Fn(&RawFrame) + Send + Sync>;

const TRANSIT_ACTIONS: &[&str] = &["spacemolt/jump", "spacemolt/travel"];
const CARGO_SHIP: &[StateSection] = &[StateSection::Cargo, StateSection::Ship];

#[derive(Clone, Copy)]
struct ReconciliationPolicy { sections: &'static [StateSection] }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageTarget { Personal, Faction }

// SPACEMOLT_INCOMPLETE_DELTA_WORKAROUND: these mutations omit updated cargo/ship sections.
fn reconciliation_policy(tool: &str, action: &str) -> Option<ReconciliationPolicy> {
    matches!(
        (tool, action),
        ("spacemolt", "sell" | "buy")
            | ("spacemolt_market", "create_sell_order" | "create_buy_order")
            | ("spacemolt_storage", "deposit" | "withdraw")
    )
    .then_some(ReconciliationPolicy { sections: CARGO_SHIP })
}

/// Username/password login parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginParams { pub username: String, pub password: String }

/// Account registration parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterParams { pub username: String, pub empire: String, pub registration_code: String }

/// Credentials and initial state returned by registration.
#[derive(Debug, Clone, PartialEq)]
pub struct RegisterResult { pub password: String, pub player_id: String, pub state: Value }

/// A single SpaceMolt account.
#[derive(Clone)]
pub struct Account {
    immediate_group: Option<Uuid>,
    receipt: Option<(String, ReceiptSink)>,
    opts: AccountOptions,
    inner: Arc<Mutex<AccountInner>>,
    socket_factory: Option<Arc<dyn SocketFactory>>,
    market_read: Option<Arc<MarketRead>>,
    query_identity: Option<PlayerIdentityVersion>,
    query_grant: Option<Arc<Mutex<Instant>>>,
}

#[derive(Clone)]
struct MarketRead { player: String, poi: String, base: String, generation: u64 }

#[derive(Default)]
struct WalletSync { revision: u64, pending: bool, last_fill: i64, retry_at: Option<Instant> }

impl WalletSync {
    fn invalidate(&mut self) { self.pending = true; self.revision = self.revision.wrapping_add(1); }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SubscriptionTicket { socket: u64, login: u64, location: u64, request: u64, updates: u64 }

#[derive(Default)]
struct SubscriptionClock { request: u64, updates: u64 }

fn decode_push<T: DeserializeOwned>(kind: &str, mut payload: Value) -> Option<T> {
    if kind == "refueled_by" && payload.get("tick").is_some() {
        payload.get("tick")?.as_u64()?;
        payload.as_object_mut()?.remove("tick");
    }
    serde_json::from_value(payload).ok()
}

struct AccountInner {
    receipts: HashMap<String, ReceiptSink>,
    socket_epoch: u64,
    last_closed: u64,
    generation: u64,
    wallet: WalletSync,
    cache: StateCache,
    correlator: Correlator,
    emitter: TypedEmitter,
    socket: Option<Arc<dyn SocketHandle>>,
    welcome: Option<WelcomePayload>,
    welcome_waiter: Option<oneshot::Sender<WelcomePayload>>,
    authenticated: bool,
    login_payload: Option<Value>,
    pending_auth: Option<PendingAuth>,
    state_listeners: Vec<StateChangeHandler>,
    reconnected_listeners: Vec<ReconnectedHandler>,
    reconnecting_listeners: Vec<Arc<dyn Fn(u64) + Send + Sync>>,
    disconnected_listeners: Vec<DisconnectedHandler>,
    feed: Feed,
    shared_market: Option<(String, Weak<Mutex<MarketCache>>)>,
    market_clock: SubscriptionClock,
    observation_clock: SubscriptionClock,
    market_cache: MarketCache,
    market_subscribed: bool,
    market_seed_generation: Option<u64>,
    subscribed_market_base_id: Option<String>,
    observation_cache: ObservationCache,
    observation_subscribed: bool,
    observation_active_scan: bool,
    subscribed_observation_poi_id: Option<String>,
    mutation_slot: Arc<Semaphore>,
    pending_buy: Option<(Uuid, Weak<MutationPermit>)>,
    reconnecting: bool,
    storage_epochs: HashMap<(String, String), u64>,
    storage_cache: HashMap<(String, String), StorageResponse>,
}

impl Default for AccountInner {
    fn default() -> Self {
        Self {
            receipts: HashMap::new(),
            socket_epoch: 0,
            last_closed: u64::MAX,
            generation: 0,
            wallet: WalletSync::default(),
            cache: StateCache::default(),
            correlator: Correlator::default(),
            emitter: TypedEmitter::default(),
            socket: None,
            welcome: None,
            welcome_waiter: None,
            authenticated: false,
            login_payload: None,
            pending_auth: None,
            state_listeners: Vec::new(),
            reconnected_listeners: Vec::new(),
            reconnecting_listeners: Vec::new(),
            disconnected_listeners: Vec::new(),
            feed: Feed::default(),
            shared_market: None,
            market_clock: SubscriptionClock::default(),
            observation_clock: SubscriptionClock::default(),
            market_cache: MarketCache::default(),
            market_subscribed: false,
            market_seed_generation: None,
            subscribed_market_base_id: None,
            observation_cache: ObservationCache::default(),
            observation_subscribed: false,
            observation_active_scan: false,
            subscribed_observation_poi_id: None,
            mutation_slot: Arc::new(Semaphore::new(1)),
            pending_buy: None,
            reconnecting: false,
            storage_epochs: HashMap::new(),
            storage_cache: HashMap::new(),
        }
    }
}

/// Identifies a continuous player, faction and rank within one account handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerIdentityVersion { connection: u64, player: u64 }

impl PlayerIdentityVersion {
    fn matches(self, inner: &AccountInner) -> bool {
        inner.authenticated && inner.generation == self.connection && inner.cache.identity_version == self.player
    }
}

/// Sole owner of one continuously verified intel authorization.
pub struct IntelGrant { deadline: Arc<Mutex<Instant>> }

impl IntelGrant {
    pub fn new(until: Instant) -> Self { Self { deadline: Arc::new(Mutex::new(until)) } }
    pub fn renew(&mut self, until: Instant) -> bool {
        let mut deadline = self.deadline.lock().expect("intel grant");
        let now = Instant::now();
        if now >= *deadline || now >= until { return false; }
        *deadline = until;
        true
    }
    pub fn is_current(&self) -> bool { Instant::now() < *self.deadline.lock().expect("intel grant") }
    pub fn revoke(&mut self) { *self.deadline.lock().expect("intel grant") = Instant::now(); }
}

impl Drop for IntelGrant { fn drop(&mut self) { self.revoke(); } }

/// One queued read. Holding this token keeps neither the account nor the query alive.
pub struct ScopedQuery {
    mutation: bool,
    grant: Option<Arc<Mutex<Instant>>>,
    inner: Weak<Mutex<AccountInner>>,
    version: Option<PlayerIdentityVersion>,
    epoch: u64,
    market: Option<Arc<MarketRead>>,
    request_id: String,
}

impl ScopedQuery {
    /// After transport readiness, commit the frame synchronously if still authorized.
    pub fn dispatch<T>(self, send: impl FnOnce() -> T) -> Option<T> {
        let account = self.inner.upgrade()?;
        let mut inner = account.lock().expect("account");
        if !inner.is_live_epoch(self.epoch) { return None; }
        if self.mutation {
            return inner.correlator.has_live_mutation(&self.request_id).then(send);
        }
        let invalid = self.version.is_some_and(|v| !v.matches(&inner))
            || self.market.as_ref().is_some_and(|m| {
                !inner.authenticated
                    || inner.generation != m.generation
                    || inner.mutation_slot.available_permits() == 0
                    || inner.cache.location().ok().flatten().is_none_or(|l| l.poi_id.as_ref() != Some(&m.poi) || l.docked_at.as_ref() != Some(&m.base))
                    || inner.cache.player().ok().flatten().and_then(|p| p.id) != Some(m.player.clone())
                    || !inner.has_market_coverage(&m.base)
            });
        if invalid {
            inner.correlator.reject_query(&self.request_id, identity_changed());
            return None;
        }
        if !inner.correlator.has_live_query(&self.request_id) { return None; }
        let deadline = self.grant.as_ref().map(|g| g.lock().expect("intel grant"));
        if deadline.as_deref().is_some_and(|at| Instant::now() >= *at) {
            inner.correlator.reject_query(&self.request_id, grant_expired());
            return None;
        }
        Some(send())
    }
}

struct QueryRegistration { inner: Arc<Mutex<AccountInner>>, request_id: String }
impl Drop for QueryRegistration {
    fn drop(&mut self) { self.inner.lock().expect("account").correlator.cancel(&self.request_id); }
}

struct MutationPermit { epoch: u64, _slot: tokio::sync::OwnedSemaphorePermit }

struct PendingAuth { request_id: String, registered: Option<RegisteredPayload>, tx: PendingAuthTx }
enum PendingAuthTx {
    Login(oneshot::Sender<Result<Value, ClientError>>),
    Register(oneshot::Sender<Result<RegisterResult, ClientError>>),
}
impl PendingAuth {
    fn reject(self, err: ClientError) {
        match self.tx {
            PendingAuthTx::Login(tx) => { let _ = tx.send(Err(err)); }
            PendingAuthTx::Register(tx) => { let _ = tx.send(Err(err)); }
        }
    }
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account").field("id", &self.opts.id).field("url", &self.opts.url).finish_non_exhaustive()
    }
}

impl Account {
    pub fn without_rate_limit_retries(&self) -> Self {
        let mut account = self.clone();
        account.opts.max_rate_limit_retries = 0;
        account
    }

    pub fn immediate_mutations(&self, group: Uuid) -> Self {
        let mut handle = self.without_rate_limit_retries();
        handle.immediate_group = Some(group);
        handle
    }

    pub fn tracked_mutation(&self, id: Uuid, sink: impl Fn(&RawFrame) + Send + Sync + 'static) -> Self {
        let mut handle = self.without_rate_limit_retries();
        handle.receipt = Some((id.to_string(), Arc::new(sink)));
        handle
    }

    pub fn new(opts: AccountOptions) -> Self {
        Self::with_socket_factory(opts, Arc::new(TokioWebSocketFactory))
    }

    pub fn with_socket_factory(opts: AccountOptions, socket_factory: Arc<dyn SocketFactory>) -> Self {
        Self {
            opts,
            inner: Arc::new(Mutex::new(AccountInner::default())),
            market_read: None,
            query_identity: None,
            immediate_group: None,
            receipt: None,
            query_grant: None,
            socket_factory: Some(socket_factory),
        }
    }

    pub fn id(&self) -> Option<&str> { self.opts.id.as_deref() }
    pub fn same_handle(&self, other: &Account) -> bool { Arc::ptr_eq(&self.inner, &other.inner) }
    pub fn state(&self) -> StateCache { self.inner.lock().expect("account").cache.clone() }
    pub fn welcome(&self) -> Option<WelcomePayload> { self.inner.lock().expect("account").welcome.clone() }
    pub fn authenticated(&self) -> bool { self.inner.lock().expect("account").authenticated }
    pub fn login_payload(&self) -> Option<Value> { self.inner.lock().expect("account").login_payload.clone() }

    pub fn state_snapshot(&self) -> Value {
        let inner = self.inner.lock().expect("account");
        Value::Object(inner.cache.raw_snapshot().map(|(k, v)| (k.as_str().to_string(), v.clone())).collect())
    }

    pub fn ready(&self) -> bool {
        let inner = self.inner.lock().expect("account");
        inner.authenticated && inner.socket.is_some() && inner.pending_auth.is_none()
            && !inner.reconnecting && inner.last_closed != inner.socket_epoch
    }

    pub async fn connect(&self) -> Result<(), ClientError> {
        let Some(factory) = self.socket_factory.as_ref() else {
            return Err(ClientError::NotImplemented("WebSocket socket implementation is not ported yet"));
        };
        let (epoch, old) = {
            let mut inner = self.inner.lock().expect("account");
            inner.receipts.clear();
            inner.pending_buy = None;
            inner.mutation_slot.close();
            inner.mutation_slot = Arc::new(Semaphore::new(1));
            inner.correlator.reject_all_connection_closed(ConnectionClosedError::new("socket replaced", None, None));
            inner.socket_epoch = inner.socket_epoch.wrapping_add(1);
            inner.clear_ephemeral_caches();
            inner.wallet.revision = inner.wallet.revision.wrapping_add(1);
            inner.wallet.retry_at = None;
            inner.authenticated = false;
            inner.welcome = None;
            (inner.socket_epoch, inner.socket.take())
        };
        if let Some(old) = old { old.close(); }
        let weak = Arc::downgrade(&self.inner);
        let for_close = self.clone();
        let callbacks = SocketCallbacks::new(move |f| route_frame(&weak, epoch, f), move |e| for_close.handle_close(epoch, e));
        let socket = tokio::time::timeout(
            Duration::from_millis(self.opts.connect_timeout_ms),
            factory.connect(self.opts.url.clone(), callbacks),
        )
        .await
        .map_err(|_| ClientError::Timeout("socket open timed out".into()))??;
        let mut inner = self.inner.lock().expect("account");
        if !inner.is_live_epoch(epoch) {
            drop(inner);
            socket.close();
            return Err(closed_err("socket superseded"));
        }
        inner.generation = inner.generation.wrapping_add(1);
        inner.socket = Some(socket);
        Ok(())
    }

    pub fn close(&self) {
        let socket = self.inner.lock().expect("account").socket.clone();
        if let Some(socket) = socket { socket.close(); }
    }

    async fn run_reconnect_steps(&self, credentials: AuthCredentials) -> Result<(), ClientError> {
        self.connect().await?;
        self.wait_for_welcome().await?;
        self.authenticate(credentials).await?;
        self.restore_subscriptions().await
    }

    pub async fn reconnect_once(&self) -> Result<(), ClientError> {
        let credentials = self.opts.credentials.clone().ok_or_else(|| server_err("missing_credentials", "reconnect_once requires credentials"))?;
        self.run_reconnect_steps(credentials).await?;
        let listeners = self.inner.lock().expect("account").reconnected_listeners.clone();
        emit_reconnected(&listeners);
        Ok(())
    }

    pub async fn wait_for_welcome(&self) -> Result<WelcomePayload, ClientError> {
        let rx = {
            let mut inner = self.inner.lock().expect("account");
            if let Some(welcome) = inner.welcome.clone() { return Ok(welcome); }
            let (tx, rx) = oneshot::channel();
            inner.welcome_waiter = Some(tx);
            rx
        };
        match tokio::time::timeout(Duration::from_millis(self.opts.connect_timeout_ms), rx).await {
            Ok(Ok(welcome)) => Ok(welcome),
            Ok(Err(_)) => Err(closed_err("connection closed before welcome")),
            Err(_) => {
                self.inner.lock().expect("account").welcome_waiter.take();
                self.close();
                Err(ClientError::Timeout(format!("No welcome frame received within {}ms", self.opts.connect_timeout_ms)))
            }
        }
    }

    pub fn on<F: Fn(&Value) + Send + Sync + 'static>(&self, kind: impl Into<String>, handler: F) -> ListenerId {
        self.inner.lock().expect("account").emitter.on(kind, handler)
    }

    pub fn on_typed<T: DeserializeOwned + 'static, F: Fn(&T) + Send + Sync + 'static>(&self, kind: impl Into<String>, handler: F) -> ListenerId {
        let kind = kind.into();
        self.on(kind.clone(), move |payload| { if let Some(d) = decode_push::<T>(&kind, payload.clone()) { handler(&d); } })
    }

    pub fn on_any<F: Fn(&RawFrame) + Send + Sync + 'static>(&self, handler: F) -> ListenerId {
        self.inner.lock().expect("account").emitter.on_any(handler)
    }
    pub fn off(&self, id: ListenerId) { self.inner.lock().expect("account").emitter.off(id); }
    pub fn events(&self, kind: impl Into<String>) -> EventStream<Value> { self.inner.lock().expect("account").emitter.stream(kind) }

    pub fn typed_events<T: DeserializeOwned + Send + 'static>(&self, kind: impl Into<String>) -> EventStream<T> {
        let kind = kind.into();
        let mut raw = self.events(kind.clone());
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(payload) = raw.recv().await {
                if let Some(decoded) = decode_push(&kind, payload) {
                    if tx.send(decoded).is_err() { break; }
                }
            }
        });
        rx
    }

    pub fn any_events(&self) -> EventStream<RawFrame> { self.inner.lock().expect("account").emitter.any_stream() }

    pub fn on_state_change<F: Fn(&[StateSection]) + Send + Sync + 'static>(&self, handler: F) {
        self.inner.lock().expect("account").state_listeners.push(Arc::new(handler));
    }
    pub fn on_reconnected<F: Fn() + Send + Sync + 'static>(&self, handler: F) {
        self.inner.lock().expect("account").reconnected_listeners.push(Arc::new(handler));
    }
    pub fn on_reconnecting<F: Fn(u64) + Send + Sync + 'static>(&self, handler: F) {
        self.inner.lock().expect("account").reconnecting_listeners.push(Arc::new(handler));
    }
    pub fn on_disconnected<F: Fn(ConnectionClosedError) + Send + Sync + 'static>(&self, handler: F) {
        self.inner.lock().expect("account").disconnected_listeners.push(Arc::new(handler));
    }

    pub fn watched_market_generation(&self, player: &str, poi: &str, base: &str) -> Option<u64> {
        self.inner.try_lock().ok()?.watched_market_generation(player, poi, base)
    }

    fn scoped_read(&self, version: PlayerIdentityVersion, grant: Option<&IntelGrant>) -> Commands {
        let mut scoped = self.without_rate_limit_retries();
        scoped.query_identity = Some(version);
        scoped.query_grant = grant.map(|g| g.deadline.clone());
        Commands::new(scoped)
    }

    pub fn local_depth_once(&self, version: PlayerIdentityVersion, item: String) -> CommandFuture<TypedQueryResult<MarketDepthResponse>> {
        self.scoped_read(version, None).spacemolt_market().view_market_depth(Some(SpacemoltMarketViewMarketParams {
            base_id: None, item_id: Some(item), since: None, category: None, company_store: None,
        }))
    }

    pub fn own_faction_info_once(&self, version: PlayerIdentityVersion) -> CommandFuture<TypedQueryResult<FactionInfoResponse>> {
        self.scoped_read(version, None).spacemolt_faction().info(Some(SpacemoltFactionInfoParams {
            limit: None, offset: None, id: None,
        }))
    }

    pub fn query_intel_page_once(&self, version: PlayerIdentityVersion, grant: &IntelGrant, params: SpacemoltIntelQueryIntelParams) -> CommandFuture<TypedQueryResult<IntelPage>> {
        self.scoped_read(version, Some(grant)).spacemolt_intel().query_intel_page(Some(params))
    }

    pub fn view_market_once(&self, player: &str, poi: &str, base: &str, generation: u64, item: &str) -> CommandFuture<TypedQueryResult<MarketDepthResponse>> {
        let mut scoped = self.without_rate_limit_retries();
        scoped.market_read = Some(Arc::new(MarketRead { player: player.into(), poi: poi.into(), base: base.into(), generation }));
        scoped.commands().spacemolt_market().view_market_depth(Some(SpacemoltMarketViewMarketParams {
            base_id: None, item_id: Some(item.into()), since: None, category: None, company_store: None,
        }))
    }

    pub fn subscribe_market(&self) -> AccountFuture<Value> {
        let ticket = self.inner.lock().expect("account").begin_subscription(true);
        let query = self.query("spacemolt_market", "subscribe_market", None);
        let account = self.clone();
        Box::pin(async move {
            let snapshot = query.await?.structured_content.unwrap_or(Value::Null);
            if !snapshot.is_null() { account.seed_market_subscription(&snapshot, ticket)?; }
            Ok(snapshot)
        })
    }

    pub fn market(&self, base_id: &str) -> Option<MarketBook> {
        let a = self.inner.lock().expect("account");
        if let Some(cache) = a.shared_book(base_id) {
            return cache.lock().expect("market").book(base_id).cloned();
        }
        a.market_cache.book(base_id).cloned()
    }
    pub fn market_subscribed(&self) -> bool { self.inner.lock().expect("account").market_subscribed }

    pub fn subscribe_observation(&self, active_scan: bool) -> AccountFuture<Value> {
        let payload = active_scan.then(|| json!({ "active_scan": true }));
        let ticket = self.inner.lock().expect("account").begin_subscription(false);
        let query = self.query("spacemolt", "subscribe_observation", payload);
        let account = self.clone();
        Box::pin(async move {
            let snapshot = query.await?.structured_content.unwrap_or(Value::Null);
            if !snapshot.is_null() { account.seed_observation_subscription(&snapshot, active_scan, ticket)?; }
            Ok(snapshot)
        })
    }

    pub fn observation(&self) -> Option<ObservationView> { self.inner.lock().expect("account").observation_cache.current().cloned() }
    pub fn observation_subscribed(&self) -> bool { self.inner.lock().expect("account").observation_subscribed }
    pub fn observation_active_scan(&self) -> bool { self.inner.lock().expect("account").observation_active_scan }

    pub fn shared_location(&self) -> Option<Arc<V2GameStateLocation>> {
        self.inner.lock().expect("account").cache.shared_location().ok().flatten()
    }

    /// Match a subscription candidate without copying nearby contacts or other sections.
    pub fn at_poi(&self, poi: &str, require_docked: bool) -> bool {
        self.shared_location().is_some_and(|location| {
            location.poi_id.as_deref() == Some(poi) && (!require_docked || location.docked_at.is_some())
        })
    }

    pub fn cached_username(&self) -> Option<String> {
        self.inner.lock().expect("account").cache.shared_player().ok()??.username.clone()
    }

    pub fn player(&self) -> Option<V2GameStatePlayer> { self.state().player().ok().flatten() }
    pub fn ship(&self) -> Option<V2GameStateShip> { self.state().ship().ok().flatten() }
    pub fn location(&self) -> Option<V2GameStateLocation> { self.shared_location().map(|l| (*l).clone()) }
    pub fn cargo(&self) -> Option<Vec<V2GameStateCargoItem>> { self.state().cargo().ok().flatten() }
    pub fn skills(&self) -> Option<HashMap<String, V2GameStateSkillsValue>> { self.state().skills().ok().flatten() }
    pub fn credits(&self) -> Option<i64> { self.state().credits() }
    pub fn has_pending_action(&self) -> bool { self.state().has_pending_action() }

    pub fn authenticated_player(&self) -> Option<(V2GameStatePlayer, PlayerIdentityVersion)> {
        let (player, version) = self.shared_authenticated_player()?;
        Some(((*player).clone(), version))
    }

    /// Read the immutable player and its matching identity under the same lock.
    /// Callers must still check the version before using a scoped result.
    pub fn shared_authenticated_player(&self) -> Option<(Arc<V2GameStatePlayer>, PlayerIdentityVersion)> {
        let inner = self.inner.lock().expect("account");
        if !inner.authenticated { return None; }
        Some((inner.cache.shared_player().ok()??, PlayerIdentityVersion { connection: inner.generation, player: inner.cache.identity_version }))
    }

    pub fn observe_exchange_fill(&self, id: i64) {
        let mut inner = self.inner.lock().expect("account");
        if id > inner.wallet.last_fill { inner.wallet.last_fill = id; inner.wallet.invalidate(); }
    }

    pub async fn reconcile_wallet(&self) -> Result<(), ClientError> {
        let (revision, epoch) = {
            let mut inner = self.inner.lock().expect("account");
            let now = Instant::now();
            if !inner.wallet.pending || inner.wallet.retry_at.is_some_and(|t| now < t) { return Ok(()); }
            inner.wallet.retry_at = Some(now + Duration::from_secs(15));
            (inner.wallet.revision, inner.socket_epoch)
        };
        let response = self.query("spacemolt", "get_player", None).await?;
        let state = response.structured_content.as_ref().unwrap_or(&response.result);
        let mut inner = self.inner.lock().expect("account");
        if inner.is_live_epoch(epoch) && inner.wallet.revision == revision {
            let changed = inner.apply_balance(state);
            if !changed.is_empty() { emit_state_change(&inner.state_listeners, &changed); }
        }
        Ok(())
    }

    pub fn refresh(&self) -> AccountFuture<Value> {
        let account = self.clone();
        Box::pin(async move {
            let (revision, epoch, wallet) = {
                let inner = account.inner.lock().expect("account");
                (inner.cache.revision(), inner.socket_epoch, inner.wallet.revision)
            };
            let snapshot = snapshot_from_result(account.query("spacemolt", "get_status", None).await?);
            if snapshot.is_object() {
                let (listeners, changed) = {
                    let mut inner = account.inner.lock().expect("account");
                    if !inner.is_live_epoch(epoch) {
                        return Ok(inner.cache.raw_snapshot().map(|(k, v)| (k.as_str().to_string(), v.clone())).collect());
                    }
                    if !inner.matches_player(&snapshot) { return Err(identity_changed()); }
                    let wallet_current = inner.wallet.revision == wallet;
                    let mut changed = inner.cache.seed_since(&snapshot, revision, wallet_current);
                    if changed.contains(&StateSection::Player) {
                        inner.wallet.revision = inner.wallet.revision.wrapping_add(1);
                        inner.wallet.pending = snapshot.pointer("/player/credits").and_then(Value::as_i64).is_none();
                    }
                    apply_silent_subscription_drops(&mut inner);
                    if changed.contains(&StateSection::Location) {
                        merge_changed(&mut changed, bridge_observation_to_location(&mut inner));
                    }
                    (inner.state_listeners.clone(), changed)
                };
                if !changed.is_empty() { emit_state_change(&listeners, &changed); }
            }
            Ok(account.state_snapshot())
        })
    }

    pub fn refresh_cargo(&self) -> AccountFuture<Value> {
        let account = self.clone();
        Box::pin(async move {
            account.refresh_sections(&[StateSection::Cargo]).await?;
            Ok(account.inner.lock().expect("account").cache.raw_cargo().cloned().unwrap_or(Value::Null))
        })
    }

    pub fn refresh_sections(&self, sections: &[StateSection]) -> AccountFuture<Vec<StateSection>> {
        let account = self.clone();
        let sections = sections.to_vec();
        Box::pin(async move {
            let mut refreshed = Vec::new();
            for section in sections {
                if refreshed.contains(&section) { continue; }
                let (action, returned): (&str, &[StateSection]) = match section {
                    StateSection::Player => ("get_player", &[StateSection::Player]),
                    StateSection::Ship | StateSection::Modules => ("get_ship", &[StateSection::Ship, StateSection::Modules]),
                    StateSection::Cargo => ("get_cargo", &[StateSection::Cargo]),
                    StateSection::Location => ("get_location", &[StateSection::Location]),
                    StateSection::Skills => ("get_skills", &[StateSection::Skills]),
                    StateSection::Queue => ("get_queue", &[StateSection::Queue]),
                    StateSection::Missions => ("get_active_missions", &[StateSection::Missions]),
                };
                let (wallet_rev, rev, epoch) = {
                    let inner = account.inner.lock().expect("account");
                    (inner.wallet.revision, inner.cache.revision(), inner.socket_epoch)
                };
                let snapshot = snapshot_from_result(account.query("spacemolt", action, None).await?);
                let (listeners, changed) = {
                    let mut inner = account.inner.lock().expect("account");
                    if !inner.is_live_epoch(epoch) { continue; }
                    let mut changed = Vec::new();
                    if inner.wallet.revision == wallet_rev && matches!(action, "get_ship" | "get_cargo" | "get_location") {
                        changed.extend(inner.apply_balance(&snapshot));
                    }
                    for &candidate in returned {
                        if inner.cache.section_revision(candidate) > rev { continue; }
                        if candidate == StateSection::Player && (inner.wallet.revision != wallet_rev || !inner.matches_player(&snapshot)) {
                            continue;
                        }
                        if let Some(value) = lean_section_value(candidate, &snapshot) {
                            if !inner.cache.accept_tick(candidate, snapshot.get("tick").and_then(Value::as_u64)) { continue; }
                            if candidate == StateSection::Player && value.get("credits").and_then(Value::as_i64).is_some() {
                                inner.wallet.revision = inner.wallet.revision.wrapping_add(1);
                                inner.wallet.pending = false;
                            }
                            changed.extend(inner.cache.replace_section(candidate, value, &format!("spacemolt/{action}")));
                        }
                    }
                    if changed.contains(&StateSection::Location) {
                        apply_silent_subscription_drops(&mut inner);
                        merge_changed(&mut changed, bridge_observation_to_location(&mut inner));
                    }
                    (inner.state_listeners.clone(), changed)
                };
                emit_state_change(&listeners, &changed);
                refreshed.extend(changed);
            }
            Ok(refreshed)
        })
    }

    pub fn refresh_storage(&self, target: StorageTarget, station_id: impl Into<String>) -> AccountFuture<StorageResponse> {
        let account = self.clone();
        let station_id = station_id.into();
        Box::pin(async move {
            let (key, sequence, epoch, identity, login) = {
                let mut inner = account.inner.lock().expect("account");
                let key = (inner.storage_owner_key(target).ok_or_else(identity_changed)?, station_id.clone());
                let next = inner.storage_epochs.entry(key.clone()).or_default();
                *next += 1;
                (key, *next, inner.socket_epoch, inner.cache.identity_version, inner.generation)
            };
            let target_name = match target { StorageTarget::Personal => "self", StorageTarget::Faction => "faction" };
            let raw = snapshot_from_result(
                account.query("spacemolt_storage", "view", Some(json!({ "target": target_name, "station_id": station_id }))).await?,
            );
            let view: StorageResponse = serde_json::from_value(raw).map_err(|e| server_err("invalid_storage_response", e.to_string()))?;
            let mut inner = account.inner.lock().expect("account");
            if !inner.is_live_epoch(epoch) || inner.generation != login || inner.storage_owner_key(target).as_ref() != Some(&key.0)
                || inner.cache.identity_version != identity || inner.storage_epochs.get(&key) != Some(&sequence)
            {
                return Err(identity_changed());
            }
            let valid = match (&view, target) {
                (StorageResponse::ViewStorageResponse(v), StorageTarget::Personal) => v.base_id == station_id,
                (StorageResponse::ViewFactionStorageResponse(v), StorageTarget::Faction) => {
                    v.base_id == station_id
                        && !v.faction_id.trim().is_empty()
                        && inner.cache.raw_section(StateSection::Player).and_then(|p| p.get("faction_id")).and_then(Value::as_str) == Some(v.faction_id.as_str())
                        && key.0 == format!("faction:{}", v.faction_id)
                }
                _ => false,
            };
            if !valid || station_id.trim().is_empty() { return Err(identity_changed()); }
            inner.storage_cache.insert(key, view.clone());
            Ok(view)
        })
    }

    pub fn storage(&self, target: StorageTarget, station_id: &str) -> Option<StorageResponse> {
        let inner = self.inner.lock().expect("account");
        let owner = inner.storage_owner_key(target)?;
        inner.storage_cache.get(&(owner, station_id.to_string())).cloned()
    }

    pub fn logout(&self) -> AccountFuture<()> {
        let account = self.clone();
        Box::pin(async move {
            let login = account.inner.lock().expect("account").generation;
            account.query("spacemolt_auth", "logout", None).await?;
            let mut inner = account.inner.lock().expect("account");
            if inner.generation != login { return Err(identity_changed()); }
            inner.generation = inner.generation.wrapping_add(1);
            inner.reset_identity();
            inner.authenticated = false;
            inner.login_payload = None;
            inner.seed_snapshot(&json!({}));
            Ok(())
        })
    }

    pub fn unsubscribe_market(&self) -> AccountFuture<()> {
        let account = self.clone();
        Box::pin(async move {
            let ticket = account.inner.lock().expect("account").begin_subscription(true);
            account.query("spacemolt_market", "unsubscribe_market", None).await?;
            let mut inner = account.inner.lock().expect("account");
            if !inner.valid_subscription(true, ticket, false) { return Err(identity_changed()); }
            if let Some(base) = inner.subscribed_market_base_id.take() { inner.market_cache.drop(&base); }
            inner.market_subscribed = false;
            inner.shared_market = None;
            inner.feed = Feed::default();
            Ok(())
        })
    }

    pub fn unsubscribe_observation(&self) -> AccountFuture<()> {
        let account = self.clone();
        Box::pin(async move {
            let ticket = account.inner.lock().expect("account").begin_subscription(false);
            account.query("spacemolt", "unsubscribe_observation", None).await?;
            let mut inner = account.inner.lock().expect("account");
            if !inner.valid_subscription(false, ticket, false) { return Err(identity_changed()); }
            inner.clear_observation();
            Ok(())
        })
    }

    fn seed_market_subscription(&self, snapshot: &Value, ticket: SubscriptionTicket) -> Result<(), ClientError> {
        let snapshot: SubscribeMarketResponse = serde_json::from_value(snapshot.clone()).map_err(|_| identity_changed())?;
        let mut inner = self.inner.lock().expect("account");
        if !inner.valid_subscription(true, ticket, true)
            || inner.subscribed_market_base_id.as_ref().is_some_and(|b| b != &snapshot.base_id)
            || !inner.matches_location("docked_at", &snapshot.base_id)
        {
            return Err(identity_changed());
        }
        let base_id = inner.market_cache.seed(snapshot);
        inner.market_subscribed = true;
        inner.market_seed_generation = Some(ticket.login);
        inner.subscribed_market_base_id = Some(base_id);
        Ok(())
    }

    fn seed_observation_subscription(&self, snapshot: &Value, active_scan: bool, ticket: SubscriptionTicket) -> Result<(), ClientError> {
        let snapshot: SubscribeObservationResponse = serde_json::from_value(snapshot.clone()).map_err(|_| identity_changed())?;
        let listeners = {
            let mut inner = self.inner.lock().expect("account");
            if !inner.valid_subscription(false, ticket, true)
                || inner.subscribed_observation_poi_id.as_ref().is_some_and(|p| p != &snapshot.poi_id)
                || !inner.matches_location("poi_id", &snapshot.poi_id)
                || !inner.matches_location("system_id", &snapshot.system_id)
            {
                return Err(identity_changed());
            }
            let view = inner.observation_cache.seed(snapshot);
            let (view_scan, view_poi) = (view.active_scan, view.poi_id.clone());
            inner.observation_subscribed = true;
            inner.observation_active_scan = active_scan || view_scan;
            inner.subscribed_observation_poi_id = view_poi;
            let changed = bridge_observation_to_location(&mut inner);
            (!changed.is_empty()).then(|| (inner.state_listeners.clone(), changed))
        };
        if let Some((listeners, changed)) = listeners { emit_state_change(&listeners, &changed); }
        Ok(())
    }

    pub fn login(&self, params: LoginParams) -> AccountFuture<Value> {
        let first = self.start_login_once(params.clone());
        let account = self.clone();
        let max_retries = self.opts.max_rate_limit_retries;
        Box::pin(retry_rate_limited(max_retries, first, move || account.start_login_once(params.clone())))
    }

    pub fn login_token(&self, token: impl Into<String>) -> AccountFuture<Value> {
        self.auth_action("login_token", json!({ "token": token.into() }))
    }

    fn start_login_once(&self, params: LoginParams) -> AccountFuture<Value> {
        self.auth_action("login", json!({ "username": params.username, "password": params.password }))
    }

    pub fn authenticate(&self, credentials: AuthCredentials) -> AccountFuture<()> {
        match credentials {
            AuthCredentials::Login { username, password } => {
                let auth = self.login(LoginParams { username, password });
                let account = self.clone();
                Box::pin(async move { auth.await?; account.seed_state_after_auth().await })
            }
            AuthCredentials::LoginToken { token } => {
                let auth = self.login_token(token);
                let account = self.clone();
                Box::pin(async move { auth.await?; account.seed_state_after_auth().await })
            }
            AuthCredentials::Clerk { player_id, api_key, http_base_url } => {
                let account = self.clone();
                let http = self.clerk_http_client();
                let max_retries = self.opts.max_rate_limit_retries;
                Box::pin(async move {
                    let mut attempts = 0;
                    loop {
                        let token = mint_ws_token(&http_base_url, &api_key, &player_id, Arc::clone(&http))
                            .await.map_err(|m| server_err("clerk_error", m))?;
                        match account.authenticate(AuthCredentials::LoginToken { token }).await {
                            Err(ClientError::Server(err)) if attempts < max_retries && err.code == "rate_limited" => {
                                attempts += 1;
                                tokio::time::sleep(Duration::from_millis(retry_after_ms(&err))).await;
                            }
                            other => return other,
                        }
                    }
                })
            }
        }
    }

    async fn seed_state_after_auth(&self) -> Result<(), ClientError> {
        if self.opts.seed_state { self.refresh().await.map(drop) } else { Ok(()) }
    }

    fn clerk_http_client(&self) -> Arc<dyn ClerkHttpClient> {
        self.opts.clerk_http_client.clone().unwrap_or_else(|| Arc::new(ReqwestClerkHttpClient::default()))
    }

    fn await_auth_timeout<T: Send + 'static>(&self, rx: oneshot::Receiver<Result<T, ClientError>>, kind: &'static str) -> AccountFuture<T> {
        let account = self.clone();
        let timeout_ms = self.opts.connect_timeout_ms;
        Box::pin(async move {
            match tokio::time::timeout(Duration::from_millis(timeout_ms), await_rx(rx, "auth canceled")).await {
                Ok(result) => result,
                Err(_) => {
                    account.inner.lock().expect("account").pending_auth.take();
                    Err(ClientError::Timeout(format!("No {kind} response received within {timeout_ms}ms")))
                }
            }
        })
    }

    fn auth_action(&self, action: &str, payload: Value) -> AccountFuture<Value> {
        let (tx, rx) = oneshot::channel();
        if let Err(err) = self.start_auth(action, Some(payload), PendingAuthTx::Login(tx)) { return ready_err(err); }
        self.await_auth_timeout(rx, "auth")
    }

    pub fn register(&self, params: RegisterParams) -> AccountFuture<RegisterResult> {
        if params.username.trim().is_empty() || params.empire.trim().is_empty() || params.registration_code.trim().is_empty() {
            return ready_err(server_err("invalid_registration", "username, empire, and registration code must not be blank"));
        }
        let (tx, rx) = oneshot::channel();
        let payload = json!({ "username": params.username, "empire": params.empire, "registration_code": params.registration_code });
        if let Err(err) = self.start_auth("register", Some(payload), PendingAuthTx::Register(tx)) { return ready_err(err); }
        self.await_auth_timeout(rx, "register")
    }

    fn start_auth(&self, action: &str, payload: Option<Value>, tx: PendingAuthTx) -> Result<(), ClientError> {
        let request_id = self.next_request_id();
        let mut inner = self.inner.lock().expect("account");
        if inner.pending_auth.is_some() { return Err(server_err("auth_in_progress", "an auth exchange is already in flight")); }
        if inner.authenticated { return Err(server_err("already_authenticated", "this connection is already authenticated")); }
        let socket = inner.socket.clone().ok_or_else(|| closed_err("cannot authenticate before connect"))?;
        inner.pending_auth = Some(PendingAuth { request_id: request_id.clone(), registered: None, tx });
        if let Err(err) = socket.send(InboundFrame {
            tool: "spacemolt_auth".to_string(),
            action: action.to_string(),
            payload,
            request_id: Some(request_id),
        }) {
            drop(inner.pending_auth.take());
            return Err(ClientError::ConnectionClosed(err));
        }
        Ok(())
    }

    pub fn query(&self, tool: &str, action: &str, payload: Option<Value>) -> AccountFuture<QueryResult> {
        let Some(def) = find_action_parts(tool, action) else { return ready_err(ClientError::UnknownAction(format!("{tool}/{action}"))); };
        if def.kind != ActionKind::Query {
            return ready_err(ClientError::UnknownAction(format!("{tool}/{action} is a mutation, not a query")));
        }
        let (tool, action) = (tool.to_string(), action.to_string());
        let first = self.start_query_once(tool.clone(), action.clone(), payload.clone());
        let account = self.clone();
        let max_retries = self.opts.max_rate_limit_retries;
        Box::pin(retry_rate_limited(max_retries, first, move || account.start_query_once(tool.clone(), action.clone(), payload.clone())))
    }

    fn start_query_once(&self, tool: String, action: String, payload: Option<Value>) -> AccountFuture<QueryResult> {
        let request_id = self.next_request_id();
        let rx = {
            let mut inner = if let Some(read) = &self.market_read {
                let Ok(inner) = self.inner.try_lock() else { return market_read_conflict(); };
                if inner.watched_market_generation(&read.player, &read.poi, &read.base) != Some(read.generation) {
                    return market_read_conflict();
                }
                inner
            } else {
                self.inner.lock().expect("account")
            };
            if self.query_identity.is_some_and(|v| !v.matches(&inner)) { return ready_err(identity_changed()); }
            let Some(socket) = inner.socket.clone() else { return ready_err(closed_err("cannot send before connect")); };
            let deadline = self.query_grant.as_ref().map(|g| g.lock().expect("intel grant"));
            if deadline.as_deref().is_some_and(|at| Instant::now() >= *at) { return ready_err(grant_expired()); }
            let rx = inner.correlator.await_query(request_id.clone());
            let scope = ScopedQuery {
                mutation: false,
                grant: self.query_grant.clone(),
                inner: Arc::downgrade(&self.inner),
                version: self.query_identity,
                epoch: inner.socket_epoch,
                market: self.market_read.clone(),
                request_id: request_id.clone(),
            };
            if let Err(err) = socket.send_scoped(InboundFrame { tool: tool.clone(), action: action.clone(), payload, request_id: Some(request_id.clone()) }, scope) {
                inner.correlator.cancel(&request_id);
                return ready_err(ClientError::ConnectionClosed(err));
            }
            rx
        };
        let timeout_ms = self.opts.query_timeout_ms;
        let registration = QueryRegistration { inner: Arc::clone(&self.inner), request_id };
        let timeout_message = format!("No response to {tool}/{action} within {timeout_ms}ms");
        Box::pin(async move {
            let _registration = registration;
            tokio::time::timeout(Duration::from_millis(timeout_ms), await_rx(rx, "request canceled"))
                .await
                .map_err(|_| ClientError::Timeout(timeout_message))?
        })
    }

    pub fn mutate(&self, tool: &str, action: &str, payload: Option<Value>) -> AccountFuture<MutationResult> {
        self.mutate_inner(tool, action, payload, None)
    }

    pub fn mutate_with_ack<F: FnMut(MutationAck) + Send + 'static>(&self, tool: &str, action: &str, payload: Option<Value>, on_ack: F) -> AccountFuture<MutationResult> {
        self.mutate_inner(tool, action, payload, Some(Box::new(on_ack)))
    }

    fn mutate_inner(&self, tool: &str, action: &str, payload: Option<Value>, on_ack: Option<Box<dyn FnMut(MutationAck) + Send>>) -> AccountFuture<MutationResult> {
        let Some(def) = find_action_parts(tool, action) else { return ready_err(ClientError::UnknownAction(format!("{tool}/{action}"))); };
        if def.kind != ActionKind::Mutation {
            return ready_err(ClientError::UnknownAction(format!("{tool}/{action} is a query, not a mutation")));
        }
        let mutation_timeout_ms = if TRANSIT_ACTIONS.contains(&format!("{tool}/{action}").as_str()) {
            self.opts.mutation_timeout_ms
        } else {
            self.opts.fast_mutation_timeout_ms
        };
        let group = self.immediate_group;
        let (epoch, slot, immediate) = {
            let mut inner = self.inner.lock().expect("account");
            let epoch = inner.socket_epoch;
            let slot = inner.mutation_slot.clone();
            let mut immediate = slot.clone().try_acquire_owned().ok().map(|p| Arc::new(MutationPermit { epoch, _slot: p }));
            if let Some(id) = group {
                if immediate.is_none() {
                    if tool == "spacemolt_market" && action == "cancel_order" && self.receipt.is_none()
                        && payload.as_ref().is_some_and(single_order_cancel)
                        && inner.pending_buy.as_ref().is_some_and(|(k, _)| *k == id)
                    {
                        immediate = inner.pending_buy.take().and_then(|(_, w)| w.upgrade()).filter(|p| p.epoch == epoch);
                    }
                    if immediate.is_none() { return ready_err(ClientError::MutationBusy); }
                }
            }
            (epoch, slot, immediate)
        };
        let register = group.filter(|_| {
            tool == "spacemolt_market" && action == "create_buy_order" && self.receipt.is_none()
                && payload.as_ref().is_some_and(|p| p.get("orders").is_none() && p["item_id"].as_str().is_some_and(|id| !id.trim().is_empty()))
        });
        let (account, tool, action) = (self.clone(), tool.to_owned(), action.to_owned());
        let start = move |permit: Arc<MutationPermit>| {
            let pending = register.map(|id| (id, Arc::downgrade(&permit)));
            let future = account.start_mutation_now(tool, action, payload, on_ack, mutation_timeout_ms, permit);
            if let Some(pending) = pending {
                let mut inner = account.inner.lock().expect("account");
                if inner.is_live_epoch(epoch) { inner.pending_buy = Some(pending); }
            }
            future
        };
        match immediate {
            Some(permit) => start(permit),
            None => Box::pin(async move {
                let permit = slot.acquire_owned().await.map_err(|_| closed_err("mutation socket retired"))?;
                start(Arc::new(MutationPermit { epoch, _slot: permit })).await
            }),
        }
    }

    fn start_mutation_now(
        &self, tool: String, action: String, payload: Option<Value>,
        on_ack: Option<Box<dyn FnMut(MutationAck) + Send>>, mutation_timeout_ms: u64, permit: Arc<MutationPermit>,
    ) -> AccountFuture<MutationResult> {
        let on_ack = Arc::new(Mutex::new(on_ack));
        let account = self.clone();
        let (max_retries, epoch) = (self.opts.max_rate_limit_retries, permit.epoch);
        let first = self.start_mutation_attempt(epoch, tool.clone(), action.clone(), payload.clone(), Arc::clone(&on_ack), mutation_timeout_ms);
        Box::pin(async move {
            let _permit = permit;
            let (acct, t, a, p, ack) = (account.clone(), tool.clone(), action.clone(), payload.clone(), on_ack);
            let outcome = retry_rate_limited(max_retries, first, move || {
                acct.start_mutation_attempt(epoch, t.clone(), a.clone(), p.clone(), Arc::clone(&ack), mutation_timeout_ms)
            }).await;
            if let Ok(result) = &outcome {
                account.reconcile_post_mutation(&tool, &action, payload.as_ref(), result).await;
            }
            outcome
        })
    }

    async fn reconcile_post_mutation(&self, tool: &str, action: &str, payload: Option<&Value>, result: &MutationResult) {
        let bearing = tool == "spacemolt" && action == "jump"
            && payload.and_then(|p| p.get("id")?.as_str())
                .is_some_and(|s| s.parse::<u16>().is_ok());
        if result.auto_docked || result.auto_undocked || bearing {
            if let Err(error) = self.refresh_sections(&[StateSection::Location]).await {
                self.inner.lock().expect("account").cache.mark_dirty(StateSection::Location);
                warn!(tool, action, auto_docked = result.auto_docked, auto_undocked = result.auto_undocked, error = %error,
                    "post-transition location refresh failed; mutation remains successful");
            }
        }
        if let Some(policy) = reconciliation_policy(tool, action) {
            if let Err(error) = self.refresh_sections(policy.sections).await {
                let mut inner = self.inner.lock().expect("account");
                for &s in policy.sections { inner.cache.mark_dirty(s); }
                drop(inner);
                warn!(tool, action, error = %error, "post-mutation section refresh failed; mutation remains successful");
            }
        }
        let storage_target = match (tool, action) {
            ("spacemolt_storage", "deposit" | "withdraw") => Some(
                if payload.and_then(|p| p.get("target")).and_then(Value::as_str) == Some("faction") { StorageTarget::Faction } else { StorageTarget::Personal }
            ),
            ("spacemolt", "buy") if payload.and_then(|p| p.get("deliver_to")).and_then(Value::as_str) == Some("storage") => Some(StorageTarget::Personal),
            _ => None,
        };
        if let (Some(target), Some(station_id)) = (storage_target, self.current_station_id()) {
            if let Err(error) = self.refresh_storage(target, station_id).await {
                warn!(tool, action, error = %error, "post-mutation storage refresh failed; mutation remains successful");
            }
        }
    }

    fn current_station_id(&self) -> Option<String> {
        let loc = self.location()?;
        loc.docked_at.or(loc.poi_id)
    }

    fn start_mutation_attempt(
        &self, epoch: u64, tool: String, action: String, payload: Option<Value>,
        on_ack_handler: Arc<Mutex<Option<Box<dyn FnMut(MutationAck) + Send>>>>, mutation_timeout_ms: u64,
    ) -> AccountFuture<MutationResult> {
        let request_id = self.receipt.as_ref().map(|r| r.0.clone()).unwrap_or_else(|| self.next_request_id());
        let (ack_tx, ack_rx) = oneshot::channel();
        let mut ack_tx = Some(ack_tx);
        let on_ack = Box::new(move |ack: MutationAck| {
            if let Some(tx) = ack_tx.take() { let _ = tx.send(()); }
            if let Some(h) = on_ack_handler.lock().expect("ack handler").as_mut() { h(ack); }
        });
        let rx = {
            let mut inner = self.inner.lock().expect("account");
            if !inner.is_live_epoch(epoch) { return ready_err(closed_err("mutation socket retired")); }
            let Some(socket) = inner.socket.clone() else { return ready_err(closed_err("cannot send before connect")); };
            if let Some((id, sink)) = &self.receipt { inner.receipts.insert(id.clone(), sink.clone()); }
            let rx = inner.correlator.await_mutation_for(request_id.clone(), Some(on_ack), tool == "spacemolt_facility" && action == "job_add");
            let scope = ScopedQuery {
                mutation: true, epoch, inner: Arc::downgrade(&self.inner), request_id: request_id.clone(),
                version: None, market: None, grant: None,
            };
            if let Err(err) = socket.send_scoped(InboundFrame { tool, action, payload, request_id: Some(request_id.clone()) }, scope) {
                inner.correlator.cancel(&request_id);
                return ready_err(ClientError::ConnectionClosed(err));
            }
            rx
        };
        let (inner, query_timeout_ms) = (Arc::clone(&self.inner), self.opts.query_timeout_ms);
        Box::pin(await_mutation_with_timeout(inner, request_id, rx, ack_rx, query_timeout_ms, mutation_timeout_ms))
    }

    pub fn send(&self, tool: &str, action: &str, payload: Option<Value>) -> AccountFuture<CommandResult> {
        let Some(def) = find_action_parts(tool, action) else { return ready_err(ClientError::UnknownAction(format!("{tool}/{action}"))); };
        match def.kind {
            ActionKind::Query => { let rx = self.query(tool, action, payload); Box::pin(async move { rx.await.map(CommandResult::Query) }) }
            ActionKind::Mutation => { let rx = self.mutate(tool, action, payload); Box::pin(async move { rx.await.map(CommandResult::Mutation) }) }
        }
    }

    pub fn send_action(&self, key: &str, payload: Option<Value>) -> AccountFuture<CommandResult> {
        let Some(def) = crate::actions::find_action(key) else { return ready_err(ClientError::UnknownAction(key.to_string())); };
        self.send(def.tool, def.action, payload)
    }

    pub fn next_request_id(&self) -> String { Uuid::new_v4().to_string() }

    fn handle_close(&self, epoch: u64, err: ConnectionClosedError) {
        let (should_reconnect, disconnected) = {
            let mut inner = self.inner.lock().expect("account");
            if !inner.is_live_epoch(epoch) { return; }
            inner.last_closed = epoch;
            inner.feed = Feed::default();
            inner.shared_market = None;
            inner.pending_buy = None;
            inner.mutation_slot.close();
            inner.receipts.clear();
            inner.authenticated = false;
            if let Some(pending) = inner.pending_auth.take() { pending.reject(ClientError::ConnectionClosed(err.clone())); }
            inner.welcome_waiter.take();
            inner.correlator.reject_all_connection_closed(err.clone());
            inner.emitter.close_streams();
            inner.socket = None;
            let reconnectable = self.opts.reconnect.is_some() && self.opts.credentials.is_some()
                && !inner.reconnecting && err.code != Some(CLOSE_CODE_SESSION_REPLACED) && err.code != Some(CLOSE_CODE_AUTH_TIMEOUT);
            if reconnectable { inner.reconnecting = true; (true, Vec::new()) } else { (false, inner.disconnected_listeners.clone()) }
        };
        if should_reconnect {
            let account = self.clone();
            tokio::spawn(async move { account.reconnect_loop(err).await; });
        } else {
            emit_disconnected(&disconnected, err);
        }
    }

    async fn reconnect_loop(self, close_err: ConnectionClosedError) {
        let (Some(config), Some(credentials)) = (self.opts.reconnect, self.opts.credentials.clone()) else {
            self.finish_reconnect_failure(close_err);
            return;
        };
        let retry_after = retry_after_ms_from_close(&close_err);
        for attempt in 1..=config.max_retries.unwrap_or(u64::MAX) {
            let listeners = self.inner.lock().expect("account").reconnecting_listeners.clone();
            notify_listeners(&listeners, |l| l(attempt));
            let delay = if attempt == 1 {
                retry_after.unwrap_or(config.base_delay_ms)
            } else {
                config.base_delay_ms.saturating_mul(2_u64.saturating_pow((attempt - 1).min(32) as u32)).min(config.max_delay_ms)
            };
            tokio::time::sleep(Duration::from_millis(delay)).await;
            if self.run_reconnect_steps(credentials.clone()).await.is_ok() {
                let listeners = {
                    let mut inner = self.inner.lock().expect("account");
                    inner.reconnecting = false;
                    inner.reconnected_listeners.clone()
                };
                emit_reconnected(&listeners);
                return;
            }
        }
        self.finish_reconnect_failure(close_err);
    }

    fn finish_reconnect_failure(&self, err: ConnectionClosedError) {
        let listeners = {
            let mut inner = self.inner.lock().expect("account");
            inner.reconnecting = false;
            inner.disconnected_listeners.clone()
        };
        emit_disconnected(&listeners, err);
    }

    async fn restore_subscriptions(&self) -> Result<(), ClientError> {
        let (restore_market, restore_obs, active_scan) = {
            let mut inner = self.inner.lock().expect("account");
            if inner.cache.raw_section(StateSection::Location).is_some() { apply_silent_subscription_drops(&mut inner); }
            (inner.market_subscribed, inner.observation_subscribed, inner.observation_active_scan)
        };
        if restore_market { self.subscribe_market().await?; }
        if restore_obs { self.subscribe_observation(active_scan).await?; }
        Ok(())
    }
}

impl AccountInner {
    fn is_live_epoch(&self, epoch: u64) -> bool { self.socket_epoch == epoch && self.last_closed != epoch }

    fn subscription_ticket(&self, market: bool) -> SubscriptionTicket {
        let clock = if market { &self.market_clock } else { &self.observation_clock };
        SubscriptionTicket { socket: self.socket_epoch, login: self.generation, location: self.cache.location_epoch, request: clock.request, updates: clock.updates }
    }

    fn begin_subscription(&mut self, market: bool) -> SubscriptionTicket {
        let clock = if market { &mut self.market_clock } else { &mut self.observation_clock };
        clock.request = clock.request.wrapping_add(1);
        self.subscription_ticket(market)
    }

    fn valid_subscription(&self, market: bool, ticket: SubscriptionTicket, seed: bool) -> bool {
        let mut current = self.subscription_ticket(market);
        if !seed { current.updates = ticket.updates; }
        self.last_closed != ticket.socket && current == ticket
    }

    fn matches_location(&self, key: &str, id: &str) -> bool {
        !id.is_empty() && self.cache.raw_section(StateSection::Location).is_none_or(|loc| loc.get(key).is_none_or(|v| v.as_str() == Some(id)))
    }

    fn clear_observation(&mut self) {
        self.observation_cache.clear();
        self.observation_subscribed = false;
        self.observation_active_scan = false;
        self.subscribed_observation_poi_id = None;
    }

    fn clear_ephemeral_caches(&mut self) {
        self.cache.begin_epoch();
        self.shared_market = None;
        self.feed = Feed::default();
        self.market_cache = MarketCache::default();
        self.market_seed_generation = None;
        self.observation_cache.clear();
        self.storage_cache.clear();
    }

    fn watched_market_generation(&self, player: &str, poi: &str, base: &str) -> Option<u64> {
        let loc = self.cache.location().ok()??;
        (self.authenticated && self.pending_auth.is_none() && self.socket.is_some() && !self.reconnecting
            && self.mutation_slot.available_permits() != 0 && self.correlator.is_idle() && !self.cache.has_pending_action()
            && self.has_market_coverage(base)
            && self.cache.player().ok()??.id.as_deref() == Some(player)
            && loc.poi_id.as_deref() == Some(poi) && loc.docked_at.as_deref() == Some(base) && loc.in_transit != Some(true))
            .then_some(self.generation)
    }

    fn player_id(&self) -> Option<&str> {
        self.cache.raw_section(StateSection::Player)?.get("id")?.as_str().filter(|s| !s.is_empty())
    }

    fn matches_player(&self, snapshot: &Value) -> bool {
        let player = snapshot.get("player").unwrap_or(snapshot);
        player.get("id").is_none_or(|id| id.as_str().is_some_and(|id| self.player_id().is_none_or(|old| old == id)))
    }

    fn storage_owner_key(&self, target: StorageTarget) -> Option<String> {
        if !self.authenticated { return None; }
        let id = self.player_id()?;
        if self.login_payload.as_ref().and_then(|v| v.pointer("/player/id")).is_some_and(|v| v != id) { return None; }
        match target {
            StorageTarget::Personal => Some(format!("account:{id}")),
            StorageTarget::Faction => Some(format!("faction:{}", self.cache.raw_section(StateSection::Player)?.get("faction_id")?.as_str()?)),
        }
    }

    fn reset_identity(&mut self) {
        self.clear_ephemeral_caches();
        self.wallet = WalletSync { revision: self.wallet.revision.wrapping_add(1), ..Default::default() };
        self.market_subscribed = false;
        self.subscribed_market_base_id = None;
        self.clear_observation();
        self.storage_epochs.clear();
    }

    fn seed_snapshot(&mut self, snapshot: &Value) -> Vec<StateSection> {
        self.wallet.revision = self.wallet.revision.wrapping_add(1);
        if snapshot.pointer("/player/credits").and_then(Value::as_i64).is_some() { self.wallet.pending = false; }
        self.cache.seed(snapshot)
    }

    fn apply_balance(&mut self, state: &Value) -> Vec<StateSection> {
        let Some(credits) = state.pointer("/player/credits").or_else(|| state.get("credits")).and_then(Value::as_i64) else { return Vec::new(); };
        let Some(player) = self.cache.player().ok().flatten() else { return Vec::new(); };
        if state.pointer("/player/id").or_else(|| state.get("id")).and_then(Value::as_str).is_some_and(|id| player.id.as_deref() != Some(id)) {
            return Vec::new();
        }
        if !self.cache.accept_tick(StateSection::Player, state.get("tick").and_then(Value::as_u64)) { return Vec::new(); }
        self.wallet.revision = self.wallet.revision.wrapping_add(1);
        self.wallet.pending = false;
        if player.credits == Some(credits) { return Vec::new(); }
        self.cache.patch_section(StateSection::Player, [("credits".to_owned(), Value::from(credits))].into_iter().collect())
    }
}

fn lean_section_value(section: StateSection, snapshot: &Value) -> Option<Value> {
    if let Some(value) = snapshot.get(section.as_str()) { return Some(value.clone()); }
    match section {
        StateSection::Cargo => snapshot.get("items").filter(|v| v.is_array()).cloned().or_else(|| {
            (snapshot.get("message").and_then(Value::as_str) == Some("Cargo contents")).then(|| Value::Array(Vec::new()))
        }),
        StateSection::Ship => snapshot.get("ship").cloned().or_else(|| snapshot.get("cargo_capacity").is_some().then(|| snapshot.clone())),
        StateSection::Modules => snapshot.get("modules").cloned(),
        StateSection::Player | StateSection::Location | StateSection::Missions | StateSection::Queue | StateSection::Skills => {
            snapshot.is_object().then(|| snapshot.clone())
        }
    }
}

fn route_frame(inner: &Weak<Mutex<AccountInner>>, epoch: u64, frame: RawFrame) {
    let Some(inner) = inner.upgrade() else { return; };
    let mut inner = inner.lock().expect("account");
    if !inner.is_live_epoch(epoch) { return; }
    let terminal_receipt = matches!(frame.kind.as_str(), "action_result" | "action_error" | "error")
        || (frame.kind == "result" && frame.payload.as_ref().is_some_and(|p| {
            crate::transport::correlator::extract_pending_ack(p.get("structuredContent").or_else(|| p.get("structured_content"))).is_none()
        }));
    if terminal_receipt {
        if let Some(sink) = frame.request_id.as_ref().and_then(|id| inner.receipts.remove(id)) { sink(&frame); }
    }
    match frame.kind.as_str() {
        "welcome" => {
            if let Some(w) = frame.payload.as_ref().and_then(|p| serde_json::from_value::<WelcomePayload>(p.clone()).ok()) {
                inner.welcome = Some(w.clone());
                if let Some(waiter) = inner.welcome_waiter.take() { let _ = waiter.send(w); }
            }
            return;
        }
        "logged_in" => {
            if let Some(payload) = frame.payload.as_ref() {
                if !inner.matches_player(payload) || (inner.authenticated && payload.pointer("/player/id").is_none()) {
                    inner.reset_identity();
                } else {
                    inner.clear_ephemeral_caches();
                    inner.storage_epochs.clear();
                }
                inner.generation = inner.generation.wrapping_add(1);
                inner.login_payload = Some(payload.clone());
                if let Some(pending) = inner.pending_auth.take() {
                    resolve_pending_auth(&mut inner, pending, payload.clone());
                    return;
                }
                let changed = inner.seed_snapshot(payload);
                inner.authenticated = true;
                let listeners = inner.state_listeners.clone();
                drop(inner);
                if !changed.is_empty() { emit_state_change(&listeners, &changed); }
            }
            return;
        }
        "registered" => {
            if let Some(pending) = inner.pending_auth.as_mut() {
                if let Some(reg) = frame.payload.as_ref().and_then(|p| serde_json::from_value::<RegisteredPayload>(p.clone()).ok()) {
                    pending.registered = Some(reg);
                }
            }
            return;
        }
        "error" => {
            if inner.pending_auth.as_ref().is_some_and(|p| frame.request_id.as_deref() == Some(p.request_id.as_str()) || frame.request_id.is_none()) {
                if let Some(pending) = inner.pending_auth.take() { pending.reject(ClientError::Server(error_from_raw(&frame))); }
                return;
            }
        }
        "action_result" => {
            let payload = frame.payload.as_ref();
            let delta = payload.and_then(|p| p.get("result"));
            let command = payload.and_then(|p| p.get("command")).and_then(Value::as_str).unwrap_or("(unknown)");
            let before_cargo = inner.cache.raw_cargo().cloned();
            let before_ship = inner.cache.raw_ship().cloned();
            info!(
                request_id = frame.request_id.as_deref().unwrap_or("(none)"),
                command,
                payload_keys = ?json_object_keys(payload),
                result_kind = json_value_kind(delta),
                result_keys = ?json_object_keys(delta),
                cargo_delta_present = delta.and_then(|v| v.get("cargo")).is_some(),
                cargo_delta_kind = json_value_kind(delta.and_then(|v| v.get("cargo"))),
                cargo_delta = ?delta.and_then(|v| v.get("cargo")),
                ship_delta_present = delta.and_then(|v| v.get("ship")).is_some(),
                ship_cargo_used_delta = delta.and_then(|v| v.pointer("/ship/cargo_used")).and_then(|v| v.as_i64()),
                cached_cargo_before = ?before_cargo,
                cached_ship_cargo_used_before = before_ship.as_ref().and_then(|v| v.get("cargo_used")).and_then(|v| v.as_i64()),
                "client action result state delta received"
            );
            let tick = payload.and_then(|p| p.get("tick")).and_then(Value::as_u64);
            if let Some(raw) = delta {
                let filtered = inner.cache.ordered_delta(raw, tick);
                let mut changed = inner.cache.apply_delta(&filtered);
                let balance = inner.apply_balance(&filtered);
                merge_changed(&mut changed, balance);
                if matches!(command.rsplit('/').next(), Some("buy" | "sell" | "create_buy_order" | "create_sell_order" | "cancel_order" | "modify_order"))
                    && filtered.pointer("/player/credits").or_else(|| filtered.get("credits")).and_then(Value::as_i64).is_none()
                {
                    inner.wallet.invalidate();
                }
                if filtered.get(StateSection::Location.as_str()).is_some() {
                    apply_silent_subscription_drops(&mut inner);
                    merge_changed(&mut changed, bridge_observation_to_location(&mut inner));
                }
                if !changed.is_empty() { emit_state_change(&inner.state_listeners, &changed); }
                info!(
                    request_id = frame.request_id.as_deref().unwrap_or("(none)"),
                    command,
                    changed_sections = ?changed,
                    cached_cargo_after = ?inner.cache.raw_cargo(),
                    cached_ship_cargo_used_after = inner.cache.raw_ship().and_then(|v| v.get("cargo_used")).and_then(|v| v.as_i64()),
                    "client action result state delta applied"
                );
            }
        }
        "exchange_fill" => {
            inner.wallet.invalidate();
            emit_state_change(&inner.state_listeners, &[StateSection::Player]);
        }
        "refueled_by" => {
            if let Some(update) = frame.payload.as_ref().and_then(|p| decode_push::<NotificationRefueledBy>("refueled_by", p.clone())) {
                if inner.cache.accept_tick(StateSection::Ship, frame.payload.as_ref().and_then(|v| v.get("tick")).and_then(Value::as_u64)) {
                    let changed = inner.cache.patch_section(
                        StateSection::Ship,
                        serde_json::Map::from_iter([("fuel".to_owned(), Value::from(update.fuel_now)), ("max_fuel".to_owned(), Value::from(update.fuel_max))]),
                    );
                    if !changed.is_empty() { emit_state_change(&inner.state_listeners, &changed); }
                }
            }
        }
        "market_update" => {
            if let Some(u) = frame.payload.as_ref().and_then(|v| serde_json::from_value::<NotificationMarketUpdate>(v.clone()).ok()) {
                inner.feed.update(u.clone());
                if inner.matches_location("docked_at", &u.base_id)
                    && inner.subscribed_market_base_id.as_deref().is_none_or(|id| id == u.base_id)
                    && u.tick >= 0
                    && inner.market_cache.book(&u.base_id).is_none_or(|b| u.tick >= b.tick)
                {
                    inner.market_clock.updates = inner.market_clock.updates.wrapping_add(1);
                    if inner.market_subscribed && inner.market_seed_generation == Some(inner.generation) {
                        inner.market_cache.apply_update(u);
                    }
                }
            }
        }
        "observation_update" => {
            if let Some(payload) = frame.payload.as_ref() {
                if let Ok(u) = serde_json::from_value::<NotificationObservationUpdate>(payload.clone()) {
                    if inner.matches_location("poi_id", &u.poi_id)
                        && inner.matches_location("system_id", &u.system_id)
                        && inner.subscribed_observation_poi_id.as_deref().is_none_or(|p| p == u.poi_id)
                        && u.tick >= 0
                        && inner.observation_cache.current().is_none_or(|v| v.system_id.as_ref() == Some(&u.system_id) && u.tick >= v.tick)
                    {
                        inner.observation_clock.updates = inner.observation_clock.updates.wrapping_add(1);
                        if inner.observation_subscribed && inner.observation_cache.current().is_some() {
                            inner.observation_cache.apply_update(u, payload.get("ship_counts").is_some());
                            if inner.observation_cache.current().is_none() {
                                inner.clear_observation();
                            } else {
                                let changed = bridge_observation_to_location(&mut inner);
                                if !changed.is_empty() { emit_state_change(&inner.state_listeners, &changed); }
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
    let correlated = inner.correlator.handle(&frame);
    if frame.kind == "action_result" {
        info!(request_id = frame.request_id.as_deref().unwrap_or("(none)"), correlated, "client action result correlation completed");
    }
    if !correlated { inner.emitter.emit(&frame); }
}

fn apply_silent_subscription_drops(inner: &mut AccountInner) {
    if inner.feed.location != inner.cache.location_epoch { inner.shared_market = None; inner.feed = Feed::default(); inner.feed.location = inner.cache.location_epoch; }
    if inner.market_subscribed {
        if let Some(base_id) = inner.subscribed_market_base_id.clone() {
            if location_string(inner, "docked_at").as_deref() != Some(base_id.as_str()) {
                inner.market_cache.drop(&base_id);
                inner.market_subscribed = false;
                inner.subscribed_market_base_id = None;
            }
        }
    }
    if inner.observation_subscribed {
        if let Some(poi_id) = inner.subscribed_observation_poi_id.clone() {
            if location_string(inner, "poi_id").as_deref() != Some(poi_id.as_str())
                || inner.observation_cache.current().and_then(|v| v.system_id.as_deref()).is_some_and(|s| !inner.matches_location("system_id", s))
            {
                inner.clear_observation();
            }
        }
    }
}

fn bridge_observation_to_location(inner: &mut AccountInner) -> Vec<StateSection> {
    let Some(view) = inner.observation_cache.current() else { return Vec::new(); };
    let mut players: Vec<_> = view.nearby.values().collect();
    players.sort_by_key(|p| (p.offline.unwrap_or(false), &p.username));
    let Value::Object(patch) = json!({
        "nearby_player_count": players.len(), "nearby_players": players,
        "nearby_pirate_count": view.pirates.len(), "nearby_pirates": view.pirates.values().collect::<Vec<_>>(),
        "nearby_empire_npc_count": view.empire_npcs.len(), "nearby_empire_npcs": view.empire_npcs.values().collect::<Vec<_>>(),
        "nearby_prize_count": view.prizes.len(), "nearby_prizes": view.prizes.values().collect::<Vec<_>>(),
        "nearby_repeaters": view.repeaters.values().collect::<Vec<_>>(),
        "offline_collapsed": view.offline_collapsed, "unknown_signature": view.unknown_signature,
    }) else { unreachable!() };
    inner.cache.patch_presence(patch)
}

fn resolve_pending_auth(inner: &mut AccountInner, pending: PendingAuth, state: Value) {
    inner.login_payload = Some(state.clone());
    let seed = |inner: &mut AccountInner, state: &Value| {
        let changed = inner.seed_snapshot(state);
        inner.authenticated = true;
        if !changed.is_empty() { emit_state_change(&inner.state_listeners, &changed); }
    };
    match pending.tx {
        PendingAuthTx::Login(tx) => { seed(inner, &state); let _ = tx.send(Ok(state)); }
        PendingAuthTx::Register(tx) => match pending.registered {
            Some(reg) => { seed(inner, &state); let _ = tx.send(Ok(RegisterResult { password: reg.password, player_id: reg.player_id, state })); }
            None => { let _ = tx.send(Err(server_err("missing_credentials", "register succeeded but no credentials frame was received"))); }
        },
    }
}

fn notify_listeners<T: Clone>(listeners: &[T], call: impl Fn(T)) {
    for listener in listeners.iter().cloned() { let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call(listener))); }
}
fn emit_state_change(listeners: &[StateChangeHandler], changed: &[StateSection]) { notify_listeners(listeners, |l| l(changed)); }
fn emit_reconnected(listeners: &[ReconnectedHandler]) { notify_listeners(listeners, |l| l()); }
fn emit_disconnected(listeners: &[DisconnectedHandler], err: ConnectionClosedError) { notify_listeners(listeners, |l| l(err.clone())); }

fn closed_err(msg: &str) -> ClientError { ClientError::ConnectionClosed(ConnectionClosedError::new(msg, None, None)) }
fn server_err(code: &str, msg: impl Into<String>) -> ClientError { ClientError::Server(SpacemoltError::new(code, msg)) }
fn identity_changed() -> ClientError { server_err("identity_changed", "authenticated player identity changed before query") }
fn grant_expired() -> ClientError { server_err("intel_access_lost", "intel authorization no longer valid") }
fn market_read_conflict() -> AccountFuture<QueryResult> { ready_err(server_err("market_owner_unavailable", "market owner unavailable")) }
fn ready_err<T: Send + 'static>(err: ClientError) -> AccountFuture<T> { Box::pin(async move { Err(err) }) }
fn snapshot_from_result(r: QueryResult) -> Value { r.structured_content.or_else(|| r.result.is_object().then_some(r.result)).unwrap_or(Value::Null) }
fn location_string(inner: &AccountInner, key: &str) -> Option<String> {
    inner.cache.raw_section(StateSection::Location)?.get(key)?.as_str().map(str::to_string)
}
fn merge_changed(target: &mut Vec<StateSection>, additional: Vec<StateSection>) {
    for section in additional { if !target.contains(&section) { target.push(section); } }
}
fn single_order_cancel(payload: &Value) -> bool {
    payload.as_object().is_some_and(|m| m.len() == 1)
        && payload["order_id"].as_str().is_some_and(|id| !id.is_empty() && !id.eq_ignore_ascii_case("all") && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
}
fn json_object_keys(value: Option<&Value>) -> Vec<&str> {
    value.and_then(Value::as_object).map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default()
}
fn json_value_kind(value: Option<&Value>) -> &'static str {
    match value {
        None => "missing", Some(Value::Null) => "null", Some(Value::Bool(_)) => "bool",
        Some(Value::Number(_)) => "number", Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array", Some(Value::Object(_)) => "object",
    }
}
fn error_from_raw(frame: &RawFrame) -> SpacemoltError {
    let p = frame.payload.as_ref();
    let get_str = |k| p.and_then(|v| v.get(k)).and_then(Value::as_str);
    SpacemoltError {
        code: get_str("code").unwrap_or_default().to_string(),
        message: get_str("message").unwrap_or_default().to_string(),
        details: p.and_then(|v| v.get("details")).cloned(),
        request_id: frame.request_id.clone(),
        command: None,
        tick: None,
        pending_command: get_str("pending_command").map(str::to_string),
    }
}
fn retry_after_ms(err: &SpacemoltError) -> u64 {
    err.retry_after().map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)).unwrap_or(1_000).max(250)
}

async fn retry_rate_limited<T, Fut: Future<Output = Result<T, ClientError>>>(
    max_retries: u32, mut next: Fut, mut retry: impl FnMut() -> Fut,
) -> Result<T, ClientError> {
    let mut attempts = 0;
    loop {
        match next.await {
            Err(ClientError::Server(err)) if attempts < max_retries && err.code == "rate_limited" => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(retry_after_ms(&err))).await;
                next = retry();
            }
            other => return other,
        }
    }
}

async fn await_rx<T>(rx: oneshot::Receiver<Result<T, ClientError>>, msg: &str) -> Result<T, ClientError> {
    rx.await.map_err(|_| closed_err(msg))?
}

async fn await_mutation_with_timeout(
    inner: Arc<Mutex<AccountInner>>, request_id: String,
    rx: oneshot::Receiver<Result<MutationResult, ClientError>>, ack_rx: oneshot::Receiver<()>,
    query_timeout_ms: u64, mutation_timeout_ms: u64,
) -> Result<MutationResult, ClientError> {
    let result = await_rx(rx, "request canceled");
    tokio::pin!(result);
    tokio::pin!(ack_rx);
    tokio::select! {
        result = &mut result => result,
        _ = &mut ack_rx => match tokio::time::timeout(Duration::from_millis(mutation_timeout_ms), &mut result).await {
            Ok(result) => result,
            Err(_) => {
                inner.lock().expect("account").correlator.cancel(&request_id);
                Err(ClientError::Timeout(format!("No action_result for mutation {request_id} within {mutation_timeout_ms}ms of its ack")))
            }
        },
        _ = tokio::time::sleep(Duration::from_millis(query_timeout_ms)) => {
            inner.lock().expect("account").correlator.cancel(&request_id);
            Err(ClientError::Timeout(format!("No response to mutation {request_id} within {query_timeout_ms}ms")))
        }
    }
}

/// Result of an auto-routed command.
#[derive(Debug, Clone, PartialEq)]
pub enum CommandResult { Query(QueryResult), Mutation(MutationResult) }

impl CommandResult {
    pub fn into_value(self) -> Value {
        match self { Self::Query(q) => q.structured_content.unwrap_or(q.result), Self::Mutation(m) => m.delta }
    }
}

#[cfg(test)]
mod query_tests {
    use super::*;
    use crate::transport::socket::{socket_queue, write_queue, GuardedSocket};
    use futures_util::{future::Either, poll, FutureExt, Sink, Stream, StreamExt, TryFutureExt};
    use std::task::{Context, Poll};
    use tokio_tungstenite::tungstenite::Message;

    struct DelayedSink {
        reader: Option<(oneshot::Sender<()>, std::sync::mpsc::Receiver<()>)>,
        gate: Option<oneshot::Receiver<()>>,
        sent: Vec<InboundFrame>,
    }
    impl Stream for DelayedSink {
        type Item = ();
        fn poll_next(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<()>> {
            let (entered, release) = self.reader.take().unwrap();
            entered.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(10)).unwrap();
            Poll::Ready(None)
        }
    }
    impl Sink<Message> for DelayedSink {
        type Error = ();
        fn poll_ready(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), ()>> {
            if let Some(gate) = &mut self.gate {
                std::task::ready!(Pin::new(gate).poll(cx)).unwrap();
                self.gate = None;
            }
            Poll::Ready(Ok(()))
        }
        fn start_send(mut self: Pin<&mut Self>, msg: Message) -> Result<(), ()> {
            self.sent.push(serde_json::from_str(msg.to_text().unwrap()).unwrap());
            Ok(())
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), ()>> { Poll::Ready(Ok(())) }
        fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), ()>> { self.poll_flush(cx) }
    }

    #[derive(Debug, Clone, Copy)]
    enum WhileBlocked { Cancel, Timeout, RestoreFaction, Reconnect, Revoke, Renew, Unchanged }

    #[tokio::test]
    async fn immediate_orders_allow_one_related_cancel_and_hold_the_lane_until_both_finish() {
        let account = Account::new(AccountOptions::default());
        let (socket, rx) = socket_queue();
        account.inner.lock().unwrap().socket = Some(socket);
        let (a, other) = (account.immediate_mutations(Uuid::new_v4()), account.immediate_mutations(Uuid::new_v4()));
        assert_eq!(a.opts.max_rate_limit_retries, 0);
        let buy = a.mutate("spacemolt_market", "create_buy_order", Some(json!({"item_id":"ore","quantity":2,"price_each":3})));
        let cancel = |a: &Account, args| a.mutate("spacemolt_market", "cancel_order", Some(args));
        let order = json!({"order_id":"order"});
        for attempt in [cancel(&other, order.clone()), cancel(&a, json!({"order_ids":["order"]})), cancel(&a, json!({"order_id":"all"})), a.mutate("spacemolt", "repair", None)] {
            assert!(matches!(attempt.await, Err(ClientError::MutationBusy)));
        }
        assert_eq!(rx.len(), 1);
        let paired = cancel(&a, order.clone());
        assert_eq!(rx.len(), 2);
        assert!(matches!(cancel(&a, order.clone()).await, Err(ClientError::MutationBusy)));
        let mut queued = account.mutate("spacemolt", "repair", None);
        drop(buy);
        assert!(poll!(&mut queued).is_pending());
        assert_eq!(rx.len(), 2);
        drop(paired);
        assert!(poll!(&mut queued).is_pending());
        assert_eq!(rx.len(), 3);
        assert!(matches!(cancel(&a, order).await, Err(ClientError::MutationBusy)));
    }

    #[tokio::test]
    async fn retired_mutations_never_cross_socket_boundary() {
        let account = Account::new(AccountOptions::default());
        let (socket, rx) = socket_queue();
        account.inner.lock().unwrap().socket = Some(socket);
        let first = account.mutate("spacemolt", "repair", None);
        let mut second = account.mutate("spacemolt", "repair", None);
        assert!(poll!(&mut second).is_pending());
        assert_eq!(rx.len(), 1);
        let (release, gate) = oneshot::channel();
        let (mut write, read) = GuardedSocket(DelayedSink { reader: None, gate: Some(gate), sent: vec![] }).split();
        let mut writer = Box::pin(write_queue(&mut write, rx));
        assert!(poll!(&mut writer).is_pending());
        let epoch = account.inner.lock().unwrap().socket_epoch;
        account.handle_close(epoch, ConnectionClosedError::new("closed", None, None));
        let (new_socket, new_rx) = socket_queue();
        {
            let mut inner = account.inner.lock().unwrap();
            inner.socket_epoch += 1;
            inner.socket = Some(new_socket);
            inner.mutation_slot = Arc::new(Semaphore::new(1));
        }
        assert!(first.await.is_err());
        assert!(second.await.is_err());
        release.send(()).unwrap();
        writer.await.unwrap();
        assert!(write.reunite(read).unwrap().0.sent.is_empty());
        assert_eq!(new_rx.len(), 0);
        let _fresh = account.mutate("spacemolt", "repair", None);
        assert_eq!(new_rx.len(), 1);
    }

    #[test]
    fn subscription_candidates_follow_location_replacements() {
        let account = Account::new(AccountOptions::default());
        let update = |value| {
            account.inner.lock().unwrap().cache.replace_section(StateSection::Location, value, "test");
        };
        assert!(!account.at_poi("p", false));
        update(json!({"poi_id":"p","docked_at":"base"}));
        assert!(account.at_poi("p", true));
        update(json!({"poi_id":"p"}));
        assert!(account.at_poi("p", false));
        assert!(!account.at_poi("p", true));
        update(json!({"poi_id":"other"}));
        assert!(!account.at_poi("p", false));
        update(json!({"poi_id":7}));
        assert!(!account.at_poi("other", false));
    }

    #[test]
    fn authenticated_snapshots_share_only_the_current_player() {
        let account = Account::new(AccountOptions::default());
        let set_player = |id: &str| {
            account.inner.lock().unwrap().cache.replace_section(
                StateSection::Player, json!({"id":id}), "test");
        };
        set_player("one");
        assert!(account.shared_authenticated_player().is_none());
        account.inner.lock().unwrap().authenticated = true;
        let (first, version) = account.shared_authenticated_player().unwrap();
        let (same, current) = account.shared_authenticated_player().unwrap();
        assert!(Arc::ptr_eq(&first, &same));
        assert_eq!(version, current);
        set_player("two");
        let (next, changed) = account.shared_authenticated_player().unwrap();
        assert_ne!(version, changed);
        assert_eq!(first.id.as_deref(), Some("one"));
        assert_eq!(next.id.as_deref(), Some("two"));
        account.inner.lock().unwrap().authenticated = false;
        assert!(account.shared_authenticated_player().is_none());
    }

    async fn delayed_read(page: bool, change: WhileBlocked) {
        for contend in [false, true] { split_read(page, change, contend).await; }
    }

    async fn split_read(page: bool, change: WhileBlocked, contend: bool) {
        let account = Account::new(AccountOptions { query_timeout_ms: 1, ..Default::default() });
        let (socket, rx) = socket_queue();
        let set_faction = |inner: &mut AccountInner, f: &str| {
            inner.cache.replace_section(StateSection::Player, json!({"id":"player", "faction_id":f}), "test");
        };
        { let mut i = account.inner.lock().unwrap(); i.socket = Some(socket); i.authenticated = true; set_faction(&mut i, "one"); }
        let (_, version) = account.authenticated_player().unwrap();
        let mut grant = IntelGrant::new(Instant::now() + Duration::from_secs(60));
        let mut query = Some(if page {
            Either::Left(account.query_intel_page_once(version, &grant, SpacemoltIntelQueryIntelParams {
                limit: Some(1), offset: Some(0), source_faction_id: None, poi_type: None, resource_type: None, system_id: None, system_name: None,
            }).map_ok(drop))
        } else {
            Either::Right(account.own_faction_info_once(version).map_ok(drop))
        });
        assert_eq!(rx.len(), 1);
        let ((release, gate), (entered, locked), (unlock, wait)) = (oneshot::channel(), oneshot::channel(), std::sync::mpsc::channel());
        let (mut write, mut read) = GuardedSocket(DelayedSink { reader: Some((entered, wait)), gate: Some(gate), sent: vec![] }).split();
        let reader = if contend {
            let thread = std::thread::spawn(move || { assert_eq!(read.next().now_or_never(), Some(None)); read });
            locked.await.unwrap();
            Either::Left(thread)
        } else { Either::Right(read) };
        {
            let mut writer = Box::pin(write_queue(&mut write, rx));
            assert!(poll!(&mut writer).is_pending());
            match change {
                WhileBlocked::Cancel => drop(query.take()),
                WhileBlocked::Timeout => assert!(matches!(query.take().unwrap().await, Err(ClientError::Timeout(_)))),
                WhileBlocked::RestoreFaction => { let mut i = account.inner.lock().unwrap(); set_faction(&mut i, "two"); set_faction(&mut i, "one"); }
                WhileBlocked::Reconnect => account.inner.lock().unwrap().generation += 1,
                WhileBlocked::Revoke => { grant.revoke(); assert!(!grant.renew(Instant::now() + Duration::from_secs(60))); }
                WhileBlocked::Renew => assert!(grant.renew(Instant::now() + Duration::from_secs(60))),
                WhileBlocked::Unchanged => {}
            }
            if query.is_none() { assert_eq!(Arc::strong_count(&account.inner), 1); }
            let ordinary = account.commands().spacemolt_intel().query_intel_page(None);
            account.inner.lock().unwrap().socket.take();
            release.send(()).unwrap();
            if contend { unlock.send(()).unwrap(); }
            writer.await.unwrap();
            drop(ordinary);
        }
        let read = match reader { Either::Left(t) => t.join().unwrap(), Either::Right(r) => r };
        let sink = write.reunite(read).unwrap().0;
        let expected = if matches!(change, WhileBlocked::Unchanged | WhileBlocked::Renew) { 2 } else { 1 };
        assert_eq!(sink.sent.len(), expected, "page={page}, {change:?}, contend={contend}");
        assert_eq!(sink.sent.last().unwrap().action, "query_intel");
        assert_eq!(sink.sent.last().unwrap().payload, None);
        if expected == 2 { assert_eq!(sink.sent[0].action, if page { "query_intel" } else { "info" }); }
        if matches!(change, WhileBlocked::RestoreFaction | WhileBlocked::Reconnect) {
            assert!(matches!(query.take().unwrap().await, Err(ClientError::Server(e)) if e.code == "identity_changed"));
        }
        if matches!(change, WhileBlocked::Revoke) {
            assert!(matches!(query.take().unwrap().await, Err(ClientError::Server(e)) if e.code == "intel_access_lost"));
        }
        drop(query);
        assert!(account.inner.lock().unwrap().correlator.is_idle());
    }

    #[tokio::test]
    async fn queued_scoped_reads_check_grant_at_sink_readiness() {
        delayed_read(true, WhileBlocked::Revoke).await;
        delayed_read(true, WhileBlocked::Renew).await;
    }
    #[tokio::test]
    async fn queued_scoped_reads_check_identity_at_sink_readiness() {
        for page in [false, true] { delayed_read(page, WhileBlocked::RestoreFaction).await; delayed_read(page, WhileBlocked::Reconnect).await; }
    }
    #[tokio::test]
    async fn queued_scoped_reads_check_cancellation_at_sink_readiness() {
        for page in [false, true] { delayed_read(page, WhileBlocked::Cancel).await; delayed_read(page, WhileBlocked::Timeout).await; }
    }
    #[tokio::test]
    async fn queued_scoped_reads_send_once_when_current() {
        for page in [false, true] { delayed_read(page, WhileBlocked::Unchanged).await; }
    }

    #[derive(Default)]
    struct SilentSocket(Mutex<Vec<String>>);
    impl SocketHandle for SilentSocket {
        fn send(&self, frame: InboundFrame) -> Result<(), ConnectionClosedError> { self.0.lock().unwrap().push(frame.request_id.unwrap()); Ok(()) }
        fn close(&self) {}
    }

    #[tokio::test]
    async fn unanswered_intel_queries_release_only_their_own_registration() {
        let account = Account::new(AccountOptions::default());
        let socket = Arc::new(SilentSocket::default());
        account.inner.lock().unwrap().socket = Some(socket.clone());
        let query = || account.commands().spacemolt_intel().query_intel_page(None);
        let active = query();
        for i in 1..=16 {
            let pending = query();
            if i % 2 == 0 { drop(pending); } else { assert!(tokio::time::timeout(Duration::from_millis(1), pending).await.is_err()); }
            let ids = socket.0.lock().unwrap();
            let inner = account.inner.lock().unwrap();
            assert!(inner.correlator.has(&ids[0]));
            assert!(!inner.correlator.has(&ids[i]));
        }
        drop(active);
        let ids = socket.0.lock().unwrap();
        assert!(!account.inner.lock().unwrap().correlator.has(&ids[0]));
    }
}

#[cfg(test)]
mod lean_section_tests {
    use super::*;

    #[test]
    fn cargo_envelope_extracts_items_instead_of_caching_the_envelope() {
        let env = json!({"credits": 42, "message": "Cargo contents", "ship": {"cargo_used": 2}, "items": [{"item_id": "ore", "quantity": 2}]});
        assert_eq!(lean_section_value(StateSection::Cargo, &env), Some(json!([{"item_id": "ore", "quantity": 2}])));
    }
    #[test]
    fn empty_cargo_envelope_becomes_an_empty_array() {
        assert_eq!(lean_section_value(StateSection::Cargo, &json!({"credits": 42, "message": "Cargo contents", "ship": {"cargo_used": 0}})), Some(json!([])));
    }
    #[test]
    fn cargo_does_not_accept_an_unrecognized_object() {
        assert_eq!(lean_section_value(StateSection::Cargo, &json!({"credits": 42})), None);
    }
    #[test]
    fn immediate_market_order_paths_force_cargo_and_ship_reconciliation() {
        for action in ["create_sell_order", "create_buy_order"] {
            assert_eq!(reconciliation_policy("spacemolt_market", action).expect("policy").sections, CARGO_SHIP);
        }
    }
}
