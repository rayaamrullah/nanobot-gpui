//! Thread jaringan. UI tidak pernah menunggu HTTP atau WebSocket: ia mengirim
//! [`Cmd`] dan menerima [`UiEvent`].

use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use serde_json::Value;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::gateway::{self, Connection};
use crate::history::{self, SessionSummary};
use crate::menus::{self, MenuData, References};
use crate::protocol::{InboundEvent, OutboundEvent, WorkspaceScope};
use crate::session_ops::{self, OwnedJob, SessionOps};
use crate::workspace::{self, Choice};
use crate::{config, settings};

/// `api_token` berlaku 300 detik, jadi diganti sebelum itu.
const TOKEN_TTL: Duration = Duration::from_secs(240);

#[derive(Debug, Clone)]
pub enum Cmd {
    Open(String),
    Send { chat_id: String, text: String, refs: References },
    /// Topik baru dibuat di gateway hanya saat pesan pertamanya dikirim.
    SendNew { text: String, refs: References, scope: Option<WorkspaceScope> },
    Stop(String),
    SetModel(String),
    SetAccess { chat_id: String, path: String, mode: String },
    Pin(String, bool),
    Archive(String, bool),
    Rename(String, String),
    /// Jadwal yang ikut dihapus harus disebut satu per satu.
    Delete { key: String, jobs: Vec<String> },
    /// `last` pesan pengguna terakhir yang ikut, `after` jumlah pesan sesudahnya.
    Fork { chat_id: String, title: String, last: Option<String>, after: usize },
    /// Halaman riwayat sebelum kursor ini.
    Older { chat_id: String, before: String },
}

#[derive(Debug, Clone, Default)]
pub struct Models {
    pub current: String,
    pub presets: Vec<(String, String)>,
}

#[derive(Debug)]
pub enum UiEvent {
    Connected,
    Disconnected(String),
    Sessions { list: Vec<SessionSummary>, pinned: Vec<String> },
    Opened(String),
    History { chat_id: String, page: Page },
    /// `before` kursor yang diminta; `None` berarti gagal dimuat.
    Older { chat_id: String, before: String, page: Option<Page> },
    Deleted(String),
    /// Belum dihapus: topik ini masih punya jadwal.
    DeleteBlocked { key: String, jobs: Vec<OwnedJob> },
    Forked(String),
    HistoryFailed { chat_id: String, message: String },
    Inbound(InboundEvent),
    Menus(MenuData),
    Models(Models),
    Projects { choices: Vec<Choice>, path: String, access: String },
    Error(String),
}

#[derive(Debug)]
pub struct Page {
    pub events: Vec<InboundEvent>,
    pub active: bool,
    /// Kursor halaman sebelumnya, kalau masih ada.
    pub older: Option<String>,
    /// Jumlah pesan pengguna sebelum halaman ini.
    pub users_before: usize,
}

pub fn spawn() -> (UnboundedSender<Cmd>, UnboundedReceiver<UiEvent>) {
    let (cmd_tx, cmd_rx) = unbounded_channel();
    let (ui_tx, ui_rx) = unbounded_channel();
    std::thread::Builder::new()
        .name("nanobot-net".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
            match runtime {
                Ok(runtime) => runtime.block_on(run(cmd_rx, ui_tx)),
                Err(err) => {
                    let _ = ui_tx.send(UiEvent::Disconnected(format!("{err}")));
                }
            }
        })
        .expect("thread jaringan");
    (cmd_tx, ui_rx)
}

async fn run(mut cmds: UnboundedReceiver<Cmd>, ui: UnboundedSender<UiEvent>) {
    let mut wait = 1;
    loop {
        let started = Instant::now();
        let reason = match session(&mut cmds, &ui).await {
            Ok(true) => return,
            Ok(false) => "Koneksi ke gateway terputus.".to_string(),
            Err(err) => format!("{err:#}"),
        };
        if ui.send(UiEvent::Disconnected(reason)).is_err() {
            return;
        }
        if started.elapsed() > Duration::from_secs(20) {
            wait = 1;
        }
        tokio::time::sleep(Duration::from_secs(wait)).await;
        wait = (wait * 2).min(15);
    }
}

struct Api {
    base: String,
    secret: String,
    token: String,
    minted: Instant,
    http: reqwest::Client,
}

impl Api {
    async fn refresh(&mut self) {
        if self.minted.elapsed() < TOKEN_TTL {
            return;
        }
        if let Ok(boot) = gateway::bootstrap(&self.base, &self.secret).await {
            if let Some(token) = boot.api_token.filter(|t| !t.trim().is_empty()) {
                self.token = token;
                self.minted = Instant::now();
            }
        }
    }

    async fn json(&self, path: &str) -> Result<Value> {
        Ok(self
            .http
            .get(format!("{}{path}", self.base.trim_end_matches('/')))
            .bearer_auth(&self.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    fn creds(&self) -> session_ops::Creds<'_> {
        session_ops::Creds { api_url: &self.base, api_token: &self.token, secret: &self.secret }
    }

    async fn sessions(&self, ui: &UnboundedSender<UiEvent>) {
        let creds = self.creds();
        let (list, state) = tokio::join!(
            history::list_sessions(&self.base, &self.token),
            session_ops::fetch_sidebar_state(&creds)
        );
        match list {
            Ok(mut list) => {
                list.retain(|s| !s.archived);
                let mut pinned = Vec::new();
                if let Ok(state) = state {
                    let titles = state.title_overrides();
                    for session in &mut list {
                        if let Some(title) = titles.get(&session.key).and_then(Value::as_str) {
                            session.title = title.to_string();
                        }
                    }
                    pinned = state.pinned_keys();
                }
                let _ = ui.send(UiEvent::Sessions { list, pinned });
            }
            Err(err) => {
                let _ = ui.send(UiEvent::Error(format!("Daftar topik gagal dimuat: {err:#}")));
            }
        }
    }

    /// Dimuat di belakang: menu boleh telat, percakapan tidak.
    fn menus(&self, ui: &UnboundedSender<UiEvent>) {
        let (base, token, ui) = (self.base.clone(), self.token.clone(), ui.clone());
        tokio::spawn(async move {
            let _ = ui.send(UiEvent::Menus(menus::load(&base, &token).await));
        });
    }

    async fn models(&self, ui: &UnboundedSender<UiEvent>) {
        if let Ok(value) = self.json("/api/settings").await {
            let _ = ui.send(UiEvent::Models(models_from(&value)));
        }
    }

    async fn projects(&self, ui: &UnboundedSender<UiEvent>) {
        if let Ok(value) = workspace::load(&self.base, &self.token).await {
            let _ = ui.send(UiEvent::Projects {
                choices: workspace::choices_from_json(&value),
                path: workspace::current_path(&value).unwrap_or_default(),
                access: workspace::access_mode(&value),
            });
        }
    }

    async fn history(&self, chat_id: &str, before: Option<&str>) -> Result<Page> {
        let key = history::encode_segment(&history::session_key(chat_id));
        let at = match before {
            Some(cursor) => format!("before={}", history::encode_segment(cursor)),
            None => "direction=latest".into(),
        };
        let value = self.json(&format!("/api/sessions/{key}/webui-thread?limit=120&{at}")).await?;
        Ok(page_from(&value))
    }

    /// Cabangkan setelah pesan `last`. Nomor pesannya dihitung dari riwayat di
    /// gateway, karena di layar bisa belum semua halaman dimuat.
    async fn fork(&self, link: &Connection, chat_id: &str, title: &str, last: Option<&str>, after: usize) -> Result<String> {
        let page = self.history(chat_id, None).await?;
        let index = fork_index(&page, last, after)
            .ok_or_else(|| anyhow!("Isi topik sudah berubah. Buka ulang topiknya, lalu cabangkan lagi."))?;
        SessionOps::new(self.creds(), link).fork(&history::session_key(chat_id), index, title).await
    }
}

fn page_from(value: &Value) -> Page {
    let page = value.get("page");
    Page {
        events: match value.get("events") {
            Some(Value::Array(events)) => events
                .iter()
                .filter_map(|e| serde_json::from_value(e.clone()).ok())
                .filter(|e| !matches!(e, InboundEvent::Unknown))
                .collect(),
            _ => Vec::new(),
        },
        active: value.get("active_turn_id").and_then(Value::as_str).is_some_and(|t| !t.is_empty()),
        older: page.and_then(|p| p.get("before_cursor")).and_then(Value::as_str).map(str::to_string),
        users_before: page.and_then(|p| p.get("user_message_offset")).and_then(Value::as_u64).unwrap_or(0) as usize,
    }
}

/// Jumlah pesan pengguna yang ikut ke cabang.
fn fork_index(page: &Page, last: Option<&str>, after: usize) -> Option<usize> {
    let users: Vec<&str> = page
        .events
        .iter()
        .filter_map(|e| match e {
            InboundEvent::UserMessage { text, .. } => Some(text.trim()),
            _ => None,
        })
        .collect();
    let index = (page.users_before + users.len()).checked_sub(after).filter(|i| *i > 0)?;
    // Pesan yang masih di halaman ini dicocokkan supaya cabangnya tidak meleset.
    if let (Some(last), Some(at)) = (last, index.checked_sub(page.users_before + 1)) {
        let stored = users.get(at)?;
        if !stored.is_empty() && *stored != last.trim() {
            return None;
        }
    }
    Some(index)
}

pub fn models_from(value: &Value) -> Models {
    let snapshot = settings::snapshot_from_json(value);
    let presets = value
        .get("model_presets")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let name = item.get("name").and_then(Value::as_str)?.to_string();
                    let model = item.get("model").and_then(Value::as_str).unwrap_or("").to_string();
                    Some((name, model))
                })
                .collect()
        })
        .unwrap_or_default();
    Models { current: snapshot.model_preset, presets }
}

/// Satu koneksi, dari bootstrap sampai putus. `Ok(true)` berarti UI sudah tutup.
async fn session(cmds: &mut UnboundedReceiver<Cmd>, ui: &UnboundedSender<UiEvent>) -> Result<bool> {
    let (base, secret) = config::load()?;
    let boot = gateway::bootstrap(&base, &secret).await.map_err(|err| {
        let refused = err
            .chain()
            .filter_map(|cause| cause.downcast_ref::<reqwest::Error>())
            .any(|cause| cause.is_connect() || cause.is_request());
        if refused {
            let host = base.trim_start_matches("http://");
            anyhow!("Tidak ada jawaban dari {host}. Nyalakan dengan perintah: nanobot gateway")
        } else {
            err.context("Gateway menolak sambungan")
        }
    })?;
    let stream = gateway::connect(&gateway::build_ws_url(&boot, "nanobot-gpui")).await?;
    let (tx, mut inbound) = unbounded_channel();
    let link = gateway::spawn(stream, tx);
    let mut api = Api {
        base,
        secret,
        token: boot.api_token.unwrap_or_default(),
        minted: Instant::now(),
        http: reqwest::Client::builder().timeout(Duration::from_secs(20)).build()?,
    };
    let _ = ui.send(UiEvent::Connected);
    tokio::join!(api.sessions(ui), api.models(ui), api.projects(ui));
    api.menus(ui);

    let mut pending: Option<(String, References)> = None;
    let mut turn = 0u64;
    // Daftar topik berubah; dimuat ulang sekali setelah rentetan event reda.
    let mut stale: Option<tokio::time::Instant> = None;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(stale.unwrap_or_else(tokio::time::Instant::now)), if stale.is_some() => {
                stale = None;
                api.refresh().await;
                api.sessions(ui).await;
                api.menus(ui);
            }
            event = inbound.recv() => {
                let Some(event) = event else { return Ok(false) };
                if let InboundEvent::Attached { chat_id } = &event {
                    if let Some((text, refs)) = pending.take() {
                        let _ = ui.send(UiEvent::Opened(chat_id.clone()));
                        send(&link, chat_id, text, &refs, &mut turn)?;
                        stale = Some(soon());
                    }
                }
                if matches!(event, InboundEvent::TurnEnd { .. } | InboundEvent::SessionUpdated { .. }) && stale.is_none() {
                    stale = Some(soon());
                }
                if ui.send(UiEvent::Inbound(event)).is_err() {
                    return Ok(true);
                }
            }
            cmd = cmds.recv() => {
                let Some(cmd) = cmd else { return Ok(true) };
                api.refresh().await;
                if let Err(err) = handle(cmd, &link, &api, ui, &mut pending, &mut turn).await {
                    let _ = ui.send(UiEvent::Error(format!("{err:#}")));
                }
            }
        }
    }
}

fn soon() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_millis(600)
}

fn send(link: &Connection, chat_id: &str, text: String, refs: &References, turn: &mut u64) -> Result<()> {
    *turn += 1;
    let mut frame = serde_json::to_value(OutboundEvent::Message {
        chat_id: chat_id.to_string(),
        content: text,
        turn_id: turn_id(*turn),
        webui: true,
    })?;
    if let (Some(frame), Value::Object(refs)) = (frame.as_object_mut(), serde_json::to_value(refs)?) {
        frame.extend(refs);
    }
    link.send_json(frame)
}

fn turn_id(n: u64) -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("gpui-{ms}-{n}")
}

async fn handle(
    cmd: Cmd,
    link: &Connection,
    api: &Api,
    ui: &UnboundedSender<UiEvent>,
    pending: &mut Option<(String, References)>,
    turn: &mut u64,
) -> Result<()> {
    match cmd {
        Cmd::Open(chat_id) => {
            link.send(OutboundEvent::Attach { chat_id: chat_id.clone() })?;
            let _ = ui.send(match api.history(&chat_id, None).await {
                Ok(page) => UiEvent::History { chat_id, page },
                Err(err) => UiEvent::HistoryFailed { chat_id, message: format!("{err:#}") },
            });
        }
        Cmd::Send { chat_id, text, refs } => send(link, &chat_id, text, &refs, turn)?,
        Cmd::SendNew { text, refs, scope } => {
            link.send(OutboundEvent::NewChat { workspace_scope: scope })?;
            *pending = Some((text, refs));
        }
        Cmd::Stop(chat_id) => {
            *turn += 1;
            link.send(OutboundEvent::stop(&chat_id, &turn_id(*turn)))?;
        }
        Cmd::SetModel(preset) => {
            settings::set_model(link, &preset).await?;
            api.models(ui).await;
        }
        Cmd::SetAccess { chat_id, path, mode } => {
            link.send_json(workspace::switch_frame(&chat_id, &path, &mode))?;
        }
        Cmd::Pin(key, on) => {
            SessionOps::new(api.creds(), link).pin(&key, on).await?;
            api.sessions(ui).await;
        }
        Cmd::Archive(key, on) => {
            SessionOps::new(api.creds(), link).archive(&key, on).await?;
            api.sessions(ui).await;
        }
        Cmd::Rename(key, title) => {
            let result = SessionOps::new(api.creds(), link).rename(&key, &title).await;
            // Gagal pun daftar dimuat ulang, supaya nama di layar sesuai gateway.
            api.sessions(ui).await;
            result?;
        }
        Cmd::Delete { key, jobs } => {
            let left = SessionOps::new(api.creds(), link).delete(&key, &jobs).await?;
            if left.is_empty() {
                let _ = ui.send(UiEvent::Deleted(key));
                api.sessions(ui).await;
            } else {
                let _ = ui.send(UiEvent::DeleteBlocked { key, jobs: left });
            }
        }
        Cmd::Fork { chat_id, title, last, after } => {
            let new = api.fork(link, &chat_id, &title, last.as_deref(), after).await?;
            api.sessions(ui).await;
            let _ = ui.send(UiEvent::Forked(new));
        }
        Cmd::Older { chat_id, before } => {
            let page = api.history(&chat_id, Some(&before)).await;
            if let Err(err) = &page {
                let _ = ui.send(UiEvent::Error(format!("Pesan lama gagal dimuat: {err:#}")));
            }
            let _ = ui.send(UiEvent::Older { chat_id, before, page: page.ok() });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_list_comes_from_the_gateway() {
        let models = models_from(&serde_json::json!({
            "agent": {"model": "a/b", "model_preset": "cepat"},
            "model_presets": [{"name": "cepat", "model": "a/b"}, {"name": "teliti", "model": "c/d"}]
        }));
        assert_eq!(models.current, "cepat");
        assert_eq!(models.presets.len(), 2);
    }

    #[test]
    fn fork_index_counts_earlier_pages_and_checks_the_text() {
        let page = page_from(&serde_json::json!({
            "events": [{"event":"user_message","text":"a"}, {"event":"user_message","text":"b"}],
            "page": {"before_cursor": "abc", "user_message_offset": 5}
        }));
        assert_eq!(page.older.as_deref(), Some("abc"));
        assert_eq!(fork_index(&page, Some("b"), 0), Some(7));
        assert_eq!(fork_index(&page, Some("a"), 1), Some(6));
        assert_eq!(fork_index(&page, Some("lain"), 0), None);
        assert_eq!(fork_index(&page, Some("di halaman lama"), 3), Some(4));
        assert_eq!(fork_index(&page, None, 7), None);
    }
}
