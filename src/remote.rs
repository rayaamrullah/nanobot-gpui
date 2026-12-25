//! Ke gateway mana aplikasi tersambung. Server jarak jauh dikelola gateway di
//! komputer ini: ia membuka terowongan SSH dan memberi alamat lokal sementara.

use std::sync::Mutex;

use anyhow::{anyhow, Result};
use serde_json::Value;

#[derive(Clone)]
pub struct Remote {
    base: String,
    secret: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub host: String,
}

static ACTIVE: Mutex<Option<Remote>> = Mutex::new(None);

pub fn active() -> Option<Remote> {
    ACTIVE.lock().ok().and_then(|a| a.clone())
}

pub fn set(remote: Option<Remote>) {
    if let Ok(mut active) = ACTIVE.lock() {
        *active = remote;
    }
}

/// Alamat dan rahasia yang dipakai sambungan berikutnya.
pub fn endpoint() -> Result<(String, String)> {
    match active() {
        Some(remote) => Ok((remote.base, remote.secret)),
        None => crate::config::load(),
    }
}

pub fn servers(value: &Value) -> Vec<Server> {
    let text = |row: &Value, key: &str| row.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let rows = value.get("profiles").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    rows.iter()
        .map(|row| {
            let (id, name, host) = (text(row, "id"), text(row, "name"), text(row, "host"));
            Server { name: if name.trim().is_empty() { host.clone() } else { name }, id, host }
        })
        .filter(|s| !s.id.is_empty())
        .collect()
}

/// Jawaban `remote.connect`: `http://127.0.0.1:PORT/#/?bootstrapSecret=...`.
pub fn launched(value: &Value) -> Result<Remote> {
    let url = value.get("url").and_then(Value::as_str).unwrap_or("");
    let parsed = reqwest::Url::parse(url).map_err(|_| anyhow!("remote_unreachable"))?;
    // Rahasianya hanya boleh dikirim ke perantara di komputer ini.
    if parsed.scheme() != "http" || !matches!(parsed.host_str(), Some("127.0.0.1" | "localhost")) {
        return Err(anyhow!("remote_unreachable"));
    }
    let query = parsed.fragment().and_then(|f| f.split_once('?')).map(|(_, q)| q).unwrap_or("");
    let secret = reqwest::Url::parse(&format!("http://x/?{query}"))
        .ok()
        .and_then(|u| u.query_pairs().find(|(k, _)| k == "bootstrapSecret").map(|(_, v)| v.into_owned()))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("remote_auth_failed"))?;
    let name = value.get("name").and_then(Value::as_str).filter(|n| !n.trim().is_empty());
    let host = value.get("host").and_then(Value::as_str).unwrap_or("server");
    Ok(Remote { base: parsed.origin().ascii_serialization(), secret, name: name.unwrap_or(host).to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn launch_address_is_split_and_stays_local() {
        let ok = launched(&json!({"name":"VPS","host":"budi@vps","url":"http://127.0.0.1:9123/#/?bootstrapSecret=a%2Bb%3D"})).unwrap();
        assert_eq!((ok.base.as_str(), ok.secret.as_str(), ok.name.as_str()), ("http://127.0.0.1:9123", "a+b=", "VPS"));
        assert!(launched(&json!({"url":"http://contoh.com/#/?bootstrapSecret=x"})).is_err());
        assert!(launched(&json!({"url":"http://127.0.0.1:9123/"})).is_err());
    }

    #[test]
    fn unnamed_servers_show_their_host() {
        let list = servers(&json!({"profiles":[{"id":"1","name":"","host":"a@b"},{"name":"tanpa id"}]}));
        assert_eq!(list, [Server { id: "1".into(), name: "a@b".into(), host: "a@b".into() }]);
    }
}
