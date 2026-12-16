//! Compatibility decoder for execution responses predating the generated DTO boundary.

use serde_json::Value;
use crate::engine::EngineExecutionResult;
use super::RuntimeOperation;

pub(super) fn complete(result: EngineExecutionResult) -> RuntimeOperation {
    RuntimeOperation::Complete { result }
}

fn result(result_message: Option<String>, completed: bool, halt_script: bool) -> EngineExecutionResult {
    EngineExecutionResult { result_message, completed, halt_script }
}

pub(super) fn completed_with_message(msg: impl Into<String>) -> EngineExecutionResult { result(Some(msg.into()), true, false) }
pub(super) fn halted_with_message(msg: impl Into<String>) -> EngineExecutionResult { result(Some(msg.into()), true, true) }
pub(super) fn incomplete_with_message(msg: impl Into<String>) -> EngineExecutionResult { result(Some(msg.into()), false, false) }
pub(super) fn completed_with_api_message(v: &Value) -> EngineExecutionResult { result(extract_result_message(v), true, false) }
pub(super) fn incomplete_with_api_message(v: &Value) -> EngineExecutionResult { result(extract_result_message(v), false, false) }

pub(crate) fn has_error_payload(v: &Value) -> bool {
    v.get("error").is_some() || v.get("result").and_then(|r| r.get("error")).is_some()
}

pub(crate) fn error_code(v: &Value) -> Option<String> {
    v.get("error")
        .and_then(|e| e.get("code").and_then(Value::as_str).or_else(|| e.as_str()))
        .or_else(|| v.get("result").and_then(|r| r.get("error")).and_then(Value::as_str))
        .map(ToOwned::to_owned)
}

pub(crate) fn is_mine_depleted(v: &Value) -> bool {
    error_code(v).is_some_and(|c| c.to_ascii_lowercase().contains("depleted"))
        || extract_result_message(v).is_some_and(|m| m.to_ascii_lowercase().contains("depleted"))
}

pub(crate) fn extract_crossing_order_ids(v: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(error) = v.get("error") { collect_order_ids(error, &mut ids); }
    ids.sort();
    ids.dedup();
    ids
}

fn collect_order_ids(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for key in ["order_id", "orderId"] {
                if let Some(id) = map.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                    out.push(id.to_string());
                }
            }
            if let Some(ids) = map.get("order_ids").and_then(Value::as_array) {
                out.extend(ids.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string));
            }
            map.values().for_each(|n| collect_order_ids(n, out));
        }
        Value::Array(items) => items.iter().for_each(|i| collect_order_ids(i, out)),
        _ => {}
    }
}

pub(crate) fn extract_result_message(v: &Value) -> Option<String> {
    v.get("result")
        .and_then(|r| r.get("message").or_else(|| r.get("error")).or_else(|| r.get("status")))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_each_supported_error_envelope() {
        assert_eq!(error_code(&json!({"error": {"code": "depleted"}})).as_deref(), Some("depleted"));
        assert_eq!(error_code(&json!({"error": "legacy"})).as_deref(), Some("legacy"));
        assert_eq!(error_code(&json!({"result": {"error": "mcp"}})).as_deref(), Some("mcp"));
        assert_eq!(extract_result_message(&json!({"result": {"message": "done"}})).as_deref(), Some("done"));
        assert_eq!(extract_result_message(&json!({"result": {"error": "failed"}})).as_deref(), Some("failed"));
        assert_eq!(extract_result_message(&json!({"result": {"status": "queued"}})).as_deref(), Some("queued"));
    }

    #[test]
    fn decodes_persisted_crossing_order_aliases() {
        let value = json!({"error": {"details": [{"order_id": "a"}, {"orderId": "b"}]}});
        assert_eq!(extract_crossing_order_ids(&value), vec!["a", "b"]);
    }
}
