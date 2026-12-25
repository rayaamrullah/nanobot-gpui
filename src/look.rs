//! Warna dan huruf. Gelapnya hangat: cokelat arang dengan aksen madu. Terangnya
//! hijau pinus. Aksen hanya untuk tindakan utama, pilihan aktif, dan status berjalan.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

use crate::prefs::{self, Look};

pub const SIDEBAR: Pixels = px(256.);
pub const COLUMN: Pixels = px(744.);

/// Ukuran huruf percakapan, sesuai setelan.
pub fn text(cx: &App) -> Pixels {
    px(prefs::get(cx).text)
}

pub fn apply(window: Option<&Window>, cx: &mut App) {
    let appearance = window.map(|w| w.appearance()).unwrap_or_else(|| cx.window_appearance());
    // `NANOBOT_GUI_THEME=light|dark` memaksa satu tema, selain itu
    // menurut setelan, yang bawaannya ikut Windows.
    let mode: ThemeMode = match std::env::var("NANOBOT_GUI_THEME").as_deref() {
        Ok("light") => ThemeMode::Light,
        Ok("dark") => ThemeMode::Dark,
        _ => match prefs::get(cx).theme {
            Look::Light => ThemeMode::Light,
            Look::Dark => ThemeMode::Dark,
            Look::System => appearance.into(),
        },
    };
    let fonts = cx.text_system().all_font_names();
    let ui = ["Segoe UI Variable Text", "Segoe UI Variable", "Segoe UI"]
        .into_iter()
        .find(|name| fonts.iter().any(|f| f == name));
    let mono = ["Cascadia Code", "Cascadia Mono", "Consolas"]
        .into_iter()
        .find(|name| fonts.iter().any(|f| f == name));

    Theme::change(mode, None, cx);
    Theme::update(cx, |t| {
        if let Some(name) = ui {
            t.font_family = name.into();
        }
        if let Some(name) = mono {
            t.mono_font_family = name.into();
        }
        t.font_size = px(14.);
        t.mono_font_size = px(13.);
        t.radius = px(7.);
        t.radius_lg = px(12.);
        let c = |light: u32, dark: u32| -> Hsla { rgb(if mode.is_dark() { dark } else { light }).into() };

        t.background = c(0xfdfefd, 0x1d1916);
        t.foreground = c(0x1a211e, 0xece4da);
        t.muted = c(0xeff3f1, 0x29241f);
        t.muted_foreground = c(0x5b6762, 0xab9e91);
        t.border = c(0xdde4e0, 0x362f29);
        t.input = c(0xcfd8d3, 0x463d35);
        t.sidebar = c(0xf1f5f3, 0x161311);
        t.sidebar_foreground = c(0x2b3430, 0xd3c8bc);
        t.sidebar_border = c(0xe1e8e4, 0x28221d);
        t.sidebar_accent = c(0xe0e8e4, 0x2e2721);
        t.sidebar_accent_foreground = c(0x141a17, 0xf7f0e7);
        t.title_bar = t.background;
        t.title_bar_border = t.background;
        t.popover = c(0xffffff, 0x26211d);
        t.popover_foreground = t.foreground;
        t.accent = c(0xe9efec, 0x332c26);
        t.accent_foreground = t.foreground;
        t.primary = c(0x1d6b57, 0xe0a766);
        t.primary_hover = c(0x185b4a, 0xebb97f);
        t.primary_active = c(0x134b3d, 0xcb9150);
        t.primary_foreground = c(0xffffff, 0x24170a);
        t.button_primary = t.primary;
        t.button_primary_hover = t.primary_hover;
        t.button_primary_active = t.primary_active;
        t.button_primary_foreground = t.primary_foreground;
        t.secondary = t.muted;
        t.secondary_hover = t.accent;
        t.secondary_active = t.border;
        t.secondary_foreground = t.foreground;
        t.button_secondary = t.secondary;
        t.button_secondary_hover = t.secondary_hover;
        t.button_secondary_active = t.secondary_active;
        t.button_secondary_foreground = t.foreground;
        t.switch = t.input;
        t.drag_border = t.primary;
        t.window_border = t.border;
        t.link = t.primary;
        t.link_hover = t.primary_hover;
        t.link_active = t.primary_active;
        t.ring = t.primary;
        t.caret = t.primary;
        t.selection = t.primary.opacity(if mode.is_dark() { 0.32 } else { 0.2 });
        t.success = c(0x2a7a4f, 0xa5c785);
        t.danger = c(0xb23a35, 0xf28f80);
        t.table = t.background;
        t.table_head = c(0xf1f5f3, 0x26211d);
        t.table_head_foreground = t.foreground;
        t.table_row_border = t.border;
        t.table_hover = c(0xf6f9f7, 0x221e1a);
        t.scrollbar_thumb = c(0xc3cdc8, 0x4a4037);
        t.scrollbar_thumb_hover = c(0xa4b1ab, 0x665a4e);
    });
}
