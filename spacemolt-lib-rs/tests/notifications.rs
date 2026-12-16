mod mock_socket;

use std::sync::{Arc, Mutex};
use serde_json::json;
use spacemolt_lib_rs::notifications::{find_notification, NotificationChatMessage, TYPED_NOTIFICATION_TYPES};

#[test]
fn generated_notifications_include_core_push_types() {
    for kind in ["chat_message", "mining_yield", "market_update", "player_died"] {
        assert!(TYPED_NOTIFICATION_TYPES.contains(&kind));
        assert!(find_notification(kind).expect("notification metadata").payload_type.starts_with("Notification"));
    }
}

#[tokio::test]
async fn typed_notification_listener_decodes_payloads() {
    let (account, socket) = mock_socket::connected().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = Arc::clone(&seen);
    account.on_typed("chat_message", move |p: &NotificationChatMessage| s.lock().expect("seen").push(p.content.clone()));
    socket.send_push("chat_message", json!({ "channel": "global", "content": "hello from typed notifications", "sender": "Nova" }));
    mock_socket::wait_until("typed listener", || !seen.lock().expect("seen").is_empty()).await;
    assert_eq!(seen.lock().expect("seen").as_slice(), &[Some("hello from typed notifications".to_string())]);
}
