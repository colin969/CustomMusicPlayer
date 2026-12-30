//! Window that offers a common album artist for albums that were split up
//! because their files name different ones, or none.

use core::album_artist::Suggestion;
use core::edit::TrackEdit;
use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, TaskExt,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions, div, px, rgb, size,
};

use super::keys::{Confirm, Dismiss, FocusNext, FocusPrevious};
use super::text_input::TextInput;
use super::widgets::{button, labelled_check};
use super::{APP_ID, FONT_FAMILY, RootView};
use crate::theme::Theme;

const WIDTH: f32 = 560.0;
const HEIGHT: f32 = 420.0;

struct Album {
    suggestion: Suggestion,
    apply: bool,
    artist: Entity<TextInput>,
}

pub struct AlbumArtists {
    root: WeakEntity<RootView>,
    albums: Vec<Album>,
    focus: FocusHandle,
}

pub fn open(root: WeakEntity<RootView>, found: Vec<Suggestion>, cx: &mut App) {
    // The newer list replaces one that is still open.
    for window in cx.windows() {
        if let Some(window) = window.downcast::<AlbumArtists>() {
            window
                .update(cx, |_, window, _| window.remove_window())
                .ok();
        }
    }
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Missing Album Artists".into()),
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
            let albums = found
                .into_iter()
                .map(|suggestion| Album {
                    artist: cx.new(|cx| TextInput::new(suggestion.artist.clone(), cx)),
                    apply: true,
                    suggestion,
                })
                .collect();
            AlbumArtists {
                root,
                albums,
                focus,
            }
        })
    })
    .detach_and_log_err(cx);
}

impl AlbumArtists {
    /// Empty names are left out: they would not join anything.
    fn edits(&self, cx: &App) -> Vec<TrackEdit> {
        self.albums
            .iter()
            .filter(|album| album.apply)
            .flat_map(|album| match album.artist.read(cx).text().trim() {
                "" => Vec::new(),
                artist => album.suggestion.edits(artist),
            })
            .collect()
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let edits = self.edits(cx);
        if edits.is_empty() {
            return;
        }
        self.root
            .update(cx, |root, cx| root.set_album_artists(edits, cx))
            .ok();
        window.remove_window();
    }
}

impl Render for AlbumArtists {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let count = self.edits(cx).len();
        let mut list = div()
            .id("albums")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .bg(rgb(theme.list_bg.value()))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(theme.gridline.value()));
        for (ix, album) in self.albums.iter().enumerate() {
            let suggestion = &album.suggestion;
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .py(px(6.0))
                    .child(
                        labelled_check(
                            &theme,
                            ("album", ix),
                            format!("{} ({} files)", suggestion.album, suggestion.files.len()),
                            album.apply.into(),
                        )
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                let apply = &mut this.albums[ix].apply;
                                *apply = !*apply;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        div()
                            .pl(px(26.0))
                            .pr(px(8.0))
                            .truncate()
                            .opacity(0.6)
                            .child(suggestion.dir.display().to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .pt(px(4.0))
                            .pl(px(26.0))
                            .pr(px(8.0))
                            .child("Album artist")
                            .child(div().flex_1().min_w(px(0.0)).child(album.artist.clone())),
                    ),
            );
        }
        let files = if count == 1 { "file" } else { "files" };
        div()
            .key_context("Dialog")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.save(window, cx)))
            .on_action(|_: &Dismiss, window, _| window.remove_window())
            .on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPrevious, window, cx| window.focus_prev(cx))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.chrome_bg.value()))
            .text_color(rgb(theme.text.value()))
            .font_family(FONT_FAMILY)
            .text_size(px(theme.base_font_size))
            .child(div().flex_none().p(px(8.0)).child(
                "The files of these albums name different album artists, or none, so each \
                 album is shown as several. Set one album artist for all of its files?",
            ))
            .child(list)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .p(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .opacity(0.6)
                            .child(format!("Changes the tags of {count} {files}.")),
                    )
                    .child(
                        button(&theme, "not-now", "Not Now", true)
                            .on_click(|_: &ClickEvent, window, _| window.remove_window()),
                    )
                    .child(button(&theme, "save", "Save to Files", count > 0).on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.save(window, cx)),
                    )),
            )
    }
}
