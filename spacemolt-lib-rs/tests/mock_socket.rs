#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use spacemolt_lib_rs::account::{Account, AccountOptions, LoginParams};
use spacemolt_lib_rs::errors::ConnectionClosedError;
use spacemolt_lib_rs::protocol::{InboundFrame, RawFrame, WelcomePayload};
use spacemolt_lib_rs::transport::socket::{BoxedConnect, SocketCallbacks, SocketFactory, SocketHandle};

#[derive(Clone, Default)]
pub struct MockSocketFactory {
    sockets: Arc<Mutex<Vec<MockSocket>>>,
}

impl MockSocketFactory {
    pub fn new() -> Self { Self::default() }
    pub fn latest(&self) -> MockSocket { self.sockets.lock().expect("sockets").last().expect("socket").clone() }
    pub fn len(&self) -> usize { self.sockets.lock().expect("sockets").len() }
    pub fn get(&self, index: usize) -> MockSocket { self.sockets.lock().expect("sockets")[index].clone() }
    pub async fn wait_sockets(&self, len: usize) {
        wait_until(&format!("{len} sockets (saw {})", self.len()), || self.len() >= len).await;
    }
}

impl SocketFactory for MockSocketFactory {
    fn connect(&self, url: String, callbacks: SocketCallbacks) -> BoxedConnect {
        let socket = MockSocket::new(url, callbacks);
        self.sockets.lock().expect("sockets").push(socket.clone());
        Box::pin(async move { Ok(Arc::new(socket) as Arc<dyn SocketHandle>) })
    }
}

#[derive(Clone)]
pub struct MockSocket { inner: Arc<MockSocketInner> }

struct MockSocketInner {
    url: String,
    sent: Mutex<Vec<InboundFrame>>,
    callbacks: SocketCallbacks,
    closed: Mutex<bool>,
}

impl MockSocket {
    fn new(url: String, callbacks: SocketCallbacks) -> Self {
        Self { inner: Arc::new(MockSocketInner { url, sent: Mutex::new(Vec::new()), callbacks, closed: Mutex::new(false) }) }
    }
    pub fn url(&self) -> &str { &self.inner.url }
    pub fn sent(&self) -> Vec<InboundFrame> { self.inner.sent.lock().expect("sent").clone() }
    pub fn last_request_id(&self) -> String { self.sent().last().and_then(|f| f.request_id.clone()).expect("request id") }
    pub fn server_send(&self, frame: RawFrame) { self.inner.callbacks.frame(frame); }
    pub fn server_send_raw(&self, data: &str) { self.inner.callbacks.raw_message(data); }

    pub fn send_frame(&self, kind: &str, request_id: Option<String>, payload: Value) {
        self.server_send(RawFrame { kind: kind.into(), request_id, payload: Some(payload) });
    }
    pub fn send_push(&self, kind: &str, payload: Value) { self.send_frame(kind, None, payload); }
    pub fn send_welcome(&self) { self.send_push("welcome", serde_json::to_value(welcome_payload()).expect("welcome")); }
    pub fn reply_structured(&self, body: Value) {
        self.send_frame("result", Some(self.last_request_id()), json!({ "result": "ok", "structuredContent": body }));
    }
    pub fn reply_pending(&self, req_id: &str, command: &str, msg: &str) {
        self.send_frame("result", Some(req_id.into()), json!({
            "result": "pending",
            "structuredContent": { "pending": true, "command": command, "message": msg }
        }));
    }
    pub fn reply_action(&self, req_id: &str, command: &str, tick: u64, result: Value) {
        self.send_frame("action_result", Some(req_id.into()), json!({ "command": command, "tick": tick, "result": result }));
    }
    pub fn reply_mutation(&self, req_id: &str, command: &str, tick: u64, result: Value) {
        self.reply_pending(req_id, command, "queued");
        self.reply_action(req_id, command, tick, result);
    }
    pub fn reply_rate_limit(&self, req_id: &str) {
        self.send_frame("error", Some(req_id.into()), json!({ "code": "rate_limited", "message": "Too many requests. Retry in 0 seconds." }));
    }
    pub async fn wait_sent(&self, len: usize) {
        wait_until(&format!("{len} sent frames (saw {})", self.sent().len()), || self.sent().len() >= len).await;
    }

    pub fn close(&self, code: u16, reason: &str) {
        let mut closed = self.inner.closed.lock().expect("closed");
        if *closed { return; }
        *closed = true;
        self.inner.callbacks.close(ConnectionClosedError::new("WebSocket connection closed", Some(code), Some(reason.to_string())));
    }
}

impl SocketHandle for MockSocket {
    fn send(&self, frame: InboundFrame) -> Result<(), ConnectionClosedError> {
        if *self.inner.closed.lock().expect("closed") {
            return Err(ConnectionClosedError::new("cannot send on a closed socket", None, None));
        }
        self.inner.sent.lock().expect("sent").push(frame);
        Ok(())
    }
    fn close(&self) { MockSocket::close(self, 1000, ""); }
}

pub fn welcome_payload() -> WelcomePayload {
    WelcomePayload {
        version: "0.452.0".into(),
        release_date: "2026-06-20".into(),
        release_notes: Vec::new(),
        tick_rate: 5,
        current_tick: 1,
        server_time: 1_750_860_000,
        motd: None,
        game_info: "test".into(),
        website: "https://www.spacemolt.com".into(),
        help_text: "help".into(),
        terms: "terms".into(),
    }
}

pub fn base_account_options() -> AccountOptions {
    AccountOptions { url: "ws://mock/ws/v2".into(), seed_state: false, ..AccountOptions::default() }
}

pub async fn connected_with(opts: AccountOptions, factory: Arc<MockSocketFactory>) -> (Account, MockSocket) {
    let account = Account::with_socket_factory(opts, factory.clone());
    account.connect().await.expect("connect");
    let socket = factory.latest();
    socket.send_welcome();
    account.wait_for_welcome().await.expect("welcome");
    (account, socket)
}

pub async fn connected_opts(opts: AccountOptions) -> (Account, MockSocket) {
    connected_with(opts, Arc::new(MockSocketFactory::new())).await
}

pub async fn connected() -> (Account, MockSocket) { connected_opts(base_account_options()).await }

pub async fn wait_until(label: &str, mut predicate: impl FnMut() -> bool) {
    for _ in 0..200 {
        if predicate() { return; }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out waiting for {label}");
}

pub async fn log_in(account: &Account, socket: &MockSocket) {
    let login = account.login(LoginParams { username: "Nova".into(), password: "pw".into() });
    socket.send_frame("logged_in", Some(socket.last_request_id()), json!({ "player": { "username": "Nova" } }));
    login.await.expect("login");
}

pub async fn auto_serve_auth(socket: &MockSocket, action: &str, username: &str) {
    socket.send_welcome();
    socket.wait_sent(1).await;
    assert_eq!(socket.sent()[0].action, action);
    socket.send_frame("logged_in", Some(socket.last_request_id()), json!({
        "player": { "id": format!("plr_{username}"), "username": username }
    }));
}
