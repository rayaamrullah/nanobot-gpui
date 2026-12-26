//! Daftar arsip, mengedit pesan terkirim, dan notifikasi Windows.

use super::*;
use crate::transcript::edit_refusal;

/// Pesan yang sedang diedit, dan draf yang tadi ada di kotak.
pub(super) struct Editing {
    pub source: String,
    /// Pesan pengguna sesudahnya, yang ikut hilang.
    pub later: usize,
    pub has_media: bool,
    pub draft: String,
}

const JOBS_TAG: &str = "jadwal";

impl Shell {
    // ----------------------------------------------------------- arsip

    pub(super) fn open_shelf(&mut self, cx: &mut Context<Self>) {
        self.jobs.open = false;
        self.thread = None;
        self.shelf_open = true;
        self.library = None;
        self.error = None;
        self.cmd(Cmd::Sessions);
        cx.notify();
    }

    pub(super) fn restore(&mut self, key: &str, cx: &mut Context<Self>) {
        self.archived = None;
        self.error = None;
        self.cmd(Cmd::Archive(vec![key.to_string()], false));
        cx.notify();
    }

    pub(super) fn render_shelf(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let hover = theme.muted.opacity(0.6);
        let today = chrono::Local::now().date_naive();
        let rows = self.shelf.iter().map(|session| {
            let (chat, key, delete) = (session.chat_id.clone(), session.key.clone(), session.key.clone());
            let place = session.channel.clone().unwrap_or_default();
            let age = age_group(session.updated_at.as_deref(), today);
            let detail = if place.is_empty() { age.to_string() } else { format!("{place} · {age}") };
            div()
                .border_t_1()
                .border_color(theme.border)
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id(SharedString::from(format!("shelf-{}", session.key)))
                        .flex_1()
                        .min_w_0()
                        .py_2p5()
                        .px_2()
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(one_line(&session.title)))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(detail))
                        .on_click(cx.listener(move |this, _, window, cx| this.open(chat.clone(), window, cx))),
                )
                .child(
                    Button::new(SharedString::from(format!("restore-{}", session.key)))
                        .small()
                        .label(tr!("Kembalikan", "Restore"))
                        .tooltip(tr!("Tampilkan lagi di daftar topik", "Show in the topic list again"))
                        .on_click(cx.listener(move |this, _, _, cx| this.restore(&key, cx))),
                )
                .when(session.channel.is_none(), |d| {
                    d.child(
                        Button::new(SharedString::from(format!("shelf-delete-{}", session.key)))
                            .ghost()
                            .small()
                            .icon(Icon::from(IconName::Trash))
                            .tooltip(tr!("Hapus permanen", "Delete permanently"))
                            .accessibility_label(trf!("Hapus {}", "Delete {}", one_line(&session.title)))
                            .on_click(cx.listener(move |this, _, window, cx| this.ask_delete(delete.clone(), window, cx))),
                    )
                })
        });
        div()
            .id("shelf")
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
                    .pt_4()
                    .pb_8()
                    .flex()
                    .flex_col()
                    .child(div().pb_5().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(tr!("Arsip", "Archive")))
                    .children(self.error.clone().map(|message| div().pb_3().text_color(theme.danger).child(message)))
                    .when(self.shelf.is_empty(), |d| {
                        d.child(div().text_color(theme.muted_foreground).child(
                            tr!("Belum ada topik yang diarsipkan. Klik kanan sebuah topik, lalu pilih Arsipkan.", "No archived topics yet. Right-click a topic, then choose Archive."),
                        ))
                    })
                    .children(rows),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------ edit

    /// Pesan di blok ini boleh diedit dari sini.
    pub(super) fn can_edit(&self, index: usize) -> bool {
        let Some(Block::User { text, source: Some(_), .. }) = self.transcript.blocks.get(index) else { return false };
        !self.working
            && self.editing.is_none()
            && matches!(self.link, Link::Online)
            && self.session().is_some_and(|s| s.channel.is_none())
            && edit_refusal(text).is_none()
    }

    pub(super) fn start_edit(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit(index) {
            return;
        }
        let Some(Block::User { text, source: Some(source), media }) = self.transcript.blocks.get(index).cloned() else { return };
        let later = self.transcript.blocks[index + 1..].iter().filter(|b| matches!(b, Block::User { .. })).count();
        let draft = self.composer.read(cx).value().to_string();
        self.editing = Some(Editing { source, later, has_media: !media.is_empty(), draft });
        self.error = None;
        self.fill_composer(text, window, cx);
        cx.notify();
    }

    /// Kembali ke draf semula tanpa mengirim apa pun.
    pub(super) fn stop_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = self.editing.take() {
            self.fill_composer(editing.draft, window, cx);
            cx.notify();
        }
    }

    pub(super) fn fill_composer(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |s, cx| {
            s.set_value("", window, cx);
            // `insert` menaruh kursor di akhir teks, `set_value` di awal.
            s.insert(text, window, cx);
            s.focus(window, cx);
        });
        self.menu.clear();
    }

    pub(super) fn submit_edit(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &self.editing else { return };
        let refusal = if self.working {
            Some(tr!("Agent masih bekerja di topik ini. Tunggu selesai atau hentikan dulu.", "The agent is still working in this topic. Wait for it to finish or stop it first."))
        } else if text.is_empty() && !editing.has_media {
            Some(tr!("Pesannya kosong. Tulis sesuatu, atau batalkan suntingannya.", "The message is empty. Write something, or cancel the edit."))
        } else {
            edit_refusal(&text)
        };
        if let Some(refusal) = refusal {
            self.error = Some(refusal.into());
            cx.notify();
            return;
        }
        let (Some(chat_id), source) = (self.current.clone(), editing.source.clone()) else { return };
        self.error = None;
        self.working = true;
        self.awaiting.insert(chat_id.clone());
        self.cmd(Cmd::Edit { chat_id, source, text });
        self.stop_edit(window, cx);
        cx.notify();
    }

    pub(super) fn edit_failed(&mut self, chat_id: String, source: String, text: String, message: String, window: &mut Window, cx: &mut Context<Self>) {
        self.awaiting.remove(&chat_id);
        if self.current.as_ref() != Some(&chat_id) {
            return;
        }
        self.working = false;
        self.error = Some(message);
        let found = self.transcript.blocks.iter().position(|b| matches!(b, Block::User { source: Some(s), .. } if *s == source));
        // Teks suntingan dikembalikan, kecuali sudah ada tulisan baru.
        if let Some(index) = found.filter(|_| self.composer.read(cx).value().trim().is_empty()) {
            let error = self.error.take();
            self.start_edit(index, window, cx);
            self.fill_composer(text, window, cx);
            self.error = error;
        }
    }

    pub(super) fn render_editing(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let editing = self.editing.as_ref()?;
        let theme = cx.theme();
        let note = match editing.later {
            0 => tr!("Mengedit pesan. Balasannya akan diganti.", "Editing a message. Its reply will be replaced.").to_string(),
            n => trf!("Mengedit pesan. Balasannya dan {n} pesanmu sesudahnya akan dihapus.", "Editing a message. Its reply and your later messages ({n}) will be deleted."),
        };
        Some(
            div()
                .mb_2()
                .pl_3()
                .pr_1p5()
                .py_1()
                .flex()
                .items_center()
                .gap_2()
                .rounded(theme.radius)
                .bg(theme.muted)
                .child(Icon::from(IconName::Pencil).size_4().text_color(theme.primary))
                .child(div().flex_1().min_w_0().child(note))
                .child(
                    Button::new("cancel-edit")
                        .ghost()
                        .small()
                        .label(tr!("Batal", "Cancel"))
                        .on_click(cx.listener(|this, _, window, cx| this.stop_edit(window, cx))),
                ),
        )
    }

    // ------------------------------------------------------ notifikasi

    /// Hanya untuk giliran yang dimulai dari sini, dan hanya kalau jendelanya
    /// tidak sedang dipakai. Jadwal yang rutin jalan tidak ikut memberi tahu.
    pub(super) fn notify_turn(&mut self, chat_id: &str, outcome: Option<&str>, window: &Window, cx: &mut Context<Self>) {
        if !self.awaiting.remove(chat_id) || outcome == Some("cancelled") {
            return;
        }
        if crate::prefs::get(cx).sound {
            chime();
        }
        if window.is_window_active() {
            return;
        }
        let here = self.current.as_deref() == Some(chat_id);
        let answer = here.then(|| match self.transcript.blocks.last() {
            Some(Block::Answer { text, .. }) => Some(excerpt(text)),
            _ => None,
        });
        let body = match outcome {
            Some("failed" | "interrupted") => tr!("Agent berhenti sebelum selesai.", "The agent stopped before finishing.").to_string(),
            _ => answer.flatten().filter(|t| !t.is_empty()).unwrap_or_else(|| tr!("Jawaban sudah siap.", "The answer is ready.").into()),
        };
        let title = self
            .sessions
            .iter()
            .chain(&self.shelf)
            .find(|s| s.chat_id == chat_id)
            .map(|s| one_line(&s.title))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "nanobot".into());
        cx.show_system_notification(SystemNotification {
            tag: chat_id.to_string().into(),
            title,
            body: body.into(),
            actions: Vec::new(),
        });
    }

    pub(super) fn notify_failures(&self, new: &[crate::jobs::Job], window: &Window, cx: &mut Context<Self>) {
        if window.is_window_active() || self.owner.is_some() {
            return;
        }
        let failed = crate::jobs::new_failures(&self.jobs.jobs, new);
        let names: Vec<_> = failed.iter().map(|j| one_line(&j.name).to_string()).collect();
        if names.is_empty() {
            return;
        }
        cx.show_system_notification(SystemNotification {
            tag: JOBS_TAG.into(),
            title: if names.len() == 1 { tr!("Jadwal gagal", "Schedule failed").into() } else { trf!("{} jadwal gagal", "{} schedules failed", names.len()).into() },
            body: names.join(", ").into(),
            actions: Vec::new(),
        });
    }

    /// Notifikasi diklik: bawa jendela ke depan dan buka yang dimaksud.
    pub(super) fn on_notification(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        window.activate_window();
        if tag == JOBS_TAG {
            self.open_jobs(cx);
        } else {
            self.open(tag.to_string(), window, cx);
        }
    }
}

/// Bunyi pemberitahuan sesuai skema suara Windows.
fn chime() {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn MessageBeep(kind: u32) -> i32;
        }
        // SAFETY: tanpa pointer, dan bunyinya diputar di belakang.
        unsafe { MessageBeep(0x40) };
    }
}

/// Awal jawaban tanpa tanda markdown, cukup untuk dua baris notifikasi.
pub(super) fn excerpt(text: &str) -> String {
    let plain: Vec<&str> = text
        .lines()
        .map(|l| l.trim().trim_start_matches(['#', '>', '-', '*', ' ']))
        .take_while(|l| !l.starts_with("```") && !l.starts_with('|'))
        .filter(|l| !l.is_empty())
        .collect();
    let plain = plain.join(" ").replace("**", "").replace('`', "");
    match plain.char_indices().nth(140) {
        Some((end, _)) => format!("{}…", plain[..end].trim_end()),
        None => plain,
    }
}

#[cfg(test)]
mod tests {
    use super::excerpt;

    #[test]
    fn a_notification_shows_plain_words() {
        assert_eq!(excerpt("## Hasil\n\nAda **tiga** `opsi`.\n\n| a | b |"), "Hasil Ada tiga opsi.");
        assert_eq!(excerpt("```rust\nx\n```"), "");
        assert!(excerpt(&"kata ".repeat(100)).chars().count() <= 141);
    }
}
