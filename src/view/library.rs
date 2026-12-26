//! Halaman Memory, Skills, dan pemakaian token. Tidak ada yang bisa diubah dari sini.

use super::*;
use crate::jobs::{moment, months};
use crate::library::{body, compact, scale, Doc, ModelUse, Skill, Tokens, Usage};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Room {
    Memory,
    Skills,
    Usage,
    Linked,
}

pub(super) struct Library {
    pub room: Room,
    filter: Entity<InputState>,
    _sub: Subscription,
    docs: Option<Result<Vec<Doc>, String>>,
    skills: Option<Result<Vec<Skill>, String>>,
    usage: Option<Result<Usage, String>>,
    pub linked: Option<Result<crate::linked::Linked, String>>,
    /// Layanan yang sedang dicek, dan hasil tindakan terakhir.
    pub busy: Option<String>,
    pub note: Option<(bool, SharedString)>,
    reading: Option<Reading>,
    hover: Option<usize>,
    day: Option<usize>,
    table: bool,
}

struct Reading {
    key: String,
    title: String,
    note: String,
    body: Option<Result<Entity<TextViewState>, String>>,
}

const PLOT: f32 = 180.;

fn date_label(day: chrono::NaiveDate) -> String {
    use chrono::Datelike as _;
    format!("{} {}", day.day(), months()[day.month0() as usize])
}

fn cached_label(tokens: &Tokens) -> String {
    tokens.cached().map_or_else(|| "-".to_string(), |p| format!("{p}%"))
}

impl Shell {
    pub(super) fn open_library(&mut self, room: Room, window: &mut Window, cx: &mut Context<Self>) {
        self.jobs.open = false;
        self.shelf_open = false;
        self.thread = None;
        self.error = None;
        let hint = if room == Room::Memory { tr!("Cari di nama dan isi memori", "Search memory names and contents") } else { tr!("Saring skill", "Filter skills") };
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let _sub = cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        self.library = Some(Library { room, filter, _sub, docs: None, skills: None, usage: None, linked: None, busy: None, note: None, reading: None, hover: None, day: None, table: false });
        self.load_library();
        cx.notify();
    }

    pub(super) fn load_library(&mut self) {
        match self.library.as_ref().map(|l| l.room) {
            // Berkasnya ada di komputer server, yang tidak bisa dibaca dari sini.
            Some(Room::Memory) if crate::remote::active().is_some() => {}
            Some(Room::Memory) => self.cmd(Cmd::Memory),
            Some(Room::Skills) => self.cmd(Cmd::Skills),
            Some(Room::Usage) => self.cmd(Cmd::Usage),
            Some(Room::Linked) => self.cmd(Cmd::Linked),
            None => {}
        }
    }

    pub(super) fn on_memory(&mut self, result: Result<Vec<Doc>, String>) {
        if let Some(library) = &mut self.library {
            library.docs = Some(result);
        }
    }

    pub(super) fn on_skills(&mut self, result: Result<Vec<Skill>, String>) {
        if let Some(library) = &mut self.library {
            library.skills = Some(result);
        }
    }

    pub(super) fn on_usage(&mut self, result: Result<Usage, String>) {
        if let Some(library) = &mut self.library {
            library.usage = Some(result);
        }
    }

    pub(super) fn on_linked(&mut self, result: Result<crate::linked::Linked, String>) {
        if let Some(library) = &mut self.library {
            library.linked = Some(result);
        }
    }

    pub(super) fn on_skill_text(&mut self, name: &str, result: Result<String, String>, cx: &mut Context<Self>) {
        let Some(reading) = self.library.as_mut().and_then(|l| l.reading.as_mut()).filter(|r| r.key == name) else { return };
        reading.body = Some(result.map(|text| {
            let text = body(&text).to_string();
            cx.new(|cx| TextViewState::markdown(&text, cx).selectable(true))
        }));
    }

    fn read_doc(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(library) = &mut self.library else { return };
        let Some(Ok(docs)) = &library.docs else { return };
        let Some(doc) = docs.iter().find(|d| d.path == path) else { return };
        let text = body(&doc.text).to_string();
        library.reading = Some(Reading {
            key: doc.path.clone(),
            title: doc.name().to_string(),
            note: trf!("{} · diubah {}", "{} · changed {}", doc.path, moment(doc.modified_ms, chrono::Local::now())),
            body: Some(Ok(cx.new(|cx| TextViewState::markdown(&text, cx).selectable(true)))),
        });
        cx.notify();
    }

    fn read_skill(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(library) = &mut self.library else { return };
        let Some(Ok(skills)) = &library.skills else { return };
        let Some(skill) = skills.iter().find(|s| s.name == name) else { return };
        library.reading = Some(Reading { key: skill.name.clone(), title: skill.name.clone(), note: skill.description.clone(), body: None });
        self.cmd(Cmd::SkillText(name.to_string()));
        cx.notify();
    }

    /// Tautan antarberkas wiki dibuka di halaman ini; selain itu hanya alamat web.
    fn library_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if ["http://", "https://", "mailto:"].iter().any(|s| url.starts_with(s)) {
            cx.open_url(url);
            return;
        }
        let name = url.split('#').next().unwrap_or(url).rsplit(['/', '\\']).next().unwrap_or(url).to_lowercase();
        let found = match self.library.as_ref().map(|l| &l.docs) {
            Some(Some(Ok(docs))) => docs.iter().find(|d| !name.is_empty() && d.name().to_lowercase() == name).map(|d| d.path.clone()),
            _ => None,
        };
        if let Some(path) = found {
            self.read_doc(&path, cx);
        }
    }

    pub(super) fn render_library(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(library) = &self.library else { return div().into_any_element() };
        let column = div().w_full().max_w(look::COLUMN).px_6().pb_8().flex().flex_col();
        let (id, column) = match (&library.reading, library.room) {
            // Kunci berbeda supaya tiap bacaan mulai dari atas.
            (Some(reading), room) => (SharedString::from(format!("read-{}", reading.key)), column.pt_2().child(self.render_reading(reading, room, cx))),
            (None, Room::Memory) => ("memory".into(), column.pt_4().child(self.render_memory(library, cx))),
            (None, Room::Skills) => ("skills".into(), column.pt_4().child(self.render_skills(library, cx))),
            (None, Room::Usage) => ("usage".into(), column.pt_4().child(self.render_usage(library, cx))),
            (None, Room::Linked) => ("linked".into(), column.pt_4().child(self.render_linked(library, cx))),
        };
        div().id(id).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().items_center().child(column).into_any_element()
    }

    pub(super) fn page_title(&self, text: &'static str) -> Div {
        div().flex_1().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(text)
    }

    /// Selagi memuat, atau pesan gagal dengan tombol coba lagi.
    pub(super) fn waiting_or(&self, error: Option<&String>, loading: &'static str, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        match error {
            None => div().pt_6().text_color(theme.muted_foreground).child(loading),
            Some(message) => div().pt_6().flex().flex_col().items_start().gap_3().child(div().text_color(theme.danger).child(message.clone())).child(
                Button::new("library-retry").small().label(tr!("Muat ulang", "Reload")).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(library) = &mut this.library {
                        (library.docs, library.skills, library.usage, library.linked) = (None, None, None, None);
                    }
                    this.load_library();
                    cx.notify();
                })),
            ),
        }
    }

    fn render_reading(&self, reading: &Reading, room: Room, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let back = if room == Room::Memory { tr!("Kembali ke Memory", "Back to Memory") } else { tr!("Kembali ke Skills", "Back to Skills") };
        div()
            .child(div().flex().child(Button::new("library-back").ghost().small().icon(Icon::from(IconName::ArrowLeft)).label(back).on_click(
                cx.listener(|this, _, _, cx| {
                    if let Some(library) = &mut this.library {
                        library.reading = None;
                    }
                    cx.notify();
                }),
            )))
            .child(div().pt_3().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(reading.title.clone()))
            .child(div().pt_1().pb_4().line_height(relative(1.5)).text_color(theme.muted_foreground).child(reading.note.clone()))
            .child(match &reading.body {
                None => div().text_color(theme.muted_foreground).child(tr!("Memuat isi", "Loading contents")).into_any_element(),
                Some(Err(err)) => {
                    let name = reading.key.clone();
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_3()
                        .child(div().text_color(theme.danger).child(err.clone()))
                        .child(Button::new("reading-retry").small().label(tr!("Muat ulang", "Reload")).on_click(cx.listener(move |this, _, _, cx| this.read_skill(&name, cx))))
                        .into_any_element()
                }
                Some(Ok(state)) => {
                    let shell = cx.entity().downgrade();
                    div()
                        .pt_4()
                        .border_t_1()
                        .border_color(theme.border)
                        .text_size(look::text(cx))
                        .line_height(relative(1.65))
                        .child(TextView::new(state).markdown_extensions(crate::diagram::extensions()).selectable(true).on_link_click(move |url, _, _, cx| {
                            let _ = shell.update(cx, |this, cx| this.library_link(url, cx));
                        }))
                        .into_any_element()
                }
            })
    }

    fn library_row(&self, id: String, title: String, detail: String, side: String, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let hover = theme.muted.opacity(0.6);
        div()
            .id(SharedString::from(id))
            .border_t_1()
            .border_color(theme.border)
            .py_2p5()
            .px_2()
            .flex()
            .items_center()
            .gap_4()
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(title))
                    .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(one_line(&detail))),
            )
            .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(side))
    }

    fn group(&self, title: &'static str, rows: Vec<Stateful<Div>>, cx: &Context<Self>) -> Option<Div> {
        (!rows.is_empty()).then(|| div().pt_6().child(div().pb_1p5().text_xs().text_color(cx.theme().muted_foreground).child(title)).children(rows))
    }

    fn render_memory(&self, library: &Library, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let page = div().child(self.page_title("Memory"));
        if crate::remote::active().is_some() {
            return page.child(div().pt_6().line_height(relative(1.5)).text_color(theme.muted_foreground).child(
                tr!("Memori server jarak jauh tidak bisa dibuka dari sini. Kembali ke komputer ini lewat Setelan, lalu Server nanobot.", "Memory on a remote server cannot be opened here. Go back to this computer in Settings, under nanobot servers."),
            ));
        }
        let docs = match &library.docs {
            Some(Ok(docs)) => docs,
            other => return page.child(self.waiting_or(other.as_ref().and_then(|r| r.as_ref().err()), tr!("Memuat memori", "Loading memory"), cx)),
        };
        let query = library.filter.read(cx).value().trim().to_lowercase();
        let now = chrono::Local::now();
        let rows = |wiki: bool| -> Vec<Stateful<Div>> {
            docs.iter()
                .filter(|d| d.wiki == wiki)
                .filter_map(|d| Some((d, d.find(&query)?)))
                .map(|(doc, hit)| {
                    let path = doc.path.clone();
                    let detail = hit.unwrap_or(&doc.title).chars().take(200).collect();
                    self.library_row(format!("doc-{}", doc.path), doc.name().to_string(), detail, moment(doc.modified_ms, now), cx)
                        .on_click(cx.listener(move |this, _, _, cx| this.read_doc(&path, cx)))
                })
                .collect()
        };
        let (core, wiki) = (rows(false), rows(true));
        let none = core.is_empty() && wiki.is_empty();
        page.child(div().pt_1().text_color(theme.muted_foreground).child(tr!("Yang diingat nanobot. Hanya untuk dibaca; minta perubahan lewat chat.", "What nanobot remembers. Read only; ask for changes in chat.")))
            .child(div().pt_4().child(Input::new(&library.filter).small().aria_label(tr!("Cari memori", "Search memory"))))
            .when(none, |d| {
                d.child(div().pt_6().text_color(theme.muted_foreground).child(if docs.is_empty() {
                    tr!("Belum ada berkas memori di workspace nanobot.", "There are no memory files in the nanobot workspace yet.")
                } else {
                    tr!("Tidak ada memori yang cocok.", "No matching memory.")
                }))
            })
            .children(self.group(tr!("Selalu dimuat", "Always loaded"), core, cx))
            .children(self.group("Wiki", wiki, cx))
    }

    fn render_skills(&self, library: &Library, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let page = div().child(self.page_title("Skills"));
        let skills = match &library.skills {
            Some(Ok(skills)) => skills,
            other => return page.child(self.waiting_or(other.as_ref().and_then(|r| r.as_ref().err()), tr!("Memuat skill", "Loading skills"), cx)),
        };
        let query = library.filter.read(cx).value().trim().to_lowercase();
        let hit = |s: &Skill| query.is_empty() || s.name.to_lowercase().contains(&query) || s.description.to_lowercase().contains(&query);
        let rows = |keep: &dyn Fn(&Skill) -> bool| -> Vec<Stateful<Div>> {
            skills
                .iter()
                .filter(|s| keep(s) && hit(s))
                .map(|skill| {
                    let name = skill.name.clone();
                    let detail = if skill.enabled && !skill.available && !skill.unavailable_reason.is_empty() { &skill.unavailable_reason } else { &skill.description };
                    self.library_row(format!("skill-{name}"), skill.name.clone(), detail.clone(), String::new(), cx)
                        .on_click(cx.listener(move |this, _, _, cx| this.read_skill(&name, cx)))
                })
                .collect()
        };
        let ready = |s: &Skill| s.enabled && s.available;
        let none = !skills.iter().any(&hit);
        page.child(div().pt_1().text_color(theme.muted_foreground).child(tr!("Panduan yang bisa dipakai agent. Ketik $ di kotak pesan untuk memanggilnya.", "Guides the agent can use. Type $ in the message box to call one.")))
            .child(div().pt_4().child(Input::new(&library.filter).small().aria_label(tr!("Saring skill", "Filter skills"))))
            .when(none, |d| {
                d.child(div().pt_6().text_color(theme.muted_foreground).child(if skills.is_empty() { tr!("Belum ada skill terpasang.", "No skills installed yet.") } else { tr!("Tidak ada skill yang cocok.", "No matching skills.") }))
            })
            .children(self.group(tr!("Milikmu", "Yours"), rows(&|s| ready(s) && s.source == "workspace"), cx))
            .children(self.group(tr!("Bawaan dan plugin", "Built-in and plugins"), rows(&|s| ready(s) && s.source != "workspace"), cx))
            .children(self.group(tr!("Belum bisa dipakai", "Not usable yet"), rows(&|s| s.enabled && !s.available), cx))
            .children(self.group(tr!("Dimatikan", "Turned off"), rows(&|s| !s.enabled), cx))
    }

    // ------------------------------------------------- pemakaian token

    fn render_usage(&self, library: &Library, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let table = library.table;
        let head = div().flex().items_center().gap_3().child(self.page_title(tr!("Pemakaian token", "Token usage")));
        let usage = match &library.usage {
            Some(Ok(usage)) => usage,
            other => return div().child(head).child(self.waiting_or(other.as_ref().and_then(|r| r.as_ref().err()), tr!("Memuat pemakaian", "Loading usage"), cx)),
        };
        if usage.total == 0 {
            return div().child(head).child(div().pt_6().text_color(theme.muted_foreground).child(tr!("Belum ada pemakaian dalam 30 hari terakhir.", "No usage in the last 30 days.")));
        }
        let head = head.child(
            Button::new("usage-table")
                .ghost()
                .small()
                .icon(Icon::from(if table { IconName::ChartColumn } else { IconName::List }))
                .label(if table { tr!("Grafik", "Chart") } else { tr!("Tabel", "Table") })
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(library) = &mut this.library {
                        library.table = !library.table;
                        library.hover = None;
                    }
                    cx.notify();
                })),
        );
        let figure = |label: &'static str, value: String, note: Option<String>| {
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_xs().text_color(theme.muted_foreground).child(label))
                .child(div().pt_0p5().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(value))
                .children(note.map(|n| div().text_xs().text_color(theme.muted_foreground).child(n)))
        };
        let figures = div()
            .pt_5()
            .flex()
            .gap_4()
            .child(figure(
                tr!("30 hari terakhir", "Last 30 days"),
                compact(usage.total),
                (usage.estimated > 0).then(|| trf!("{} di antaranya taksiran", "{} of it estimated", compact(usage.estimated))),
            ))
            .child(figure(tr!("Masukan dari cache", "Input from cache"), usage.cached.map_or_else(|| "-".into(), |p| format!("{p}%")), None))
            .child(figure(
                tr!("Permintaan ke model", "Model requests"),
                thousands(usage.requests),
                (usage.failed > 0).then(|| trf!("{} gagal", "{} failed", thousands(usage.failed))),
            ));
        let chosen = library.day.and_then(|i| usage.days.get(i));
        let models = chosen.map_or_else(|| usage.models.clone(), |(day, _)| usage.models_on(*day));
        let title = match chosen {
            Some((day, _)) => trf!("Model pada {}", "Models on {}", date_label(*day)),
            None => tr!("Model dalam 30 hari", "Models over 30 days").to_string(),
        };
        div()
            .child(head)
            .child(figures)
            .child(if table { self.render_usage_table(usage, cx) } else { self.render_chart(library, usage, cx) })
            .when(!table, |d| {
                d.child(
                    div()
                        .pt_8()
                        .pb_1p5()
                        .flex()
                        .items_center()
                        .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(title))
                        .when(chosen.is_some(), |d| {
                            d.child(Button::new("usage-all").ghost().small().label(tr!("Lihat 30 hari", "Show 30 days")).on_click(cx.listener(|this, _, _, cx| {
                                if let Some(library) = &mut this.library {
                                    library.day = None;
                                }
                                cx.notify();
                            })))
                        }),
                )
                .child(self.render_models(&models, cx))
            })
    }

    fn render_chart(&self, library: &Library, usage: &Usage, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let peak = usage.days.iter().map(|(_, t)| t.total_tokens).max().unwrap_or(0);
        let (step, lines) = scale(peak);
        let top = (step * lines) as f32;
        let last = usage.days.len().saturating_sub(1);
        let shown = library.hover.or(library.day).unwrap_or(last).min(last);
        let (day, tokens) = usage.days[shown];
        let part = |label: &'static str, value: String| {
            div().flex().gap_1p5().child(div().text_color(theme.muted_foreground).child(label)).child(value)
        };
        let detail = div()
            .pt_6()
            .pb_3()
            .flex()
            .flex_wrap()
            .gap_x_5()
            .child(div().font_weight(FontWeight::MEDIUM).child(if shown == last { trf!("Hari ini, {}", "Today, {}", date_label(day)) } else { date_label(day) }))
            .child(part("Total", compact(tokens.total_tokens)))
            .child(part(tr!("Masukan", "Input"), compact(tokens.input_tokens)))
            .child(part(tr!("Keluaran", "Output"), compact(tokens.output_tokens)))
            .child(part("Cache", cached_label(&tokens)));
        let axis = div().relative().flex_none().w(px(64.)).h(px(PLOT)).children((0..=lines).map(|i| {
            div()
                .absolute()
                .right(px(10.))
                .bottom(px(PLOT * i as f32 / lines as f32 - 8.))
                .text_xs()
                .line_height(px(16.))
                .text_color(theme.muted_foreground)
                .child(compact(step * i))
        }));
        let grid = (0..=lines).map(|i| {
            div().absolute().left_0().right_0().h(px(1.)).bottom(px(PLOT * i as f32 / lines as f32)).bg(theme.border.opacity(if i == 0 { 1. } else { 0.55 }))
        });
        let bars = usage.days.iter().enumerate().map(|(i, (day, tokens))| {
            // Hari yang terpakai sedikit tetap terlihat.
            let height = if tokens.total_tokens > 0 { (PLOT * tokens.total_tokens as f32 / top).max(2.) } else { 0. };
            let lit = library.hover == Some(i) || library.day == Some(i);
            let quiet = (library.hover.is_some() || library.day.is_some()) && !lit;
            div()
                .id(SharedString::from(format!("bar-{day}")))
                .flex_1()
                .h_full()
                .px(px(2.))
                .flex()
                .flex_col()
                .justify_end()
                .cursor_pointer()
                .when(lit, |d| d.bg(theme.muted.opacity(0.6)))
                .child(div().w_full().h(px(height)).rounded_t(px(4.).min(px(height))).bg(theme.primary.opacity(if quiet { 0.5 } else { 0.85 })))
                .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                    if let Some(library) = &mut this.library {
                        if *on {
                            library.hover = Some(i);
                        } else if library.hover == Some(i) {
                            library.hover = None;
                        }
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(library) = &mut this.library {
                        library.day = (library.day != Some(i)).then_some(i);
                    }
                    cx.notify();
                }))
        });
        let labels = usage.days.iter().enumerate().map(|(i, (day, _))| {
            div().flex_1().w_0().flex().justify_center().when((last - i) % 7 == 0, |d| d.child(div().flex_none().whitespace_nowrap().child(date_label(*day))))
        });
        div()
            .child(detail)
            .child(
                div().flex().child(axis).child(div().relative().flex_1().h(px(PLOT)).children(grid).child(div().absolute().inset_0().flex().children(bars))),
            )
            .child(div().pl(px(64.)).pt_2().flex().text_xs().text_color(theme.muted_foreground).children(labels))
    }

    fn render_models(&self, models: &[ModelUse], cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let sum = models.iter().map(|m| m.total).sum::<i64>().max(1) as f64;
        div()
            .when(models.is_empty(), |d| d.child(div().text_color(theme.muted_foreground).child(tr!("Tidak ada pemakaian hari itu.", "No usage that day."))))
            .children(models.iter().map(|model| {
                let share = model.total as f64 / sum;
                let percent = if share > 0. && share < 0.01 { "<1%".to_string() } else { format!("{:.0}%", share * 100.) };
                div()
                    .border_t_1()
                    .border_color(theme.border)
                    .py_2p5()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(model.name.clone()))
                            .children(model.requests.map(|n| {
                                div().text_xs().text_color(theme.muted_foreground).child(trf!("{} permintaan", "{} requests", thousands(n)))
                            })),
                    )
                    .child(div().flex_none().w(px(120.)).h(px(6.)).rounded(px(3.)).bg(theme.muted).child(
                        div().h_full().rounded(px(3.)).w(relative(share as f32)).bg(theme.primary.opacity(0.85)),
                    ))
                    .child(div().flex_none().w(px(40.)).text_right().text_color(theme.muted_foreground).child(percent))
                    .child(div().flex_none().w(px(88.)).text_right().child(compact(model.total)))
            }))
    }

    fn render_usage_table(&self, usage: &Usage, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let row = |cells: [String; 5]| {
            let [day, rest @ ..] = cells;
            div().py_2().flex().gap_4().child(div().w(px(72.)).child(day)).children(rest.into_iter().map(|c| div().flex_1().text_right().child(c)))
        };
        div()
            .pt_6()
            .child(row([tr!("Hari", "Day"), "Total", tr!("Masukan", "Input"), tr!("Keluaran", "Output"), "Cache"].map(str::to_string)).text_xs().text_color(theme.muted_foreground))
            .children(usage.days.iter().rev().map(|(day, t)| {
                row([date_label(*day), compact(t.total_tokens), compact(t.input_tokens), compact(t.output_tokens), cached_label(t)])
                    .border_t_1()
                    .border_color(theme.border)
                    .when(t.total_tokens == 0, |d| d.text_color(theme.muted_foreground))
            }))
    }
}
