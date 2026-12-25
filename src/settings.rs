//! Settings page data: one read of `GET /api/settings`, one of `GET /api/settings/usage`.
//!
//! Every field name below was read off a live gateway, not guessed:
//!
//! * `agent.model`, `agent.model_preset`
//! * `runtime.workspace_path`
//! * `advanced.restrict_to_workspace` (mirrored in `runtime_config["tools.restrict_to_workspace"]`)
//! * `web.enable` — the web-search capability flag. `web_search` itself carries only
//!   provider config (`provider`, `max_results`, `timeout`, `providers`), no `enabled`.
//! * `image_generation.enabled`, `transcription.enabled`
//!
//! There is no `theme` field anywhere in the payload: the WebUI keeps the theme in
//! the browser. `theme` therefore defaults to `"dark"` and only changes if a gateway
//! ever starts sending one.
//!
//! Writes are not HTTP. `POST /api/settings/update` and
//! `POST /api/settings/runtime-config/update` both answer `404 not_found`: every
//! non-GET is handed to the attachment bridge. The gateway only accepts settings
//! mutations over the authenticated WebSocket as
//! `{type:"webui_request", request_id, action, payload}`, so [`set_model`] goes
//! through [`Transport::request`] with the `settings.agent.update` action.
//!
//! The workspace path has no WebSocket action at all — the WebUI shows that row
//! read-only — so [`set_workspace`] reports that instead of inventing one.

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::time::Duration;

use crate::mutate::{Transport, DEFAULT_TIMEOUT};

/// What the Settings page shows, flattened out of the nested payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsSnapshot {
    pub model: String,
    pub model_preset: String,
    pub workspace: String,
    pub restrict_to_workspace: bool,
    pub theme: String,
    pub web_search: bool,
    pub image_generation: bool,
    pub transcription: bool,
}

impl Default for SettingsSnapshot {
    fn default() -> Self {
        Self {
            model: String::new(),
            model_preset: String::new(),
            workspace: String::new(),
            restrict_to_workspace: false,
            theme: "dark".to_string(),
            web_search: false,
            image_generation: false,
            transcription: false,
        }
    }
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

fn endpoint(api_url: &str, path: &str) -> String {
    format!("{}{path}", api_url.trim_end_matches('/'))
}

/// Walk a dotted path through nested objects. Missing or non-string leaves are `None`.
fn text_at(value: &Value, path: &[&str]) -> Option<String> {
    let mut cursor = value;
    for key in path {
        cursor = cursor.get(*key)?;
    }
    let text = cursor.as_str()?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn bool_at(value: &Value, path: &[&str]) -> Option<bool> {
    let mut cursor = value;
    for key in path {
        cursor = cursor.get(*key)?;
    }
    cursor.as_bool()
}

/// Flatten a `/api/settings` payload. A missing field falls back to a default;
/// nothing here fails, because a gateway that drops one key must not blank the page.
pub fn snapshot_from_json(payload: &Value) -> SettingsSnapshot {
    let model = text_at(payload, &["agent", "model"]).unwrap_or_default();
    let model_preset = text_at(payload, &["agent", "model_preset"])
        .unwrap_or_else(|| model.clone());

    let workspace = text_at(payload, &["runtime", "workspace_path"])
        .or_else(|| text_at(payload, &["advanced", "workspace_sandbox", "workspace_root"]))
        .unwrap_or_default();

    let restrict_to_workspace = bool_at(payload, &["advanced", "restrict_to_workspace"])
        .or_else(|| bool_at(payload, &["runtime_config", "tools.restrict_to_workspace"]))
        .unwrap_or(false);

    let theme = text_at(payload, &["theme"])
        .or_else(|| text_at(payload, &["appearance", "theme"]))
        .unwrap_or_else(|| "dark".to_string());

    let web_search = bool_at(payload, &["web", "enable"])
        .or_else(|| bool_at(payload, &["web_search", "enabled"]))
        .unwrap_or(false);

    SettingsSnapshot {
        model,
        model_preset,
        workspace,
        restrict_to_workspace,
        theme,
        web_search,
        image_generation: bool_at(payload, &["image_generation", "enabled"]).unwrap_or(false),
        transcription: bool_at(payload, &["transcription", "enabled"]).unwrap_or(false),
    }
}

/// `GET /api/settings`, flattened.
pub async fn load(api_url: &str, api_token: &str) -> Result<SettingsSnapshot> {
    let url = endpoint(api_url, "/api/settings");
    let response = authorized(http()?.get(&url), api_token)
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?;

    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("settings request returned {status}"));
    }

    let payload: Value = response
        .json()
        .await
        .context("settings response was not JSON")?;
    Ok(snapshot_from_json(&payload))
}

/// `GET /api/settings/usage`, returned raw: `{days: [...], range_start, range_end, revision}`.
/// The UI picks the fields; nothing is summed here.
pub async fn usage(api_url: &str, api_token: &str) -> Result<Value> {
    let url = endpoint(api_url, "/api/settings/usage");
    let response = authorized(http()?.get(&url), api_token)
        .send()
        .await
        .with_context(|| format!("GET {url} failed"))?;

    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("usage request returned {status}"));
    }

    let payload: Value = response
        .json()
        .await
        .context("usage response was not JSON")?;
    if !payload.is_object() {
        return Err(anyhow!("usage response was not a JSON object"));
    }
    Ok(payload)
}

/// Switch the active model preset.
///
/// The WebUI sends `settings.agent.update` with `{"model_preset": "<name>"}`
/// over the socket; there is no HTTP write path.
pub async fn set_model(transport: &impl Transport, preset: &str) -> Result<()> {
    let preset = preset.trim();
    if preset.is_empty() {
        return Err(anyhow!("model preset is empty"));
    }
    transport
        .request(
            "settings.agent.update",
            json!({ "model_preset": preset }),
            DEFAULT_TIMEOUT,
        )
        .await?;
    Ok(())
}

/// Change the default workspace.
///
/// No mutation exists for this: the WebUI shows the row read-only and the
/// gateway exposes no `settings.*` action for the workspace path. Reporting that
/// is better than sending a request that can only 404.
pub fn set_workspace(path: &str) -> Result<()> {
    Err(anyhow!(
        "the gateway exposes no WebSocket action for the workspace path; \
         {path:?} cannot be changed from this client"
    ))
}

/// Full tool access vs. workspace-only.
///
/// `tools.restrict_to_workspace` is one of the leaves `settings_runtime.py`
/// allows through `settings.runtime_config.update`, so this needs no dedicated
/// action. The reply carries the whole settings payload; a 200 is the whole
/// contract, and `requires_restart` is always false for this leaf because the
/// gateway refreshes tool scope without a restart.
pub async fn set_restrict_to_workspace(
    transport: &impl Transport,
    restricted: bool,
) -> Result<()> {
    transport
        .request(
            "settings.runtime_config.update",
            json!({ "values": { "tools.restrict_to_workspace": restricted } }),
            DEFAULT_TIMEOUT,
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Captures the frame instead of sending it, so the payload shape can be
    /// asserted without a socket.
    #[derive(Default)]
    struct Recorder {
        seen: std::sync::Mutex<Vec<(String, Value)>>,
    }

    impl Transport for Recorder {
        async fn request(&self, action: &str, payload: Value, _timeout: Duration) -> Result<Value> {
            self.seen
                .lock()
                .unwrap()
                .push((action.to_string(), payload));
            Ok(Value::Null)
        }
    }

    #[tokio::test]
    async fn tool_access_uses_the_runtime_config_leaf() {
        let recorder = Recorder::default();
        set_restrict_to_workspace(&recorder, true).await.unwrap();
        let seen = recorder.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "settings.runtime_config.update");
        assert_eq!(
            seen[0].1,
            json!({ "values": { "tools.restrict_to_workspace": true } })
        );
    }

    #[tokio::test]
    async fn tool_access_sends_false_for_full_access() {
        let recorder = Recorder::default();
        set_restrict_to_workspace(&recorder, false).await.unwrap();
        let seen = recorder.seen.lock().unwrap();
        assert_eq!(seen[0].1["values"]["tools.restrict_to_workspace"], json!(false));
    }

    #[tokio::test]
    async fn set_model_keeps_its_action() {
        let recorder = Recorder::default();
        set_model(&recorder, "  deepseek-v4.1-flash ").await.unwrap();
        let seen = recorder.seen.lock().unwrap();
        assert_eq!(seen[0].0, "settings.agent.update");
        assert_eq!(seen[0].1, json!({ "model_preset": "deepseek-v4.1-flash" }));
    }

    /// Trimmed from a live `GET /api/settings` on 127.0.0.1:8765. Secrets dropped.
    const LIVE_SETTINGS: &str = r#"{
        "agent": {
            "model": "deepseek/deepseek-v4.1-flash",
            "provider": "custom-command-code",
            "has_api_key": true,
            "model_preset": "deepseek-v4.1-flash",
            "max_tokens": 8192,
            "timezone": "Asia/Riyadh"
        },
        "runtime": {
            "config_path": "C:\\Users\\Budi\\.nanobot\\config.json",
            "workspace_path": "C:\\Users\\Budi\\.nanobot\\workspace",
            "gateway_host": "127.0.0.1",
            "gateway_port": 18790
        },
        "advanced": {
            "restrict_to_workspace": false,
            "workspace_sandbox": {
                "restrict_to_workspace": false,
                "workspace_root": "C:\\Users\\Budi\\.nanobot\\workspace",
                "level": "off"
            }
        },
        "runtime_config": { "tools.restrict_to_workspace": false },
        "web": { "enable": true, "use_proxy": false },
        "web_search": { "provider": "duckduckgo", "max_results": 5, "timeout": 30 },
        "image_generation": { "enabled": false, "provider": "openrouter" },
        "transcription": { "enabled": true, "provider": "groq", "model": "whisper-large-v3" }
    }"#;

    #[test]
    fn parses_live_settings_shape() {
        let payload: Value = serde_json::from_str(LIVE_SETTINGS).unwrap();
        let snapshot = snapshot_from_json(&payload);
        assert_eq!(snapshot.model, "deepseek/deepseek-v4.1-flash");
        assert_eq!(snapshot.model_preset, "deepseek-v4.1-flash");
        assert_eq!(snapshot.workspace, "C:\\Users\\Budi\\.nanobot\\workspace");
        assert!(!snapshot.restrict_to_workspace);
        assert_eq!(snapshot.theme, "dark");
        assert!(snapshot.web_search);
        assert!(!snapshot.image_generation);
        assert!(snapshot.transcription);
    }

    #[test]
    fn missing_fields_do_not_panic() {
        let snapshot = snapshot_from_json(&serde_json::json!({}));
        assert_eq!(snapshot, SettingsSnapshot::default());
        assert_eq!(snapshot.theme, "dark");

        // Wrong types are ignored, not fatal.
        let odd = serde_json::json!({
            "agent": { "model": 42, "model_preset": null },
            "web": { "enable": "yes" },
            "image_generation": [],
        });
        let snapshot = snapshot_from_json(&odd);
        assert_eq!(snapshot.model, "");
        assert!(!snapshot.web_search);
        assert!(!snapshot.image_generation);
    }

    #[test]
    fn preset_falls_back_to_model() {
        let payload = serde_json::json!({ "agent": { "model": "gpt-5" } });
        assert_eq!(snapshot_from_json(&payload).model_preset, "gpt-5");
    }

    #[test]
    fn restrict_reads_runtime_config_when_advanced_is_absent() {
        let payload = serde_json::json!({
            "runtime_config": { "tools.restrict_to_workspace": true }
        });
        assert!(snapshot_from_json(&payload).restrict_to_workspace);
    }

    /// Trimmed from a live `GET /api/settings/usage`.
    const LIVE_USAGE: &str = r#"{
        "days": [
            {
                "date": "2026-12-01",
                "input_tokens": 2905641,
                "output_tokens": 31718,
                "cache_read_tokens": 2618624,
                "total_tokens": 2937359,
                "requests": 99,
                "sources": { "system": { "total_tokens": 402 }, "user": { "total_tokens": 2936957 } }
            }
        ],
        "range_start": "2026-11-04",
        "range_end": "2026-12-03",
        "revision": "5416c063"
    }"#;

    #[test]
    fn usage_payload_is_an_object_with_days() {
        let payload: Value = serde_json::from_str(LIVE_USAGE).unwrap();
        assert!(payload.is_object());
        let days = payload["days"].as_array().expect("days is an array");
        assert_eq!(days.len(), 1);
        assert_eq!(days[0]["total_tokens"], 2937359);
        assert_eq!(payload["range_end"], "2026-12-03");
    }

    #[test]
    fn endpoints_join_without_double_slash() {
        assert_eq!(
            endpoint("http://127.0.0.1:8765/", "/api/settings"),
            "http://127.0.0.1:8765/api/settings"
        );
    }
}
