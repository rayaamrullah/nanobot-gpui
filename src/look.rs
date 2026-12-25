//! Warna dan huruf. Satu aksen hijau pinus, dipakai hanya untuk tindakan utama,
//! pilihan aktif, dan status berjalan.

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

        t.background = c(0xfdfefd, 0x171b1a);
        t.foreground = c(0x1a211e, 0xe3e8e6);
        t.muted = c(0xeff3f1, 0x202524);
        t.muted_foreground = c(0x5b6762, 0x98a49f);
        t.border = c(0xdde4e0, 0x2a312f);
        t.input = c(0xcfd8d3, 0x353d3a);
        t.sidebar = c(0xf1f5f3, 0x111514);
        t.sidebar_foreground = c(0x2b3430, 0xc6cecb);
        t.sidebar_border = c(0xe1e8e4, 0x1f2523);
        t.sidebar_accent = c(0xe0e8e4, 0x222927);
        t.sidebar_accent_foreground = c(0x141a17, 0xf0f4f2);
        t.title_bar = t.background;
        t.title_bar_border = t.background;
        t.popover = c(0xffffff, 0x1e2422);
        t.popover_foreground = t.foreground;
        t.accent = c(0xe9efec, 0x28302d);
        t.accent_foreground = t.foreground;
        t.primary = c(0x1d6b57, 0x7accb1);
        t.primary_hover = c(0x185b4a, 0x8dd6be);
        t.primary_active = c(0x134b3d, 0x68bb9f);
        t.primary_foreground = c(0xffffff, 0x0d1a16);
        t.button_primary = t.primary;
        t.button_primary_hover = t.primary_hover;
        t.button_primary_active = t.primary_active;
        t.button_primary_foreground = t.primary_foreground;
        t.link = t.primary;
        t.link_hover = t.primary_hover;
        t.link_active = t.primary_active;
        t.ring = t.primary;
        t.caret = t.primary;
        t.selection = t.primary.opacity(if mode.is_dark() { 0.32 } else { 0.2 });
        t.success = c(0x2a7a4f, 0x7fce9c);
        t.danger = c(0xb23a35, 0xf0918a);
        t.table = t.background;
        t.table_head = c(0xf1f5f3, 0x1e2422);
        t.table_head_foreground = t.foreground;
        t.table_row_border = t.border;
        t.table_hover = c(0xf6f9f7, 0x1b201e);
        t.scrollbar_thumb = c(0xc3cdc8, 0x3b4441);
        t.scrollbar_thumb_hover = c(0xa4b1ab, 0x525d59);
    });
}
