//! Panel kanan: isi berkas, dan daftar berkas di konteks model.

use base64::Engine as _;
use serde_json::Value;

use super::*;
use crate::protocol::ContextFile;

/// Lebih dari ini membuat guliran tersendat; sisanya dibuka di aplikasi lain.
const LINE_LIMIT: usize = 2_000;

pub(super) enum Aside {
    Context { files: Vec<ContextFile>, error: Option<String>, loading: bool },
    File(Preview),
}

pub(super) struct Preview {
    path: String,
    body: Option<Result<Body, String>>,
    /// Dibuka dari daftar konteks, jadi bisa kembali ke sana.
    back: bool,
}

struct Body {
    path: std::path::PathBuf,
    place: String,
    size: u64,
    /// Catatan kalau yang tampil bukan seluruh isinya.
    cut: Option<String>,
    content: Content,
}

enum Content {
    Text(Entity<TextViewState>),
    Image { image: Arc<Image>, width: f32, height: f32 },
}

/// Alamat di jawaban jadi path untuk gateway; `None` berarti tautan web.
pub(super) fn local_path(url: &str) -> Option<String> {
    let mut path = url.trim();
    if let Some(rest) = path.strip_prefix("file://") {
        path = rest;
        // file:///C:/x
        if path.as_bytes().get(2) == Some(&b':') {
            path = path.trim_start_matches('/');
        }
    } else if path.split_once(':').is_some_and(|(scheme, _)| scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-".contains(c))) {
        return None;
    }
    if path.is_empty() || path.starts_with('#') || path.starts_with("//") {
        return None;
    }
    let mut path = path.split_once('#').map_or(path, |(p, _)| p);
    // Nomor baris: src/main.rs:12 atau :12:5
    while let Some((rest, tail)) = path.rsplit_once(':') {
        if rest.len() < 2 || tail.is_empty() || !tail.bytes().all(|b| b.is_ascii_digit()) {
            break;
        }
        path = rest;
    }
    Some(decode(path))
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// Kode dibungkus pagar yang lebih panjang daripada pagar apa pun di dalamnya.
fn fenced(content: &str, language: &str) -> String {
    let longest = content.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}{language}\n{content}\n{fence}")
}

fn short(path: &str) -> String {
    let parts: Vec<&str> = path.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
    match parts[..] {
        [.., a, b, _] => format!("{a}/{b}"),
        [a, _] => a.to_string(),
        _ => String::new(),
    }
}

impl Shell {
    pub(super) fn open_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        match local_path(url) {
            Some(path) => self.preview(path, window, cx),
            None if ["http://", "https://", "mailto:"].iter().any(|s| url.starts_with(s)) => cx.open_url(url),
            None => {}
        }
    }

    pub(super) fn preview(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat_id) = self.current.clone() else { return };
        let back = matches!(&self.aside, Some(Aside::Context { .. }) | Some(Aside::File(Preview { back: true, .. })));
        self.aside = Some(Aside::File(Preview { path: path.clone(), body: None, back }));
        self.cmd(Cmd::Preview { chat_id, path, temporary: self.is_temporary() });
        // Supaya Escape menutup panel ini.
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub(super) fn on_preview(&mut self, path: &str, result: Result<Value, String>, cx: &mut Context<Self>) {
        let Some(Aside::File(preview)) = &mut self.aside else { return };
        if preview.path != path {
            return;
        }
        preview.body = Some(result.and_then(|value| {
            let text = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or("");
            let mut cut = None;
            let content = if text("kind") == "image" {
                let data = text("data_url").split_once("base64,").map_or("", |(_, d)| d);
                let png = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(anyhow::Error::from)
                    .and_then(|bytes| attach::shrink(&bytes, 1_200, 1_600))
                    .map_err(|_| tr!("Gambar ini tidak bisa ditampilkan. Buka di aplikasi lain.", "This image cannot be shown. Open it in another app.").to_string())?;
                let (width, height) = attach::fit(&png, 520., 1_600.);
                Content::Image { image: Arc::new(Image::from_bytes(ImageFormat::Png, png)), width, height }
            } else {
                let content = text("content");
                let total = content.lines().count();
                let shown = content.lines().take(LINE_LIMIT).collect::<Vec<_>>().join("\n");
                if total > LINE_LIMIT {
                    cut = Some(trf!("Menampilkan {} dari {} baris", "Showing {} of {} lines", thousands(LINE_LIMIT as i64), thousands(total as i64)));
                } else if value.get("truncated").and_then(Value::as_bool) == Some(true) {
                    cut = Some(tr!("Hanya bagian awal berkas yang ditampilkan", "Only the start of the file is shown").into());
                }
                let markdown = if text("language") == "markdown" { shown } else { fenced(&shown, text("language")) };
                Content::Text(cx.new(|cx| TextViewState::markdown(&markdown, cx).selectable(true)))
            };
            let place = if text("display_path").is_empty() { text("path") } else { text("display_path") };
            Ok(Body {
                path: text("path").into(),
                place: place.to_string(),
                size: value.get("size").and_then(Value::as_u64).unwrap_or(0),
                cut,
                content,
            })
        }));
        cx.notify();
    }

    pub(super) fn open_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.current.clone().filter(|_| !self.is_temporary()) else { return };
        self.aside = Some(Aside::Context { files: Vec::new(), error: None, loading: true });
        self.cmd(Cmd::ContextFiles(chat));
        // Supaya Escape menutup panel ini.
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Setelah giliran selesai isinya bisa bertambah.
    pub(super) fn refresh_context(&mut self) {
        if let (Some(Aside::Context { .. }), Some(chat)) = (&self.aside, self.current.clone()) {
            self.cmd(Cmd::ContextFiles(chat));
        }
    }

    pub(super) fn on_context(&mut self, chat_id: &str, result: Result<Vec<ContextFile>, String>) {
        if self.current.as_deref() != Some(chat_id) {
            return;
        }
        if let Some(Aside::Context { files, error, loading }) = &mut self.aside {
            *loading = false;
            *error = result.as_ref().err().cloned();
            *files = result.unwrap_or_default();
        }
    }

    pub(super) fn render_aside(&self, floating: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let aside = self.aside.as_ref()?;
        let (title, wide) = match aside {
            Aside::Context { .. } => (tr!("Berkas di konteks", "Files in context").into(), false),
            Aside::File(p) => (one_line(p.path.rsplit(['\\', '/']).next().unwrap_or(&p.path)), true),
        };
        let back = matches!(aside, Aside::File(Preview { back: true, .. }));
        let opened = match aside {
            Aside::File(Preview { body: Some(Ok(body)), .. }) => Some(body.path.clone()),
            _ => None,
        };
        let head = div()
            .h(px(44.))
            .pl_4()
            .pr_2()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .when(back, |d| {
                d.child(
                    Button::new("aside-back")
                        .ghost()
                        .small()
                        .ml(px(-8.))
                        .icon(Icon::from(IconName::ChevronLeft))
                        .accessibility_label(tr!("Kembali ke daftar berkas", "Back to file list"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_context(window, cx))),
                )
            })
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(title))
            .children(opened.clone().map(|path| {
                Clipboard::new("aside-copy").tooltip(tr!("Salin alamat berkas", "Copy file path")).value(path.to_string_lossy().into_owned())
            }))
            .children(opened.map(|path| {
                Button::new("aside-open")
                    .ghost()
                    .small()
                    .icon(Icon::from(IconName::ExternalLink))
                    .tooltip(tr!("Buka di aplikasi lain", "Open in another app"))
                    .accessibility_label(tr!("Buka di aplikasi lain", "Open in another app"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        // Skrip akan jalan kalau dibuka, jadi cukup ditunjukkan di folder.
                        if attach::opens_safely(&path.to_string_lossy()) {
                            cx.open_with_system(&path);
                        } else {
                            cx.reveal_path(&path);
                        }
                    }))
            }))
            .child(
                Button::new("aside-close")
                    .ghost()
                    .small()
                    .icon(Icon::from(IconName::X))
                    .accessibility_label(tr!("Tutup panel", "Close panel"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.aside = None;
                        cx.notify();
                    })),
            );
        let body = match aside {
            Aside::Context { files, error, loading } => self.render_context(files, error.as_deref(), *loading, cx),
            Aside::File(preview) => self.render_preview(preview, cx),
        };
        Some(
            div()
                .w(px(if wide { 580. } else { 320. }))
                .max_w(relative(0.95))
                .h_full()
                .flex_none()
                .flex()
                .flex_col()
                .bg(theme.background)
                .border_l_1()
                .border_color(theme.border)
                .when(floating || wide, |d| d.absolute().top_0().right_0().occlude().shadow_xl())
                .child(head)
                .child(body)
                .into_any_element(),
        )
    }

    fn render_context(&self, files: &[ContextFile], error: Option<&str>, loading: bool, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let note = |text: String| div().px_2().pb_3().text_color(theme.muted_foreground).child(text);
        let (loaded, found): (Vec<_>, Vec<_>) = files.iter().partition(|f| f.state == "loaded");
        let most = loaded.first().map_or(1, |f| f.tokens.max(1));
        let total: i64 = loaded.iter().map(|f| f.tokens).sum();
        let row = |file: &ContextFile, id: usize| {
            let (path, hover) = (file.path.clone(), theme.muted.opacity(0.6));
            let place = short(&file.path);
            let full = file.path.clone();
            div()
                .id(("context-file", id))
                .px_2()
                .py_1p5()
                .rounded(theme.radius)
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().child(file.name.clone()))
                        .when(file.tokens > 0, |d| {
                            d.child(div().flex_none().text_color(theme.muted_foreground).child(thousands(file.tokens)))
                        }),
                )
                .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(place))
                .when(file.tokens > 0, |d| {
                    d.child(div().mt_1().h(px(3.)).rounded_full().bg(theme.muted).child(
                        div().h_full().rounded_full().bg(theme.primary).w(relative((file.tokens as f32 / most as f32).max(0.01))),
                    ))
                })
                .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| this.preview(path.clone(), window, cx)))
        };
        let head = |text: &'static str| div().px_2().pt_4().pb_1().text_xs().text_color(theme.muted_foreground).child(text);
        let count = loaded.len();
        div()
            .id("context-files")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_4()
            .map(|d| match error {
                Some(err) => d.child(note(trf!("Daftar berkas gagal dimuat: {err}", "The file list could not be loaded: {err}"))),
                None if files.is_empty() => d.child(note(if loading {
                    tr!("Memuat daftar berkas", "Loading file list").into()
                } else {
                    tr!("Gateway tidak mencatat berkas untuk giliran terakhir topik ini.", "The gateway recorded no files for this topic's last turn.").into()
                })),
                None => d.child(note(trf!("{count} berkas dimuat, sekitar {} token.", "Files loaded: {count}, about {} tokens.", thousands(total)))),
            })
            .children(loaded.into_iter().enumerate().map(|(i, f)| row(f, i)))
            .when(!found.is_empty(), |d| {
                d.child(head(tr!("Ditautkan, isinya belum dimuat", "Linked, content not loaded"))).children(found.into_iter().enumerate().map(|(i, f)| row(f, count + i)))
            })
            .into_any_element()
    }

    fn render_preview(&self, preview: &Preview, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let note = |text: String| div().px_4().py_2().text_color(theme.muted_foreground).child(text).into_any_element();
        let body = match &preview.body {
            None => return note(tr!("Memuat berkas", "Loading file").into()),
            Some(Err(message)) => return div().child(note(preview.path.clone())).child(note(message.clone())).into_any_element(),
            Some(Ok(body)) => body,
        };
        let meta = [Some(body.place.clone()), Some(attach::size_label(body.size as _)), body.cut.clone()];
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .pb_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(meta.into_iter().flatten().collect::<Vec<_>>().join(" · ")),
            )
            .child(match &body.content {
                Content::Text(state) => div()
                    .flex_1()
                    .min_h_0()
                    .px_4()
                    .pb_4()
                    .child(TextView::new(state).selectable(true).scrollable(true).size_full())
                    .into_any_element(),
                Content::Image { image, width, height } => div()
                    .id("preview-image")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .pb_4()
                    .child(img(image.clone()).w(px(*width)).h(px(*height)).rounded(theme.radius))
                    .into_any_element(),
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{fenced, local_path, short};

    #[test]
    fn links_split_into_files_and_web() {
        let path = |url: &str| local_path(url);
        assert_eq!(path("https://contoh.id/a"), None);
        assert_eq!(path("mailto:a@b.id"), None);
        assert_eq!(path("#bagian"), None);
        assert_eq!(path("javascript:alert(1)"), None);
        assert_eq!(path("src/view.rs:12").as_deref(), Some("src/view.rs"));
        assert_eq!(path("src/view.rs:12:5").as_deref(), Some("src/view.rs"));
        assert_eq!(path("src/view.rs#L12").as_deref(), Some("src/view.rs"));
        assert_eq!(path(r"D:\Project\a.md").as_deref(), Some(r"D:\Project\a.md"));
        assert_eq!(path("file:///D:/Project/a%20b.md").as_deref(), Some("D:/Project/a b.md"));
    }

    #[test]
    fn code_keeps_its_own_fences() {
        assert_eq!(fenced("a", "rs"), "```rs\na\n```");
        assert!(fenced("````\nx", "").starts_with("`````\n"));
        assert_eq!(short(r"D:\Project\nanobot\memory\wiki\a.md"), "memory/wiki");
    }
}
