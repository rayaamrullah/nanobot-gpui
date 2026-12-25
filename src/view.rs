//! Jendela utama: sidebar topik, transkrip, dan kotak pesan.

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    input::{Enter, Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp, Textarea, TextareaState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
    message_scroller::{MessageScroller, MessageScrollerState},
    spinner::Spinner,
    text::{TextView, TextViewState, TextViewStyle},
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, TitleBar,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tokio::sync::mpsc::UnboundedSender;

use crate::activity::diff_lines;
use crate::history::SessionSummary;
use crate::look;
use crate::session_ops::OwnedJob;
use crate::menus::{self, MenuData, MenuItem, MenuKind};
use crate::protocol::{InboundEvent, WorkspaceScope};
use crate::transcript::{Block, Change, Step, StepState, Steps, Transcript};
use crate::worker::{self, Cmd, Models, UiEvent};
use crate::workspace::Choice;
use crate::{FocusComposer, NewTopic, SearchTopics, ToggleSidebar};

enum Link {
    Connecting,
    Online,
    Offline(String),
}

enum SideRow {
    Header(&'static str),
    Topic(usize),
}

/// Dialog di atas jendela.
enum Dialog {
    Rename { key: String, input: Entity<InputState> },
    /// `jobs` terisi kalau gateway menahan penghapusan karena jadwal.
    Delete { key: String, title: SharedString, jobs: Vec<OwnedJob> },
}

pub struct Shell {
    tx: UnboundedSender<Cmd>,
    link: Link,
    sessions: Vec<SessionSummary>,
    pinned: Vec<String>,
    rows: Vec<SideRow>,
    sidebar: bool,

    current: Option<String>,
    /// Topik baru sudah dikirim tetapi gateway belum memberi nomor.
    opening: bool,
    loading: bool,
    load_error: Option<String>,
    /// Kursor pesan yang lebih lama, dan apakah sedang dimuat.
    older: Option<String>,
    loading_older: bool,
    working: bool,
    /// Topik dibuka saat agent sedang bekerja: event bisa terlewat atau dobel,
    /// jadi riwayatnya dimuat ulang saat giliran itu selesai.
    joined_midway: bool,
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

    search: Option<Entity<InputState>>,
    search_ix: usize,
    error: Option<String>,
    /// Kunci dan judul topik yang baru diarsipkan, untuk diurungkan.
    archived: Option<(String, SharedString)>,
    dialog: Option<Dialog>,
    dialog_focus: FocusHandle,
    _subs: Vec<Subscription>,
    _dialog_sub: Option<Subscription>,
    _search_sub: Option<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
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

        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(true)
                .placeholder("Tulis pesan")
        });
        composer.update(cx, |state, cx| state.focus(window, cx));
        let subs = vec![
            cx.subscribe_in(&composer, window, Self::on_composer),
            cx.observe_window_appearance(window, |_, window, cx| look::apply(Some(window), cx)),
        ];
        Self {
            tx,
            link: Link::Connecting,
            sessions: Vec::new(),
            pinned: Vec::new(),
            rows: Vec::new(),
            sidebar: true,
            current: None,
            opening: false,
            loading: false,
            load_error: None,
            older: None,
            loading_older: false,
            working: false,
            joined_midway: false,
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
            search: None,
            search_ix: 0,
            error: None,
            archived: None,
            dialog: None,
            dialog_focus: cx.focus_handle(),
            _dialog_sub: None,
            _subs: subs,
            _search_sub: None,
        }
    }

    fn cmd(&mut self, cmd: Cmd) {
        if self.tx.send(cmd).is_err() {
            self.error = Some("Proses jaringan berhenti. Tutup lalu buka lagi aplikasinya.".into());
        }
    }

    // ------------------------------------------------------------ event

    fn on_event(&mut self, event: UiEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            UiEvent::Connected => {
                self.link = Link::Online;
                self.joined_midway = false;
                if self.error.as_deref() == Some(OFFLINE) {
                    self.error = None;
                }
                self.opening = false;
                if let Some(chat) = self.current.clone() {
                    self.cmd(Cmd::Open(chat));
                } else if let Ok(chat) = std::env::var("NANOBOT_GUI_OPEN") {
                    self.open(chat, window, cx);
                }
            }
            UiEvent::Disconnected(reason) => {
                self.link = Link::Offline(reason);
                self.opening = false;
                self.working = false;
                self.transcript.settle();
                self.sync(0, cx);
            }
            UiEvent::Sessions { list, pinned } => {
                self.sessions = list;
                self.pinned = pinned;
                self.rebuild_rows();
            }
            UiEvent::Opened(chat_id) => {
                self.current = Some(chat_id);
                self.opening = false;
                self.working = true;
            }
            UiEvent::History { chat_id, page } => {
                if self.current.as_deref() == Some(chat_id.as_str()) {
                    self.loading = false;
                    self.working = page.active;
                    self.joined_midway = page.active;
                    self.older = page.older;
                    self.loading_older = false;
                    self.transcript = self.history(&page.events, page.active);
                    self.reset(cx);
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
                self.rebuild_rows();
            }
            UiEvent::DeleteBlocked { key, jobs } => {
                let title = self.sessions.iter().find(|s| s.key == key).map(|s| one_line(&s.title)).unwrap_or_default();
                self.dialog = Some(Dialog::Delete { key, title, jobs });
                self.dialog_focus.focus(window, cx);
            }
            UiEvent::Forked(chat_id) => self.open(chat_id, window, cx),
            UiEvent::HistoryFailed { chat_id, message } => {
                if self.current.as_deref() == Some(chat_id.as_str()) {
                    self.loading = false;
                    self.load_error = Some(message);
                }
            }
            UiEvent::Inbound(event) => self.on_inbound(event, cx),
            UiEvent::Menus(data) => self.menu_data = data,
            UiEvent::Models(models) => self.models = models,
            UiEvent::Projects { choices, path, access } => {
                self.projects = choices;
                if !self.draft_changed {
                    self.draft_scope = WorkspaceScope { project_path: path, access_mode: access, project_name: String::new() };
                }
            }
            UiEvent::Error(message) => {
                self.error = Some(message);
                self.archived = None;
                self.opening = false;
            }
        }
    }

    fn on_inbound(&mut self, event: InboundEvent, cx: &mut Context<Self>) {
        let chat = match &event {
            InboundEvent::UserMessage { chat_id, .. }
            | InboundEvent::Delta { chat_id, .. }
            | InboundEvent::StreamEnd { chat_id, .. }
            | InboundEvent::Message { chat_id, .. }
            | InboundEvent::FileEdit { chat_id, .. }
            | InboundEvent::MessageAccepted { chat_id, .. }
            | InboundEvent::SessionUpdated { chat_id, .. }
            | InboundEvent::TurnEnd { chat_id, .. } => Some(chat_id.as_str()),
            _ => None,
        };
        // Gateway mengirim event semua chat yang pernah dibuka koneksi ini.
        if chat.is_some_and(|c| !c.is_empty() && Some(c) != self.current.as_deref()) {
            return;
        }
        match &event {
            InboundEvent::MessageAccepted { .. } => self.working = true,
            InboundEvent::TurnEnd { .. } => {
                self.working = false;
                if std::mem::take(&mut self.joined_midway) {
                    if let Some(chat) = self.current.clone() {
                        self.cmd(Cmd::Open(chat));
                    }
                }
            }
            InboundEvent::Error { detail, reason } => {
                self.error = Some(gateway_error(detail.as_deref(), reason.as_deref()));
                self.opening = false;
            }
            // Percakapan aplikasi chat tidak dialirkan ke sini; isinya dibaca
            // lagi setelah gateway menyimpannya.
            InboundEvent::SessionUpdated { scope: Some(scope), .. }
                if scope == "thread" && !self.working && self.session().is_some_and(|s| s.channel.is_some()) =>
            {
                if let Some(chat) = self.current.clone() {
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
        if self.current.as_deref() != Some(chat_id.as_str()) {
            self.current = Some(chat_id.clone());
            self.older = None;
            self.loading_older = false;
            self.transcript = Transcript::default();
            self.reset(cx);
            self.working = false;
            self.loading = true;
            self.load_error = None;
            self.error = None;
            self.cmd(Cmd::Open(chat_id));
        }
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn new_topic(&mut self, _: &NewTopic, window: &mut Window, cx: &mut Context<Self>) {
        self.close_search(window, cx);
        self.current = None;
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
        if text.is_empty() || self.opening || self.loading {
            return;
        }
        if !matches!(self.link, Link::Online) {
            self.error = Some(OFFLINE.into());
            cx.notify();
            return;
        }
        self.error = None;
        let refs = menus::references(&text, self.menu_data.items(MenuKind::Mention));
        match self.current.clone() {
            Some(chat_id) => self.cmd(Cmd::Send { chat_id, text: text.clone(), refs }),
            None => {
                self.opening = true;
                let scope = self.draft_changed.then(|| self.draft_scope.clone());
                self.cmd(Cmd::SendNew { text: text.clone(), refs, scope });
            }
        }
        self.working = true;
        if let Change::From(first) = self.transcript.push_user(&text) {
            self.sync(first, cx);
        }
        self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
        self.composer.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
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
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Cari topik"));
        input.update(cx, |s, cx| s.focus(window, cx));
        self._search_sub = Some(cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                this.search_ix = 0;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                let hits = this.hits(cx);
                if let Some(chat) = hits.get(this.search_ix).map(|&i| this.sessions[i].chat_id.clone()) {
                    this.open(chat, window, cx);
                }
            }
            _ => {}
        }));
        self.search = Some(input);
        self.search_ix = 0;
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            self._search_sub = None;
            self.composer.update(cx, |s, cx| s.focus(window, cx));
            cx.notify();
        }
    }

    /// Setiap kata harus ada di judul atau nama topik.
    fn hits(&self, cx: &App) -> Vec<usize> {
        let Some(input) = &self.search else { return Vec::new() };
        let query = input.read(cx).value().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        self.sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                let handle = s.handle.as_ref().map(|h| h.name.as_str()).unwrap_or("");
                let hay = format!("{} @{handle}", s.title).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .map(|(i, _)| i)
            .take(9)
            .collect()
    }

    // --------------------------------------------------------- sidebar

    fn archive(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|s| s.key == key) else { return };
        let title = one_line(&session.title);
        if self.current.as_deref() == Some(session.chat_id.as_str()) {
            self.new_topic(&NewTopic, window, cx);
        }
        self.archived = Some((key.clone(), title));
        self.cmd(Cmd::Archive(key, true));
        cx.notify();
    }

    fn ask_rename(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|s| s.key == key) else { return };
        let title = one_line(&session.title);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Nama topik"));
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

    fn ask_delete(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|s| s.key == key) else { return };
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
            Some(Dialog::Delete { key, jobs, .. }) => {
                let cmd = Cmd::Delete { key: key.clone(), jobs: jobs.iter().map(|j| j.id.clone()).collect() };
                self.cmd(cmd);
            }
            None => return,
        }
        self.close_dialog(window, cx);
    }

    /// Cabangkan topik; `at` blok terakhir yang ikut, atau seluruh topik.
    fn fork(&mut self, chat_id: String, at: Option<usize>, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|s| s.chat_id == chat_id) else { return };
        let title = format!("Cabang: {}", one_line(&session.title));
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
    fn topic_menu(menu: PopupMenu, shell: WeakEntity<Self>, session: &SessionSummary, pinned: bool) -> PopupMenu {
        let item = |label: &'static str, act: fn(&mut Self, &SessionSummary, &mut Window, &mut Context<Self>)| {
            let (shell, session) = (shell.clone(), session.clone());
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                let _ = shell.update(cx, |this, cx| act(this, &session, window, cx));
            })
        };
        let menu = if pinned {
            menu.item(item("Lepas sematan", |this, s, _, _| this.cmd(Cmd::Pin(s.key.clone(), false))))
        } else {
            menu.item(item("Sematkan", |this, s, _, _| this.cmd(Cmd::Pin(s.key.clone(), true))))
        };
        let menu = menu.item(item("Ganti nama", |this, s, window, cx| this.ask_rename(s.key.clone(), window, cx)));
        // Gateway menolak mencabangkan dan menghapus percakapan aplikasi chat.
        let own = session.channel.is_none();
        let menu = if own {
            menu.item(item("Cabangkan", |this, s, _, cx| this.fork(s.chat_id.clone(), None, cx)))
        } else {
            menu
        };
        let menu = menu.item(item("Arsipkan", |this, s, window, cx| this.archive(s.key.clone(), window, cx)));
        if own {
            menu.separator().item(item("Hapus", |this, s, window, cx| this.ask_delete(s.key.clone(), window, cx)))
        } else {
            menu
        }
    }

    fn rebuild_rows(&mut self) {
        let today = chrono::Local::now().date_naive();
        let mut rows = Vec::new();
        let mut group = "";
        let mut push = |rows: &mut Vec<SideRow>, name: &'static str, index| {
            if group != name {
                rows.push(SideRow::Header(name));
                group = name;
            }
            rows.push(SideRow::Topic(index));
        };
        for (i, s) in self.sessions.iter().enumerate() {
            if self.pinned.contains(&s.key) {
                push(&mut rows, "Disematkan", i);
            }
        }
        for (i, s) in self.sessions.iter().enumerate() {
            if !self.pinned.contains(&s.key) {
                push(&mut rows, age_group(s.updated_at.as_deref(), today), i);
            }
        }
        self.rows = rows;
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        match &self.rows[index] {
            SideRow::Header(name) => div()
                .h(px(34.))
                .px_4()
                .flex()
                .items_end()
                .pb_1p5()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(*name)
                .into_any_element(),
            SideRow::Topic(i) => {
                let session = &self.sessions[*i];
                let active = self.current.as_deref() == Some(session.chat_id.as_str());
                let chat = session.chat_id.clone();
                let key = session.key.clone();
                let pinned = self.pinned.contains(&key);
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
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                                    .child(one_line(&session.title)),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| this.open(chat.clone(), window, cx)))
                            .children(session.channel.clone().map(|name| {
                                div().flex_none().pl_2().text_xs().text_color(theme.muted_foreground).child(name)
                            }))
                            .context_menu({
                                let session = session.clone();
                                move |menu, _, _| Self::topic_menu(menu, shell.clone(), &session, pinned)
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
                        action("new", IconName::SquarePen, "Topik baru", "Ctrl N")
                            .on_click(cx.listener(|this, _, window, cx| this.new_topic(&NewTopic, window, cx))),
                    )
                    .child(
                        action("find", IconName::Search, "Cari", "Ctrl K")
                            .on_click(cx.listener(|this, _, window, cx| this.open_search(&SearchTopics, window, cx))),
                    ),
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
            .child(self.render_link(cx))
    }

    fn render_link(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (color, label, reason) = match &self.link {
            Link::Online => return div().into_any_element(),
            Link::Connecting => (theme.muted_foreground, "Menyambung ke gateway", None),
            Link::Offline(reason) => (theme.danger, "Terputus, mencoba lagi", Some(reason.clone())),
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
        let Some(block) = self.transcript.blocks.get(index) else { return div().into_any_element() };
        let theme = cx.theme();
        let can_fork = !self.working && self.session().is_some_and(|s| s.channel.is_none());
        let older = (index == 0 && self.older.is_some()).then(|| {
            div().pt_3().flex().justify_center().child(
                Button::new("older")
                    .ghost()
                    .small()
                    .text_color(theme.muted_foreground)
                    .label(if self.loading_older { "Memuat pesan lama" } else { "Muat pesan lama" })
                    .disabled(self.loading_older)
                    .on_click(cx.listener(|this, _, _, cx| this.load_older(cx))),
            )
        });
        let body = match block {
            Block::User(text) => div()
                .pt_5()
                .flex()
                .justify_end()
                .child(
                    div()
                        .max_w(relative(0.82))
                        .px_4()
                        .py_2p5()
                        .rounded(theme.radius_lg)
                        .bg(theme.muted)
                        .text_size(look::TEXT)
                        .line_height(relative(1.55))
                        .child(text.clone()),
                )
                .into_any_element(),
            Block::Steps(steps) => self.render_steps(index, steps, cx).into_any_element(),
            Block::Answer { text, streaming } => {
                let Some(state) = self.texts.get(index).and_then(Option::as_ref) else {
                    return div().into_any_element();
                };
                let style = TextViewStyle {
                    heading_base_font_size: look::TEXT,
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
                    .group("answer")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        TextView::new(state)
                            .style(style)
                            .selectable(true)
                            .stream_fade(true)
                            .text_size(look::TEXT)
                            .line_height(relative(1.65))
                            .code_block_actions(|code, _, _| {
                                Clipboard::new("copy-code").tooltip("Salin kode").value(code.code())
                            }),
                    )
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
                                .child(Clipboard::new(("copy", index)).tooltip("Salin jawaban").value(text.clone()))
                                .when(can_fork && self.transcript.closes_turn(index), |d| {
                                    d.child(
                                        Button::new(("fork", index))
                                            .ghost()
                                            .xsmall()
                                            .icon(Icon::from(IconName::GitBranch))
                                            .tooltip("Cabangkan dari sini")
                                            .accessibility_label("Cabangkan dari sini")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(chat) = this.current.clone() {
                                                    this.fork(chat, Some(index), cx);
                                                }
                                            })),
                                    )
                                }),
                        )
                    })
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
            .child(div().w_full().max_w(look::COLUMN).px_6().py_1p5().children(older).child(body))
            .into_any_element()
    }

    fn render_steps(&self, index: usize, steps: &Steps, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let hover = theme.muted;
        // Begitu jawaban mulai ditulis di bawahnya, langkahnya sudah selesai.
        let live = steps.running && self.working && index + 1 == self.transcript.blocks.len();
        let label = if live {
            steps.items.last().map(step_label).unwrap_or_else(|| "Bekerja".into())
        } else {
            let mut parts = vec![match steps.tool_count() {
                0 => "Catatan proses".to_string(),
                n => format!("{n} langkah"),
            }];
            if let Some(ms) = steps.latency_ms.filter(|ms| *ms > 0) {
                parts.push(duration(ms));
            }
            parts.join(" · ")
        };
        let failed = steps.failed_count();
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
                                let icon = if steps.open { IconName::ChevronDown } else { IconName::ChevronRight };
                                d.child(Icon::from(icon).size_4())
                            }
                        })
                        .child(div().min_w_0().truncate().child(label))
                        .when(failed > 0 && !live, |d| {
                            d.child(div().flex_none().text_color(theme.danger).child(format!("{failed} gagal")))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(Block::Steps(steps)) = this.transcript.blocks.get_mut(index) {
                                steps.open = !steps.open;
                            }
                            this.remeasure(index, cx);
                        })),
                ),
            )
            .when(steps.open, |d| {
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
        let expandable = step.diff.is_some() || step.error.is_some();
        let hover = theme.muted;
        let (icon, tint) = match step.state {
            StepState::Failed => (IconName::X, theme.danger),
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
                    .child(div().flex_none().child(verb(&step.tool)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(12.5))
                            .text_color(theme.muted_foreground)
                            .child(step.text.clone()),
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
            .when(step.open, |d| {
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
                                    div().px_3().text_color(theme.muted_foreground).child(format!("{hidden} baris lagi tidak ditampilkan"))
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

    fn session(&self) -> Option<&SessionSummary> {
        let current = self.current.as_deref()?;
        self.sessions.iter().find(|s| s.chat_id == current)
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
        let empty = self.composer.read(cx).value().trim().is_empty();
        let full = !matches!(scope.access_mode.as_str(), "restricted" | "");

        let project = {
            let (shell, choices, path) = (shell.clone(), self.projects.clone(), scope.project_path.clone());
            Button::new("project")
                .ghost()
                .text_color(theme.muted_foreground)
                .small()
                .icon(Icon::from(IconName::Folder))
                .label(if scope.project_path.is_empty() { "Proyek".into() } else { scope.name() })
                .disabled(self.current.is_some())
                .tooltip(if self.current.is_some() {
                    "Proyek terkunci setelah topik dimulai".to_string()
                } else {
                    scope.project_path.clone()
                })
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                    for choice in &choices {
                        let (shell, choice, on) = (shell.clone(), choice.clone(), choice.path.eq_ignore_ascii_case(&path));
                        menu = menu.item(PopupMenuItem::new(choice.name.clone()).checked(on).on_click(move |_, _, cx| {
                            let _ = shell.update(cx, |this, cx| {
                                this.draft_scope.project_path = choice.path.clone();
                                this.draft_scope.project_name = choice.name.clone();
                                this.draft_changed = true;
                                cx.notify();
                            });
                        }));
                    }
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
                    "" => "Akses",
                    "restricted" => "Terbatas",
                    _ => "Akses penuh",
                })
                .disabled(self.working || scope.access_mode.is_empty())
                .tooltip("Berkas mana yang boleh disentuh agent")
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                    let (a, b) = (shell.clone(), shell.clone());
                    menu.item(PopupMenuItem::new("Terbatas pada folder proyek").checked(!full).on_click(move |_, _, cx| {
                        let _ = a.update(cx, |this, cx| this.set_access("restricted", cx));
                    }))
                    .item(PopupMenuItem::new("Akses penuh ke komputer").checked(full).on_click(move |_, _, cx| {
                        let _ = b.update(cx, |this, cx| this.set_access("full", cx));
                    }))
                })
        };
        let model = {
            let (shell, models) = (shell, self.models.clone());
            Button::new("model")
                .ghost()
                .text_color(theme.muted_foreground)
                .small()
                .label(if models.current.is_empty() { "Model".to_string() } else { models.current.clone() })
                .dropdown_caret(true)
                .tooltip("Model untuk semua topik")
                .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
                    for (name, id) in &models.presets {
                        let (shell, name) = (shell.clone(), name.clone());
                        let label = if id.is_empty() || id.ends_with(name.as_str()) { name.clone() } else { format!("{name}  ({id})") };
                        menu = menu.item(PopupMenuItem::new(label).checked(name == models.current).on_click(move |_, _, cx| {
                            let _ = shell.update(cx, |this, _| this.cmd(Cmd::SetModel(name.clone())));
                        }));
                    }
                    menu
                })
        };
        let channel = self.session().and_then(|s| s.channel.clone());
        let send = if self.working && empty {
            Button::new("stop")
                .small()
                .icon(Icon::from(IconName::Square))
                .tooltip("Hentikan")
                .accessibility_label("Hentikan")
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
                .tooltip("Kirim (Enter)")
                .accessibility_label("Kirim")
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
                            .child(div().flex_1().min_w_0().truncate().child(format!("\"{title}\" diarsipkan")))
                            .child(Button::new("undo").ghost().small().label("Urungkan").on_click(cx.listener(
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
                                    .accessibility_label("Tutup pemberitahuan")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.archived = None;
                                        cx.notify();
                                    })),
                            )
                    }))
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
                                    .accessibility_label("Tutup pesan")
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
                            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                                if !this.menu.is_empty() {
                                    this.menu.clear();
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }))
                            .child(Textarea::new(&self.composer).appearance(false).bordered(false).text_size(look::TEXT).aria_label("Pesan"))
                            .child(
                                div()
                                    .mt_1()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_color(theme.muted_foreground)
                                    .map(|d| match channel {
                                        // Proyek dan aksesnya milik gateway, tidak bisa diubah dari sini.
                                        Some(name) => d.child(
                                            div().pl_2().text_xs().child(format!("Balasan hanya muncul di sini, tidak terkirim ke {name}")),
                                        ),
                                        None => d.child(project).child(access),
                                    })
                                    .child(div().flex_1())
                                    .child(model)
                                    .child(send),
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
                            .text_size(look::TEXT),
                    )
                    .child(div().my_1p5().h(px(1.)).bg(theme.border))
                    .when(hits.is_empty(), |d| {
                        d.child(
                            div()
                                .px_3()
                                .py_4()
                                .text_color(theme.muted_foreground)
                                .child("Tidak ada judul yang cocok. Coba satu kata saja, atau nama topik seperti @dova."),
                        )
                    })
                    .children(hits.into_iter().enumerate().map(|(i, s)| {
                        let session = &self.sessions[s];
                        let chat = session.chat_id.clone();
                        list_row(("hit", i), i == self.search_ix, theme)
                            .child(div().flex_1().min_w_0().truncate().child(one_line(&session.title)))
                            .children(session.handle.as_ref().map(|h| {
                                div().flex_none().text_color(theme.muted_foreground).child(format!("@{}", h.name.trim_start_matches('@')))
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open(chat.clone(), window, cx)
                            }))
                    })),
            )
    }

    fn render_dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.theme();
        let dialog = self.dialog.as_ref()?;
        let head = |text: String| div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(text);
        let panel = match dialog {
            Dialog::Rename { input, .. } => div()
                .child(head("Ganti nama topik".into()))
                .child(div().mt_3().child(Input::new(input).aria_label("Nama topik"))),
            Dialog::Delete { title, jobs, .. } => div()
                .child(head(if jobs.is_empty() { "Hapus topik ini?".into() } else { format!("Hapus juga {} jadwalnya?", jobs.len()) }))
                .child(
                    div().mt_2().text_color(theme.muted_foreground).child(if jobs.is_empty() {
                        format!("Seluruh isi \"{title}\" akan hilang dan tidak bisa dikembalikan. Kalau hanya ingin merapikan daftar, arsipkan saja.")
                    } else {
                        format!("Jadwal ini menempel pada \"{title}\" dan akan berhenti bersama topiknya:")
                    }),
                )
                .children(jobs.iter().map(|job| {
                    div().mt_1p5().truncate().child(if job.name.is_empty() { job.id.clone() } else { job.name.clone() })
                })),
        };
        let confirm = match dialog {
            Dialog::Rename { input, .. } => Button::new("dialog-ok")
                .primary()
                .label("Simpan")
                .disabled(input.read(cx).value().trim().is_empty()),
            Dialog::Delete { jobs, .. } => {
                Button::new("dialog-ok").danger().label(if jobs.is_empty() { "Hapus topik" } else { "Hapus topik dan jadwal" })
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
                .pt(px(140.))
                .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
                .child(
                    div()
                        .id("dialog")
                        .track_focus(&self.dialog_focus)
                        .w(px(420.))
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
                                .child(Button::new("dialog-cancel").ghost().label("Batal").on_click(
                                    cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                                ))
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
                .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child("Riwayat topik ini gagal dimuat"))
                .child(div().max_w(px(460.)).text_center().text_color(theme.muted_foreground).child(message.clone()))
                .child(Button::new("retry").small().label("Muat ulang").on_click(cx.listener(move |this, _, window, cx| {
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
            return center()
                .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(
                    if self.current.is_some() { "Topik ini masih kosong" } else { "Mau mengerjakan apa?" },
                ))
                .child(
                    div().flex().flex_wrap().justify_center().gap_4().text_color(theme.muted_foreground)
                        .child(hint("/", "perintah"))
                        .child(hint("@", "topik dan aplikasi"))
                        .child(hint("$", "skill")),
                )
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
                .with_jump_button_label("Ke pesan terbaru")
                .with_row_style(StyleRefinement::default().p_0())
                .size_full(),
            )
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().colors;
        let title = match self.session() {
            Some(session) => one_line(&session.title),
            None => SharedString::default(),
        };
        // Terkirim, tetapi belum ada langkah atau teks yang masuk.
        let waiting = self.working && matches!(self.transcript.blocks.last(), Some(Block::User(_)));
        div()
            .size_full()
            .relative()
            .flex()
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_size(px(14.))
            .on_action(cx.listener(Self::new_topic))
            .on_action(cx.listener(Self::open_search))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar = !this.sidebar;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FocusComposer, window, cx| {
                this.composer.update(cx, |s, cx| s.focus(window, cx));
            }))
            .when(self.sidebar, |d| d.child(self.render_sidebar(cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(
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
                                        .tooltip("Daftar topik (Ctrl B)")
                                        .accessibility_label("Tampilkan atau sembunyikan daftar topik")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.sidebar = !this.sidebar;
                                            cx.notify();
                                        })),
                                )
                                .child(div().min_w_0().truncate().text_color(theme.muted_foreground).child(title))
                                .children(self.session().cloned().map(|session| {
                                    let (shell, pinned) = (cx.entity().downgrade(), self.pinned.contains(&session.key));
                                    Button::new("topic-menu")
                                        .ghost()
                                        .small()
                                        .icon(Icon::from(IconName::Ellipsis))
                                        .tooltip("Kelola topik")
                                        .accessibility_label("Kelola topik")
                                        .dropdown_menu(move |menu, _, _| Self::topic_menu(menu, shell.clone(), &session, pinned))
                                })),
                        ),
                    )
                    .child(self.render_body(cx))
                    .when(waiting, |d| {
                        d.child(
                            div().w_full().flex().justify_center().pb_2().child(
                                div().w_full().max_w(look::COLUMN).px_6().flex().items_center().gap_2()
                                    .text_color(theme.muted_foreground)
                                    .child(Spinner::new().small().color(theme.primary))
                                    .child("Memikirkan jawaban"),
                            ),
                        )
                    })
                    .child(self.render_composer(cx)),
            )
            .children(self.search.clone().map(|input| self.render_search(&input, cx)))
            .when(self.dialog.is_some(), |d| d.children(self.render_dialog(cx)))
    }
}

const DIFF_LIMIT: usize = 200;
const OFFLINE: &str = "Belum tersambung ke gateway. Pesanmu tetap ada di kotak ini.";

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

fn one_line(text: &str) -> SharedString {
    text.split_whitespace().collect::<Vec<_>>().join(" ").into()
}

fn age_group(updated: Option<&str>, today: chrono::NaiveDate) -> &'static str {
    let day = updated.and_then(|t| t.get(..10)).and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    match day.map(|d| (today - d).num_days()) {
        Some(n) if n <= 0 => "Hari ini",
        Some(1) => "Kemarin",
        Some(n) if n < 7 => "Minggu ini",
        Some(n) if n < 31 => "Bulan ini",
        _ => "Lebih lama",
    }
}

fn duration(ms: i64) -> String {
    let s = (ms + 500) / 1000;
    match s {
        0 => "kurang dari 1 dtk".into(),
        1..=59 => format!("{s} dtk"),
        60..=3599 => format!("{} mnt {} dtk", s / 60, s % 60),
        _ => format!("{} jam {} mnt", s / 3600, s % 3600 / 60),
    }
}

fn gateway_error(detail: Option<&str>, reason: Option<&str>) -> String {
    match reason {
        Some("chat_running") => "Tunggu giliran ini selesai sebelum mengubah akses.".into(),
        Some("project_locked") => "Proyek topik ini sudah terkunci. Buat topik baru untuk proyek lain.".into(),
        _ => format!("Gateway menolak permintaan: {}", detail.or(reason).unwrap_or("tanpa keterangan")),
    }
}

fn verb(tool: &str) -> SharedString {
    match tool {
        "read_file" => "Membaca".into(),
        "write_file" => "Menulis".into(),
        "edit_file" | "apply_patch" => "Mengubah".into(),
        "list_dir" => "Melihat folder".into(),
        "exec" => "Menjalankan".into(),
        "exec_session" | "write_stdin" => "Memantau proses".into(),
        "grep" | "find_files" | "glob" | "search_sessions" => "Mencari".into(),
        "web_search" => "Mencari di web".into(),
        "tool_search" => "Mencari alat".into(),
        "message" => "Mengirim pesan".into(),
        "web_fetch" => "Membuka".into(),
        "spawn" => "Memulai subagent".into(),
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
    if step.is_narration() {
        one_line(&step.text).to_string()
    } else {
        format!("{} {}", verb(&step.tool), one_line(&step.text)).trim_end().to_string()
    }
}

#[cfg(test)]
mod tests {
    // `gpui_kit::*` membawa makro `test` sendiri, jadi jangan impor semuanya.
    use super::{age_group, duration};

    #[test]
    fn groups_by_local_day() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        assert_eq!(age_group(Some("2026-12-25T01:00:00"), today), "Hari ini");
        assert_eq!(age_group(Some("2026-12-24T23:59:00"), today), "Kemarin");
        assert_eq!(age_group(Some("2026-12-20T10:00:00"), today), "Minggu ini");
        assert_eq!(age_group(None, today), "Lebih lama");
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(duration(4200), "4 dtk");
        assert_eq!(duration(72_000), "1 mnt 12 dtk");
    }
}
