//! Memilih beberapa topik sekaligus.

use super::*;

impl Shell {
    pub(super) fn toggle_chosen(&mut self, key: &str, cx: &mut Context<Self>) {
        let chosen = self.chosen.get_or_insert_with(Vec::new);
        match chosen.iter().position(|k| k == key) {
            Some(at) => {
                chosen.remove(at);
            }
            None => chosen.push(key.to_string()),
        }
        cx.notify();
    }

    /// Topik yang sudah hilang dari daftar tidak boleh ikut diproses.
    pub(super) fn prune_chosen(&mut self) {
        if let Some(chosen) = &mut self.chosen {
            chosen.retain(|key| self.sessions.iter().any(|s| s.key == *key));
        }
    }

    fn archive_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys = self.chosen.take().unwrap_or_default();
        if keys.is_empty() {
            return;
        }
        if self.session().is_some_and(|s| keys.contains(&s.key)) {
            self.new_topic(&NewTopic, window, cx);
        }
        self.archived = Some((keys.clone(), format!("{} topik diarsipkan", keys.len()).into()));
        self.cmd(Cmd::Archive(keys, true));
        cx.notify();
    }

    fn ask_delete_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.chosen.clone().unwrap_or_default();
        let rows: Vec<_> = self.sessions.iter().filter(|s| chosen.contains(&s.key)).collect();
        // Gateway menolak menghapus percakapan aplikasi chat.
        let (own, other): (Vec<_>, Vec<_>) = rows.into_iter().partition(|s| s.channel.is_none());
        if own.is_empty() {
            self.error = Some("Percakapan dari aplikasi chat tidak bisa dihapus dari sini. Arsipkan saja.".into());
        } else {
            self.dialog = Some(Dialog::DeleteMany {
                topics: own.iter().map(|s| (s.key.clone(), one_line(&s.title))).collect(),
                skipped: other.len(),
            });
            self.dialog_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn on_deleted_many(
        &mut self,
        done: Vec<String>,
        scheduled: usize,
        failed: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session().is_some_and(|s| done.contains(&s.key)) {
            self.new_topic(&NewTopic, window, cx);
        }
        self.sessions.retain(|s| !done.contains(&s.key));
        self.chosen = None;
        self.rebuild_rows(cx);
        let kept = (scheduled > 0).then(|| {
            format!("{scheduled} topik tidak dihapus karena masih punya jadwal. Hapus satu per satu untuk melihat jadwalnya.")
        });
        let failed = failed.map(|err| format!("Penghapusan berhenti setelah {} topik: {err}", done.len()));
        let notes: Vec<_> = failed.into_iter().chain(kept).collect();
        if !notes.is_empty() {
            self.error = Some(notes.join(" "));
        }
    }

    pub(super) fn render_chosen(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.theme();
        let count = self.chosen.as_ref()?.len();
        Some(
            div()
                .px_2()
                .py_2()
                .border_t_1()
                .border_color(theme.sidebar_border)
                .flex()
                .items_center()
                .child(div().flex_1().px_2().text_color(theme.muted_foreground).child(if count == 0 {
                    "Pilih topik".to_string()
                } else {
                    format!("{count} dipilih")
                }))
                .child(
                    Button::new("chosen-archive")
                        .ghost()
                        .small()
                        .icon(Icon::from(IconName::Archive))
                        .tooltip("Arsipkan yang dipilih")
                        .accessibility_label("Arsipkan yang dipilih")
                        .disabled(count == 0)
                        .on_click(cx.listener(|this, _, window, cx| this.archive_chosen(window, cx))),
                )
                .child(
                    Button::new("chosen-delete")
                        .ghost()
                        .small()
                        .icon(Icon::from(IconName::Trash))
                        .tooltip("Hapus yang dipilih")
                        .accessibility_label("Hapus yang dipilih")
                        .disabled(count == 0)
                        .on_click(cx.listener(|this, _, window, cx| this.ask_delete_chosen(window, cx))),
                )
                .child(
                    Button::new("chosen-cancel")
                        .ghost()
                        .small()
                        .icon(Icon::from(IconName::X))
                        .tooltip("Selesai memilih")
                        .accessibility_label("Selesai memilih")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.chosen = None;
                            cx.notify();
                        })),
                ),
        )
    }
}
