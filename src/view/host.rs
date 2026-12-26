//! Gateway yang dipakai: mulai ulang, matikan, versi baru, dan server lain.

use super::*;
use crate::remote::{self, Server};
use crate::voice::{Failure, Recorder};

pub(super) enum Release {
    Checking,
    Current(String),
    New { now: String, next: String },
    Unknown(String),
}

pub(super) enum Servers {
    Loading,
    List { list: Vec<Server>, joining: Option<String>, error: Option<String> },
}

/// Input suara di kotak pesan.
#[derive(Default)]
pub(super) enum Voice {
    #[default]
    Off,
    Recording(Recorder),
    /// Nomor permintaannya; jawaban lain diabaikan.
    Reading(String),
}

fn mic_error(why: Failure) -> &'static str {
    match why {
        Failure::Unavailable => tr!("Mikrofon tidak bisa dipakai. Periksa sambungannya dan izin mikrofon di Setelan Windows.", "The microphone cannot be used. Check its connection and the microphone permission in Windows Settings."),
        Failure::Silent => tr!("Mikrofon tidak menangkap suara. Periksa apakah sedang dibisukan.", "The microphone picked up no sound. Check whether it is muted."),
        Failure::TooShort => tr!("Rekamannya terlalu pendek.", "The recording is too short."),
        Failure::Lost => tr!("Mikrofon terputus saat merekam.", "The microphone was disconnected while recording."),
    }
}

fn voice_error(detail: &str) -> String {
    match detail {
        "disabled" => tr!("Input suara dimatikan di setelan nanobot.", "Voice input is turned off in the nanobot settings.").into(),
        "not_configured" => tr!("Input suara belum diatur. Isi penyedia transkripsi di Settings pada WebUI.", "Voice input is not set up. Add a transcription provider in the WebUI Settings.").into(),
        "duration" => tr!("Rekamannya melebihi batas durasi di setelan nanobot.", "The recording is longer than the limit in the nanobot settings.").into(),
        "size" => tr!("Rekamannya terlalu besar untuk gateway.", "The recording is too large for the gateway.").into(),
        "empty" => tr!("Tidak ada kata yang terdengar di rekaman itu.", "No words were heard in that recording.").into(),
        other => trf!("Suara gagal diubah jadi teks: {other}", "Speech could not be transcribed: {other}"),
    }
}

pub(crate) fn server_error(detail: &str) -> String {
    let known = |code: &str| detail.contains(code);
    if known("ssh_unreachable") || known("remote_unreachable") {
        tr!("Servernya tidak bisa dihubungi. Periksa apakah menyala dan bisa dibuka lewat SSH.", "The server cannot be reached. Check that it is on and reachable over SSH.").into()
    } else if known("remote_auth_failed") {
        tr!("Server menolak sambungan. Pasangkan ulang lewat WebUI.", "The server refused the connection. Pair it again in the WebUI.").into()
    } else if known("update_required") {
        tr!("Versi nanobot di server dan di komputer ini tidak cocok. Perbarui salah satunya.", "The nanobot versions on the server and this computer do not match. Update one of them.").into()
    } else if known("host_key") {
        tr!("Sidik jari server belum dipercaya. Setujui dulu lewat WebUI.", "The server's fingerprint is not trusted yet. Approve it in the WebUI first.").into()
    } else if known("instance_changed") {
        tr!("Nanobot di server itu sudah berganti. Pasangkan ulang lewat WebUI.", "The nanobot on that server has changed. Pair it again in the WebUI.").into()
    } else {
        trf!("Sambungan ke server gagal: {detail}", "Could not connect to the server: {detail}")
    }
}

impl Shell {
    // ----------------------------------------------------------- suara

    pub(super) fn start_voice(&mut self, cx: &mut Context<Self>) {
        match Recorder::start() {
            Ok(recorder) => {
                self.error = None;
                self.voice = Voice::Recording(recorder);
            }
            Err(why) => self.error = Some(mic_error(why).into()),
        }
        cx.notify();
    }

    pub(super) fn finish_voice(&mut self, cx: &mut Context<Self>) {
        let Voice::Recording(recorder) = std::mem::take(&mut self.voice) else { return };
        let ms = recorder.elapsed().as_millis() as u64;
        match recorder.finish() {
            Ok(wav) => {
                self.sent += 1;
                let id = format!("suara-{}", self.sent);
                self.cmd(Cmd::Transcribe { id: id.clone(), wav, ms });
                self.voice = Voice::Reading(id);
                self.voice_for = self.current.clone();
            }
            Err(why) => self.error = Some(mic_error(why).into()),
        }
        cx.notify();
    }

    /// Batas durasi milik gateway; rekaman yang lebih panjang akan ditolak.
    pub(super) fn tick_voice(&mut self, cx: &mut Context<Self>) {
        let Voice::Recording(recorder) = &self.voice else { return };
        if recorder.elapsed().as_secs() + 1 >= self.models.voice_limit.max(5) {
            self.finish_voice(cx);
        }
        cx.notify();
    }

    pub(super) fn on_transcribed(&mut self, id: &str, result: Result<&str, &str>, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(&self.voice, Voice::Reading(waiting) if waiting == id) {
            return;
        }
        self.voice = Voice::Off;
        match result {
            Ok(text) if !text.trim().is_empty() && self.voice_for != self.current => {
                self.leave_draft(self.voice_for.clone(), drafts::Kept { text: text.trim().into(), ..Default::default() }, cx);
                window.refresh();
            }
            Ok(text) if !text.trim().is_empty() => {
                let old = self.composer.read(cx).value().to_string();
                let gap = if old.is_empty() || old.ends_with(char::is_whitespace) { "" } else { " " };
                self.fill_composer(format!("{old}{gap}{}", text.trim()), window, cx);
            }
            Ok(_) => self.error = Some(voice_error("empty")),
            Err(detail) => self.error = Some(voice_error(detail)),
        }
    }

    pub(super) fn render_voice(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        match &self.voice {
            Voice::Off => {
                let by = &self.models.voice_provider;
                Button::new("mic")
                    .ghost()
                    .small()
                    .text_color(theme.muted_foreground)
                    .icon(Icon::from(IconName::Mic))
                    .tooltip(if by.is_empty() {
                        tr!("Bicara. Rekamannya diubah jadi teks.", "Speak. The recording is turned into text.").to_string()
                    } else {
                        trf!("Bicara. Rekamannya dikirim ke {by} untuk diubah jadi teks.", "Speak. The recording is sent to {by} to be turned into text.")
                    })
                    .accessibility_label(tr!("Input suara", "Voice input"))
                    .on_click(cx.listener(|this, _, _, cx| this.start_voice(cx)))
                    .into_any_element()
            }
            Voice::Recording(recorder) => {
                let secs = recorder.elapsed().as_secs();
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().size(px(8.)).rounded_full().bg(theme.danger))
                    .child(div().px_1().text_color(theme.foreground).child(format!("{}:{:02}", secs / 60, secs % 60)))
                    .child(
                        Button::new("mic-cancel")
                            .ghost()
                            .small()
                            .icon(Icon::from(IconName::X))
                            .tooltip(tr!("Buang rekaman", "Discard recording"))
                            .accessibility_label(tr!("Buang rekaman", "Discard recording"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.voice = Voice::Off;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("mic-done")
                            .small()
                            .icon(Icon::from(IconName::Check))
                            .tooltip(tr!("Selesai, jadikan teks", "Done, turn it into text"))
                            .accessibility_label(tr!("Selesai, jadikan teks", "Done, turn it into text"))
                            .on_click(cx.listener(|this, _, _, cx| this.finish_voice(cx))),
                    )
                    .into_any_element()
            }
            Voice::Reading(_) => div()
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .child(Spinner::new().small().color(theme.primary))
                .child(tr!("Menulis", "Transcribing"))
                .into_any_element(),
        }
    }

    // --------------------------------------------------------- nanobot

    pub(super) fn ask_host(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        match &dialog {
            Dialog::Release(_) => self.cmd(Cmd::CheckRelease),
            Dialog::Servers(_) if remote::active().is_none() => self.cmd(Cmd::Servers),
            _ => {}
        }
        self.dialog = Some(dialog);
        self.dialog_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn on_servers(&mut self, result: Result<Vec<Server>, String>) {
        if let Some(Dialog::Servers(page)) = &mut self.dialog {
            let (list, error) = match result {
                Ok(list) => (list, None),
                Err(err) => (Vec::new(), Some(server_error(&err))),
            };
            *page = Servers::List { list, joining: None, error };
        }
    }

    pub(super) fn on_join_failed(&mut self, message: &str) {
        if let Some(Dialog::Servers(Servers::List { joining, error, .. })) = &mut self.dialog {
            *joining = None;
            *error = Some(server_error(message));
        } else {
            self.error = Some(server_error(message));
        }
    }

    /// Sambungan pindah ke gateway lain; semua yang tampil milik yang lama.
    pub(super) fn on_switched(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.link = Link::Connecting;
        for pane in std::mem::take(&mut self.panes) {
            pane.update(cx, |pane, cx| pane.stash(window, cx));
        }
        self.share_panes(cx);
        self.new_topic(&NewTopic, window, cx);
        self.queues.clear();
        self.awaiting.clear();
        self.fresh.clear();
        self.sessions.clear();
        self.shelf.clear();
        self.pinned.clear();
        self.groups.clear();
        self.chosen = None;
        self.jobs = JobsPage::default();
        self.voice = Voice::Off;
        self.draft_scope = WorkspaceScope::default();
        self.draft_changed = false;
        self.projects.clear();
        self.menu_data = MenuData::default();
        self.models = Models::default();
        self.dialog = None;
        self.rebuild_rows(cx);
    }

    fn leave_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Juga berlaku kalau servernya sudah tidak menjawab.
        remote::set(None);
        self.cmd(Cmd::Local);
        self.on_switched(window, cx);
        cx.notify();
    }

    pub(super) fn render_release(&self, release: &Release, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let (title, body) = match release {
            Release::Checking => (tr!("Memeriksa versi", "Checking for updates").to_string(), tr!("Menanyakan versi terbaru ke gateway.", "Asking the gateway for the latest version.").to_string()),
            Release::Current(now) => (tr!("Sudah versi terbaru", "Up to date").into(), trf!("nanobot {now} terpasang.", "nanobot {now} is installed.")),
            Release::New { now, next } => (
                trf!("nanobot {next} tersedia", "nanobot {next} is available"),
                trf!("Yang terpasang {now}. Pembaruan dipasang lewat WebUI, di Settings, supaya rencananya bisa kamu tinjau dulu.", "{now} is installed. Updates are installed from the WebUI, under Settings, so you can review the plan first."),
            ),
            Release::Unknown(why) => (tr!("Versi terbaru belum bisa dipastikan", "Could not check the latest version").into(), why.clone()),
        };
        div()
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().mt_2().line_height(relative(1.5)).text_color(theme.muted_foreground).child(body))
    }

    pub(super) fn render_servers(&self, page: &Servers, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let panel = div().child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(tr!("Server nanobot", "nanobot servers")));
        if let Some(now) = remote::active() {
            return panel
                .child(div().mt_2().text_color(theme.muted_foreground).child(trf!("Sedang memakai \"{}\".", "Currently using \"{}\".", now.name)))
                .child(div().mt_3().flex().child(
                    Button::new("server-local")
                        .label(tr!("Kembali ke komputer ini", "Back to this computer"))
                        .on_click(cx.listener(|this, _, window, cx| this.leave_server(window, cx))),
                ));
        }
        let Servers::List { list, joining, error } = page else {
            return panel.child(div().mt_3().flex().items_center().gap_2().text_color(theme.muted_foreground)
                .child(Spinner::new().small().color(theme.primary)).child(tr!("Memuat daftar server", "Loading servers")));
        };
        panel
            .child(div().mt_2().line_height(relative(1.5)).text_color(theme.muted_foreground).child(if list.is_empty() {
                tr!("Belum ada server tersimpan. Pasangkan dulu lewat WebUI, nanti servernya muncul di sini.", "No saved servers yet. Pair one in the WebUI and it will appear here.")
            } else {
                tr!("Topik, jadwal, dan modelnya akan berganti ke milik server itu.", "Topics, schedules and models will switch to that server's.")
            }))
            .children(list.iter().enumerate().map(|(i, server)| {
                let id = server.id.clone();
                let busy = joining.as_ref() == Some(&server.id);
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(Icon::from(IconName::Server).size_4().text_color(theme.muted_foreground))
                    .child(
                        div().flex_1().min_w_0()
                            .child(div().truncate().child(server.name.clone()))
                            .when(server.host != server.name, |d| {
                                d.child(div().truncate().text_xs().text_color(theme.muted_foreground).child(server.host.clone()))
                            }),
                    )
                    .child(
                        Button::new(("server", i))
                            .small()
                            .label(if busy { tr!("Menyambung", "Connecting") } else { tr!("Sambungkan", "Connect") })
                            .disabled(joining.is_some())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(Dialog::Servers(Servers::List { joining, error, .. })) = &mut this.dialog {
                                    *joining = Some(id.clone());
                                    *error = None;
                                }
                                this.cmd(Cmd::Join(id.clone()));
                                cx.notify();
                            })),
                    )
            }))
            .children(error.clone().map(|e| div().mt_3().text_color(theme.danger).child(e)))
    }

    // --------------------------------------------------- panel terbagi

    /// Buka topik di panel kedua, atau panel kosong untuk topik baru.
    pub(super) fn open_beside(&mut self, chat_id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let seen = self.shown_panes(window);
        if let Some(chat) = chat_id.as_ref().filter(|chat| self.beside(chat, cx)) {
            // Panelnya mungkin sedang tersembunyi; majukan supaya terlihat.
            let at = self.panes.iter().position(|p| p.read(cx).current.as_ref() == Some(chat));
            if let Some(at) = at.filter(|at| *at >= seen) {
                self.panes.swap(at, seen - 1);
                cx.notify();
            }
            return;
        }
        // Kalau tidak muat lagi, panel terakhir yang terlihat berganti isi.
        // Obrolan sementara tidak tersimpan di mana pun, jadi panelnya dilewati.
        let last = self.panes.iter().take(seen).rev().find(|p| !p.read(cx).is_temporary()).cloned();
        let last = last.filter(|_| !self.fits_pane(window));
        if last.is_none() && !self.fits_pane(window) {
            self.error = Some(tr!("Panel yang ada berisi obrolan sementara. Tutup dulu panelnya, atau lebarkan jendela.", "The open panels hold temporary chats. Close one first, or widen the window.").into());
            cx.notify();
            return;
        }
        self.fill_pane(last, chat_id, window, cx);
    }

    /// Buka topik beserta teman segrupnya. Yang tidak muat menunggu tersembunyi.
    pub(super) fn open_group(&mut self, chat_id: String, others: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let mut group = others.clone();
        group.push(chat_id.clone());
        self.open(chat_id, window, cx);
        let mut left = 0;
        for other in others {
            if self.beside(&other, cx) {
                continue;
            }
            // Panel penuh: pakai yang isinya bukan anggota grup ini.
            let spare = self.panes.iter().find(|p| {
                let pane = p.read(cx);
                !pane.is_temporary() && !pane.current.as_ref().is_some_and(|c| group.contains(c))
            });
            let spare = spare.cloned();
            if self.panes.len() < linked::PANES {
                self.fill_pane(None, Some(other), window, cx);
            } else if spare.is_some() {
                self.fill_pane(spare, Some(other), window, cx);
            } else {
                left += 1;
            }
        }
        if left > 0 {
            let most = linked::PANES + 1;
            self.error = Some(if self.panes.iter().any(|p| p.read(cx).is_temporary()) {
                trf!(
                    "{left} topik di grup ini tidak dibuka, supaya obrolan sementara di panel tidak hilang.",
                    "{left} topics in this group were not opened, to keep the temporary chat in a panel."
                )
            } else {
                trf!(
                    "Paling banyak {most} topik bisa berdampingan. {left} topik lain di grup ini tidak dibuka.",
                    "At most {most} topics fit side by side. {left} more in this group were not opened."
                )
            });
        }
        // Panel terakhir bisa tersembunyi, jadi ketikan harus kembali ke sini.
        self.composer.update(cx, |s, cx| s.focus(window, cx));
    }

    fn fill_pane(&mut self, last: Option<Entity<Shell>>, chat_id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let pane = match last {
            Some(pane) => pane,
            None => {
                let owner = cx.weak_entity();
                let pane = cx.new(|cx| Shell::build(Some(owner), window, cx));
                self.panes.push(pane.clone());
                self.share_panes(cx);
                // Tiap panel butuh kira-kira 552 px supaya daftar topiknya tetap muat.
                if self.sidebar && f32::from(window.viewport_size().width) < 256. + 552. * (self.panes.len() as f32 + 1.) {
                    self.sidebar = false;
                    self.hid_sidebar = true;
                }
                pane
            }
        };
        self.jobs.open = false;
        self.shelf_open = false;
        self.library = None;
        self.aside = None;
        pane.update(cx, |pane, cx| match chat_id {
            Some(chat) => pane.open(chat, window, cx),
            None => pane.new_topic(&NewTopic, window, cx),
        });
        cx.notify();
    }

    pub(super) fn close_pane(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.panes.iter().position(|p| p.entity_id() == id) else { return };
        let pane = self.panes.remove(at);
        pane.update(cx, |pane, cx| {
            pane.stash(window, cx);
            pane.leave_chat();
        });
        self.share_panes(cx);
        if self.panes.is_empty() && std::mem::take(&mut self.hid_sidebar) {
            self.sidebar = true;
        }
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Topik lain yang segrup dengan topik ini di WebUI.
    pub(super) fn partners(&self, key: &str) -> Vec<&SessionSummary> {
        let group = self.groups.iter().find(|g| g.iter().any(|k| k == key));
        group.into_iter().flatten().filter(|k| *k != key).filter_map(|k| self.by_key(k)).filter(|s| !s.archived).collect()
    }

    /// Sebutan untuk teman segrupnya di menu.
    pub(super) fn partner_label(&self, key: &str) -> Option<SharedString> {
        match self.partners(key).as_slice() {
            [] => None,
            [one] => Some(trf!("\"{}\"", "\"{}\"", one_line(&one.title)).into()),
            many => Some(trf!("{} topik lain", "{} other topics", many.len()).into()),
        }
    }

    pub(super) fn render_pane_head(&self, title: SharedString, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .h(px(40.))
            .flex_none()
            .pl_4()
            .pr_2()
            .flex()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_1().min_w_0().truncate().text_color(theme.muted_foreground).child(if title.is_empty() {
                tr!("Topik baru", "New topic").into()
            } else {
                title
            }))
            .children(self.render_jump(cx))
            .children(self.render_task_button(cx))
            .child(
                Button::new("pane-find")
                    .ghost()
                    .small()
                    .icon(Icon::from(IconName::Search))
                    .tooltip(tr!("Pilih topik untuk panel ini", "Choose a topic for this panel"))
                    .accessibility_label(tr!("Pilih topik untuk panel ini", "Choose a topic for this panel"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_search(&SearchTopics, window, cx))),
            )
            .child(
                Button::new("pane-new")
                    .ghost()
                    .small()
                    .icon(Icon::from(IconName::SquarePen))
                    .tooltip(tr!("Topik baru di panel ini", "New topic in this panel"))
                    .accessibility_label(tr!("Topik baru di panel ini", "New topic in this panel"))
                    .on_click(cx.listener(|this, _, window, cx| this.new_topic(&NewTopic, window, cx))),
            )
            .child(
                Button::new("pane-close")
                    .ghost()
                    .small()
                    .icon(Icon::from(IconName::X))
                    .tooltip(tr!("Tutup panel", "Close panel"))
                    .accessibility_label(tr!("Tutup panel", "Close panel"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.queues.values().any(|q| !q.items.is_empty()) {
                            this.error = Some(tr!("Masih ada pesan di antrean panel ini. Kirim atau buang dulu sebelum menutupnya.", "This panel still has queued messages. Send or discard them before closing it.").into());
                            cx.notify();
                            return;
                        }
                        // Pemiliknya mengubah panel ini juga, jadi ditunda sampai klik selesai.
                        let (owner, id) = (this.owner.clone(), cx.entity_id());
                        window.defer(cx, move |window, cx| {
                            if let Some(owner) = owner {
                                let _ = owner.update(cx, |main, cx| main.close_pane(id, window, cx));
                            }
                        });
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::server_error;

    #[test]
    fn server_errors_say_what_to_do() {
        assert!(server_error("remote.connect failed: ssh_unreachable").contains("SSH"));
        assert!(server_error("host_update_required").contains("Versi"));
        assert!(server_error("aneh").ends_with("aneh"));
    }
}
