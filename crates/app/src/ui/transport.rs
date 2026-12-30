//! Transport bar: playback buttons, shuffle/repeat and the seek slider.

use core::engine::PlaybackState;
use core::queue::RepeatMode;
use gpui::{
    Action, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px, rgb, svg,
};

use super::slider::{self, SliderBounds, SliderKind};
use super::{RootView, menu};
use crate::theme::Theme;

pub const TRANSPORT_HEIGHT: f32 = 30.0;

pub struct Transport {
    pub state: PlaybackState,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// Position in the track from 0 to 1; `None` when it cannot be sought.
    pub position: Option<f32>,
}

pub fn render(
    theme: &Theme,
    transport: &Transport,
    seek_bounds: &SliderBounds,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let Transport { state, repeat, .. } = *transport;
    let button = |icon: &'static str, active: bool, action: fn() -> Box<dyn Action>| {
        let hover = rgb(theme.hover.value());
        let mut button = div()
            .id(icon)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(24.0))
            .rounded_sm()
            .child(
                svg()
                    .path(format!("icons/{icon}.svg"))
                    .size(px(16.0))
                    .text_color(rgb(theme.text.value())),
            )
            .on_click(cx.listener(move |_, _: &ClickEvent, window, cx| {
                window.dispatch_action(action(), cx)
            }));
        button = if active {
            button.bg(rgb(theme.selection.value()))
        } else {
            button.hover(move |style| style.bg(hover))
        };
        button
    };

    let mut repeat_button = button("repeat", repeat != RepeatMode::Off, || {
        Box::new(menu::CycleRepeat)
    });
    if repeat == RepeatMode::One {
        repeat_button = repeat_button.child(
            div()
                .absolute()
                .right(px(1.0))
                .bottom(px(-2.0))
                .text_size(px(9.0))
                .child("1"),
        );
    }
    let buttons = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .child(button("stop", false, || Box::new(menu::Stop)))
        .child(button("pause", state == PlaybackState::Paused, || {
            Box::new(menu::Pause)
        }))
        .child(button("play", state == PlaybackState::Playing, || {
            Box::new(menu::Play)
        }))
        .child(button("previous", false, || Box::new(menu::PreviousTrack)))
        .child(button("next", false, || Box::new(menu::NextTrack)))
        .child(
            div()
                .w(px(1.0))
                .h(px(18.0))
                .mx(px(4.0))
                .bg(rgb(theme.gridline.value())),
        )
        .child(button("shuffle", transport.shuffle, || {
            Box::new(menu::ToggleShuffle)
        }))
        .child(repeat_button);

    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.0))
        .h(px(TRANSPORT_HEIGHT))
        .w_full()
        .px(px(8.0))
        .border_b_1()
        .border_color(rgb(theme.gridline.value()))
        .child(buttons)
        .child(div().flex_1().child(slider::render(
            theme,
            SliderKind::Seek,
            transport.position.unwrap_or(0.0),
            transport.position.is_some(),
            seek_bounds,
            cx,
        )))
}
