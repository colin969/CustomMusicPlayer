//! Context menus of the main window.

use gpui::{
    ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, rgb,
};

use super::RootView;
use crate::theme::Theme;

const WIDTH: f32 = 250.0;
const PADDING: f32 = 3.0;

/// What choosing an entry does. Track commands act on the selected tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Plays the selection if that is several tracks, else from this one on.
    Play(i64),
    EditTags,
    AddToQueue,
    /// Without interrupting what is playing.
    ReplaceQueue,
    AddToNewPlaylist,
    AddToPlaylist(i64),
    /// From the open playlist or the queue.
    Remove,
    MoveUp,
    MoveDown,
    NewPlaylist,
    /// A dynamic playlist from the active filter.
    NewPlaylistFromFilter,
    RenamePlaylist(i64),
    /// Shows a menu asking for confirmation.
    AskDeletePlaylist(i64),
    DeletePlaylist(i64),
    Cancel,
}

pub enum Entry {
    Choice(SharedString, Choice),
    /// Text that cannot be chosen.
    Label(SharedString),
    Separator,
}

impl Entry {
    pub fn new(label: impl Into<SharedString>, choice: Choice) -> Self {
        Entry::Choice(label.into(), choice)
    }
}

pub struct Popup {
    pub at: Point<Pixels>,
    pub entries: Vec<Entry>,
}

pub fn render(
    theme: &Theme,
    popup: &Popup,
    window: &Window,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let height: f32 = popup
        .entries
        .iter()
        .map(|entry| match entry {
            Entry::Separator => 7.0,
            _ => theme.row_height,
        })
        .sum::<f32>()
        + 2.0 * PADDING
        + 2.0;
    // Moved up or left as needed to fit the window.
    let viewport = window.viewport_size();
    let height = px(height).min(viewport.height);
    let left = popup.at.x.min(viewport.width - px(WIDTH)).max(px(0.0));
    let top = popup.at.y.min(viewport.height - height).max(px(0.0));

    let mut menu = div()
        .id("popup")
        .occlude()
        .absolute()
        .left(left)
        .top(top)
        .w(px(WIDTH))
        .max_h(height)
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .py(px(PADDING))
        .bg(rgb(theme.list_bg.value()))
        .border_1()
        .border_color(rgb(theme.gridline.value()));
    for (ix, entry) in popup.entries.iter().enumerate() {
        let row = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(theme.row_height))
                .px(px(8.0))
        };
        menu = match entry {
            Entry::Separator => menu.child(
                div()
                    .flex_none()
                    .h(px(1.0))
                    .my(px(3.0))
                    .mx(px(4.0))
                    .bg(rgb(theme.gridline.value())),
            ),
            Entry::Label(text) => menu.child(
                row()
                    .opacity(0.6)
                    .child(div().min_w(px(0.0)).truncate().child(text.clone())),
            ),
            Entry::Choice(label, choice) => {
                let choice = *choice;
                let hover = rgb(theme.hover.value());
                menu.child(
                    row()
                        .id(("popup-entry", ix))
                        .child(div().min_w(px(0.0)).truncate().child(label.clone()))
                        .hover(move |style| style.bg(hover))
                        .on_click(cx.listener(move |root, _: &ClickEvent, window, cx| {
                            root.choose(choice, window, cx)
                        })),
                )
            }
        };
    }
    menu
}
