use std::borrow::Cow;

use gpui::{
    App, AppContext, Bounds, Context, IntoElement, ParentElement, QuitMode, Render, SharedString,
    Styled, TaskExt, Window, WindowBounds, WindowOptions, div, px, rgb, size,
};
use gpui_platform::application;

/// Default UI font family. The family is bundled (OFL-licensed Noto Sans CJK JP
/// OTFs in `crates/app/assets/fonts/`) and registered at startup via
/// `cx.text_system().add_fonts(...)`, so rendering is deterministic across
/// machines and covers Latin + kana/kanji without falling back to fontconfig.
const FONT_FAMILY: &str = "Noto Sans CJK JP";

fn load_bundled_fonts(cx: &App) {
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/NotoSansCJKjp-Regular.otf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/NotoSansCJKjp-Bold.otf").as_slice()),
    ];
    cx.text_system()
        .add_fonts(fonts)
        .expect("failed to load bundled Noto Sans CJK JP fonts");
}

struct HelloWorld {
    text: SharedString,
}

impl Render for HelloWorld {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .bg(rgb(0x505050))
            .font_family(FONT_FAMILY)
            .text_size(px(12.0))
            .text_color(rgb(0xffffff))
            .child(self.text.clone())
    }
}

fn main() {
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            load_bundled_fonts(cx);
            let bounds = Bounds::centered(None, size(px(500.0), px(500.0)), cx);
            cx.open_window(
                WindowOptions {
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some(core::app_name().into()),
                        ..Default::default()
                    }),
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|_| HelloWorld {
                        text: "Hello, 世界! カスタム・ミュージックプレーヤー".into(),
                    })
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
