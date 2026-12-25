//! Reads the gateway endpoint and token-issue secret out of `~/.nanobot/config.json`.

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Deserialize)]
struct RootConfig {
    #[serde(default)]
    channels: Option<Channels>,
}

#[derive(Debug, Deserialize)]
struct Channels {
    #[serde(default)]
    websocket: Option<WebSocketChannel>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebSocketChannel {
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    token_issue_secret: Option<String>,
}

/// `~/.nanobot/config.json`, overridable with `NANOBOT_CONFIG`.
pub fn config_path() -> Result<PathBuf> {
    if let Ok(explicit) = std::env::var("NANOBOT_CONFIG") {
        if !explicit.trim().is_empty() {
            return Ok(PathBuf::from(explicit));
        }
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map_err(|_| anyhow!("cannot locate home directory (USERPROFILE/HOME unset)"))?;
    Ok(PathBuf::from(home).join(".nanobot").join("config.json"))
}

/// Folder kerja agent (`agents.defaults.workspace`), tempat memorinya disimpan.
pub fn workspace() -> Result<PathBuf> {
    let path = config_path()?;
    let raw = std::fs::read_to_string(&path).with_context(|| format!("cannot read nanobot config at {}", path.display()))?;
    let parsed: serde_json::Value =
        serde_json::from_str(raw.trim_start_matches('\u{feff}')).with_context(|| format!("invalid JSON in {}", path.display()))?;
    let set = parsed.pointer("/agents/defaults/workspace").and_then(|v| v.as_str()).map(str::trim).filter(|w| !w.is_empty());
    let text = set.unwrap_or("~/.nanobot/workspace");
    match text.strip_prefix('~') {
        Some(rest) => {
            let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME"))?;
            Ok(rest.split(['/', '\\']).filter(|part| !part.is_empty()).fold(PathBuf::from(home), |path, part| path.join(part)))
        }
        None => Ok(PathBuf::from(text)),
    }
}

/// Returns `(base_url, token_issue_secret)`.
pub fn load() -> Result<(String, String)> {
    let path = config_path()?;
    let raw = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read nanobot config at {}", path.display()))?;
    let parsed: RootConfig = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .with_context(|| format!("invalid JSON in {}", path.display()))?;

    let ws = parsed
        .channels
        .and_then(|c| c.websocket)
        .ok_or_else(|| anyhow!("{} has no channels.websocket section", path.display()))?;

    let host = ws
        .host
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| anyhow!("channels.websocket.host is empty in {}", path.display()))?;
    let port = ws
        .port
        .ok_or_else(|| anyhow!("channels.websocket.port is missing in {}", path.display()))?;
    let secret = ws
        .token_issue_secret
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            anyhow!(
                "channels.websocket.tokenIssueSecret is empty in {}",
                path.display()
            )
        })?;

    // A wildcard bind address is not a dialable host.
    let dial_host = match host.as_str() {
        "0.0.0.0" => "127.0.0.1".to_string(),
        "::" | "[::]" => "[::1]".to_string(),
        other => other.to_string(),
    };

    Ok((format!("http://{dial_host}:{port}"), secret))
}
