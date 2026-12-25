//! Rename, pin, archive, delete and fork a session.
//!
//! Every shape below was read off the running gateway, not guessed:
//!
//! * `GET /api/webui/sidebar-state` with `Authorization: Bearer <api_token>`
//!   returns the sidebar state: `pinned_keys`, `title_overrides`,
//!   `session_order`, `view`, ...
//! * Every mutation is WebSocket-only. `POST /api/webui/sidebar-state/update`
//!   answers `404 {"error":"not_found"}` over HTTP: every non-GET is handed to
//!   the attachment bridge, which only knows `POST /api/attachments`. Mutations
//!   therefore go through [`Transport::request`] on the socket the caller
//!   already holds — see [`SessionOps::new`].
//! * `sidebar.update` replaces the whole state (`{"state": {...}}`); a partial
//!   payload is refused with 400 "missing state". Rename and pin
//!   therefore read the state first (plain `GET`, which works) and send it back
//!   with one field changed.
//! * `session.delete` takes `{"key": "<session key>"}` and answers
//!   `{"deleted": bool}`, or `{"blocked_by_automations": true, ...}`.
//! * `fork_chat` has no HTTP endpoint at all. It is its own WebSocket frame type
//!   (not a `webui_request`) and answers with an `attached` event carrying the
//!   new chat id. It keeps its own short-lived socket, and mints a fresh
//!   handshake token for it: the startup token is single-use and already spent.

use anyhow::{anyhow, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::mutate::Transport;

/// Same shape as `gateway::WsStream`. Spelled out here so this module does not
/// depend on the binary crate's transport module.
type WsStream = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

const TIMEOUT: Duration = Duration::from_secs(15);

/// The two credentials a mutation needs. They are not interchangeable.
pub struct Creds<'a> {
    /// Base URL, e.g. `http://127.0.0.1:8765`.
    pub api_url: &'a str,
    /// `api_token` from `/webui/bootstrap`. HTTP reads only.
    pub api_token: &'a str,
    /// `channels.websocket.tokenIssueSecret`. Only used to mint a fresh
    /// handshake token for a one-shot socket.
    pub secret: &'a str,
}

/// The sidebar state as the gateway stores it.
///
/// Kept as raw JSON on purpose: the gateway owns the schema, and a field this
/// client does not know about must survive a round trip untouched.
#[derive(Debug, Clone, Default)]
pub struct SidebarState(Value);

impl SidebarState {
    pub fn from_json(value: Value) -> Self {
        Self(value)
    }

    pub fn as_json(&self) -> &Value {
        &self.0
    }

    fn string_list(&self, field: &str) -> Vec<String> {
        self.0
            .get(field)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn set_string_list(&mut self, field: &str, items: Vec<String>) {
        if !self.0.is_object() {
            self.0 = Value::Object(Map::new());
        }
        if let Some(object) = self.0.as_object_mut() {
            object.insert(field.to_string(), json!(items));
        }
    }

    pub fn pinned_keys(&self) -> Vec<String> {
        self.string_list("pinned_keys")
    }

    /// Topik yang dikelompokkan sebagai panel di WebUI.
    pub fn groups(&self) -> Vec<Vec<String>> {
        let tabs = self.0.pointer("/workbench/tabs").and_then(Value::as_object);
        tabs.into_iter()
            .flat_map(|tabs| tabs.values())
            .filter_map(|tab| tab.get("paneKeys")?.as_array())
            .map(|keys| keys.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>())
            .filter(|keys| keys.len() > 1)
            .collect()
    }

    pub fn title_overrides(&self) -> Map<String, Value> {
        self.0
            .get("title_overrides")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    /// Nama proyek pengganti menurut [`project_key`].
    pub fn project_names(&self) -> std::collections::HashMap<String, String> {
        let names = self.0.get("project_name_overrides").and_then(Value::as_object);
        names.into_iter().flatten().filter_map(|(path, name)| Some((project_key(path), name.as_str()?.to_string()))).collect()
    }

    /// Nama kosong mengembalikan nama foldernya.
    pub fn set_project_name(&mut self, path: &str, name: &str) {
        let (key, name) = (project_key(path), name.trim());
        if !self.0.is_object() {
            self.0 = json!({});
        }
        if !self.0["project_name_overrides"].is_object() {
            self.0["project_name_overrides"] = json!({});
        }
        if let Some(names) = self.0["project_name_overrides"].as_object_mut() {
            names.retain(|old, _| project_key(old) != key);
            if !name.is_empty() {
                names.insert(key, name.into());
            }
        }
    }

    /// Set or clear the display title of one session.
    pub fn set_title(&mut self, session_key: &str, title: &str) {
        if !self.0.is_object() {
            self.0 = Value::Object(Map::new());
        }
        let Some(object) = self.0.as_object_mut() else {
            return;
        };
        let overrides = object
            .entry("title_overrides")
            .or_insert_with(|| Value::Object(Map::new()));
        if !overrides.is_object() {
            *overrides = Value::Object(Map::new());
        }
        let Some(overrides) = overrides.as_object_mut() else {
            return;
        };
        let title = title.trim();
        if title.is_empty() {
            overrides.remove(session_key);
        } else {
            overrides.insert(session_key.to_string(), Value::String(title.to_string()));
        }
    }

    pub fn set_pinned(&mut self, session_key: &str, pinned: bool) {
        let mut keys = self.pinned_keys();
        toggle_key(&mut keys, session_key, pinned);
        self.set_string_list("pinned_keys", keys);
    }
}

/// Bentuk path yang dipakai WebUI sebagai kunci nama proyek.
pub fn project_key(path: &str) -> String {
    let mut path = path.replace('\\', "/");
    if path.as_bytes().get(1) == Some(&b':') && path.as_bytes()[0].is_ascii_lowercase() {
        path[..1].make_ascii_uppercase();
    }
    let short = path.trim_end_matches('/');
    if short.is_empty() { "/".into() } else { short.into() }
}

/// Add or remove one key, keeping the order the gateway already had.
fn toggle_key(keys: &mut Vec<String>, key: &str, present: bool) {
    let existing = keys.iter().position(|item| item == key);
    match (present, existing) {
        (true, None) => keys.push(key.to_string()),
        (false, Some(index)) => {
            keys.remove(index);
        }
        _ => {}
    }
}

/// `sidebar.update` payload. The gateway replaces the whole state, so this is
/// always the full snapshot, never a patch.
pub fn sidebar_update_payload(state: &SidebarState) -> Value {
    json!({ "state": state.as_json() })
}

/// `sessions.archive` payload.
pub fn archive_payload(session_keys: &[String], archived: bool) -> Value {
    json!({ "keys": session_keys, "archived": archived })
}

/// `session.delete` payload.
pub fn delete_payload(session_key: &str, confirmed: &[String]) -> Value {
    json!({ "key": session_key, "confirmed_automation_ids": confirmed })
}

/// An automation that would be deleted together with its session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedJob {
    pub id: String,
    pub name: String,
}

/// The automations standing in the way of a delete; empty when it went through.
pub fn blocking_jobs(result: &Value) -> Vec<OwnedJob> {
    if result.get("blocked_by_automations").and_then(Value::as_bool) != Some(true) {
        return Vec::new();
    }
    let text = |job: &Value, field: &str| job.get(field).and_then(Value::as_str).unwrap_or("").to_string();
    result
        .get("automations")
        .and_then(Value::as_array)
        .map(|jobs| jobs.iter().map(|job| OwnedJob { id: text(job, "id"), name: text(job, "name") }).collect())
        .unwrap_or_default()
}

/// `fork_chat` frame. `source_chat_id` is the bare chat id, not the session key.
pub fn fork_frame(request_id: &str, chat_id: &str, before_user_index: usize, title: &str) -> Value {
    json!({
        "type": "fork_chat",
        "request_id": request_id,
        "source_chat_id": chat_id,
        "before_user_index": before_user_index,
        "title": title,
    })
}

/// `webui_request` frame: the only way to run a WebUI mutation.
pub fn webui_request_frame(request_id: &str, action: &str, payload: Value) -> Value {
    json!({
        "type": "webui_request",
        "request_id": request_id,
        "action": action,
        "payload": payload,
    })
}

/// `websocket:<id>` -> `<id>`. A bare id is returned unchanged.
pub fn chat_id_of(session_key: &str) -> &str {
    session_key.strip_prefix("websocket:").unwrap_or(session_key)
}

/// `http(s)://host:port` -> `ws(s)://host:port/?token=...&client_id=...`.
pub fn ws_url(api_url: &str, ws_token: &str, client_id: &str) -> String {
    let base = api_url.trim().trim_end_matches('/');
    let base = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        base.to_string()
    };
    format!(
        "{base}/?token={}&client_id={}",
        encode_query(ws_token.trim()),
        encode_query(client_id)
    )
}

/// Percent-encode a query value. Tokens are base64url, but a stray `&` would
/// silently truncate the handshake.
fn encode_query(value: &str) -> String {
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

fn next_request_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("gui-{nanos}-{seq}")
}

fn http() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .build()
        .context("building HTTP client")
}

/// Read the sidebar state. This is the only part of the feature that is HTTP.
pub async fn fetch_sidebar_state(creds: &Creds<'_>) -> Result<SidebarState> {
    let url = format!(
        "{}/api/webui/sidebar-state",
        creds.api_url.trim_end_matches('/')
    );
    let response = http()?
        .get(&url)
        .bearer_auth(creds.api_token.trim())
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?;

    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("sidebar state returned {status}"));
    }
    let value: Value = response
        .json()
        .await
        .context("sidebar state was not the expected JSON")?;
    Ok(SidebarState::from_json(value))
}

/// Open a throwaway socket. The handshake token is single-use, so this runs
/// once per operation and the socket is closed afterwards.
async fn open(creds: &Creds<'_>) -> Result<WsStream> {
    // The handshake token is single-use and the main connection already spent
    // the one from startup, so a one-shot socket has to mint its own. Reusing
    // the startup token fails the handshake with 401.
    let token = issue_ws_token(creds).await?;
    let client_id = format!("nanobot-gui-ops-{}", next_request_id());
    let url = ws_url(creds.api_url, &token, &client_id);
    // The URL carries the token; never put it in an error message.
    let (stream, _) = tokio_tungstenite::connect_async(url)
        .await
        .context("websocket handshake failed (the ws token is single-use; bootstrap again)")?;
    Ok(stream)
}

/// `GET /webui/bootstrap` with the token-issue secret, returning the one-time
/// WebSocket token.
async fn issue_ws_token(creds: &Creds<'_>) -> Result<String> {
    let url = format!(
        "{}/webui/bootstrap",
        creds.api_url.trim_end_matches('/')
    );
    let response = http()?
        .get(&url)
        .header("X-Nanobot-Auth", creds.secret.trim())
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?;

    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("bootstrap returned {status}"));
    }
    let value: Value = response
        .json()
        .await
        .context("bootstrap response was not JSON")?;
    value
        .get("token")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|token| !token.trim().is_empty())
        .ok_or_else(|| anyhow!("bootstrap returned no ws token"))
}

async fn next_json(stream: &mut WsStream) -> Option<Value> {
    while let Some(frame) = stream.next().await {
        let Ok(WsMessage::Text(text)) = frame else {
            continue;
        };
        if let Ok(value) = serde_json::from_str::<Value>(text.as_str()) {
            return Some(value);
        }
    }
    None
}

/// Run one `webui_request` and return its `result`.
async fn mutate(transport: &impl Transport, action: &str, payload: Value) -> Result<Value> {
    transport.request(action, payload, TIMEOUT).await
}

/// Session operations bound to one set of credentials and one live socket.
///
/// `transport` is the `gateway::Connection` the caller already holds; the
/// credentials are only used for the `GET` reads and for the one-shot
/// `fork_chat` socket.
pub struct SessionOps<'a, T: Transport> {
    creds: Creds<'a>,
    transport: &'a T,
}

impl<'a, T: Transport> SessionOps<'a, T> {
    pub fn new(creds: Creds<'a>, transport: &'a T) -> Self {
        Self { creds, transport }
    }

    /// Set the display title. An empty title clears the override.
    pub async fn rename(&self, session_key: &str, title: &str) -> Result<()> {
        let mut state = fetch_sidebar_state(&self.creds).await?;
        state.set_title(session_key, title);
        mutate(self.transport, "sidebar.update", sidebar_update_payload(&state)).await?;
        // Tab WebUI yang terbuka menulis ulang state ini begitu berubah, dan
        // membuang nama topik yang belum ada di daftarnya.
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        let kept = fetch_sidebar_state(&self.creds).await?.title_overrides().contains_key(session_key);
        if kept || title.trim().is_empty() {
            Ok(())
        } else {
            Err(anyhow!(tr!("Nama tidak tersimpan karena ditimpa WebUI yang sedang terbuka. Muat ulang tab WebUI, lalu coba lagi.", "The name was not saved because an open WebUI tab overwrote it. Reload that tab, then try again.")))
        }
    }

    pub async fn rename_project(&self, path: &str, name: &str) -> Result<()> {
        let mut state = fetch_sidebar_state(&self.creds).await?;
        state.set_project_name(path, name);
        mutate(self.transport, "sidebar.update", sidebar_update_payload(&state)).await?;
        Ok(())
    }

    pub async fn pin(&self, session_key: &str, pinned: bool) -> Result<()> {
        let mut state = fetch_sidebar_state(&self.creds).await?;
        state.set_pinned(session_key, pinned);
        mutate(self.transport, "sidebar.update", sidebar_update_payload(&state)).await?;
        Ok(())
    }

    /// Archives live in the session store, not in the sidebar state: the gateway
    /// silently drops an `archived_keys` field sent through `sidebar.update`.
    pub async fn archive(&self, session_keys: &[String], archived: bool) -> Result<()> {
        mutate(self.transport, "sessions.archive", archive_payload(session_keys, archived)).await?;
        Ok(())
    }

    /// Delete a session. While it owns automations outside `confirmed`, nothing
    /// is deleted and those automations are returned.
    pub async fn delete(&self, session_key: &str, confirmed: &[String]) -> Result<Vec<OwnedJob>> {
        let result = mutate(self.transport, "session.delete", delete_payload(session_key, confirmed)).await?;
        let jobs = blocking_jobs(&result);
        if jobs.is_empty() && result.get("deleted").and_then(Value::as_bool) != Some(true) {
            return Err(anyhow!(tr!("Topik tidak terhapus. Muat ulang lalu coba lagi.", "The topic was not deleted. Reload and try again.")));
        }
        Ok(jobs)
    }

    /// Fork a session at `before_user_index` and return the new chat id.
    ///
    /// There is no HTTP endpoint for this; the gateway only knows the
    /// `fork_chat` WebSocket command.
    pub async fn fork(
        &self,
        session_key: &str,
        before_user_index: usize,
        title: &str,
    ) -> Result<String> {
        let chat_id = chat_id_of(session_key);
        let mut stream = open(&self.creds).await?;
        let request_id = next_request_id();
        let frame = fork_frame(&request_id, chat_id, before_user_index, title);
        stream
            .send(WsMessage::Text(frame.to_string().into()))
            .await
            .context("sending fork_chat")?;

        let outcome = tokio::time::timeout(TIMEOUT, async {
            while let Some(value) = next_json(&mut stream).await {
                let same_request = value.get("request_id").and_then(Value::as_str)
                    == Some(request_id.as_str());
                match value.get("event").and_then(Value::as_str) {
                    Some("attached") if same_request => {
                        let new_id = value
                            .get("chat_id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        if new_id.is_empty() {
                            return Err(anyhow!("fork_chat attached without a chat id"));
                        }
                        return Ok(new_id);
                    }
                    Some("error") if same_request => {
                        let detail = value
                            .get("detail")
                            .and_then(Value::as_str)
                            .unwrap_or("fork_chat failed");
                        return Err(anyhow!("fork_chat rejected: {detail}"));
                    }
                    _ => {}
                }
            }
            Err(anyhow!("fork_chat: socket closed before the fork was attached"))
        })
        .await
        .context("timed out waiting for the fork")?;

        let _ = stream.close(None).await;
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_names_follow_the_webui_key() {
        assert_eq!(project_key("d:\\Project\\nanobot\\"), "D:/Project/nanobot");
        assert_eq!(project_key("/"), "/");
        let mut state = SidebarState::from_json(json!({"pinned_keys": ["a"], "project_name_overrides": {"D:/x": "Lama"}}));
        state.set_project_name("D:\\x", " Baru ");
        assert_eq!(state.as_json(), &json!({"pinned_keys": ["a"], "project_name_overrides": {"D:/x": "Baru"}}));
        assert_eq!(state.project_names().get("D:/x").map(String::as_str), Some("Baru"));
        state.set_project_name("D:/x", "");
        assert!(state.project_names().is_empty());
    }

    #[test]
    fn webui_panes_are_read_as_groups() {
        let state = SidebarState::from_json(json!({"workbench":{"tabs":{
            "a":{"paneKeys":["websocket:1","websocket:2"]},"b":{"paneKeys":["websocket:3"]},"c":{}
        }}}));
        assert_eq!(state.groups(), [["websocket:1", "websocket:2"]]);
        assert!(SidebarState::from_json(json!({})).groups().is_empty());
    }

    #[test]
    fn a_blocked_delete_names_its_automations() {
        let jobs = blocking_jobs(&json!({"deleted": false, "blocked_by_automations": true,
            "automations": [{"id": "j1", "name": "laporan"}]}));
        assert_eq!(jobs, vec![OwnedJob { id: "j1".into(), name: "laporan".into() }]);
        assert!(blocking_jobs(&json!({"deleted": true})).is_empty());
    }


    fn state() -> SidebarState {
        SidebarState::from_json(json!({
            "schema_version": 1,
            "pinned_keys": ["websocket:a"],
            "session_order": [],
            "title_overrides": {"websocket:a": "Trade"},
            "archived_keys": [],
            "view": {"density": "comfortable", "show_archived": false, "sort": "updated_desc"},
        }))
    }

    #[test]
    fn pins_and_unpins_without_reordering() {
        let mut state = state();
        state.set_pinned("websocket:b", true);
        assert_eq!(state.pinned_keys(), vec!["websocket:a", "websocket:b"]);
        state.set_pinned("websocket:a", false);
        assert_eq!(state.pinned_keys(), vec!["websocket:b"]);
        // Pinning twice must not duplicate the key.
        state.set_pinned("websocket:b", true);
        assert_eq!(state.pinned_keys(), vec!["websocket:b"]);
    }

    #[test]
    fn archive_payload_names_the_session() {
        assert_eq!(
            archive_payload(&["websocket:a".to_string()], true),
            json!({"keys": ["websocket:a"], "archived": true})
        );
    }

    #[test]
    fn renames_and_clears_the_override() {
        let mut state = state();
        state.set_title("websocket:b", "  Rencana  ");
        assert_eq!(
            state.title_overrides().get("websocket:b").unwrap(),
            &Value::String("Rencana".into())
        );
        state.set_title("websocket:a", "   ");
        assert!(state.title_overrides().get("websocket:a").is_none());
    }

    #[test]
    fn keeps_unknown_fields_on_a_round_trip() {
        let mut state = state();
        state.set_pinned("websocket:b", true);
        let payload = sidebar_update_payload(&state);
        let sent = payload.get("state").unwrap();
        assert_eq!(sent.get("schema_version").unwrap(), &json!(1));
        assert_eq!(sent.pointer("/view/sort").unwrap(), &json!("updated_desc"));
        assert_eq!(sent.get("title_overrides").unwrap()["websocket:a"], json!("Trade"));
    }

    #[test]
    fn builds_the_mutation_frames() {
        let frame = webui_request_frame("r1", "sidebar.update", json!({"state": {}}));
        assert_eq!(frame["type"], json!("webui_request"));
        assert_eq!(frame["action"], json!("sidebar.update"));
        assert_eq!(frame["request_id"], json!("r1"));

        assert_eq!(delete_payload("websocket:a", &[]), json!({"key": "websocket:a", "confirmed_automation_ids": []}));

        let fork = fork_frame("r2", "abc", 3, "Cabang");
        assert_eq!(fork["type"], json!("fork_chat"));
        assert_eq!(fork["source_chat_id"], json!("abc"));
        assert_eq!(fork["before_user_index"], json!(3));
    }

    #[test]
    fn strips_the_channel_prefix() {
        assert_eq!(chat_id_of("websocket:abc"), "abc");
        assert_eq!(chat_id_of("abc"), "abc");
    }

    #[test]
    fn builds_a_websocket_url() {
        assert_eq!(
            ws_url("http://127.0.0.1:8765/", "tok", "gui-1"),
            "ws://127.0.0.1:8765/?token=tok&client_id=gui-1"
        );
        assert_eq!(
            ws_url("https://host", "a&b", "gui-1"),
            "wss://host/?token=a%26b&client_id=gui-1"
        );
    }
}
