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

    /// Pilih topik yang lama tidak dipakai. Yang disematkan, terjadwal, atau
    /// sedang dibuka tidak ikut.
    fn choose_old(&mut self, cx: &mut Context<Self>) {
        let today = chrono::Local::now().date_naive();
        let old = self.sessions.iter().filter(|s| {
            stale(s.updated_at.as_deref(), today)
                && !self.pinned.contains(&s.key)
                && !s.running
                && self.current.as_ref() != Some(&s.chat_id)
                && !self.jobs.jobs.iter().any(|j| j.session_key() == Some(s.key.as_str()))
        });
        let keys: Vec<String> = old.map(|s| s.key.clone()).collect();
        if keys.is_empty() {
            self.error = Some(tr!("Tidak ada topik yang lebih dari 30 hari tidak dipakai.", "No topics have been unused for more than 30 days.").into());
        } else {
            self.chosen = Some(keys);
        }
        cx.notify();
    }

    fn archive_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys = self.chosen.take().unwrap_or_default();
        if keys.is_empty() {
            return;
        }
        if self.session().is_some_and(|s| keys.contains(&s.key)) {
            self.new_topic(&NewTopic, window, cx);
        }
        self.archived = Some((keys.clone(), trf!("{} topik diarsipkan", "Topics archived: {}", keys.len()).into()));
        self.cmd(Cmd::Archive(keys, true));
        cx.notify();
    }

    fn ask_delete_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.chosen.clone().unwrap_or_default();
        let rows: Vec<_> = self.sessions.iter().filter(|s| chosen.contains(&s.key)).collect();
        // Gateway menolak menghapus percakapan aplikasi chat.
        let (own, other): (Vec<_>, Vec<_>) = rows.into_iter().partition(|s| s.channel.is_none());
        if own.is_empty() {
            self.error = Some(tr!("Percakapan dari aplikasi chat tidak bisa dihapus dari sini. Arsipkan saja.", "Chat app conversations cannot be deleted here. Archive them instead.").into());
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
            trf!("{scheduled} topik tidak dihapus karena masih punya jadwal. Hapus satu per satu untuk melihat jadwalnya.", "Topics kept because they still have schedules: {scheduled}. Delete them one by one to see the schedules.")
        });
        let failed = failed.map(|err| trf!("Penghapusan berhenti setelah {} topik: {err}", "Deleting stopped after this many topics: {}. {err}", done.len()));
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
                    tr!("Pilih topik", "Select topics").to_string()
                } else {
                    trf!("{count} dipilih", "{count} selected")
                }))
                .child(
                    Button::new("chosen-old")
                        .ghost()
                        .small()
                        .icon(Icon::from(IconName::Clock))
                        .tooltip(tr!("Pilih yang lebih dari 30 hari tidak dipakai", "Select those unused for more than 30 days"))
                        .accessibility_label(tr!("Pilih topik lama", "Select old topics"))
                        .on_click(cx.listener(|this, _, _, cx| this.choose_old(cx))),
                )
                .child(
                    Button::new("chosen-archive")
                        .ghost()
                        .small()
                        .icon(Icon::from(IconName::Archive))
                        .tooltip(tr!("Arsipkan yang dipilih", "Archive selected"))
                        .accessibility_label(tr!("Arsipkan yang dipilih", "Archive selected"))
                        .disabled(count == 0)
                        .on_click(cx.listener(|this, _, window, cx| this.archive_chosen(window, cx))),
                )
                .child(
                    Button::new("chosen-delete")
                        .ghost()
                        .small()
                        .icon(Icon::from(IconName::Trash))
                        .tooltip(tr!("Hapus yang dipilih", "Delete selected"))
                        .accessibility_label(tr!("Hapus yang dipilih", "Delete selected"))
                        .disabled(count == 0)
                        .on_click(cx.listener(|this, _, window, cx| this.ask_delete_chosen(window, cx))),
                )
                .child(
                    Button::new("chosen-cancel")
                        .ghost()
                        .small()
                        .icon(Icon::from(IconName::X))
                        .tooltip(tr!("Selesai memilih", "Finish selecting"))
                        .accessibility_label(tr!("Selesai memilih", "Finish selecting"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.chosen = None;
                            cx.notify();
                        })),
                ),
        )
    }
}

fn stale(updated: Option<&str>, today: chrono::NaiveDate) -> bool {
    let day = updated.and_then(|t| t.get(..10)).and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    day.is_some_and(|d| (today - d).num_days() > 30)
}

#[cfg(test)]
mod tests {
    #[test]
    fn unknown_dates_are_never_old() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        assert!(super::stale(Some("2026-11-20T08:00:00"), today));
        assert!(!super::stale(Some("2026-11-25T08:00:00"), today));
        assert!(!super::stale(None, today) && !super::stale(Some("rusak"), today));
    }
}
