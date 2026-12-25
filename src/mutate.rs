//! The WebSocket mutation layer.
//!
//! Every WebUI mutation on this gateway is a `webui_request` envelope on the
//! authenticated socket. HTTP is not a fallback: `channels/websocket/binary_http.py`
//! hands every non-GET to the attachment bridge, which answers
//! `404 {"error":"not_found"}` for anything but `POST /api/attachments`. Reads
//! (GET) still work over HTTP and stay where they are.
//!
//! ```json
//! {"type":"webui_request","request_id":"gui-...","action":"automation.enable","payload":{"id":"..."}}
//! ```
//!
//! The reply is correlated by `request_id`:
//!
//! ```json
//! {"event":"webui_response","request_id":"gui-...","ok":true,"result":{...}}
//! {"event":"webui_response","request_id":"gui-...","ok":false,"error":{"status":404,"message":"..."}}
//! ```
//!
//! This module owns the three pieces that are pure data — the request id, the
//! envelope, the response parse — plus [`Pending`], the waiter map the socket
//! reader fills in. The socket itself lives in `gateway`; [`Transport`] is the
//! seam that lets the feature modules (`automations`, `session_ops`, `settings`,
//! `threads`) ask for a mutation without knowing about the socket.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;

/// How long a mutation waits for its `webui_response` before giving up.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

/// Generator for `request_id` values.
///
/// The gateway accepts `[A-Za-z0-9._:-]{1,128}`. A timestamp alone is not
/// enough — two mutations in the same nanosecond would collide — so a process
/// wide counter is appended. `gui-<nanos>-<seq>` is 30-ish characters and uses
/// only characters from the allowed set.
pub struct RequestId;

impl RequestId {
    pub fn next() -> String {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("gui-{nanos}-{seq}")
    }
}

/// Build one `webui_request`. Returns `(request_id, frame)` so the caller can
/// register the waiter before the frame can possibly be answered.
pub fn envelope(action: &str, payload: Value) -> (String, Value) {
    let request_id = RequestId::next();
    let frame = json!({
        "type": "webui_request",
        "request_id": request_id,
        "action": action,
        "payload": payload,
    });
    (request_id, frame)
}

/// Read one inbound frame as a mutation reply.
///
/// `None` means "not a `webui_response`" — the caller must keep looking. A
/// response with `ok:false` becomes `Some(Err(message))`, with the HTTP-ish
/// status folded into the message when the gateway sent one.
pub fn parse_response(value: &Value) -> Option<Result<Value, String>> {
    if value.get("event").and_then(Value::as_str) != Some("webui_response") {
        return None;
    }
    if value.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        return Some(Ok(value.get("result").cloned().unwrap_or(Value::Null)));
    }

    let message = value
        .pointer("/error/message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or("mutation failed");
    let status = value.pointer("/error/status").and_then(Value::as_i64);
    Some(Err(match status {
        Some(status) if status != 0 => format!("{message} (status {status})"),
        _ => message.to_string(),
    }))
}

/// Waiters for in-flight mutations, keyed by `request_id`.
///
/// The socket reader owns one clone and resolves entries as frames arrive; the
/// connection owns another and registers before sending. When the socket dies
/// the reader calls [`Pending::fail_all`], so no caller is left waiting on a
/// connection that will never answer.
#[derive(Clone, Default)]
pub struct Pending {
    inner: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
}

impl Pending {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserve a slot for `request_id`. Register before sending the frame.
    pub fn register(&self, request_id: &str) -> oneshot::Receiver<Value> {
        let (tx, rx) = oneshot::channel();
        if let Ok(mut map) = self.inner.lock() {
            map.insert(request_id.to_string(), tx);
        }
        rx
    }

    /// Drop a waiter that will never be answered (send failed, or timed out).
    pub fn forget(&self, request_id: &str) {
        if let Ok(mut map) = self.inner.lock() {
            map.remove(request_id);
        }
    }

    /// Hand `frame` to its waiter. Returns `true` when the frame was a
    /// `webui_response` for a request this map is waiting on.
    pub fn resolve(&self, frame: &Value) -> bool {
        if frame.get("event").and_then(Value::as_str) != Some("webui_response") {
            return false;
        }
        let Some(request_id) = frame.get("request_id").and_then(Value::as_str) else {
            return false;
        };
        let waiter = match self.inner.lock() {
            Ok(mut map) => map.remove(request_id),
            Err(_) => None,
        };
        match waiter {
            Some(tx) => {
                // The receiver may already be gone (timeout); that is not an error.
                let _ = tx.send(frame.clone());
                true
            }
            None => false,
        }
    }

    /// Fail every waiter. Called when the socket task ends.
    pub fn fail_all(&self) {
        if let Ok(mut map) = self.inner.lock() {
            map.clear();
        }
    }

    /// Number of waiters. Test-only.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.inner.lock().map(|map| map.len()).unwrap_or(0)
    }
}

/// The seam between a feature module and the socket.
///
/// `gateway::Connection` implements this, so a caller passes the connection it
/// already holds: `automations::enable(&connection, id).await`.
pub trait Transport {
    fn request(
        &self,
        action: &str,
        payload: Value,
        timeout: Duration,
    ) -> impl Future<Output = anyhow::Result<Value>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(id: &str) -> bool {
        !id.is_empty()
            && id.len() <= 128
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
    }

    #[test]
    fn envelope_carries_the_four_fields() {
        let (request_id, frame) = envelope("automation.enable", json!({ "id": "07a40f94" }));
        assert_eq!(frame["type"], json!("webui_request"));
        assert_eq!(frame["action"], json!("automation.enable"));
        assert_eq!(frame["request_id"], json!(request_id));
        assert_eq!(frame["payload"], json!({ "id": "07a40f94" }));
        assert!(allowed(&request_id), "bad request id: {request_id}");
    }

    #[test]
    fn envelope_keeps_a_null_payload() {
        let (_, frame) = envelope("recovery.dismiss", Value::Null);
        assert_eq!(frame["payload"], Value::Null);
    }

    #[test]
    fn request_ids_are_unique_and_well_formed() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..1000 {
            let id = RequestId::next();
            assert!(allowed(&id), "bad request id: {id}");
            assert!(seen.insert(id.clone()), "duplicate request id: {id}");
        }
        assert_eq!(seen.len(), 1000);
    }

    #[test]
    fn parses_a_successful_response() {
        let frame = json!({
            "event": "webui_response",
            "request_id": "gui-1-0",
            "ok": true,
            "result": { "deleted": true },
        });
        let parsed = parse_response(&frame).expect("is a response");
        assert_eq!(parsed.unwrap(), json!({ "deleted": true }));
    }

    #[test]
    fn a_success_without_result_is_null() {
        let frame = json!({ "event": "webui_response", "request_id": "r", "ok": true });
        assert_eq!(parse_response(&frame).unwrap().unwrap(), Value::Null);
    }

    #[test]
    fn parses_a_failed_response_with_status() {
        let frame = json!({
            "event": "webui_response",
            "request_id": "r",
            "ok": false,
            "error": { "status": 404, "message": "unknown WebUI mutation action" },
        });
        let message = parse_response(&frame).unwrap().unwrap_err();
        assert!(message.contains("unknown WebUI mutation action"), "{message}");
        assert!(message.contains("404"), "{message}");
    }

    #[test]
    fn a_failure_without_detail_still_reports_something() {
        let frame = json!({ "event": "webui_response", "request_id": "r", "ok": false });
        let message = parse_response(&frame).unwrap().unwrap_err();
        assert!(!message.trim().is_empty());
    }

    #[test]
    fn other_frames_are_not_responses() {
        assert!(parse_response(&json!({ "event": "delta", "text": "x" })).is_none());
        assert!(parse_response(&json!({ "event": "error", "detail": "boom" })).is_none());
        assert!(parse_response(&json!({})).is_none());
        assert!(parse_response(&json!("nope")).is_none());
    }

    #[tokio::test]
    async fn pending_routes_a_frame_to_its_waiter() {
        let pending = Pending::new();
        let mut rx = pending.register("gui-1-0");
        assert_eq!(pending.len(), 1);

        let frame = json!({ "event": "webui_response", "request_id": "gui-1-0", "ok": true });
        assert!(pending.resolve(&frame));
        assert_eq!(pending.len(), 0);
        assert_eq!(rx.try_recv().unwrap(), frame);

        // A second frame for the same id has no waiter left.
        assert!(!pending.resolve(&frame));
    }

    #[tokio::test]
    async fn pending_ignores_unrelated_frames() {
        let pending = Pending::new();
        let _rx = pending.register("gui-1-0");
        assert!(!pending.resolve(&json!({ "event": "delta", "text": "x" })));
        assert!(!pending.resolve(&json!({ "event": "webui_response", "request_id": "other" })));
        assert!(!pending.resolve(&json!({ "event": "webui_response" })));
        assert_eq!(pending.len(), 1);
    }

    #[tokio::test]
    async fn forget_and_fail_all_release_waiters() {
        let pending = Pending::new();
        let rx = pending.register("a");
        pending.forget("a");
        assert_eq!(pending.len(), 0);
        assert!(rx.await.is_err());

        let rx = pending.register("b");
        pending.fail_all();
        assert!(rx.await.is_err());
    }
}
