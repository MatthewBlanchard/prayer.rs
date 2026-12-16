//! Multi-account SpaceMolt client.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::account::{Account, AccountOptions, ReconnectOptions, RegisterParams, RegisterResult};
use crate::auth::clerk::{ClerkHttpClient, ClerkPlayer, ClerkSource, ReqwestClerkHttpClient};
use crate::auth::credentials::{AuthCredentials, CredentialStore, MemoryCredentialStore, StoredAccount};
use crate::data::{
    load_mobile_base_location, CatalogCache, DataHttpClient, MapCache, MobileBaseLocation,
    ReqwestDataHttpClient,
};
use crate::errors::{
    retry_after_ms_from_close, ClientError, ConnectionClosedError, SpacemoltError,
    CLOSE_CODE_AUTH_TIMEOUT, CLOSE_CODE_SESSION_REPLACED,
};
use crate::transport::socket::SocketFactory;

#[derive(Clone)]
pub struct SpacemoltClientOptions {
    pub url: String,
    pub seed_state: bool,
    pub connect_timeout_ms: u64,
    pub connect_stagger_ms: u64,
    pub connect_batch_size: usize,
    pub connect_batch_wait_ms: u64,
    pub connect_retry: Option<ReconnectOptions>,
    pub http_base_url: String,
    pub data_http_client: Option<Arc<dyn DataHttpClient>>,
    pub clerk_api_key: Option<String>,
    pub clerk_http_client: Option<Arc<dyn ClerkHttpClient>>,
    pub socket_factory: Option<Arc<dyn SocketFactory>>,
}

impl Default for SpacemoltClientOptions {
    fn default() -> Self {
        Self {
            url: "wss://game.spacemolt.com/ws/v2".into(),
            seed_state: true,
            connect_timeout_ms: 15_000,
            connect_stagger_ms: 600,
            connect_batch_size: 100,
            connect_batch_wait_ms: 65_000,
            connect_retry: Some(DEFAULT_CONNECT_RETRY),
            http_base_url: "https://game.spacemolt.com".into(),
            data_http_client: None,
            clerk_api_key: None,
            clerk_http_client: None,
            socket_factory: None,
        }
    }
}

impl SpacemoltClientOptions {
    pub fn from_origin(origin: impl AsRef<str>) -> Self {
        let http_base_url = origin.as_ref().trim().trim_end_matches('/').to_string();
        let url = if let Some(r) = http_base_url.strip_prefix("https://") {
            format!("wss://{r}/ws/v2")
        } else if let Some(r) = http_base_url.strip_prefix("http://") {
            format!("ws://{r}/ws/v2")
        } else {
            format!("{http_base_url}/ws/v2")
        };
        Self { url, http_base_url, ..Self::default() }
    }
}

const DEFAULT_CONNECT_RETRY: ReconnectOptions = ReconnectOptions {
    max_retries: Some(8),
    base_delay_ms: 2_000,
    max_delay_ms: 60_000,
};

type AccountHandler = Arc<dyn Fn(Account) + Send + Sync>;
type AccountDisconnectedHandler = Arc<dyn Fn(String, ConnectionClosedError) + Send + Sync>;

#[derive(Clone, Default)]
pub struct ConnectAllOptions {
    on_connect: Option<AccountHandler>,
}

impl ConnectAllOptions {
    pub fn new<F: Fn(Account) + Send + Sync + 'static>(on_connect: F) -> Self {
        Self { on_connect: Some(Arc::new(on_connect)) }
    }
}

#[derive(Clone, Default)]
pub struct ConnectOwnedOptions {
    filter: Option<Arc<dyn Fn(&ClerkPlayer) -> bool + Send + Sync>>,
    on_connect: Option<AccountHandler>,
}

impl ConnectOwnedOptions {
    pub fn new<F: Fn(&ClerkPlayer) -> bool + Send + Sync + 'static>(filter: F) -> Self {
        Self { filter: Some(Arc::new(filter)), on_connect: None }
    }
    pub fn on_connect<F: Fn(Account) + Send + Sync + 'static>(mut self, on_connect: F) -> Self {
        self.on_connect = Some(Arc::new(on_connect));
        self
    }
}

pub struct SpacemoltClient<S = MemoryCredentialStore> {
    opts: SpacemoltClientOptions,
    store: Mutex<S>,
    connected: Arc<Mutex<HashMap<String, Account>>>,
    account_connected_listeners: Arc<Mutex<Vec<AccountHandler>>>,
    account_reconnected_listeners: Arc<Mutex<Vec<AccountHandler>>>,
    account_disconnected_listeners: Arc<Mutex<Vec<AccountDisconnectedHandler>>>,
    connects: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    reconnecting: Arc<Mutex<HashSet<String>>>,
    reconnect_limiter: Arc<tokio::sync::Mutex<ReconnectLimiter>>,
    catalog_cache: tokio::sync::Mutex<Option<Arc<CatalogCache>>>,
    map_cache: tokio::sync::Mutex<Option<Arc<MapCache>>>,
}

impl Default for SpacemoltClient<MemoryCredentialStore> {
    fn default() -> Self { Self::new(SpacemoltClientOptions::default(), MemoryCredentialStore::default()) }
}

impl<S: CredentialStore> SpacemoltClient<S> {
    pub fn new(opts: SpacemoltClientOptions, store: S) -> Self {
        Self {
            opts,
            store: Mutex::new(store),
            connected: Arc::new(Mutex::new(HashMap::new())),
            account_connected_listeners: Arc::new(Mutex::new(Vec::new())),
            account_reconnected_listeners: Arc::new(Mutex::new(Vec::new())),
            account_disconnected_listeners: Arc::new(Mutex::new(Vec::new())),
            connects: Mutex::new(HashMap::new()),
            reconnecting: Arc::new(Mutex::new(HashSet::new())),
            reconnect_limiter: Arc::new(tokio::sync::Mutex::new(ReconnectLimiter::default())),
            catalog_cache: tokio::sync::Mutex::new(None),
            map_cache: tokio::sync::Mutex::new(None),
        }
    }

    pub fn add_login(&self, username: impl Into<String>, password: impl Into<String>) -> String {
        let username = username.into();
        self.store.lock().expect("credential store").put(StoredAccount {
            id: username.clone(),
            credentials: AuthCredentials::Login { username: username.clone(), password: password.into() },
            player_id: None,
        }).expect("persist login credentials");
        username
    }

    pub fn add_token(&self, id: impl Into<String>, token: impl Into<String>) -> String {
        let id = id.into();
        self.store.lock().expect("credential store").put(StoredAccount {
            id: id.clone(),
            credentials: AuthCredentials::LoginToken { token: token.into() },
            player_id: None,
        }).expect("persist token credentials");
        id
    }

    pub async fn register(&self, params: RegisterParams) -> Result<(Account, RegisterResult), ClientError> {
        if params.username.trim().is_empty() || params.empire.trim().is_empty() || params.registration_code.trim().is_empty() {
            return Err(server_err("invalid_registration", "username, empire, and registration code must not be blank"));
        }
        let id = params.username.clone();
        let stored = StoredAccount {
            id: id.clone(),
            credentials: AuthCredentials::Login { username: id.clone(), password: String::new() },
            player_id: None,
        };
        let account = self.create_account(&stored);
        self.connected.lock().expect("connected").insert(id.clone(), account.clone());
        let reg = async {
            account.connect().await?;
            account.wait_for_welcome().await?;
            account.register(params).await
        }
        .await;
        let mut result = match reg {
            Ok(r) => r,
            Err(err) => {
                self.connected.lock().expect("connected").remove(&id);
                account.close();
                return Err(err);
            }
        };
        let fail_post = |message: String, r: &RegisterResult| {
            self.connected.lock().expect("connected").remove(&id);
            account.close();
            ClientError::PostRegistration {
                username: id.clone(),
                password: r.password.clone(),
                player_id: r.player_id.clone(),
                message,
            }
        };
        if let Err(err) = self.store.lock().expect("credential store").put(StoredAccount {
            id: id.clone(),
            credentials: AuthCredentials::Login { username: id.clone(), password: result.password.clone() },
            player_id: Some(result.player_id.clone()),
        }) {
            return Err(fail_post(format!("credentials could not be persisted: {err}"), &result));
        }
        if account_state_ready(&account).is_err() {
            if let Err(err) = account.refresh().await {
                return Err(fail_post(format!("initial account state could not be hydrated: {err}"), &result));
            }
        }
        if let Err(msg) = account_state_ready(&account) {
            return Err(fail_post(msg, &result));
        }
        result.state = account.state_snapshot();
        self.wire_account_disconnect(id, account.clone());
        notify_account(&self.account_connected_listeners, account.clone());
        Ok((account, result))
    }

    pub async fn connect(&self, id: &str) -> Result<Account, ClientError> {
        let gate = self.connects.lock().expect("connects").entry(id.into()).or_default().clone();
        let _guard = gate.lock().await;
        if let Some(existing) = self.connected.lock().expect("connected").get(id) { return Ok(existing.clone()); }
        let stored = self.store.lock().expect("credential store").get(id).cloned()
            .ok_or_else(|| server_err("missing_credentials", format!("no stored credentials for account \"{id}\"")))?;
        let retry = self.opts.connect_retry;
        let max_retries = retry.map(|r| r.max_retries.unwrap_or(u64::MAX)).unwrap_or(0);
        let mut failures = 0_u64;
        loop {
            let account = self.create_account(&stored);
            self.connected.lock().expect("connected").insert(id.to_string(), account.clone());
            let res = async {
                account.connect().await?;
                account.wait_for_welcome().await?;
                account.authenticate(stored.credentials.clone()).await
            }
            .await;
            match res {
                Ok(()) => {
                    self.capture_player_id(&stored);
                    self.wire_account_disconnect(id.to_string(), account.clone());
                    notify_account(&self.account_connected_listeners, account.clone());
                    return Ok(account);
                }
                Err(err) => {
                    self.connected.lock().expect("connected").remove(id);
                    account.close();
                    if failures >= max_retries { return Err(err); }
                    if let Some(retry) = retry {
                        tokio::time::sleep(Duration::from_millis(connect_retry_delay(retry, failures, &err))).await;
                    }
                    failures = failures.saturating_add(1);
                }
            }
        }
    }

    pub async fn connect_all(&self, opts: ConnectAllOptions) -> Vec<Account> {
        let ids: Vec<String> = self.store.lock().expect("credential store").list().into_iter().map(|s| s.id.clone()).collect();
        self.connect_ids(ids, opts.on_connect).await
    }

    pub async fn list_owned_players(&self) -> Result<Vec<ClerkPlayer>, ClientError> {
        self.clerk_source()?.list_players().await.map_err(|m| server_err("clerk_error", m))
    }

    pub async fn connect_owned(&self, opts: ConnectOwnedOptions) -> Result<Vec<Account>, ClientError> {
        let source = self.clerk_source()?;
        let players = source.list_players().await.map_err(|m| server_err("clerk_error", m))?;
        let mut ids = Vec::new();
        for player in players {
            if opts.filter.as_ref().is_none_or(|f| f(&player)) {
                self.store.lock().expect("credential store").put(StoredAccount {
                    id: player.username.clone(),
                    credentials: AuthCredentials::Clerk {
                        player_id: player.id.clone(),
                        api_key: source.api_key().to_string(),
                        http_base_url: source.http_base_url().to_string(),
                    },
                    player_id: Some(player.id),
                }).map_err(|e| ClientError::CredentialStore(e.to_string()))?;
                ids.push(player.username);
            }
        }
        Ok(self.connect_ids(ids, opts.on_connect).await)
    }

    pub async fn catalog(&self, force: bool) -> Result<Arc<CatalogCache>, ClientError> {
        let mut cache = self.catalog_cache.lock().await;
        if force || cache.is_none() {
            let http = self.data_http_client();
            *cache = Some(Arc::new(CatalogCache::load(&self.opts.http_base_url, http.as_ref()).await.map_err(|m| server_err("data_error", m))?));
        }
        Ok(Arc::clone(cache.as_ref().expect("catalog just initialized")))
    }

    pub async fn map(&self, force: bool) -> Result<Arc<MapCache>, ClientError> {
        let mut cache = self.map_cache.lock().await;
        if force || cache.is_none() {
            let http = self.data_http_client();
            *cache = Some(Arc::new(MapCache::load(&self.opts.http_base_url, http.as_ref()).await.map_err(|m| server_err("data_error", m))?));
        }
        Ok(Arc::clone(cache.as_ref().expect("map just initialized")))
    }

    pub async fn mobile_base_location(&self) -> Result<MobileBaseLocation, ClientError> {
        load_mobile_base_location(&self.opts.http_base_url, self.data_http_client().as_ref())
            .await
            .map_err(|m| server_err("data_error", m))
    }

    async fn connect_ids(&self, ids: Vec<String>, on_connect: Option<AccountHandler>) -> Vec<Account> {
        let mut accounts = Vec::new();
        for id in ids {
            wait_reconnect_slot(Arc::clone(&self.reconnect_limiter), &self.opts).await;
            if let Ok(account) = self.connect(&id).await {
                if let Some(cb) = on_connect.as_ref() { cb(account.clone()); }
                accounts.push(account);
            }
        }
        if self.reconnecting.lock().expect("reconnecting").is_empty() {
            self.reconnect_limiter.lock().await.next_index = 0;
        }
        accounts
    }

    pub fn on_account_connected<F: Fn(Account) + Send + Sync + 'static>(&mut self, handler: F) {
        self.account_connected_listeners.lock().expect("listeners").push(Arc::new(handler));
    }

    pub fn on_account_reconnected<F: Fn(Account) + Send + Sync + 'static>(&mut self, handler: F) {
        self.account_reconnected_listeners.lock().expect("listeners").push(Arc::new(handler));
    }

    pub fn on_account_disconnected<F: Fn(String, ConnectionClosedError) + Send + Sync + 'static>(&mut self, handler: F) {
        self.account_disconnected_listeners.lock().expect("listeners").push(Arc::new(handler));
    }

    pub fn account(&self, id: &str) -> Option<Account> { self.connected.lock().expect("connected").get(id).cloned() }

    pub fn accounts(&self) -> Vec<Account> {
        let connected = self.connected.lock().expect("connected");
        self.store.lock().expect("credential store").list().into_iter().filter_map(|s| connected.get(&s.id).cloned()).collect()
    }

    pub fn ids(&self) -> Vec<String> {
        let connected = self.connected.lock().expect("connected");
        self.store.lock().expect("credential store").list().into_iter()
            .filter(|s| connected.contains_key(&s.id)).map(|s| s.id.clone()).collect()
    }

    pub fn remove(&self, id: &str) {
        let account = self.connected.lock().expect("connected").remove(id);
        if let Some(account) = account { account.close(); }
        self.store.lock().expect("credential store").remove(id);
    }

    pub fn close_all(&self) {
        let accounts: Vec<Account> = self.connected.lock().expect("connected").drain().map(|(_, a)| a).collect();
        for account in accounts { account.close(); }
    }

    pub fn connect_shell(&self, id: &str) -> Option<Account> {
        let stored = self.store.lock().expect("credential store").get(id).cloned()?;
        let account = Account::new(self.account_options(&stored));
        self.connected.lock().expect("connected").insert(stored.id, account.clone());
        Some(account)
    }

    pub fn credential_store(&self) -> std::sync::MutexGuard<'_, S> { self.store.lock().expect("credential store") }

    fn account_options(&self, stored: &StoredAccount) -> AccountOptions {
        AccountOptions {
            url: self.opts.url.clone(),
            seed_state: self.opts.seed_state,
            connect_timeout_ms: self.opts.connect_timeout_ms,
            id: Some(stored.id.clone()),
            credentials: Some(stored.credentials.clone()),
            clerk_http_client: self.opts.clerk_http_client.clone(),
            ..AccountOptions::default()
        }
    }

    fn create_account(&self, stored: &StoredAccount) -> Account {
        let opts = self.account_options(stored);
        match self.opts.socket_factory.as_ref() {
            Some(factory) => Account::with_socket_factory(opts, Arc::clone(factory)),
            None => Account::new(opts),
        }
    }

    fn capture_player_id(&self, stored: &StoredAccount) {
        let Some(account) = self.connected.lock().expect("connected").get(&stored.id).cloned() else { return; };
        let player_id = account.state_snapshot().pointer("/player/id").and_then(serde_json::Value::as_str).map(str::to_string);
        if player_id.is_some() && player_id != stored.player_id {
            let _ = self.store.lock().expect("credential store").put(StoredAccount {
                id: stored.id.clone(), credentials: stored.credentials.clone(), player_id,
            });
        }
    }

    fn clerk_source(&self) -> Result<ClerkSource, ClientError> {
        let Some(api_key) = self.opts.clerk_api_key.clone() else {
            return Err(server_err("missing_clerk_api_key", "connect_owned/list_owned_players require clerk_api_key in SpacemoltClientOptions"));
        };
        let http = self.opts.clerk_http_client.clone().unwrap_or_else(|| Arc::new(ReqwestClerkHttpClient::default()));
        Ok(ClerkSource::with_http_client(api_key, self.opts.http_base_url.clone(), http))
    }

    fn data_http_client(&self) -> Arc<dyn DataHttpClient> {
        self.opts.data_http_client.clone().unwrap_or_else(|| Arc::new(ReqwestDataHttpClient::default()))
    }

    fn wire_account_disconnect(&self, id: String, account: Account) {
        let connected = Arc::clone(&self.connected);
        let reconnecting = Arc::clone(&self.reconnecting);
        let limiter = Arc::clone(&self.reconnect_limiter);
        let opts = self.opts.clone();
        let reconnected_listeners = Arc::clone(&self.account_reconnected_listeners);
        let disconnected_listeners = Arc::clone(&self.account_disconnected_listeners);
        account.clone().on_disconnected(move |err| {
            if !same_owner(&connected, &id, &account) { return; }
            if is_terminal_close(&err) {
                if remove_if_owner(&connected, &id, &account) {
                    notify_disconnected(&disconnected_listeners, id.clone(), err);
                }
                return;
            }
            if !reconnecting.lock().expect("reconnecting").insert(id.clone()) { return; }

            let (connected, reconnecting, limiter) = (Arc::clone(&connected), Arc::clone(&reconnecting), Arc::clone(&limiter));
            let (opts, account, id) = (opts.clone(), account.clone(), id.clone());
            let (reconn_l, disc_l) = (Arc::clone(&reconnected_listeners), Arc::clone(&disconnected_listeners));
            tokio::spawn(async move {
                let res = reconnect_account_with_retry(account.clone(), &opts, limiter, || same_owner(&connected, &id, &account)).await;
                reconnecting.lock().expect("reconnecting").remove(&id);
                match res {
                    Ok(()) => {
                        if same_owner(&connected, &id, &account) && account.ready() {
                            notify_account(&reconn_l, account);
                        } else {
                            account.close();
                        }
                    }
                    Err(_) => {
                        if remove_if_owner(&connected, &id, &account) {
                            notify_disconnected(&disc_l, id, err);
                        }
                    }
                }
            });
        });
    }
}

fn same_owner(connected: &Mutex<HashMap<String, Account>>, id: &str, account: &Account) -> bool {
    connected.lock().expect("connected").get(id).is_some_and(|a| a.same_handle(account))
}

fn remove_if_owner(connected: &Mutex<HashMap<String, Account>>, id: &str, account: &Account) -> bool {
    let mut map = connected.lock().expect("connected");
    if !map.get(id).is_some_and(|a| a.same_handle(account)) { return false; }
    map.remove(id);
    true
}

fn account_state_ready(account: &Account) -> Result<(), String> {
    let p = account.state().player().map_err(|e| format!("initial player state is invalid: {e}"))?
        .ok_or_else(|| "initial account state has no player identity".to_string())?;
    if p.id.as_deref().is_none_or(str::is_empty) { return Err("initial account state has no player ID".into()); }
    if p.username.as_deref().is_none_or(str::is_empty) { return Err("initial account state has no username".into()); }
    let l = account.state().location().map_err(|e| format!("initial location state is invalid: {e}"))?
        .ok_or_else(|| "initial account state has no system location".to_string())?;
    if l.system_id.as_deref().is_none_or(str::is_empty) { return Err("initial account state has no system location".into()); }
    if l.poi_id.as_deref().is_none_or(str::is_empty) { return Err("initial account state has no POI location".into()); }
    Ok(())
}

async fn reconnect_account_with_retry(
    account: Account,
    opts: &SpacemoltClientOptions,
    limiter: Arc<tokio::sync::Mutex<ReconnectLimiter>>,
    current: impl Fn() -> bool,
) -> Result<(), ClientError> {
    let retry = opts.connect_retry;
    let max_retries = retry.map(|r| r.max_retries.unwrap_or(u64::MAX)).unwrap_or(0);
    let mut failures = 0_u64;
    loop {
        wait_reconnect_slot(Arc::clone(&limiter), opts).await;
        if !current() {
            return Err(ClientError::ConnectionClosed(ConnectionClosedError::new("owner changed", None, None)));
        }
        match account.reconnect_once().await {
            Ok(()) => return Ok(()),
            Err(err) => {
                if matches!(&err, ClientError::ConnectionClosed(c) if is_terminal_close(c)) || failures >= max_retries {
                    return Err(err);
                }
                if let Some(retry) = retry {
                    tokio::time::sleep(Duration::from_millis(connect_retry_delay(retry, failures, &err))).await;
                }
                failures = failures.saturating_add(1);
            }
        }
    }
}

#[derive(Default)]
struct ReconnectLimiter { next_index: usize }

async fn wait_reconnect_slot(limiter: Arc<tokio::sync::Mutex<ReconnectLimiter>>, opts: &SpacemoltClientOptions) {
    let mut guard = limiter.lock().await;
    let idx = guard.next_index;
    guard.next_index = guard.next_index.saturating_add(1);
    if idx == 0 { return; }
    if opts.connect_batch_size > 0 && idx % opts.connect_batch_size == 0 {
        tokio::time::sleep(Duration::from_millis(opts.connect_batch_wait_ms)).await;
    } else if opts.connect_stagger_ms > 0 {
        tokio::time::sleep(Duration::from_millis(opts.connect_stagger_ms)).await;
    }
}

fn connect_retry_delay(config: ReconnectOptions, failure_index: u64, err: &ClientError) -> u64 {
    if let ClientError::ConnectionClosed(c) = err {
        if let Some(ms) = retry_after_ms_from_close(c) { return ms; }
    }
    config.base_delay_ms.saturating_mul(2_u64.saturating_pow(failure_index.min(32) as u32)).min(config.max_delay_ms)
}

fn is_terminal_close(err: &ConnectionClosedError) -> bool {
    matches!(err.code, Some(CLOSE_CODE_SESSION_REPLACED | CLOSE_CODE_AUTH_TIMEOUT))
}

fn notify_account(listeners: &Arc<Mutex<Vec<AccountHandler>>>, account: Account) {
    for l in listeners.lock().expect("listeners").clone() {
        let a = account.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| l(a)));
    }
}

fn notify_disconnected(listeners: &Arc<Mutex<Vec<AccountDisconnectedHandler>>>, id: String, err: ConnectionClosedError) {
    for l in listeners.lock().expect("listeners").clone() {
        let (id, err) = (id.clone(), err.clone());
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| l(id, err)));
    }
}

fn server_err(code: &str, message: impl Into<String>) -> ClientError {
    ClientError::Server(SpacemoltError::new(code, message))
}
