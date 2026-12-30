use std::borrow::Cow;

use app::assets::Assets;
use app::ui::{self, Files, RootView, Services, keys, menu};
use core::config::{Config, SavedState};
use core::db::Db;
use core::engine::Engine;
use gpui::{App, AppContext, Bounds, QuitMode, TaskExt, WindowBounds, WindowOptions, size};
use gpui_platform::application;

fn load_bundled_fonts(cx: &App) {
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/NotoSansCJKjp-Regular.otf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/NotoSansCJKjp-Bold.otf").as_slice()),
    ];
    cx.text_system()
        .add_fonts(fonts)
        .expect("failed to load bundled Noto Sans CJK JP fonts");
}

fn register_actions(cx: &mut App) {
    cx.on_action(|_: &menu::Quit, cx| cx.quit());
    cx.on_action(|_: &menu::Undo, _cx| eprintln!("[menu] Undo (not implemented yet)"));
    cx.on_action(|_: &menu::Redo, _cx| eprintln!("[menu] Redo (not implemented yet)"));
    cx.on_action(|_: &menu::About, _cx| {
        eprintln!("[menu] About Custom Music Player (not implemented yet)")
    });

    keys::bind(cx);
    cx.set_menus(menu::gpui_menus());
}

fn open_library() -> Db {
    match ui::open_default_db() {
        Ok(db) => db,
        Err(err) => {
            eprintln!("{err}; falling back to an in-memory database");
            Db::open_in_memory().expect("failed to open in-memory database")
        }
    }
}

/// Loads the settings. A file with a mistake is set aside, because the next
/// change in the app would overwrite it.
fn load_config(files: &Files) -> (Config, Option<String>) {
    match Config::load(&files.config) {
        Ok(config) => (config, None),
        Err(err) => {
            eprintln!("{err:#}");
            let aside = files.config.with_extension("toml.broken");
            let notice = match std::fs::copy(&files.config, &aside) {
                Ok(_) => format!("Settings not read, see {}", aside.display()),
                Err(_) => format!("Settings not read: {err}"),
            };
            (Config::default(), Some(notice))
        }
    }
}

fn main() {
    application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            load_bundled_fonts(cx);
            register_actions(cx);

            let db = open_library();
            let files = Files::default_location();
            let (config, notice) = load_config(&files);
            let state = SavedState::load(&files.state).unwrap_or_else(|err| {
                eprintln!("{err:#}");
                SavedState::default()
            });
            let theme = ui::load_theme(&config.theme);
            let bounds = Bounds::centered(None, size(gpui::px(1280.0), gpui::px(800.0)), cx);
            cx.open_window(
                WindowOptions {
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some(core::app_name().into()),
                        ..Default::default()
                    }),
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |window, cx| {
                    // Dialogs do not outlive the main window.
                    window.on_window_should_close(cx, |_, cx| {
                        cx.quit();
                        true
                    });
                    let services = Services {
                        config,
                        state,
                        files: Some(files),
                        notice,
                        open_output: Box::new(|| Ok(Box::new(Engine::new()?))),
                    };
                    cx.new(|cx| RootView::new(db, theme, services, window, cx))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
