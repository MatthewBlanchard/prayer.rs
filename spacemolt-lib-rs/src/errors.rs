//! Error types surfaced by the SpaceMolt client.

use std::time::Duration;

use serde_json::Value;
use thiserror::Error;

use crate::protocol::{ActionErrorFrame, ErrorFrame};

/// A server-reported error.
#[derive(Debug, Clone, PartialEq, Error)]
#[error("{message}")]
pub struct SpacemoltError {
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
    pub request_id: Option<String>,
    pub command: Option<String>,
    pub tick: Option<u64>,
    pub pending_command: Option<String>,
}

impl SpacemoltError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
            request_id: None,
            command: None,
            tick: None,
            pending_command: None,
        }
    }

    /// Server-provided delay before retrying this operation, when present.
    pub fn retry_after(&self) -> Option<Duration> {
        let seconds = self
            .details
            .as_ref()
            .and_then(|d| d.get("retry_after"))
            .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse::<f64>().ok()))
            .or_else(|| retry_after_seconds_from_message(&self.message))?;
        Some(Duration::from_millis((seconds.max(0.0) * 1_000.0).round() as u64))
    }
}

fn retry_after_seconds_from_message(message: &str) -> Option<f64> {
    let lower = message.to_ascii_lowercase();
    ["retry in ", "try again in ", "retry after "].into_iter().find_map(|marker| {
        let (_, rest) = lower.split_once(marker)?;
        rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<String>().parse::<f64>().ok()
    })
}

pub fn error_from_frame(frame: &ErrorFrame) -> SpacemoltError {
    SpacemoltError {
        code: frame.payload.code.clone(),
        message: frame.payload.message.clone(),
        details: frame.payload.details.clone(),
        request_id: frame.request_id.clone(),
        command: None,
        tick: None,
        pending_command: frame.payload.pending_command.clone(),
    }
}

pub fn error_from_action_frame(frame: &ActionErrorFrame) -> SpacemoltError {
    SpacemoltError {
        code: frame.payload.code.clone(),
        message: frame.payload.message.clone(),
        details: frame.payload.details.clone(),
        request_id: frame.request_id.clone(),
        command: Some(frame.payload.command.clone()),
        tick: Some(frame.payload.tick),
        pending_command: None,
    }
}

/// Raised against every in-flight request when the socket closes.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct ConnectionClosedError {
    pub message: String,
    pub code: Option<u16>,
    pub reason: Option<String>,
}

impl ConnectionClosedError {
    pub fn new(message: impl Into<String>, code: Option<u16>, reason: Option<String>) -> Self {
        Self { message: message.into(), code, reason }
    }
}

pub const CLOSE_CODE_SESSION_REPLACED: u16 = 4001;
pub const CLOSE_CODE_AUTH_TIMEOUT: u16 = 4002;
pub const CLOSE_CODE_CONNECTION_RATE_LIMITED: u16 = 4003;

/// Parse `retry_after=<seconds>` from a connection-rate-limited close reason.
pub fn retry_after_ms_from_close(err: &ConnectionClosedError) -> Option<u64> {
    if err.code != Some(CLOSE_CODE_CONNECTION_RATE_LIMITED) { return None; }
    let (_, rest) = err.reason.as_deref()?.split_once("retry_after=")?;
    let seconds: u64 = rest.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()?;
    Some(seconds * 1_000)
}

/// Top-level client error.
#[derive(Debug, Error)]
pub enum ClientError {
    #[error("mutation lane busy")]
    MutationBusy,
    #[error(transparent)]
    Server(#[from] SpacemoltError),
    #[error(transparent)]
    ConnectionClosed(#[from] ConnectionClosedError),
    #[error("timeout: {0}")]
    Timeout(String),
    #[error("credential store: {0}")]
    CredentialStore(String),
    #[error("registration succeeded for {username}, but account setup failed: {message}")]
    PostRegistration { username: String, password: String, player_id: String, message: String },
    #[error("unknown action: {0}")]
    UnknownAction(String),
    #[error("not implemented yet: {0}")]
    NotImplemented(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_retry_after_from_connection_rate_limit_close() {
        let err = ConnectionClosedError::new("closed", Some(CLOSE_CODE_CONNECTION_RATE_LIMITED), Some("connection_rate_limited retry_after=30".into()));
        assert_eq!(retry_after_ms_from_close(&err), Some(30_000));
    }

    #[test]
    fn ignores_retry_after_for_other_close_codes() {
        let err = ConnectionClosedError::new("closed", Some(CLOSE_CODE_AUTH_TIMEOUT), Some("retry_after=30".into()));
        assert_eq!(retry_after_ms_from_close(&err), None);
    }

    #[test]
    fn reads_server_retry_after_without_rendering_the_error() {
        let mut err = SpacemoltError::new("rate_limited", "Too many requests");
        err.details = Some(serde_json::json!({ "retry_after": 2.5 }));
        assert_eq!(err.retry_after(), Some(Duration::from_millis(2_500)));
    }

    #[test]
    fn reads_server_retry_after_from_original_message_field() {
        let err = SpacemoltError::new("rate_limited", "Try again in 1.25 seconds");
        assert_eq!(err.retry_after(), Some(Duration::from_millis(1_250)));
    }
}
