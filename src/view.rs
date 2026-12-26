//! Jendela utama: sidebar topik, transkrip, dan kotak pesan.

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    input::{Enter, Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp, Textarea, TextareaState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
    message_scroller::{MessageScroller, MessageScrollerState},
    spinner::Spinner,
    tooltip::Tooltip,
    text::{TextView, TextViewState, TextViewStyle},
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, TitleBar,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tokio::sync::mpsc::UnboundedSender;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::activity::diff_lines;
use crate::attach::{self, Attachment, Source};
use crate::find::Found;
use crate::history::SessionSummary;
use crate::look;
use crate::session_ops::OwnedJob;
use crate::menus::{self, MenuData, MenuItem, MenuKind};
use crate::quote;
use crate::protocol::{Goal, InboundEvent, Media, Recovery, WorkspaceScope};
use crate::transcript::{Block, Change, Step, StepState, Steps, Transcript};
use crate::worker::{Target, Ticket, self, Cmd, Draft, Models, UiEvent};
use crate::workspace::Choice;
use crate::{FocusComposer, NewTopic, NextQuestion, PrevQuestion, SearchTopics, ToggleSidebar};

mod aside;
mod bulk;
mod calendar;
mod drafts;
mod extras;
mod folder;
mod host;
mod library;
mod linked;
mod moving;
mod panels;
mod replies;
mod shelf;
mod status;
mod strips;
mod viewer;
use host::{Release, Servers, Voice};
use strips::Temporary;
use panels::{JobsPage, Tasks};

enum Link {
    Connecting,
    Online,
    Offline(String),
}

enum SideRow {
    /// Nama kelompok, dan path-nya kalau itu sebuah proyek.
    Header(SharedString, Option<String>),
    Topic(usize),
}

/// Satu baris hasil pencarian.
#[derive(Clone)]
enum Hit {
    Topic(usize),
    Message(usize, Found),
}

/// Dialog di atas jendela.
enum Dialog {
    Rename { key: String, input: Entity<InputState> },
    RenameProject { path: String, input: Entity<InputState> },
    Questions { input: Entity<InputState> },
    MoveJob(moving::MoveJob),
    /// `jobs` terisi kalau gateway menahan penghapusan karena jadwal.
    Delete { key: String, title: SharedString, jobs: Vec<OwnedJob> },
    /// Kunci dan judulnya; `skipped` percakapan yang tidak bisa dihapus.
    DeleteMany { topics: Vec<(String, SharedString)>, skipped: usize },
    DeleteJob { id: String, name: SharedString },
    /// Memberi orang ini akses ke nanobot.
    Pair { code: String, who: SharedString, channel: SharedString },
    EditJob(extras::JobForm),
    /// `off` mematikan, selain itu memulai ulang.
    Host { off: bool },
    Release(Release),
    Servers(Servers),
    Folder(folder::Folders),
}

pub struct Shell {
    /// Terisi kalau ini panel kedua, bukan jendela utamanya.
    owner: Option<WeakEntity<Shell>>,
    /// Panel di samping panel utama, dari kiri ke kanan.
    panes: Vec<Entity<Shell>>,
    /// Bagian lebar jendela untuk satu panel.
    share: f32,
    cards: HashMap<String, Option<linked::Web>>,
    /// Alamat di tiap jawaban, dengan panjang teks saat dihitung.
    linked: HashMap<usize, (usize, Vec<String>)>,
    hid_sidebar: bool,
    /// Kelompok panel yang dibuat di WebUI, berisi kunci topik.
    groups: Vec<Vec<String>>,
    /// Nama proyek pengganti, menurut `session_ops::project_key`.
    project_names: HashMap<String, String>,
    /// Lebar panel utama dibanding seluruhnya.
    ratio: f32,
    viewer: Option<viewer::Viewer>,
    job_filter: Entity<InputState>,
    voice: Voice,
    tx: UnboundedSender<Cmd>,
    link: Link,
    sessions: Vec<SessionSummary>,
    pinned: Vec<String>,
    rows: Vec<SideRow>,
    sidebar: bool,

    current: Option<String>,
    temporary: Temporary,
    goal: Option<Goal>,
    goal_open: bool,
    recovery: Option<Recovery>,
    status: status::Status,
    /// Topik yang mendapat balasan selagi tidak dibuka.
    fresh: std::collections::HashSet<String>,
    aside: Option<aside::Aside>,
    /// Kunci topik yang dicentang; `None` berarti tidak sedang memilih.
    chosen: Option<Vec<String>>,
    /// Topik baru sudah dikirim tetapi gateway belum memberi nomor.
    opening: bool,
    /// Nomor permintaan topik baru milik layar ini.
    ticket: u64,
    loading: bool,
    load_error: Option<String>,
    /// Kursor pesan yang lebih lama, dan apakah sedang dimuat.
    older: Option<String>,
    loading_older: bool,
    working: bool,
    /// Topik dibuka saat agent sedang bekerja: event bisa terlewat atau dobel,
    /// jadi riwayatnya dimuat ulang saat giliran itu selesai.
    joined_midway: bool,
    /// Riwayat sedang diminta. Pesan yang dikirim sebelum riwayat itu datang
    /// akan tertimpa di layar, jadi menunggu di antrean dulu.
    reloading: bool,
    transcript: Transcript,
    texts: Vec<Option<Entity<TextViewState>>>,
    scroller: Entity<MessageScrollerState>,

    composer: Entity<TextareaState>,
    menu_data: MenuData,
    menu: Vec<MenuItem>,
    menu_ix: usize,
    models: Models,
    projects: Vec<Choice>,
    /// Proyek dan akses untuk topik yang belum dikirim.
    draft_scope: WorkspaceScope,
    draft_changed: bool,
    /// Berkas yang akan ikut pesan berikutnya.
    files: Vec<Attachment>,
    /// Topik tempat rekaman terakhir dibuat.
    voice_for: Option<String>,
    quotes: Vec<quote::Quote>,
    quotes_scroll: ScrollHandle,
    /// Teks yang sedang dipilih di blok jawaban ini, saat kursor masuk ke tombolnya.
    picked: Option<(usize, String)>,
    queues: HashMap<String, extras::Queue>,
    thread: Option<extras::Thread>,
    /// Dialog berkas sedang terbuka; klik kedua tidak membuka dialog lain.
    choosing: bool,
    /// Penghitung lampiran terkirim, untuk alamat sementara.
    sent: usize,
    /// Tingkat berpikir yang baru dipilih di topik ini dan belum tercatat di
    /// daftar topik. `Some(None)` berarti kembali ke bawaan.
    effort: Option<Option<String>>,
    /// Gambar kecil menurut alamatnya; `None` berarti sedang atau gagal dimuat.
    thumbs: HashMap<String, Option<Arc<Image>>>,
    /// Blok yang dituju hasil pencarian.
    marked: Option<usize>,

    /// Kata yang hasilnya ada di `found`, dan galatnya kalau gagal.
    found: Vec<Found>,
    found_for: String,
    found_error: bool,
    _find: Option<Task<()>>,
    search: Option<Entity<InputState>>,
    search_ix: usize,
    error: Option<String>,
    /// Topik yang diarsipkan, dan apakah daftarnya sedang dibuka.
    shelf: Vec<SessionSummary>,
    shelf_open: bool,
    library: Option<library::Library>,
    editing: Option<shelf::Editing>,
    /// Topik yang gilirannya dimulai dari sini dan belum selesai.
    awaiting: std::collections::HashSet<String>,
    /// Perintah dikirim saat agent diam; balasannya sekaligus akhirnya.
    command: bool,
    /// Kunci topik yang baru diarsipkan dan kalimatnya, untuk diurungkan.
    archived: Option<(Vec<String>, SharedString)>,
    jobs: JobsPage,
    tasks: Tasks,
    dialog: Option<Dialog>,
    dialog_focus: FocusHandle,
    _subs: Vec<Subscription>,
    _dialog_sub: Option<Subscription>,
    _search_sub: Option<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(None, window, cx)
    }

    fn build(owner: Option<WeakEntity<Shell>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = worker::spawn();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(first) = rx.recv().await {
                // Token datang beruntun; satu gambar ulang cukup untuk semuanya.
                let mut batch = vec![first];
                while batch.len() < 256 {
                    match rx.try_recv() {
                        Ok(event) => batch.push(event),
                        Err(_) => break,
                    }
                }
                let alive = this.update_in(cx, |this, window, cx| {
                    for event in batch {
                        this.on_event(event, window, cx);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            for count in 1u64.. {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                if this.update(cx, |this, cx| this.tick(count, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(true)
                .placeholder(tr!("Tulis pesan", "Write a message"))
        });
        composer.update(cx, |state, cx| state.focus(window, cx));
        let (shell, handle) = (cx.weak_entity(), window.window_handle());
        // Hanya satu penerima untuk seluruh aplikasi, jadi milik jendela utama.
        if owner.is_none() {
            cx.on_system_notification_response(move |response, cx| {
                let shell = shell.clone();
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = shell.update(cx, |this, cx| this.on_notification(&response.tag, window, cx));
                });
            });
        }
        let job_filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("Saring jadwal", "Filter schedules")));
        let subs = vec![
            cx.subscribe(&job_filter, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&composer, window, Self::on_composer),
            // Diagram selesai digambar: tinggi barisnya berubah.
            cx.observe_global::<crate::diagram::Diagrams>(|this, cx| {
                this.scroller.update(cx, |s, cx| {
                    let at_end = s.is_following_tail();
                    s.remeasure(cx);
                    if at_end {
                        s.scroll_to_end(cx);
                    }
                });
                cx.notify();
            }),
            cx.observe_window_appearance(window, |_, window, cx| look::apply(Some(window), cx)),
            cx.observe_global_in::<crate::prefs::Prefs>(window, |this, window, cx| {
                this.composer.update(cx, |s, cx| s.set_placeholder(tr!("Tulis pesan", "Write a message"), window, cx));
                this.rebuild_rows(cx);
                this.scroller.update(cx, |s, cx| s.remeasure(cx));
                cx.notify();
            }),
        ];
        Self {
            owner,
            panes: Vec::new(),
            share: 1.,
            cards: HashMap::new(),
            linked: HashMap::new(),
            hid_sidebar: false,
            groups: Vec::new(),
            project_names: HashMap::new(),
            ratio: 0.5,
            viewer: None,
            job_filter,
            voice: Voice::Off,
            tx,
            link: Link::Connecting,
            sessions: Vec::new(),
            pinned: Vec::new(),
            rows: Vec::new(),
            sidebar: true,
            current: None,
            opening: false,
            ticket: 0,
            loading: false,
            load_error: None,
            older: None,
            loading_older: false,
            working: false,
            joined_midway: false,
            reloading: false,
            transcript: Transcript::default(),
            texts: Vec::new(),
            scroller: cx.new(|cx| MessageScrollerState::new(0, cx)),
            composer,
            menu_data: MenuData::default(),
            menu: Vec::new(),
            menu_ix: 0,
            models: Models::default(),
            projects: Vec::new(),
            draft_scope: WorkspaceScope::default(),
            draft_changed: false,
            files: test_files(),
            voice_for: None,
            quotes: Vec::new(),
            quotes_scroll: ScrollHandle::new(),
            picked: None,
            queues: HashMap::new(),
            thread: None,
            choosing: false,
            sent: 0,
            effort: None,
            thumbs: HashMap::new(),
            marked: None,
            found: Vec::new(),
            found_for: String::new(),
            found_error: false,
            _find: None,
            search: None,
            search_ix: 0,
            error: None,
            shelf: Vec::new(),
            shelf_open: false,
            library: None,
            editing: None,
            awaiting: Default::default(),
            command: false,
            archived: None,
            temporary: Temporary::Off,
            goal: None,
            goal_open: false,
            recovery: None,
            status: Default::default(),
            fresh: Default::default(),
            aside: None,
            chosen: None,
            jobs: JobsPage::default(),
            tasks: Tasks::default(),
            dialog: None,
            dialog_focus: cx.focus_handle(),
            _dialog_sub: None,
            _subs: subs,
            _search_sub: None,
        }
    }

    fn cmd(&mut self, cmd: Cmd) {
        if self.tx.send(cmd).is_err() {
            self.error = Some(tr!("Proses jaringan berhenti. Tutup lalu buka lagi aplikasinya.", "The network process stopped. Close and reopen the app.").into());
        }
    }

    // ------------------------------------------------------------ event

    fn on_event(&mut self, event: UiEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            UiEvent::Connected => {
                self.link = Link::Online;
                self.joined_midway = false;
                if self.error.as_deref() == Some(offline()) {
                    self.error = None;
                }
                self.opening = false;
                if self.temporary == Temporary::Over {
                    // Tidak ada yang bisa dibuka ulang.
                } else if let Some(chat) = self.current.clone() {
                    self.reloading = true;
                    self.cmd(Cmd::Open(chat));
                } else if let (None, Ok(chat)) = (&self.owner, std::env::var("NANOBOT_GUI_OPEN")) {
                    self.open(chat, window, cx);
                }
            }
            UiEvent::Disconnected(reason) => {
                self.link = Link::Offline(reason);
                if matches!(self.voice, Voice::Reading(_)) {
                    self.voice = Voice::Off;
                    self.error = Some(tr!("Sambungan terputus sebelum suaranya selesai diubah. Rekam lagi setelah tersambung.", "The connection dropped before your speech was transcribed. Record again once connected.").into());
                }
                if self.temporary == Temporary::Live {
                    self.temporary = Temporary::Over;
                }
                self.status = Default::default();
                self.reloading = false;
                self.opening = false;
                self.working = false;
                self.transcript.settle();
                self.sync(0, cx);
            }
            UiEvent::Sessions { list, archived, pinned, groups, projects } => {
                self.project_names = projects;
                self.groups = groups;
                self.sessions = list;
                self.shelf = archived;
                self.pinned = pinned;
                self.prune_chosen();
                self.rebuild_rows(cx);
            }
            // Topiknya sudah ditinggalkan sebelum sempat dibuat; biarkan jalan di belakang.
            UiEvent::Opened { chat_id, ticket } if ticket.id != self.ticket => {
                if ticket.temporary {
                    self.cmd(Cmd::Discard(chat_id));
                } else {
                    self.awaiting.insert(chat_id);
                }
            }
            UiEvent::Opened { chat_id, ticket } => {
                self.temporary = if ticket.temporary { Temporary::Live } else { Temporary::Off };
                self.awaiting.insert(chat_id.clone());
                self.current = Some(chat_id);
                self.opening = false;
                self.working = true;
            }
            UiEvent::History { chat_id, page } => {
                if self.current.as_deref() == Some(chat_id.as_str()) {
                    self.loading = false;
                    self.reloading = false;
                    self.working = page.active;
                    self.joined_midway = page.active;
                    self.older = page.older;
                    self.loading_older = false;
                    self.transcript = self.history(&page.events, page.active);
                    self.reset(cx);
                    self.marked = page.focus.map(|at| {
                        // Blok yang terbentuk sampai event itu; langkah pendek
                        // bisa terlipat sesudahnya, jadi dibatasi.
                        let blocks = self.history(&page.events[..=at], true).blocks.len();
                        blocks.saturating_sub(1).min(self.texts.len().saturating_sub(1))
                    });
                    if let Some(at) = self.marked.filter(|_| !self.texts.is_empty()) {
                        self.scroller.update(cx, |s, cx| {
                            s.scroll_to_item(at, cx);
                        });
                    }
                    // Akhir gilirannya bisa terlewat saat sambungan putus.
                    if !page.active {
                        self.flush(&chat_id, cx);
                    }
                }
            }
            UiEvent::Older { chat_id, before, page } => {
                // Topik sudah diganti atau dimuat ulang: halaman ini tidak cocok lagi.
                if self.current.as_deref() == Some(chat_id.as_str()) && self.older.as_deref() == Some(before.as_str()) {
                    self.loading_older = false;
                    if let Some(page) = page {
                        self.older = page.older;
                        let older = self.history(&page.events, false);
                        let added = self.transcript.prepend(older);
                        self.marked = self.marked.map(|at| at + added);
                        let texts: Vec<_> = (0..added).map(|i| self.text_state(i, cx)).collect();
                        self.texts.splice(0..0, texts);
                        self.scroller.update(cx, |s, cx| {
                            s.prepend(added, cx);
                        });
                    }
                    if !self.texts.is_empty() {
                        self.remeasure(0, cx);
                    }
                }
            }
            UiEvent::Deleted(key) => {
                if self.session().is_some_and(|s| s.key == key) {
                    self.new_topic(&NewTopic, window, cx);
                }
                self.sessions.retain(|s| s.key != key);
                self.shelf.retain(|s| s.key != key);
                self.close_deleted(std::slice::from_ref(&key), window, cx);
                self.rebuild_rows(cx);
            }
            UiEvent::DeletedMany { done, scheduled, failed } => {
                self.close_deleted(&done, window, cx);
                self.on_deleted_many(done, scheduled, failed, window, cx);
            }
            UiEvent::Preview { path, result } => self.on_preview(&path, result, cx),
            UiEvent::ContextFiles { chat_id, result } => self.on_context(&chat_id, result),
            UiEvent::DeleteBlocked { key, jobs } => {
                let title = self.by_key(&key).map(|s| one_line(&s.title)).unwrap_or_default();
                self.dialog = Some(Dialog::Delete { key, title, jobs });
                self.dialog_focus.focus(window, cx);
            }
            UiEvent::Forked(chat_id) => self.open(chat_id, window, cx),
            UiEvent::HistoryFailed { chat_id, message } => {
                if self.current.as_deref() == Some(chat_id.as_str()) {
                    self.loading = false;
                    self.load_error = Some(message);
                    self.reloading = false;
                    if !self.working {
                        self.flush(&chat_id, cx);
                    }
                }
            }
            UiEvent::Inbound(InboundEvent::TranscriptionResult { request_id, text }) => {
                self.on_transcribed(&request_id, Ok(&text), window, cx);
            }
            UiEvent::Inbound(InboundEvent::TranscriptionError { request_id, detail }) => {
                self.on_transcribed(&request_id, Err(&detail), window, cx);
            }
            UiEvent::Release(result) => {
                if let Some(Dialog::Release(shown)) = &mut self.dialog {
                    *shown = match result {
                        Ok((now, None)) => Release::Current(now),
                        Ok((now, Some(next))) => Release::New { now, next },
                        Err(why) => Release::Unknown(why),
                    };
                }
            }
            UiEvent::Servers(result) => self.on_servers(result),
            UiEvent::JoinFailed(message) => self.on_join_failed(&message),
            UiEvent::Switched => self.on_switched(window, cx),
            UiEvent::Places(places) => self.on_places(places),
            UiEvent::Listing { asked, result } => self.on_listing(&asked, result, window, cx),
            UiEvent::Folder(result) => self.on_folder(result, window, cx),
            UiEvent::Inbound(event) => {
                let ended = match &event {
                    InboundEvent::TurnEnd { chat_id, outcome, .. } => Some((chat_id.clone(), outcome.clone())),
                    _ => None,
                };
                let answered = match &event {
                    InboundEvent::Message { chat_id, side_channel: true, kind: None, .. } => Some(chat_id.clone()),
                    _ => None,
                };
                self.on_inbound(event, cx);
                if let Some(chat_id) = answered.filter(|c| self.command && self.current.as_ref() == Some(c)) {
                    self.command = false;
                    self.working = false;
                    self.awaiting.remove(&chat_id);
                    self.flush(&chat_id, cx);
                }
                if let Some((chat_id, outcome)) = ended {
                    self.notify_turn(&chat_id, outcome.as_deref(), window, cx);
                    self.turn_over(&chat_id, outcome.as_deref(), cx);
                }
            }
            UiEvent::EditFailed { chat_id, source, text, message } => {
                self.edit_failed(chat_id, source, text, message, window, cx);
            },
            UiEvent::Menus(data) => self.menu_data = data,
            UiEvent::Models(models) => self.models = models,
            UiEvent::Projects { choices, path, access } => {
                self.projects = choices;
                if !self.draft_changed {
                    self.draft_scope = WorkspaceScope { project_path: path, access_mode: access, project_name: String::new() };
                }
            }
            // Obrolan sementara yang sudah ditinggalkan tidak meninggalkan apa pun.
            UiEvent::SendFailed { to: Target::New(ticket), .. } if ticket.temporary && ticket.id != self.ticket => {}
            UiEvent::SendFailed { to, draft, message } => {
                self.error = Some(message);
                let (chat_id, here) = match to {
                    Target::Chat(chat) => {
                        let here = self.current.as_ref() == Some(&chat);
                        (Some(chat), here)
                    }
                    Target::New(ticket) => {
                        let ours = ticket.id == self.ticket;
                        if ours {
                            self.opening = false;
                        }
                        // Halaman topik baru yang sedang kosong boleh menerimanya langsung.
                        (None, ours || (self.current.is_none() && !self.opening && !self.is_temporary()))
                    }
                };
                if here {
                    self.working = false;
                    if matches!(self.transcript.blocks.last(), Some(Block::User { text, .. }) if *text == draft.content()) {
                        self.transcript.blocks.pop();
                        self.transcript.settle();
                        self.sync(self.transcript.blocks.len(), cx);
                    }
                }
                let busy = !self.composer.read(cx).value().trim().is_empty() || !self.files.is_empty();
                match chat_id {
                    // Yang sudah ditulis sementara itu tidak boleh tertimpa.
                    Some(chat) if busy || !here => {
                        let queue = self.queues.entry(chat).or_default();
                        queue.items.insert(0, draft);
                        queue.held = true;
                    }
                    // Topik baru gagal dibuat, dan layarnya sudah di topik lain.
                    None if !here => self.leave_draft(None, drafts::Kept { text: draft.text, files: draft.files, quotes: draft.quotes }, cx),
                    // Topik baru gagal dibuat: gabungkan dengan yang baru ditulis.
                    _ if busy => {
                        let mut draft = draft;
                        let written = self.composer.read(cx).value().to_string();
                        draft.text = [draft.text, written].into_iter().filter(|t| !t.trim().is_empty()).collect::<Vec<_>>().join("\n\n");
                        draft.files.append(&mut self.files);
                        self.put_back(draft, window, cx);
                    }
                    _ => self.put_back(draft, window, cx),
                }
            }
            UiEvent::JobSaved { id, result } => self.job_saved(&id, result, window, cx),
            UiEvent::TaskThread { task_id, result } => self.on_thread(&task_id, result, cx),
            UiEvent::Found { query, result } => {
                if query == self.query(cx) {
                    self.found_error = result.is_err();
                    self.found = result.unwrap_or_default();
                    self.found_for = query;
                }
            }
            UiEvent::Thumb { url, png } => {
                let image = png.map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
                if image.is_some() {
                    self.thumbs.insert(url, image);
                    // Tinggi barisnya berubah.
                    self.scroller.update(cx, |s, cx| s.remeasure(cx));
                }
            }
            UiEvent::Picture { url, png } => self.on_picture(&url, png, cx),
            UiEvent::JobPlaces { id, result } => self.on_job_places(&id, result),
            UiEvent::FileReady(path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if attach::opens_safely(&name) {
                    cx.open_with_system(&path);
                } else {
                    cx.reveal_path(&path);
                }
            }
            UiEvent::Jobs(result) => {
                if let Ok(new) = &result {
                    self.notify_failures(new, window, cx);
                }
                self.on_jobs(result);
            },
            UiEvent::Memory(result) => self.on_memory(result),
            UiEvent::Skills(result) => self.on_skills(result),
            UiEvent::Usage(result) => self.on_usage(result),
            UiEvent::Linked(result) => self.on_linked(result),
            UiEvent::LinkAct(result) => self.on_link_act(result),
            UiEvent::Card { url, card } => self.on_card(url, card, cx),
            UiEvent::SkillText { name, result } => self.on_skill_text(&name, result, cx),
            UiEvent::JobResult { id, at, result } => self.on_job_result(id, at, result, cx),
            UiEvent::Tasks { chat_id, tasks } => {
                if self.current.as_ref() == Some(&chat_id) {
                    self.tasks.set(tasks);
                    self.refresh_task_text(cx);
                }
            }
            UiEvent::Error(message) => {
                self.error = Some(message);
                self.archived = None;
                self.opening = false;
            }
        }
    }

    /// Panel kedua tidak boleh terus menampilkan topik yang sudah dihapus.
    fn close_deleted(&mut self, keys: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let gone = |pane: &&Entity<Shell>| pane.read(cx).current.as_ref().is_some_and(|chat| keys.contains(&crate::history::session_key(chat)));
        let ids: Vec<_> = self.panes.iter().filter(gone).map(|p| p.entity_id()).collect();
        for id in ids {
            self.close_pane(id, window, cx);
        }
        drafts::forget(keys, cx);
    }

    fn on_inbound(&mut self, event: InboundEvent, cx: &mut Context<Self>) {
        let chat = match &event {
            InboundEvent::UserMessage { chat_id, .. }
            | InboundEvent::HistoryInvalidated { chat_id }
            | InboundEvent::Delta { chat_id, .. }
            | InboundEvent::ReasoningDelta { chat_id, .. }
            | InboundEvent::ReasoningEnd { chat_id, .. }
            | InboundEvent::StreamEnd { chat_id, .. }
            | InboundEvent::Message { chat_id, .. }
            | InboundEvent::FileEdit { chat_id, .. }
            | InboundEvent::MessageAccepted { chat_id, .. }
            | InboundEvent::SessionUpdated { chat_id, .. }
            | InboundEvent::SubagentTask { chat_id, .. }
            | InboundEvent::Attached { chat_id, .. }
            | InboundEvent::GoalState { chat_id, .. }
            | InboundEvent::RecoveryState { chat_id, .. }
            | InboundEvent::RetryStatus { chat_id, .. }
            | InboundEvent::TurnModelUpdated { chat_id, .. }
            | InboundEvent::GoalStatus { chat_id, .. }
            | InboundEvent::ContextCompaction { chat_id, .. }
            | InboundEvent::TurnEnd { chat_id, .. } => Some(chat_id.as_str()),
            _ => None,
        };
        let running = match &event {
            InboundEvent::GoalStatus { chat_id, status } => Some((chat_id, status == "running")),
            InboundEvent::TurnEnd { chat_id, .. } => Some((chat_id, false)),
            _ => None,
        };
        if let Some((chat_id, on)) = running {
            if let Some(session) = self.sessions.iter_mut().find(|s| s.chat_id == *chat_id && s.running != on) {
                session.running = on;
                self.rebuild_rows(cx);
            }
        }
        // Gateway mengirim event semua chat yang pernah dibuka koneksi ini.
        if let Some(chat) = chat.filter(|c| !c.is_empty() && Some(*c) != self.current.as_deref()) {
            if matches!(&event, InboundEvent::SessionUpdated { scope: Some(scope), .. } if scope == "thread") && !self.beside(chat, cx) {
                self.fresh.insert(chat.to_string());
                self.rebuild_rows(cx);
            }
            return;
        }
        self.status.apply(&event, std::time::Instant::now());
        match &event {
            InboundEvent::MessageAccepted { .. } => self.working = true,
            InboundEvent::HistoryInvalidated { .. } => {
                if let Some(chat) = self.current.clone() {
                    self.loading = true;
                    self.reloading = true;
                    self.cmd(Cmd::Open(chat));
                }
            }
            InboundEvent::SubagentTask { task, .. } => {
                let shown = self.tasks.selected.as_ref() == Some(&task.task_id);
                self.tasks.put(task.clone());
                if shown {
                    self.refresh_task_text(cx);
                }
            }
            InboundEvent::Attached { recovery_state: Some(state), .. } | InboundEvent::RecoveryState { state, .. } => {
                self.set_recovery(state.clone());
            }
            InboundEvent::GoalState { goal_state, .. } => self.goal = Some(goal_state.clone()).filter(Goal::shown),
            InboundEvent::TurnEnd { goal_state, .. } => {
                self.working = false;
                if let Some(goal) = goal_state {
                    self.goal = Some(goal.clone()).filter(Goal::shown);
                }
                self.refresh_context();
                if std::mem::take(&mut self.joined_midway) {
                    if let Some(chat) = self.current.clone() {
                        self.reloading = true;
                    self.cmd(Cmd::Open(chat));
                    }
                }
            }
            InboundEvent::Error { detail, reason } => {
                if detail.as_deref().is_some_and(|d| d == "attachment_rejected" || d.starts_with("temporary_chat_")) {
                    self.working = false;
                }
                self.error = Some(gateway_error(detail.as_deref(), reason.as_deref()));
                self.opening = false;
            }
            // Percakapan aplikasi chat tidak dialirkan ke sini; isinya dibaca
            // lagi setelah gateway menyimpannya.
            InboundEvent::SessionUpdated { scope: Some(scope), .. }
                if scope == "thread" && !self.working && self.session().is_some_and(|s| s.channel.is_some()) =>
            {
                if let Some(chat) = self.current.clone() {
                    self.reloading = true;
                    self.cmd(Cmd::Open(chat));
                }
            }
            InboundEvent::SessionUpdated { workspace_scope: Some(scope), .. } => {
                if let Some(session) = self.sessions.iter_mut().find(|s| Some(&s.chat_id) == self.current.as_ref()) {
                    session.workspace_scope = Some(scope.clone());
                }
            }
            _ => {}
        }
        // Selama riwayat dimuat, event yang sama akan datang lewat riwayat.
        if self.loading {
            return;
        }
        match self.transcript.apply(&event) {
            Change::None => {}
            Change::Append(text) => match self.texts.last() {
                Some(Some(state)) => state.update(cx, |state, cx| state.push_str(&text, cx)),
                _ => self.sync(self.transcript.blocks.len().saturating_sub(1), cx),
            },
            Change::From(first) => self.sync(first, cx),
        }
    }

    // ------------------------------------------------------- transkrip

    fn history(&self, events: &[InboundEvent], active: bool) -> Transcript {
        if self.current.as_deref().is_some_and(|c| c.starts_with("channel.")) {
            Transcript::from_channel(events, active)
        } else {
            Transcript::from_events(events, active)
        }
    }

    fn text_state(&self, index: usize, cx: &mut Context<Self>) -> Option<Entity<TextViewState>> {
        match &self.transcript.blocks[index] {
            Block::Answer { text, .. } => Some(cx.new(|cx| TextViewState::markdown(text, cx).selectable(true))),
            _ => None,
        }
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.texts = (0..self.transcript.blocks.len()).map(|i| self.text_state(i, cx)).collect();
        let count = self.texts.len();
        self.scroller.update(cx, |s, cx| s.reset(count, cx));
    }

    /// Selaraskan tampilan mulai blok `first`.
    fn sync(&mut self, first: usize, cx: &mut Context<Self>) {
        let old = self.texts.len();
        let new = self.transcript.blocks.len();
        let first = first.min(old).min(new);
        for index in first..new.min(old) {
            // Teks yang sudah tampil diperbarui di tempat supaya tidak berkedip.
            match (&self.transcript.blocks[index], &self.texts[index]) {
                (Block::Answer { text, .. }, Some(state)) => {
                    let text = text.clone();
                    state.update(cx, |state, cx| state.set_text(&text, cx));
                }
                (Block::Answer { .. }, None) => self.texts[index] = self.text_state(index, cx),
                _ => self.texts[index] = None,
            }
        }
        self.texts.truncate(new);
        for index in old..new {
            let state = self.text_state(index, cx);
            self.texts.push(state);
        }
        self.scroller.update(cx, |s, cx| {
            s.splice(first..old, new - first, cx);
        });
    }

    fn open(&mut self, chat_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.close_search(window, cx);
        self.jobs.open = false;
        self.shelf_open = false;
        self.library = None;
        self.thread = None;
        if self.current.as_deref() != Some(chat_id.as_str()) {
            self.stash(window, cx);
            self.leave_chat();
            self.tasks = Tasks { open: self.tasks.open, ..Tasks::default() };
            self.arrive(Some(chat_id.clone()), cx);
            self.unstash(window, cx);
            self.effort = None;
            self.marked = None;
            self.drop_thumbs(window, cx);
            self.older = None;
            self.loading_older = false;
            self.transcript = Transcript::default();
            self.reset(cx);
            self.working = false;
            self.loading = true;
            self.load_error = None;
            self.error = None;
            self.reloading = true;
            self.cmd(Cmd::Open(chat_id));
        }
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Buka topik tepat di pesan hasil pencarian.
    fn open_at(&mut self, chat_id: String, message_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.close_search(window, cx);
        if self.current.as_deref() != Some(chat_id.as_str()) {
            self.effort = None;
            self.working = false;
            self.tasks = Tasks { open: self.tasks.open, ..Tasks::default() };
        }
        self.jobs.open = false;
        self.shelf_open = false;
        self.library = None;
        self.stash(window, cx);
        self.leave_chat();
        self.thread = None;
        self.arrive(Some(chat_id.clone()), cx);
        self.unstash(window, cx);
        self.marked = None;
        self.drop_thumbs(window, cx);
        self.older = None;
        self.loading_older = false;
        self.transcript = Transcript::default();
        self.reset(cx);
        self.loading = true;
        self.load_error = None;
        self.error = None;
        self.reloading = true;
        self.cmd(Cmd::OpenAt { chat_id, message_id });
        cx.notify();
    }

    fn pick(&mut self, hit: Hit, window: &mut Window, cx: &mut Context<Self>) {
        match hit {
            Hit::Topic(i) => self.open(self.sessions[i].chat_id.clone(), window, cx),
            Hit::Message(_, found) => self.open_at(found.chat_id, found.message_id, window, cx),
        }
    }

    fn new_topic(&mut self, _: &NewTopic, window: &mut Window, cx: &mut Context<Self>) {
        self.close_search(window, cx);
        self.jobs.open = false;
        self.shelf_open = false;
        self.library = None;
        self.stash(window, cx);
        self.leave_chat();
        self.tasks = Tasks { open: self.tasks.open, ..Tasks::default() };
        self.thread = None;
        self.reloading = false;
        self.arrive(None, cx);
        self.unstash(window, cx);
        self.effort = None;
        self.marked = None;
        self.drop_thumbs(window, cx);
        self.older = None;
        self.loading_older = false;
        self.loading = false;
        self.load_error = None;
        self.working = false;
        self.error = None;
        self.transcript = Transcript::default();
        self.reset(cx);
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    // ---------------------------------------------------------- composer

    fn on_composer(&mut self, _: &Entity<TextareaState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                let text = self.composer.read(cx).value();
                self.menu = match menus::trigger(&text) {
                    Some((kind, query)) if !text.ends_with(char::is_whitespace) => {
                        // Perintah hanya berlaku di awal pesan.
                        if kind == MenuKind::Command && !text.starts_with('/') {
                            Vec::new()
                        } else {
                            menus::filter(self.menu_data.items(kind), &query)
                        }
                    }
                    _ => Vec::new(),
                };
                self.menu_ix = 0;
                cx.notify();
            }
            InputEvent::PressEnter { shift: false, .. } => self.submit(window, cx),
            _ => {}
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if (text.is_empty() && self.files.is_empty()) || self.opening || self.loading {
            return;
        }
        if !matches!(self.link, Link::Online) {
            self.error = Some(offline().into());
            cx.notify();
            return;
        }
        if self.temporary == Temporary::Over {
            // Penjelasannya sudah tampil di atas kotak pesan.
            return;
        }
        if self.editing.is_some() {
            self.submit_edit(text, window, cx);
            return;
        }
        if self.shell_typed(cx) && !self.files.is_empty() {
            self.error = Some(tr!("Perintah shell tidak bisa membawa lampiran. Lepas dulu lampirannya, atau awali pesannya dengan spasi.", "Shell commands cannot carry attachments. Remove them, or start the message with a space.").into());
            cx.notify();
            return;
        }
        self.error = None;
        let Some(draft) = self.take_draft(window, cx) else { return };
        // Perintah seperti /stop memang untuk giliran yang sedang berjalan.
        match self.current.clone().filter(|_| (self.working || self.reloading) && !draft.text.starts_with('/')) {
            Some(chat) => self.enqueue(chat, draft),
            None => self.dispatch(self.current.clone(), draft, cx),
        }
        cx.notify();
    }

    /// Isi kotak akan dijalankan sebagai perintah shell.
    fn shell_typed(&self, cx: &App) -> bool {
        let own = !self.current.as_deref().is_some_and(|c| c.starts_with("channel."));
        own && self.editing.is_none() && extras::is_shell(&self.composer.read(cx).value())
    }

    /// Ambil isi kotak pesan beserta lampiran dan kutipannya.
    fn take_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Draft> {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() && self.files.is_empty() {
            return None;
        }
        let shell = self.shell_typed(cx);
        let refs = menus::references(&text, self.menu_data.items(MenuKind::Mention));
        // Gateway mengganti semua pilihan sekaligus, jadi yang lain ikut dikirim.
        let options = self.effort.clone().map(|effort| {
            let fast = self.session().map(|s| s.model_options.codex_fast_mode.clone()).unwrap_or_default();
            serde_json::json!({ "reasoning_effort": effort, "codex_fast_mode": fast })
        });
        let files = std::mem::take(&mut self.files);
        self.composer.update(cx, |s, cx| s.set_value("", window, cx));
        // Perintah harus berada di awal pesan, jadi balasannya menunggu pesan berikutnya.
        let quotes = if shell || text.starts_with('/') { Vec::new() } else { std::mem::take(&mut self.quotes) };
        Some(Draft { text, refs, files, quotes, shell, options })
    }

    fn dispatch(&mut self, chat_id: Option<String>, draft: Draft, cx: &mut Context<Self>) {
        let here = chat_id == self.current;
        let (text, shell) = (draft.content(), draft.shell);
        let mut media = Vec::new();
        if here {
            for file in &draft.files {
                self.sent += 1;
                // Tempelan tidak punya berkas asal yang bisa dibuka.
                let url = match &file.source {
                    Source::Path(path) => format!("local:{}:{}", self.sent, path.display()),
                    Source::Bytes(_) => format!("local:{}:", self.sent),
                };
                if file.is_image() {
                    self.thumbs.insert(url.clone(), None);
                    self.cmd(Cmd::LocalThumb { url: url.clone(), file: file.clone() });
                }
                let kind = if file.is_image() { "image" } else if file.is_video() { "video" } else { "file" };
                media.push(Media { kind: kind.into(), name: file.name.clone(), url });
            }
        }
        match chat_id {
            Some(chat_id) => {
                self.awaiting.insert(chat_id.clone());
                self.cmd(Cmd::Send { chat_id, draft });
            }
            None => {
                self.opening = true;
                let scope = self.draft_changed.then(|| self.draft_scope.clone());
                self.ticket += 1;
                let ticket = Ticket { id: self.ticket, temporary: self.is_temporary() };
                self.cmd(Cmd::SendNew { draft, scope, ticket });
            }
        }
        if !here {
            return;
        }
        self.command = (text.starts_with('/') || shell) && !self.working;
        self.working = true;
        self.marked = None;
        if let Change::From(first) = self.transcript.push_user(&text, media, None) {
            self.sync(first, cx);
        }
        self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
    }

    // --------------------------------------------------------- lampiran

    fn add_file(&mut self, file: anyhow::Result<Attachment>, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.error = Some(tr!("Lampiran tidak bisa ditambah saat mengedit. Selesaikan atau batalkan suntingannya dulu.", "Attachments cannot be added while editing. Finish or cancel the edit first.").into());
            cx.notify();
            return;
        }
        if let Err(err) = file.and_then(|file| attach::add(&mut self.files, file)) {
            self.error = Some(format!("{err:#}"));
        }
        cx.notify();
    }

    fn add_paths<P: AsRef<Path>>(&mut self, paths: &[P], cx: &mut Context<Self>) {
        for path in paths {
            self.add_file(Attachment::from_path(path.as_ref()), cx);
        }
    }

    fn choose_files(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.choosing, true) {
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        let chat = self.current.clone();
        cx.spawn(async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |this, cx| {
                this.choosing = false;
                match picked {
                // Topiknya sudah diganti selagi dialog terbuka.
                Ok(Ok(Some(paths))) if this.current != chat => {
                    let mut files = Vec::new();
                    for path in &paths {
                        if let Err(err) = Attachment::from_path(path).and_then(|file| attach::add(&mut files, file)) {
                            this.error = Some(format!("{err:#}"));
                        }
                    }
                    this.leave_draft(chat, drafts::Kept { files, ..Default::default() }, cx);
                    cx.notify();
                }
                Ok(Ok(Some(paths))) => this.add_paths(&paths, cx),
                Ok(Err(err)) => {
                    this.error = Some(trf!("Dialog berkas gagal dibuka: {err:#}. Seret berkasnya ke kotak pesan.", "The file dialog could not be opened: {err:#}. Drag the file into the message box."));
                    cx.notify();
                }
                // Dibatalkan pengguna.
                _ => {}
                }
            });
        })
        .detach();
    }

    /// `true` kalau tempelan ini berupa berkas atau gambar.
    fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        // Excel dan Word menaruh gambar di samping teks; teksnya yang dipakai.
        if item.text().is_some_and(|t| !t.trim().is_empty())
            && !item.entries().iter().any(|e| matches!(e, ClipboardEntry::ExternalPaths(_)))
        {
            return false;
        }
        let mut taken = false;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    self.add_file(Attachment::from_image(image.format.mime_type(), image.bytes.clone()), cx);
                    taken = true;
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    self.add_paths(&paths.0, cx);
                    taken = true;
                }
                _ => {}
            }
            if taken {
                break;
            }
        }
        taken
    }

    // ----------------------------------------------------- mode berpikir

    /// Preset yang dipakai topik ini.
    fn preset(&self) -> &str {
        self.session().and_then(|s| s.model_preset.as_deref()).filter(|p| !p.is_empty()).unwrap_or(&self.models.current)
    }

    fn effort(&self) -> Option<String> {
        match &self.effort {
            Some(chosen) => chosen.clone(),
            None => self.session().and_then(|s| s.model_options.reasoning_effort.clone()),
        }
    }

    fn pick_menu(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.menu.get(index).cloned() else { return };
        let text = self.composer.read(cx).value().to_string();
        let start = text.rfind(char::is_whitespace).map(|i| i + text[i..].chars().next().map_or(1, char::len_utf8)).unwrap_or(0);
        let next = format!("{}{} ", &text[..start], item.insert.trim_end());
        self.menu.clear();
        self.composer.update(cx, |s, cx| {
            // `set_value` menaruh kursor di awal; `insert` di akhir sisipan.
            s.set_value("", window, cx);
            s.insert(next, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    fn step_menu(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        if self.menu.is_empty() {
            return false;
        }
        self.menu_ix = (self.menu_ix as isize + delta).rem_euclid(self.menu.len() as isize) as usize;
        cx.stop_propagation();
        cx.notify();
        true
    }

    // ------------------------------------------------------------ cari

    fn open_search(&mut self, _: &SearchTopics, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_some() {
            self.close_search(window, cx);
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("Cari topik atau isi pesan", "Search topics or messages")));
        input.update(cx, |s, cx| s.focus(window, cx));
        self._search_sub = Some(cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                this.search_ix = 0;
                this.find(cx);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if let Some(hit) = this.hits(cx).get(this.search_ix).cloned() {
                    this.pick(hit, window, cx);
                }
            }
            _ => {}
        }));
        self.search = Some(input);
        self.found.clear();
        self.found_for.clear();
        self.found_error = false;
        self.search_ix = 0;
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            self._search_sub = None;
            self._find = None;
            self.composer.update(cx, |s, cx| s.focus(window, cx));
            cx.notify();
        }
    }

    fn query(&self, cx: &App) -> String {
        self.search.as_ref().map(|i| i.read(cx).value().trim().to_string()).unwrap_or_default()
    }

    /// Cari isi pesan setelah ketikan berhenti sebentar.
    fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        if query.chars().count() < 2 {
            self._find = None;
            self.found.clear();
            self.found_for = query;
            self.found_error = false;
            return;
        }
        self._find = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(220)).await;
            let _ = this.update(cx, |this, _| {
                let ids = this.sessions.iter().map(|s| s.chat_id.clone()).collect();
                // Batas gateway 256 huruf.
                this.cmd(Cmd::Find { query: query.chars().take(256).collect(), ids });
            });
        }));
    }

    /// Judul yang memuat semua kata, lalu isi pesan yang cocok.
    fn hits(&self, cx: &App) -> Vec<Hit> {
        let query = self.query(cx).to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let titles = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                let handle = s.handle.as_ref().map(|h| h.name.as_str()).unwrap_or("");
                let hay = format!("{} @{handle}", s.title).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .map(|(i, _)| Hit::Topic(i))
            .take(if words.is_empty() { 9 } else { 5 });
        let bodies = self
            .found
            .iter()
            .filter(|_| !words.is_empty())
            .filter_map(|f| Some(Hit::Message(self.sessions.iter().position(|s| s.chat_id == f.chat_id)?, f.clone())))
            .take(6);
        titles.chain(bodies).collect()
    }

    // --------------------------------------------------------- sidebar

    fn archive(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|s| s.key == key) else { return };
        let title = one_line(&session.title);
        if self.current.as_deref() == Some(session.chat_id.as_str()) {
            self.new_topic(&NewTopic, window, cx);
        }
        self.archived = Some((vec![key.clone()], trf!("\"{title}\" diarsipkan", "\"{title}\" archived").into()));
        self.cmd(Cmd::Archive(vec![key], true));
        cx.notify();
    }

    fn ask_rename(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.by_key(&key) else { return };
        let title = one_line(&session.title);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("Nama topik", "Topic name")));
        input.update(cx, |s, cx| {
            s.insert(title, window, cx);
            s.select_all(window, cx);
            s.focus(window, cx);
        });
        self._dialog_sub = Some(cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.confirm_dialog(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        }));
        self.dialog = Some(Dialog::Rename { key, input });
        cx.notify();
    }

    fn ask_rename_project(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.project_names.get(&crate::session_ops::project_key(&path)).cloned().unwrap_or_default();
        let folder = path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or_default().to_string();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(folder));
        input.update(cx, |s, cx| {
            s.insert(name, window, cx);
            s.select_all(window, cx);
            s.focus(window, cx);
        });
        self._dialog_sub = Some(cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.confirm_dialog(window, cx);
            }
        }));
        self.dialog = Some(Dialog::RenameProject { path, input });
        cx.notify();
    }

    fn ask_delete(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.by_key(&key) else { return };
        self.dialog = Some(Dialog::Delete { key, title: one_line(&session.title), jobs: Vec::new() });
        self.dialog_focus.focus(window, cx);
        cx.notify();
    }

    fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self._dialog_sub = None;
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn confirm_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        match &self.dialog {
            Some(Dialog::Rename { key, input }) => {
                let title = input.read(cx).value().trim().to_string();
                if title.is_empty() {
                    return;
                }
                let key = key.clone();
                if let Some(session) = self.sessions.iter_mut().find(|s| s.key == key) {
                    session.title = title.clone();
                }
                self.cmd(Cmd::Rename(key, title));
            }
            Some(Dialog::RenameProject { path, input }) => {
                let cmd = Cmd::RenameProject(path.clone(), input.read(cx).value().trim().to_string());
                self.cmd(cmd);
            }
            Some(Dialog::Questions { .. }) => {
                self.first_question(window, cx);
                return;
            }
            Some(Dialog::MoveJob(_)) => {
                self.move_job(cx);
                return;
            }
            Some(Dialog::Delete { key, jobs, .. }) => {
                let cmd = Cmd::Delete { key: key.clone(), jobs: jobs.iter().map(|j| j.id.clone()).collect() };
                self.cmd(cmd);
            }
            Some(Dialog::DeleteMany { topics, .. }) => {
                let cmd = Cmd::DeleteMany(topics.iter().map(|(key, _)| key.clone()).collect());
                self.cmd(cmd);
            }
            Some(Dialog::Host { off: true }) => self.cmd(Cmd::Shutdown),
            Some(Dialog::Host { off: false }) => self.cmd(Cmd::Restart(self.current.clone().filter(|c| !c.starts_with("channel.")))),
            Some(Dialog::Release(Release::New { .. })) => self.open_webui(cx),
            Some(Dialog::Release(_) | Dialog::Servers(_)) => {}
            Some(Dialog::Folder(_)) => {
                self.use_folder(cx);
                return;
            }
            Some(Dialog::EditJob(_)) => {
                self.save_job(cx);
                return;
            }
            Some(Dialog::DeleteJob { id, .. }) => self.cmd(Cmd::Job { id: id.clone(), action: "delete" }),
            Some(Dialog::Pair { code, .. }) => self.act_link("settings.pairing.approve", &code.clone(), cx),
            None => return,
        }
        self.close_dialog(window, cx);
    }

    /// Cabangkan topik; `at` blok terakhir yang ikut, atau seluruh topik.
    fn fork(&mut self, chat_id: String, at: Option<usize>, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|s| s.chat_id == chat_id) else { return };
        let title = trf!("Cabang: {}", "Branch: {}", one_line(&session.title));
        let (last, after) = at.map_or((None, 0), |i| self.transcript.fork_point(i));
        self.cmd(Cmd::Fork { chat_id, title, last, after });
        cx.notify();
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        if self.loading_older {
            return;
        }
        if let (Some(chat_id), Some(before)) = (self.current.clone(), self.older.clone()) {
            self.loading_older = true;
            self.cmd(Cmd::Older { chat_id, before });
            cx.notify();
        }
    }

    /// Menu yang sama untuk klik kanan di daftar dan tombol di atas transkrip.
    fn topic_menu(menu: PopupMenu, shell: WeakEntity<Self>, session: &SessionSummary, pinned: bool, partner: Option<SharedString>) -> PopupMenu {
        let item = |label: SharedString, act: fn(&mut Self, &SessionSummary, &mut Window, &mut Context<Self>)| {
            let (shell, session) = (shell.clone(), session.clone());
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                let _ = shell.update(cx, |this, cx| act(this, &session, window, cx));
            })
        };
        let menu = if pinned {
            menu.item(item(tr!("Lepas sematan", "Unpin").into(), |this, s, _, _| this.cmd(Cmd::Pin(s.key.clone(), false))))
        } else {
            menu.item(item(tr!("Sematkan", "Pin").into(), |this, s, _, _| this.cmd(Cmd::Pin(s.key.clone(), true))))
        };
        let menu = if session.archived {
            menu
        } else {
            let menu = menu.item(item(tr!("Buka di samping", "Open beside").into(), |this, s, window, cx| this.open_beside(Some(s.chat_id.clone()), window, cx)));
            let menu = match partner {
                Some(title) => menu.item(item(trf!("Buka bersama {title}", "Open together with {title}").into(), |this, s, window, cx| {
                    let others: Vec<_> = this.partners(&s.key).iter().map(|p| p.chat_id.clone()).collect();
                    this.open_group(s.chat_id.clone(), others, window, cx);
                })),
                None => menu,
            };
            menu.item(item(tr!("Pilih beberapa", "Select several").into(), |this, s, _, cx| {
                this.sidebar = true;
                if !this.chosen.as_ref().is_some_and(|c| c.contains(&s.key)) {
                    this.toggle_chosen(&s.key, cx);
                }
            }))
        };
        let menu = menu.item(item(tr!("Ganti nama", "Rename").into(), |this, s, window, cx| this.ask_rename(s.key.clone(), window, cx)));
        // Gateway menolak mencabangkan dan menghapus percakapan aplikasi chat.
        let own = session.channel.is_none();
        let menu = if own {
            menu.item(item(tr!("Cabangkan", "Branch").into(), |this, s, _, cx| this.fork(s.chat_id.clone(), None, cx)))
        } else {
            menu
        };
        let menu = if session.archived {
            menu.item(item(tr!("Kembalikan dari arsip", "Restore from archive").into(), |this, s, _, cx| this.restore(&s.key, cx)))
        } else {
            menu.item(item(tr!("Arsipkan", "Archive").into(), |this, s, window, cx| this.archive(s.key.clone(), window, cx)))
        };
        if own {
            menu.separator().item(item(tr!("Hapus", "Delete").into(), |this, s, window, cx| this.ask_delete(s.key.clone(), window, cx)))
        } else {
            menu
        }
    }

    /// Masuk kelompok "Aktif". Topik yang sedang dibuka tidak dipindah saat
    /// pesannya dikirim, supaya daftarnya tidak meloncat.
    fn lively(&self, s: &SessionSummary) -> bool {
        self.fresh.contains(&s.chat_id) || s.running && self.current.as_ref() != Some(&s.chat_id)
    }

    /// Topik ini sedang terbuka di panel kedua.
    fn beside(&self, chat_id: &str, cx: &App) -> bool {
        self.panes.iter().any(|p| p.read(cx).current.as_deref() == Some(chat_id))
    }

    /// Topik yang dibuka sudah dibaca, tetapi tetap di tempatnya sampai
    /// ditinggalkan supaya daftarnya tidak bergeser saat diklik.
    fn arrive(&mut self, chat_id: Option<String>, cx: &App) {
        if chat_id != self.current {
            if let Some(old) = &self.current {
                self.fresh.remove(old);
            }
            if let Some(new) = self.sessions.iter().find(|s| s.running && Some(&s.chat_id) == chat_id.as_ref()) {
                self.fresh.insert(new.chat_id.clone());
            }
        }
        self.current = chat_id;
        self.rebuild_rows(cx);
    }

    /// Titik untuk balasan baru, lingkaran jari-jari untuk agent yang masih bekerja.
    fn render_activity(&self, session: &SessionSummary, cx: &Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let open = self.current.as_ref() == Some(&session.chat_id);
        let (mark, tip) = if session.running {
            (Icon::from(IconName::Loader).size_3p5().text_color(theme.primary).into_any_element(), tr!("Agent sedang bekerja", "The agent is working"))
        } else if !open && self.fresh.contains(&session.chat_id) {
            (div().size(px(7.)).rounded_full().bg(theme.primary).into_any_element(), tr!("Ada balasan baru", "New reply"))
        } else {
            if !open && drafts::has(&session.chat_id, cx) {
                (Icon::from(IconName::Pencil).size_3p5().text_color(theme.muted_foreground).into_any_element(), tr!("Ada tulisan yang belum dikirim", "Unsent draft"))
            } else {
                return None;
            }
        };
        Some(
            div()
                .id("activity")
                .flex_none()
                .pl_2()
                .child(mark)
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .into_any_element(),
        )
    }

    fn rebuild_rows(&mut self, cx: &App) {
        let today = chrono::Local::now().date_naive();
        let by_project = crate::prefs::get(cx).by_project;
        // Urutan kelompok mengikuti topik terbaru di dalamnya.
        let mut groups: Vec<(SharedString, Option<String>, Vec<usize>)> = Vec::new();
        let mut push = |name: SharedString, path: Option<String>, index: usize| {
            // Dua folder bisa bernama sama; path-nya yang membedakan.
            match groups.iter_mut().find(|(n, p, _)| *n == name && *p == path) {
                Some((_, _, rows)) => rows.push(index),
                None => groups.push((name, path, vec![index])),
            }
        };
        let active: Vec<bool> = self.sessions.iter().map(|s| self.lively(s)).collect();
        for (i, _) in active.iter().enumerate().filter(|(_, on)| **on) {
            push(tr!("Aktif", "Active").into(), None, i);
        }
        for (i, s) in self.sessions.iter().enumerate() {
            if self.pinned.contains(&s.key) && !active[i] {
                push(tr!("Disematkan", "Pinned").into(), None, i);
            }
        }
        for (i, s) in self.sessions.iter().enumerate() {
            if self.pinned.contains(&s.key) || active[i] {
                continue;
            }
            if !by_project {
                push(age_group(s.updated_at.as_deref(), today).into(), None, i);
                continue;
            }
            let path = s.workspace_scope.as_ref().filter(|w| s.channel.is_none() && !w.project_path.is_empty());
            let path = path.map(|w| crate::session_ops::project_key(&w.project_path));
            let name = path.as_ref().and_then(|p| self.project_names.get(p)).map(|n| n.clone().into());
            push(name.unwrap_or_else(|| project_group(s)), path, i);
        }
        self.rows = groups
            .into_iter()
            .flat_map(|(name, path, rows)| std::iter::once(SideRow::Header(name, path)).chain(rows.into_iter().map(SideRow::Topic)))
            .collect();
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        match &self.rows[index] {
            SideRow::Header(name, path) => div()
                .id(("group", index))
                .h(px(34.))
                .px_4()
                .flex()
                .items_end()
                .pb_1p5()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(div().truncate().child(name.clone()))
                .map(|d| {
                    let Some(path) = path.clone() else { return d.into_any_element() };
                    let shell = cx.entity().downgrade();
                    d.context_menu(move |menu, _, _| {
                        let (shell, path) = (shell.clone(), path.clone());
                        menu.item(PopupMenuItem::new(tr!("Ganti nama proyek", "Rename project")).on_click(move |_, window, cx| {
                            let _ = shell.update(cx, |this, cx| this.ask_rename_project(path.clone(), window, cx));
                        }))
                    })
                    .into_any_element()
                }),
            SideRow::Topic(i) => {
                let session = &self.sessions[*i];
                let active = !self.on_page() && self.current.as_deref() == Some(session.chat_id.as_str());
                let scheduled = self.jobs.jobs.iter().any(|j| j.enabled && j.session_key() == Some(session.key.as_str()));
                let chat = session.chat_id.clone();
                let key = session.key.clone();
                let pinned = self.pinned.contains(&key);
                let chosen = self.chosen.as_ref().map(|c| c.contains(&key));
                let active = chosen.unwrap_or(active);
                let row_key = key.clone();
                let shell = cx.entity().downgrade();
                let (hover, on, on_text) = (theme.sidebar_accent.opacity(0.55), theme.sidebar_accent, theme.sidebar_accent_foreground);
                div()
                    .h(px(34.))
                    .px_2()
                    .py(px(1.))
                    .child(
                        div()
                            .id(SharedString::from(key.clone()))
                            .size_full()
                            .px_2()
                            .flex()
                            .items_center()
                            .rounded(theme.radius)
                            .cursor_pointer()
                            .when(active, |d| d.bg(on).text_color(on_text))
                            .when(!active, |d| d.hover(move |d| d.bg(hover)))
                            .children(chosen.map(|on| {
                                let icon = if on { IconName::SquareCheck } else { IconName::Square };
                                let color = if on { theme.primary } else { theme.muted_foreground };
                                div().flex_none().pr_2().child(Icon::from(icon).size_4().text_color(color))
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                                    .child(one_line(&session.title)),
                            )
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                if this.chosen.is_some() || event.modifiers().control {
                                    this.toggle_chosen(&row_key, cx);
                                } else {
                                    this.open(chat.clone(), window, cx);
                                }
                            }))
                            .children(self.render_activity(session, cx))
                            .when(scheduled, |d| {
                                d.child(
                                    div()
                                        .id("scheduled")
                                        .flex_none()
                                        .pl_2()
                                        .child(Icon::from(IconName::Clock).size_3p5().text_color(theme.muted_foreground))
                                        .tooltip(|window, cx| Tooltip::new(tr!("Punya jadwal aktif", "Has an active schedule")).build(window, cx)),
                                )
                            })
                            .children(session.channel.clone().map(|name| {
                                div().flex_none().pl_2().text_xs().text_color(theme.muted_foreground).child(name)
                            }))
                            .context_menu({
                                let session = session.clone();
                                let partner = self.partner_label(&session.key);
                                move |menu, _, _| Self::topic_menu(menu, shell.clone(), &session, pinned, partner.clone())
                            }),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let hover = theme.sidebar_accent.opacity(0.55);
        let action = |id: &'static str, icon: IconName, label: &'static str, keys: &'static str| {
            div()
                .id(id)
                .h(px(34.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(theme.radius)
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .child(Icon::from(icon).size_4().text_color(theme.muted_foreground))
                .child(div().flex_1().child(label))
                .child(div().text_xs().text_color(theme.muted_foreground).child(keys))
        };
        div()
            .w(look::SIDEBAR)
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                div()
                    .id("drag")
                    .h(px(44.))
                    .px_4()
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .text_color(theme.sidebar_accent_foreground)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("nanobot"),
            )
            .child(
                div()
                    .px_2()
                    .child(
                        action("new", IconName::SquarePen, tr!("Topik baru", "New topic"), "Ctrl N")
                            .on_click(cx.listener(|this, _, window, cx| this.new_topic(&NewTopic, window, cx))),
                    )
                    .child(
                        action("find", IconName::Search, tr!("Cari", "Search"), "Ctrl K")
                            .on_click(cx.listener(|this, _, window, cx| this.open_search(&SearchTopics, window, cx))),
                    )
                    .child(
                        action("jobs", IconName::CalendarClock, "Automations", "")
                            .when(self.jobs.open, |d| d.bg(theme.sidebar_accent).text_color(theme.sidebar_accent_foreground))
                            .on_click(cx.listener(|this, _, _, cx| this.open_jobs(cx))),
                    )
                    .child(
                        action("shelf", IconName::Archive, tr!("Arsip", "Archive"), "")
                            .when(self.shelf_open, |d| d.bg(theme.sidebar_accent).text_color(theme.sidebar_accent_foreground))
                            .on_click(cx.listener(|this, _, _, cx| this.open_shelf(cx))),
                    )
                    .children(self.render_temporary_row(cx)),
            )
            .child(
                uniform_list(
                    "topics",
                    self.rows.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range.map(|i| this.render_row(i, cx)).collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .pb_2(),
            )
            .children(self.render_chosen(cx))
            .child(self.render_link(cx))
            .child(self.render_settings(cx))
    }

    fn render_link(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (color, label, reason) = match &self.link {
            Link::Online => return div().into_any_element(),
            Link::Connecting => (theme.muted_foreground, tr!("Menyambung ke gateway", "Connecting to the gateway"), None),
            Link::Offline(reason) => (theme.danger, tr!("Terputus, mencoba lagi", "Disconnected, retrying"), Some(reason.clone())),
        };
        div()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme.sidebar_border)
            .text_xs()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_color(color).child(label))
            .children(reason.map(|r| div().text_color(theme.muted_foreground).line_clamp(3).child(r)))
            .into_any_element()
    }

    // ------------------------------------------------------- blok pesan

    fn render_block(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.want_thumbs(index);
        let cards = self.render_cards(index, cx);
        let Some(block) = self.transcript.blocks.get(index) else { return div().into_any_element() };
        let theme = cx.theme();
        let size = look::text(cx);
        let can_fork = !self.working && self.session().is_some_and(|s| s.channel.is_none());
        let older = (index == 0 && self.older.is_some()).then(|| {
            div().pt_3().flex().justify_center().child(
                Button::new("older")
                    .ghost()
                    .small()
                    .text_color(theme.muted_foreground)
                    .label(if self.loading_older { tr!("Memuat pesan lama", "Loading older messages") } else { tr!("Muat pesan lama", "Load older messages") })
                    .disabled(self.loading_older)
                    .on_click(cx.listener(|this, _, _, cx| this.load_older(cx))),
            )
        });
        let body = match block {
            Block::User { text: content, media, .. } => {
                let (quotes, text) = quote::split(content);
                div()
                .group("question")
                .pt_5()
                .flex()
                .flex_col()
                .items_end()
                .gap_1p5()
                .when(!media.is_empty(), |d| d.child(self.render_media(index, media, cx).justify_end()))
                .children(self.render_quoted(index, &quotes, cx))
                .when(!text.trim().is_empty() || (media.is_empty() && quotes.is_empty()), |d| {
                    d.child(
                        div()
                            .id(("question", index))
                            .max_w(relative(0.82))
                            .px_4()
                            .py_2p5()
                            .rounded(theme.radius_lg)
                            .bg(theme.muted)
                            .text_size(size)
                            .line_height(relative(1.55))
                            .child(if text.trim().is_empty() { tr!("(lampiran)", "(attachment)").to_string() } else { text.to_string() })
                            .context_menu(self.message_menu(index, cx)),
                    )
                })
                .child(
                    div()
                        .h_6()
                        .flex()
                        .gap_1()
                        .opacity(0.)
                        .group_hover("question", |d| d.opacity(1.))
                        .child(self.reply_button(index, tr!("Balas pesan ini", "Reply to this message"), cx))
                        .when(self.can_edit(index), |d| {
                            d.child(
                                Button::new(("edit", index))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::from(IconName::Pencil))
                                    .tooltip(tr!("Edit lalu kirim ulang", "Edit and resend"))
                                    .accessibility_label(tr!("Edit lalu kirim ulang", "Edit and resend"))
                                    .on_click(cx.listener(move |this, _, window, cx| this.start_edit(index, window, cx))),
                            )
                        }),
                )
                .into_any_element()
            }
            Block::Files(media) => self.render_media(index, media, cx).into_any_element(),
            Block::Steps(steps) => self.render_steps(index, steps, cx).into_any_element(),
            Block::Answer { text, streaming } => {
                let Some(state) = self.texts.get(index).and_then(Option::as_ref) else {
                    return div().into_any_element();
                };
                let style = TextViewStyle {
                    heading_base_font_size: size,
                    ..Default::default()
                }
                .paragraph_gap(rems(0.85))
                .heading_font_size(|level, base| match level {
                    1 => base * 1.4,
                    2 => base * 1.22,
                    3 => base * 1.08,
                    _ => base,
                })
                .inline_code(HighlightStyle { background_color: Some(theme.muted), ..Default::default() });
                div()
                    .id(("answer", index))
                    .group("answer")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        TextView::new(state)
                            .markdown_extensions(crate::diagram::extensions())
                            .style(style)
                            .selectable(true)
                            .stream_fade(true)
                            .text_size(size)
                            .line_height(relative(1.65))
                            .on_link_click({
                                let shell = cx.entity().downgrade();
                                move |url, _, window, cx| {
                                    let _ = shell.update(cx, |this, cx| this.open_link(url, window, cx));
                                }
                            })
                            .code_block_actions(|code, _, _| {
                                Clipboard::new("copy-code").tooltip(tr!("Salin kode", "Copy code")).value(code.code())
                            }),
                    )
                    .children(cards)
                    .when(!streaming, |d| {
                        d.child(
                            div()
                                .h_6()
                                .ml(px(-5.))
                                .flex()
                                .items_center()
                                .gap_1()
                                .opacity(0.)
                                .group_hover("answer", |d| d.opacity(1.))
                                .child(Clipboard::new(("copy", index)).tooltip(tr!("Salin jawaban", "Copy answer")).value(text.clone()))
                                .child(
                                    // Menekan mouse menghapus pilihan teks sebelum tombol tahu,
                                    // jadi diambil saat kursor masuk.
                                    div()
                                        .id(("quote-area", index))
                                        .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                                            let state = this.texts.get(index).cloned().flatten().filter(|_| *inside);
                                            this.picked = state.map(|s| (index, s.read(cx).selected_text()));
                                        }))
                                        .child(
                                            self.reply_button(index, tr!("Balas jawaban ini, atau hanya teks yang dipilih", "Reply to this answer, or only the selected text"), cx),
                                        ),
                                )
                                .when(can_fork && self.transcript.closes_turn(index), |d| {
                                    d.child(
                                        Button::new(("fork", index))
                                            .ghost()
                                            .xsmall()
                                            .icon(Icon::from(IconName::GitBranch))
                                            .tooltip(tr!("Cabangkan dari sini", "Branch from here"))
                                            .accessibility_label(tr!("Cabangkan dari sini", "Branch from here"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(chat) = this.current.clone() {
                                                    this.fork(chat, Some(index), cx);
                                                }
                                            })),
                                    )
                                }),
                        )
                    })
                    .context_menu(self.message_menu(index, cx))
                    .into_any_element()
            }
            Block::Notice(text) => div()
                .text_color(theme.muted_foreground)
                .child(text.clone())
                .into_any_element(),
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .child(div().w_full().max_w(look::COLUMN).px_6().py_1p5().children(older).child(
                div().when(self.marked == Some(index), |d| {
                    d.mx(px(-10.)).px(px(10.)).py_1().rounded(theme.radius).bg(theme.primary.opacity(0.1))
                }).child(body),
            ))
            .into_any_element()
    }

    /// Lepas gambar topik sebelumnya, termasuk hasil dekodenya di GPUI.
    fn drop_thumbs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::diagram::clear(window, cx);
        self.drop_cards(cx);
        for (_, image) in self.thumbs.drain() {
            if let Some(image) = image {
                image.remove_asset(cx);
            }
        }
    }

    fn open_media(&mut self, media: &Media, cx: &mut Context<Self>) {
        let Some(local) = media.url.strip_prefix("local:") else {
            self.cmd(Cmd::OpenFile(media.clone()));
            return;
        };
        let path = Path::new(local.split_once(':').map_or("", |(_, path)| path));
        if attach::opens_safely(&media.name) {
            cx.open_with_system(path);
        } else {
            cx.reveal_path(path);
        }
    }

    /// Minta gambar kecil untuk blok yang akan digambar, sekali per alamat.
    fn want_thumbs(&mut self, index: usize) {
        let Some(Block::User { media, .. } | Block::Files(media)) = self.transcript.blocks.get(index) else { return };
        let new: Vec<String> = media
            .iter()
            .filter(|m| m.kind == "image" && !m.url.is_empty() && !self.thumbs.contains_key(&m.url))
            .map(|m| m.url.clone())
            .collect();
        for url in new {
            self.thumbs.insert(url.clone(), None);
            self.cmd(Cmd::Thumb(url));
        }
    }

    fn render_media(&self, block: usize, media: &[Media], cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        div().flex().flex_wrap().items_end().gap_1p5().children(media.iter().enumerate().map(|(i, m)| {
            let name = attach::display_name(&m.name).to_string();
            let opens = !m.url.is_empty() && !(m.url.starts_with("local:") && m.url.ends_with(':'));
            let tip: SharedString = if !opens && !m.url.is_empty() {
                name.clone().into()
            } else if m.url.is_empty() { tr!("Berkas belum atau tidak lagi tersedia", "The file is not available yet, or no longer").into() } else { trf!("Buka {name}", "Open {name}").into() };
            let file = m.clone();
            let base = div()
                .id(SharedString::from(format!("media-{block}-{i}")))
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .when(opens, |d| {
                    d.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                        if file.kind == "image" { this.view_image(&file, window, cx) } else { this.open_media(&file, cx) }
                    }))
                });
            match self.thumbs.get(&m.url).cloned().flatten() {
                Some(image) => {
                    let (w, h) = attach::fit(&image.bytes, 300., 220.);
                    base.child(img(image).w(px(w)).h(px(h)).object_fit(ObjectFit::Contain))
                }
                None => base
                    .max_w(px(300.))
                    .px_2p5()
                    .py_1p5()
                    .flex()
                    .items_center()
                    .gap_2()
                    .bg(theme.popover)
                    .child(Icon::from(media_icon(&m.kind)).size_4().text_color(theme.muted_foreground))
                    .child(div().min_w_0().truncate().child(name)),
            }
        }))
    }

    fn render_steps(&self, index: usize, steps: &Steps, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let hover = theme.muted;
        // Begitu jawaban mulai ditulis di bawahnya, langkahnya sudah selesai.
        let live = steps.running && self.working && index + 1 == self.transcript.blocks.len();
        let label = if live {
            steps.items.last().map(step_label).unwrap_or_else(|| tr!("Bekerja", "Working").into())
        } else {
            let mut parts = vec![match steps.tool_count() {
                0 if steps.items.iter().all(Step::is_thought) => tr!("Penalaran", "Reasoning").to_string(),
                0 => tr!("Catatan proses", "Progress notes").to_string(),
                n => crate::lang::count(trf!("{n} langkah", "{n} steps")),
            }];
            if let Some(ms) = steps.latency_ms.filter(|ms| *ms > 0) {
                parts.push(duration(ms));
            }
            parts.join(" · ")
        };
        let failed = steps.failed_count();
        // `steps.open` mencatat klik; artinya terbalik kalau bawaannya terbuka.
        let open = steps.open != crate::prefs::get(cx).steps_open;
        div()
            .flex()
            .flex_col()
            .child(
                div().flex().child(
                    div()
                        .id(("steps", index))
                        .max_w_full()
                        .ml(px(-8.))
                        .px_2()
                        .h(px(30.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(theme.radius)
                        .cursor_pointer()
                        .text_color(theme.muted_foreground)
                        .hover(move |d| d.bg(hover))
                        .map(|d| {
                            if live {
                                d.child(Spinner::new().small().color(theme.primary))
                            } else {
                                let icon = if open { IconName::ChevronDown } else { IconName::ChevronRight };
                                d.child(Icon::from(icon).size_4())
                            }
                        })
                        .child(div().min_w_0().truncate().child(label))
                        .when(failed > 0 && !live, |d| {
                            d.child(div().flex_none().text_color(theme.danger).child(trf!("{failed} gagal", "{failed} failed")))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(Block::Steps(steps)) = this.transcript.blocks.get_mut(index) {
                                steps.open = !steps.open;
                            }
                            this.remeasure(index, cx);
                        })),
                ),
            )
            .when(open, |d| {
                d.child(
                    div()
                        .mt_1()
                        .mb_2()
                        .py_1p5()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .children(steps.items.iter().enumerate().map(|(i, step)| self.render_step(index, i, step, cx))),
                )
            })
    }

    fn render_step(&self, block: usize, index: usize, step: &Step, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        if step.is_narration() {
            return div()
                .px_3()
                .py_1()
                .text_color(theme.muted_foreground)
                .child(step.text.clone())
                .into_any_element();
        }
        let thought = step.is_thought();
        let expandable = step.diff.is_some() || step.error.is_some() || thought;
        let hover = theme.muted;
        let (icon, tint) = match step.state {
            StepState::Failed => (IconName::X, theme.danger),
            _ if thought => (IconName::Brain, theme.muted_foreground),
            _ => (tool_icon(&step.tool), theme.muted_foreground),
        };
        div()
            .child(
                div()
                    .id(("step", block * 10_000 + index))
                    .px_3()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::from(icon).size_3p5().text_color(tint))
                    .child(div().flex_none().child(if thought { tr!("Berpikir", "Thinking").into() } else { verb(&step.tool) }))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when(!thought, |d| d.font_family(theme.mono_font_family.clone()).text_size(px(12.5)))
                            .text_color(theme.muted_foreground)
                            .child(if thought { one_line(&step.text) } else { step.text.clone().into() }),
                    )
                    .when(step.added + step.deleted > 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .flex()
                                .gap_1p5()
                                .text_xs()
                                .child(div().text_color(theme.success).child(format!("+{}", step.added)))
                                .child(div().text_color(theme.danger).child(format!("−{}", step.deleted))),
                        )
                    })
                    .when(step.file.is_some() && step.state != StepState::Failed, |d| {
                        let path = step.file.clone().unwrap_or_default();
                        d.child(
                            Button::new(("step-file", block * 10_000 + index))
                                .ghost()
                                .xsmall()
                                .icon(Icon::from(IconName::Eye))
                                .tooltip(tr!("Lihat berkas", "View file"))
                                .accessibility_label(tr!("Lihat berkas", "View file"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.preview(path.clone(), window, cx);
                                })),
                        )
                    })
                    .when(expandable, |d| {
                        let icon = if step.open { IconName::ChevronDown } else { IconName::ChevronRight };
                        d.cursor_pointer()
                            .hover(move |d| d.bg(hover))
                            .child(div().flex_1())
                            .child(Icon::from(icon).size_3p5().text_color(theme.muted_foreground))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(Block::Steps(steps)) = this.transcript.blocks.get_mut(block) {
                                    if let Some(step) = steps.items.get_mut(index) {
                                        step.open = !step.open;
                                    }
                                }
                                this.remeasure(block, cx);
                            }))
                    }),
            )
            .when(step.open && thought, |d| {
                d.child(div().pl_8().pr_3().pb_2().line_height(relative(1.55)).text_color(theme.muted_foreground).child(step.text.clone()))
            })
            .when(step.open && !thought, |d| {
                d.child(
                    div()
                        .mx_3()
                        .my_1()
                        .py_1p5()
                        .rounded(theme.radius)
                        .bg(theme.muted)
                        .overflow_hidden()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(12.5))
                        .children(step.error.iter().map(|e| div().px_3().text_color(theme.danger).child(e.clone())))
                        .children(step.diff.iter().flat_map(|diff| {
                            let lines = diff_lines(diff);
                            let hidden = lines.len().saturating_sub(DIFF_LIMIT);
                            lines
                                .into_iter()
                                .take(DIFF_LIMIT)
                                .filter(|(kind, _)| kind != "meta")
                                .map(|(kind, line)| {
                                    let row = div().px_3().whitespace_nowrap().child(line);
                                    match kind.as_str() {
                                        "add" => row.bg(theme.success.opacity(0.14)),
                                        "del" => row.bg(theme.danger.opacity(0.14)),
                                        "hunk" => row.text_color(theme.muted_foreground),
                                        _ => row,
                                    }
                                })
                                .chain((hidden > 0).then(|| {
                                    div().px_3().text_color(theme.muted_foreground).child(trf!("{hidden} baris lagi tidak ditampilkan", "Lines not shown: {hidden}"))
                                }))
                                .collect::<Vec<_>>()
                        })),
                )
            })
            .into_any_element()
    }

    fn remeasure(&mut self, index: usize, cx: &mut Context<Self>) {
        self.scroller.update(cx, |s, cx| {
            s.remeasure_items(index..index + 1, cx);
        });
        cx.notify();
    }

    // ------------------------------------------------------ kotak pesan

    /// Halaman lain sedang menutupi percakapan.
    fn on_page(&self) -> bool {
        self.jobs.open || self.shelf_open || self.library.is_some() || self.thread.is_some()
    }

    fn by_key(&self, key: &str) -> Option<&SessionSummary> {
        self.sessions.iter().chain(&self.shelf).find(|s| s.key == key)
    }

    fn session(&self) -> Option<&SessionSummary> {
        let current = self.current.as_deref()?;
        self.sessions.iter().chain(&self.shelf).find(|s| s.chat_id == current)
    }

    fn scope(&self) -> WorkspaceScope {
        self.session().and_then(|s| s.workspace_scope.clone()).unwrap_or_else(|| self.draft_scope.clone())
    }

    fn set_access(&mut self, mode: &'static str, cx: &mut Context<Self>) {
        match self.current.clone() {
            Some(chat_id) => {
                let path = self.scope().project_path;
                self.cmd(Cmd::SetAccess { chat_id, path, mode: mode.into() });
            }
            None => {
                self.draft_scope.access_mode = mode.into();
                self.draft_changed = true;
            }
        }
        cx.notify();
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let scope = self.scope();
        let shell = cx.entity().downgrade();
        let empty = self.composer.read(cx).value().trim().is_empty() && self.files.is_empty();
        let full = !matches!(scope.access_mode.as_str(), "restricted" | "");

        let project = {
            let (shell, choices, path) = (shell.clone(), self.projects.clone(), scope.project_path.clone());
            Button::new("project")
                .ghost()
                .text_color(theme.muted_foreground)
                .small()
                .icon(Icon::from(IconName::Folder))
                .label(if scope.project_path.is_empty() { tr!("Proyek", "Project").into() } else { scope.name() })
                .disabled(self.current.is_some())
                .tooltip(if self.current.is_some() {
                    tr!("Proyek terkunci setelah topik dimulai", "The project is locked once a topic has started").to_string()
                } else {
                    scope.project_path.clone()
                })
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                    let row = |choice: &Choice| {
                        let (shell, choice, on) = (shell.clone(), choice.clone(), choice.path.eq_ignore_ascii_case(&path));
                        PopupMenuItem::new(choice.name.clone()).checked(on).on_click(move |_, _, cx| {
                            let _ = shell.update(cx, |this, cx| {
                                this.pick_project(choice.clone());
                                cx.notify();
                            });
                        })
                    };
                    let (favorites, others): (Vec<_>, Vec<_>) = choices.iter().partition(|c| c.favorite);
                    if !favorites.is_empty() {
                        menu = menu.label(tr!("Favorit", "Favorites"));
                        menu = favorites.into_iter().fold(menu, |menu, c| menu.item(row(c)));
                        if !others.is_empty() {
                            menu = menu.separator();
                        }
                    }
                    menu = others.into_iter().fold(menu, |menu, c| menu.item(row(c)));
                    let shell = shell.clone();
                    menu = menu.separator().item(PopupMenuItem::new(tr!("Pilih folder lain", "Choose another folder")).icon(Icon::from(IconName::Folder)).on_click(
                        move |_, window, cx| {
                            let _ = shell.update(cx, |this, cx| this.ask_folder(window, cx));
                        },
                    ));
                    menu
                })
        };
        let access = {
            let shell = shell.clone();
            Button::new("access")
                .ghost()
                .text_color(theme.muted_foreground)
                .small()
                .icon(Icon::from(if full { IconName::LockOpen } else { IconName::Lock }))
                .label(match scope.access_mode.as_str() {
                    "" => tr!("Akses", "Access"),
                    "restricted" => tr!("Terbatas", "Restricted"),
                    _ => tr!("Akses penuh", "Full access"),
                })
                .disabled(self.working || scope.access_mode.is_empty())
                .tooltip(tr!("Berkas mana yang boleh disentuh agent", "Which files the agent may touch"))
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                    let (a, b) = (shell.clone(), shell.clone());
                    menu.item(PopupMenuItem::new(tr!("Terbatas pada folder proyek", "Project folder only")).checked(!full).on_click(move |_, _, cx| {
                        let _ = a.update(cx, |this, cx| this.set_access("restricted", cx));
                    }))
                    .item(PopupMenuItem::new(tr!("Akses penuh ke komputer", "Full access to the computer")).checked(full).on_click(move |_, _, cx| {
                        let _ = b.update(cx, |this, cx| this.set_access("full", cx));
                    }))
                })
        };
        let efforts = self
            .models
            .efforts
            .iter()
            .find(|(name, _)| name == self.preset())
            .map(|(_, values)| values.clone())
            .unwrap_or_default();
        let effort = self.effort();
        let model = {
            let (shell, models, effort) = (shell.clone(), self.models.clone(), effort.clone());
            let mut label = if models.current.is_empty() { "Model".to_string() } else { models.current.clone() };
            if let Some(effort) = &effort {
                label = format!("{label} · {}", effort_label(effort));
            }
            Button::new("model")
                .ghost()
                .text_color(theme.muted_foreground)
                .small()
                .label(label)
                .dropdown_caret(true)
                .tooltip(tr!("Model untuk semua topik, mode berpikir untuk topik ini", "Model for all topics, thinking mode for this topic"))
                .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
                    for (name, id) in &models.presets {
                        let (shell, name) = (shell.clone(), name.clone());
                        let label = if id.is_empty() || id.ends_with(name.as_str()) { name.clone() } else { format!("{name}  ({id})") };
                        menu = menu.item(PopupMenuItem::new(label).checked(name == models.current).on_click(move |_, _, cx| {
                            let _ = shell.update(cx, |this, _| this.cmd(Cmd::SetModel(name.clone())));
                        }));
                    }
                    if !efforts.is_empty() {
                        menu = menu.separator().label(tr!("Mode berpikir", "Thinking mode"));
                        for value in std::iter::once(None).chain(efforts.iter().cloned().map(Some)) {
                            let shell = shell.clone();
                            let label = value.as_deref().map_or_else(|| tr!("Bawaan model", "Model default").to_string(), effort_label);
                            menu = menu.item(PopupMenuItem::new(label).checked(value == effort).on_click(move |_, _, cx| {
                                let _ = shell.update(cx, |this, cx| {
                                    this.effort = Some(value.clone());
                                    cx.notify();
                                });
                            }));
                        }
                    }
                    menu
                })
        };
        let context = self.transcript.context.map(|used| {
            let window = if used.window > 0 {
                used.window
            } else {
                self.models.windows.iter().find(|(name, _)| name == self.preset()).map_or(0, |(_, w)| *w)
            };
            let (label, tip) = context_label(used.tokens, window, used.cached_percent);
            let full = window > 0 && used.tokens * 100 / window >= 80;
            div()
                .id("context")
                .flex_none()
                .px_1p5()
                .text_xs()
                .when(full, |d| d.text_color(theme.danger))
                .child(label)
                .when(self.current.is_some() && !self.is_temporary(), |d| {
                    let hover = theme.foreground;
                    d.cursor_pointer().hover(move |d| d.text_color(hover)).on_click(cx.listener(|this, _, window, cx| {
                        if matches!(this.aside, Some(aside::Aside::Context { .. })) {
                            this.aside = None;
                            cx.notify();
                        } else {
                            this.open_context(window, cx);
                        }
                    }))
                })
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        });
        let clip = Button::new("attach")
            .ghost()
            .small()
            .text_color(theme.muted_foreground)
            .icon(Icon::from(IconName::Paperclip))
            .tooltip(tr!("Lampirkan berkas. Bisa juga ditempel atau diseret ke sini.", "Attach files. You can also paste or drag them here."))
            .accessibility_label(tr!("Lampirkan berkas", "Attach files"))
            .on_click(cx.listener(|this, _, _, cx| this.choose_files(cx)));
        let files = (!self.files.is_empty()).then(|| {
            div().px_1().pb_2().flex().flex_wrap().gap_1p5().children(self.files.iter().enumerate().map(|(i, file)| {
                let kind = if file.is_image() { "image" } else if file.is_video() { "video" } else { "file" };
                div()
                    .max_w(px(260.))
                    .pl_2()
                    .pr_0p5()
                    .py_0p5()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .child(Icon::from(media_icon(kind)).size_4().text_color(theme.muted_foreground))
                    .child(div().min_w_0().truncate().child(file.name.clone()))
                    .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(attach::size_label(file.size)))
                    .child(
                        Button::new(("remove-file", i))
                            .ghost()
                            .xsmall()
                            .icon(Icon::from(IconName::X))
                            .accessibility_label(tr!("Batalkan lampiran ini", "Remove this attachment"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.files.len() {
                                    this.files.remove(i);
                                }
                                cx.notify();
                            })),
                    )
            }))
        });
        let channel = self.session().and_then(|s| s.channel.clone());
        let send = if self.working && empty {
            Button::new("stop")
                .small()
                .icon(Icon::from(IconName::Square))
                .tooltip(tr!("Hentikan", "Stop"))
                .accessibility_label(tr!("Hentikan", "Stop"))
                .on_click(cx.listener(|this, _, _, _| {
                    if let Some(chat) = this.current.clone() {
                        this.cmd(Cmd::Stop(chat));
                    }
                }))
        } else {
            Button::new("send")
                .primary()
                .small()
                .icon(Icon::from(IconName::ArrowUp))
                .tooltip(if self.working { tr!("Antrekan (Enter)", "Queue (Enter)") } else { tr!("Kirim (Enter)", "Send (Enter)") })
                .accessibility_label(tr!("Kirim", "Send"))
                .disabled(empty)
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
        };

        div()
            .w_full()
            .flex()
            .justify_center()
            .pb_4()
            .child(
                div()
                    .relative()
                    .w_full()
                    .max_w(look::COLUMN)
                    .px_4()
                    .children(self.archived.clone().map(|(key, title)| {
                        div()
                            .mb_2()
                            .pl_3()
                            .pr_1p5()
                            .py_1()
                            .flex()
                            .items_center()
                            .gap_1()
                            .rounded(theme.radius)
                            .bg(theme.muted)
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .child(Button::new("undo").ghost().small().label(tr!("Urungkan", "Undo")).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.archived = None;
                                    this.cmd(Cmd::Archive(key.clone(), false));
                                    cx.notify();
                                },
                            )))
                            .child(
                                Button::new("dismiss-archived")
                                    .ghost()
                                    .small()
                                    .icon(Icon::from(IconName::X))
                                    .accessibility_label(tr!("Tutup pemberitahuan", "Dismiss notice"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.archived = None;
                                        cx.notify();
                                    })),
                            )
                    }))
                    .children(self.render_strips(cx))
                    .children(self.render_queue(cx))
                    .children(self.render_editing(cx))
                    .children(self.error.clone().map(|message| {
                        div()
                            .mb_2()
                            .px_3()
                            .py_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded(theme.radius)
                            .bg(theme.danger.opacity(0.1))
                            .child(div().flex_1().min_w_0().child(message))
                            .child(
                                Button::new("dismiss")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::from(IconName::X))
                                    .accessibility_label(tr!("Tutup pesan", "Dismiss message"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.error = None;
                                        cx.notify();
                                    })),
                            )
                    }))
                    .child(
                        div()
                            .rounded(theme.radius_lg)
                            .border_1()
                            .border_color(theme.input)
                            .bg(theme.popover)
                            .shadow_sm()
                            .px_2()
                            .pt_2()
                            .pb_1p5()
                            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                                this.step_menu(-1, cx);
                            }))
                            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                                this.step_menu(1, cx);
                            }))
                            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                                if !this.menu.is_empty() && !action.shift {
                                    this.pick_menu(this.menu_ix, window, cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                                if !this.menu.is_empty() {
                                    this.pick_menu(this.menu_ix, window, cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                                if matches!(this.voice, Voice::Recording(_)) {
                                    this.voice = Voice::Off;
                                    cx.stop_propagation();
                                    cx.notify();
                                    return;
                                }
                                if this.aside.take().is_some() {
                                    cx.stop_propagation();
                                    cx.notify();
                                    return;
                                }
                                if !this.menu.is_empty() {
                                    this.menu.clear();
                                    cx.stop_propagation();
                                    cx.notify();
                                } else if this.editing.is_some() {
                                    this.stop_edit(window, cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .drag_over::<ExternalPaths>({
                                let color = theme.primary;
                                move |style, _, _, _| style.border_color(color)
                            })
                            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.add_paths(&paths.0, cx)))
                            .children(self.render_replies(cx).into_iter().filter(|_| self.editing.is_none()))
                            .when(self.shell_typed(cx), |d| {
                                let place = if scope.project_path.is_empty() { tr!("folder kerja nanobot", "the nanobot workspace").into() } else { scope.name() };
                                d.child(
                                    div().mb_2().px_3().py_1p5().flex().items_center().gap_2().rounded(theme.radius).bg(theme.muted)
                                        .child(Icon::from(IconName::Terminal).size_4().flex_none().text_color(theme.primary))
                                        .child(div().flex_1().min_w_0().child(trf!(
                                            "Dijalankan langsung sebagai perintah shell di {place}, tanpa agent. Awali dengan spasi kalau ini pesan biasa.",
                                            "Runs directly as a shell command in {place}, without the agent. Start with a space to send it as a message."
                                        ))),
                                )
                            })
                            .children(files)
                            .child(Textarea::new(&self.composer).on_paste({
                                let shell = shell.clone();
                                move |item, _, cx| shell.update(cx, |this, cx| this.paste(item, cx)).unwrap_or(false)
                            }).appearance(false).bordered(false).text_size(look::text(cx)).aria_label(tr!("Pesan", "Message")))
                            .child(
                                div()
                                    .mt_1()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    // Di panel sempit kelompok kanan turun, supaya tombol kirim tidak terpotong.
                                    .flex_wrap()
                                    .text_color(theme.muted_foreground)
                                    .child(clip)
                                    .map(|d| match channel {
                                        // Proyek dan aksesnya milik gateway, tidak bisa diubah dari sini.
                                        Some(name) => d.child(
                                            div().pl_2().text_xs().child(trf!("Balasan hanya muncul di sini, tidak terkirim ke {name}", "Replies only appear here and are not sent to {name}")),
                                        ),
                                        None if self.is_temporary() => d.child(
                                            div().px_2().text_color(theme.muted_foreground).child(tr!("Sementara, tidak disimpan", "Temporary, not saved")),
                                        ),
                                        None => d.child(project).child(access),
                                    })
                                    .child(
                                        div()
                                            .ml_auto()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .children(context)
                                            .child(model)
                                            .when(self.models.voice || !matches!(self.voice, Voice::Off), |d| d.child(self.render_voice(cx)))
                                            .child(send),
                                    ),
                            ),
                    )
                    .when(!self.menu.is_empty(), |d| d.child(self.render_menu(cx))),
            )
    }

    fn render_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .absolute()
            .bottom_full()
            .left_4()
            .right_4()
            .mb_1p5()
            .p_1()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
            .occlude()
            .children(self.menu.iter().enumerate().map(|(i, item)| {
                list_row(("menu", i), i == self.menu_ix, theme)
                    .child(div().flex_none().max_w(relative(0.45)).truncate().child(one_line(&item.label)))
                    .child(div().min_w_0().truncate().text_color(theme.muted_foreground).child(one_line(&item.detail)))
                    .on_click(cx.listener(move |this, _, window, cx| this.pick_menu(i, window, cx)))
            }))
    }

    fn render_search(&self, input: &Entity<InputState>, cx: &mut Context<Self>) -> impl IntoElement {
        let hits = self.hits(cx);
        let theme = cx.theme();
        let count = hits.len();
        let query = self.query(cx);
        let searching = query.chars().count() >= 2 && self.found_for != query;
        let first_body = hits.iter().position(|h| matches!(h, Hit::Message(..)));
        div()
            .id("search-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(black().opacity(if theme.is_dark() { 0.45 } else { 0.18 }))
            .flex()
            .justify_center()
            .items_start()
            .pt(px(96.))
            .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx)))
            .child(
                div()
                    .id("search")
                    .w(px(560.))
                    .max_w(relative(0.92))
                    .p_1p5()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.popover)
                    .shadow_xl()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                        this.search_ix = if this.search_ix == 0 { count.saturating_sub(1) } else { this.search_ix - 1 };
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .capture_action(cx.listener(move |this, _: &MoveDown, _, cx| {
                        this.search_ix = if this.search_ix + 1 >= count { 0 } else { this.search_ix + 1 };
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                        this.close_search(window, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        Input::new(input)
                            .appearance(false)
                            .prefix(Icon::from(IconName::Search).size_4().text_color(theme.muted_foreground))
                            .text_size(look::text(cx)),
                    )
                    .child(div().my_1p5().h(px(1.)).bg(theme.border))
                    .when(hits.is_empty() && !searching && !self.found_error, |d| {
                        d.child(
                            div()
                                .px_3()
                                .py_4()
                                .text_color(theme.muted_foreground)
                                .child(tr!("Tidak ada judul atau isi pesan yang cocok. Coba potongan kata yang lebih pendek.", "No title or message matches. Try a shorter part of the word.")),
                        )
                    })
                    .children(hits.into_iter().enumerate().flat_map(|(i, hit)| {
                        let (s, found) = match &hit {
                            Hit::Topic(s) => (*s, None),
                            Hit::Message(s, found) => (*s, Some(found.preview.clone())),
                        };
                        let session = &self.sessions[s];
                        let header = (first_body == Some(i)).then(|| {
                            div().px_3().pt_2().pb_1().text_xs().text_color(theme.muted_foreground).child(tr!("Isi pesan", "Messages")).into_any_element()
                        });
                        let side = session.channel.clone().or_else(|| {
                            session.handle.as_ref().map(|h| format!("@{}", h.name.trim_start_matches('@')))
                        });
                        let row = list_row(("hit", i), i == self.search_ix, theme)
                            .when(found.is_some(), |d| d.h(px(50.)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(one_line(&session.title)))
                                    .children(found.map(|text| {
                                        div().truncate().text_xs().text_color(theme.muted_foreground).child(highlight(&text, &query, theme.primary))
                                    })),
                            )
                            .children(side.map(|name| div().flex_none().text_color(theme.muted_foreground).child(name)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.pick(hit.clone(), window, cx)
                            }))
                            .into_any_element();
                        header.into_iter().chain([row])
                    }))
                    .when(searching || self.found_error, |d| {
                        d.child(div().px_3().py_2().text_xs().text_color(theme.muted_foreground).child(if searching {
                            tr!("Mencari isi pesan", "Searching messages")
                        } else {
                            tr!("Isi pesan gagal dicari. Ubah katanya untuk mencoba lagi.", "Messages could not be searched. Change the words to try again.")
                        }))
                    }),
            )
    }

    fn render_dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.theme();
        let dialog = self.dialog.as_ref()?;
        let head = |text: String| div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(text);
        let panel = match dialog {
            Dialog::Rename { input, .. } => div()
                .child(head(tr!("Ganti nama topik", "Rename topic").into()))
                .child(div().mt_3().child(Input::new(input).aria_label(tr!("Nama topik", "Topic name")))),
            Dialog::RenameProject { path, input } => div()
                .child(head(tr!("Ganti nama proyek", "Rename project").into()))
                .child(div().mt_2().line_height(relative(1.5)).text_color(theme.muted_foreground).child(trf!(
                    "Hanya nama di daftar yang berubah, foldernya tetap {path}. Kosongkan untuk kembali ke nama folder.",
                    "Only the name in the list changes; the folder stays {path}. Leave empty to use the folder name."
                )))
                .child(div().mt_3().child(Input::new(input).aria_label(tr!("Nama proyek", "Project name")))),
            Dialog::Questions { input } => self.render_questions(input, cx),
            Dialog::MoveJob(form) => self.render_move_job(form, cx),
            Dialog::EditJob(form) => self.render_job_form(form, cx),
            Dialog::Release(release) => self.render_release(release, cx),
            Dialog::Servers(page) => self.render_servers(page, cx),
            Dialog::Folder(page) => self.render_folders(page, cx),
            Dialog::Host { off } => {
                let place = crate::remote::active().map_or_else(|| tr!("komputer ini", "this computer").to_string(), |r| format!("\"{}\"", r.name));
                div()
                    .child(head(if *off { tr!("Matikan nanobot?", "Shut down nanobot?").into() } else { tr!("Mulai ulang nanobot?", "Restart nanobot?").into() }))
                    .child(div().mt_2().line_height(relative(1.5)).text_color(theme.muted_foreground).child(if *off {
                        trf!("Gateway di {place} akan berhenti. Jadwal tidak jalan, dan Signal, Telegram, serta WebUI ikut mati sampai kamu menyalakannya lagi dengan perintah: nanobot gateway", "The gateway on {place} will stop. Schedules will not run, and Signal, Telegram and the WebUI stay off until you start it again with: nanobot gateway")
                    } else {
                        trf!("Gateway di {place} akan terputus sebentar. Semua tugas agent yang sedang berjalan ikut terhenti.", "The gateway on {place} will disconnect briefly. Any agent work in progress will stop.")
                    }))
            }
            Dialog::DeleteMany { topics, skipped } => div()
                .child(head(trf!("Hapus {} topik?", "Delete the selected topics ({})?", topics.len())))
                .child(div().mt_2().text_color(theme.muted_foreground).child(
                    tr!("Seluruh isinya akan hilang dan tidak bisa dikembalikan. Topik yang masih punya jadwal akan dilewati.", "Everything in them will be lost and cannot be restored. Topics that still have schedules are skipped."),
                ))
                .children(topics.iter().take(8).map(|(_, title)| div().mt_1p5().truncate().child(title.clone())))
                .when(topics.len() > 8, |d| {
                    d.child(div().mt_1p5().text_color(theme.muted_foreground).child(trf!("dan {} lagi", "and {} more", topics.len() - 8)))
                })
                .when(*skipped > 0, |d| {
                    d.child(div().mt_3().text_color(theme.muted_foreground).child(trf!("{skipped} percakapan dari aplikasi chat tidak ikut, karena hanya bisa diarsipkan.", "Chat app conversations left out, because they can only be archived: {skipped}."
                    )))
                }),
            Dialog::Pair { who, channel, .. } => div().child(head(tr!("Izinkan orang ini?", "Allow this person?").into())).child(
                div().mt_2().line_height(relative(1.5)).text_color(theme.muted_foreground).child(trf!(
                    "{who} dari {channel} akan bisa mengirim perintah ke nanobot-mu. Izinkan hanya kalau kamu mengenalnya.",
                    "{who} from {channel} will be able to send commands to your nanobot. Only allow people you know."
                )),
            ),
            Dialog::DeleteJob { name, .. } => div().child(head(tr!("Hapus jadwal ini?", "Delete this schedule?").into())).child(
                div()
                    .mt_2()
                    .text_color(theme.muted_foreground)
                    .child(trf!("\"{name}\" tidak akan dijalankan lagi dan tidak bisa dikembalikan. Kalau hanya ingin berhenti sementara, matikan sakelarnya.", "\"{name}\" will not run again and cannot be restored. To pause it instead, turn its switch off.")),
            ),
            Dialog::Delete { title, jobs, .. } => div()
                .child(head(if jobs.is_empty() { tr!("Hapus topik ini?", "Delete this topic?").into() } else { trf!("Hapus juga {} jadwalnya?", "Also delete its schedules ({})?", jobs.len()) }))
                .child(
                    div().mt_2().text_color(theme.muted_foreground).child(if jobs.is_empty() {
                        trf!("Seluruh isi \"{title}\" akan hilang dan tidak bisa dikembalikan. Kalau hanya ingin merapikan daftar, arsipkan saja.", "Everything in \"{title}\" will be lost and cannot be restored. To just tidy the list, archive it instead.")
                    } else {
                        trf!("Jadwal ini menempel pada \"{title}\" dan akan berhenti bersama topiknya:", "These schedules belong to \"{title}\" and will stop with it:")
                    }),
                )
                .children(jobs.iter().map(|job| {
                    div().mt_1p5().truncate().child(if job.name.is_empty() { job.id.clone() } else { job.name.clone() })
                })),
        };
        let confirm = match dialog {
            Dialog::Folder(page) => Button::new("dialog-ok")
                .primary()
                .label(tr!("Pakai folder ini", "Use this folder"))
                .disabled(!page.ready()),
            Dialog::Host { off: true } => Button::new("dialog-ok").danger().label(tr!("Matikan", "Shut down")),
            Dialog::Host { off: false } => Button::new("dialog-ok").primary().label(tr!("Mulai ulang", "Restart")),
            Dialog::Release(Release::New { .. }) => Button::new("dialog-ok").primary().label(tr!("Buka WebUI", "Open WebUI")),
            Dialog::Release(_) | Dialog::Servers(_) => Button::new("dialog-ok").primary().label(tr!("Selesai", "Done")),
            Dialog::EditJob(form) => {
                Button::new("dialog-ok").primary().label(if form.saving { tr!("Menyimpan", "Saving") } else { tr!("Simpan", "Save") }).disabled(form.saving)
            }
            Dialog::DeleteMany { topics, .. } => Button::new("dialog-ok").danger().label(trf!("Hapus {} topik", "Delete selected ({})", topics.len())),
            Dialog::Pair { .. } => Button::new("dialog-ok").primary().label(tr!("Izinkan", "Allow")),
            Dialog::DeleteJob { .. } => Button::new("dialog-ok").danger().label(tr!("Hapus jadwal", "Delete schedule")),
            Dialog::RenameProject { .. } => Button::new("dialog-ok").primary().label(tr!("Simpan", "Save")),
            Dialog::Questions { .. } => Button::new("dialog-ok").primary().label(tr!("Ke yang teratas", "Go to the first")),
            Dialog::MoveJob(form) => Button::new("dialog-ok")
                .primary()
                .label(if form.saving { tr!("Memindahkan", "Moving") } else { tr!("Pindahkan", "Move") })
                .disabled(!form.ready()),
            Dialog::Rename { input, .. } => Button::new("dialog-ok")
                .primary()
                .label(tr!("Simpan", "Save"))
                .disabled(input.read(cx).value().trim().is_empty()),
            Dialog::Delete { jobs, .. } => {
                Button::new("dialog-ok").danger().label(if jobs.is_empty() { tr!("Hapus topik", "Delete topic") } else { tr!("Hapus topik dan jadwal", "Delete topic and schedules") })
            }
        };
        Some(
            div()
                .id("dialog-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .bg(black().opacity(if theme.is_dark() { 0.45 } else { 0.18 }))
                .flex()
                .justify_center()
                .items_start()
                .pt(px(if matches!(dialog, Dialog::EditJob(_) | Dialog::Folder(_) | Dialog::MoveJob(_) | Dialog::Questions { .. }) { 64. } else { 140. }))
                .on_click(cx.listener(|this, _, window, cx| {
                    // Klik di luar tidak boleh membuang isian.
                    if !matches!(this.dialog, Some(Dialog::EditJob(_))) {
                        this.close_dialog(window, cx);
                    }
                }))
                .child(
                    div()
                        .id("dialog")
                        .track_focus(&self.dialog_focus)
                        .w(px(if matches!(dialog, Dialog::EditJob(_) | Dialog::Folder(_) | Dialog::MoveJob(_) | Dialog::Questions { .. }) { 520. } else { 420. }))
                        .max_w(relative(0.92))
                        .p_5()
                        .rounded(theme.radius_lg)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .shadow_xl()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                            this.close_dialog(window, cx);
                            cx.stop_propagation();
                        }))
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                this.close_dialog(window, cx);
                            }
                        }))
                        .child(panel)
                        .child(
                            div()
                                .mt_5()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .when(!matches!(dialog, Dialog::Servers(_) | Dialog::Release(Release::Checking | Release::Current(_) | Release::Unknown(_))), |d| d.child(Button::new("dialog-cancel").ghost().label(tr!("Batal", "Cancel")).on_click(
                                    cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                                )))
                                .child(confirm.on_click(cx.listener(|this, _, window, cx| this.confirm_dialog(window, cx)))),
                        ),
                ),
        )
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let center = || div().flex_1().min_h_0().flex().flex_col().items_center().justify_center().gap_2().px_6();
        if self.loading {
            let bar = |w: f32| div().h(px(12.)).w(relative(w)).rounded(px(4.)).bg(theme.muted);
            return div()
                .flex_1()
                .flex()
                .justify_center()
                .child(
                    div().w_full().max_w(look::COLUMN).px_6().pt_8().flex().flex_col().gap_3()
                        .child(bar(0.7)).child(bar(0.92)).child(bar(0.55)),
                )
                .into_any_element();
        }
        if let Some(message) = &self.load_error {
            let chat = self.current.clone();
            return center()
                .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(tr!("Riwayat topik ini gagal dimuat", "This topic could not be loaded")))
                .child(div().max_w(px(460.)).text_center().text_color(theme.muted_foreground).child(message.clone()))
                .child(Button::new("retry").small().label(tr!("Muat ulang", "Reload")).on_click(cx.listener(move |this, _, window, cx| {
                    this.stash(window, cx);
                    this.current = None;
                    if let Some(chat) = chat.clone() {
                        this.open(chat, window, cx);
                    }
                })))
                .into_any_element();
        }
        if self.transcript.blocks.is_empty() {
            let hint = |key: &'static str, text: &'static str| {
                div().flex().gap_1p5().child(div().text_color(theme.primary).child(key)).child(text)
            };
            let temporary = self.temporary == Temporary::Draft;
            return center()
                .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(
                    if temporary { tr!("Obrolan sementara", "Temporary chat") } else if self.current.is_some() { tr!("Topik ini masih kosong", "This topic is still empty") } else { tr!("Mau mengerjakan apa?", "What are you working on?") },
                ))
                .when(temporary, |d| {
                    d.child(div().max_w(px(440.)).text_center().line_height(relative(1.5)).text_color(theme.muted_foreground).child(
                        tr!("Tidak disimpan ke riwayat, dan hilang begitu kamu pindah topik atau menutup aplikasi. Agent tidak bisa membuat jadwal, tujuan, atau subagent di sini.", "Not saved to history, and gone once you switch topics or close the app. The agent cannot create schedules, goals or subagents here."),
                    ))
                })
                .when(!temporary, |d| d.child(
                    div().flex().flex_wrap().justify_center().gap_4().text_color(theme.muted_foreground)
                        .child(hint("/", tr!("perintah", "commands")))
                        .child(hint("@", tr!("topik dan aplikasi", "topics and apps")))
                        .child(hint("$", "skill"))
                        .child(hint("!", "shell")),
                ))
                .when(self.current.is_none(), |d| {
                    d.child(
                        Button::new("temporary")
                            .ghost()
                            .small()
                            .mt_2()
                            .icon(Icon::from(IconName::MessageCircleDashed))
                            .label(if temporary { tr!("Jadikan topik biasa", "Make it a regular topic") } else { tr!("Obrolan sementara", "Temporary chat") })
                            .disabled(self.opening)
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_temporary(window, cx))),
                    )
                })
                .into_any_element();
        }
        let shell = cx.entity();
        div()
            .flex_1()
            .min_h_0()
            .child(
                MessageScroller::new("transcript", self.scroller.clone(), move |index, window, cx| {
                    shell.update(cx, |this, cx| this.render_block(index, window, cx))
                })
                .with_jump_button_label(tr!("Ke pesan terbaru", "Jump to latest"))
                .with_row_style(StyleRefinement::default().p_0())
                .size_full(),
            )
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().colors;
        let pane = self.owner.is_some();
        let shown = self.shown_panes(window);
        let hidden = self.panes.len() - shown;
        let ratio = if hidden > 0 { 1. / (shown as f32 + 1.) } else { self.ratio };
        let floating = window.viewport_size().width < px(1080.) || pane || !self.panes.is_empty();
        let title = match self.session().filter(|_| !self.on_page()) {
            Some(session) => one_line(&session.title),
            None if self.is_temporary() && !self.on_page() => tr!("Obrolan sementara", "Temporary chat").into(),
            None => SharedString::default(),
        };
        // Terkirim, tetapi belum ada langkah atau teks yang masuk.
        let waiting = !self.on_page() && !self.loading && self.working && matches!(self.transcript.blocks.last(), Some(Block::User { .. }));
        div()
            .size_full()
            .relative()
            .flex()
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_size(px(14.))
            .on_action(cx.listener(Self::new_topic))
            .on_action(cx.listener(Self::open_search))
            // Daftar topik hanya ada di jendela utama.
            .when(!pane, |d| {
                d.on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                    this.sidebar = !this.sidebar;
                    this.hid_sidebar = false;
                    cx.notify();
                }))
            })
            .on_action(cx.listener(|this, _: &PrevQuestion, _, cx| this.jump(false, cx)))
            .on_action(cx.listener(|this, _: &NextQuestion, _, cx| this.jump(true, cx)))
            .on_action(cx.listener(|this, _: &FocusComposer, window, cx| {
                this.composer.update(cx, |s, cx| s.focus(window, cx));
            }))
            .when(self.sidebar && !pane, |d| d.child(self.render_sidebar(cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .when(pane, |d| d.child(self.render_pane_head(title.clone(), cx)))
                    .when(!pane, |d| d.child(
                        TitleBar::new().child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Button::new("sidebar")
                                        .ghost()
                                        .small()
                                        .icon(Icon::from(IconName::PanelLeft))
                                        .tooltip(tr!("Daftar topik (Ctrl B)", "Topic list (Ctrl B)"))
                                        .accessibility_label(tr!("Tampilkan atau sembunyikan daftar topik", "Show or hide the topic list"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.sidebar = !this.sidebar;
                                            cx.notify();
                                        })),
                                )
                                .child(div().min_w_0().truncate().text_color(theme.muted_foreground).child(title))
                                .children(self.session().filter(|_| !self.on_page()).cloned().map(|session| {
                                    let (shell, pinned) = (cx.entity().downgrade(), self.pinned.contains(&session.key));
                                    let partner = self.partner_label(&session.key);
                                    Button::new("topic-menu")
                                        .ghost()
                                        .small()
                                        .icon(Icon::from(IconName::Ellipsis))
                                        .tooltip(tr!("Kelola topik", "Manage topic"))
                                        .accessibility_label(tr!("Kelola topik", "Manage topic"))
                                        .dropdown_menu(move |menu, _, _| Self::topic_menu(menu, shell.clone(), &session, pinned, partner.clone()))
                                }))
                                .child(div().flex_1())
                                .children(self.render_jump(cx))
                                .when(!self.on_page(), |d| d.children(self.render_task_button(cx)))
                                .when(hidden > 0, |d| {
                                    d.child(div().text_xs().text_color(theme.muted_foreground).child(trf!("{hidden} panel tersembunyi", "{hidden} hidden")))
                                })
                                .child(
                                    Button::new("split")
                                        .ghost()
                                        .small()
                                        .icon(Icon::from(IconName::Columns2))
                                        .disabled(!self.fits_pane(window))
                                        .tooltip(if self.fits_pane(window) { tr!("Tambah panel di samping", "Add a panel beside") } else if hidden > 0 { tr!("Lebarkan jendela untuk menampilkan panel lainnya", "Widen the window to show the other panels") } else { tr!("Lebarkan jendela untuk menambah panel", "Widen the window to add a panel") })
                                        .accessibility_label(tr!("Tambah panel", "Add panel"))
                                        .on_click(cx.listener(|this, _, window, cx| this.open_beside(None, window, cx))),
                                ),
                        ),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .flex()
                            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<SplitDrag>, _, cx| {
                                let at = (event.event.position.x - event.bounds.left()) / event.bounds.size.width.max(px(1.));
                                // Di bawah 440 px kotak pesannya tidak muat.
                                let rest = this.panes.len() as f32;
                                let least = (px(linked::PANE) / event.bounds.size.width.max(px(1.))).min(1. / (rest + 1.));
                                this.ratio = at.clamp(least, 1. - least * rest);
                                cx.notify();
                            }))
                            .child(
                                div().flex_1().min_w_0().h_full().flex().flex_col()
                                    .child(if self.jobs.open {
                                        self.render_jobs(cx)
                                    } else if self.library.is_some() {
                                        self.render_library(cx)
                                    } else if self.shelf_open {
                                        self.render_shelf(cx)
                                    } else if self.thread.is_some() {
                                        self.render_thread(cx)
                                    } else {
                                        self.render_body(cx)
                                    })
                                    .children(self.render_status(waiting, cx))
                                    .when(!self.on_page(), |d| d.child(self.render_composer(cx))),
                            )
                            .when(!self.on_page(), |d| d.children(self.render_aside(floating, cx)))
                            .when(self.tasks.open && self.aside.is_none() && !self.on_page() && !self.tasks.list.is_empty(), |d| {
                                d.child(self.render_tasks(floating, cx))
                            })
                            .children(self.panes.clone().into_iter().take(shown).enumerate().map(|(i, pane)| {
                                div()
                                    .relative()
                                    .flex_none()
                                    .w(relative((1. - ratio) / shown as f32))
                                    .h_full()
                                    .border_l_1()
                                    .border_color(theme.border)
                                    .child(pane)
                                    // Panel lain berbagi rata, jadi hanya garis pertama yang digeser.
                                    .when(i == 0, |d| d.child(
                                        div()
                                            .id("split-handle")
                                            .absolute()
                                            .top_0()
                                            .left(px(-4.))
                                            .w(px(8.))
                                            .h_full()
                                            .occlude()
                                            .cursor_col_resize()
                                            .hover(|d| d.bg(theme.primary.opacity(0.35)))
                                            .on_drag(SplitDrag, |_, _, _, cx| cx.new(|_| Empty))
                                            // Klik dua kali membagi rata lagi.
                                            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                                                if event.click_count() > 1 {
                                                    this.ratio = this.share;
                                                    cx.notify();
                                                }
                                            })),
                                    ))
                            })),
                    ),
            )
            .children(self.search.clone().map(|input| self.render_search(&input, cx)))
            .when(self.dialog.is_some(), |d| d.children(self.render_dialog(cx)))
            .children(self.render_viewer(window, cx))
    }
}

/// Garis di antara dua panel sedang digeser.
struct SplitDrag;

const DIFF_LIMIT: usize = 200;
fn offline() -> &'static str {
    tr!("Belum tersambung ke gateway. Pesanmu tetap ada di kotak ini.", "Not connected to the gateway yet. Your message stays in this box.")
}

fn list_row(id: (&'static str, usize), on: bool, theme: &gpui_kit::component::Theme) -> Stateful<Div> {
    let hover = theme.muted;
    div()
        .id(id)
        .h(px(34.))
        .px_3()
        .flex()
        .items_center()
        .gap_3()
        .rounded(theme.radius)
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        .when(on, |d| d.bg(theme.accent))
}

/// `NANOBOT_GUI_ATTACH` berisi berkas yang langsung dilampirkan, dipisah `;`.
/// Dipakai untuk uji, karena dialog berkas tidak bisa diisi otomatis.
fn test_files() -> Vec<Attachment> {
    let mut files = Vec::new();
    for path in std::env::var("NANOBOT_GUI_ATTACH").unwrap_or_default().split(';').filter(|p| !p.is_empty()) {
        let _ = Attachment::from_path(Path::new(path)).and_then(|file| attach::add(&mut files, file));
    }
    files
}

fn media_icon(kind: &str) -> IconName {
    match kind {
        "image" => IconName::Image,
        "video" => IconName::Video,
        _ => IconName::FileText,
    }
}

fn effort_label(value: &str) -> String {
    match value {
        "none" => tr!("Tanpa berpikir", "No thinking"),
        "minimal" => "Minimal",
        "low" => tr!("Rendah", "Low"),
        "medium" => tr!("Sedang", "Medium"),
        "high" => tr!("Tinggi", "High"),
        "xhigh" => tr!("Sangat tinggi", "Very high"),
        "max" => tr!("Maksimal", "Maximum"),
        "adaptive" => tr!("Adaptif", "Adaptive"),
        other => other,
    }
    .to_string()
}

fn thousands(n: i64) -> String {
    let digits = n.max(0).to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(if crate::lang::english() { ',' } else { '.' });
        }
        out.push(c);
    }
    out
}

/// Teks singkat di kotak pesan dan penjelasannya.
fn context_label(tokens: i64, window: i64, cached: Option<i64>) -> (String, String) {
    let cache = cached.map(|p| trf!(", {p}% dari cache", ", {p}% from cache")).unwrap_or_default();
    if window <= 0 {
        let label = trf!("{} token", "{} tokens", thousands(tokens));
        let tip = trf!("Konteks pada panggilan model terakhir{cache}", "Context in the last model call{cache}");
        return (label, tip);
    }
    let percent = tokens * 100 / window;
    let label = if percent == 0 { tr!("Konteks <1%", "Context <1%").into() } else { trf!("Konteks {percent}%", "Context {percent}%") };
    (label, trf!("{} dari {} token terpakai{cache}", "{} of {} tokens used{cache}", thousands(tokens), thousands(window)))
}

/// Tebalkan kemunculan pertama kata yang dicari.
fn highlight(text: &str, query: &str, color: Hsla) -> StyledText {
    let (low, query) = (text.to_lowercase(), query.to_lowercase());
    // Pengecilan huruf bisa menggeser posisi byte; kalau begitu tanpa sorotan.
    let range = (low.len() == text.len())
        .then(|| low.find(&query))
        .flatten()
        .map(|at| at..at + query.len())
        .filter(|r| !query.is_empty() && text.is_char_boundary(r.start) && text.is_char_boundary(r.end));
    let style = HighlightStyle { color: Some(color), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
    StyledText::new(text.to_string()).with_highlights(range.map(|r| (r, style)))
}

fn one_line(text: &str) -> SharedString {
    text.split_whitespace().collect::<Vec<_>>().join(" ").into()
}

fn project_group(session: &SessionSummary) -> SharedString {
    if session.channel.is_some() {
        return tr!("Aplikasi chat", "Chat apps").into();
    }
    match session.workspace_scope.as_ref().map(WorkspaceScope::name) {
        Some(name) if !name.is_empty() => name.into(),
        _ => tr!("Tanpa proyek", "No project").into(),
    }
}

fn age_group(updated: Option<&str>, today: chrono::NaiveDate) -> &'static str {
    let day = updated.and_then(|t| t.get(..10)).and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    match day.map(|d| (today - d).num_days()) {
        Some(n) if n <= 0 => tr!("Hari ini", "Today"),
        Some(1) => tr!("Kemarin", "Yesterday"),
        Some(n) if n < 7 => tr!("Minggu ini", "This week"),
        Some(n) if n < 31 => tr!("Bulan ini", "This month"),
        _ => tr!("Lebih lama", "Older"),
    }
}

fn duration(ms: i64) -> String {
    let s = (ms + 500) / 1000;
    match s {
        0 => tr!("kurang dari 1 dtk", "under 1 s").into(),
        1..=59 => trf!("{s} dtk", "{s} s"),
        60..=3599 => trf!("{} mnt {} dtk", "{} min {} s", s / 60, s % 60),
        _ => trf!("{} jam {} mnt", "{} hr {} min", s / 3600, s % 3600 / 60),
    }
}

pub(crate) fn gateway_error(detail: Option<&str>, reason: Option<&str>) -> String {
    match reason {
        Some("chat_running") => tr!("Tunggu giliran ini selesai sebelum mengubah akses.", "Wait for this turn to finish before changing access.").into(),
        Some("project_locked") => tr!("Proyek topik ini sudah terkunci. Buat topik baru untuk proyek lain.", "This topic's project is locked. Start a new topic for another project.").into(),
        Some(why) if detail == Some("attachment_rejected") => trf!("Lampiran ditolak gateway: {why}", "The gateway rejected the attachment: {why}"),
        _ if detail == Some("temporary_chat_command_rejected") => tr!("Di obrolan sementara hanya /model dan /stop yang bisa dipakai.", "Only /model and /stop work in a temporary chat.").into(),
        _ if detail == Some("temporary_chat_unavailable") => tr!("Obrolan sementara ini sudah tidak ada. Mulai topik baru.", "This temporary chat is gone. Start a new topic.").into(),
        _ => trf!("Gateway menolak permintaan: {}", "The gateway rejected the request: {}", detail.or(reason).unwrap_or(tr!("tanpa keterangan", "no reason given"))),
    }
}

fn verb(tool: &str) -> SharedString {
    match tool {
        "read_file" => tr!("Membaca", "Reading").into(),
        "write_file" => tr!("Menulis", "Writing").into(),
        "edit_file" | "apply_patch" => tr!("Mengubah", "Editing").into(),
        "list_dir" => tr!("Melihat folder", "Listing folder").into(),
        "exec" => tr!("Menjalankan", "Running").into(),
        "exec_session" | "write_stdin" => tr!("Memantau proses", "Watching process").into(),
        "grep" | "find_files" | "glob" | "search_sessions" => tr!("Mencari", "Searching").into(),
        "web_search" => tr!("Mencari di web", "Searching the web").into(),
        "tool_search" => tr!("Mencari alat", "Finding tools").into(),
        "message" => tr!("Mengirim pesan", "Sending message").into(),
        "web_fetch" => tr!("Membuka", "Opening").into(),
        "spawn" => tr!("Memulai subagent", "Starting subagent").into(),
        other => other.strip_prefix("mcp_").unwrap_or(other).replace('_', " ").into(),
    }
}

fn tool_icon(tool: &str) -> IconName {
    match tool {
        "read_file" => IconName::FileText,
        "write_file" | "edit_file" | "apply_patch" => IconName::FilePen,
        "list_dir" => IconName::Folder,
        "exec" | "exec_session" | "write_stdin" => IconName::Terminal,
        "grep" | "find_files" | "glob" | "search_sessions" => IconName::Search,
        "web_search" | "web_fetch" => IconName::Globe,
        "spawn" => IconName::Bot,
        _ => IconName::Wrench,
    }
}

fn step_label(step: &Step) -> String {
    if step.is_thought() {
        tr!("Berpikir", "Thinking").into()
    } else if step.is_narration() {
        one_line(&step.text).to_string()
    } else {
        format!("{} {}", verb(&step.tool), one_line(&step.text)).trim_end().to_string()
    }
}

#[cfg(test)]
mod tests {
    // `gpui_kit::*` membawa makro `test` sendiri, jadi jangan impor semuanya.
    use super::{age_group, duration, context_label};

    #[test]
    fn groups_by_local_day() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        assert_eq!(age_group(Some("2026-12-25T01:00:00"), today), "Hari ini");
        assert_eq!(age_group(Some("2026-12-24T23:59:00"), today), "Kemarin");
        assert_eq!(age_group(Some("2026-12-20T10:00:00"), today), "Minggu ini");
        assert_eq!(age_group(None, today), "Lebih lama");
    }

    #[test]
    fn context_reads_naturally() {
        assert_eq!(context_label(24725, 1_000_000, Some(98)).0, "Konteks 2%");
        assert_eq!(context_label(24725, 1_000_000, Some(98)).1, "24.725 dari 1.000.000 token terpakai, 98% dari cache");
        assert_eq!(context_label(900, 0, None).0, "900 token");
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(duration(4200), "4 dtk");
        assert_eq!(duration(72_000), "1 mnt 12 dtk");
    }
}
