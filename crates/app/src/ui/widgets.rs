//! Small controls shared by the sidebar and the dialogs.

use gpui::{
    Div, ElementId, InteractiveElement, ParentElement, SharedString, Stateful, Styled, div, px,
    rgb, svg,
};

use crate::theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Off,
    On,
    /// On for some of the edited tracks only.
    Mixed,
    /// Left out, in the library filter.
    Crossed,
}

impl From<bool> for Check {
    fn from(on: bool) -> Self {
        if on { Check::On } else { Check::Off }
    }
}

pub fn check_box(theme: &Theme, check: Check) -> Div {
    let text = rgb(theme.text.value());
    let mark = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(12.0))
        .border_1()
        .border_color(text);
    match check {
        Check::Off => mark,
        Check::On => mark.child(svg().path("icons/check.svg").size_full().text_color(text)),
        Check::Crossed => mark.child(svg().path("icons/cross.svg").size_full().text_color(text)),
        Check::Mixed => mark.child(div().size(px(6.0)).bg(text)),
    }
}

/// A check box with its label. The caller adds `on_click`.
pub fn labelled_check(
    theme: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    check: Check,
) -> Stateful<Div> {
    let hover = rgb(theme.hover.value());
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme.row_height))
        .px(px(8.0))
        .gap(px(6.0))
        .child(check_box(theme, check))
        .child(div().min_w(px(0.0)).truncate().child(label.into()))
        .hover(move |style| style.bg(hover))
}

/// A push button. The caller adds `on_click`, for enabled ones only.
pub fn button(
    theme: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
) -> Stateful<Div> {
    let button = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(24.0))
        .min_w(px(76.0))
        .px(px(10.0))
        .bg(rgb(theme.list_bg.value()))
        .border_1()
        .border_color(rgb(theme.gridline.value()))
        .rounded_sm()
        .child(label.into());
    if enabled {
        let hover = rgb(theme.hover.value());
        button.hover(move |style| style.bg(hover))
    } else {
        button.opacity(0.5)
    }
}
