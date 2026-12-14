//! Injectable socket boundary for account transport behavior.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::{Error as TungsteniteError, Message};

use crate::account::ScopedQuery;
use crate::errors::ConnectionClosedError;
use crate::protocol::{InboundFrame, RawFrame};

/// Future returned by a socket factory while opening one connection.
pub type BoxedConnect =
    Pin<Box<dyn Future<Output = Result<Arc<dyn SocketHandle>, ConnectionClosedError>> + Send>>;

/// Minimal socket handle the account needs after connection.
pub trait SocketHandle: Send + Sync {
    /// Serialize and send one client frame.
    fn send(&self, frame: InboundFrame) -> Result<(), ConnectionClosedError>;

    /// Immediate transports send under the caller's account lock. Queued
    /// transports must retain the token and call dispatch only in the writer,
    /// after readiness and before committing the frame.
    fn send_scoped(
        &self,
        frame: InboundFrame,
        _scope: ScopedQuery,
    ) -> Result<(), ConnectionClosedError> {
        self.send(frame)
    }

    /// Close the socket.
    fn close(&self);
}

/// Factory used by accounts to create sockets.
pub trait SocketFactory: Send + Sync {
    /// Open a socket for `url` and wire account callbacks.
    fn connect(&self, url: String, callbacks: SocketCallbacks) -> BoxedConnect;
}

/// Tokio/tungstenite production WebSocket factory.
#[derive(Debug, Clone, Default)]
pub struct TokioWebSocketFactory;

impl SocketFactory for TokioWebSocketFactory {
    fn connect(&self, url: String, callbacks: SocketCallbacks) -> BoxedConnect {
        Box::pin(async move {
            let (stream, _) = tokio_tungstenite::connect_async(url.as_str())
                .await
                .map_err(connection_error_from_tungstenite)?;
            let (mut write, mut read) = GuardedSocket(stream).split();
            let (socket, rx) = socket_queue();
            let closed = Arc::new(AtomicBool::new(false));

            let callbacks_for_read = callbacks.clone();
            let callbacks_for_write = callbacks.clone();
            let closed_for_write = closed.clone();
            let writer = tokio::spawn(async move {
                if let Err(err) =
                    write_with_heartbeat(&mut write, rx, std::time::Duration::from_secs(15)).await
                {
                    notify_close_once(&callbacks_for_write, &closed_for_write, err);
                }
            });
            let closed_for_read = Arc::clone(&closed);
            tokio::spawn(async move {
                struct StopWriter(tokio::task::JoinHandle<()>);
                impl Drop for StopWriter {
                    fn drop(&mut self) {
                        self.0.abort();
                    }
                }
                let _writer = StopWriter(writer);
                while let Ok(Some(next)) =
                    tokio::time::timeout(std::time::Duration::from_secs(75), read.next()).await
                {
                    match next {
                        Ok(Message::Text(text)) => callbacks_for_read.raw_message(&text),
                        Ok(Message::Binary(bytes)) => {
                            if let Ok(text) = std::str::from_utf8(&bytes) {
                                callbacks_for_read.raw_message(text);
                            }
                        }
                        Ok(Message::Close(frame)) => {
                            notify_close_once(
                                &callbacks_for_read,
                                &closed_for_read,
                                close_error_from_frame(frame),
                            );
                            return;
                        }
                        Ok(Message::Ping(_)) | Ok(Message::Pong(_)) | Ok(Message::Frame(_)) => {}
                        Err(err) => {
                            notify_close_once(
                                &callbacks_for_read,
                                &closed_for_read,
                                connection_error_from_tungstenite(err),
                            );
                            return;
                        }
                    }
                }
                notify_close_once(
                    &callbacks_for_read,
                    &closed_for_read,
                    ConnectionClosedError::new("WebSocket connection closed", None, None),
                );
            });

            Ok(socket)
        })
    }
}

pub(crate) struct Outbound {
    message: Message,
    scope: Option<ScopedQuery>,
}

pub(crate) fn socket_queue() -> (Arc<dyn SocketHandle>, mpsc::UnboundedReceiver<Outbound>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (Arc::new(TokioWebSocketHandle { tx }), rx)
}

// SplitSink buffers an item until it can lock the socket and flush its slot.
// Keep the scope attached through that slot, checking it only when the ready
// underlying socket can accept the message synchronously.
pub(crate) struct GuardedSocket<S>(pub(crate) S);

impl<S: Stream + Unpin> Stream for GuardedSocket<S> {
    type Item = S::Item;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.get_mut().0).poll_next(cx)
    }
}

impl<S: Sink<Message> + Unpin> Sink<Outbound> for GuardedSocket<S> {
    type Error = S::Error;

    fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Pin::new(&mut self.get_mut().0).poll_ready(cx)
    }

    fn start_send(self: Pin<&mut Self>, frame: Outbound) -> Result<(), Self::Error> {
        let commit = || Pin::new(&mut self.get_mut().0).start_send(frame.message);
        match frame.scope {
            Some(scope) => scope.dispatch(commit).unwrap_or(Ok(())),
            None => commit(),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Pin::new(&mut self.get_mut().0).poll_flush(cx)
    }

    fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Pin::new(&mut self.get_mut().0).poll_close(cx)
    }
}

async fn write_with_heartbeat<S: Sink<Outbound, Error = TungsteniteError> + Unpin>(
    write: &mut S,
    mut rx: mpsc::UnboundedReceiver<Outbound>,
    write_limit: std::time::Duration,
) -> Result<(), ConnectionClosedError> {
    use tokio::time::{timeout, Duration};
    loop {
        let frame = match timeout(Duration::from_secs(25), rx.recv()).await {
            Ok(None) => return Ok(()),
            Ok(Some(frame)) => frame,
            Err(_) => Outbound {
                message: Message::Ping(Vec::new()),
                scope: None,
            },
        };
        let close = frame.message.is_close();
        timeout(write_limit, write.send(frame))
            .await
            .map_err(|_| ConnectionClosedError::new("socket write stalled", None, None))?
            .map_err(connection_error_from_tungstenite)?;
        if close {
            return Ok(());
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn write_queue<S: Sink<Outbound> + Unpin>(
    write: &mut S,
    mut rx: mpsc::UnboundedReceiver<Outbound>,
) -> Result<(), S::Error> {
    while let Some(frame) = rx.recv().await {
        write.send(frame).await?;
    }
    Ok(())
}

struct TokioWebSocketHandle {
    tx: mpsc::UnboundedSender<Outbound>,
}

impl TokioWebSocketHandle {
    fn enqueue(
        &self,
        frame: InboundFrame,
        scope: Option<ScopedQuery>,
    ) -> Result<(), ConnectionClosedError> {
        let text = serde_json::to_string(&frame).map_err(|err| {
            ConnectionClosedError::new(format!("failed to serialize frame: {err}"), None, None)
        })?;
        self.tx
            .send(Outbound {
                message: Message::Text(text),
                scope,
            })
            .map_err(|_| ConnectionClosedError::new("cannot send on a closed socket", None, None))
    }
}

impl SocketHandle for TokioWebSocketHandle {
    fn send(&self, frame: InboundFrame) -> Result<(), ConnectionClosedError> {
        self.enqueue(frame, None)
    }

    fn send_scoped(
        &self,
        frame: InboundFrame,
        scope: ScopedQuery,
    ) -> Result<(), ConnectionClosedError> {
        self.enqueue(frame, Some(scope))
    }

    fn close(&self) {
        let _ = self.tx.send(Outbound {
            message: Message::Close(None),
            scope: None,
        });
    }
}

/// Callbacks a socket uses to report inbound frames and closure.
#[derive(Clone)]
pub struct SocketCallbacks {
    on_frame: Arc<dyn Fn(RawFrame) + Send + Sync>,
    on_close: Arc<dyn Fn(ConnectionClosedError) + Send + Sync>,
}

impl SocketCallbacks {
    /// Build a callback pair.
    pub fn new(
        on_frame: impl Fn(RawFrame) + Send + Sync + 'static,
        on_close: impl Fn(ConnectionClosedError) + Send + Sync + 'static,
    ) -> Self {
        Self {
            on_frame: Arc::new(on_frame),
            on_close: Arc::new(on_close),
        }
    }

    /// Route an already parsed frame.
    pub fn frame(&self, frame: RawFrame) {
        (self.on_frame)(frame);
    }

    /// Parse one WebSocket text message as newline-delimited JSON frames.
    pub fn raw_message(&self, data: &str) {
        for line in data.split('\n') {
            if line.is_empty() {
                continue;
            }
            match serde_json::from_str::<RawFrame>(line) {
                Ok(frame) => self.frame(frame),
                Err(err) => {
                    let head = sample_head(line, 200);
                    let tail = if line.chars().count() > 400 {
                        Some(sample_tail(line, 200))
                    } else {
                        None
                    };
                    if let Some(tail) = tail.as_deref() {
                        eprintln!(
                            "[spacemolt] dropped unparseable frame ({} bytes): {err} | head={head:?} tail={tail:?}",
                            line.len()
                        );
                    } else {
                        eprintln!(
                            "[spacemolt] dropped unparseable frame ({} bytes): {err} | head={head:?}",
                            line.len()
                        );
                    }
                }
            }
        }
    }

    /// Notify account runtime that the socket closed.
    pub fn close(&self, err: ConnectionClosedError) {
        (self.on_close)(err);
    }
}

fn sample_head(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn sample_tail(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars().rev().take(max_chars).collect::<Vec<_>>();
    chars.reverse();
    chars.into_iter().collect()
}

fn notify_close_once(callbacks: &SocketCallbacks, closed: &AtomicBool, err: ConnectionClosedError) {
    if !closed.swap(true, Ordering::SeqCst) {
        callbacks.close(err);
    }
}

fn connection_error_from_tungstenite(err: TungsteniteError) -> ConnectionClosedError {
    ConnectionClosedError::new(err.to_string(), None, None)
}

fn close_error_from_frame(frame: Option<CloseFrame<'static>>) -> ConnectionClosedError {
    let code = frame
        .as_ref()
        .and_then(|frame| close_code_as_u16(frame.code));
    let reason = frame.map(|frame| frame.reason.to_string());
    ConnectionClosedError::new("WebSocket connection closed", code, reason)
}

fn close_code_as_u16(code: CloseCode) -> Option<u16> {
    match code {
        CloseCode::Normal => Some(1000),
        CloseCode::Away => Some(1001),
        CloseCode::Protocol => Some(1002),
        CloseCode::Unsupported => Some(1003),
        CloseCode::Status => Some(1005),
        CloseCode::Abnormal => Some(1006),
        CloseCode::Invalid => Some(1007),
        CloseCode::Policy => Some(1008),
        CloseCode::Size => Some(1009),
        CloseCode::Extension => Some(1010),
        CloseCode::Error => Some(1011),
        CloseCode::Restart => Some(1012),
        CloseCode::Again => Some(1013),
        CloseCode::Tls => Some(1015),
        CloseCode::Library(value) | CloseCode::Iana(value) | CloseCode::Bad(value) => Some(value),
        CloseCode::Reserved(_) => None,
    }
}

/// Test-only delayed writer. Poll the future after enqueueing to inspect exactly
/// what the production split writer committed to an in-memory WebSocket.
#[cfg(feature = "test-support")]
pub fn delayed_socket() -> (
    Arc<dyn SocketHandle>,
    impl Future<Output = Vec<InboundFrame>>,
) {
    use std::io::Cursor;
    use tokio_tungstenite::{tungstenite::protocol::Role, WebSocketStream};

    let (socket, mut rx) = socket_queue();
    let drain = async move {
        rx.close();
        assert_eq!(rx.len(), 1, "expected one delayed frame");
        let mut bytes = Vec::new();
        {
            let ws =
                WebSocketStream::from_raw_socket(Cursor::new(&mut bytes), Role::Client, None).await;
            let (mut write, _read) = GuardedSocket(ws).split();
            write_queue(&mut write, rx).await.unwrap();
            write.close().await.unwrap();
        }
        let mut peer =
            WebSocketStream::from_raw_socket(Cursor::new(bytes), Role::Server, None).await;
        let mut frames = Vec::new();
        while let Message::Text(text) = peer.next().await.unwrap().unwrap() {
            frames.push(serde_json::from_str(&text).unwrap());
        }
        frames
    };
    (socket, drain)
}

#[tokio::test]
async fn write_stall_exits_instead_of_holding_the_socket() {
    let (tx, rx) = mpsc::unbounded_channel();
    tx.send(Outbound {
        message: Message::Ping(Vec::new()),
        scope: None,
    })
    .unwrap();
    let mut sink = Box::pin(futures_util::sink::unfold((), |(), _: Outbound| {
        std::future::pending::<Result<(), TungsteniteError>>()
    }));
    let error = write_with_heartbeat(&mut sink, rx, std::time::Duration::from_millis(10))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("stalled"));
}
