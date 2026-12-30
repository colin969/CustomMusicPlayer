//! About window.

use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, TaskExt, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, px, rgb, size,
};

use super::keys::{Confirm, Dismiss};
use super::widgets::button;
use super::{APP_ID, FONT_FAMILY};
use crate::theme::Theme;

const PARTS: &[(&str, &str)] = &[
    ("Noto Sans CJK JP", "SIL Open Font License 1.1"),
    ("GPUI (Zed Industries)", "Apache 2.0"),
    ("rodio", "MIT or Apache 2.0"),
    ("cpal", "Apache 2.0"),
    ("Symphonia", "MPL 2.0"),
    ("Lofty", "MIT or Apache 2.0"),
    ("SQLite", "public domain"),
];

struct About {
    focus: FocusHandle,
}

pub fn open(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(400.0), px(310.0)), cx);
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("About".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        app_id: Some(APP_ID.into()),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        cx.new(|cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            About { focus }
        })
    })
    .detach_and_log_err(cx);
}

impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let parts = PARTS.iter().map(|(name, licence)| {
            div()
                .flex()
                .justify_between()
                .child(*name)
                .child(div().opacity(0.65).child(*licence))
        });
        div()
            .key_context("Dialog")
            .track_focus(&self.focus)
            .on_action(|_: &Dismiss, window, _| window.remove_window())
            .on_action(|_: &Confirm, window, _| window.remove_window())
            .size_full()
            .flex()
            .flex_col()
            .p(px(16.0))
            .gap(px(4.0))
            .bg(rgb(theme.chrome_bg.value()))
            .text_color(rgb(theme.text.value()))
            .font_family(FONT_FAMILY)
            .text_size(px(theme.base_font_size))
            .child(
                div()
                    .text_size(px(theme.base_font_size * 1.5))
                    .child(core::app_name()),
            )
            .child(
                div()
                    .opacity(0.65)
                    .child(format!("Version {}", env!("CARGO_PKG_VERSION"))),
            )
            .child(div().pt(px(10.0)).child("Built with:"))
            .children(parts)
            .child(div().flex_1())
            .child(
                div().flex().justify_end().child(
                    button(&theme, "close", "Close", true)
                        .on_click(|_: &ClickEvent, window, _| window.remove_window()),
                ),
            )
    }
}
