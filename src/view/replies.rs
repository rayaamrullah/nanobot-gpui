//! Membalas satu atau beberapa pesan sekaligus.

use super::*;
use crate::quote::{self, Quote};

fn author(quote: &Quote) -> &'static str {
    if quote.mine { tr!("Kamu", "You") } else { "nanobot" }
}

/// Blok terakhir sebelum `before` yang memuat pesan ini.
fn origin(blocks: &[Block], quote: &Quote, before: usize) -> Option<usize> {
    blocks[..before.min(blocks.len())].iter().rposition(|block| match block {
        Block::User { text, .. } => quote.mine && quote.is_from(quote::split(text).1),
        Block::Answer { text, .. } => !quote.mine && quote.is_from(text),
        _ => false,
    })
}

/// Nomor balasan, sama seperti di isi pesannya.
fn numbered(i: usize, quotes: &[Quote]) -> Option<usize> {
    (quotes.len() > 1).then_some(i + 1)
}

/// Isi pesan dalam satu baris, tanpa tanda markdown kalau dari agent.
fn preview(quote: &Quote) -> SharedString {
    let plain = if quote.mine { String::new() } else { shelf::excerpt(&quote.text) };
    if plain.is_empty() { one_line(&quote.text) } else { one_line(&plain) }
}

impl Shell {
    /// Tambahkan pesan ini ke daftar yang dibalas.
    pub(super) fn reply_to(&mut self, index: usize, picked: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.error = Some(tr!("Selesaikan atau batalkan suntingannya dulu, baru balas pesan lain.", "Finish or cancel the edit before replying to another message.").into());
            cx.notify();
            return;
        }
        let quote = match self.transcript.blocks.get(index) {
            Some(Block::Answer { text, .. }) => {
                let picked = picked.filter(|t| !t.trim().is_empty());
                Quote::new(false, picked.as_deref().unwrap_or(text), picked.is_some())
            }
            Some(Block::User { text, media, .. }) => {
                let own = quote::split(text).1.trim();
                let names = || media.iter().map(|m| attach::display_name(&m.name)).collect::<Vec<_>>().join(", ");
                Quote::new(true, &if own.is_empty() { names() } else { own.to_string() }, false)
            }
            _ => return,
        };
        if !quote.text.is_empty() && !quote::add(&mut self.quotes, quote) {
            self.error = Some(tr!("Pesan yang dibalas sudah terlalu panjang. Buang salah satu dulu.", "The messages you are replying to are too long. Remove one first.").into());
        }
        self.quotes_scroll.scroll_to_bottom();
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub(super) fn reply_button(&self, index: usize, tip: &'static str, cx: &Context<Self>) -> Button {
        Button::new(("reply", index))
            .ghost()
            .xsmall()
            .icon(Icon::from(IconName::Reply))
            .tooltip(tip)
            .accessibility_label(tr!("Balas", "Reply"))
            .on_click(cx.listener(move |this, _, window, cx| {
                let picked = this.picked.take().filter(|(at, _)| *at == index).map(|(_, text)| text);
                this.reply_to(index, picked, window, cx);
            }))
    }

    /// Menu klik kanan sebuah pesan.
    pub(super) fn message_menu(&self, index: usize, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let shell = cx.entity().downgrade();
        move |menu, _, cx| {
            let picked = shell
                .upgrade()
                .and_then(|s| s.read(cx).texts.get(index).cloned().flatten())
                .map(|state| state.read(cx).selected_text())
                .filter(|t| !t.trim().is_empty());
            let reply = {
                let (shell, picked) = (shell.clone(), picked.clone());
                let label = if picked.is_some() { tr!("Balas teks yang dipilih", "Reply to the selected text") } else { tr!("Balas", "Reply") };
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let _ = shell.update(cx, |this, cx| this.reply_to(index, picked.clone(), window, cx));
                })
            };
            let copy = {
                let shell = shell.clone();
                PopupMenuItem::new(tr!("Salin", "Copy")).on_click(move |_, _, cx| {
                    let text = picked.clone().or_else(|| match shell.upgrade()?.read(cx).transcript.blocks.get(index)? {
                        Block::User { text, .. } => Some(quote::split(text).1.to_string()),
                        Block::Answer { text, .. } => Some(text.clone()),
                        _ => None,
                    });
                    if let Some(text) = text {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                })
            };
            menu.item(reply).item(copy)
        }
    }

    /// Gulir ke pesan yang dibalas.
    fn go_origin(&mut self, quote: &Quote, before: usize, cx: &mut Context<Self>) {
        match origin(&self.transcript.blocks, quote, before) {
            Some(at) => {
                self.marked = Some(at);
                self.scroller.update(cx, |s, cx| {
                    s.scroll_to_item(at, cx);
                });
            }
            None if self.older.is_some() => {
                self.error = Some(tr!("Pesan aslinya belum dimuat. Gulir ke paling atas, lalu muat pesan lama.", "The original message is not loaded yet. Scroll to the top and load older messages.").into());
            }
            None => self.error = Some(tr!("Pesan aslinya tidak ditemukan di topik ini.", "The original message was not found in this topic.").into()),
        }
        cx.notify();
    }

    /// `number` hanya untuk balasan ganda.
    fn quote_row(&self, id: ElementId, number: Option<usize>, quote: &Quote, before: usize, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let target = quote.clone();
        div()
            .id(id)
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .child(Icon::from(IconName::Reply).size_4().flex_none().text_color(theme.primary))
            .children(number.map(|n| div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(theme.primary).child(n.to_string())))
            .child(div().flex_none().text_xs().font_weight(FontWeight::SEMIBOLD).child(author(quote)))
            .child(div().flex_1().min_w_0().truncate().text_color(theme.muted_foreground).child(preview(quote)))
            .on_click(cx.listener(move |this, _, _, cx| this.go_origin(&target, before, cx)))
    }

    /// Pesan yang akan dibalas, di atas kotak pesan.
    pub(super) fn render_replies(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.theme();
        let row = |(i, quote): (usize, &Quote)| {
            div()
                .h(px(30.))
                .flex_none()
                .pl_3()
                .pr_0p5()
                .flex()
                .items_center()
                .gap_2()
                .child(self.quote_row(("reply-row", i).into(), numbered(i, &self.quotes), quote, usize::MAX, cx).flex_1())
                .child(
                    Button::new(("drop-reply", i))
                        .ghost()
                        .small()
                        .icon(Icon::from(IconName::X))
                        .accessibility_label(tr!("Batal membalas pesan ini", "Stop replying to this message"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if i < this.quotes.len() {
                                this.quotes.remove(i);
                            }
                            cx.notify();
                        })),
                )
        };
        (!self.quotes.is_empty()).then(|| {
            div()
                .id("replies")
                .mx_1()
                .mb_2()
                .py_0p5()
                // Baris kesembilan tampil separuh, tanda bahwa daftarnya bisa digulir.
                .max_h(px(259.))
                .track_scroll(&self.quotes_scroll)
                .overflow_y_scroll()
                .rounded(theme.radius)
                .bg(theme.muted)
                .children(self.quotes.iter().enumerate().map(row))
        })
    }

    /// Pesan yang dibalas, di atas gelembung yang sudah terkirim.
    pub(super) fn render_quoted(&self, index: usize, quotes: &[Quote], cx: &Context<Self>) -> Option<Div> {
        let theme = cx.theme();
        (!quotes.is_empty()).then(|| {
            div().max_w(relative(0.82)).flex().flex_col().items_end().gap_1().children(quotes.iter().enumerate().map(|(i, quote)| {
                self.quote_row(SharedString::from(format!("quoted-{index}-{i}")).into(), numbered(i, quotes), quote, index, cx)
                    .max_w_full()
                    .px_2()
                    .py_0p5()
                    .rounded(theme.radius)
                    .text_sm()
                    .hover(|d| d.bg(theme.muted))
            }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::origin;
    use crate::quote::{self, Quote};
    use crate::transcript::Block;

    #[test]
    fn a_reply_leads_back_to_its_message() {
        let user = |text: &str| Block::User { text: text.into(), media: vec![], source: None };
        let answer = |text: &str| Block::Answer { text: text.into(), streaming: false };
        let reply = quote::join(&[Quote::new(false, "harga naik", true)], "kenapa?");
        let blocks = [user("harga naik"), answer("**harga** naik"), user(&reply), answer("harga naik lagi")];
        let at = |mine, text: &str, before| origin(&blocks, &Quote::new(mine, text, true), before);
        assert_eq!(at(false, "harga naik", 2), Some(1));
        assert_eq!(at(true, "harga naik", 4), Some(0));
        assert_eq!(at(true, "kenapa?", usize::MAX), Some(2));
        assert_eq!(at(false, "tidak ada", usize::MAX), None);
    }
}
