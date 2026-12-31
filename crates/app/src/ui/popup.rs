//! Context menus of the main window.

use gpui::{
    ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    SharedString, StatefulInteractiveElement, Styled, Window, div, point, px, rgb,
};

use super::RootView;
use super::track_libraries::Tagging;
use super::widgets::check_box;
use crate::theme::Theme;

const WIDTH: f32 = 250.0;
const SUBMENU_WIDTH: f32 = 200.0;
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
    /// Shown in front of the name in the files.
    EnglishName(i64),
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
    /// Opens the libraries of the selected tracks beside the menu.
    Libraries,
}

impl Entry {
    pub fn new(label: impl Into<SharedString>, choice: Choice) -> Self {
        Entry::Choice(label.into(), choice)
    }
}

pub struct Popup {
    pub at: Point<Pixels>,
    pub entries: Vec<Entry>,
    /// The submenu is shown.
    pub libraries_open: bool,
}

fn entry_height(theme: &Theme, entry: &Entry) -> f32 {
    match entry {
        Entry::Separator => 7.0,
        _ => theme.row_height,
    }
}

/// Where the menu goes: at the pointer, but moved up or left as needed to fit
/// the window. Returns its height as well.
fn place(theme: &Theme, popup: &Popup, window: &Window) -> (Point<Pixels>, Pixels) {
    let entries = popup.entries.iter().map(|entry| entry_height(theme, entry));
    let height = entries.sum::<f32>() + 2.0 * PADDING + 2.0;
    let viewport = window.viewport_size();
    let height = px(height).min(viewport.height);
    let left = popup.at.x.min(viewport.width - px(WIDTH)).max(px(0.0));
    let top = popup.at.y.min(viewport.height - height).max(px(0.0));
    (point(left, top), height)
}

/// The libraries with a check box each, next to the entry that opens them. It
/// stays open, to change several.
pub fn render_libraries(
    theme: &Theme,
    popup: &Popup,
    libraries: &[(i64, String)],
    tagging: &Tagging,
    window: &Window,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let viewport = window.viewport_size();
    let (menu, _) = place(theme, popup, window);
    let above = popup
        .entries
        .iter()
        .take_while(|entry| !matches!(entry, Entry::Libraries));
    let above: f32 = above.map(|entry| entry_height(theme, entry)).sum();
    let height = libraries.len() as f32 * theme.row_height + 2.0 * PADDING + 2.0;
    let height = px(height).min(viewport.height);
    let right = menu.x + px(WIDTH - 1.0);
    let left = if right + px(SUBMENU_WIDTH) <= viewport.width {
        right
    } else {
        (menu.x - px(SUBMENU_WIDTH - 1.0)).max(px(0.0))
    };
    let top = (menu.y + px(above)).min(viewport.height - height);
    let hover = rgb(theme.hover.value());
    let rows = libraries.iter().enumerate().map(|(ix, (id, name))| {
        let id = *id;
        div()
            .id(("track-library", ix))
            .flex()
            .flex_none()
            .items_center()
            .h(px(theme.row_height))
            .px(px(8.0))
            .gap(px(6.0))
            .child(check_box(theme, tagging.state(id)))
            .child(div().min_w(px(0.0)).truncate().child(name.clone()))
            .hover(move |style| style.bg(hover))
            .on_click(
                cx.listener(move |root, _: &ClickEvent, _, cx| root.toggle_track_library(id, cx)),
            )
    });
    let rows: Vec<_> = rows.collect();
    div()
        .id("library-submenu")
        .occlude()
        .absolute()
        .left(left)
        .top(top)
        .w(px(SUBMENU_WIDTH))
        .max_h(height)
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .py(px(PADDING))
        .bg(rgb(theme.list_bg.value()))
        .border_1()
        .border_color(rgb(theme.gridline.value()))
        .children(rows)
}

pub fn render(
    theme: &Theme,
    popup: &Popup,
    window: &Window,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let (at, height) = place(theme, popup, window);
    let mut menu = div()
        .id("popup")
        .occlude()
        .absolute()
        .left(at.x)
        .top(at.y)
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
            Entry::Libraries => {
                let hover = rgb(theme.hover.value());
                let open =
                    |root: &mut RootView, cx: &mut Context<RootView>| root.open_library_submenu(cx);
                let row = row()
                    .id(("popup-entry", ix))
                    .justify_between()
                    .child("Libraries")
                    .child("›")
                    .on_mouse_move(cx.listener(move |root, _, _, cx| open(root, cx)))
                    .on_click(cx.listener(move |root, _, _, cx| open(root, cx)));
                menu.child(if popup.libraries_open {
                    row.bg(hover)
                } else {
                    row.hover(move |style| style.bg(hover))
                })
            }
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
