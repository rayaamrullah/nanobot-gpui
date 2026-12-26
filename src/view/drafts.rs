//! Draf per topik. Disimpan bersama semua panel, jadi topik yang dibuka di
//! panel lain tetap membawa tulisannya. Hilang saat aplikasi ditutup.

use super::*;

/// Tulisan yang belum terkirim. Kunci kosong untuk topik baru.
#[derive(Default)]
pub(super) struct Drafts(HashMap<String, Kept>);

impl Global for Drafts {}

#[derive(Default)]
pub(super) struct Kept {
    pub text: String,
    pub files: Vec<Attachment>,
    pub quotes: Vec<crate::quote::Quote>,
}

impl Drafts {
    /// Draf yang sudah ada tidak ditimpa, hanya disambung.
    fn keep(&mut self, key: &str, kept: Kept) {
        if kept.text.trim().is_empty() && kept.files.is_empty() && kept.quotes.is_empty() {
            return;
        }
        let old = self.0.entry(key.to_string()).or_default();
        old.text = match (old.text.trim().is_empty(), kept.text.trim().is_empty()) {
            (true, _) => kept.text,
            (_, true) => std::mem::take(&mut old.text),
            _ => format!("{}\n\n{}", old.text.trim_end(), kept.text),
        };
        old.files.extend(kept.files);
        old.quotes.extend(kept.quotes);
    }
}

pub(super) fn has(chat_id: &str, cx: &App) -> bool {
    cx.try_global::<Drafts>().is_some_and(|d| d.0.contains_key(chat_id))
}

/// Topiknya sudah dihapus.
pub(super) fn forget(keys: &[String], cx: &mut App) {
    cx.default_global::<Drafts>().0.retain(|chat, _| chat.is_empty() || !keys.contains(&crate::history::session_key(chat)));
}

impl Shell {
    /// Simpan isi kotak untuk topik ini, lalu kosongkan. Dipanggil sebelum
    /// percakapan di layar diganti.
    pub(super) fn stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Suntingan pesan lama dibatalkan; draf aslinya kembali dulu.
        self.stop_edit(window, cx);
        let kept = Kept {
            text: self.composer.read(cx).value().to_string(),
            files: std::mem::take(&mut self.files),
            quotes: std::mem::take(&mut self.quotes),
        };
        if !kept.text.is_empty() {
            self.composer.update(cx, |s, cx| s.set_value("", window, cx));
            self.menu.clear();
        }
        // Obrolan sementara tidak meninggalkan apa pun.
        if !self.is_temporary() {
            let key = self.current.clone().unwrap_or_default();
            cx.default_global::<Drafts>().keep(&key, kept);
        }
        if std::mem::take(&mut self.opening) && self.is_temporary() {
            self.cmd(Cmd::Abandon(self.ticket));
        }
        // Topik baru yang masih dibuat tidak lagi milik layar ini.
        self.ticket += 1;
        window.refresh();
    }

    /// Kembalikan draf topik yang baru dibuka.
    pub(super) fn unstash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.current.clone().unwrap_or_default();
        let Some(kept) = cx.default_global::<Drafts>().0.remove(&key) else { return };
        self.files = kept.files;
        self.quotes = kept.quotes;
        self.fill_composer(kept.text, window, cx);
    }

    /// Titipkan tulisan yang datang setelah topiknya ditinggalkan.
    pub(super) fn leave_draft(&self, chat_id: Option<String>, kept: Kept, cx: &mut App) {
        cx.default_global::<Drafts>().keep(&chat_id.unwrap_or_default(), kept);
    }
}

#[cfg(test)]
mod tests {
    use super::{Drafts, Kept};

    fn text(text: &str) -> Kept {
        Kept { text: text.into(), ..Kept::default() }
    }

    #[test]
    fn drafts_stay_with_their_topic() {
        let mut drafts = Drafts::default();
        drafts.keep("a", text("satu"));
        drafts.keep("", text("topik baru"));
        drafts.keep("b", text("  "));
        assert_eq!(drafts.0["a"].text, "satu");
        assert_eq!(drafts.0[""].text, "topik baru");
        assert!(!drafts.0.contains_key("b"));
    }

    #[test]
    fn a_second_draft_is_added_not_replaced() {
        let mut drafts = Drafts::default();
        drafts.keep("a", text("satu"));
        drafts.keep("a", text("dua"));
        drafts.keep("a", Kept { quotes: vec![crate::quote::Quote::new(false, "kutipan", true)], ..Kept::default() });
        assert_eq!(drafts.0["a"].text, "satu\n\ndua");
        assert_eq!(drafts.0["a"].quotes[0].text, "kutipan");
    }
}
