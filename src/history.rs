//! HTTP reads for the session list and a session's transcript.
//!
//! Both endpoints are the ones the WebUI/TUI use, authenticated with the
//! short-lived `api_token` handed out by `/webui/bootstrap`:
//!
//! * `GET {api_url}/api/sessions`
//! * `GET {api_url}/api/sessions/{websocket:<chat_id>}/webui-thread?limit=120&direction=latest`
//!
//! The thread endpoint returns raw gateway events, not chat rows, so the
//! event stream is folded into `user` / `assistant` / `activity` rows here.

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::time::Duration;

/// The `@handle` a session was started from. Optional on the wire.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Handle {
    #[serde(default)]
    #[allow(dead_code)] // part of the wire shape; the sidebar shows `name`
    pub id: String,
    #[serde(default)]
    pub name: String,
}

/// One entry of `GET /api/sessions`, reduced to what the sidebar shows.
#[derive(Debug, Clone, Default, Deserialize)]
#[allow(dead_code)] // `key` and `updated_at` are part of the wire shape, not yet displayed
pub struct SessionSummary {
    /// Full session key, e.g. `websocket:abc123`.
    #[serde(default)]
    pub key: String,
    /// The part after `websocket:` — what `attach` expects.
    #[serde(default)]
    pub chat_id: String,
    /// `Signal`, `Telegram`, ... for a conversation that lives in a chat app.
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub title: String,
    /// ISO timestamp, kept as text; nothing here parses dates.
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub archived: bool,
    /// Agent sedang mengerjakan giliran di topik ini.
    #[serde(default)]
    pub running: bool,
    /// Who started the session. Absent for sessions created outside a chat app.
    #[serde(default)]
    pub handle: Option<Handle>,
    /// The project this chat is pinned to. Every `/api/sessions` row carries it,
    /// and the gateway refuses to move an existing chat to another one, so this
    /// is what the composer chip shows after a sidebar click.
    #[serde(default)]
    pub workspace_scope: Option<crate::protocol::WorkspaceScope>,
    #[serde(default)]
    pub model_preset: Option<String>,
    #[serde(default)]
    pub model_options: ModelOptions,
}

/// Pilihan model per topik; `None` berarti ikut bawaan.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ModelOptions {
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// Dikirim balik apa adanya, karena gateway mengganti semua pilihan sekaligus.
    #[serde(default)]
    pub codex_fast_mode: serde_json::Value,
}

/// One rendered transcript row.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct HistoryMessage {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub content: String,
}

#[derive(Debug, Default, Deserialize)]
struct SessionList {
    #[serde(default)]
    sessions: Vec<RawSession>,
}

#[derive(Debug, Default, Deserialize)]
struct RawSession {
    #[serde(default)]
    key: String,
    /// Only chat-app rows carry it; their id cannot be derived by cutting a prefix.
    #[serde(default)]
    chat_id: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    preview: String,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    run_started_at: Option<f64>,
    #[serde(default)]
    handle: Option<Handle>,
    /// Present on every row this gateway sends; absent only for sessions stored
    /// by an older build.
    #[serde(default)]
    workspace_scope: Option<crate::protocol::WorkspaceScope>,
    #[serde(default)]
    model_preset: Option<String>,
    #[serde(default)]
    model_options: Option<ModelOptions>,
}

#[derive(Debug, Default, Deserialize)]
struct ThreadPage {
    #[serde(default)]
    events: Vec<ThreadEvent>,
}

/// A single stored gateway event. Only the fields the transcript needs are typed.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ThreadEvent {
    #[serde(default)]
    pub event: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

fn http() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .context("building HTTP client")
}

fn authorized(request: reqwest::RequestBuilder, api_token: &str) -> reqwest::RequestBuilder {
    let token = api_token.trim();
    if token.is_empty() {
        request
    } else {
        request.bearer_auth(token)
    }
}

/// Chat id and, for a chat-app conversation, the app's name.
fn identity(raw: &RawSession) -> Option<(String, Option<String>)> {
    if let Some(id) = raw.key.strip_prefix("websocket:") {
        return (!id.is_empty()).then(|| (id.to_string(), None));
    }
    if raw.kind != "channel" || raw.chat_id.is_empty() {
        return None;
    }
    // `telegram.kedua:123` is a second bot of the same app.
    let app = raw.key.split([':', '.']).next()?;
    let mut chars = app.chars();
    let name = chars.next()?.to_uppercase().chain(chars).collect();
    Some((raw.chat_id.clone(), Some(name)))
}

/// The session key behind a chat id. Chat-app ids are `channel.` plus the key
/// in unpadded base64url.
pub fn session_key(chat_id: &str) -> String {
    chat_id
        .strip_prefix("channel.")
        .and_then(decode_base64url)
        .unwrap_or_else(|| format!("websocket:{chat_id}"))
}

fn decode_base64url(text: &str) -> Option<String> {
    let (mut bits, mut have, mut out) = (0u32, 0, Vec::new());
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Percent-encode a path segment. `websocket:<id>` must become `websocket%3A<id>`.
pub fn encode_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Saved sessions, newest first as the gateway orders them.
pub async fn list_sessions(api_url: &str, api_token: &str) -> Result<Vec<SessionSummary>> {
    let url = format!("{}/api/sessions", api_url.trim_end_matches('/'));
    let response = authorized(http()?.get(&url), api_token)
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?;

    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("session list returned {status}"));
    }

    let payload: SessionList = response
        .json()
        .await
        .context("session list was not the expected JSON")?;

    Ok(payload
        .sessions
        .into_iter()
        .filter_map(|raw| {
            let (chat_id, channel) = identity(&raw)?;
            let title = if !raw.title.trim().is_empty() {
                raw.title
            } else if !raw.preview.trim().is_empty() {
                raw.preview
            } else {
                "Untitled chat".to_string()
            };
            Some(SessionSummary {
                key: raw.key,
                chat_id,
                channel,
                title,
                updated_at: raw.updated_at,
                archived: raw.archived,
                running: raw.run_started_at.is_some(),
                handle: raw.handle.filter(|h| !h.name.trim().is_empty()),
                workspace_scope: raw.workspace_scope,
                model_preset: raw.model_preset,
                model_options: raw.model_options.unwrap_or_default(),
            })
        })
        .collect())
}

/// Transcript of one session. A session the gateway has never stored is empty, not an error.
pub async fn fetch_history(
    api_url: &str,
    api_token: &str,
    chat_id: &str,
) -> Result<Vec<HistoryMessage>> {
    let key = encode_segment(&format!("websocket:{chat_id}"));
    let url = format!(
        "{}/api/sessions/{key}/webui-thread?limit=120&direction=latest",
        api_url.trim_end_matches('/')
    );
    let response = authorized(http()?.get(&url), api_token)
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?;

    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    if !status.is_success() {
        return Err(anyhow!("history request returned {status}"));
    }

    let page: ThreadPage = response
        .json()
        .await
        .context("history response was not the expected JSON")?;
    Ok(messages_from_events(&page.events))
}

/// Fold stored gateway events into chat rows.
///
/// `delta` frames accumulate into one assistant row per `turn_id`; `stream_end`
/// settles that row with the authoritative text; a final `message` replaces the
/// row it repeats instead of appending a duplicate.
pub fn messages_from_events(events: &[ThreadEvent]) -> Vec<HistoryMessage> {
    let mut rows: Vec<HistoryMessage> = Vec::new();
    // (turn_id, row index) of the assistant row currently being streamed.
    let mut stream: Option<(String, usize)> = None;
    // The last settled answer, so a final `message` repeating it is not duplicated.
    let mut last_answer: Option<(String, usize)> = None;

    for event in events {
        let text = event.text.clone().unwrap_or_default();
        let turn = event.turn_id.clone().unwrap_or_default();

        match event.event.as_str() {
            "user_message" => {
                if text.trim().is_empty() {
                    continue;
                }
                rows.push(HistoryMessage { role: "user".into(), content: text });
                stream = None;
                last_answer = None;
            }
            "delta" | "stream_end" => {
                let index = match &stream {
                    Some((open_turn, index)) if *open_turn == turn => *index,
                    _ => {
                        rows.push(HistoryMessage { role: "assistant".into(), content: String::new() });
                        let index = rows.len() - 1;
                        stream = Some((turn.clone(), index));
                        index
                    }
                };
                if event.event == "delta" {
                    rows[index].content.push_str(&text);
                } else if event.text.is_some() {
                    rows[index].content = text;
                }
                last_answer = Some((turn.clone(), index));
                if event.event == "stream_end" {
                    stream = None;
                }
            }
            "message" => {
                let kind = event.kind.as_deref().unwrap_or("");
                if kind == "reasoning" {
                    continue;
                }
                if kind == "tool_hint" || kind == "progress" {
                    // An empty activity frame would render as a blank row.
                    if !text.trim().is_empty() {
                        rows.push(HistoryMessage { role: "activity".into(), content: text });
                    }
                    continue;
                }
                if let Some((open_turn, index)) = &stream {
                    if *open_turn == turn {
                        rows[*index].content = text;
                        last_answer = Some((turn, *index));
                        stream = None;
                        continue;
                    }
                }
                // A final message can repeat the answer `stream_end` already saved.
                if let Some((answered_turn, index)) = &last_answer {
                    if *answered_turn == turn && rows[*index].content == text {
                        stream = None;
                        continue;
                    }
                }
                rows.push(HistoryMessage { role: "assistant".into(), content: text });
                last_answer = Some((turn, rows.len() - 1));
                stream = None;
            }
            "turn_end" => {
                stream = None;
                last_answer = None;
            }
            _ => {}
        }
    }

    // No row may be blank: an empty assistant bubble or an empty activity line
    // both read as a rendering bug.
    rows.retain(|row| !row.content.trim().is_empty());
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_app_rows_keep_their_own_id() {
        let row = |v| identity(&serde_json::from_value(v).unwrap());
        assert_eq!(row(serde_json::json!({"key":"websocket:a1"})), Some(("a1".into(), None)));
        assert_eq!(
            row(serde_json::json!({"key":"telegram.dua:9","kind":"channel","chat_id":"channel.x"})),
            Some(("channel.x".into(), Some("Telegram".into())))
        );
        assert_eq!(row(serde_json::json!({"key":"cron:9"})), None);
    }

    #[test]
    fn chat_ids_lead_back_to_the_session_key() {
        assert_eq!(session_key("a1"), "websocket:a1");
        assert_eq!(session_key("channel.c2lnbmFsOisxMjM"), "signal:+123");
        assert_eq!(session_key("channel.dGVsZWdyYW06OQ"), "telegram:9");
    }


    fn event(name: &str, text: &str, turn: &str) -> ThreadEvent {
        ThreadEvent {
            event: name.into(),
            text: Some(text.into()),
            turn_id: Some(turn.into()),
            kind: None,
        }
    }

    #[test]
    fn encodes_session_key() {
        assert_eq!(encode_segment("websocket:abc-1"), "websocket%3Aabc-1");
    }

    #[test]
    fn folds_stream_into_one_row() {
        let events = vec![
            event("user_message", "halo", "t1"),
            event("delta", "ha", "t1"),
            event("delta", "i", "t1"),
            event("stream_end", "hai", "t1"),
            event("message", "hai", "t1"),
        ];
        let rows = messages_from_events(&events);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].role, "user");
        assert_eq!(rows[1].role, "assistant");
        assert_eq!(rows[1].content, "hai");
    }

    #[test]
    fn drops_empty_assistant_rows() {
        let events = vec![event("user_message", "x", "t1"), event("delta", "  ", "t2")];
        let rows = messages_from_events(&events);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].role, "user");
    }

    #[test]
    fn drops_empty_activity_rows() {
        let mut hint = event("message", "", "t1");
        hint.kind = Some("tool_hint".into());
        let mut progress = event("message", "reading files", "t1");
        progress.kind = Some("progress".into());
        let rows = messages_from_events(&[hint, progress]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].role, "activity");
        assert_eq!(rows[0].content, "reading files");
    }

    #[test]
    fn reads_optional_handle() {
        let raw = r#"{"sessions":[
            {"key":"websocket:a","title":"x","handle":{"id":"1","name":"budi"}},
            {"key":"websocket:b","title":"y"}
        ]}"#;
        let payload: SessionList = serde_json::from_str(raw).unwrap();
        assert_eq!(payload.sessions[0].handle.as_ref().unwrap().name, "budi");
        assert!(payload.sessions[1].handle.is_none());
    }

    #[test]
    fn parses_session_list_shape() {
        let raw = r#"{"sessions":[
            {"key":"websocket:abc","title":"Rencana","updated_at":"2024-01-01T00:00:00Z"},
            {"key":"telegram:1","title":"ignored"},
            {"key":"websocket:","title":"empty"}
        ]}"#;
        let payload: SessionList = serde_json::from_str(raw).unwrap();
        let kept: Vec<_> = payload
            .sessions
            .into_iter()
            .filter_map(|raw| raw.key.strip_prefix("websocket:").filter(|id| !id.is_empty()).map(str::to_string))
            .collect();
        assert_eq!(kept, vec!["abc".to_string()]);
    }
}
