//! Thread jaringan. UI tidak pernah menunggu HTTP atau WebSocket: ia mengirim
//! [`Cmd`] dan menerima [`UiEvent`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use serde_json::Value;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::attach::{self, Attachment, Source};
use crate::find::{self, Found};
use crate::linked::{self, Linked};
use crate::webcard::{self, Card};
use crate::library;
use crate::jobs::{self, Job};
use crate::gateway::{self, Connection};
use crate::history::{self, SessionSummary};
use crate::mutate::DEFAULT_TIMEOUT;
use crate::menus::{self, MenuData, References};
use crate::protocol::{ContextFile, InboundEvent, Media, OutboundEvent, SubagentTask, WorkspaceScope};
use crate::session_ops::{self, OwnedJob, SessionOps};
use crate::workspace::{self, Choice, Listing};
use crate::remote::{self, Server};
use crate::settings;

/// `api_token` berlaku 300 detik, jadi diganti sebelum itu.
const TOKEN_TTL: Duration = Duration::from_secs(240);

/// Pemisah antarkutipan; gateway hanya menerima satu teks.
pub const QUOTE_BREAK: &str = "\n\n---\n\n";

/// Isi satu kiriman.
#[derive(Debug, Clone, Default)]
pub struct Draft {
    pub text: String,
    pub refs: References,
    pub files: Vec<Attachment>,
    /// Potongan-potongan jawaban yang dibahas pesan ini; hanya dibaca model.
    pub quotes: Vec<String>,
    /// Dijalankan langsung sebagai perintah shell, tanpa agent.
    pub shell: bool,
    /// Pilihan model yang diubah di topik ini, bentuknya persis di kabel.
    pub options: Option<Value>,
}

/// Satu permintaan topik baru. Layar bisa sudah pindah saat topiknya jadi.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Ticket {
    pub id: u64,
    pub temporary: bool,
}

/// Tujuan pesan yang gagal dikirim.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Chat(String),
    New(Ticket),
}

#[derive(Debug, Clone)]
pub enum Cmd {
    Open(String),
    /// Buka topik sampai pesan ini ikut termuat.
    OpenAt { chat_id: String, message_id: String },
    Find { query: String, ids: Vec<String> },
    Thumb(String),
    /// Gambar yang baru dikirim; gateway tidak mengirim balik alamatnya.
    LocalThumb { url: String, file: Attachment },
    OpenFile(Media),
    Send { chat_id: String, draft: Draft },
    /// Topik baru dibuat di gateway hanya saat pesan pertamanya dikirim.
    SendNew { draft: Draft, scope: Option<WorkspaceScope>, ticket: Ticket },
    /// Obrolan sementara ditinggalkan sebelum jadi; pesannya tidak perlu dikirim.
    Abandon(u64),
    /// Buang obrolan sementara.
    Discard(String),
    /// `action`: continue atau dismiss.
    Recover { chat_id: String, id: String, action: &'static str },
    Preview { chat_id: String, path: String, temporary: bool },
    /// Berkas yang ada di konteks model.
    ContextFiles(String),
    Stop(String),
    SetModel(String),
    SetAccess { chat_id: String, path: String, mode: String },
    Pin(String, bool),
    Archive(Vec<String>, bool),
    Rename(String, String),
    /// Path proyek dan nama barunya.
    RenameProject(String, String),
    /// Gambar untuk penampil; `path` terisi kalau berkasnya di komputer ini.
    Picture { url: String, path: Option<std::path::PathBuf> },
    /// Percakapan yang bisa ditempati jadwal ini.
    JobPlaces(String),
    MoveJob { id: String, values: Value },
    /// Jadwal yang ikut dihapus harus disebut satu per satu.
    Delete { key: String, jobs: Vec<String> },
    /// Topik yang punya jadwal dilewati.
    DeleteMany(Vec<String>),
    /// `last` pesan pengguna terakhir yang ikut, `after` jumlah pesan sesudahnya.
    Fork { chat_id: String, title: String, last: Option<String>, after: usize },
    /// Halaman riwayat sebelum kursor ini.
    Older { chat_id: String, before: String },
    /// Muat ulang daftar topik.
    Sessions,
    /// Ganti isi pesan lama; balasan sesudahnya dibuang gateway.
    Edit { chat_id: String, source: String, text: String },
    Jobs,
    /// `action`: enable, disable, run, atau delete.
    Job { id: String, action: &'static str },
    /// `values`: hanya yang diubah, bentuknya persis di kabel.
    EditJob { id: String, values: Value },
    /// Percakapan lengkap satu subagent.
    TaskThread { chat_id: String, task_id: String },
    /// Jawaban agent dari satu jalan.
    JobResult { id: String, at: i64, trigger: bool },
    StopTask { chat_id: String, task_id: String },
    /// Berkas memori di workspace nanobot; hanya dibaca.
    Memory,
    Skills,
    SkillText(String),
    /// Pemakaian token 30 hari.
    Usage,
    /// Server MCP, aplikasi, channel, dan permintaan akses.
    Linked,
    /// `action` persis di kabel; `name` nama layanan atau kode permintaan.
    LinkAct { action: &'static str, name: String },
    /// Pratinjau satu tautan; gateway yang membuka situsnya.
    Card(String),
    Transcribe { id: String, wav: Vec<u8>, ms: u64 },
    /// `chat_id` hanya alamat balasan; isinya tidak berubah.
    Restart(Option<String>),
    Shutdown,
    CheckRelease,
    Servers,
    /// Pindah ke server tersimpan ini.
    Join(String),
    /// Kembali ke gateway di komputer ini.
    Local,
    /// Titik awal untuk memilih folder.
    Places,
    /// Isi folder ini, atau folder yang cocok kalau alamatnya baru sebagian.
    Browse(String),
    UseFolder(String),
    Favorite(String, bool),
}

#[derive(Debug, Clone, Default)]
pub struct Models {
    pub current: String,
    pub presets: Vec<(String, String)>,
    /// Tingkat berpikir yang diterima tiap preset; kosong berarti tidak bisa diatur.
    pub efforts: Vec<(String, Vec<String>)>,
    pub windows: Vec<(String, i64)>,
    /// Input suara: siap dipakai, batas detiknya, dan siapa yang mengubahnya jadi teks.
    pub voice: bool,
    pub voice_limit: u64,
    pub voice_provider: String,
}

#[derive(Debug)]
pub enum UiEvent {
    Connected,
    Disconnected(String),
    Sessions { list: Vec<SessionSummary>, archived: Vec<SessionSummary>, pinned: Vec<String>, groups: Vec<Vec<String>>, projects: HashMap<String, String> },
    Opened { chat_id: String, ticket: Ticket },
    History { chat_id: String, page: Page },
    /// `before` kursor yang diminta; `None` berarti gagal dimuat.
    Older { chat_id: String, before: String, page: Option<Page> },
    Deleted(String),
    DeletedMany { done: Vec<String>, scheduled: usize, failed: Option<String> },
    Preview { path: String, result: Result<Value, String> },
    ContextFiles { chat_id: String, result: Result<Vec<ContextFile>, String> },
    /// Belum dihapus: topik ini masih punya jadwal.
    DeleteBlocked { key: String, jobs: Vec<OwnedJob> },
    Forked(String),
    HistoryFailed { chat_id: String, message: String },
    Inbound(InboundEvent),
    /// Pesan tidak jadi terkirim; isinya dikembalikan ke kotak.
    SendFailed { to: Target, draft: Draft, message: String },
    JobSaved { id: String, result: Result<(), String> },
    TaskThread { task_id: String, result: Result<Page, String> },
    /// Suntingan ditolak; percakapan tidak berubah.
    EditFailed { chat_id: String, source: String, text: String, message: String },
    Found { query: String, result: Result<Vec<Found>, String> },
    Thumb { url: String, png: Option<Vec<u8>> },
    Picture { url: String, png: Option<Vec<u8>> },
    JobPlaces { id: String, result: Result<Value, String> },
    FileReady(std::path::PathBuf),
    Menus(MenuData),
    Models(Models),
    Projects { choices: Vec<Choice>, path: String, access: String },
    Jobs(Result<Vec<Job>, String>),
    JobResult { id: String, at: i64, result: Result<String, String> },
    Memory(Result<Vec<library::Doc>, String>),
    Skills(Result<Vec<library::Skill>, String>),
    SkillText { name: String, result: Result<String, String> },
    Usage(Result<library::Usage, String>),
    Linked(Result<Linked, String>),
    LinkAct(Result<(bool, String), String>),
    Card { url: String, card: Option<Card> },
    Tasks { chat_id: String, tasks: Vec<SubagentTask> },
    Error(String),
    /// `Ok(None)` berarti yang terpasang sudah terbaru.
    Release(Result<(String, Option<String>), String>),
    Servers(Result<Vec<Server>, String>),
    JoinFailed(String),
    Switched,
    Places(Vec<Choice>),
    Listing { asked: String, result: Result<Listing, String> },
    Folder(Result<Choice, String>),
}

#[derive(Debug)]
pub struct Page {
    pub events: Vec<InboundEvent>,
    pub active: bool,
    /// Kursor halaman sebelumnya, kalau masih ada.
    pub older: Option<String>,
    /// Jumlah pesan pengguna sebelum halaman ini.
    pub users_before: usize,
    /// Event yang dicari, kalau topik dibuka dari hasil pencarian.
    pub focus: Option<usize>,
    ids: Vec<String>,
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

/// Sambungan sengaja diputus untuk pindah gateway.
static SWITCHING: AtomicBool = AtomicBool::new(false);

async fn run(mut cmds: UnboundedReceiver<Cmd>, ui: UnboundedSender<UiEvent>) {
    let mut wait = 1;
    loop {
        let started = Instant::now();
        let reason = match session(&mut cmds, &ui).await {
            Ok(true) => return,
            Ok(false) if SWITCHING.swap(false, Ordering::Relaxed) => {
                wait = 1;
                continue;
            }
            Ok(false) => tr!("Koneksi ke gateway terputus.", "The gateway connection dropped.").to_string(),
            Err(err) => format!("{err:#}"),
        };
        if ui.send(UiEvent::Disconnected(reason)).is_err() {
            return;
        }
        if started.elapsed() > Duration::from_secs(20) {
            wait = 1;
        }
        tokio::time::sleep(Duration::from_secs(wait)).await;
        // Gateway ada di komputer yang sama: mencoba sering itu murah.
        wait = (wait * 2).min(4);
    }
}

struct Api {
    base: String,
    secret: String,
    token: String,
    minted: Instant,
    http: reqwest::Client,
    /// Izin unggah dari event `ready`.
    upload: String,
    finding: std::sync::Mutex<Option<tokio::task::AbortHandle>>,
    thumbs: std::sync::Arc<tokio::sync::Semaphore>,
    /// Gateway menolak lebih dari empat pratinjau sekaligus, dan WebUI ikut memakainya.
    cards: std::sync::Arc<tokio::sync::Semaphore>,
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
        let ask = async {
            let url = format!("{}{path}", self.base.trim_end_matches('/'));
            self.http.get(url).bearer_auth(&self.token).send().await?.error_for_status()?.json().await
        };
        ask.await.map_err(|err: reqwest::Error| anyhow!(http_error(err.status().map(|s| s.as_u16()), err.is_connect() || err.is_timeout())))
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
                let mut pinned = Vec::new();
                let mut groups = Vec::new();
                let mut projects = HashMap::new();
                if let Ok(state) = state {
                    let titles = state.title_overrides();
                    for session in &mut list {
                        if let Some(title) = titles.get(&session.key).and_then(Value::as_str) {
                            session.title = title.to_string();
                        }
                    }
                    pinned = state.pinned_keys();
                    groups = state.groups();
                    projects = state.project_names();
                }
                let (archived, list) = list.into_iter().partition(|s| s.archived);
                let _ = ui.send(UiEvent::Sessions { list, archived, pinned, groups, projects });
            }
            Err(err) => {
                let _ = ui.send(UiEvent::Error(trf!("Daftar topik gagal dimuat: {err:#}", "The topic list could not be loaded: {err:#}")));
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

    async fn jobs(&self, ui: &UnboundedSender<UiEvent>) {
        let jobs = self.json("/api/webui/automations").await;
        let _ = ui.send(UiEvent::Jobs(jobs.map(|v| jobs::parse(&v)).map_err(|err| format!("{err:#}"))));
    }

    /// Subagent hanya ada di topik nanobot, bukan percakapan aplikasi chat.
    async fn tasks(&self, chat_id: &str, ui: &UnboundedSender<UiEvent>) {
        let key = history::session_key(chat_id);
        if !key.starts_with("websocket:") {
            return;
        }
        let path = format!("/api/sessions/{}/subagents", history::encode_segment(&key));
        // Topik tanpa subagent paling sering; gagal dimuat tidak perlu mengganggu percakapan.
        if let Ok(value) = self.json(&path).await {
            let rows = value.get("tasks").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            let tasks = rows.iter().filter_map(|t| serde_json::from_value(t.clone()).ok()).collect();
            let _ = ui.send(UiEvent::Tasks { chat_id: chat_id.to_string(), tasks });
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

    /// Riwayat terbaru, disambung halaman lama sampai pesan yang dicari ada.
    async fn history_until(&self, chat_id: &str, message_id: &str) -> Result<Page> {
        let mut page = self.history(chat_id, None).await?;
        for _ in 0..40 {
            page.focus = page.ids.iter().position(|id| id == message_id);
            let Some(before) = page.older.clone().filter(|_| page.focus.is_none()) else { break };
            let older = self.history(chat_id, Some(&before)).await?;
            page.events.splice(0..0, older.events);
            page.ids.splice(0..0, older.ids);
            page.older = older.older;
            page.users_before = older.users_before;
        }
        Ok(page)
    }

    async fn preview(&self, chat_id: &str, path: &str) -> std::result::Result<Value, String> {
        let key = history::encode_segment(&history::session_key(chat_id));
        let url = format!(
            "{}/api/sessions/{key}/file-preview?path={}",
            self.base.trim_end_matches('/'),
            history::encode_segment(path)
        );
        let reply = self.http.get(url).bearer_auth(&self.token).send().await.map_err(|err| format!("{err:#}"))?;
        let status = reply.status();
        if status.is_success() {
            return reply.json().await.map_err(|err| format!("{err:#}"));
        }
        Err(format!("{} (status {})", reply.text().await.unwrap_or_default().trim(), status.as_u16()))
    }

    async fn upload(&self, files: &[Attachment]) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        for file in files {
            let bytes = match &file.source {
                Source::Bytes(bytes) => bytes.clone(),
                Source::Path(path) => std::fs::read(path).map_err(|err| attach::unreadable(&file.name, &err))?,
            };
            let reply = self
                .http
                .post(format!("{}/api/attachments", self.base.trim_end_matches('/')))
                .bearer_auth(&self.upload)
                .header("Content-Type", file.mime)
                .header("X-Attachment-Name", history::encode_segment(&file.name))
                .body(bytes)
                .send()
                .await
                .map_err(|err| anyhow!(trf!("{} gagal diunggah: {err}", "{} could not be uploaded: {err}", file.name)))?;
            let status = reply.status();
            let body: Value = reply.json().await.unwrap_or_default();
            let Some(reference) = body.get("reference").and_then(Value::as_str) else {
                let why = body.get("error").and_then(Value::as_str).map_or_else(|| status.to_string(), str::to_string);
                return Err(anyhow!(trf!("{} ditolak gateway: {why}", "The gateway rejected {}: {why}", file.name)));
            };
            out.push(serde_json::json!({ "reference": reference, "name": file.name }));
        }
        Ok(out)
    }

    /// Alamat berkas dari gateway; alamat lain tidak pernah diambil.
    fn media(&self, url: &str) -> Option<reqwest::RequestBuilder> {
        url.starts_with("/api/media/")
            .then(|| self.http.get(format!("{}{url}", self.base.trim_end_matches('/'))).bearer_auth(&self.token))
    }

    /// Cabangkan setelah pesan `last`. Nomor pesannya dihitung dari riwayat di
    /// gateway, karena di layar bisa belum semua halaman dimuat.
    async fn fork(&self, link: &Connection, chat_id: &str, title: &str, last: Option<&str>, after: usize) -> Result<String> {
        let page = self.history(chat_id, None).await?;
        let index = fork_index(&page, last, after)
            .ok_or_else(|| anyhow!(tr!("Isi topik sudah berubah. Buka ulang topiknya, lalu cabangkan lagi.", "The topic has changed. Reopen it, then branch again.")))?;
        SessionOps::new(self.creds(), link).fork(&history::session_key(chat_id), index, title).await
    }
}

fn page_from(value: &Value) -> Page {
    let page = value.get("page");
    let rows = value.get("events").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let (ids, events) = rows
        .iter()
        .filter_map(|e| Some((e, serde_json::from_value::<InboundEvent>(e.clone()).ok()?)))
        .filter(|(_, e)| !matches!(e, InboundEvent::Unknown))
        .map(|(raw, e)| (raw.get("projection_id").and_then(Value::as_str).unwrap_or("").to_string(), e))
        .unzip();
    Page {
        events,
        ids,
        focus: None,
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

/// Versi terpasang, dan versi baru kalau ada.
fn release_from(value: &Value) -> Result<(String, Option<String>)> {
    let text = |path: &str| value.pointer(path).and_then(Value::as_str).unwrap_or("").to_string();
    let now = text("/releaseStatus/currentVersion");
    match text("/releaseStatus/state").as_str() {
        "available" => Ok((now, Some(text("/updateAvailable/latestVersion")))),
        "current" | "ahead" | "waiting_stable" => Ok((now, None)),
        "withdrawn" => Err(anyhow!(trf!("Rilis terbaru ditarik oleh pembuatnya. Yang terpasang: {now}.", "The latest release was withdrawn by its makers. Installed: {now}."))),
        _ => Err(anyhow!(trf!("Daftar rilis nanobot tidak bisa dibuka. Yang terpasang: {now}.", "The nanobot release list could not be opened. Installed: {now}."))),
    }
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
    let rows = value.get("model_presets").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let named = |row: &Value| row.get("name").and_then(Value::as_str).map(str::to_string);
    let efforts = rows
        .iter()
        .filter_map(|row| {
            let values = row.pointer("/model_options/reasoning_effort/values")?.as_array()?;
            Some((named(row)?, values.iter().filter_map(Value::as_str).map(str::to_string).collect()))
        })
        .collect();
    let windows =
        rows.iter().filter_map(|row| Some((named(row)?, row.get("context_window_tokens")?.as_i64()?))).collect();
    let voice = |key: &str| value.pointer(&format!("/transcription/{key}"));
    let on = |key: &str| voice(key).and_then(Value::as_bool).unwrap_or(false);
    let provider = voice("provider").and_then(Value::as_str).unwrap_or("");
    let label = voice("providers")
        .and_then(Value::as_array)
        .and_then(|rows| rows.iter().find(|r| r.get("name").and_then(Value::as_str) == Some(provider)))
        .and_then(|r| r.get("label").and_then(Value::as_str))
        .unwrap_or(provider);
    Models {
        current: snapshot.model_preset,
        presets,
        efforts,
        windows,
        voice: on("enabled") && on("provider_configured"),
        voice_limit: voice("max_duration_sec").and_then(Value::as_u64).unwrap_or(120),
        voice_provider: label.to_string(),
    }
}

/// Satu koneksi, dari bootstrap sampai putus. `Ok(true)` berarti UI sudah tutup.
async fn session(cmds: &mut UnboundedReceiver<Cmd>, ui: &UnboundedSender<UiEvent>) -> Result<bool> {
    let (base, secret) = remote::endpoint()?;
    let away = remote::active();
    let boot = gateway::bootstrap(&base, &secret).await.map_err(|err| {
        let refused = err
            .chain()
            .filter_map(|cause| cause.downcast_ref::<reqwest::Error>())
            .any(|cause| cause.is_connect() || cause.is_request());
        if let (true, Some(server)) = (refused, &away) {
            anyhow!(trf!("Sambungan ke \"{}\" terputus. Pilih \"Server nanobot\" di menu bawah untuk kembali ke komputer ini.", "The connection to \"{}\" dropped. Choose \"nanobot servers\" in the settings menu to return to this computer.", server.name))
        } else if refused {
            let host = base.trim_start_matches("http://");
            anyhow!(trf!("Tidak ada jawaban dari {host}. Nyalakan dengan perintah: nanobot gateway", "No answer from {host}. Start it with: nanobot gateway"))
        } else {
            err.context(tr!("Gateway menolak sambungan", "The gateway refused the connection"))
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
        upload: String::new(),
        finding: Default::default(),
        thumbs: std::sync::Arc::new(tokio::sync::Semaphore::new(2)),
        cards: std::sync::Arc::new(tokio::sync::Semaphore::new(2)),
    };
    let _ = ui.send(UiEvent::Connected);
    tokio::join!(api.sessions(ui), api.models(ui), api.projects(ui), api.jobs(ui));
    api.menus(ui);

    let mut pending = Waiting::new(ui.clone());
    let mut turn = 0u64;
    // Daftar topik berubah; dimuat ulang sekali setelah rentetan event reda.
    let mut stale: Option<tokio::time::Instant> = None;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(stale.unwrap_or_else(tokio::time::Instant::now)), if stale.is_some() => {
                stale = None;
                api.refresh().await;
                tokio::join!(api.sessions(ui), api.jobs(ui));
                api.menus(ui);
            }
            event = inbound.recv() => {
                let Some(event) = event else { return Ok(false) };
                if let InboundEvent::Ready { upload: Some(upload), .. } = &event {
                    api.upload = upload.token.clone();
                }
                // Topik baru ditolak: pesannya dikembalikan, bukan menunggu topik lain.
                if let InboundEvent::Error { detail, reason } = &event {
                    if let Some((_, draft, ticket)) = pending.new.pop_front() {
                        let message = crate::view::gateway_error(detail.as_deref(), reason.as_deref());
                        let _ = ui.send(UiEvent::SendFailed { to: Target::New(ticket), draft, message });
                        continue;
                    }
                }
                if let InboundEvent::Attached { chat_id, .. } = &event {
                    if let Some((frame, _, ticket)) = pending.claim(chat_id) {
                        if pending.dropped.remove(&ticket.id) {
                            // Pesan yang langsung disusul pembuangan membuat gateway
                            // menyimpan topik kosong, jadi cukup dibuang.
                            link.send(OutboundEvent::DiscardTemporaryChat { chat_id: chat_id.clone() })?;
                            continue;
                        }
                        let _ = ui.send(UiEvent::Opened { chat_id: chat_id.clone(), ticket });
                        send(&link, chat_id, frame, &mut turn)?;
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
                match &cmd {
                    // Sudah di komputer ini kalau sambungannya sempat putus sendiri.
                    Cmd::Local if away.is_some() => {
                        SWITCHING.store(true, Ordering::Relaxed);
                        return Ok(false);
                    }
                    Cmd::Local => continue,
                    Cmd::Join(id) => {
                        // Terowongan SSH pertama bisa makan waktu.
                        let joined = link.request("remote.connect", serde_json::json!({ "id": id }), Duration::from_secs(90)).await;
                        match joined.and_then(|v| remote::launched(&v)) {
                            Ok(server) => {
                                remote::set(Some(server));
                                let _ = ui.send(UiEvent::Switched);
                                SWITCHING.store(true, Ordering::Relaxed);
                                return Ok(false);
                            }
                            Err(err) => {
                                let _ = ui.send(UiEvent::JoinFailed(format!("{err:#}")));
                                continue;
                            }
                        }
                    }
                    _ => {}
                }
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

/// Bingkai `message` tanpa tujuan. Lampiran diunggah di sini, sebelum topik
/// baru dibuat, supaya kegagalan tidak meninggalkan topik kosong.
async fn prepare(api: &Api, draft: &Draft) -> Result<Value> {
    let mut frame = serde_json::to_value(OutboundEvent::Message {
        chat_id: String::new(),
        content: draft.text.clone(),
        turn_id: String::new(),
        webui: true,
    })?;
    if draft.shell {
        frame["user_shell"] = true.into();
        frame["locale"] = crate::lang::code().into();
        return Ok(frame);
    }
    if let Value::Object(refs) = serde_json::to_value(&draft.refs)? {
        for (key, value) in refs {
            frame[key] = value;
        }
    }
    // Bahasa balasan perintah seperti /status.
    frame["locale"] = crate::lang::code().into();
    if let Some(options) = &draft.options {
        frame["model_options"] = options.clone();
    }
    if !draft.quotes.is_empty() {
        frame["quoted_context"] = draft.quotes.join(QUOTE_BREAK).into();
    }
    if !draft.files.is_empty() {
        frame["media"] = Value::Array(api.upload(&draft.files).await?);
    }
    Ok(frame)
}

fn send(link: &Connection, chat_id: &str, mut frame: Value, turn: &mut u64) -> Result<()> {
    *turn += 1;
    frame["chat_id"] = chat_id.into();
    frame["turn_id"] = turn_id(*turn).into();
    link.send_json(frame)
}

fn turn_id(n: u64) -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("gpui-{ms}-{n}")
}

/// Pesan pertama topik baru yang menunggu gateway memberi id topiknya.
#[derive(Default)]
struct Waiting {
    new: std::collections::VecDeque<(Value, Draft, Ticket)>,
    /// Topik lama yang diminta dibuka. Gateway membalasnya dengan tanda yang
    /// sama seperti topik baru.
    asked: std::collections::HashSet<String>,
    /// Nomor permintaan yang sudah ditinggalkan.
    dropped: std::collections::HashSet<u64>,
    ui: Option<UnboundedSender<UiEvent>>,
}

/// Sambungannya berakhir: pesan yang topiknya belum jadi dikembalikan.
impl Drop for Waiting {
    fn drop(&mut self) {
        let Some(ui) = &self.ui else { return };
        for (_, draft, ticket) in self.new.drain(..) {
            let message = tr!("Sambungan terputus sebelum topiknya dibuat. Pesannya belum terkirim.", "The connection dropped before the topic was created. The message was not sent.").into();
            let _ = ui.send(UiEvent::SendFailed { to: Target::New(ticket), draft, message });
        }
    }
}

impl Waiting {
    fn new(ui: UnboundedSender<UiEvent>) -> Self {
        Self { new: Default::default(), asked: Default::default(), dropped: Default::default(), ui: Some(ui) }
    }

    fn claim(&mut self, chat_id: &str) -> Option<(Value, Draft, Ticket)> {
        if self.asked.contains(chat_id) {
            return None;
        }
        self.new.pop_front()
    }
}

async fn handle(
    cmd: Cmd,
    link: &Connection,
    api: &Api,
    ui: &UnboundedSender<UiEvent>,
    pending: &mut Waiting,
    turn: &mut u64,
) -> Result<()> {
    match cmd {
        Cmd::Transcribe { id, wav, ms } => {
            use base64::Engine;
            let audio = base64::engine::general_purpose::STANDARD.encode(&wav);
            link.send_json(serde_json::json!({
                "type": "transcribe_audio",
                "request_id": id,
                "data_url": format!("data:audio/wav;base64,{audio}"),
                "duration_ms": ms,
            }))?;
        }
        Cmd::Restart(chat_id) => {
            // Awalan ini membuat gateway tidak mencatatnya sebagai pesan.
            link.send_json(serde_json::json!({
                "type": "message",
                "chat_id": chat_id.unwrap_or_else(|| turn_id(0)),
                "content": "/restart",
                "turn_id": format!("webui-system:{}", turn_id(0)),
                "webui": true,
            }))?;
        }
        Cmd::Shutdown => {
            link.request("gateway.stop", serde_json::json!({}), DEFAULT_TIMEOUT)
                .await
                .map_err(|err| anyhow!(trf!("Gateway tidak jadi dimatikan: {err:#}", "The gateway was not shut down: {err:#}")))?;
        }
        Cmd::CheckRelease => {
            let (http, url, token, ui) = (
                api.http.clone(),
                format!("{}/api/settings/version-check?channel_status=1", api.base.trim_end_matches('/')),
                api.token.clone(),
                ui.clone(),
            );
            tokio::spawn(async move {
                let answer = async {
                    let value: Value = http.get(url).bearer_auth(token).send().await?.error_for_status()?.json().await?;
                    release_from(&value)
                };
                let _ = ui.send(UiEvent::Release(answer.await.map_err(|err| format!("{err:#}"))));
            });
        }
        Cmd::Servers => {
            let list = api.json("/api/remote-instances").await;
            let _ = ui.send(UiEvent::Servers(list.map(|v| remote::servers(&v)).map_err(|err| format!("{err:#}"))));
        }
        // Ditangani sebelum sampai ke sini, karena memutus sambungan.
        Cmd::Join(_) | Cmd::Local => {}
        Cmd::Open(chat_id) => {
            pending.asked.insert(chat_id.clone());
            link.send(OutboundEvent::Attach { chat_id: chat_id.clone() })?;
            let (page, ()) = tokio::join!(api.history(&chat_id, None), api.tasks(&chat_id, ui));
            let _ = ui.send(match page {
                Ok(page) => UiEvent::History { chat_id, page },
                Err(err) => UiEvent::HistoryFailed { chat_id, message: format!("{err:#}") },
            });
        }
        Cmd::OpenAt { chat_id, message_id } => {
            pending.asked.insert(chat_id.clone());
            link.send(OutboundEvent::Attach { chat_id: chat_id.clone() })?;
            let (page, ()) = tokio::join!(api.history_until(&chat_id, &message_id), api.tasks(&chat_id, ui));
            let _ = ui.send(match page {
                Ok(page) => UiEvent::History { chat_id, page },
                Err(err) => UiEvent::HistoryFailed { chat_id, message: format!("{err:#}") },
            });
        }
        Cmd::Find { query, ids } => {
            let (http, base, token, ui) = (api.http.clone(), api.base.clone(), api.token.clone(), ui.clone());
            let task = tokio::spawn(async move {
                let result = find::run(&http, &base, &token, &query, &ids).await.map_err(|err| format!("{err:#}"));
                let _ = ui.send(UiEvent::Found { query, result });
            });
            // Gateway hanya melayani dua pencarian sekaligus; yang lama dibatalkan.
            if let Ok(mut finding) = api.finding.lock() {
                if let Some(old) = finding.replace(task.abort_handle()) {
                    old.abort();
                }
            }
        }
        Cmd::Thumb(url) => {
            let Some(request) = api.media(&url) else { return Ok(()) };
            let (ui, slots) = (ui.clone(), api.thumbs.clone());
            tokio::spawn(async move {
                let _slot = slots.acquire().await;
                let png = async {
                    let bytes = request.send().await?.error_for_status()?.bytes().await?;
                    tokio::task::spawn_blocking(move || attach::thumbnail(&bytes)).await?
                };
                let png = png.await.ok();
                let _ = ui.send(UiEvent::Thumb { url, png });
            });
        }
        Cmd::Picture { url, path } => {
            let request = api.media(&url);
            let ui = ui.clone();
            tokio::spawn(async move {
                let png = async {
                    let bytes = match (path, request) {
                        (Some(path), _) => std::fs::read(path)?,
                        (None, Some(request)) => request.send().await?.error_for_status()?.bytes().await?.to_vec(),
                        _ => return Err(anyhow!("alamat gambar tidak dikenal")),
                    };
                    tokio::task::spawn_blocking(move || attach::shrink(&bytes, 3_000, 3_000)).await?
                };
                let png = png.await.ok();
                let _ = ui.send(UiEvent::Picture { url, png });
            });
        }
        Cmd::LocalThumb { url, file } => {
            let ui = ui.clone();
            tokio::task::spawn_blocking(move || {
                let png = match file.source {
                    Source::Bytes(bytes) => attach::thumbnail(&bytes),
                    Source::Path(path) => std::fs::read(path).map_err(Into::into).and_then(|b| attach::thumbnail(&b)),
                };
                let _ = ui.send(UiEvent::Thumb { url, png: png.ok() });
            });
        }
        Cmd::OpenFile(media) => {
            let name = attach::display_name(&media.name).replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_");
            let request = api.media(&media.url).ok_or_else(|| anyhow!(trf!("{name} sudah tidak ada di gateway.", "{name} is no longer on the gateway.")))?;
            let bytes = request.send().await?.error_for_status()?.bytes().await?;
            // Satu folder per berkas, supaya nama yang sama tidak saling menimpa.
            let stamp = media.url.rsplit('/').nth(1).unwrap_or("berkas").to_string();
            let dir = std::env::temp_dir().join("nanobot-gpui").join(stamp);
            std::fs::create_dir_all(&dir)?;
            let path = dir.join(if name.trim_matches('.').is_empty() { "berkas".to_string() } else { name });
            std::fs::write(&path, &bytes)?;
            let _ = ui.send(UiEvent::FileReady(path));
        }
        Cmd::Send { chat_id, draft } => {
            let sent = match prepare(api, &draft).await {
                Ok(frame) => send(link, &chat_id, frame, turn),
                Err(err) => Err(err),
            };
            if let Err(err) = sent {
                let _ = ui.send(UiEvent::SendFailed { to: Target::Chat(chat_id), draft, message: format!("{err:#}") });
            }
        }
        Cmd::SendNew { draft, scope, ticket } => {
            let open = if ticket.temporary { OutboundEvent::NewTemporaryChat } else { OutboundEvent::NewChat { workspace_scope: scope } };
            let sent = match prepare(api, &draft).await {
                Ok(frame) => link.send(open).map(|_| pending.new.push_back((frame, draft.clone(), ticket))),
                Err(err) => Err(err),
            };
            if let Err(err) = sent {
                let _ = ui.send(UiEvent::SendFailed { to: Target::New(ticket), draft, message: format!("{err:#}") });
            }
        }
        Cmd::Abandon(ticket) => {
            if pending.new.iter().any(|(_, _, t)| t.id == ticket) {
                pending.dropped.insert(ticket);
            }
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
        Cmd::Sessions => api.sessions(ui).await,
        Cmd::Places => {
            if let Ok(value) = api.json("/api/workspaces?locations=1").await {
                let _ = ui.send(UiEvent::Places(workspace::places_from_json(&value)));
            }
        }
        Cmd::Browse(asked) => {
            let url = format!("{}/api/workspaces/directories", api.base.trim_end_matches('/'));
            let request = api.http.get(url).query(&[("path", asked.as_str()), ("partial", "1")]).bearer_auth(&api.token);
            let ui = ui.clone();
            // Drive jaringan yang mati bisa lama menjawab; yang lain tidak ikut menunggu.
            tokio::spawn(async move {
                let result = async { request.send().await?.error_for_status()?.json::<Listing>().await }.await;
                let _ = ui.send(UiEvent::Listing { asked, result: result.map_err(|err| folder_error(err.status().map(|s| s.as_u16()), &err.to_string())) });
            });
        }
        Cmd::UseFolder(path) => {
            let result = link.request("workspace.resolve_project", serde_json::json!({ "path": path }), DEFAULT_TIMEOUT).await;
            let picked = result.map_err(|err| folder_error(None, &format!("{err:#}"))).map(|value| {
                let text = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or("").to_string();
                Choice { name: text("name"), path: Some(text("path")).filter(|p| !p.is_empty()).unwrap_or(path), favorite: false }
            });
            let _ = ui.send(UiEvent::Folder(picked));
            api.projects(ui).await;
        }
        Cmd::Favorite(path, pinned) => {
            let payload = serde_json::json!({ "path": path, "pinned": pinned });
            let result = link.request("workspace.favorite", payload, DEFAULT_TIMEOUT).await;
            api.projects(ui).await;
            result.map_err(|err| anyhow!(trf!("Favorit gagal disimpan: {err:#}", "The favorite could not be saved: {err:#}")))?;
        }
        Cmd::Edit { chat_id, source, text } => {
            *turn += 1;
            let payload = serde_json::json!({
                "chat_id": chat_id, "source_id": source, "text": text, "turn_id": turn_id(*turn),
            });
            if let Err(err) = link.request("chat.edit", payload, DEFAULT_TIMEOUT).await {
                let message = edit_error(&format!("{err:#}"));
                let _ = ui.send(UiEvent::EditFailed { chat_id, source, text, message });
            }
        }
        Cmd::Discard(chat_id) => link.send(OutboundEvent::DiscardTemporaryChat { chat_id })?,
        Cmd::Recover { chat_id, id, action } => {
            let payload = serde_json::json!({ "chat_id": chat_id, "recovery_id": id });
            link.request(&format!("recovery.{action}"), payload, DEFAULT_TIMEOUT)
                .await
                .map_err(|err| recovery_error(&format!("{err:#}")))?;
        }
        Cmd::Preview { chat_id, path, temporary } => {
            let result = if temporary {
                let payload = serde_json::json!({ "chat_id": chat_id, "path": path });
                link.request("temporary_chat.file_preview", payload, DEFAULT_TIMEOUT).await.map_err(|err| format!("{err:#}"))
            } else {
                api.preview(&chat_id, &path).await
            };
            let result = result.map_err(|err| preview_error(&err));
            let _ = ui.send(UiEvent::Preview { path, result });
        }
        Cmd::ContextFiles(chat_id) => {
            let key = history::encode_segment(&history::session_key(&chat_id));
            let path = format!("/api/sessions/{key}/webui-thread?limit=40&direction=latest&include_model_requests=1");
            let result = api.json(&path).await.map(|v| context_files(&v)).map_err(|err| format!("{err:#}"));
            let _ = ui.send(UiEvent::ContextFiles { chat_id, result });
        }
        Cmd::DeleteMany(keys) => {
            let ops = SessionOps::new(api.creds(), link);
            let (mut done, mut scheduled, mut failed) = (Vec::new(), 0, None);
            for key in keys {
                match ops.delete(&key, &[]).await {
                    Ok(left) if left.is_empty() => done.push(key),
                    Ok(_) => scheduled += 1,
                    Err(err) => {
                        failed = Some(format!("{err:#}"));
                        break;
                    }
                }
            }
            let _ = ui.send(UiEvent::DeletedMany { done, scheduled, failed });
            api.sessions(ui).await;
        }
        Cmd::Archive(keys, on) => {
            SessionOps::new(api.creds(), link).archive(&keys, on).await?;
            api.sessions(ui).await;
        }
        Cmd::Rename(key, title) => {
            let result = SessionOps::new(api.creds(), link).rename(&key, &title).await;
            // Gagal pun daftar dimuat ulang, supaya nama di layar sesuai gateway.
            api.sessions(ui).await;
            result?;
        }
        Cmd::RenameProject(path, name) => {
            let result = SessionOps::new(api.creds(), link).rename_project(&path, &name).await;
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
                let _ = ui.send(UiEvent::Error(trf!("Pesan lama gagal dimuat: {err:#}", "Older messages could not be loaded: {err:#}")));
            }
            let _ = ui.send(UiEvent::Older { chat_id, before, page: page.ok() });
        }
        Cmd::Jobs => api.jobs(ui).await,
        Cmd::Memory => {
            let read = tokio::task::spawn_blocking(|| library::memory(&crate::config::workspace()?)).await;
            let result = read.map_err(anyhow::Error::from).and_then(|r| r);
            let _ = ui.send(UiEvent::Memory(result.map_err(|err| trf!("Folder workspace nanobot tidak bisa dibaca: {err:#}", "The nanobot workspace folder could not be read: {err:#}"))));
        }
        Cmd::Skills => {
            let result = api.json("/api/webui/skills").await.map(|v| library::skills(&v));
            let _ = ui.send(UiEvent::Skills(result.map_err(|err| trf!("Skill gagal dimuat: {err:#}", "Skills could not be loaded: {err:#}"))));
        }
        Cmd::SkillText(name) => {
            let result = api.json(&format!("/api/webui/skills/{}", history::encode_segment(&name))).await;
            let result = result
                .map(|v| v.get("raw_markdown").and_then(Value::as_str).unwrap_or("").to_string())
                .map_err(|err| trf!("Isi skill gagal dimuat: {err:#}", "The skill could not be loaded: {err:#}"));
            let _ = ui.send(UiEvent::SkillText { name, result });
        }
        Cmd::Usage => {
            let result = api.json("/api/settings/usage?details=true").await.and_then(|v| library::usage(&v));
            let _ = ui.send(UiEvent::Usage(result.map_err(|err| trf!("Pemakaian token gagal dimuat: {err:#}", "Token usage could not be loaded: {err:#}"))));
        }
        Cmd::Linked => {
            let result = tokio::try_join!(
                api.json("/api/settings/mcp-presets"),
                api.json("/api/settings/cli-apps?installed_only=1"),
                api.json("/api/settings/nanobot-features"),
                api.json("/api/settings/pairing"),
            )
            .map(|(mcp, apps, features, pairing)| Linked {
                mcp: linked::mcp(&mcp),
                apps: linked::apps(&apps),
                channels: linked::channels(&features),
                requests: linked::requests(&pairing),
            });
            let _ = ui.send(UiEvent::Linked(result.map_err(|err| trf!("Sambungan gagal dimuat: {err:#}", "Connections could not be loaded: {err:#}"))));
        }
        Cmd::LinkAct { action, name } => {
            let key = if action.starts_with("settings.pairing.") { "code" } else { "name" };
            // Mengecek server MCP bisa menyalakan programnya dulu.
            // Di belakang, supaya pesan yang masuk tidak ikut menunggu.
            let (link, ui) = (link.clone(), ui.clone());
            tokio::spawn(async move {
                let result = link.request(action, serde_json::json!({ key: name }), Duration::from_secs(60)).await;
                let _ = ui.send(UiEvent::LinkAct(result.map(|v| linked::outcome(&v)).map_err(|err| trf!("Gagal: {err:#}", "Failed: {err:#}"))));
            });
        }
        Cmd::Card(url) => {
            let request = api
                .http
                .post(format!("{}/api/link-preview", api.base.trim_end_matches('/')))
                .bearer_auth(&api.token)
                .json(&serde_json::json!({ "url": url }));
            let (ui, slots) = (ui.clone(), api.cards.clone());
            tokio::spawn(async move {
                let _slot = slots.acquire().await;
                let card = async { request.send().await?.error_for_status()?.json::<Value>().await }.await;
                let _ = ui.send(UiEvent::Card { url, card: card.ok().as_ref().and_then(webcard::parse) });
            });
        }
        Cmd::Job { id, action } => {
            let payload = serde_json::json!({ "id": id });
            match link.request(&format!("automation.{action}"), payload, DEFAULT_TIMEOUT).await {
                // Balasan `run` dibuat sebelum jadwalnya benar-benar mulai.
                Ok(_) if action == "run" => {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    api.jobs(ui).await;
                }
                Ok(value) => {
                    let _ = ui.send(UiEvent::Jobs(Ok(jobs::parse(&value))));
                }
                Err(err) => {
                    // Sakelar di layar dikembalikan ke keadaan sebenarnya.
                    api.jobs(ui).await;
                    return Err(refused(&format!("{err:#}")));
                }
            }
        }
        Cmd::JobPlaces(id) => {
            let result = api.json(&format!("/api/webui/automations/chats?id={}", history::encode_segment(&id))).await;
            let result = result.map_err(|err| trf!("Daftar percakapan gagal dimuat: {err:#}", "The conversations could not be loaded: {err:#}"));
            let _ = ui.send(UiEvent::JobPlaces { id, result });
        }
        Cmd::MoveJob { id, values } => {
            let payload = serde_json::json!({ "id": id, "values": values });
            let result = link.request("automation.change_chat", payload, DEFAULT_TIMEOUT).await;
            api.jobs(ui).await;
            let result = result.map(|_| ()).map_err(|err| move_error(&format!("{err:#}")));
            let _ = ui.send(UiEvent::JobSaved { id, result });
        }
        Cmd::EditJob { id, values } => {
            let payload = serde_json::json!({ "id": id, "values": values });
            let result = match link.request("automation.update", payload, DEFAULT_TIMEOUT).await {
                Ok(value) => {
                    let _ = ui.send(UiEvent::Jobs(Ok(jobs::parse(&value))));
                    Ok(())
                }
                Err(err) => Err(format!("{:#}", refused(&format!("{err:#}")))),
            };
            let _ = ui.send(UiEvent::JobSaved { id, result });
        }
        Cmd::TaskThread { chat_id, task_id } => {
            let key = history::encode_segment(&history::session_key(&chat_id));
            let path = format!("/api/sessions/{key}/subagents/{}/webui-thread", history::encode_segment(&task_id));
            let result = api.json(&path).await.map(|v| page_from(&v)).map_err(|err| format!("{err:#}"));
            let _ = ui.send(UiEvent::TaskThread { task_id, result });
        }
        Cmd::JobResult { id, at, trigger } => {
            let kind = if trigger { "local_trigger" } else { "cron" };
            let path = format!("/api/webui/automations/result?id={}&run_at_ms={at}&kind={kind}", history::encode_segment(&id));
            let result = api
                .json(&path)
                .await
                .map(|v| v.get("response").and_then(Value::as_str).unwrap_or("").to_string())
                .map_err(|err| format!("{err:#}"));
            let _ = ui.send(UiEvent::JobResult { id, at, result });
        }
        Cmd::StopTask { chat_id, task_id } => {
            let payload = serde_json::json!({ "session_key": history::session_key(&chat_id), "task_id": task_id });
            let result = link.request("subagent.cancel", payload, DEFAULT_TIMEOUT).await;
            api.tasks(&chat_id, ui).await;
            result.map_err(|err| anyhow!(trf!("Subagent gagal dihentikan: {err:#}", "The subagent could not be stopped: {err:#}")))?;
        }
    }
    Ok(())
}

/// Isi peta terakhir, yang memuat isi berkas di atas dan terbesar lebih dulu.
fn context_files(thread: &Value) -> Vec<ContextFile> {
    let events = thread.get("events").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let nodes = events
        .iter()
        .rev()
        .find_map(|e| e.pointer("/context_graph/nodes").or_else(|| e.pointer("/context_snapshot/graph/nodes"))?.as_array());
    let mut files: Vec<ContextFile> =
        nodes.into_iter().flatten().filter_map(|n| serde_json::from_value(n.clone()).ok()).collect();
    files.sort_by(|a, b| {
        (b.state == "loaded").cmp(&(a.state == "loaded")).then(b.tokens.cmp(&a.tokens)).then_with(|| a.name.cmp(&b.name))
    });
    files
}

fn folder_error(status: Option<u16>, err: &str) -> String {
    let is = |code: u16| status == Some(code) || err.contains(&format!("(status {code})"));
    if is(403) {
        tr!("Folder ini tidak boleh dibuka oleh nanobot.", "nanobot is not allowed to open this folder.").into()
    } else if is(400) || is(404) {
        tr!("Foldernya tidak ditemukan atau tidak bisa dibuka.", "The folder was not found or could not be opened.").into()
    } else {
        trf!("Folder gagal dimuat: {err}", "The folder could not be loaded: {err}")
    }
}

fn preview_error(err: &str) -> String {
    let known = [
        ("404", tr!("Berkasnya tidak ditemukan. Mungkin sudah dipindah atau dihapus, atau ini sebuah folder.", "The file was not found. It may have been moved or deleted, or this is a folder.")),
        ("403", tr!("Berkas ini di luar folder yang boleh dibaca topik ini.", "This file is outside the folders this topic may read.")),
        ("413", tr!("Berkasnya terlalu besar untuk ditampilkan di sini.", "The file is too large to show here.")),
        ("415", tr!("Jenis berkas ini tidak bisa ditampilkan di sini.", "This type of file cannot be shown here.")),
    ];
    let hit = known.iter().find(|(code, _)| err.contains(&format!("(status {code})")));
    hit.map_or_else(|| trf!("Berkas gagal dibuka: {err}", "The file could not be opened: {err}"), |(_, text)| text.to_string())
}

fn recovery_error(err: &str) -> anyhow::Error {
    if err.contains("(status 409)") {
        anyhow!(tr!("Keadaan tugas ini sudah berubah. Buka ulang topiknya untuk melihat yang terbaru.", "This task has changed. Reopen the topic to see its latest state."))
    } else {
        anyhow!(trf!("Tugas yang terputus gagal diproses: {err}", "The interrupted task could not be handled: {err}"))
    }
}

/// Sebab penolakan jadwal yang dikenal ditulis dalam bahasa pengguna.
fn edit_error(err: &str) -> String {
    let known = [
        ("edit_special_message", tr!("Pesan ini dibuat otomatis oleh nanobot, jadi tidak bisa diedit.", "nanobot created this message automatically, so it cannot be edited.")),
        ("edit_mentions_unsupported", tr!("Pesan dengan sebutan @ tidak bisa diedit. Kirim sebagai pesan baru.", "Messages with an @ mention cannot be edited. Send it as a new message.")),
        ("edit_context_unsupported", tr!("Pesan berisi kutipan tidak bisa diedit.", "Messages with a quote cannot be edited.")),
        ("edit_commands_unsupported", tr!("Perintah tidak bisa diedit. Kirim sebagai pesan baru.", "Commands cannot be edited. Send it as a new message.")),
        ("edit_attachments_unavailable", tr!("Lampiran pesan ini sudah tidak tersedia, jadi pesannya tidak bisa diedit.", "This message's attachment is no longer available, so it cannot be edited.")),
        ("edit_plain_text_only", tr!("Hanya pesan teks yang bisa diedit.", "Only text messages can be edited.")),
        ("edit_source_changed", tr!("Isi topik sudah berubah. Buka ulang topiknya, lalu edit lagi.", "The topic has changed. Reopen it, then edit again.")),
        ("edit_text_too_large", tr!("Teksnya terlalu panjang.", "The text is too long.")),
        ("edit_request_conflict", tr!("Suntingan sebelumnya masih diproses. Coba lagi sebentar lagi.", "The previous edit is still being handled. Try again shortly.")),
        ("edit_session_busy", tr!("Agent masih bekerja di topik ini. Tunggu selesai atau hentikan dulu.", "The agent is still working in this topic. Wait for it to finish or stop it first.")),
    ];
    known
        .iter()
        .find(|(code, _)| err.contains(code))
        .map_or_else(|| trf!("Gateway menolak suntingan: {err}", "The gateway rejected the edit: {err}"), |(_, text)| text.to_string())
}

fn move_error(err: &str) -> String {
    if err.contains("automation_chat_busy") {
        tr!("Ada jadwal yang sedang berjalan. Coba lagi setelah selesai.", "A schedule is running. Try again when it finishes.").into()
    } else if err.contains("automation_chat_unavailable") {
        tr!("Percakapan itu sedang tidak bisa dipakai. Pilih yang lain.", "That conversation is not available. Choose another.").into()
    } else if err.contains("automation_chat_conflict") {
        tr!("Jadwalnya baru saja berubah. Tutup dialog ini, lalu buka lagi.", "The schedule just changed. Close this dialog, then open it again.").into()
    } else if err.contains("automation_chat_empty") {
        tr!("Jadwal ini tidak punya perintah. Isi dulu lewat Edit.", "This schedule has no instructions. Add them with Edit first.").into()
    } else {
        format!("{:#}", refused(err))
    }
}

/// Sebab gagal memuat, sebagai lanjutan kalimat "... gagal dimuat: ". Galat
/// aslinya memuat alamat lengkap, yang tidak berguna bagi pembacanya.
fn http_error(status: Option<u16>, silent: bool) -> String {
    match status {
        Some(code @ (401 | 403)) => trf!("gateway menolak aksesnya ({code})", "the gateway denied access ({code})"),
        Some(404) => tr!("tidak ditemukan di gateway (404)", "not found on the gateway (404)").to_string(),
        Some(code) => trf!("gateway sedang bermasalah ({code})", "the gateway had a problem ({code})"),
        None if silent => tr!("gateway tidak menjawab", "the gateway did not answer").to_string(),
        None => tr!("jawaban gateway terputus atau tidak bisa dibaca", "the gateway's answer was cut off or unreadable").to_string(),
    }
}

fn refused(err: &str) -> anyhow::Error {
    if err.contains("(status 404)") {
        anyhow!(tr!("Jadwal ini sudah tidak ada. Daftarnya sudah diperbarui.", "This schedule no longer exists. The list has been refreshed."))
    } else if err.contains("automation is disabled") {
        anyhow!(tr!("Jadwal ini sedang dijeda. Aktifkan dulu untuk menjalankannya.", "This schedule is paused. Turn it on to run it."))
    } else if err.contains("cron schedule") {
        anyhow!(tr!("Pola waktunya tidak dikenali gateway. Periksa lagi lima bagiannya.", "The gateway does not recognise that time pattern. Check its five parts again."))
    } else if err.contains("in the future") {
        anyhow!(tr!("Waktunya sudah lewat.", "That time has already passed."))
    } else if err.contains("no linked chat") {
        anyhow!(tr!("Jadwal ini tidak punya topik tujuan, jadi tidak bisa dijalankan dari sini.", "This schedule has no linked topic, so it cannot be run from here."))
    } else {
        anyhow!(trf!("Gateway menolak perubahan jadwal: {err}", "The gateway rejected the schedule change: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_topics_message_never_goes_to_a_reopened_one() {
        let draft = |text: &str| Draft { text: text.into(), refs: Default::default(), files: vec![], quotes: vec![], shell: false, options: None };
        let mut waiting = Waiting::default();
        waiting.asked.insert("lama".into());
        waiting.new.push_back((Value::Null, draft("satu"), Ticket::default()));
        waiting.new.push_back((Value::Null, draft("dua"), Ticket::default()));
        assert!(waiting.claim("lama").is_none());
        assert_eq!(waiting.claim("baru-1").unwrap().1.text, "satu");
        assert_eq!(waiting.claim("baru-2").unwrap().1.text, "dua");
    }

    #[test]
    fn an_unopened_topics_message_comes_back_when_the_link_ends() {
        let (ui, mut events) = unbounded_channel();
        let mut waiting = Waiting::new(ui);
        let draft = Draft { text: "satu".into(), refs: Default::default(), files: vec![], quotes: vec![], shell: false, options: None };
        waiting.new.push_back((Value::Null, draft, Ticket { id: 7, temporary: false }));
        drop(waiting);
        let Ok(UiEvent::SendFailed { to: Target::New(ticket), draft, .. }) = events.try_recv() else { panic!() };
        assert_eq!((ticket.id, draft.text.as_str()), (7, "satu"));
    }

    #[test]
    fn load_errors_name_the_cause_not_the_address() {
        assert_eq!(http_error(Some(503), false), "gateway sedang bermasalah (503)");
        assert!(http_error(Some(401), false).contains("menolak"));
        assert!(http_error(Some(404), false).contains("(404)"));
        assert_eq!(http_error(None, true), "gateway tidak menjawab");
    }

    #[test]
    fn release_states_are_told_apart() {
        let state = |s: &str| serde_json::json!({"releaseStatus":{"state":s,"currentVersion":"0.5.1"},"updateAvailable":{"latestVersion":"0.6.0"}});
        assert_eq!(release_from(&state("available")).unwrap(), ("0.5.1".into(), Some("0.6.0".into())));
        assert_eq!(release_from(&state("ahead")).unwrap(), ("0.5.1".into(), None));
        assert!(release_from(&state("unavailable")).is_err());
    }

    #[test]
    fn model_list_comes_from_the_gateway() {
        let models = models_from(&serde_json::json!({
            "agent": {"model": "a/b", "model_preset": "cepat"},
            "model_presets": [{"name": "cepat", "model": "a/b", "context_window_tokens": 9,
                "model_options": {"reasoning_effort": {"values": ["low"]}}}, {"name": "teliti", "model": "c/d"}]
        }));
        assert_eq!(models.current, "cepat");
        assert_eq!(models.presets.len(), 2);
        assert_eq!(models.efforts[0], ("cepat".to_string(), vec!["low".to_string()]));
        assert_eq!(models.windows, vec![("cepat".to_string(), 9)]);
    }

    #[test]
    fn context_files_come_from_the_last_request() {
        let node = |name: &str, state: &str, tokens: i64| serde_json::json!({"path":name,"name":name,"state":state,"tokens":tokens});
        let files = context_files(&serde_json::json!({"events": [
            {"event":"model_request","context_graph":{"nodes":[node("lama","loaded",9)],"edges":[]}},
            {"event":"model_request","context_graph":{"nodes":[node("c","discovered",0),node("a","loaded",5),node("b","loaded",70)],"edges":[]}},
            {"event":"turn_end"}
        ]}));
        assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["b", "a", "c"]);
        assert!(context_files(&serde_json::json!({})).is_empty());
        assert!(preview_error("file not found (status 404)").starts_with("Berkasnya tidak ditemukan"));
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
