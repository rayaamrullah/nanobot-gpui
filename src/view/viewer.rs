//! Penampil gambar selebar jendela, dan daftar pesan pengguna di satu topik.

use super::*;

const STEPS: [f32; 7] = [1., 1.5, 2., 3., 4., 6., 8.];

pub(super) struct Viewer {
    items: Vec<Media>,
    at: usize,
    zoom: f32,
    scroll: ScrollHandle,
    /// Ukuran gambar di layar pada 100%, diisi saat digambar.
    base: std::cell::Cell<(f32, f32)>,
    /// `None` masih dimuat, `Some(None)` gagal.
    image: Option<Option<Arc<Image>>>,
}

/// Gambar yang bisa diminta lagi dari gateway atau dari berkas asalnya.
fn viewable(media: &Media) -> bool {
    media.kind == "image" && !media.url.is_empty() && !(media.url.starts_with("local:") && media.url.ends_with(':'))
}

fn next_zoom(now: f32, closer: bool) -> f32 {
    if closer {
        STEPS.into_iter().find(|z| *z > now).unwrap_or(STEPS[STEPS.len() - 1])
    } else {
        STEPS.into_iter().rev().find(|z| *z < now).unwrap_or(1.)
    }
}

/// Pesan pengguna yang cocok: nomor blok dan teksnya, terbaru di atas.
fn questions(blocks: &[Block], query: &str) -> Vec<(usize, SharedString)> {
    let query = query.trim().to_lowercase();
    let rows = blocks.iter().enumerate().rev().filter_map(|(i, b)| match b {
        Block::User { text, media, .. } => {
            let own = quote::split(text).1;
            let text = match own.trim().is_empty() {
                true if !media.is_empty() => tr!("(lampiran)", "(attachment)").into(),
                true => one_line(text),
                false => one_line(own),
            };
            text.to_lowercase().contains(&query).then_some((i, text))
        }
        _ => None,
    });
    rows.collect()
}

impl Shell {
    // --------------------------------------------------------- gambar

    pub(super) fn view_image(&mut self, media: &Media, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.transcript.blocks.iter().filter_map(|b| match b {
            Block::User { media, .. } | Block::Files(media) => Some(media),
            _ => None,
        });
        let items: Vec<Media> = all.flatten().filter(|m| viewable(m)).cloned().collect();
        let Some(at) = items.iter().position(|m| m.url == media.url) else { return };
        self.viewer = Some(Viewer { items, at, zoom: 1., scroll: ScrollHandle::new(), base: Default::default(), image: None });
        self.want_picture();
        self.dialog_focus.focus(window, cx);
        cx.notify();
    }

    fn want_picture(&mut self) {
        let Some(url) = self.viewer.as_ref().map(|v| v.items[v.at].url.clone()) else { return };
        let path = url.strip_prefix("local:").and_then(|l| l.split_once(':')).map(|(_, path)| path.into());
        self.cmd(Cmd::Picture { url, path });
    }

    pub(super) fn on_picture(&mut self, url: &str, png: Option<Vec<u8>>, cx: &mut Context<Self>) {
        if let Some(viewer) = self.viewer.as_mut().filter(|v| v.items[v.at].url == url) {
            viewer.image = Some(png.map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes))));
            cx.notify();
        }
    }

    fn step_image(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else { return };
        let next = if forward { viewer.at + 1 } else { viewer.at.wrapping_sub(1) };
        if next >= viewer.items.len() {
            return;
        }
        viewer.at = next;
        viewer.zoom = 1.;
        if let Some(Some(old)) = viewer.image.take() {
            old.remove_asset(cx);
        }
        self.want_picture();
        cx.notify();
    }

    fn zoom_image(&mut self, zoom: f32, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.viewer {
            // Titik tengah yang sedang dilihat tetap di tengah.
            let (old, half) = (viewer.scroll.offset(), viewer.scroll.bounds().size / 2.);
            let (w, h) = viewer.base.get();
            let keep = |at: Pixels, half: Pixels, base: f32| {
                let area = |zoom: f32| (base * zoom + 48.).max(f32::from(half) * 2.);
                let (at, half) = (f32::from(at), f32::from(half));
                px((half - (half - at) / area(viewer.zoom).max(1.) * area(zoom)).min(0.))
            };
            let next = point(keep(old.x, half.width, w), keep(old.y, half.height, h));
            viewer.scroll.set_offset(next);
            viewer.zoom = zoom;
        }
        cx.notify();
    }

    fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Some(Some(old))) = self.viewer.take().map(|v| v.image) {
            // Gambar besar tidak perlu tinggal di memori.
            old.remove_asset(cx);
        }
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub(super) fn render_viewer(&self, window: &Window, cx: &Context<Self>) -> Option<impl IntoElement> {
        let theme = cx.theme();
        let viewer = self.viewer.as_ref()?;
        let media = viewer.items[viewer.at].clone();
        let zoom = viewer.zoom;
        let room = window.viewport_size();
        let half = if self.owner.is_some() { self.share } else { 1. };
        let (max_w, max_h) = (f32::from(room.width) * half - 48., f32::from(room.height) - 110.);
        let button = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id).ghost().small().icon(Icon::from(icon)).tooltip(label).accessibility_label(label)
        };
        let count = viewer.items.len();
        // Bidangnya ikut membesar, supaya semua sisi gambar bisa digulir.
        let mut area = (0., 0.);
        let body = match &viewer.image {
            None => div().child(Spinner::new().color(theme.primary)).into_any_element(),
            Some(None) => div()
                .text_color(theme.muted_foreground)
                .child(tr!("Gambar ini tidak bisa ditampilkan. Coba buka di aplikasi lain.", "This image cannot be shown. Try opening it in another app."))
                .into_any_element(),
            Some(Some(image)) => {
                let (w, h) = attach::fit(&image.bytes, max_w.max(80.), max_h.max(80.));
                viewer.base.set((w, h));
                area = (w * zoom + 48., h * zoom + 48.);
                div()
                    .id("viewer-image")
                    .flex_none()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.zoom_image(if zoom > 1. { 1. } else { 2. }, cx);
                    }))
                    .child(img(image.clone()).w(px(w * zoom)).h(px(h * zoom)))
                    .into_any_element()
            }
        };
        Some(
            div()
                .id("viewer")
                .track_focus(&self.dialog_focus)
                .absolute()
                .inset_0()
                .occlude()
                .bg(theme.background)
                .flex()
                .flex_col()
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" => this.close_viewer(window, cx),
                        "left" => this.step_image(false, cx),
                        "right" => this.step_image(true, cx),
                        "+" | "=" => this.zoom_image(next_zoom(zoom, true), cx),
                        "-" => this.zoom_image(next_zoom(zoom, false), cx),
                        "0" => this.zoom_image(1., cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .h(px(48.))
                        .flex_none()
                        .px_4()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(div().flex_1().min_w_0().truncate().child(attach::display_name(&media.name).to_string()))
                        .when(count > 1, |d| {
                            d.child(button("viewer-prev", IconName::ChevronLeft, tr!("Gambar sebelumnya", "Previous image")).disabled(viewer.at == 0).on_click(
                                cx.listener(|this, _, _, cx| this.step_image(false, cx)),
                            ))
                            .child(div().text_color(theme.muted_foreground).child(format!("{} / {count}", viewer.at + 1)))
                            .child(
                                button("viewer-next", IconName::ChevronRight, tr!("Gambar berikutnya", "Next image"))
                                    .disabled(viewer.at + 1 == count)
                                    .on_click(cx.listener(|this, _, _, cx| this.step_image(true, cx))),
                            )
                        })
                        .child(button("viewer-out", IconName::ZoomOut, tr!("Perkecil (-)", "Zoom out (-)")).disabled(zoom <= 1.).on_click(
                            cx.listener(move |this, _, _, cx| this.zoom_image(next_zoom(zoom, false), cx)),
                        ))
                        .child(div().w(px(44.)).text_center().text_color(theme.muted_foreground).child(format!("{}%", (zoom * 100.) as i32)))
                        .child(button("viewer-in", IconName::ZoomIn, tr!("Perbesar (+)", "Zoom in (+)")).disabled(zoom >= 8.).on_click(
                            cx.listener(move |this, _, _, cx| this.zoom_image(next_zoom(zoom, true), cx)),
                        ))
                        .child(button("viewer-open", IconName::ExternalLink, tr!("Buka di aplikasi lain", "Open in another app")).on_click(
                            cx.listener(move |this, _, _, cx| this.open_media(&media, cx)),
                        ))
                        .child(button("viewer-close", IconName::X, tr!("Tutup (Esc)", "Close (Esc)")).on_click(
                            cx.listener(|this, _, window, cx| this.close_viewer(window, cx)),
                        )),
                )
                .child(
                    div()
                        .id("viewer-area")
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .track_scroll(&viewer.scroll)
                        .on_click(cx.listener(|this, _, window, cx| this.close_viewer(window, cx)))
                        .child(div().w(px(area.0)).h(px(area.1)).min_w_full().min_h_full().flex().items_center().justify_center().child(body)),
                ),
        )
    }

    // ------------------------------------------------------ pesanmu

    pub(super) fn ask_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("Cari di pesanmu", "Search your messages")));
        input.update(cx, |s, cx| s.focus(window, cx));
        self._dialog_sub = Some(cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.confirm_dialog(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        }));
        self.dialog = Some(Dialog::Questions { input });
        cx.notify();
    }

    /// Enter memilih yang teratas.
    pub(super) fn first_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Questions { input }) = &self.dialog else { return };
        let query = input.read(cx).value();
        if let Some((at, _)) = questions(&self.transcript.blocks, &query).first() {
            self.go_question(*at, window, cx);
        }
    }

    fn go_question(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.marked = Some(at);
        self.scroller.update(cx, |s, cx| {
            s.scroll_to_item(at, cx);
        });
        self.close_dialog(window, cx);
    }

    pub(super) fn render_questions(&self, input: &Entity<InputState>, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let rows = questions(&self.transcript.blocks, &input.read(cx).value());
        let empty = rows.is_empty();
        div()
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(tr!("Pesanmu di topik ini", "Your messages in this topic")))
            .child(div().mt_3().child(Input::new(input).aria_label(tr!("Cari di pesanmu", "Search your messages"))))
            .child(
                div()
                    .id("questions")
                    .mt_2()
                    .mx(px(-8.))
                    .max_h(px(340.))
                    .overflow_y_scroll()
                    .children(rows.into_iter().map(|(at, text)| {
                        list_row(("question", at), false, theme)
                            .child(div().min_w_0().truncate().child(text))
                            .on_click(cx.listener(move |this, _, window, cx| this.go_question(at, window, cx)))
                    })),
            )
            .when(empty, |d| {
                d.child(div().pt_2().text_color(theme.muted_foreground).child(tr!("Tidak ada pesan yang cocok.", "No matching messages.")))
            })
            .when(self.older.is_some(), |d| {
                d.child(
                    div().pt_2().flex().items_center().gap_2().text_color(theme.muted_foreground)
                        .child(tr!("Baru mencakup pesan yang sudah dimuat.", "Only covers messages loaded so far."))
                        .child(
                            Button::new("questions-older")
                                .ghost()
                                .small()
                                .label(if self.loading_older { tr!("Memuat pesan lama", "Loading older messages") } else { tr!("Muat pesan lama", "Load older messages") })
                                .disabled(self.loading_older)
                                .on_click(cx.listener(|this, _, _, cx| this.load_older(cx))),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{next_zoom, questions, viewable};
    use crate::protocol::Media;
    use crate::transcript::Transcript;

    #[test]
    fn zoom_moves_in_steps_and_stops() {
        assert_eq!(next_zoom(1., true), 1.5);
        assert_eq!(next_zoom(2., false), 1.5);
        assert_eq!(next_zoom(1., false), 1.);
        assert_eq!(next_zoom(8., true), 8.);
    }

    #[test]
    fn questions_are_filtered_newest_first() {
        let mut t = Transcript::default();
        t.push_user("Harga VPS", Vec::new(), None);
        t.push_notice("vps");
        t.push_user("cek vps\nlagi", Vec::new(), None);
        t.push_user("lain", Vec::new(), None);
        let hits: Vec<usize> = questions(&t.blocks, " VPS ").into_iter().map(|(i, _)| i).collect();
        assert_eq!(hits, [2, 0]);
        assert_eq!(questions(&t.blocks, "").len(), 3);
    }

    #[test]
    fn pasted_images_have_no_source_to_reopen() {
        let media = |url: &str| Media { kind: "image".into(), name: "a.png".into(), url: url.into() };
        assert!(viewable(&media("/api/media/x")));
        assert!(viewable(&media(r"local:1:C:\a.png")));
        assert!(!viewable(&media("local:1:")));
        assert!(!viewable(&media("")));
    }
}
