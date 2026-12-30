//! In-window menu bar strip. GPUI's Linux backend stores `cx.set_menus` but
//! does not draw a native menu bar, so the shell draws the same top-level
//! menus itself and dispatches the matching gpui actions on click.

use gpui::{
    ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, StatefulInteractiveElement, Styled, Window, div, px, rgb,
};

use super::RootView;
use super::menu::{self, Command, Entry};
use crate::theme::Theme;

pub const MENU_BAR_HEIGHT: f32 = 22.0;

/// Approximate rendered width of a menu label (Noto Sans CJK JP at 12px).
fn label_width(label: &str, font_size: f32) -> f32 {
    let text: f32 = label
        .chars()
        .map(|ch| {
            if ch.is_ascii() {
                font_size * 0.55
            } else {
                font_size
            }
        })
        .sum();
    text + 16.0
}

/// Horizontal offset of the dropdown for the menu at `menu_ix`.
pub fn dropdown_left(menu_ix: usize, font_size: f32) -> f32 {
    menu::sections()
        .iter()
        .take(menu_ix)
        .map(|section| label_width(section.title, font_size))
        .sum()
}

/// Renders the top menu strip (File / Edit / View / Playback / Library / Help).
pub fn render(
    theme: &Theme,
    open_menu: Option<usize>,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let selection = theme.selection;
    let hover = theme.hover;
    let gridline = theme.gridline;
    let chrome_bg = theme.chrome_bg;
    let text_color = theme.text;
    let font_size = theme.base_font_size;

    let mut bar = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_none()
        .h(px(MENU_BAR_HEIGHT))
        .w_full()
        .bg(rgb(chrome_bg.value()))
        .border_b_1()
        .border_color(rgb(gridline.value()))
        .text_color(rgb(text_color.value()))
        .text_size(px(font_size));

    for (ix, section) in menu::sections().into_iter().enumerate() {
        let width = label_width(section.title, font_size);
        let active = open_menu == Some(ix);
        let mut label = div()
            .id(("menu-bar-item", ix))
            .flex()
            .items_center()
            .justify_center()
            .h_full()
            .w(px(width))
            .child(section.title)
            .hover(move |style| style.bg(rgb(hover.value())))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.popup = None;
                this.power = None;
                this.open_menu = if this.open_menu == Some(ix) {
                    None
                } else {
                    Some(ix)
                };
                cx.notify();
            }));
        if active {
            label = label.bg(rgb(selection.value()));
        }
        bar = bar.child(label);
    }

    // The empty rest of the bar also dismisses an open menu.
    bar.child(
        div()
            .flex_1()
            .h_full()
            .on_mouse_down(MouseButton::Left, cx.listener(close_menu)),
    )
}

fn close_menu(root: &mut RootView, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<RootView>) {
    let open = root.open_menu.take().is_some() | root.popup.take().is_some();
    if root.power.take().is_some() || open {
        cx.notify();
    }
}

/// Invisible layer between an open dropdown and the window content. A press on
/// it closes the menu without reaching what is underneath.
pub fn render_backdrop(cx: &mut Context<RootView>) -> impl IntoElement {
    div()
        .absolute()
        // Leaves the menu bar usable, to go from one menu to the next.
        .top(px(MENU_BAR_HEIGHT))
        .left_0()
        .right_0()
        .bottom_0()
        .occlude()
        .on_mouse_down(MouseButton::Left, cx.listener(close_menu))
        .on_mouse_down(MouseButton::Right, cx.listener(close_menu))
}

/// Renders the dropdown for the currently open menu, if any.
pub fn render_dropdown(
    theme: &Theme,
    menu_ix: usize,
    enabled: impl Fn(Command) -> bool,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let sections = menu::sections();
    let section = &sections[menu_ix];
    let left = dropdown_left(menu_ix, theme.base_font_size);

    let list_bg = theme.list_bg;
    let gridline = theme.gridline;
    let text_color = theme.text;
    let font_size = theme.base_font_size;

    let mut dropdown = div()
        .occlude()
        .absolute()
        .top(px(MENU_BAR_HEIGHT))
        .left(px(left))
        .w(px(240.0))
        .flex()
        .flex_col()
        .py(px(3.0))
        .bg(rgb(list_bg.value()))
        .border_1()
        .border_color(rgb(gridline.value()))
        .text_color(rgb(text_color.value()))
        .text_size(px(font_size));

    for (entry_ix, entry) in section.entries.iter().enumerate() {
        match entry {
            Entry::Separator => {
                dropdown = dropdown.child(
                    div()
                        .h(px(1.0))
                        .my(px(3.0))
                        .mx(px(4.0))
                        .bg(rgb(gridline.value())),
                );
            }
            Entry::Command(cmd) => {
                dropdown = dropdown.child(render_entry(theme, entry_ix, *cmd, enabled(*cmd), cx));
            }
        }
    }

    dropdown
}

fn render_entry(
    theme: &Theme,
    entry_ix: usize,
    cmd: Command,
    enabled: bool,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let hover = theme.hover;
    let row_height = theme.row_height;
    let entry = div()
        .id(("menu-entry", entry_ix))
        .flex()
        .items_center()
        .justify_between()
        .h(px(row_height))
        .px(px(8.0))
        .child(cmd.label())
        .child(div().opacity(0.6).child(cmd.shortcut()));
    if !enabled {
        return entry.opacity(0.45);
    }
    entry
        .hover(move |style| style.bg(rgb(hover.value())))
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.open_menu = None;
            cx.notify();
            window.dispatch_action(cmd.boxed(), cx);
        }))
}
