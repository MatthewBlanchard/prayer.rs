use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use spacemolt_lib_rs::account::{Account, AccountOptions};
use spacemolt_lib_rs::protocol::InboundFrame;
use spacemolt_lib_rs::transport::socket::{SocketCallbacks, SocketFactory, TokioWebSocketFactory};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::{frame::coding::CloseCode, CloseFrame, Message};

async fn bind_ws_server<F, Fut>(handler: F) -> (std::net::SocketAddr, tokio::task::JoinHandle<Fut::Output>)
where
    F: FnOnce(tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) -> Fut + Send + 'static,
    Fut: std::future::Future + Send + 'static,
    Fut::Output: Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handle = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        handler(tokio_tungstenite::accept_async(stream).await.expect("accept ws")).await
    });
    (addr, handle)
}

#[tokio::test]
async fn account_new_uses_the_production_socket_factory() {
    let (addr, _) = bind_ws_server(|mut ws| async move {
        ws.send(Message::Text(json!({
            "type": "welcome",
            "payload": {
                "version": "0.452.0", "release_date": "2026-06-20", "release_notes": [],
                "tick_rate": 5, "current_tick": 1, "server_time": 1,
                "game_info": "", "website": "", "help_text": "", "terms": ""
            }
        }).to_string())).await.expect("welcome");
    }).await;
    let account = Account::new(AccountOptions { url: format!("ws://{addr}"), seed_state: false, ..Default::default() });
    account.connect().await.expect("connect");
    assert_eq!(account.wait_for_welcome().await.expect("welcome").version, "0.452.0");
}

#[tokio::test]
async fn production_socket_sends_frames_and_routes_newline_messages() {
    let (addr, server) = bind_ws_server(|mut ws| async move {
        let text = ws.next().await.expect("client message").expect("message").into_text().expect("text");
        let combined = format!("{}\n{}",
            json!({ "type": "welcome", "payload": { "version": "test" } }),
            json!({ "type": "chat_message", "payload": { "content": "hi" } }),
        );
        ws.send(Message::Text(combined)).await.expect("send frames");
        text
    }).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let callbacks = SocketCallbacks::new(move |f| tx.send(f).expect("frame send"), |_| {});
    let socket = TokioWebSocketFactory::default().connect(format!("ws://{addr}"), callbacks).await.expect("connect");
    socket.send(InboundFrame { tool: "spacemolt".into(), action: "get_status".into(), payload: None, request_id: Some("r1".into()) }).expect("send");
    let outbound: serde_json::Value = serde_json::from_str(&server.await.expect("server")).expect("json");
    assert_eq!((&outbound["tool"], &outbound["action"], &outbound["request_id"]), (&json!("spacemolt"), &json!("get_status"), &json!("r1")));
    let first = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await.expect("first").expect("frame");
    let second = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await.expect("second").expect("frame");
    assert_eq!((first.kind.as_str(), second.kind.as_str()), ("welcome", "chat_message"));
}

#[tokio::test]
async fn production_socket_reports_peer_close_code_and_reason() {
    let (addr, _) = bind_ws_server(|mut ws| async move {
        ws.close(Some(CloseFrame { code: CloseCode::Library(4001), reason: "session_replaced".into() })).await.expect("close");
    }).await;
    let closed = Arc::new(Mutex::new(None));
    let c = Arc::clone(&closed);
    let _socket = TokioWebSocketFactory::default()
        .connect(format!("ws://{addr}"), SocketCallbacks::new(|_| {}, move |err| *c.lock().expect("closed") = Some(err)))
        .await.expect("connect");
    for _ in 0..100 {
        if closed.lock().expect("closed").is_some() { break; }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let err = closed.lock().expect("closed").clone().expect("closed");
    assert_eq!((err.code, err.reason.as_deref()), (Some(4001), Some("session_replaced")));
}
