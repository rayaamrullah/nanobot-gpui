#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
mod lang;

// Modul bertanda `dead_code` disalin utuh dari nanobot-gui-rs beserta tesnya;
// sebagian fungsinya untuk halaman yang belum ada di sini.
#[allow(dead_code)]
mod activity;
mod attach;
mod config;
mod cron;
mod diagram;
mod find;
mod gateway;
#[allow(dead_code)]
mod history;
mod jobs;
mod library;
mod linked;
mod look;
#[allow(dead_code)]
mod menus;
mod mutate;
mod prefs;
#[allow(dead_code)]
mod protocol;
mod quote;
mod remote;
#[allow(dead_code)]
mod session_ops;
#[allow(dead_code)]
mod settings;
mod transcript;
mod view;
mod voice;
mod webcard;
mod worker;
mod workspace;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

actions!(nanobot, [NewTopic, SearchTopics, ToggleSidebar, FocusComposer, PrevQuestion, NextQuestion, Quit]);

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            // Nama dan setelan notifikasinya di Windows.
            cx.set_app_identity("nanobot.gpui", "nanobot");
            cx.set_global(prefs::load());
            look::apply(None, cx);
            cx.bind_keys([
                KeyBinding::new("ctrl-n", NewTopic, None),
                KeyBinding::new("ctrl-k", SearchTopics, None),
                KeyBinding::new("ctrl-b", ToggleSidebar, None),
                KeyBinding::new("ctrl-l", FocusComposer, None),
                KeyBinding::new("alt-up", PrevQuestion, None),
                KeyBinding::new("alt-down", NextQuestion, None),
                KeyBinding::new("ctrl-q", Quit, None),
            ]);
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1180.), px(800.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(560.), px(420.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("nanobot".into()),
                    ..TitleBar::title_bar_options()
                }),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| view::Shell::new(window, cx)))
                .detach_and_log_err(cx);
        });
}
