//! Diagram mermaid di dalam jawaban. Digambar di mesin ini, di luar thread UI;
//! isinya tidak pernah dikirim ke layanan lain.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use gpui_kit::component::{
    button::{Button, ButtonVariants},
    clipboard::Clipboard,
    spinner::Spinner,
    text::{MarkdownExtensions, MarkdownNode},
    ActiveTheme, Icon, Sizable,
};
use gpui_kit::*;
use markdown::mdast::Node;
use merman::svg::SvgPipeline;
use merman::theme::{Appearance, Color, ThemeCompiler, ThemeSelection};
use merman::{OperationControl, RenderOutput, RenderRequest, Renderer, SvgRequest};

use crate::look;

/// Lebih panjang dari ini hampir pasti salah tempel.
const MAX_SOURCE: usize = 50 * 1024;
/// Sisi terpanjang gambar di memori, dalam piksel layar.
const MAX_SIDE: f32 = 4096.;

/// Warna diagram mengikuti `look.rs`, supaya menyatu dengan jawaban.
const LIGHT: &str = r##"{"schema_version":2,"extends":"studio","form":{"radius":7,"elevation":"flat"},"typography":{"sans":["Segoe UI","Arial","sans-serif"]},
"appearances":{"light":{"seed":{"canvas":"#fdfefd","surface":"#ffffff","ink":"#1b2421","accent":"#1d6b57"},
"roles":{"surface.container":"#f1f5f3","stroke.border":"#8a9691","stroke.connector":"#4c5a55","text.muted":"#4c5a55"},
"data":{"ink":["#1d6b57","#2563eb","#b45309","#7c3aed","#be123c","#0369a1","#4d7c0f","#a21caf","#9a3412","#4338ca"],
"fill":["#a9d8c7","#bfdbfe","#fde68a","#ddd6fe","#fecdd3","#bae6fd","#d9f99d","#f5d0fe","#fed7aa","#c7d2fe"],"fill_ink":"#1b2421"}}}}"##;
const DARK: &str = r##"{"schema_version":2,"extends":"studio","form":{"radius":7,"elevation":"flat"},"typography":{"sans":["Segoe UI","Arial","sans-serif"]},
"appearances":{"dark":{"seed":{"canvas":"#1d1916","surface":"#2b2520","ink":"#ece4da","accent":"#e0a766"},
"roles":{"surface.container":"#241f1b","stroke.border":"#75685b","stroke.connector":"#ab9e91","text.muted":"#b8ab9d"},
"data":{"ink":["#e0a766","#60a5fa","#7accb1","#a78bfa","#fb7185","#38bdf8","#a3e635","#e879f9","#fb923c","#818cf8"],
"fill":["#8a6130","#223d5c","#2f5f50","#341f5c","#61192c","#0e4266","#2e4a14","#581c66","#5e2b14","#2a327c"],"fill_ink":"#f7f0e7"}}}}"##;

/// Sumber diagram dan apakah digambar untuk tema gelap.
type Key = (SharedString, bool);

enum Entry {
    Pending,
    Ready { image: Arc<RenderImage>, width: f32, height: f32 },
    Failed,
}

/// Diagram topik yang sedang terbuka.
#[derive(Default)]
pub struct Diagrams(HashMap<Key, Entry>);

impl Global for Diagrams {}

struct Source(SharedString);

/// Dibuat sekali: TextView mengurai ulang teksnya setiap kali objek ini berganti.
pub fn extensions() -> MarkdownExtensions {
    static SHARED: OnceLock<MarkdownExtensions> = OnceLock::new();
    SHARED
        .get_or_init(|| {
            MarkdownExtensions::default()
                .block_parser(|node, cx| {
                    let Node::Code(code) = node else { return None };
                    let source = cx.node_source(node)?;
                    is_diagram(code.lang.as_deref(), source).then(|| {
                        MarkdownNode::new("mermaid", Source(code.value.clone().into()))
                            .text(code.value.clone())
                            .markdown(source)
                            .accessibility_label("Diagram")
                    })
                })
                .block_renderer("mermaid", |node, window, cx| match node.data::<Source>() {
                    Some(source) => render(&source.0, window, cx),
                    None => div().into_any_element(),
                })
        })
        .clone()
}

/// Blok yang belum ditutup masih ditulis agent, jadi tetap tampil sebagai kode.
fn is_diagram(lang: Option<&str>, source: &str) -> bool {
    let lines: Vec<&str> = source.trim_end().lines().collect();
    let closed = lines.len() > 1
        && lines.last().is_some_and(|l| {
            let l = l.trim_start_matches(['>', ' ', '\t']).trim_end();
            l.len() >= 3 && (l.chars().all(|c| c == '`') || l.chars().all(|c| c == '~'))
        });
    closed && lang.is_some_and(|l| l.eq_ignore_ascii_case("mermaid"))
}

/// Lepas semua gambar, dipanggil saat pindah topik.
pub fn clear(window: &mut Window, cx: &mut App) {
    for (_, entry) in std::mem::take(cx.default_global::<Diagrams>()).0 {
        if let Entry::Ready { image, .. } = entry {
            cx.drop_image(image, Some(window));
        }
    }
}

fn render(source: &SharedString, window: &mut Window, cx: &mut App) -> AnyElement {
    let key = (source.clone(), cx.theme().mode.is_dark());
    // Dibaca saja: `default_global` memberi tahu pengamat setiap kali dipanggil,
    // dan di sini itu berarti menggulir ulang di setiap lukisan.
    if !cx.try_global::<Diagrams>().is_some_and(|d| d.0.contains_key(&key)) {
        request(key.clone(), window.scale_factor(), cx);
    }
    let theme = cx.theme();
    let frame = div().w_full().rounded(theme.radius).border_1().border_color(theme.border).p_3().id(source.clone());
    match cx.global::<Diagrams>().0.get(&key) {
        Some(Entry::Ready { image, width, height }) => {
            let (copy, open) = (source.clone(), key.clone());
            frame
                .group("diagram")
                .relative()
                .flex()
                .justify_center()
                .child(img(image.clone()).w(px(*width)).h(px(*height)).max_w_full().object_fit(ObjectFit::Contain))
                .child(
                    div()
                        .absolute()
                        .top_1()
                        .right_1()
                        .flex()
                        .gap_1()
                        .rounded(theme.radius)
                        .bg(theme.background)
                        .opacity(0.)
                        .group_hover("diagram", |d| d.opacity(1.))
                        .child(
                            Button::new("open-diagram")
                                .ghost()
                                .xsmall()
                                .icon(Icon::from(gpui_kit::assets::IconName::ExternalLink))
                                .tooltip(tr!("Buka sebagai gambar besar", "Open as a large image"))
                                .accessibility_label(tr!("Buka sebagai gambar besar", "Open as a large image"))
                                .on_click(move |_, _, cx| open_large(open.clone(), cx)),
                        )
                        .child(Clipboard::new("copy-diagram").tooltip(tr!("Salin kode mermaid", "Copy mermaid code")).value(copy)),
                )
                .into_any_element()
        }
        Some(Entry::Failed) => frame
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(tr!("Diagram ini tidak bisa digambar, jadi kodenya yang ditampilkan.", "This diagram could not be drawn, so its code is shown instead."))
                    .child(Clipboard::new("copy-diagram").tooltip(tr!("Salin kode mermaid", "Copy mermaid code")).value(source.clone())),
            )
            .child(div().font_family(theme.mono_font_family.clone()).text_size(theme.mono_font_size).child(source.clone()))
            .into_any_element(),
        _ => frame
            .h(px(120.))
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(theme.muted_foreground)
            .child(Spinner::new().small())
            .child(tr!("Menggambar diagram", "Drawing diagram"))
            .into_any_element(),
    }
}

fn request(key: Key, scale: f32, cx: &mut App) {
    cx.default_global::<Diagrams>().0.insert(key.clone(), Entry::Pending);
    let (source, dark) = key.clone();
    let renderer = cx.svg_renderer();
    let work = cx.background_executor().spawn(async move { draw(&renderer, &source, dark, look::COLUMN.into(), scale) });
    cx.spawn(async move |cx| {
        let entry = match work.await {
            Some((image, width, height)) => Entry::Ready { image, width, height },
            None => Entry::Failed,
        };
        let _ = cx.update(|cx| {
            // Kalau topiknya sudah ditutup, hasilnya dibuang.
            if cx.try_global::<Diagrams>().is_some_and(|d| d.0.contains_key(&key)) {
                cx.global_mut::<Diagrams>().0.insert(key, entry);
            }
        });
    })
    .detach();
}

/// Gambar beserta ukuran tampilnya, muat dalam lebar kolom baca.
fn draw(renderer: &SvgRenderer, source: &str, dark: bool, column: f32, scale: f32) -> Option<(Arc<RenderImage>, f32, f32)> {
    let svg = svg(source, dark)?;
    let (width, height) = natural_size(&svg)?;
    // Ruang di dalam kolom: jarak tepi, bingkai, dan isi bingkai.
    let fit = ((column - 74.) / width).min(1.);
    let (width, height) = (width * fit, height * fit);
    let scale = scale.min(MAX_SIDE / width.max(height));
    let pixels = size(DevicePixels((width * scale).round() as i32), DevicePixels((height * scale).round() as i32));
    let parsed = renderer.parse_svg(svg.as_bytes()).ok()?;
    Some((renderer.render_parsed(&parsed, SvgSize::ExactSize(pixels)).ok()?, width, height))
}

/// Perender pihak ketiga; masukan aneh tidak boleh menutup aplikasi.
fn svg(source: &str, dark: bool) -> Option<String> {
    if source.trim().is_empty() || source.len() > MAX_SOURCE {
        return None;
    }
    std::panic::catch_unwind(|| {
        let (appearance, theme) = if dark { (Appearance::Dark, DARK) } else { (Appearance::Light, LIGHT) };
        let theme = ThemeCompiler::new().compile_json(theme.as_bytes(), Some(appearance));
        #[cfg(test)]
        if let Err(err) = &theme {
            eprintln!("mermaid: tema {err}");
        }
        let theme = theme.ok()?;
        // SVG murni tanpa HTML; perender gpui tidak mengenal `foreignObject`.
        let request = SvgRequest::default()
            .with_pipeline(SvgPipeline::resvg_safe())
            .with_background(Color::TRANSPARENT)
            .with_native_theme(ThemeSelection::compiled(theme));
        match Renderer::new().render(RenderRequest::svg(source, OperationControl::new(), request)) {
            Ok(RenderOutput::Svg(Some(out))) => {
                // Kotak label diukur dengan perkiraan; huruf yang sedikit lebih
                // lebar jangan sampai terpotong.
                Some(out.svg().replace("overflow:hidden", "overflow:visible"))
            },
            Ok(_) => None,
            Err(err) => {
                #[cfg(test)]
                eprintln!("mermaid: {err}");
                let _ = err;
                None
            }
        }
    })
    .ok()
    .flatten()
}

/// Ukuran asli dari `viewBox`.
fn natural_size(svg: &str) -> Option<(f32, f32)> {
    let tag = &svg[svg.find("<svg")?..];
    let tag = &tag[..tag.find('>')?];
    let view = tag.split_once("viewBox=\"")?.1.split('"').next()?;
    let mut parts = view.split([' ', ',']).filter(|p| !p.is_empty()).skip(2).map(str::parse::<f32>);
    let (width, height) = (parts.next()?.ok()?, parts.next()?.ok()?);
    (width >= 1. && height >= 1. && width.is_finite() && height.is_finite()).then_some((width, height))
}

/// Simpan versi besar sebagai PNG lalu buka dengan aplikasi gambar bawaan.
fn open_large((source, dark): Key, cx: &mut App) {
    let renderer = cx.svg_renderer();
    let work = cx.background_executor().spawn(async move { save_large(&renderer, &source, dark) });
    cx.spawn(async move |cx| {
        if let Some(path) = work.await {
            let _ = cx.update(|cx| cx.open_with_system(&path));
        }
    })
    .detach();
}

fn save_large(renderer: &SvgRenderer, source: &str, dark: bool) -> Option<std::path::PathBuf> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let (image, ..) = draw(renderer, source, dark, f32::MAX, 2.)?;
    let size = image.size(0);
    let base: [u8; 3] = if dark { [0x17, 0x1b, 0x1a] } else { [0xfd, 0xfe, 0xfd] };
    // BGRA ke RGB di atas warna latar aplikasi.
    let rgb: Vec<u8> = image
        .as_bytes(0)?
        .chunks_exact(4)
        .flat_map(|p| {
            let a = p[3] as u32;
            [0, 1, 2].map(|i| ((p[2 - i] as u32 * a + base[i] as u32 * (255 - a)) / 255) as u8)
        })
        .collect();
    let mut hash = DefaultHasher::new();
    (source, dark).hash(&mut hash);
    let dir = std::env::temp_dir().join("nanobot-gpui");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("diagram-{:016x}.png", hash.finish()));
    image::RgbImage::from_raw(size.width.0 as u32, size.height.0 as u32, rgb)?.save(&path).ok()?;
    Some(path)
}

#[cfg(test)]
mod tests {
    // Bukan `super::*`: gpui punya atribut `test` sendiri.
    use super::{is_diagram, natural_size, svg};

    #[test]
    fn only_a_closed_mermaid_fence_is_a_diagram() {
        assert!(is_diagram(Some("mermaid"), "```mermaid\nA\n```"));
        assert!(is_diagram(Some("Mermaid"), "~~~Mermaid\nA\n~~~\n"));
        assert!(!is_diagram(Some("mermaid"), "```mermaid\nA --> B"));
        assert!(!is_diagram(Some("mermaid"), "```mermaid"));
        assert!(!is_diagram(Some("rust"), "```rust\nA\n```"));
    }

    #[test]
    fn diagrams_the_agent_writes_are_drawn_and_broken_ones_are_not() {
        for source in [
            "flowchart TD\n  A[Mulai] --> B{Siap?}\n  B -->|Ya| C[Jalan]",
            "sequenceDiagram\n  U->>G: Kirim\n  G-->>U: Balas",
            "xychart-beta\n  x-axis [\"Jan\", \"Feb\"]\n  y-axis \"Unit\" 0 --> 10\n  bar [3, 7]",
            "gantt\n  title Rencana\n  dateFormat YYYY-MM-DD\n  section Riset\n  Baca :a1, 2026-12-01, 5d\n  Tulis :after a1, 4d",
            "mindmap\n  root((nanobot))\n    Channel\n      Signal\n    Memori",
            "erDiagram\n  USER ||--o{ TOPIK : punya",
            "classDiagram\n  Topik <|-- Arsip\n  Topik : +judul",
            "stateDiagram-v2\n  [*] --> Jalan\n  Jalan --> [*]",
            "flowchart LR\n  A[مرحبا] --> B[Teks<br/>dua baris]\n  style B fill:#f96",
            "journey\n  title Hari\n  section Pagi\n    Bangun: 3: Aku",
            "gitGraph\n  commit\n  branch fitur\n  commit",
            "quadrantChart\n  x-axis Murah --> Mahal\n  y-axis Lambat --> Cepat\n  A: [0.3, 0.6]",
            "architecture-beta\n  group api(cloud)[API]\n  service db(database)[DB] in api",
            "flowchart TD\n  A --> A\n  classDef x fill:#f96\n  A:::x -.-> B((B))\n  subgraph S\n    B ==> C[(Data)]\n  end",
            "pie title Porsi\n  \"A\" : 40\n  \"B\" : 60",
        ] {
            for dark in [false, true] {
                let svg = svg(source, dark).unwrap_or_else(|| panic!("gagal: {source}"));
                assert!(natural_size(&svg).is_some(), "{source}");
                assert!(!svg.contains("<foreignObject"), "{source}");
                if let Ok(dir) = std::env::var("NANOBOT_DUMP") {
                    std::fs::write(format!("{dir}/{}-{dark}.svg", source.split_whitespace().next().unwrap()), &svg).unwrap();
                }
            }
        }
        assert!(svg("bukan diagram", false).is_none());
        assert!(svg("", false).is_none());
    }
}
