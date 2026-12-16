//! Correlates server response frames to in-flight requests by `request_id`.

use std::collections::HashMap;

use serde_json::Value;
use tokio::sync::oneshot;

use crate::errors::{ClientError, ConnectionClosedError, SpacemoltError};
use crate::protocol::{MutationAck, MutationResult, QueryResult, RawFrame};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind { Query, Mutation }

enum Pending {
    Query { tx: oneshot::Sender<Result<QueryResult, ClientError>> },
    Mutation {
        tx: oneshot::Sender<Result<MutationResult, ClientError>>,
        job_add: bool,
        #[allow(dead_code)]
        ack: Option<MutationAck>,
        on_ack: Option<Box<dyn FnMut(MutationAck) + Send>>,
    },
}

impl Pending {
    fn reject(self, err: ClientError) {
        match self {
            Self::Query { tx } => { let _ = tx.send(Err(err)); }
            Self::Mutation { tx, .. } => { let _ = tx.send(Err(err)); }
        }
    }
}

pub type QueryReceiver = oneshot::Receiver<Result<QueryResult, ClientError>>;
pub type MutationReceiver = oneshot::Receiver<Result<MutationResult, ClientError>>;

#[derive(Default)]
pub struct Correlator {
    pending: HashMap<String, Pending>,
}

impl Correlator {
    pub(crate) fn is_idle(&self) -> bool {
        self.pending.values().all(|p| matches!(p, Pending::Query { tx } if tx.is_closed()))
    }

    pub fn await_query(&mut self, request_id: impl Into<String>) -> QueryReceiver {
        let (tx, rx) = oneshot::channel();
        self.pending.insert(request_id.into(), Pending::Query { tx });
        rx
    }

    pub fn await_mutation(
        &mut self,
        request_id: impl Into<String>,
        on_ack: Option<Box<dyn FnMut(MutationAck) + Send>>,
    ) -> MutationReceiver {
        self.await_mutation_for(request_id, on_ack, false)
    }

    pub(crate) fn await_mutation_for(
        &mut self,
        request_id: impl Into<String>,
        on_ack: Option<Box<dyn FnMut(MutationAck) + Send>>,
        job_add: bool,
    ) -> MutationReceiver {
        let (tx, rx) = oneshot::channel();
        self.pending.insert(request_id.into(), Pending::Mutation { tx, job_add, ack: None, on_ack });
        rx
    }

    pub fn has(&self, request_id: &str) -> bool { self.pending.contains_key(request_id) }
    pub(crate) fn has_live_mutation(&self, id: &str) -> bool { matches!(self.pending.get(id), Some(Pending::Mutation { tx, .. }) if !tx.is_closed()) }
    pub(crate) fn has_live_query(&self, id: &str) -> bool { matches!(self.pending.get(id), Some(Pending::Query { tx }) if !tx.is_closed()) }

    pub(crate) fn reject_query(&mut self, request_id: &str, error: ClientError) {
        if let Some(Pending::Query { tx }) = self.pending.remove(request_id) { let _ = tx.send(Err(error)); }
    }

    pub fn cancel(&mut self, request_id: &str) { self.pending.remove(request_id); }

    pub fn handle(&mut self, frame: &RawFrame) -> bool {
        let Some(request_id) = frame.request_id.as_deref() else { return false; };
        if !self.pending.contains_key(request_id) { return false; }

        if matches!(self.pending.get(request_id), Some(Pending::Mutation { job_add: true, .. })) && !valid_job_frame(frame) {
            if let Some(pending) = self.pending.remove(request_id) {
                pending.reject(ClientError::Server(SpacemoltError::new("invalid_response", "Inconsistent facility job response")));
            }
            return true;
        }

        match frame.kind.as_str() {
            "result" => self.handle_result(request_id, frame),
            "action_result" => self.handle_action_result(request_id, frame),
            "action_error" => self.reject_frame(request_id, frame, true),
            "error" => self.reject_frame(request_id, frame, false),
            _ => false,
        }
    }

    pub fn reject_all_connection_closed(&mut self, err: ConnectionClosedError) {
        for item in std::mem::take(&mut self.pending).into_values() {
            item.reject(ClientError::ConnectionClosed(err.clone()));
        }
    }

    pub fn reject_all_server_error(&mut self, err: SpacemoltError) {
        for item in std::mem::take(&mut self.pending).into_values() {
            item.reject(ClientError::Server(err.clone()));
        }
    }

    fn handle_result(&mut self, request_id: &str, frame: &RawFrame) -> bool {
        let Some(payload) = frame.payload.as_ref() else { return true; };
        let result = payload.get("result").cloned().unwrap_or(Value::Null);
        let structured = payload.get("structuredContent").or_else(|| payload.get("structured_content")).cloned();
        match self.pending.remove(request_id) {
            Some(Pending::Query { tx }) => { let _ = tx.send(Ok(QueryResult { result, structured_content: structured })); true }
            Some(Pending::Mutation { tx, job_add, ack: _, mut on_ack }) => {
                if let Some(next_ack) = extract_pending_ack(structured.as_ref()) {
                    if let Some(h) = on_ack.as_mut() { h(next_ack.clone()); }
                    self.pending.insert(request_id.to_string(), Pending::Mutation { tx, job_add, ack: Some(next_ack), on_ack });
                    return true;
                }
                let command = structured.as_ref().and_then(|v| v.get("command")).and_then(Value::as_str).unwrap_or_default().to_string();
                let _ = tx.send(Ok(MutationResult {
                    command, tick: 0, delta: serde_json::json!({ "details": structured }),
                    auto_docked: false, auto_undocked: false,
                }));
                true
            }
            None => false,
        }
    }

    fn handle_action_result(&mut self, request_id: &str, frame: &RawFrame) -> bool {
        let Some(Pending::Mutation { tx, .. }) = self.pending.remove(request_id) else { return true; };
        let p = frame.payload.as_ref();
        let _ = tx.send(Ok(MutationResult {
            command: p.and_then(|v| v.get("command")).and_then(Value::as_str).unwrap_or_default().to_string(),
            tick: p.and_then(|v| v.get("tick")).and_then(Value::as_u64).unwrap_or_default(),
            delta: p.and_then(|v| v.get("result")).cloned().unwrap_or(Value::Null),
            auto_docked: p.and_then(|v| v.get("auto_docked")).and_then(Value::as_bool).unwrap_or(false),
            auto_undocked: p.and_then(|v| v.get("auto_undocked")).and_then(Value::as_bool).unwrap_or(false),
        }));
        true
    }

    fn reject_frame(&mut self, request_id: &str, frame: &RawFrame, is_action_error: bool) -> bool {
        let Some(pending) = self.pending.remove(request_id) else { return false; };
        pending.reject(ClientError::Server(raw_error(frame, is_action_error)));
        true
    }
}

fn job_metadata(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().all(job_metadata),
        Value::Object(fields) => fields.iter().all(|(k, v)| job_metadata_field(k, v)),
        _ => true,
    }
}

fn job_metadata_field(key: &str, v: &Value) -> bool {
    !matches!(
        key,
        "structuredContent" | "structured_content" | "result" | "details" | "success"
        | "status" | "pending" | "pending_command" | "error" | "code" | "command" | "job_id"
        | "recipe_id" | "recipe" | "facility_id" | "runs" | "action" | "kind" | "mode"
    ) && job_metadata(v)
}

fn job_command(value: &Value) -> bool { matches!(value.as_str(), Some("job_add" | "facility")) }

fn job_envelope(value: &Value, children: &[&str], success: bool) -> bool {
    value.as_object().is_some_and(|fields| {
        fields.iter().all(|(key, v)| match key.as_str() {
            k if children.contains(&k) => true,
            "command" => job_command(v),
            "success" => v == success,
            "error" | "pending_command" => v.is_null(),
            "code" if !success => v.is_string(),
            _ => job_metadata_field(key, v),
        })
    })
}

fn valid_job_frame(frame: &RawFrame) -> bool {
    let Some(payload) = frame.payload.as_ref() else { return false; };
    let action = || payload.get("command").is_some_and(job_command) && payload.get("tick").is_some_and(Value::is_u64);
    match frame.kind.as_str() {
        "action_result" => {
            action()
                && job_envelope(payload, &["result"], true)
                && payload.get("result").is_some_and(|delta| {
                    job_envelope(delta, &["details"], true) && delta.get("details").is_some_and(|d| d.get("details").is_none())
                })
        }
        "result" => {
            let (key, structured) = match (payload.get("structuredContent"), payload.get("structured_content")) {
                (Some(v), None) => ("structuredContent", v),
                (None, Some(v)) => ("structured_content", v),
                _ => return false,
            };
            if !job_envelope(payload, &[key, "result"], true) { return false; }
            let ack = extract_pending_ack(Some(structured)).is_some();
            let rendered = match payload.get("result") {
                Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
                    "pending" => ack,
                    "" | "error" | "failed" | "failure" | "rejected" | "rate_limited" => false,
                    _ => true,
                },
                Some(v @ Value::Object(_)) => job_metadata(v),
                _ => false,
            };
            if !rendered { return false; }
            if ack {
                return if structured.get("pending") == Some(&Value::Bool(true)) {
                    job_envelope(structured, &["pending"], true)
                } else {
                    job_envelope(structured, &["details"], true)
                        && job_envelope(&structured["details"], &["pending"], true)
                };
            }
            job_envelope(structured, &["details"], true)
        }
        "action_error" | "error" => {
            (frame.kind == "error" || action())
                && job_envelope(payload, &["details"], false)
                && payload.get("details").is_none_or(job_metadata)
        }
        _ => true,
    }
}

pub fn extract_pending_ack(structured: Option<&Value>) -> Option<MutationAck> {
    let parse = |v: &Value| {
        v.get("pending").and_then(Value::as_bool).filter(|&p| p).map(|_| MutationAck {
            pending: true,
            command: v.get("command").and_then(Value::as_str).unwrap_or_default().to_string(),
            message: v.get("message").and_then(Value::as_str).unwrap_or_default().to_string(),
        })
    };
    let s = structured?;
    parse(s).or_else(|| s.get("details").and_then(parse))
}

fn raw_error(frame: &RawFrame, is_action_error: bool) -> SpacemoltError {
    let p = frame.payload.as_ref();
    let get_str = |k| p.and_then(|v| v.get(k)).and_then(Value::as_str).map(str::to_string);
    SpacemoltError {
        code: get_str("code").unwrap_or_default(),
        message: get_str("message").unwrap_or_default(),
        details: p.and_then(|v| v.get("details")).cloned(),
        request_id: frame.request_id.clone(),
        command: if is_action_error { get_str("command") } else { None },
        tick: if is_action_error { p.and_then(|v| v.get("tick")).and_then(Value::as_u64) } else { None },
        pending_command: if is_action_error { None } else { get_str("pending_command") },
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use super::*;

    fn frame(kind: &str, request_id: &str, payload: Value) -> RawFrame {
        RawFrame { kind: kind.into(), request_id: Some(request_id.into()), payload: Some(payload) }
    }

    #[tokio::test]
    async fn query_resolves_on_result_frame() {
        let mut c = Correlator::default();
        let rx = c.await_query("q1");
        assert!(c.handle(&frame("result", "q1", json!({"result":"ok","structuredContent":{"answer":42}}))));
        let res = rx.await.unwrap().unwrap();
        assert_eq!((res.result, res.structured_content), (json!("ok"), Some(json!({"answer":42}))));
        assert!(!c.has("q1"));
    }

    #[tokio::test]
    async fn query_resolves_snake_case_structured_content() {
        let mut c = Correlator::default();
        let rx = c.await_query("q1");
        assert!(c.handle(&frame("result", "q1", json!({"result":"ok","structured_content":{"answer":42}}))));
        let res = rx.await.unwrap().unwrap();
        assert_eq!((res.result, res.structured_content), (json!("ok"), Some(json!({"answer":42}))));
        assert!(!c.has("q1"));
    }

    #[tokio::test]
    async fn mutation_waits_after_top_level_pending_ack() {
        let mut c = Correlator::default();
        let rx = c.await_mutation("m1", None);
        assert!(c.handle(&frame("result", "m1", json!({"result":"pending","structuredContent":{"pending":true,"command":"mine","message":"queued"}}))));
        assert!(c.has("m1"));
        assert!(c.handle(&frame("action_result", "m1", json!({"command":"mine","tick":7,"result":{"cargo":[]}}))));
        let res = rx.await.unwrap().unwrap();
        assert_eq!((res.command.as_str(), res.tick, res.delta), ("mine", 7, json!({"cargo":[]})));
    }

    #[tokio::test]
    async fn mutation_waits_after_nested_pending_ack() {
        let mut c = Correlator::default();
        let rx = c.await_mutation("m2", None);
        assert!(c.handle(&frame("result", "m2", json!({"result":"pending","structuredContent":{"details":{"pending":true,"command":"jump","message":"queued"},"location":{}}}))));
        assert!(c.has("m2"));
        assert!(c.handle(&frame("action_result", "m2", json!({"command":"jump","tick":8,"result":{"location":{"system_id":"sol"}}}))));
        let res = rx.await.unwrap().unwrap();
        assert_eq!((res.command.as_str(), res.delta), ("jump", json!({"location":{"system_id":"sol"}})));
    }

    #[tokio::test]
    async fn mutation_result_without_pending_resolves_synchronously() {
        let mut c = Correlator::default();
        let rx = c.await_mutation("m3", None);
        assert!(c.handle(&frame("result", "m3", json!({"result":"quote","structuredContent":{"dry_run":true}}))));
        let res = rx.await.unwrap().unwrap();
        assert_eq!((res.tick, res.delta), (0, json!({"details":{"dry_run":true}})));
    }
}
