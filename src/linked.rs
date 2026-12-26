//! Data halaman Sambungan: server MCP, aplikasi, channel, dan permintaan akses.
//! Kunci dan token tidak pernah diambil dari balasannya.

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Good,
    Bad,
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Connected,
    Connecting,
    Failed,
    NeedsKey,
    NeedsLogin,
    /// Terpasang, tetapi gateway tidak menyebut apakah tersambung.
    Unknown,
    Ready,
    Missing,
    Running,
    Stopped,
}

impl Status {
    pub fn state(self) -> State {
        match self {
            Self::Connected | Self::Ready | Self::Running => State::Good,
            Self::Failed | Self::NeedsKey | Self::NeedsLogin | Self::Missing | Self::Stopped => State::Bad,
            Self::Connecting | Self::Unknown => State::Idle,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Connected => tr!("Tersambung", "Connected"),
            Self::Connecting => tr!("Menyambung", "Connecting"),
            Self::Failed => tr!("Gagal tersambung", "Connection failed"),
            Self::NeedsKey => tr!("Butuh kunci akses", "Needs an access key"),
            Self::NeedsLogin => tr!("Perlu masuk lagi", "Needs sign-in"),
            Self::Unknown => tr!("Terpasang, sambungan belum diketahui", "Installed, connection unknown"),
            Self::Ready => tr!("Siap dipakai", "Ready"),
            Self::Missing => tr!("Programnya tidak ditemukan", "Program not found"),
            Self::Running => tr!("Berjalan", "Running"),
            Self::Stopped => tr!("Aktif, tetapi tidak berjalan", "Enabled, but not running"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub title: String,
    pub detail: String,
    pub status: Status,
    /// Bisa dicek langsung dari sini.
    pub testable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub code: String,
    pub channel: String,
    pub sender: String,
    pub expires_ms: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct Linked {
    pub mcp: Vec<Row>,
    pub apps: Vec<Row>,
    pub channels: Vec<Row>,
    pub requests: Vec<Request>,
}

fn text(row: &Value, key: &str) -> String {
    row.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string()
}

fn yes(row: &Value, key: &str) -> bool {
    row.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn rows<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn row(raw: &Value, status: Status, testable: bool) -> Row {
    let name = text(raw, "name");
    let title = Some(text(raw, "display_name")).filter(|t| !t.is_empty()).unwrap_or_else(|| name.clone());
    Row { name, title, detail: text(raw, "description"), status, testable }
}

pub fn mcp(value: &Value) -> Vec<Row> {
    rows(value, "presets")
        .iter()
        .filter(|r| yes(r, "installed"))
        .map(|raw| {
            // Milik plugin tidak punya sambungan sendiri di daftar ini.
            let plugin = text(raw, "source") == "agent-plugin";
            let status = match (text(raw, "runtime_status").as_str(), text(raw, "status").as_str()) {
                (_, "authorization_required") => Status::NeedsLogin,
                ("connected", _) => Status::Connected,
                ("connecting", _) => Status::Connecting,
                ("failed", _) => Status::Failed,
                (_, "missing_credentials") => Status::NeedsKey,
                (_, "missing_dependency") => Status::Missing,
                (_, "enabled") if plugin => Status::Ready,
                _ => Status::Unknown,
            };
            let mut row = row(raw, status, !plugin && yes(raw, "configured"));
            if text(raw, "source") == "custom" {
                // Kalimatnya sama untuk semua server buatan sendiri.
                row.detail.clear();
            }
            row
        })
        .collect()
}

pub fn apps(value: &Value) -> Vec<Row> {
    rows(value, "apps")
        .iter()
        .filter(|r| yes(r, "installed"))
        .map(|raw| row(raw, if yes(raw, "available") { Status::Ready } else { Status::Missing }, true))
        .collect()
}

/// Channel yang dinyalakan saja. `websocket` adalah sambungan aplikasi ini.
pub fn channels(value: &Value) -> Vec<Row> {
    rows(value, "features")
        .iter()
        .filter(|r| text(r, "type") == "channel" && yes(r, "enabled") && text(r, "name") != "websocket")
        .map(|raw| row(raw, if yes(raw, "running") { Status::Running } else { Status::Stopped }, false))
        .collect()
}

pub fn requests(value: &Value) -> Vec<Request> {
    rows(value, "requests")
        .iter()
        .map(|r| Request {
            code: text(r, "code"),
            channel: text(r, "channel"),
            sender: text(r, "sender_id"),
            expires_ms: r.get("expires_at_ms").and_then(Value::as_i64),
        })
        .filter(|r| !r.code.is_empty())
        .collect()
}

/// Hasil tindakan dari `last_action`: berhasil atau tidak, dan pesannya.
pub fn outcome(value: &Value) -> (bool, String) {
    let last = value.get("last_action").cloned().unwrap_or_default();
    (last.get("ok").and_then(Value::as_bool).unwrap_or(true), text(&last, "message"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mcp_status_prefers_what_needs_action() {
        let list = mcp(&json!({ "presets": [
            { "name": "a", "installed": true, "configured": true, "status": "configured", "runtime_status": "connected" },
            { "name": "b", "installed": true, "status": "authorization_required", "runtime_status": "failed" },
            { "name": "c", "installed": true, "configured": false, "status": "missing_credentials" },
            { "name": "d", "installed": true, "configured": true, "status": "configured" },
            { "name": "e", "installed": true, "configured": true, "status": "enabled", "source": "agent-plugin" },
            { "name": "f", "installed": false }
        ] }));
        let status: Vec<_> = list.iter().map(|r| r.status).collect();
        assert_eq!(status, [Status::Connected, Status::NeedsLogin, Status::NeedsKey, Status::Unknown, Status::Ready]);
        assert_eq!(list.iter().map(|r| r.testable).collect::<Vec<_>>(), [true, false, false, true, false]);
    }

    #[test]
    fn only_channels_in_use_are_listed() {
        let list = channels(&json!({ "features": [
            { "name": "signal", "display_name": "Signal", "type": "channel", "enabled": true, "running": true },
            { "name": "slack", "type": "channel", "enabled": false },
            { "name": "email", "type": "channel", "enabled": true, "running": false },
            { "name": "websocket", "type": "channel", "enabled": true, "running": true },
            { "name": "olostep", "type": "feature", "enabled": true }
        ] }));
        assert_eq!(list.iter().map(|r| (r.title.as_str(), r.status)).collect::<Vec<_>>(), [("Signal", Status::Running), ("email", Status::Stopped)]);
    }

    #[test]
    fn requests_need_a_code() {
        let list = requests(&json!({ "requests": [{ "code": "AB12", "channel": "signal", "sender_id": "x" }, { "channel": "signal" }] }));
        assert_eq!(list.len(), 1);
        assert_eq!(outcome(&json!({ "last_action": { "ok": false, "message": "gagal" } })), (false, "gagal".into()));
    }
}
