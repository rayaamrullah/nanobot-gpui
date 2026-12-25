//! The project a chat runs in.
//!
//! Written after probing a live gateway, because the obvious route refuses.
//! `set_workspace_scope` is a top-level frame, not a `webui_request`:
//!
//! ```json
//! {"type":"set_workspace_scope","chat_id":"...","workspace_scope":{"project_path":"C:\\x","access_mode":"full"}}
//! ```
//!
//! It carries no `request_id`, so the confirmation is a `session_updated` event
//! and a refusal is `error` with `reason`. Two refusals matter:
//!
//! * `chat_running` (409) — the chat is mid-turn.
//! * `project_locked` (409) — the chat already stored a `project_path` and the
//!   gateway will not move it to another folder. One chat, one project.
//!
//! The second is why this module is small. Moving a live chat to another
//! project is impossible by design, so the GUI offers the one thing the gateway
//! does allow: a **new chat on the chosen project**, sent as `new_chat` with a
//! `workspace_scope` (see `OutboundEvent::new_chat_in`). Both refusals were
//! observed against the running gateway, not inferred.
//!
//! `access_mode` (`restricted` / `full`) is the part `set_workspace_scope`
//! still accepts for an existing idle chat; the GUI leaves that to the Settings
//! tool-access row, which writes the same setting globally.
//!
//! What is left here: reading the project list and the default scope.

use anyhow::Result;
use serde_json::{json, Value};

/// One row the picker can offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub name: String,
    pub path: String,
    pub favorite: bool,
}

/// Isi satu folder menurut gateway.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub struct Listing {
    pub path: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub entries: Vec<Entry>,
    /// Alamat yang diminta belum lengkap; isinya folder yang namanya cocok.
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
}

/// Titik awal menjelajah: folder pengguna, desktop, lalu tiap drive.
pub fn places_from_json(payload: &Value) -> Vec<Choice> {
    let Some(at) = payload.get("locations") else { return Vec::new() };
    let place = |name: String, path: &str| Choice { name, path: path.to_string(), favorite: false };
    let mut out = Vec::new();
    if let Some(path) = at.get("home").and_then(Value::as_str) {
        out.push(place(Choice::label_for(path, None), path));
    }
    if let Some(path) = at.get("desktop").and_then(Value::as_str) {
        out.push(place("Desktop".into(), path));
    }
    for drive in at.get("drives").and_then(Value::as_array).into_iter().flatten() {
        let Some(path) = drive.get("path").and_then(Value::as_str) else { continue };
        let letter = path.trim_end_matches(['\\', '/']);
        let name = drive.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty());
        out.push(place(name.map_or_else(|| letter.to_string(), |n| format!("{n} ({letter})")), path));
    }
    out
}

impl Choice {
    /// `C:\Users\Budi` reads as `Budi` when the listing has no name for it.
    fn label_for(path: &str, name: Option<&str>) -> String {
        if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
            return name.to_string();
        }
        let trimmed = path.trim_end_matches(['\\', '/']);
        trimmed
            .rsplit(['\\', '/'])
            .next()
            .filter(|tail| !tail.is_empty())
            .unwrap_or(trimmed)
            .to_string()
    }
}

/// Projects worth offering: favourites first, then recent, one row per path.
///
/// The gateway already dedupes inside each list, but a path can appear in both,
/// and the same folder with different casing would otherwise show twice.
pub fn choices_from_json(payload: &Value) -> Vec<Choice> {
    let mut out: Vec<Choice> = Vec::new();
    for key in ["favorite_projects", "recent_projects"] {
        let Some(items) = payload.get(key).and_then(Value::as_array) else {
            continue;
        };
        for item in items {
            let Some(path) = item.get("path").and_then(Value::as_str) else {
                continue;
            };
            let path = path.trim();
            if path.is_empty() {
                continue;
            }
            if out.iter().any(|seen| seen.path.eq_ignore_ascii_case(path)) {
                continue;
            }
            let name = item.get("name").and_then(Value::as_str);
            out.push(Choice {
                name: Choice::label_for(path, name),
                path: path.to_string(),
                favorite: key == "favorite_projects",
            });
        }
    }
    // The project the chat is on right now is not always in either list.
    if let Some(current) = current_path(payload) {
        if !out.iter().any(|seen| seen.path.eq_ignore_ascii_case(&current)) {
            out.insert(
                0,
                Choice {
                    name: Choice::label_for(&current, None),
                    path: current,
                    favorite: false,
                },
            );
        }
    }
    out
}

/// `default_scope.project_path` — the scope a chat starts from.
pub fn current_path(payload: &Value) -> Option<String> {
    payload
        .get("default_scope")
        .and_then(|scope| scope.get("project_path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_string)
}

/// `default_scope.access_mode`, normalised to the two values the gateway takes.
pub fn access_mode(payload: &Value) -> String {
    payload
        .get("default_scope")
        .and_then(|scope| scope.get("access_mode"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|mode| !mode.is_empty())
        .unwrap_or("full")
        .to_string()
}

/// The frame that would move a chat onto `path`.
///
/// Built and proven against the gateway, then left unused: for a chat that has
/// already stored a project it comes back `workspace_scope_rejected`, and a new
/// chat takes its scope on `new_chat`. Kept for the access-mode-only case and
/// so a gateway that lifts `project_locked` has something to talk to.
#[allow(dead_code)]
pub fn switch_frame(chat_id: &str, path: &str, access_mode: &str) -> Value {
    json!({
        "type": "set_workspace_scope",
        "chat_id": chat_id,
        "workspace_scope": {
            "project_path": path,
            "access_mode": access_mode,
        },
    })
}

/// Read the project list and the default scope.
pub async fn load(base_url: &str, token: &str) -> Result<Value> {
    let url = format!("{}/api/workspaces", base_url.trim_end_matches('/'));
    let client = reqwest::Client::new();
    let response = client.get(&url).bearer_auth(token).send().await?;
    if !response.status().is_success() {
        anyhow::bail!("workspace list returned {}", response.status());
    }
    Ok(response.json::<Value>().await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> Value {
        json!({
            "default_scope": {
                "project_path": "C:\\Users\\Budi\\.nanobot\\workspace",
                "access_mode": "full"
            },
            "favorite_projects": [{"name": "Tombol", "path": "C:\\Work\\tombol"}],
            "recent_projects": [
                {"name": "workspace", "path": "C:\\Users\\Budi\\.nanobot\\workspace"},
                {"name": "Budi", "path": "C:\\Users\\Budi"},
                {"name": "workspace again", "path": "c:\\users\\budi\\.nanobot\\WORKSPACE"}
            ]
        })
    }

    #[test]
    fn places_name_each_drive() {
        let places = places_from_json(&json!({"locations": {
            "home": "C:\\Users\\Budi", "desktop": null,
            "drives": [{"path": "C:\\", "name": "", "fixed": true}, {"path": "D:\\", "name": "Data", "fixed": true}]
        }}));
        let names: Vec<&str> = places.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Budi", "C:", "Data (D:)"]);
        assert_eq!(places[2].path, "D:\\");
        assert!(places_from_json(&json!({})).is_empty());
    }

    #[test]
    fn favourites_come_first_and_paths_are_unique() {
        let choices = choices_from_json(&payload());
        let paths: Vec<&str> = choices.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "C:\\Work\\tombol",
                "C:\\Users\\Budi\\.nanobot\\workspace",
                "C:\\Users\\Budi",
            ]
        );
    }

    #[test]
    fn a_project_missing_from_both_lists_is_still_offered() {
        let mut payload = payload();
        payload["favorite_projects"] = json!([]);
        payload["recent_projects"] = json!([{"name": "Budi", "path": "C:\\Users\\Budi"}]);
        let choices = choices_from_json(&payload);
        assert_eq!(choices[0].path, "C:\\Users\\Budi\\.nanobot\\workspace");
        assert_eq!(choices[0].name, "workspace");
    }

    #[test]
    fn a_row_without_a_name_falls_back_to_the_folder() {
        let choices = choices_from_json(&json!({
            "recent_projects": [{"path": "C:\\Users\\Budi\\"}]
        }));
        assert_eq!(choices[0].name, "Budi");
    }

    #[test]
    fn missing_scope_is_not_a_panic() {
        let empty = json!({});
        assert!(choices_from_json(&empty).is_empty());
        assert_eq!(current_path(&empty), None);
        assert_eq!(access_mode(&empty), "full");
    }

    #[test]
    fn frame_names_the_top_level_type_and_both_scope_fields() {
        let frame = switch_frame("c1", "C:\\Users\\Budi", "restricted");
        assert_eq!(frame["type"], json!("set_workspace_scope"));
        assert_eq!(frame["chat_id"], json!("c1"));
        assert_eq!(frame["workspace_scope"]["project_path"], json!("C:\\Users\\Budi"));
        assert_eq!(frame["workspace_scope"]["access_mode"], json!("restricted"));
        assert!(frame.get("request_id").is_none());
    }
}
