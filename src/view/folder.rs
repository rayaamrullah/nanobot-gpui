//! Pilih folder mana pun di komputer gateway sebagai proyek topik baru.

use super::*;
use crate::workspace::Listing;

pub(super) struct Folders {
    pub input: Entity<InputState>,
    /// Alamat terakhir yang diminta; jawaban untuk alamat lain diabaikan.
    asked: String,
    listing: Listing,
    places: Vec<Choice>,
    pub loading: bool,
    pub saving: bool,
    error: Option<String>,
    _debounce: Option<Task<()>>,
}

impl Folders {
    /// Folder yang sedang terbuka, bukan nama yang baru diketik sebagian.
    pub fn ready(&self) -> bool {
        !self.loading && !self.saving && self.error.is_none() && !self.listing.partial && !self.listing.path.is_empty()
    }
}

impl Shell {
    pub(super) fn ask_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("Alamat folder", "Folder path")));
        input.update(cx, |s, cx| s.focus(window, cx));
        self._dialog_sub = Some(cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| {
            let text = input.read(cx).value().trim().to_string();
            let Some(Dialog::Folder(page)) = &mut this.dialog else { return };
            match event {
                InputEvent::PressEnter { .. } if page.asked == text => this.confirm_dialog(window, cx),
                InputEvent::PressEnter { .. } => this.browse(text, cx),
                InputEvent::Change if page.asked != text => {
                    page._debounce = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(220)).await;
                        let _ = this.update(cx, |this, cx| this.browse(text, cx));
                    }));
                }
                _ => {}
            }
        }));
        self.dialog = Some(Dialog::Folder(Folders {
            input,
            asked: String::new(),
            listing: Listing::default(),
            places: Vec::new(),
            loading: true,
            saving: false,
            error: None,
            _debounce: None,
        }));
        self.cmd(Cmd::Places);
        self.go(self.draft_scope.project_path.clone(), window, cx);
    }

    fn browse(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some(Dialog::Folder(page)) = &mut self.dialog {
            page.asked = path.clone();
            page.loading = true;
            page._debounce = None;
            self.cmd(Cmd::Browse(path));
            cx.notify();
        }
    }

    /// Pindah lewat klik: kotak alamat ikut berganti.
    fn go(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.browse(path.clone(), cx);
        self.fill_path(path, window, cx);
    }

    fn fill_path(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dialog::Folder(page)) = &self.dialog {
            page.input.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.insert(path, window, cx);
                s.focus(window, cx);
            });
        }
    }

    pub(super) fn on_places(&mut self, places: Vec<Choice>) {
        if let Some(Dialog::Folder(page)) = &mut self.dialog {
            page.places = places;
        }
    }

    pub(super) fn on_listing(&mut self, asked: &str, result: Result<Listing, String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Folder(page)) = &mut self.dialog else { return };
        if page.asked != asked {
            return;
        }
        page.loading = false;
        match result {
            Ok(listing) => {
                page.error = None;
                let path = listing.path.clone();
                page.listing = listing;
                // Tanpa alamat, gateway membuka folder bawaannya.
                if asked.is_empty() && page.input.read(cx).value().is_empty() {
                    page.asked = path.clone();
                    self.fill_path(path, window, cx);
                }
            }
            Err(err) => page.error = Some(err),
        }
    }

    pub(super) fn use_folder(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Folder(page)) = &mut self.dialog else { return };
        if page.ready() {
            page.saving = true;
            let path = page.listing.path.clone();
            self.cmd(Cmd::UseFolder(path));
            cx.notify();
        }
    }

    pub(super) fn on_folder(&mut self, result: Result<Choice, String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Folder(page)) = &mut self.dialog else { return };
        match result {
            Ok(choice) => {
                // Topiknya bisa saja sudah berganti selagi menunggu.
                if self.current.is_none() {
                    self.pick_project(choice);
                }
                self.close_dialog(window, cx);
            }
            Err(err) => {
                page.saving = false;
                page.error = Some(err);
            }
        }
    }

    pub(super) fn pick_project(&mut self, choice: Choice) {
        self.draft_scope.project_path = choice.path;
        self.draft_scope.project_name = choice.name;
        self.draft_changed = true;
    }

    pub(super) fn render_folders(&self, page: &Folders, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let (hover, radius) = (theme.muted, theme.radius);
        let path = page.listing.path.clone();
        let starred = self.projects.iter().any(|c| c.favorite && c.path.eq_ignore_ascii_case(&path));
        let places = page.places.iter().filter(|p| !self.projects.iter().any(|c| c.favorite && c.path.eq_ignore_ascii_case(&p.path))).cloned();
        let favorites = self.projects.iter().filter(|c| c.favorite).cloned();
        let row = move |id: (&'static str, usize)| {
            div().id(id).h(px(30.)).px_2().flex().items_center().gap_2().rounded(radius).cursor_pointer().hover(move |d| d.bg(hover))
        };
        let up = page.listing.parent.clone();
        let offset = usize::from(up.is_some());
        let count = page.listing.entries.len() + offset;
        div()
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(tr!("Pilih folder proyek", "Choose a project folder")))
            .child(
                div().mt_3().flex().items_center().gap_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&page.input).aria_label(tr!("Alamat folder", "Folder path"))))
                    .child(
                        Button::new("folder-star")
                            .ghost()
                            .icon(Icon::from(IconName::Star).text_color(if starred { theme.primary } else { theme.muted_foreground }))
                            .tooltip(if starred { tr!("Hapus dari favorit", "Remove from favorites") } else { tr!("Jadikan favorit", "Add to favorites") })
                            .accessibility_label(tr!("Favorit", "Favorite"))
                            .disabled(!page.ready())
                            .on_click(cx.listener(move |this, _, _, _| this.cmd(Cmd::Favorite(path.clone(), !starred)))),
                    ),
            )
            .child(div().mt_2().flex().flex_wrap().gap_1().children(favorites.chain(places).enumerate().map(|(i, place)| {
                let icon = if place.favorite { IconName::Star } else if place.path.len() <= 3 { IconName::HardDrive } else { IconName::Folder };
                Button::new(("place", i))
                    .small()
                    .ghost()
                    .icon(Icon::from(icon).text_color(theme.muted_foreground))
                    .label(place.name.clone())
                    .tooltip(place.path.clone())
                    .on_click(cx.listener(move |this, _, window, cx| this.go(place.path.clone(), window, cx)))
            })))
            .child(
                div().mt_2().h(px(280.)).p_1().rounded(theme.radius).border_1().border_color(theme.border).map(|d| {
                    if let Some(error) = &page.error {
                        return d.p_3().text_color(theme.danger).child(error.clone());
                    }
                    if count == 0 {
                        return d.p_3().text_color(theme.muted_foreground).child(if page.loading {
                            tr!("Memuat folder", "Loading folders")
                        } else {
                            tr!("Tidak ada folder di sini.", "No folders here.")
                        });
                    }
                    d.child(
                        uniform_list(
                            "folders",
                            count,
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                let Some(Dialog::Folder(page)) = &this.dialog else { return Vec::new() };
                                let muted = cx.theme().muted_foreground;
                                range
                                    .filter_map(|i| {
                                        let (icon, name, path) = if i < offset {
                                            (IconName::CornerLeftUp, tr!("Folder di atasnya", "Parent folder").to_string(), page.listing.parent.clone()?)
                                        } else {
                                            let entry = page.listing.entries.get(i - offset)?;
                                            (IconName::Folder, entry.name.clone(), entry.path.clone())
                                        };
                                        Some(
                                            row(("folder", i))
                                                .child(Icon::from(icon).size_4().text_color(muted))
                                                .child(div().flex_1().min_w_0().truncate().child(name))
                                                .on_click(cx.listener(move |this, _, window, cx| this.go(path.clone(), window, cx))),
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .size_full(),
                    )
                }),
            )
            .when(page.listing.truncated, |d| {
                d.child(div().mt_2().text_xs().text_color(theme.muted_foreground).child(tr!(
                    "Hanya 500 folder pertama yang tampil. Ketik lanjutan alamatnya untuk mempersempit.",
                    "Only the first 500 folders are shown. Keep typing the path to narrow the list."
                )))
            })
    }
}
