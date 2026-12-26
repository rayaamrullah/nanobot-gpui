//! Halaman Sambungan, kartu tautan, dan gambar latar.

use super::*;
use crate::linked::{Request, Row, State};
use crate::prefs;
use crate::webcard::{self, Card};

/// Kartu tautan yang sudah siap digambar.
pub(super) struct Web {
    title: SharedString,
    description: SharedString,
    domain: SharedString,
    pub image: Option<Arc<Image>>,
}

/// Lebar terkecil satu panel; di bawah ini kotak pesannya tidak muat.
pub(super) const PANE: f32 = 440.;
/// Panel di samping panel utama, paling banyak.
const PANES: usize = 3;

/// Satu panel samping selalu tampil kalau ada.
fn shown(width: f32, panes: usize) -> usize {
    panes.min(((width / PANE) as usize).saturating_sub(1).max(1))
}

impl Shell {
    // ----------------------------------------------------- pratinjau tautan

    /// Alamat di jawaban ini, sekaligus meminta kartu yang belum ada.
    fn want_cards(&mut self, index: usize, cx: &App) -> Vec<String> {
        if !prefs::get(cx).links {
            return Vec::new();
        }
        let Some(Block::Answer { text, streaming: false }) = self.transcript.blocks.get(index) else { return Vec::new() };
        let size = text.len();
        let urls = match self.linked.get(&index) {
            Some((len, urls)) if *len == size => urls.clone(),
            _ => {
                let urls = webcard::urls(text);
                self.linked.insert(index, (size, urls.clone()));
                urls
            }
        };
        for url in &urls {
            if !self.cards.contains_key(url) {
                self.cards.insert(url.clone(), None);
                self.cmd(Cmd::Card(url.clone()));
            }
        }
        urls
    }

    pub(super) fn on_card(&mut self, url: String, card: Option<Card>, cx: &mut Context<Self>) {
        // Topiknya sudah ditinggalkan, atau situsnya tidak punya pratinjau.
        let (Some(slot), Some(card)) = (self.cards.get_mut(&url), card) else { return };
        *slot = Some(Web {
            title: one_line(if card.title.is_empty() { &card.domain } else { &card.title }),
            description: one_line(&card.description),
            domain: card.domain.into(),
            image: card.jpeg.map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Jpeg, bytes))),
        });
        self.scroller.update(cx, |s, cx| s.remeasure(cx));
    }

    pub(super) fn render_cards(&mut self, index: usize, cx: &mut Context<Self>) -> Option<Div> {
        let urls = self.want_cards(index, cx);
        let theme = cx.theme();
        let cards: Vec<_> = urls
            .into_iter()
            .filter_map(|url| self.cards.get(&url).and_then(Option::as_ref).map(|web| (url, web)))
            .enumerate()
            .map(|(i, (url, web))| {
                let (hover, tip) = (theme.muted, SharedString::from(url.clone()));
                div()
                    .id(SharedString::from(format!("card-{index}-{i}")))
                    .w_full()
                    .max_w(px(460.))
                    .h(px(76.))
                    .flex()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(move |_, _, cx| cx.open_url(&url))
                    .children(web.image.clone().map(|image| img(image).flex_none().w(px(108.)).h_full().object_fit(ObjectFit::Cover)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_3()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(web.title.clone()))
                            .when(!web.description.is_empty(), |d| {
                                d.child(div().truncate().text_xs().text_color(theme.muted_foreground).child(web.description.clone()))
                            })
                            .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(web.domain.clone())),
                    )
            })
            .collect();
        (!cards.is_empty()).then(|| div().pt_2().flex().flex_col().gap_2().children(cards))
    }

    pub(super) fn drop_cards(&mut self, cx: &mut App) {
        self.linked.clear();
        for (_, web) in self.cards.drain() {
            if let Some(image) = web.and_then(|w| w.image) {
                image.remove_asset(cx);
            }
        }
    }

    // --------------------------------------------------------- gambar latar

    /// Samakan gambar yang tampil dengan setelan.
    pub(super) fn load_backdrop(&mut self, cx: &mut Context<Self>) {
        let wanted = prefs::get(cx).backdrop;
        if self.backdrop.as_ref().map(|(path, _)| path) == wanted.as_ref() {
            return;
        }
        if let Some((_, old)) = self.backdrop.take() {
            old.remove_asset(cx);
        }
        // Berkas yang hilang berarti tanpa latar.
        self.backdrop = wanted.and_then(|path| {
            let bytes = std::fs::read(&path).ok()?;
            Some((path, Arc::new(Image::from_bytes(ImageFormat::Png, bytes))))
        });
    }

    pub(super) fn choose_backdrop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.choosing, true) {
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let path = match picked {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let saved = match path {
                Some(path) => Some(cx.background_spawn(async move { prefs::keep_backdrop(&path) }).await),
                None => None,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.choosing = false;
                match saved {
                    Some(Ok(path)) => this.set_backdrop(Some(path), window, cx),
                    Some(Err(err)) => this.error = Some(trf!("Gambar latar tidak bisa dipakai: {err:#}", "That image cannot be used as a background: {err:#}")),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn set_backdrop(&mut self, path: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let old = prefs::get(cx).backdrop;
        self.set_prefs(|p| p.backdrop = path, window, cx);
        self.load_backdrop(cx);
        // Salinannya milik aplikasi ini, jadi yang lama dibuang.
        if let Some(old) = old.filter(|o| prefs::get(cx).backdrop.as_ref() != Some(o)) {
            prefs::forget_backdrop(&old);
        }
        cx.notify();
    }

    /// Gambar, lalu selapis warna latar supaya teksnya tetap terbaca.
    pub(super) fn render_backdrop(&self, cx: &App) -> Option<Div> {
        let (_, image) = self.backdrop.as_ref()?;
        let veil = if prefs::get(cx).backdrop_clear { 0.86 } else { 0.93 };
        Some(
            div()
                .absolute()
                .inset_0()
                .child(img(image.clone()).size_full().object_fit(ObjectFit::Cover))
                .child(div().absolute().inset_0().bg(cx.theme().background.opacity(veil))),
        )
    }

    // ---------------------------------------------------------------- panel

    /// Masih cukup lebar untuk satu panel lagi. Yang pertama selalu boleh.
    pub(super) fn fits_pane(&self, window: &Window) -> bool {
        let n = self.panes.len();
        n == 0 || n < PANES && f32::from(window.viewport_size().width) >= PANE * (n as f32 + 2.)
    }

    /// Panel samping yang muat di jendela ini; sisanya menunggu sampai dilebarkan.
    pub(super) fn shown_panes(&self, window: &Window) -> usize {
        shown(f32::from(window.viewport_size().width), self.panes.len())
    }

    /// Bagi rata lebarnya setelah jumlah panel berubah.
    pub(super) fn share_panes(&mut self, cx: &mut Context<Self>) {
        self.ratio = 1. / (self.panes.len() as f32 + 1.);
        self.share = self.ratio;
        let share = self.share;
        for pane in self.panes.clone() {
            pane.update(cx, |pane, _| pane.share = share);
        }
    }

    // ------------------------------------------------------------ sambungan

    pub(super) fn act_link(&mut self, action: &'static str, name: &str, cx: &mut Context<Self>) {
        let Some(library) = &mut self.library else { return };
        library.busy = Some(name.to_string());
        library.note = None;
        self.cmd(Cmd::LinkAct { action, name: name.to_string() });
        cx.notify();
    }

    pub(super) fn on_link_act(&mut self, result: Result<(bool, String), String>) {
        let Some(library) = &mut self.library else { return };
        // Pesan berhasil dari gateway hanya ada dalam bahasa Inggris.
        let name = library.busy.take().unwrap_or_default();
        let title = library
            .linked
            .iter()
            .flatten()
            .flat_map(|l| l.mcp.iter().chain(&l.apps))
            .find(|r| r.name == name)
            .map(|r| r.title.clone());
        library.note = Some(match result {
            Ok((true, _)) => (true, title.map_or_else(|| tr!("Selesai.", "Done.").into(), |t| trf!("{t} berhasil dicek dan bisa dipakai.", "{t} was tested and works.").into())),
            Ok((false, message)) if message.is_empty() => (false, tr!("Gagal, tanpa penjelasan dari gateway.", "Failed, with no explanation from the gateway.").into()),
            Ok((false, message)) => (false, message.into()),
            Err(message) => (false, message.into()),
        });
        self.load_library();
    }

    fn link_row(&self, id: &'static str, row: &Row, busy: bool, action: Option<(&'static str, &'static str)>, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let color = match row.status.state() {
            State::Good => theme.success,
            State::Bad => theme.danger,
            State::Idle => theme.muted_foreground,
        };
        let name = row.name.clone();
        div()
            .border_t_1()
            .border_color(theme.border)
            .py_2p5()
            .px_2()
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(row.title.clone()))
                    .when(!row.detail.is_empty(), |d| d.child(div().truncate().text_xs().text_color(theme.muted_foreground).child(one_line(&row.detail)))),
            )
            .child(div().flex_none().text_xs().text_color(color).child(row.status.label()))
            .children(action.filter(|_| row.testable).map(|(action, label)| {
                Button::new(SharedString::from(format!("{id}-{name}")))
                    .small()
                    .label(if busy { tr!("Mengecek", "Checking") } else { label })
                    .disabled(self.library.as_ref().is_some_and(|l| l.busy.is_some()))
                    .on_click(cx.listener(move |this, _, _, cx| this.act_link(action, &name, cx)))
            }))
    }

    fn request_row(&self, request: &Request, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let (ask, deny) = (request.clone(), request.code.clone());
        let waiting = self.library.as_ref().is_some_and(|l| l.busy.is_some());
        let until = request.expires_ms.map(|ms| trf!("berlaku sampai {}", "valid until {}", crate::jobs::moment(ms, chrono::Local::now())));
        div()
            .border_t_1()
            .border_color(theme.border)
            .py_2p5()
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(request.sender.clone()))
                    .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(
                        [Some(request.channel.clone()), Some(trf!("kode {}", "code {}", request.code)), until].into_iter().flatten().collect::<Vec<_>>().join(" · "),
                    )),
            )
            .child(Button::new(SharedString::from(format!("deny-{deny}"))).small().ghost().label(tr!("Tolak", "Deny")).disabled(waiting).on_click(
                cx.listener(move |this, _, _, cx| this.act_link("settings.pairing.deny", &deny, cx)),
            ))
            .child(Button::new(SharedString::from(format!("approve-{}", ask.code))).small().label(tr!("Izinkan", "Allow")).disabled(waiting).on_click(
                cx.listener(move |this, _, window, cx| {
                    this.dialog = Some(Dialog::Pair { code: ask.code.clone(), who: ask.sender.clone().into(), channel: ask.channel.clone().into() });
                    this.dialog_focus.focus(window, cx);
                    cx.notify();
                }),
            ))
    }

    pub(super) fn render_linked(&self, library: &library::Library, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let page = div().child(self.page_title(tr!("Sambungan", "Connections")));
        let linked = match &library.linked {
            Some(Ok(linked)) => linked,
            other => return page.child(self.waiting_or(other.as_ref().and_then(|r| r.as_ref().err()), tr!("Memuat sambungan", "Loading connections"), cx)),
        };
        let muted = |text: &'static str| div().py_2().text_color(theme.muted_foreground).child(text);
        let head = |text: &'static str| div().pt_6().pb_1p5().text_xs().text_color(theme.muted_foreground).child(text);
        let busy = |row: &Row| library.busy.as_deref() == Some(row.name.as_str());
        page.child(div().pt_1().text_color(theme.muted_foreground).child(tr!(
            "Layanan yang terhubung ke nanobot. Menambah, menghapus, dan mengisi kunci akses dilakukan di WebUI.",
            "Services connected to nanobot. Adding, removing and entering access keys happens in the WebUI."
        )))
        .child(
            div().pt_4().flex().gap_2()
                .child(Button::new("links-reload").small().label(tr!("Muat ulang", "Reload")).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(library) = &mut this.library {
                        library.note = None;
                    }
                    this.load_library();
                    cx.notify();
                })))
                .child(Button::new("links-webui").small().ghost().label(tr!("Atur di WebUI", "Manage in WebUI")).on_click(cx.listener(|this, _, _, cx| this.open_webui(cx)))),
        )
        .children(library.note.clone().map(|(ok, text)| {
            div().pt_4().line_height(relative(1.5)).text_color(if ok { theme.foreground } else { theme.danger }).child(text)
        }))
        .when(!linked.requests.is_empty(), |d| {
            d.child(head(tr!("Meminta akses", "Requesting access"))).children(linked.requests.iter().map(|r| self.request_row(r, cx)))
        })
        .child(head(tr!("Channel", "Channels")))
        .when(linked.channels.is_empty(), |d| d.child(muted(tr!("Belum ada channel yang dinyalakan.", "No channels are turned on."))))
        .children(linked.channels.iter().map(|r| self.link_row("channel", r, false, None, cx)))
        .child(head(tr!("Server MCP", "MCP servers")))
        .when(linked.mcp.is_empty(), |d| d.child(muted(tr!("Belum ada server MCP.", "No MCP servers yet."))))
        .children(linked.mcp.iter().map(|r| self.link_row("mcp", r, busy(r), Some(("settings.mcp.test", tr!("Cek", "Test"))), cx)))
        .child(head(tr!("Aplikasi", "Apps")))
        .when(linked.apps.is_empty(), |d| d.child(muted(tr!("Belum ada aplikasi terpasang.", "No apps installed yet."))))
        .children(linked.apps.iter().map(|r| self.link_row("app", r, busy(r), Some(("settings.cli_app.test", tr!("Cek", "Test"))), cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::shown;

    #[test]
    fn panes_that_do_not_fit_wait() {
        assert_eq!(shown(1184., 0), 0);
        assert_eq!(shown(800., 1), 1);
        assert_eq!(shown(1184., 3), 1);
        assert_eq!(shown(1320., 3), 2);
        assert_eq!(shown(1844., 3), 3);
    }
}
