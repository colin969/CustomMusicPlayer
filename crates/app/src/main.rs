use std::borrow::Cow;

use app::assets::Assets;
use app::graphics;
use app::memory;
use app::ui::{self, Files, RootView, Services, keys, menu};
use core::config::{Config, SavedState};
use core::db::Db;
use core::engine::Engine;
use gpui::{App, AppContext, Bounds, QuitMode, WindowBounds, WindowOptions, size};
use gpui_platform::application;
use mpris::Media;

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
    memory::return_large_blocks();
    // SAFETY: nothing has started a thread yet.
    unsafe { graphics::hide_opengl() };
    application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            load_bundled_fonts(cx);
            register_actions(cx);

            let db = open_library();
            let files = Files::default_location();
            let (config, notice) = load_config(&files);
            // No scan runs without folders, so tracks left from earlier ones
            // would stay visible. Not after a mistake in the settings, though.
            if config.library_roots.is_empty()
                && notice.is_none()
                && let Err(err) = core::scan::scan(&[], &db, None)
            {
                eprintln!("{err:#}");
            }
            let state = SavedState::load(&files.state).unwrap_or_else(|err| {
                eprintln!("{err:#}");
                SavedState::default()
            });
            let theme = ui::load_theme(&config.theme);
            let bounds = Bounds::centered(None, size(gpui::px(1280.0), gpui::px(800.0)), cx);
            let window = cx.open_window(
                WindowOptions {
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some(core::app_name().into()),
                        ..Default::default()
                    }),
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(gpui::px(900.0), gpui::px(600.0))),
                    app_id: Some(ui::APP_ID.into()),
                    ..Default::default()
                },
                |window, cx| {
                    if window
                        .gpu_specs()
                        .is_some_and(|gpu| gpu.is_software_emulated)
                    {
                        graphics::restart_with_opengl("no graphics card with Vulkan");
                    }
                    // Dialogs do not outlive the main window.
                    window.on_window_should_close(cx, |_, cx| {
                        cx.quit();
                        true
                    });
                    let media = {
                        let covers = files.covers.clone();
                        Media::connect(
                            core::app_name(),
                            ui::APP_ID,
                            Box::new(move |track| ui::art::cover_file(track, &covers)),
                        )
                    };
                    let services = Services {
                        config,
                        state,
                        files: Some(files),
                        notice,
                        open_output: Box::new(|| Ok(Box::new(Engine::new()?))),
                        media: Some(media),
                    };
                    cx.new(|cx| RootView::new(db, theme, services, window, cx))
                },
            );
            cx.spawn(async move |_| {
                if let Err(err) = window.await {
                    graphics::restart_with_opengl(&format!("{err:#}"));
                    eprintln!("failed to open the window: {err:#}");
                    std::process::exit(1);
                }
            })
            .detach();
            cx.activate(true);
        });
}
