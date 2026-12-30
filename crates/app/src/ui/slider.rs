//! Horizontal slider used for seeking and volume. The root view tracks the
//! drag, so it continues when the pointer leaves the slider.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    Pixels, Styled, canvas, div, px, relative, rgb,
};

use super::RootView;
use crate::theme::Theme;

const THUMB_WIDTH: f32 = 9.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliderKind {
    Seek,
    Volume,
}

/// Where a slider was last drawn, to turn pointer positions into values.
#[derive(Clone, Default)]
pub struct SliderBounds(Rc<Cell<Bounds<Pixels>>>);

impl SliderBounds {
    /// Value from 0 to 1 at horizontal window position `x`.
    pub fn value_at(&self, x: Pixels) -> f32 {
        let bounds = self.0.get();
        let travel = bounds.size.width - px(THUMB_WIDTH);
        if travel <= px(0.0) {
            return 0.0;
        }
        ((x - bounds.left() - px(THUMB_WIDTH / 2.0)) / travel).clamp(0.0, 1.0)
    }
}

pub fn render(
    theme: &Theme,
    kind: SliderKind,
    value: f32,
    enabled: bool,
    bounds: &SliderBounds,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let bounds = bounds.0.clone();
    let mut slider = div()
        .relative()
        .w_full()
        .h(px(20.0))
        .child(
            canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(
            div()
                .absolute()
                .top(px(8.0))
                .w_full()
                .h(px(3.0))
                .bg(rgb(theme.text.value()))
                .opacity(0.3),
        );
    if enabled {
        slider = slider
            .child(
                // Inset by the thumb, so 100% keeps it inside the slider.
                div()
                    .absolute()
                    .left_0()
                    .right(px(THUMB_WIDTH))
                    .h_full()
                    .child(
                        div()
                            .absolute()
                            .left(relative(value.clamp(0.0, 1.0)))
                            .top(px(2.0))
                            .w(px(THUMB_WIDTH))
                            .h(px(16.0))
                            .bg(rgb(theme.chrome_bg.value()))
                            .border_1()
                            .border_color(rgb(theme.text.value())),
                    ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |root, event: &MouseDownEvent, _, cx| {
                    root.drag_slider(kind, event.position.x, cx)
                }),
            );
    }
    slider
}
