//! Kutipan, antrean pesan, lompat antarpesan, setelan tampilan, mengedit
//! jadwal, dan percakapan lengkap subagent.

use super::*;
use super::library::Room;
use crate::jobs::{self, Kind};
use crate::prefs::{self, Look, Prefs};
use crate::worker::Page;

/// Batas gateway untuk semua kutipan dalam satu pesan.
const QUOTE_LIMIT: usize = 4000;

/// Pesan yang menunggu giliran sebuah topik selesai.
#[derive(Default)]
pub(super) struct Queue {
    pub items: Vec<Draft>,
    /// Giliran dihentikan, atau pengirimannya gagal: tidak ada yang terkirim sendiri.
    pub held: bool,
}

/// Dialog edit jadwal.
pub(super) struct JobForm {
    pub id: String,
    pub trigger: bool,
    pub name: Entity<InputState>,
    pub message: Entity<TextareaState>,
    pub when: Entity<InputState>,
    pub kind: Kind,
    pub tz: Option<String>,
    pub saving: bool,
    pub error: Option<String>,
}

/// Percakapan satu subagent, hanya untuk dibaca.
pub(super) struct Thread {
    pub task_id: String,
    pub title: SharedString,
    pub loaded: bool,
    /// Pemuatan yang tersisa setelah tugasnya selesai, supaya jawaban
    /// terakhirnya ikut terbaca.
    pub tail: u8,
    pub error: Option<String>,
    pub transcript: Transcript,
    pub texts: Vec<Option<Entity<TextViewState>>>,
}

impl Shell {
    // --------------------------------------------------------- kutipan

    pub(super) fn quote_answer(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Block::Answer { text, .. }) = self.transcript.blocks.get(index) else { return };
        let picked = self.picked.take().filter(|(at, t)| *at == index && !t.trim().is_empty()).map(|(_, t)| t);
        let quote = picked.unwrap_or_else(|| text.clone());
        let gap = crate::worker::QUOTE_BREAK.len();
        let used: usize = self.quotes.iter().map(|q| q.chars().count() + gap).sum();
        let quote: String = quote.trim().chars().take(QUOTE_LIMIT.saturating_sub(used)).collect();
        if quote.is_empty() {
            self.error = Some(tr!("Kutipannya sudah mencapai batas 4.000 karakter. Buang salah satu dulu.", "Quotes have reached the 4,000 character limit. Remove one first.").into());
        } else if !self.quotes.contains(&quote) {
            self.quotes.push(quote);
        }
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub(super) fn render_quotes(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        let row = |(i, quote): (usize, &String)| {
            div()
                .mx_1()
                .mb_2()
                .pl_3()
                .pr_0p5()
                .py_1()
                .flex()
                .items_center()
                .gap_2()
                .rounded(theme.radius)
                .bg(theme.muted)
                .child(Icon::from(IconName::TextQuote).size_4().flex_none().text_color(theme.primary))
                .child(div().flex_1().min_w_0().line_clamp(2).text_ellipsis().text_color(theme.muted_foreground).child(one_line(quote)))
                .child(
                    Button::new(("drop-quote", i))
                        .ghost()
                        .xsmall()
                        .icon(Icon::from(IconName::X))
                        .accessibility_label(tr!("Batalkan kutipan", "Remove quote"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if i < this.quotes.len() {
                                this.quotes.remove(i);
                            }
                            cx.notify();
                        })),
                )
                .into_any_element()
        };
        self.quotes.iter().enumerate().map(row).collect()
    }

    // --------------------------------------------------------- antrean

    /// Pesan yang bisa dikirim berikutnya di topik ini, kalau antreannya jalan.
    pub(super) fn turn_over(&mut self, chat_id: &str, outcome: Option<&str>, cx: &mut Context<Self>) {
        let Some(queue) = self.queues.get_mut(chat_id) else { return };
        if matches!(outcome, Some("cancelled" | "failed" | "error" | "interrupted")) {
            queue.held = !queue.items.is_empty();
            return;
        }
        if self.reloading && self.current.as_deref() == Some(chat_id) {
            // Dikirim setelah riwayatnya datang.
            return;
        }
        self.flush(chat_id, cx);
    }

    pub(super) fn flush(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.queues.get(chat_id).is_some_and(|q| !q.held) {
            self.send_queued(chat_id, 0, cx);
        }
    }

    pub(super) fn send_queued(&mut self, chat_id: &str, index: usize, cx: &mut Context<Self>) {
        if !matches!(self.link, Link::Online) {
            self.error = Some(offline().into());
            return;
        }
        let Some(queue) = self.queues.get_mut(chat_id).filter(|q| index < q.items.len()) else { return };
        let draft = queue.items.remove(index);
        queue.held = false;
        self.error = None;
        if queue.items.is_empty() {
            self.queues.remove(chat_id);
        }
        self.dispatch(Some(chat_id.to_string()), draft, cx);
        cx.notify();
    }

    pub(super) fn enqueue(&mut self, chat_id: String, draft: Draft) {
        self.queues.entry(chat_id).or_default().items.push(draft);
    }

    /// Kembalikan pesan ke kotak. Tulisan yang ada di kotak menggantikan tempatnya.
    fn edit_queued(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.current.clone() else { return };
        let written = self.take_draft(window, cx);
        let Some(queue) = self.queues.get_mut(&chat).filter(|q| index < q.items.len()) else { return };
        let draft = queue.items.remove(index);
        if let Some(written) = written {
            queue.items.insert(index, written);
        }
        if queue.items.is_empty() {
            self.queues.remove(&chat);
        }
        self.put_back(draft, window, cx);
    }

    pub(super) fn put_back(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.files = draft.files;
        if !draft.quotes.is_empty() {
            self.quotes = draft.quotes;
        }
        // Spasi di depan membedakan pesan biasa dari perintah shell.
        let text = if !draft.shell && is_shell(&draft.text) { format!(" {}", draft.text) } else { draft.text };
        self.fill_composer(text, window, cx);
        cx.notify();
    }

    pub(super) fn render_queue(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.theme();
        let queue = self.queues.get(self.current.as_deref()?).filter(|q| !q.items.is_empty())?;
        let note = if queue.held {
            tr!("Ditahan karena giliran tadi terhenti atau pengirimannya gagal", "On hold because the last turn stopped or sending failed")
        } else {
            tr!("Dikirim setelah giliran ini selesai", "Sent when this turn finishes")
        };
        Some(
            div()
                .mb_2()
                .px_1()
                .py_1()
                .rounded(theme.radius)
                .bg(theme.muted)
                .child(div().px_2().py_0p5().text_xs().text_color(theme.muted_foreground).child(note))
                .child(div().id("queue").max_h(px(140.)).overflow_y_scroll().children(queue.items.iter().enumerate().map(
                    |(i, draft)| {
                        let extra = match (draft.files.len(), !draft.quotes.is_empty()) {
                            (0, false) => None,
                            (0, true) => Some(tr!("dengan kutipan", "with a quote").to_string()),
                            (n, _) => Some(crate::lang::count(trf!("{n} lampiran", "{n} attachments"))),
                        };
                        let text = if draft.text.is_empty() { tr!("(lampiran)", "(attachment)").into() } else { one_line(&draft.text) };
                        div()
                            .h(px(30.))
                            .pl_2()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(div().flex_1().min_w_0().truncate().child(text))
                            .children(extra.map(|t| div().flex_none().text_xs().text_color(theme.muted_foreground).child(t)))
                            .child(
                                Button::new(("queue-send", i))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::from(IconName::ArrowUp))
                                    .tooltip(tr!("Kirim sekarang tanpa menunggu", "Send now without waiting"))
                                    .accessibility_label(tr!("Kirim sekarang", "Send now"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(chat) = this.current.clone() {
                                            this.send_queued(&chat, i, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new(("queue-edit", i))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::from(IconName::Pencil))
                                    .tooltip(tr!("Edit di kotak pesan", "Edit in the message box"))
                                    .accessibility_label(tr!("Edit pesan antrean", "Edit queued message"))
                                    .on_click(cx.listener(move |this, _, window, cx| this.edit_queued(i, window, cx))),
                            )
                            .child(
                                Button::new(("queue-drop", i))
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::from(IconName::X))
                                    .tooltip(tr!("Buang dari antrean", "Remove from queue"))
                                    .accessibility_label(tr!("Buang dari antrean", "Remove from queue"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(chat) = this.current.clone() {
                                            if let Some(queue) = this.queues.get_mut(&chat).filter(|q| i < q.items.len()) {
                                                queue.items.remove(i);
                                            }
                                        }
                                        cx.notify();
                                    })),
                            )
                    },
                ))),
        )
    }

    // ----------------------------------------------------- lompat pesan

    pub(super) fn jump(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.on_page() || self.transcript.blocks.is_empty() {
            return;
        }
        let top = self.scroller.read(cx).logical_scroll_top();
        let users: Vec<usize> = self
            .transcript
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(i, b)| matches!(b, Block::User { .. }).then_some(i))
            .collect();
        match question(&users, top.item_ix, top.offset_in_item > px(4.), forward) {
            Some(at) => self.scroller.update(cx, |s, cx| {
                s.scroll_to_item(at, cx);
            }),
            // Tidak ada lagi di bawah: kembali ke pesan terbaru.
            None if forward => self.scroller.update(cx, |s, cx| s.scroll_to_end(cx)),
            None => self.load_older(cx),
        }
        cx.notify();
    }

    pub(super) fn render_jump(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let users = self.transcript.blocks.iter().filter(|b| matches!(b, Block::User { .. })).count();
        (users > 1 && !self.on_page()).then(|| {
            div()
                .flex()
                .child(
                    Button::new("prev-question")
                        .ghost()
                        .small()
                        .icon(Icon::from(IconName::ChevronUp))
                        .tooltip(tr!("Pesanmu sebelumnya (Alt ↑)", "Your previous message (Alt ↑)"))
                        .accessibility_label(tr!("Ke pesanmu sebelumnya", "Go to your previous message"))
                        .on_click(cx.listener(|this, _, _, cx| this.jump(false, cx))),
                )
                .child(
                    Button::new("next-question")
                        .ghost()
                        .small()
                        .icon(Icon::from(IconName::ChevronDown))
                        .tooltip(tr!("Pesanmu berikutnya (Alt ↓)", "Your next message (Alt ↓)"))
                        .accessibility_label(tr!("Ke pesanmu berikutnya", "Go to your next message"))
                        .on_click(cx.listener(|this, _, _, cx| this.jump(true, cx))),
                )
                .child(
                    Button::new("all-questions")
                        .ghost()
                        .small()
                        .icon(Icon::from(IconName::TextSearch))
                        .tooltip(tr!("Semua pesanmu di topik ini", "All your messages in this topic"))
                        .accessibility_label(tr!("Semua pesanmu di topik ini", "All your messages in this topic"))
                        .on_click(cx.listener(|this, _, window, cx| this.ask_question(window, cx))),
                )
        })
    }

    // -------------------------------------------------------- tampilan

    pub(super) fn set_prefs(&mut self, change: impl FnOnce(&mut Prefs), window: &mut Window, cx: &mut Context<Self>) {
        let mut next = prefs::get(cx);
        change(&mut next);
        if let Err(err) = prefs::save(next, cx) {
            self.error = Some(trf!("Setelan tampilan tidak tersimpan: {err}", "Display settings were not saved: {err}"));
        }
        look::apply(Some(window), cx);
        self.rebuild_rows(cx);
        self.scroller.update(cx, |s, cx| s.remeasure(cx));
        cx.refresh_windows();
    }

    pub(super) fn open_webui(&mut self, cx: &mut Context<Self>) {
        // Hanya alamatnya; kata sandi tetap diisi sendiri di sana.
        match crate::config::load() {
            Ok((base, _)) => cx.open_url(&base),
            Err(err) => self.error = Some(format!("{err:#}")),
        }
        cx.notify();
    }

    pub(super) fn render_settings(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let shell = cx.entity().downgrade();
        let offline = !matches!(self.link, Link::Online);
        div().flex_none().px_2().py_2().border_t_1().border_color(theme.sidebar_border).flex().child(
            Button::new("settings")
                .ghost()
                .small()
                .text_color(theme.muted_foreground)
                .icon(Icon::from(IconName::Settings2))
                .label(tr!("Setelan", "Settings"))
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, window, cx| {
                    let now = prefs::get(cx);
                    let item = {
                        let shell = shell.clone();
                        move |label: &str, on: bool, change: fn(&mut Prefs, f32), value: f32| {
                            let shell = shell.clone();
                            PopupMenuItem::new(label.to_string()).checked(on).on_click(move |_, window, cx| {
                                let _ = shell.update(cx, |this, cx| this.set_prefs(|p| change(p, value), window, cx));
                            })
                        }
                    };
                    let (themes, sizes, languages, veils) = (item.clone(), item.clone(), item.clone(), item.clone());
                    let (backdrop, has_backdrop, clear) = (shell.clone(), now.backdrop.is_some(), now.backdrop_clear);
                    let (theme, text, english) = (now.theme, now.text, now.english);
                    let host = {
                        let shell = shell.clone();
                        move |label: &str, dialog: fn() -> Dialog, disabled: bool| {
                            let shell = shell.clone();
                            PopupMenuItem::new(label.to_string()).disabled(disabled).on_click(move |_, window, cx| {
                                let _ = shell.update(cx, |this, cx| this.ask_host(dialog(), window, cx));
                            })
                        }
                    };
                    let page = {
                        let shell = shell.clone();
                        move |label: &str, room: Room, disabled: bool| {
                            let shell = shell.clone();
                            PopupMenuItem::new(label.to_string()).disabled(disabled).on_click(move |_, window, cx| {
                                let _ = shell.update(cx, |this, cx| this.open_library(room, window, cx));
                            })
                        }
                    };
                    let shell = shell.clone();
                    menu.item(page("Memory", Room::Memory, false))
                        .item(page("Skills", Room::Skills, offline))
                        .item(page(tr!("Pemakaian token", "Token usage"), Room::Usage, offline))
                        .item(page(tr!("Sambungan", "Connections"), Room::Linked, offline))
                        .separator()
                        .submenu(tr!("Tema", "Theme"), window, cx, move |menu, _, _| {
                        menu.item(themes(tr!("Ikut Windows", "Match Windows"), theme == Look::System, |p, _| p.theme = Look::System, 0.))
                            .item(themes(tr!("Terang", "Light"), theme == Look::Light, |p, _| p.theme = Look::Light, 0.))
                            .item(themes(tr!("Gelap", "Dark"), theme == Look::Dark, |p, _| p.theme = Look::Dark, 0.))
                    })
                        .submenu(tr!("Ukuran teks percakapan", "Conversation text size"), window, cx, move |menu, _, _| {
                            prefs::sizes().into_iter().fold(menu, |menu, (label, size)| {
                                menu.item(sizes(label, text == size, |p, size| p.text = size, size))
                            })
                        })
                        .submenu(tr!("Bahasa", "Language"), window, cx, move |menu, _, _| {
                            menu.item(languages("Bahasa Indonesia", !english, |p, _| p.english = false, 0.))
                                .item(languages("English", english, |p, _| p.english = true, 0.))
                        })
                        .item(item(tr!("Kelompokkan topik per proyek", "Group topics by project"), now.by_project, |p, _| p.by_project = !p.by_project, 0.))
                        .item(item(tr!("Langkah agent langsung terbuka", "Show agent steps expanded"), now.steps_open, |p, _| p.steps_open = !p.steps_open, 0.))
                        .submenu(tr!("Gambar latar", "Background image"), window, cx, move |menu, _, _| {
                            let act = |label: &str, off: bool, run: fn(&mut Shell, &mut Window, &mut Context<Shell>)| {
                                let shell = backdrop.clone();
                                PopupMenuItem::new(label.to_string()).disabled(off).on_click(move |_, window, cx| {
                                    let _ = shell.update(cx, |this, cx| run(this, window, cx));
                                })
                            };
                            menu.item(act(tr!("Pilih gambar", "Choose an image"), false, |this, window, cx| this.choose_backdrop(window, cx)))
                                .item(veils(tr!("Gambar lebih jelas", "Show the image more clearly"), clear, |p, _| p.backdrop_clear = !p.backdrop_clear, 0.).disabled(!has_backdrop))
                                .item(act(tr!("Hapus gambar latar", "Remove background"), !has_backdrop, |this, window, cx| this.set_backdrop(None, window, cx)))
                        })
                        .item(item(tr!("Pratinjau tautan (gateway membuka situsnya)", "Link previews (the gateway opens the site)"), now.links, |p, _| p.links = !p.links, 0.))
                        .item(item(tr!("Bunyi saat jawaban selesai", "Sound when an answer is ready"), now.sound, |p, _| p.sound = !p.sound, 0.))
                        .separator()
                        .item(host(tr!("Server nanobot", "nanobot servers"), || Dialog::Servers(Servers::Loading), false))
                        .item(host(tr!("Cek versi baru", "Check for updates"), || Dialog::Release(Release::Checking), offline))
                        .item(host(tr!("Mulai ulang nanobot", "Restart nanobot"), || Dialog::Host { off: false }, offline))
                        .item(host(tr!("Matikan nanobot", "Shut down nanobot"), || Dialog::Host { off: true }, offline))
                        .separator()
                        .item(PopupMenuItem::new(tr!("Buka WebUI di browser", "Open WebUI in browser")).on_click(move |_, _, cx| {
                            let _ = shell.update(cx, |this, cx| this.open_webui(cx));
                        }))
                }),
        )
    }

    // ----------------------------------------------------- edit jadwal

    pub(super) fn ask_edit_job(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.jobs.iter().find(|j| j.id == id).cloned() else { return };
        let kind = Kind::of(&job.schedule);
        let input = |text: String, hint: &str, window: &mut Window, cx: &mut Context<Self>| {
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(hint.to_string()));
            state.update(cx, |s, cx| s.insert(text, window, cx));
            state
        };
        let name = input(job.name.clone(), tr!("Nama jadwal", "Schedule name"), window, cx);
        let when = input(kind.text(&job.schedule), tr!("Waktu", "Time"), window, cx);
        let message = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 9).placeholder(tr!("Perintah untuk agent", "Instructions for the agent")));
        message.update(cx, |s, cx| s.insert(job.payload.message.clone().unwrap_or_default(), window, cx));
        name.update(cx, |s, cx| s.focus(window, cx));
        self._dialog_sub = Some(cx.subscribe_in(&when, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        }));
        self.dialog = Some(Dialog::EditJob(JobForm {
            id: job.id.clone(),
            trigger: job.is_trigger(),
            name,
            message,
            when,
            kind,
            tz: job.schedule.tz.clone(),
            saving: false,
            error: None,
        }));
        cx.notify();
    }

    fn pick_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::EditJob(form)) = &mut self.dialog else { return };
        form.kind = kind;
        form.error = None;
        // Kembali ke jenis semula mengembalikan isinya juga.
        let text = self.jobs.jobs.iter().find(|j| j.id == form.id).map(|j| kind.text(&j.schedule)).unwrap_or_default();
        form.when.clone().update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.insert(text, window, cx);
        });
        cx.notify();
    }

    pub(super) fn save_job(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::EditJob(form)) = &mut self.dialog else { return };
        if form.saving {
            return;
        }
        let Some(job) = self.jobs.jobs.iter().find(|j| j.id == form.id) else {
            form.error = Some(tr!("Jadwal ini sudah tidak ada.", "This schedule no longer exists.").into());
            cx.notify();
            return;
        };
        let (name, message, when) = (
            form.name.read(cx).value().trim().to_string(),
            form.message.read(cx).value().trim().to_string(),
            form.when.read(cx).value().to_string(),
        );
        match changes(job, form.kind, &name, &message, &when) {
            Err(why) => form.error = Some(why.into()),
            Ok(values) if values.as_object().is_none_or(|v| v.is_empty()) => {
                self.dialog = None;
                self._dialog_sub = None;
            }
            Ok(values) => {
                form.saving = true;
                form.error = None;
                let id = form.id.clone();
                self.cmd(Cmd::EditJob { id, values });
            }
        }
        cx.notify();
    }

    pub(super) fn job_saved(&mut self, id: &str, result: Result<(), String>, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.dialog {
            Some(Dialog::MoveJob(form)) if form.id == id => match result {
                Ok(()) => self.close_dialog(window, cx),
                Err(err) => {
                    form.saving = false;
                    form.error = Some(err);
                }
            },
            Some(Dialog::EditJob(form)) if form.id == id => match result {
                Ok(()) => self.close_dialog(window, cx),
                Err(err) => {
                    form.saving = false;
                    form.error = Some(err);
                }
            },
            _ => {
                if let Err(err) = result {
                    self.error = Some(err);
                }
            }
        }
    }

    pub(super) fn render_job_form(&self, form: &JobForm, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let label = |text: &'static str| div().pt_3().pb_1().text_xs().text_color(theme.muted_foreground).child(text);
        let body = div()
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(tr!("Edit jadwal", "Edit schedule")))
            .child(label(tr!("Nama", "Name")))
            .child(Input::new(&form.name).aria_label(tr!("Nama jadwal", "Schedule name")));
        let body = if form.trigger {
            body.child(div().pt_3().text_color(theme.muted_foreground).child(
                tr!("Jadwal ini dijalankan perintah dari luar, jadi hanya namanya yang bisa diubah.", "This schedule is run by an outside command, so only its name can be changed."),
            ))
        } else {
            let hint = match form.kind {
                Kind::Every => tr!("Jumlah menit, misalnya 30", "Number of minutes, for example 30"),
                Kind::Cron => tr!("Menit jam tanggal bulan hari, misalnya 0 8 * * 1-5", "Minute hour day month weekday, for example 0 8 * * 1-5"),
                Kind::At => tr!("Tanggal dan jam, misalnya 2026-12-31 08:00", "Date and time, for example 2026-12-31 08:00"),
            };
            let text = form.when.read(cx).value();
            let reading = jobs::schedule_from(form.kind, &text, form.tz.as_deref(), chrono::Local::now());
            let (note, bad) = match reading {
                Ok((_, sentence)) => (sentence, false),
                Err(_) if text.trim().is_empty() => (hint.to_string(), false),
                Err(why) => (why.to_string(), true),
            };
            body.child(label(tr!("Perintah", "Instructions")))
                .child(Textarea::new(&form.message).aria_label(tr!("Perintah", "Instructions")))
                .child(label(tr!("Waktu", "Time")))
                .child(div().flex().gap_1().pb_2().children(Kind::all().into_iter().enumerate().map(|(i, (kind, name))| {
                    let button = Button::new(("job-kind", i)).small().label(name);
                    let button = if form.kind == kind { button } else { button.ghost() };
                    button.on_click(cx.listener(move |this, _, window, cx| this.pick_kind(kind, window, cx)))
                })))
                .child(Input::new(&form.when).aria_label(tr!("Waktu", "Time")))
                .child(
                    div()
                        .pt_1p5()
                        .text_xs()
                        .text_color(if bad { theme.danger } else { theme.muted_foreground })
                        .child(note),
                )
        };
        body.children(form.error.clone().map(|err| div().pt_3().text_color(theme.danger).child(err)))
    }

    // ----------------------------------------------- percakapan subagent

    pub(super) fn open_thread(&mut self, task_id: String, title: SharedString, cx: &mut Context<Self>) {
        let Some(chat_id) = self.current.clone() else { return };
        self.thread = Some(Thread {
            task_id: task_id.clone(),
            title,
            loaded: false,
            tail: 0,
            error: None,
            transcript: Transcript::default(),
            texts: Vec::new(),
        });
        self.cmd(Cmd::TaskThread { chat_id, task_id });
        cx.notify();
    }

    pub(super) fn refresh_thread(&mut self) {
        let Some(thread) = &mut self.thread else { return };
        let id = thread.task_id.clone();
        if self.tasks.list.iter().any(|(t, _)| t.task_id == id && panels::is_active(t)) {
            thread.tail = 2;
        } else if thread.tail > 0 {
            thread.tail -= 1;
        } else {
            return;
        }
        if let Some(chat_id) = self.current.clone() {
            self.cmd(Cmd::TaskThread { chat_id, task_id: id });
        }
    }

    pub(super) fn on_thread(&mut self, task_id: &str, result: Result<Page, String>, cx: &mut Context<Self>) {
        let Some(thread) = self.thread.as_mut().filter(|t| t.task_id == task_id) else { return };
        thread.loaded = true;
        match result {
            Err(err) => thread.error = Some(err),
            Ok(page) => {
                thread.error = None;
                let open: Vec<usize> = thread
                    .transcript
                    .blocks
                    .iter()
                    .enumerate()
                    .filter_map(|(i, b)| matches!(b, Block::Steps(s) if s.open).then_some(i))
                    .collect();
                thread.transcript = Transcript::from_events(&page.events, page.active);
                for i in open {
                    if let Some(Block::Steps(steps)) = thread.transcript.blocks.get_mut(i) {
                        steps.open = true;
                    }
                }
                thread.texts = thread
                    .transcript
                    .blocks
                    .iter()
                    .map(|b| match b {
                        Block::Answer { text, .. } => Some(cx.new(|cx| TextViewState::markdown(text, cx).selectable(true))),
                        _ => None,
                    })
                    .collect();
            }
        }
    }

    pub(super) fn render_thread(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let Some(thread) = &self.thread else { return div().into_any_element() };
        let muted = |text: String| div().py_4().text_color(theme.muted_foreground).child(text);
        let blocks = thread.transcript.blocks.iter().enumerate().map(|(i, block)| match block {
            Block::User { text, .. } => div()
                .my_3()
                .px_4()
                .py_3()
                .rounded(theme.radius_lg)
                .bg(theme.muted)
                .line_height(relative(1.55))
                .child(text.clone())
                .into_any_element(),
            Block::Steps(steps) => {
                let label = match steps.tool_count() {
                    0 => tr!("Penalaran", "Reasoning").to_string(),
                    n => crate::lang::count(trf!("{n} langkah", "{n} steps")),
                };
                let icon = if steps.open { IconName::ChevronDown } else { IconName::ChevronRight };
                div()
                    .child(
                        div()
                            .id(("thread-steps", i))
                            .py_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .child(Icon::from(icon).size_4())
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(Block::Steps(steps)) = this.thread.as_mut().and_then(|t| t.transcript.blocks.get_mut(i)) {
                                    steps.open = !steps.open;
                                }
                                cx.notify();
                            })),
                    )
                    .when(steps.open, |d| {
                        d.child(div().pl_6().pb_2().flex().flex_col().gap_1().children(steps.items.iter().map(|step| {
                            let failed = step.state == StepState::Failed;
                            let text = if step.is_thought() || step.is_narration() { step.text.clone() } else { step_label(step) };
                            div()
                                .text_color(if failed { theme.danger } else { theme.muted_foreground })
                                .child(text)
                                .children(step.error.clone())
                        })))
                    })
                    .into_any_element()
            }
            Block::Answer { .. } => match thread.texts.get(i).and_then(Option::as_ref) {
                Some(state) => div()
                    .py_2()
                    .text_size(look::text(cx))
                    .line_height(relative(1.65))
                    .child(TextView::new(state).markdown_extensions(crate::diagram::extensions()))
                    .into_any_element(),
                None => div().into_any_element(),
            },
            Block::Files(media) => muted(media.iter().map(|m| attach::display_name(&m.name)).collect::<Vec<_>>().join(", ")).into_any_element(),
            Block::Notice(text) => muted(text.clone()).into_any_element(),
        });
        div()
            .id("thread")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(look::COLUMN)
                    .px_6()
                    .pt_2()
                    .pb_8()
                    .child(
                        div().flex().child(
                            Button::new("thread-back")
                                .ghost()
                                .small()
                                .icon(Icon::from(IconName::ArrowLeft))
                                .label(tr!("Kembali ke topik", "Back to topic"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.thread = None;
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(div().pt_3().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(thread.title.clone()))
                    .children(thread.error.clone().map(|err| {
                        div().pt_3().text_color(theme.danger).child(trf!("Percakapan subagent gagal dimuat: {err}", "The subagent conversation could not be loaded: {err}"))
                    }))
                    .when(!thread.loaded, |d| d.child(muted(tr!("Memuat percakapan", "Loading conversation").into())))
                    .children(blocks),
            )
            .into_any_element()
    }
}

/// Teks kotak pesan yang dijalankan sebagai perintah shell. `![` adalah gambar
/// markdown, dan spasi di depan membuatnya pesan biasa.
pub(super) fn is_shell(raw: &str) -> bool {
    raw.strip_prefix('!').is_some_and(|rest| !rest.starts_with(['[', '!']) && !rest.trim().is_empty())
}

/// Hanya kolom yang berubah; gateway membiarkan sisanya.
fn changes(job: &jobs::Job, kind: Kind, name: &str, message: &str, when: &str) -> Result<serde_json::Value, &'static str> {
    let mut values = serde_json::Map::new();
    if name.is_empty() {
        return Err(tr!("Namanya belum diisi.", "Enter a name."));
    }
    if name != job.name.trim() {
        values.insert("name".into(), name.into());
    }
    if !job.is_trigger() {
        if message.is_empty() {
            return Err(tr!("Perintahnya belum diisi.", "Enter the instructions."));
        }
        if message != job.payload.message.as_deref().unwrap_or("").trim() {
            values.insert("message".into(), message.into());
        }
        // Waktu yang tidak disentuh tidak ikut dikirim: jadwal sekali jalan
        // yang sudah lewat masih boleh diganti namanya.
        if kind != Kind::of(&job.schedule) || when.trim() != kind.text(&job.schedule).trim() {
            let (schedule, _) = jobs::schedule_from(kind, when, job.schedule.tz.as_deref(), chrono::Local::now())?;
            values.insert("schedule".into(), schedule);
        }
    }
    Ok(values.into())
}

/// Pesan pengguna terdekat dari baris teratas. `inside`: baris itu sudah
/// tergulir sebagian, jadi awalnya termasuk "sebelumnya".
fn question(users: &[usize], top: usize, inside: bool, forward: bool) -> Option<usize> {
    if forward {
        users.iter().copied().find(|i| *i > top)
    } else {
        users.iter().rev().copied().find(|i| *i < top || (inside && *i == top))
    }
}

#[cfg(test)]
mod tests {
    use super::{changes, is_shell, question};
    use crate::jobs::{Job, Kind};
    use serde_json::json;

    #[test]
    fn only_a_leading_bang_runs_in_the_shell() {
        assert!(is_shell("!git status") && is_shell("! dir"));
        assert!(!is_shell(" !git status") && !is_shell("!") && !is_shell("![a](b.png)") && !is_shell("!!") && !is_shell("halo!"));
    }

    #[test]
    fn jumps_between_questions() {
        let users = [0, 3, 6];
        assert_eq!(question(&users, 6, false, false), Some(3));
        assert_eq!(question(&users, 6, true, false), Some(6));
        assert_eq!(question(&users, 4, false, false), Some(3));
        assert_eq!(question(&users, 0, false, false), None);
        assert_eq!(question(&users, 3, true, true), Some(6));
        assert_eq!(question(&users, 6, false, true), None);
    }

    #[test]
    fn only_changed_fields_are_sent() {
        let job: Job = serde_json::from_value(json!({"id":"a","name":"Lama","kind":"agent_turn",
            "schedule":{"kind":"at","at_ms":1000},"payload":{"message":"halo"}})).unwrap();
        let when = Kind::At.text(&job.schedule);
        assert_eq!(changes(&job, Kind::At, "Lama", "halo", &when).unwrap(), json!({}));
        // Waktunya sudah lewat, tetapi tidak diubah.
        assert_eq!(changes(&job, Kind::At, "Baru", "halo", &when).unwrap(), json!({"name":"Baru"}));
        assert_eq!(changes(&job, Kind::Every, "Lama", "halo", "5").unwrap(), json!({"schedule":{"kind":"every","every_ms":300000}}));
        assert!(changes(&job, Kind::At, "", "halo", &when).is_err());
        assert!(changes(&job, Kind::At, "Lama", "", &when).is_err());
        assert!(changes(&job, Kind::Cron, "Lama", "halo", "").is_err());
    }
}
