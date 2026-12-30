//! Left sidebar: Artist / Album facet lists, playlists, the library filter and the album
//! art panel.

use std::rc::Rc;
use std::sync::Arc;

use core::playlists::{Playlist, PlaylistKind};
use core::query::{AlbumFacet, ArtistFacet, FilterState};
use gpui::{
    App, AppContext, ClickEvent, Context, Div, DragMoveEvent, Entity, InteractiveElement,
    IntoElement, ListAlignment, ListState, MouseButton, MouseDownEvent, ObjectFit, ParentElement,
    RenderImage, Stateful, StatefulInteractiveElement, Styled, StyledImage, WeakEntity, Window,
    div, img, list, px, rgb,
};

use super::drag::{DraggedPlaylist, DraggedTracks, Ghost};
use super::keys::{Confirm, Dismiss};
use super::text_input::TextInput;
use super::widgets::check_box;
use super::{RootView, Source};
use crate::theme::Theme;

/// Width of the left sidebar (and of the bottom-left art panel slot).
pub const SIDEBAR_WIDTH: f32 = 268.0;

const HEADER_HEIGHT: f32 = 22.0;
const SECTION_PADDING: f32 = 8.0;
const MAX_PLAYLIST_ROWS: f32 = 5.0;
const MAX_LIBRARY_ROWS: f32 = 6.0;
/// The artist and album lists keep this many rows; the cover shrinks instead.
const MIN_FACET_ROWS: f32 = 3.0;
const ROW_GAP: f32 = 6.0;
const LIST_OVERDRAW: f32 = 160.0;

/// Which filter field a facet list drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FacetKind {
    Artist,
    Album,
}

/// One rendered row in a facet list: the leading "All (N)" row or a facet entry.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FacetRow {
    All { count: usize },
    Entry { id: i64, label: String, count: i64 },
}

fn build_artist_rows(facets: Vec<ArtistFacet>, total: usize) -> Vec<FacetRow> {
    let mut rows = Vec::with_capacity(facets.len() + 1);
    rows.push(FacetRow::All { count: total });
    rows.extend(facets.into_iter().map(|facet| FacetRow::Entry {
        id: facet.id,
        label: facet.name,
        count: facet.count,
    }));
    rows
}

fn build_album_rows(facets: Vec<AlbumFacet>, total: usize) -> Vec<FacetRow> {
    let mut rows = Vec::with_capacity(facets.len() + 1);
    rows.push(FacetRow::All { count: total });
    rows.extend(facets.into_iter().map(|facet| FacetRow::Entry {
        id: facet.id,
        label: facet.title,
        count: facet.count,
    }));
    rows
}

/// The playlist section's contents.
pub(super) struct Playlists<'a> {
    pub list: &'a [Playlist],
    pub open: Source,
    /// Tracks in the queue.
    pub queued: usize,
    pub renaming: Option<(i64, Entity<TextInput>)>,
    /// Where a dragged playlist would land: next to which one, and if below.
    pub drop_line: Option<(i64, bool)>,
}

/// Persistent sidebar state: the facet row models and their virtualized list
/// states. Counts are refreshed from the database whenever the filter changes.
pub struct Sidebar {
    artist_rows: Rc<Vec<FacetRow>>,
    album_rows: Rc<Vec<FacetRow>>,
    artist_list: ListState,
    album_list: ListState,
    libraries: Vec<(i64, String)>,
}

impl Sidebar {
    pub fn new() -> Self {
        Self {
            artist_rows: Rc::new(Vec::new()),
            album_rows: Rc::new(Vec::new()),
            artist_list: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW)),
            album_list: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW)),
            libraries: Vec::new(),
        }
    }

    /// Replaces the facet rows. A list whose rows did not change keeps its
    /// scroll position, so picking an entry does not jump that list to the top.
    pub fn set_facets(
        &mut self,
        artists: Vec<ArtistFacet>,
        artist_total: usize,
        albums: Vec<AlbumFacet>,
        album_total: usize,
    ) {
        let artist_rows = build_artist_rows(artists, artist_total);
        if *self.artist_rows != artist_rows {
            self.artist_list.reset(artist_rows.len());
            self.artist_rows = Rc::new(artist_rows);
        }
        let album_rows = build_album_rows(albums, album_total);
        if *self.album_rows != album_rows {
            self.album_list.reset(album_rows.len());
            self.album_rows = Rc::new(album_rows);
        }
    }

    pub fn set_libraries(&mut self, libraries: Vec<(i64, String)>) {
        self.libraries = libraries;
    }

    pub fn render(
        &self,
        theme: &Theme,
        filter: &FilterState,
        playlists: Playlists,
        cover: Option<Arc<RenderImage>>,
        cx: &mut Context<RootView>,
    ) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        // While a playlist or the queue is shown, the library filter is not in effect.
        let active = playlists.open == Source::Library;

        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .bg(rgb(theme.chrome_bg.value()))
            .border_r_1()
            .border_color(rgb(theme.gridline.value()))
            .child(render_facet_section(
                theme,
                "Artist",
                self.artist_rows.clone(),
                self.artist_list.clone(),
                active.then_some(filter.artist_id),
                FacetKind::Artist,
                weak.clone(),
                false,
            ))
            .child(render_facet_section(
                theme,
                "Album",
                self.album_rows.clone(),
                self.album_list.clone(),
                active.then_some(filter.album_id),
                FacetKind::Album,
                weak,
                true,
            ))
            .child(render_playlists(theme, playlists, cx))
            .child(self.render_libraries(theme, filter, active, cx))
            .child(render_cover_panel(theme, cover))
    }

    /// Checkbox list of libraries. None ticked means no restriction.
    fn render_libraries(
        &self,
        theme: &Theme,
        filter: &FilterState,
        active: bool,
        cx: &mut Context<RootView>,
    ) -> impl IntoElement {
        let mut rows = div()
            .id("library-filter")
            .flex()
            .flex_col()
            .max_h(px(theme.row_height * MAX_LIBRARY_ROWS))
            .overflow_y_scroll()
            .bg(rgb(theme.list_bg.value()))
            .child(
                library_row(
                    theme,
                    0,
                    "All",
                    None,
                    active && filter.library_ids.is_empty(),
                )
                .on_click(cx.listener(|root, _: &ClickEvent, _, cx| {
                    root.apply_filter(|filter| filter.library_ids.clear(), cx)
                })),
            );
        for (ix, (id, name)) in self.libraries.iter().enumerate() {
            let id = *id;
            let checked = filter.library_ids.contains(&id);
            rows = rows.child(
                library_row(theme, ix + 1, name, Some(checked), active && checked).on_click(
                    cx.listener(move |root, _: &ClickEvent, _, cx| {
                        root.apply_filter(|filter| toggle_library(filter, id), cx)
                    }),
                ),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .border_t_1()
            .border_color(rgb(theme.gridline.value()))
            .child(section_header(theme, "Library"))
            .child(rows)
    }
}

fn toggle_library(filter: &mut FilterState, id: i64) {
    match filter.library_ids.iter().position(|other| *other == id) {
        Some(ix) => {
            filter.library_ids.remove(ix);
        }
        None => filter.library_ids.push(id),
    }
}

fn library_row(
    theme: &Theme,
    ix: usize,
    label: &str,
    checkbox: Option<bool>,
    selected: bool,
) -> Stateful<Div> {
    let mut row = div()
        .id(("library-row", ix))
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme.row_height))
        .px(px(SECTION_PADDING))
        .gap(px(ROW_GAP));
    if let Some(checked) = checkbox {
        row = row.child(check_box(theme, checked.into()));
    }
    row = row.child(div().min_w(px(0.0)).truncate().child(label.to_string()));
    if selected {
        row.bg(rgb(theme.selection.value()))
    } else {
        let hover = rgb(theme.hover.value());
        row.hover(move |style| style.bg(hover))
    }
}

/// The queue. Tracks can be dropped on it.
fn render_queue_row(theme: &Theme, playlists: &Playlists, cx: &mut Context<RootView>) -> Div {
    let mut row = div()
        .id("queue-row")
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme.row_height))
        .px(px(SECTION_PADDING))
        .gap(px(ROW_GAP))
        .child(div().flex_1().child("Queue"))
        .child(div().opacity(0.65).child(playlists.queued.to_string()));
    row = if playlists.open == Source::Queue {
        row.bg(rgb(theme.selection.value()))
    } else {
        let hover = rgb(theme.hover.value());
        row.hover(move |style| style.bg(hover))
    };
    let target = rgb(theme.selection.value());
    div().flex_none().bg(rgb(theme.list_bg.value())).child(
        row.drag_over::<DraggedTracks>(move |style, _, _, _| style.bg(target))
            .on_drop(cx.listener(|root, _: &DraggedTracks, _, cx| root.drop_on_queue(cx)))
            .on_click(
                cx.listener(|root, _: &ClickEvent, _, cx| root.toggle_source(Source::Queue, cx)),
            ),
    )
}

/// The queue and the playlists, with a button to add one. Clicking a row shows
/// that list, clicking it again goes back to the library.
fn render_playlists(
    theme: &Theme,
    playlists: Playlists,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let hover = rgb(theme.hover.value());
    let queue = render_queue_row(theme, &playlists, cx);
    let mut rows = div()
        .id("playlists")
        .flex()
        .flex_col()
        .max_h(px(theme.row_height * MAX_PLAYLIST_ROWS))
        .overflow_y_scroll()
        .bg(rgb(theme.list_bg.value()));
    for (ix, playlist) in playlists.list.iter().enumerate() {
        let id = playlist.id;
        if let Some((_, input)) = playlists.renaming.as_ref().filter(|(p, _)| *p == id) {
            rows = rows.child(
                div()
                    .key_context("Dialog")
                    .flex_none()
                    .h(px(theme.row_height))
                    .on_action(cx.listener(|root, _: &Confirm, window, cx| {
                        root.finish_renaming(true, window, cx)
                    }))
                    .on_action(cx.listener(|root, _: &Dismiss, window, cx| {
                        root.finish_renaming(false, window, cx)
                    }))
                    .child(input.clone()),
            );
            continue;
        }
        let mut row = div()
            .id(("playlist-row", ix))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(theme.row_height))
            .px(px(SECTION_PADDING))
            .gap(px(ROW_GAP))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .child(playlist.name.clone()),
            );
        if playlist.kind == PlaylistKind::Dynamic {
            row = row.child(div().flex_none().opacity(0.65).child("auto"));
        }
        row = if playlists.open == Source::Playlist(id) {
            row.bg(rgb(theme.selection.value()))
        } else {
            row.hover(move |style| style.bg(hover))
        };
        if let Some((_, below)) = playlists.drop_line.filter(|(target, _)| *target == id) {
            let mark = div()
                .absolute()
                .left_0()
                .right_0()
                .h(px(2.0))
                .bg(rgb(theme.accent.value()));
            row = row.child(if below { mark.bottom_0() } else { mark.top_0() });
        }
        if playlist.kind == PlaylistKind::Manual {
            let target = rgb(theme.selection.value());
            row =
                row.drag_over::<DraggedTracks>(move |style, _, _, _| style.bg(target))
                    .on_drop(cx.listener(move |root, _: &DraggedTracks, _, cx| {
                        root.drop_on_playlist(id, cx)
                    }));
        }
        let name = playlist.name.clone();
        let weak = cx.weak_entity();
        row = row
            .on_drag(DraggedPlaylist(id), move |_, offset, _, cx| {
                weak.update(cx, |root, cx| root.follow_drag(cx)).ok();
                cx.new(|_| Ghost::new(name.clone(), offset))
            })
            .on_drag_move(cx.listener(
                move |root, event: &DragMoveEvent<DraggedPlaylist>, _, cx| {
                    let pointer = event.event.position;
                    if event.bounds.contains(&pointer) {
                        root.drag_over_playlist(id, pointer.y > event.bounds.center().y, cx)
                    }
                },
            ))
            .on_drop(cx.listener(|root, dragged: &DraggedPlaylist, _, cx| {
                root.drop_playlist(dragged.0, cx)
            }));
        rows = rows.child(
            row.on_click(cx.listener(move |root, _: &ClickEvent, _, cx| {
                root.toggle_source(Source::Playlist(id), cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |root, event: &MouseDownEvent, _, cx| {
                    root.playlist_menu(id, event.position, cx)
                }),
            ),
        );
    }
    let add = div()
        .id("add-playlist")
        .flex()
        .items_center()
        .justify_center()
        .size(px(18.0))
        .child("+")
        .hover(move |style| style.bg(hover))
        .on_click(cx.listener(|root, event: &ClickEvent, _, cx| {
            root.new_playlist_menu(event.position(), cx)
        }));
    div()
        .flex()
        .flex_col()
        .flex_none()
        .border_t_1()
        .border_color(rgb(theme.gridline.value()))
        .child(
            section_header(theme, "Playlists")
                .justify_between()
                .child(add),
        )
        .child(queue)
        .child(rows)
}

/// Square panel at the bottom showing the cover of the playing track, or of
/// the selected one when nothing plays. Smaller if there is not enough room.
fn render_cover_panel(theme: &Theme, cover: Option<Arc<RenderImage>>) -> impl IntoElement {
    let panel = div()
        .flex_shrink(1.0)
        .w_full()
        .h(px(SIDEBAR_WIDTH))
        .min_h(px(0.0))
        .overflow_hidden()
        .border_t_1()
        .border_color(rgb(theme.gridline.value()))
        .bg(rgb(theme.list_bg.value()));
    match cover {
        Some(cover) => panel.child(img(cover).size_full().object_fit(ObjectFit::Contain)),
        None => panel,
    }
}

impl Default for Sidebar {
    fn default() -> Self {
        Self::new()
    }
}

fn section_header(theme: &Theme, title: &'static str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(HEADER_HEIGHT))
        .px(px(SECTION_PADDING))
        .bg(rgb(theme.chrome_bg.value()))
        .border_b_1()
        .border_color(rgb(theme.gridline.value()))
        .text_color(rgb(theme.text.value()))
        .text_size(px(theme.base_font_size))
        .child(title)
}

fn render_facet_section(
    theme: &Theme,
    title: &'static str,
    rows: Rc<Vec<FacetRow>>,
    list_state: ListState,
    selected: Option<Option<i64>>,
    kind: FacetKind,
    weak: WeakEntity<RootView>,
    border_top: bool,
) -> Div {
    let row_theme = theme.clone();
    let mut section = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(HEADER_HEIGHT + theme.row_height * MIN_FACET_ROWS))
        .child(section_header(theme, title));
    if border_top {
        section = section
            .border_t_1()
            .border_color(rgb(theme.gridline.value()));
    }

    section.child(
        div()
            .relative()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .bg(rgb(theme.list_bg.value()))
            .child(
                list(list_state, move |ix, _window, _cx| match rows.get(ix) {
                    Some(row) => {
                        render_facet_row(&row_theme, ix, row, selected, kind, weak.clone())
                            .into_any_element()
                    }
                    None => div().into_any_element(),
                })
                .size_full(),
            ),
    )
}

fn render_facet_row(
    theme: &Theme,
    ix: usize,
    row: &FacetRow,
    selected: Option<Option<i64>>,
    kind: FacetKind,
    weak: WeakEntity<RootView>,
) -> impl IntoElement {
    let (value, label, count, is_selected) = match row {
        FacetRow::All { count } => (None, format!("All ({count})"), None, selected == Some(None)),
        FacetRow::Entry { id, label, count } => (
            Some(*id),
            label.clone(),
            Some(*count),
            selected == Some(Some(*id)),
        ),
    };

    let id_prefix = match kind {
        FacetKind::Artist => "artist-facet-row",
        FacetKind::Album => "album-facet-row",
    };

    let mut row_div = div()
        .id((id_prefix, ix))
        .flex()
        .items_center()
        .h(px(theme.row_height))
        .w_full()
        .px(px(SECTION_PADDING))
        .gap(px(ROW_GAP))
        .text_color(rgb(theme.text.value()))
        .text_size(px(theme.base_font_size))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(label),
        );
    if let Some(count) = count {
        row_div = row_div.child(div().flex_none().opacity(0.65).child(count.to_string()));
    }

    if is_selected {
        row_div = row_div.bg(rgb(theme.selection.value()));
    } else {
        let hover_bg = rgb(theme.hover.value());
        row_div = row_div.hover(move |style| style.bg(hover_bg));
    }

    row_div.on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
        weak.update(cx, |root, cx| {
            root.apply_filter(
                |filter| match kind {
                    FacetKind::Artist => filter.artist_id = value,
                    FacetKind::Album => filter.album_id = value,
                },
                cx,
            );
        })
        .ok();
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artist_rows_start_with_all_and_keep_live_counts() {
        let rows = build_artist_rows(
            vec![
                ArtistFacet {
                    id: 1,
                    name: "Artist A".into(),
                    count: 3,
                },
                ArtistFacet {
                    id: 2,
                    name: "Artist B".into(),
                    count: 2,
                },
            ],
            5,
        );
        assert_eq!(
            rows,
            vec![
                FacetRow::All { count: 5 },
                FacetRow::Entry {
                    id: 1,
                    label: "Artist A".into(),
                    count: 3,
                },
                FacetRow::Entry {
                    id: 2,
                    label: "Artist B".into(),
                    count: 2,
                },
            ]
        );
    }

    #[test]
    fn album_rows_start_with_all_and_keep_live_counts() {
        let rows = build_album_rows(
            vec![AlbumFacet {
                id: 10,
                title: "Album X".into(),
                count: 4,
            }],
            4,
        );
        assert_eq!(
            rows,
            vec![
                FacetRow::All { count: 4 },
                FacetRow::Entry {
                    id: 10,
                    label: "Album X".into(),
                    count: 4,
                },
            ]
        );
    }

    #[test]
    fn toggling_libraries_adds_and_removes_them() {
        let mut filter = FilterState::default();
        toggle_library(&mut filter, 3);
        toggle_library(&mut filter, 1);
        assert_eq!(filter.library_ids, [3, 1]);
        toggle_library(&mut filter, 3);
        assert_eq!(filter.library_ids, [1]);
    }

    #[test]
    fn empty_facets_still_show_the_all_row() {
        assert_eq!(
            build_artist_rows(Vec::new(), 0),
            vec![FacetRow::All { count: 0 }]
        );
        assert_eq!(
            build_album_rows(Vec::new(), 0),
            vec![FacetRow::All { count: 0 }]
        );
    }
}
