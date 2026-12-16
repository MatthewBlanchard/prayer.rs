//! Injectable socket boundary for account transport behavior.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::{Error as TungsteniteError, Message};

use crate::account::ScopedQuery;
use crate::errors::ConnectionClosedError;
use crate::protocol::{InboundFrame, RawFrame};

pub type BoxedConnect =
    Pin<Box<dyn Future<Output = Result<Arc<dyn SocketHandle>, ConnectionClosedError>> + Send>>;

pub trait SocketHandle: Send + Sync {
    fn send(&self, frame: InboundFrame) -> Result<(), ConnectionClosedError>;
    fn send_scoped(&self, frame: InboundFrame, _scope: ScopedQuery) -> Result<(), ConnectionClosedError> {
        self.send(frame)
    }
    fn close(&self);
}

pub trait SocketFactory: Send + Sync {
    fn connect(&self, url: String, callbacks: SocketCallbacks) -> BoxedConnect;
}

#[derive(Debug, Clone, Default)]
pub struct TokioWebSocketFactory;

impl SocketFactory for TokioWebSocketFactory {
    fn connect(&self, url: String, callbacks: SocketCallbacks) -> BoxedConnect {
        Box::pin(async move {
            let (stream, _) = tokio_tungstenite::connect_async(url.as_str()).await.map_err(ws_err)?;
            let (mut write, mut read) = GuardedSocket(stream).split();
            let (socket, rx) = socket_queue();
            let closed = Arc::new(AtomicBool::new(false));

            let (cb_w, closed_w) = (callbacks.clone(), Arc::clone(&closed));
            let writer = tokio::spawn(async move {
                if let Err(err) = write_with_heartbeat(&mut write, rx, Duration::from_secs(15)).await {
                    notify_close_once(&cb_w, &closed_w, err);
                }
            });
            tokio::spawn(async move {
                struct StopWriter(tokio::task::JoinHandle<()>);
                impl Drop for StopWriter { fn drop(&mut self) { self.0.abort(); } }
                let _writer = StopWriter(writer);
                while let Ok(Some(next)) = tokio::time::timeout(Duration::from_secs(75), read.next()).await {
                    match next {
                        Ok(Message::Text(text)) => callbacks.raw_message(&text),
                        Ok(Message::Binary(bytes)) => if let Ok(t) = std::str::from_utf8(&bytes) { callbacks.raw_message(t); },
                        Ok(Message::Close(frame)) => { notify_close_once(&callbacks, &closed, close_error_from_frame(frame)); return; }
                        Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {}
                        Err(err) => { notify_close_once(&callbacks, &closed, ws_err(err)); return; }
                    }
                }
                notify_close_once(&callbacks, &closed, ConnectionClosedError::new("WebSocket connection closed", None, None));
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
        match frame.scope { Some(scope) => scope.dispatch(commit).unwrap_or(Ok(())), None => commit() }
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
    write_limit: Duration,
) -> Result<(), ConnectionClosedError> {
    loop {
        let frame = match tokio::time::timeout(Duration::from_secs(25), rx.recv()).await {
            Ok(None) => return Ok(()),
            Ok(Some(frame)) => frame,
            Err(_) => Outbound { message: Message::Ping(Vec::new()), scope: None },
        };
        let close = frame.message.is_close();
        tokio::time::timeout(write_limit, write.send(frame))
            .await
            .map_err(|_| ConnectionClosedError::new("socket write stalled", None, None))?
            .map_err(ws_err)?;
        if close { return Ok(()); }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn write_queue<S: Sink<Outbound> + Unpin>(
    write: &mut S,
    mut rx: mpsc::UnboundedReceiver<Outbound>,
) -> Result<(), S::Error> {
    while let Some(frame) = rx.recv().await { write.send(frame).await?; }
    Ok(())
}

struct TokioWebSocketHandle {
    tx: mpsc::UnboundedSender<Outbound>,
}

impl TokioWebSocketHandle {
    fn enqueue(&self, frame: InboundFrame, scope: Option<ScopedQuery>) -> Result<(), ConnectionClosedError> {
        let text = serde_json::to_string(&frame)
            .map_err(|err| ConnectionClosedError::new(format!("failed to serialize frame: {err}"), None, None))?;
        self.tx.send(Outbound { message: Message::Text(text), scope })
            .map_err(|_| ConnectionClosedError::new("cannot send on a closed socket", None, None))
    }
}

impl SocketHandle for TokioWebSocketHandle {
    fn send(&self, frame: InboundFrame) -> Result<(), ConnectionClosedError> { self.enqueue(frame, None) }
    fn send_scoped(&self, frame: InboundFrame, scope: ScopedQuery) -> Result<(), ConnectionClosedError> { self.enqueue(frame, Some(scope)) }
    fn close(&self) { let _ = self.tx.send(Outbound { message: Message::Close(None), scope: None }); }
}

#[derive(Clone)]
pub struct SocketCallbacks {
    on_frame: Arc<dyn Fn(RawFrame) + Send + Sync>,
    on_close: Arc<dyn Fn(ConnectionClosedError) + Send + Sync>,
}

impl SocketCallbacks {
    pub fn new(
        on_frame: impl Fn(RawFrame) + Send + Sync + 'static,
        on_close: impl Fn(ConnectionClosedError) + Send + Sync + 'static,
    ) -> Self {
        Self { on_frame: Arc::new(on_frame), on_close: Arc::new(on_close) }
    }

    pub fn frame(&self, frame: RawFrame) { (self.on_frame)(frame); }

    pub fn raw_message(&self, data: &str) {
        for line in data.split('\n').filter(|l| !l.is_empty()) {
            match serde_json::from_str::<RawFrame>(line) {
                Ok(frame) => self.frame(frame),
                Err(err) => {
                    let head: String = line.chars().take(200).collect();
                    if line.chars().count() > 400 {
                        let mut tail: Vec<char> = line.chars().rev().take(200).collect();
                        tail.reverse();
                        let tail: String = tail.into_iter().collect();
                        eprintln!("[spacemolt] dropped unparseable frame ({} bytes): {err} | head={head:?} tail={tail:?}", line.len());
                    } else {
                        eprintln!("[spacemolt] dropped unparseable frame ({} bytes): {err} | head={head:?}", line.len());
                    }
                }
            }
        }
    }

    pub fn close(&self, err: ConnectionClosedError) { (self.on_close)(err); }
}

fn notify_close_once(callbacks: &SocketCallbacks, closed: &AtomicBool, err: ConnectionClosedError) {
    if !closed.swap(true, Ordering::SeqCst) { callbacks.close(err); }
}

fn ws_err(err: TungsteniteError) -> ConnectionClosedError { ConnectionClosedError::new(err.to_string(), None, None) }

fn close_error_from_frame(frame: Option<CloseFrame<'static>>) -> ConnectionClosedError {
    let code = frame.as_ref().and_then(|f| close_code_as_u16(f.code));
    let reason = frame.map(|f| f.reason.to_string());
    ConnectionClosedError::new("WebSocket connection closed", code, reason)
}

fn close_code_as_u16(code: CloseCode) -> Option<u16> {
    Some(match code {
        CloseCode::Normal => 1000, CloseCode::Away => 1001, CloseCode::Protocol => 1002,
        CloseCode::Unsupported => 1003, CloseCode::Status => 1005, CloseCode::Abnormal => 1006,
        CloseCode::Invalid => 1007, CloseCode::Policy => 1008, CloseCode::Size => 1009,
        CloseCode::Extension => 1010, CloseCode::Error => 1011, CloseCode::Restart => 1012,
        CloseCode::Again => 1013, CloseCode::Tls => 1015,
        CloseCode::Library(v) | CloseCode::Iana(v) | CloseCode::Bad(v) => v,
        CloseCode::Reserved(_) => return None,
    })
}

#[cfg(feature = "test-support")]
pub fn delayed_socket() -> (Arc<dyn SocketHandle>, impl Future<Output = Vec<InboundFrame>>) {
    use std::io::Cursor;
    use tokio_tungstenite::{tungstenite::protocol::Role, WebSocketStream};

    let (socket, mut rx) = socket_queue();
    let drain = async move {
        rx.close();
        assert_eq!(rx.len(), 1, "expected one delayed frame");
        let mut bytes = Vec::new();
        {
            let ws = WebSocketStream::from_raw_socket(Cursor::new(&mut bytes), Role::Client, None).await;
            let (mut write, _read) = GuardedSocket(ws).split();
            write_queue(&mut write, rx).await.unwrap();
            write.close().await.unwrap();
        }
        let mut peer = WebSocketStream::from_raw_socket(Cursor::new(bytes), Role::Server, None).await;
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
    tx.send(Outbound { message: Message::Ping(Vec::new()), scope: None }).unwrap();
    let mut sink = Box::pin(futures_util::sink::unfold((), |(), _: Outbound| {
        std::future::pending::<Result<(), TungsteniteError>>()
    }));
    let err = write_with_heartbeat(&mut sink, rx, Duration::from_millis(10)).await.unwrap_err();
    assert!(err.to_string().contains("stalled"));
}
