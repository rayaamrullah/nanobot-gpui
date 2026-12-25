//! Data layer for the composer's `/`, `@` and `$` menus.
//!
//! One menu component in Slint, three data sources here. Everything is read
//! from the gateway with the short-lived `api_token` from `/webui/bootstrap`,
//! same as `history.rs`:
//!
//! * `GET {api_url}/api/commands`            -> `/` slash commands
//! * `GET {api_url}/api/sessions`            -> `@` session mentions
//! * `GET {api_url}/api/settings/cli-apps`   -> `@` CLI app mentions
//! * `GET {api_url}/api/settings/mcp-presets`-> `@` MCP preset mentions
//! * `GET {api_url}/api/webui/skills`        -> `$` skills
//!
//! No UI here: `load` fills a `MenuData`, `trigger` decides which menu the
//! composer text asks for, `filter` narrows the list as the user types.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

/// Which menu an item belongs to, and therefore which prefix triggers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKind {
    Command,
    Mention,
    Skill,
}

impl Default for MenuKind {
    fn default() -> Self {
        MenuKind::Command
    }
}

impl MenuKind {
    /// The character that opens this menu in the composer.
    pub fn prefix(self) -> char {
        match self {
            MenuKind::Command => '/',
            MenuKind::Mention => '@',
            MenuKind::Skill => '$',
        }
    }
}

const MCP: &str = "MCP preset";

/// One row of a menu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuItem {
    pub kind: MenuKind,
    /// What the row shows and what `filter` matches first, e.g. `/new`.
    pub label: String,
    /// Secondary line: description, arg hint, session preview.
    pub detail: String,
    /// Text dropped into the composer when the row is picked.
    pub insert: String,
    /// What an `@` row refers to. The gateway ignores a bare `@name` in the
    /// text; the reference has to travel next to it.
    pub refers: Option<Reference>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    Session { id: String, name: String, key: String, title: String },
    /// Baris siap kirim. Tanpa `entry_point`, agent tidak tahu program mana yang dipakai.
    CliApp(Value),
    McpPreset(Value),
}

/// The structured fields a message carries for the `@names` in its text.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct References {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub session_mentions: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cli_apps: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mcp_presets: Vec<Value>,
}

/// Match every `@name` in `text` against the rows the menu offered.
pub fn references(text: &str, items: &[MenuItem]) -> References {
    let mut found = References::default();
    let mut seen: Vec<&str> = Vec::new();
    for word in text.split_whitespace().filter(|w| w.starts_with('@')) {
        let word = word.trim_end_matches(|c: char| !c.is_alphanumeric());
        let Some(item) = items.iter().find(|i| i.insert.eq_ignore_ascii_case(word)) else { continue };
        if seen.contains(&item.insert.as_str()) {
            continue;
        }
        seen.push(&item.insert);
        match &item.refers {
            Some(Reference::Session { id, name, key, title }) => found
                .session_mentions
                .push(json!({"id": id, "name": name, "session_key": key, "title": title})),
            Some(Reference::CliApp(row)) => found.cli_apps.push(row.clone()),
            Some(Reference::McpPreset(row)) => found.mcp_presets.push(row.clone()),
            None => {}
        }
    }
    found
}

/// Everything the three menus can show, plus whatever failed to load.
#[derive(Debug, Clone, Default)]
pub struct MenuData {
    pub commands: Vec<MenuItem>,
    pub mentions: Vec<MenuItem>,
    pub skills: Vec<MenuItem>,
    /// One line per endpoint that failed. A dead endpoint empties its own list
    /// and nothing else.
    pub errors: Vec<String>,
}

impl MenuData {
    /// The list backing one menu.
    pub fn items(&self, kind: MenuKind) -> &[MenuItem] {
        match kind {
            MenuKind::Command => &self.commands,
            MenuKind::Mention => &self.mentions,
            MenuKind::Skill => &self.skills,
        }
    }
}

// ---------------------------------------------------------------- wire shapes

#[derive(Debug, Default, Deserialize)]
struct CommandList {
    #[serde(default)]
    commands: Vec<RawCommand>,
}

#[derive(Debug, Default, Deserialize)]
struct RawCommand {
    #[serde(default)]
    command: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    arg_hint: String,
}

#[derive(Debug, Default, Deserialize)]
struct SkillList {
    #[serde(default)]
    skills: Vec<RawSkill>,
}

#[derive(Debug, Default, Deserialize)]
struct RawSkill {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default = "yes")]
    available: bool,
}

#[derive(Debug, Default, Deserialize)]
struct PresetList {
    #[serde(default)]
    presets: Vec<RawApp>,
}

#[derive(Debug, Default, Deserialize)]
struct CliAppList {
    #[serde(default)]
    apps: Vec<RawApp>,
}

/// CLI apps and MCP presets share the fields the mention menu needs.
#[derive(Debug, Default, Deserialize)]
struct RawApp {
    #[serde(default)]
    name: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    entry_point: Option<String>,
    #[serde(default)]
    transport: Option<String>,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    installed: bool,
    #[serde(default)]
    configured: bool,
    #[serde(default)]
    available: bool,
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
    #[serde(default)]
    title: String,
    #[serde(default)]
    preview: String,
    #[serde(default)]
    handle: Option<RawHandle>,
    #[serde(default)]
    archived: bool,
}

#[derive(Debug, Default, Deserialize)]
struct RawHandle {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
}

fn yes() -> bool {
    true
}

// ------------------------------------------------------------------- fetching

fn http() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .context("building HTTP client")
}

/// GET one endpoint and decode it. The URL is parsed up front so a malformed
/// `api_url` is an error instead of a panic inside reqwest.
async fn get_json<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    base: &str,
    path: &str,
    api_token: &str,
) -> Result<T> {
    let url = reqwest::Url::parse(&format!("{base}{path}"))
        .with_context(|| format!("{path}: invalid URL"))?;
    let mut request = client.get(url);
    let token = api_token.trim();
    if !token.is_empty() {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .with_context(|| format!("GET {path} failed"))?;

    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("{path} returned {status}"));
    }
    response
        .json()
        .await
        .with_context(|| format!("{path} was not the expected JSON"))
}

/// Read every menu source. A failing endpoint is recorded in `errors` and
/// leaves its own list empty; the other menus still work.
pub async fn load(api_url: &str, api_token: &str) -> MenuData {
    let mut data = MenuData::default();
    let client = match http() {
        Ok(client) => client,
        Err(error) => {
            data.errors.push(format!("{error:#}"));
            return data;
        }
    };
    let base = api_url.trim().trim_end_matches('/');

    match get_json::<CommandList>(&client, base, "/api/commands", api_token).await {
        Ok(list) => data.commands = commands_from(list),
        Err(error) => data.errors.push(format!("commands: {error:#}")),
    }
    match get_json::<SessionList>(&client, base, "/api/sessions", api_token).await {
        Ok(list) => data.mentions.extend(sessions_from(list)),
        Err(error) => data.errors.push(format!("sessions: {error:#}")),
    }
    match get_json::<CliAppList>(&client, base, "/api/settings/cli-apps", api_token).await {
        Ok(list) => data.mentions.extend(apps_from(list.apps, "CLI app")),
        Err(error) => data.errors.push(format!("cli apps: {error:#}")),
    }
    match get_json::<PresetList>(&client, base, "/api/settings/mcp-presets", api_token).await {
        Ok(list) => data.mentions.extend(apps_from(list.presets, MCP)),
        Err(error) => data.errors.push(format!("mcp presets: {error:#}")),
    }
    match get_json::<SkillList>(&client, base, "/api/webui/skills", api_token).await {
        Ok(list) => data.skills = skills_from(list),
        Err(error) => data.errors.push(format!("skills: {error:#}")),
    }

    data
}

fn commands_from(list: CommandList) -> Vec<MenuItem> {
    list.commands
        .into_iter()
        .filter(|raw| !raw.command.trim().is_empty())
        .map(|raw| {
            let mut detail = raw.title.trim().to_string();
            let hint = raw.arg_hint.trim();
            if !hint.is_empty() {
                if !detail.is_empty() {
                    detail.push(' ');
                }
                detail.push_str(hint);
            }
            let description = raw.description.trim();
            if !description.is_empty() {
                if !detail.is_empty() {
                    detail.push_str(" — ");
                }
                detail.push_str(description);
            }
            MenuItem {
                kind: MenuKind::Command,
                label: raw.command.trim().to_string(),
                detail,
                insert: raw.command.trim().to_string(),
                refers: None,
            }
        })
        .collect()
}

fn skills_from(list: SkillList) -> Vec<MenuItem> {
    list.skills
        .into_iter()
        // A disabled or unavailable skill cannot be loaded into a prompt.
        .filter(|raw| raw.enabled && raw.available && !raw.name.trim().is_empty())
        .map(|raw| {
            let name = raw.name.trim().to_string();
            MenuItem {
                kind: MenuKind::Skill,
                label: name.clone(),
                detail: raw.description.trim().to_string(),
                insert: format!("${name}"),
                refers: None,
            }
        })
        .collect()
}

fn sessions_from(list: SessionList) -> Vec<MenuItem> {
    list.sessions
        .into_iter()
        .filter_map(|raw| {
            let chat_id = raw.key.strip_prefix("websocket:")?.to_string();
            // Without a handle there is no name the gateway could resolve.
            let handle = raw.handle.filter(|h| !h.name.is_empty())?;
            if chat_id.is_empty() || raw.archived {
                return None;
            }
            let title = if !raw.title.trim().is_empty() {
                raw.title.trim().to_string()
            } else if !raw.preview.trim().is_empty() {
                first_line(&raw.preview)
            } else {
                chat_id.clone()
            };
            let detail = if raw.preview.trim().is_empty() {
                chat_id
            } else {
                first_line(&raw.preview)
            };
            Some(MenuItem {
                kind: MenuKind::Mention,
                detail: format!("@{} · {detail}", handle.name),
                insert: format!("@{}", handle.name),
                refers: Some(Reference::Session {
                    id: handle.id,
                    name: handle.name,
                    key: raw.key,
                    title: title.clone(),
                }),
                label: title,
            })
        })
        .collect()
}

/// Only apps that are actually usable: an uninstalled preset is noise in a menu.
fn apps_from(apps: Vec<RawApp>, kind_label: &str) -> Vec<MenuItem> {
    apps.into_iter()
        .filter(|raw| raw.installed || raw.configured || raw.available)
        .filter_map(|raw| {
            let name = raw.name.trim().to_string();
            if name.is_empty() {
                return None;
            }
            let label = if raw.display_name.trim().is_empty() {
                name.clone()
            } else {
                raw.display_name.trim().to_string()
            };
            let description = raw.description.trim();
            let detail = if description.is_empty() {
                kind_label.to_string()
            } else {
                format!("{kind_label} — {description}")
            };
            let mut row = json!({"name": name, "display_name": label});
            for (key, value) in [("category", raw.category), ("entry_point", raw.entry_point), ("transport", raw.transport)] {
                if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
                    row[key] = value.into();
                }
            }
            Some(MenuItem {
                kind: MenuKind::Mention,
                label,
                detail,
                insert: format!("@{name}"),
                refers: Some(if kind_label == MCP {
                    Reference::McpPreset(row)
                } else {
                    Reference::CliApp(row)
                }),
            })
        })
        .collect()
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("").trim().to_string()
}

// ------------------------------------------------------------------ filtering

/// Rows matching `query`, best first, at most 8.
///
/// Case-insensitive. A label that starts with the query outranks a label that
/// merely contains it, which outranks a hit in `detail`. An empty query keeps
/// the source order, so typing just `/` shows the first eight commands.
pub fn filter(items: &[MenuItem], query: &str) -> Vec<MenuItem> {
    const LIMIT: usize = 8;
    let needle = query.trim().to_lowercase();

    let mut scored: Vec<(u8, usize, &MenuItem)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let label = item.label.to_lowercase();
            let rank = if needle.is_empty() || label.starts_with(&needle) {
                0
            } else if label.contains(&needle) {
                1
            } else if item.detail.to_lowercase().contains(&needle) {
                2
            } else {
                return None;
            };
            Some((rank, index, item))
        })
        .collect();

    scored.sort_by_key(|(rank, index, _)| (*rank, *index));
    scored
        .into_iter()
        .take(LIMIT)
        .map(|(_, _, item)| item.clone())
        .collect()
}

/// Which menu the composer text asks for, and the query typed after the prefix.
///
/// Only the last whitespace-separated token counts, and the prefix must be its
/// first character: `email@domain` is text, `hi @ray` is a mention.
pub fn trigger(text: &str) -> Option<(MenuKind, String)> {
    let token = text.split_whitespace().last()?;
    let mut chars = token.chars();
    let kind = match chars.next()? {
        '/' => MenuKind::Command,
        '@' => MenuKind::Mention,
        '$' => MenuKind::Skill,
        _ => return None,
    };
    Some((kind, chars.as_str().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, detail: &str) -> MenuItem {
        MenuItem {
            kind: MenuKind::Command,
            label: label.into(),
            detail: detail.into(),
            insert: label.into(),
            refers: None,
        }
    }

    #[test]
    fn trigger_reads_each_prefix() {
        assert_eq!(trigger("/he"), Some((MenuKind::Command, "he".into())));
        assert_eq!(trigger("@ray"), Some((MenuKind::Mention, "ray".into())));
        assert_eq!(trigger("$anti"), Some((MenuKind::Skill, "anti".into())));
    }

    #[test]
    fn trigger_uses_last_token() {
        assert_eq!(trigger("halo @ray"), Some((MenuKind::Mention, "ray".into())));
        assert_eq!(trigger("halo /he"), Some((MenuKind::Command, "he".into())));
        assert_eq!(trigger("/"), Some((MenuKind::Command, String::new())));
    }

    #[test]
    fn trigger_ignores_plain_text() {
        assert_eq!(trigger("halo dunia"), None);
        assert_eq!(trigger(""), None);
        assert_eq!(trigger("   "), None);
        assert_eq!(trigger("halo "), None);
    }

    #[test]
    fn trigger_ignores_prefix_inside_a_word() {
        assert_eq!(trigger("email@domain"), None);
        assert_eq!(trigger("a/b"), None);
        assert_eq!(trigger("harga$5"), None);
    }

    #[test]
    fn filter_is_case_insensitive() {
        let items = vec![item("/New", "start fresh"), item("/stop", "cancel")];
        let hits = filter(&items, "nEw");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].label, "/New");
    }

    #[test]
    fn filter_matches_detail_too() {
        let items = vec![item("/model", "Switch model preset"), item("/stop", "cancel")];
        let hits = filter(&items, "preset");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].label, "/model");
    }

    #[test]
    fn filter_puts_prefix_matches_first() {
        let items = vec![item("/compact", "shrink"), item("/new", "fresh"), item("/renew", "again")];
        let hits = filter(&items, "new");
        assert_eq!(hits[0].label, "/new");
        assert_eq!(hits[1].label, "/renew");
    }

    #[test]
    fn filter_caps_at_eight() {
        let items: Vec<MenuItem> = (0..20).map(|i| item(&format!("/cmd{i}"), "")).collect();
        assert_eq!(filter(&items, "cmd").len(), 8);
        assert_eq!(filter(&items, "").len(), 8);
    }

    #[test]
    fn filter_returns_nothing_for_a_miss() {
        let items = vec![item("/new", "fresh")];
        assert!(filter(&items, "zzz").is_empty());
    }

    #[test]
    fn menu_data_picks_the_right_list() {
        let data = MenuData {
            commands: vec![item("/new", "")],
            mentions: vec![item("Rencana", "")],
            skills: vec![item("antislop", "")],
            errors: Vec::new(),
        };
        assert_eq!(data.items(MenuKind::Command).len(), 1);
        assert_eq!(data.items(MenuKind::Mention)[0].label, "Rencana");
        assert_eq!(data.items(MenuKind::Skill)[0].label, "antislop");
    }

    #[test]
    fn parses_command_shape() {
        let raw = r#"{"commands":[
            {"command":"/model","title":"Switch model preset","description":"Show or switch.","arg_hint":"[preset]"},
            {"command":"","title":"dropped"}
        ]}"#;
        let list: CommandList = serde_json::from_str(raw).unwrap();
        let items = commands_from(list);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "/model");
        assert_eq!(items[0].insert, "/model");
        assert_eq!(items[0].detail, "Switch model preset [preset] — Show or switch.");
    }

    #[test]
    fn parses_skill_shape_and_drops_disabled() {
        let raw = r#"{"skills":[
            {"name":"antislop","description":"core","enabled":true,"available":true},
            {"name":"off","description":"x","enabled":false,"available":true},
            {"name":"gone","description":"x","enabled":true,"available":false}
        ]}"#;
        let list: SkillList = serde_json::from_str(raw).unwrap();
        let items = skills_from(list);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].insert, "$antislop");
    }

    #[test]
    fn parses_session_shape() {
        let raw = r#"{"sessions":[
            {"key":"websocket:abc","title":"Rencana","preview":"baris satu\nbaris dua","handle":{"id":"h1","name":"seyo"}},
            {"key":"telegram:1","title":"ignored"}
        ]}"#;
        let list: SessionList = serde_json::from_str(raw).unwrap();
        let items = sessions_from(list);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "Rencana");
        assert_eq!(items[0].detail, "@seyo · baris satu");
        assert_eq!(items[0].insert, "@seyo");

        let found = references("tanya @seyo, lalu @seyo dan @bukan", &items);
        assert_eq!(
            serde_json::to_value(&found).unwrap(),
            json!({"session_mentions": [{"id": "h1", "name": "seyo", "session_key": "websocket:abc", "title": "Rencana"}]})
        );
        assert_eq!(references("tanpa sebutan", &items), References::default());
    }

    #[test]
    fn keeps_only_installed_apps() {
        let raw = r#"{"apps":[
            {"name":"blender","display_name":"Blender","description":"3D","installed":true,"entry_point":"cli-blender","transport":null},
            {"name":"gimp","display_name":"GIMP","description":"paint","installed":false}
        ]}"#;
        let list: CliAppList = serde_json::from_str(raw).unwrap();
        let items = apps_from(list.apps, "CLI app");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].insert, "@blender");
        assert_eq!(references("@blender buka", &items).cli_apps, [json!({"name": "blender", "display_name": "Blender", "entry_point": "cli-blender"})]);
    }

    #[tokio::test]
    async fn load_survives_a_bad_url() {
        let data = load("not a url", "token").await;
        assert!(data.commands.is_empty());
        assert!(data.mentions.is_empty());
        assert!(data.skills.is_empty());
        assert_eq!(data.errors.len(), 5);
    }

    #[tokio::test]
    async fn load_survives_a_dead_gateway() {
        // Port 1 is never a gateway; every source fails, nothing panics.
        let data = load("http://127.0.0.1:1", "").await;
        assert!(data.commands.is_empty());
        assert!(!data.errors.is_empty());
    }
}
