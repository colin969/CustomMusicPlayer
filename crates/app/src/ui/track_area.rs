//! Album-grouped virtualized track table.
//!
//! Tracks are flattened into album heading, track and filler rows, then
//! rendered with GPUI's variable-height virtualized `list` (the data-table
//! pattern): only the visible rows are built and laid out.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use core::query::{Sort, SortKey, TrackRow};
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Div, Entity, InteractiveElement, IntoElement,
    ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent, ObjectFit, ParentElement,
    Pixels, Point, RenderImage, SharedString, Stateful, StatefulInteractiveElement, Styled,
    StyledImage, WeakEntity, Window, div, img, list, point, px, rgb, svg,
};

use super::RootView;
use super::art::ArtCache;
use super::drag::{DraggedTracks, DropLine, Ghost};

use crate::theme::Theme;

/// Column widths: text columns share the spare width by weight, numeric ones
/// are fixed and right-aligned.
#[derive(Clone, Copy)]
enum Column {
    Text(f32),
    Number(f32),
}

const COL_ARTIST: Column = Column::Text(3.0);
const COL_NUMBER: Column = Column::Number(40.0);
const COL_TITLE: Column = Column::Text(5.0);
const COL_ALBUM: Column = Column::Text(3.0);
/// Title and album together.
const COL_TITLE_WIDE: Column = Column::Text(8.0);
const COL_YEAR: Column = Column::Number(52.0);
const COL_BITRATE: Column = Column::Number(80.0);
const COL_LENGTH: Column = Column::Number(68.0);

/// Album art size, and the column left of the track rows that holds it.
const ART_SIZE: f32 = 150.0;
const ART_INSET: f32 = 9.0;
const ART_COLUMN: f32 = ART_INSET * 2.0 + ART_SIZE;
const COL_ART: Column = Column::Number(ART_COLUMN);
/// Space below the art before the next album.
const GROUP_GAP: f32 = 10.0;

/// Room right of the last column so the scrollbar does not cover it.
const SCROLLBAR_GUTTER: f32 = 12.0;
const SCROLLBAR_WIDTH: f32 = 8.0;
const SCROLLBAR_MIN_THUMB: f32 = 24.0;
const LIST_OVERDRAW: f32 = 160.0;

fn format_duration(duration_ms: Option<i64>) -> String {
    let total_seconds = duration_ms.unwrap_or(0).max(0) / 1000;
    format!("{}:{:02}", total_seconds / 60, total_seconds % 60)
}

fn format_bitrate(bitrate: Option<i64>) -> String {
    match bitrate {
        Some(kbps) if kbps > 0 => format!("{kbps} kbps"),
        _ => String::new(),
    }
}

/// "album artist / album title" heading shown on each album group header row.
fn group_heading(album_artists: &str, album_title: &str) -> String {
    let artists = album_artists.trim();
    let title = album_title.trim();
    match (artists.is_empty(), title.is_empty()) {
        (true, true) => String::new(),
        (false, true) => artists.to_string(),
        (true, false) => title.to_string(),
        (false, false) => format!("{artists} / {title}"),
    }
}

#[derive(Debug, Clone, PartialEq)]
enum TableRow {
    /// Album heading.
    Group {
        heading: String,
        /// Index of its first track in the query result.
        first: usize,
    },
    Track {
        id: i64,
        /// Position in the query result.
        index: usize,
        art: ArtSource,
        /// Position within the album group; selects the art slice to draw.
        group_ix: usize,
        artist: String,
        number: String,
        title: String,
        album: String,
        year: String,
        bitrate: String,
        length: String,
    },
    /// Space after an album whose rows are shorter than its art.
    Filler { art: ArtSource, track_count: usize },
}

/// Where an album's cover comes from: any one of its tracks.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ArtSource {
    pub album_id: i64,
    pub track_path: SharedString,
}

impl ArtSource {
    pub fn of(track: &TrackRow) -> Self {
        Self {
            album_id: track.album_id.unwrap_or_default(),
            track_path: track.path.clone().into(),
        }
    }
}

/// Height the art still needs below `track_count` rows.
fn filler_height(track_count: usize, row_height: f32) -> f32 {
    (ART_SIZE + GROUP_GAP - track_count as f32 * row_height).max(0.0)
}

/// Flattens query rows into album group headers followed by their track rows.
/// Input is ordered by album, so groups are formed from consecutive rows.
/// Without `by_album` there are only track rows.
fn build_rows(tracks: &[TrackRow], by_album: bool) -> Vec<TableRow> {
    let mut rows = Vec::new();
    let mut current_group: Option<(Option<i64>, String, String)> = None;
    let mut group_ix = 0;
    let mut art: Option<ArtSource> = None;

    for (ix, track) in tracks.iter().enumerate() {
        let key = (
            track.album_id,
            track.album_title.clone(),
            track.album_artists.clone(),
        );
        if by_album && current_group.as_ref() != Some(&key) {
            if let Some(art) = art.take() {
                rows.push(TableRow::Filler {
                    art,
                    track_count: group_ix,
                });
            }
            group_ix = 0;
            rows.push(TableRow::Group {
                heading: group_heading(
                    track
                        .album_artists_english
                        .as_ref()
                        .unwrap_or(&track.album_artists),
                    &track.album_title,
                ),
                first: ix,
            });
            current_group = Some(key);
        }

        let artist = if track.artists.is_empty() {
            track.album_artists.clone()
        } else {
            track.artists.clone()
        };
        let number = track
            .track_number
            .map(|n| format!("{n:02}"))
            .unwrap_or_default();
        let year = track.year.map(|y| y.to_string()).unwrap_or_default();

        rows.push(TableRow::Track {
            id: track.id,
            index: ix,
            art: art.get_or_insert_with(|| ArtSource::of(track)).clone(),
            group_ix,
            artist,
            number,
            title: track.title.clone(),
            album: track.album_title.clone(),
            year,
            bitrate: format_bitrate(track.bitrate),
            length: format_duration(track.duration_ms),
        });
        group_ix += 1;
    }
    if let Some(art) = art.filter(|_| by_album) {
        rows.push(TableRow::Filler {
            art,
            track_count: group_ix,
        });
    }

    rows
}

fn cell(theme: &Theme, text: impl Into<SharedString>, column: Column) -> Div {
    let cell = div()
        .flex()
        .items_center()
        .h_full()
        .min_w(px(0.0))
        .px(px(4.0))
        .text_size(px(theme.base_font_size));
    let label = div().min_w(px(0.0)).truncate().child(text.into());
    match column {
        Column::Text(weight) => cell.flex_basis(px(0.0)).flex_grow(weight),
        Column::Number(width) => cell.flex_none().w(px(width)).justify_end(),
    }
    .child(label)
}

fn header_cell(theme: &Theme, text: impl Into<SharedString>, column: Column) -> Div {
    cell(theme, text, column)
        .border_l_1()
        .border_color(rgb(theme.gridline.value()))
}

/// A header that sorts the albums when clicked, with an arrow if they are
/// sorted by it.
fn sort_header(ctx: &RowContext, text: &'static str, column: Column, by: SortKey) -> Stateful<Div> {
    let theme = &ctx.theme;
    let root = ctx.root.clone();
    let arrow = (ctx.sort.by == by).then(|| {
        svg()
            .path(if ctx.sort.descending {
                "icons/opened.svg"
            } else {
                "icons/up.svg"
            })
            .flex_none()
            .ml(px(3.0))
            .size(px(8.0))
            .text_color(rgb(theme.text.value()))
    });
    header_cell(theme, text, column)
        .children(arrow)
        .id(text)
        .hover(|style| style.bg(rgb(theme.hover.value())))
        .on_click(move |_, _, cx| {
            root.update(cx, |root, cx| root.sort_by(by, cx)).ok();
        })
}

/// The part of the album art that starts `offset` px down and falls within
/// this row. Each row clips its own slice, so the art spans rows while every
/// row stays independently virtualized.
fn art_slice(theme: &Theme, cover: Option<Arc<RenderImage>>, offset: f32) -> Div {
    let slot = div()
        .relative()
        .flex_none()
        .w(px(ART_COLUMN))
        .h_full()
        .overflow_hidden();
    if offset >= ART_SIZE {
        return slot;
    }
    let frame = div()
        .absolute()
        .top(px(-offset))
        .left(px(ART_INSET))
        .size(px(ART_SIZE));
    slot.child(match cover {
        Some(cover) => frame.child(img(cover).size_full().object_fit(ObjectFit::Contain)),
        None => frame
            .bg(rgb(theme.chrome_bg.value()))
            .border_1()
            .border_color(rgb(theme.gridline.value())),
    })
}

/// What the rows need besides their own data.
#[derive(Clone)]
pub(super) struct RowContext {
    pub theme: Theme,
    pub root: WeakEntity<RootView>,
    pub art: Entity<ArtCache>,
    pub selected: Rc<HashSet<i64>>,
    pub playing: Option<i64>,
    pub sort: Sort,
    /// Dragged tracks can be dropped between the rows.
    pub reorder: bool,
    pub drop_line: Option<DropLine>,
}

/// Width of the album art column, if there is one.
fn art_column(by_album: bool) -> f32 {
    if by_album { ART_COLUMN } else { 0.0 }
}

/// The title and album cells. Under album headings the title takes the album's
/// space as well.
fn title_cells(
    by_album: bool,
    title: impl Into<SharedString>,
    album: impl Into<SharedString>,
    cell: impl Fn(SharedString, Column) -> Div,
) -> impl Iterator<Item = Div> {
    let (title_column, album) = if by_album {
        (COL_TITLE_WIDE, None)
    } else {
        (COL_TITLE, Some(cell(album.into(), COL_ALBUM)))
    };
    std::iter::once(cell(title.into(), title_column)).chain(album)
}

fn render_row(
    ctx: &RowContext,
    by_album: bool,
    ix: usize,
    row: &TableRow,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = &ctx.theme;
    let mut slice = |source: &ArtSource, offset: f32| {
        let cover = if offset < ART_SIZE {
            let pixels = (ART_SIZE * window.scale_factor()).ceil() as u32;
            ctx.art.update(cx, |art, cx| art.get(source, pixels, cx))
        } else {
            None
        };
        art_slice(theme, cover, offset)
    };
    let line = div().flex().flex_row().flex_none().items_center().w_full();
    match row {
        TableRow::Group { heading, first } => {
            let first = *first;
            let root = ctx.root.clone();
            let drag_root = ctx.root.clone();
            line.h(px(theme.row_height))
                .pl(px(4.0))
                .pr(px(SCROLLBAR_GUTTER))
                .gap(px(8.0))
                .id(("album-heading", ix))
                .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                    root.update(cx, |root, cx| root.click_group(first, cx)).ok();
                })
                .on_drag(DraggedTracks, move |_, offset, _, cx| {
                    let label = drag_root.update(cx, |root, cx| root.drag_group(first, cx));
                    cx.new(|_| Ghost::new(label.unwrap_or_default(), offset))
                })
                .child(div().min_w(px(0.0)).truncate().child(heading.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(16.0))
                        .h(px(1.0))
                        .bg(rgb(theme.text.value()))
                        .opacity(0.6),
                )
                .into_any_element()
        }
        TableRow::Track {
            id,
            art,
            group_ix,
            artist,
            number,
            title,
            album,
            year,
            bitrate,
            length,
            ..
        } => {
            let id = *id;
            let root = ctx.root.clone();
            let menu_root = ctx.root.clone();
            let drag_root = ctx.root.clone();
            let mut cells = div()
                .id(("track-row", ix))
                .flex()
                .flex_row()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .text_color(rgb(if ctx.playing == Some(id) {
                    theme.accent.value()
                } else {
                    theme.text.value()
                }))
                .on_click(move |event: &ClickEvent, _, cx: &mut App| {
                    let play = event.click_count() == 2;
                    root.update(cx, |root, cx| {
                        root.click_track(id, event.modifiers(), play, cx)
                    })
                    .ok();
                })
                .on_drag(DraggedTracks, move |_, offset, _, cx| {
                    let label = drag_root.update(cx, |root, cx| root.drag_track(id, cx));
                    cx.new(|_| Ghost::new(label.unwrap_or_default(), offset))
                })
                .on_mouse_down(MouseButton::Right, move |event, _, cx: &mut App| {
                    menu_root
                        .update(cx, |root, cx| root.track_menu(id, event.position, cx))
                        .ok();
                });
            cells = if ctx.selected.contains(&id) {
                cells.bg(rgb(theme.selection.value()))
            } else {
                let hover = rgb(theme.hover.value());
                cells.hover(move |style| style.bg(hover))
            };
            let cells = cells
                .child(cell(theme, artist.clone(), COL_ARTIST))
                .child(cell(theme, number.clone(), COL_NUMBER))
                .children(title_cells(
                    by_album,
                    title.clone(),
                    album.clone(),
                    |text, column| cell(theme, text, column),
                ))
                .child(cell(theme, year.clone(), COL_YEAR))
                .child(cell(theme, bitrate.clone(), COL_BITRATE))
                .child(cell(theme, length.clone(), COL_LENGTH));
            let art = by_album.then(|| slice(art, *group_ix as f32 * theme.row_height));
            let mut line = line
                .relative()
                .h(px(theme.row_height))
                .pr(px(SCROLLBAR_GUTTER))
                .children(art)
                .child(cells);
            if let Some(drop) = ctx.drop_line.filter(|drop| drop.row == ix) {
                let mark = div()
                    .absolute()
                    .left(px(art_column(by_album)))
                    .right(px(SCROLLBAR_GUTTER))
                    .h(px(2.0))
                    .bg(rgb(theme.accent.value()));
                line = line.child(if drop.below {
                    mark.bottom_0()
                } else {
                    mark.top_0()
                });
            }
            line.into_any_element()
        }
        TableRow::Filler { art, track_count } => line
            .h(px(filler_height(*track_count, theme.row_height)))
            .child(slice(art, *track_count as f32 * theme.row_height))
            .into_any_element(),
    }
}

/// Persistent state for the grouped track table: the flattened row model and
/// the virtualized list's scroll/measurement state.
pub struct TrackTable {
    rows: Rc<Vec<TableRow>>,
    /// Tracks are shown under album headings with art, not one by one.
    by_album: bool,
    list_state: ListState,
}

impl TrackTable {
    pub fn new() -> Self {
        Self {
            rows: Rc::new(Vec::new()),
            by_album: true,
            list_state: ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW)),
        }
    }

    /// Rebuilds the grouped row model. `keep_scroll` if the same list is shown
    /// again after a change.
    pub fn set_tracks(&mut self, tracks: &[TrackRow], by_album: bool, keep_scroll: bool) {
        let top = self.list_state.logical_scroll_top();
        self.by_album = by_album;
        self.rows = Rc::new(build_rows(tracks, by_album));
        self.list_state.reset(self.rows.len());
        if keep_scroll && top.item_ix < self.rows.len() {
            self.list_state.scroll_to(top);
        }
    }

    /// Where tracks dropped at `pointer` would go, if it is over the table.
    pub fn drop_line(&self, pointer: Point<Pixels>) -> Option<DropLine> {
        if !self.list_state.viewport_bounds().contains(&pointer) {
            return None;
        }
        let after = |row: usize| match self.rows.get(row) {
            Some(TableRow::Track { index, .. }) => Some(DropLine {
                row,
                below: true,
                to: index + 1,
            }),
            _ => None,
        };
        for row in self.list_state.logical_scroll_top().item_ix..self.rows.len() {
            let bounds = self.list_state.bounds_for_item(row)?;
            if pointer.y >= bounds.bottom() {
                continue;
            }
            return match &self.rows[row] {
                TableRow::Group { first, .. } => Some(DropLine {
                    row: row + 1,
                    below: false,
                    to: *first,
                }),
                TableRow::Track { index, .. } if pointer.y < bounds.center().y => Some(DropLine {
                    row,
                    below: false,
                    to: *index,
                }),
                TableRow::Track { .. } => after(row),
                TableRow::Filler { .. } => after(row.checked_sub(1)?),
            };
        }
        // Below everything. The last row of an album is filler.
        after(
            self.rows
                .len()
                .checked_sub(1 + usize::from(self.by_album))?,
        )
    }

    /// The table row at the height of `pointer`, or the number of rows if it is
    /// below everything. `None` where the rows are not laid out.
    fn row_at(&self, y: Pixels) -> Option<usize> {
        for row in self.list_state.logical_scroll_top().item_ix..self.rows.len() {
            if y < self.list_state.bounds_for_item(row)?.bottom() {
                return Some(row);
            }
        }
        Some(self.rows.len())
    }

    /// Whether `pointer` is on the album art or a gap, where nothing can be
    /// clicked.
    pub fn is_empty_space(&self, pointer: Point<Pixels>) -> bool {
        let view = self.list_state.viewport_bounds();
        if !view.contains(&pointer) {
            return false;
        }
        match self.row_at(pointer.y).map(|row| self.rows.get(row)) {
            Some(Some(TableRow::Group { .. })) | None => false,
            Some(Some(TableRow::Track { .. })) => {
                pointer.x < view.left() + px(art_column(self.by_album))
            }
            Some(Some(TableRow::Filler { .. }) | None) => true,
        }
    }

    /// The track at the height of `pointer`, as a range of indexes. Between
    /// tracks it is empty. Heights outside the table count as its edges.
    pub fn tracks_at(&self, pointer: Point<Pixels>) -> Option<Range<usize>> {
        let view = self.list_state.viewport_bounds();
        let y = pointer.y.min(view.bottom() - px(1.0)).max(view.top());
        let row = self.row_at(y)?;
        // Headings and fillers are between the tracks around them.
        let before = |row: usize| {
            let index = self.rows[..row].iter().rev().find_map(|row| match row {
                TableRow::Track { index, .. } => Some(index + 1),
                _ => None,
            });
            index.unwrap_or(0)
        };
        Some(match self.rows.get(row) {
            Some(TableRow::Track { index, .. }) => *index..index + 1,
            _ => before(row)..before(row),
        })
    }

    /// `pointer`, moved into the table if it is outside.
    pub fn clamp(&self, pointer: Point<Pixels>) -> Point<Pixels> {
        let view = self.list_state.viewport_bounds();
        point(pointer.x, pointer.y.max(view.top()).min(view.bottom()))
    }

    /// Scrolls a little if `pointer` is near the upper or lower edge.
    pub fn scroll_near_edge(&self, pointer: Point<Pixels>, edge: Pixels) -> bool {
        let bounds = self.list_state.viewport_bounds();
        let distance = if pointer.y < bounds.top() + edge {
            pointer.y - bounds.top() - edge
        } else if pointer.y > bounds.bottom() - edge {
            pointer.y - bounds.bottom() + edge
        } else {
            return false;
        };
        // Faster towards the edge.
        self.list_state.scroll_by(distance * 0.4);
        true
    }

    /// Scrolls as little as needed to show a track.
    pub fn reveal(&self, track: usize) {
        let row = self
            .rows
            .iter()
            .position(|row| matches!(row, TableRow::Track { index, .. } if *index == track));
        let Some(row) = row else {
            return;
        };
        let above = row <= self.list_state.logical_scroll_top().item_ix;
        if !above && self.list_state.bounds_for_item(row).is_none() {
            // Far away, where row heights are not known yet.
            self.list_state.scroll_to(ListOffset {
                item_ix: row.saturating_sub(5),
                offset_in_item: px(0.0),
            });
            return;
        }
        self.list_state.scroll_to_reveal_item(row);
        // With its album heading.
        if self.by_album && matches!(self.rows[row], TableRow::Track { group_ix: 0, .. }) {
            self.list_state.scroll_to_reveal_item(row - 1);
        }
    }

    /// How many tracks are on screen, less one so that pages overlap.
    pub fn page(&self) -> usize {
        let view = self.list_state.viewport_bounds();
        let first = self.list_state.logical_scroll_top().item_ix;
        let tracks = (first..self.rows.len())
            .map_while(|row| Some((row, self.list_state.bounds_for_item(row)?)))
            .take_while(|(_, bounds)| bounds.bottom() <= view.bottom())
            .filter(|(row, _)| matches!(self.rows[*row], TableRow::Track { .. }))
            .count();
        tracks.saturating_sub(1).max(1)
    }

    fn scrollbar(&self, theme: &Theme) -> Option<Div> {
        let viewport_height = self.list_state.viewport_bounds().size.height;
        let max_offset = self.list_state.max_offset_for_scrollbar().y;
        if viewport_height <= px(0.0) || max_offset <= px(0.0) {
            return None;
        }

        let current_offset =
            (-self.list_state.scroll_px_offset_for_scrollbar().y).clamp(px(0.0), max_offset);
        let fraction = current_offset / max_offset;
        let total_height = viewport_height + max_offset;
        let thumb_height = (viewport_height * (viewport_height / total_height))
            .max(px(SCROLLBAR_MIN_THUMB))
            .min(viewport_height);
        let thumb_top = (viewport_height - thumb_height) * fraction;

        Some(
            div()
                .absolute()
                .top(thumb_top)
                .right(px(2.0))
                .w(px(SCROLLBAR_WIDTH))
                .h(thumb_height)
                .bg(rgb(theme.gridline.value())),
        )
    }

    pub fn render(&self, ctx: RowContext, empty: &'static str) -> impl IntoElement {
        let theme = &ctx.theme.clone();
        let root = ctx.root.clone();
        let reorder = ctx.reorder;
        // Playlists and the queue have an order of their own.
        let sortable = |text, column, by| {
            if self.by_album {
                sort_header(&ctx, text, column, by).into_any_element()
            } else {
                header_cell(theme, text, column).into_any_element()
            }
        };
        let album = self.by_album.then(|| {
            // Above the art, in line with its left edge.
            sort_header(&ctx, "Album", COL_ART, SortKey::Album)
                .justify_start()
                .border_l_0()
                .pl(px(ART_INSET))
        });
        let header = div()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .h(px(theme.row_height + 2.0))
            .w_full()
            .bg(rgb(theme.chrome_bg.value()))
            .border_b_1()
            .border_color(rgb(theme.gridline.value()))
            .text_color(rgb(theme.text.value()))
            .text_size(px(theme.base_font_size))
            .pr(px(SCROLLBAR_GUTTER))
            .children(album)
            .child(sortable("Artist", COL_ARTIST, SortKey::Artist))
            .child(header_cell(theme, "#", COL_NUMBER))
            .children(title_cells(
                self.by_album,
                "Title",
                "Album",
                |text, column| header_cell(theme, text, column),
            ))
            .child(sortable("Year", COL_YEAR, SortKey::Year))
            .child(header_cell(theme, "Bit rate", COL_BITRATE))
            .child(header_cell(theme, "Length", COL_LENGTH));

        let body = if self.rows.is_empty() {
            div()
                .flex()
                .flex_1()
                .min_h(px(0.0))
                .items_center()
                .justify_center()
                .text_color(rgb(theme.text.value()))
                .text_size(px(theme.base_font_size))
                .opacity(0.55)
                .child(empty)
        } else {
            let rows = self.rows.clone();
            let by_album = self.by_album;
            let select_root = root.clone();
            let mut body = div()
                .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
                    let (pointer, modifiers) = (event.position, event.modifiers);
                    select_root
                        .update(cx, |root, cx| root.start_band(pointer, modifiers, cx))
                        .ok();
                })
                .relative()
                .flex()
                .flex_1()
                .min_h(px(0.0))
                .overflow_hidden()
                .child(
                    list(self.list_state.clone(), move |ix, window, cx| {
                        match rows.get(ix) {
                            Some(row) => render_row(&ctx, by_album, ix, row, window, cx),
                            None => div().into_any_element(),
                        }
                    })
                    .size_full(),
                );
            if let Some(bar) = self.scrollbar(theme) {
                body = body.child(bar);
            }
            if reorder {
                let drop_root = root.clone();
                body = body
                    .on_drag_move::<DraggedTracks>(move |event, _, cx| {
                        let pointer = event.event.position;
                        root.update(cx, |root, cx| root.drag_over_table(pointer, cx))
                            .ok();
                    })
                    .on_drop::<DraggedTracks>(move |_, _, cx| {
                        drop_root.update(cx, |root, cx| root.drop_in_table(cx)).ok();
                    });
            }
            body
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .bg(rgb(theme.list_bg.value()))
            .child(header)
            .child(body)
    }
}

impl Default for TrackTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(
        id: i64,
        album_id: i64,
        album: &str,
        artists: &str,
        track_number: Option<i32>,
    ) -> TrackRow {
        TrackRow {
            id,
            path: String::new(),
            dir: String::new(),
            filename: String::new(),
            album_id: Some(album_id),
            title: format!("Title {id}"),
            track_number,
            total_tracks: None,
            disc_number: None,
            total_discs: None,
            year: Some(2024),
            genre: None,
            composer: None,
            performer: None,
            comment: None,
            bitrate: Some(1000),
            sample_rate: None,
            channels: None,
            duration_ms: Some(65_000),
            codec: None,
            song_gain_db: None,
            album_gain_db: None,
            mtime_ms: None,
            size_bytes: None,
            missing: false,
            added_at: 0,
            updated_at: 0,
            album_title: album.to_string(),
            album_artists: "Album Artist".to_string(),
            album_artists_english: None,
            artists: artists.to_string(),
            gain_db: 0.0,
        }
    }

    #[test]
    fn groups_tracks_by_album_with_header_rows() {
        let tracks = vec![
            sample_track(1, 10, "Album A", "Artist A", Some(1)),
            sample_track(2, 10, "Album A", "Artist A", Some(2)),
            sample_track(3, 11, "Album B", "Artist B", Some(1)),
        ];
        let rows = build_rows(&tracks, true);
        assert_eq!(rows.len(), 7);
        assert!(
            matches!(&rows[0], TableRow::Group { heading, .. } if heading == "Album Artist / Album A")
        );
        assert!(matches!(&rows[1], TableRow::Track { number, .. } if number == "01"));
        assert!(matches!(&rows[2], TableRow::Track { number, .. } if number == "02"));
        assert!(matches!(&rows[3], TableRow::Filler { track_count: 2, .. }));
        assert!(
            matches!(&rows[4], TableRow::Group { heading, .. } if heading == "Album Artist / Album B")
        );
        // The art slice restarts with each album.
        assert!(matches!(&rows[5], TableRow::Track { group_ix: 0, .. }));
        assert!(matches!(&rows[6], TableRow::Filler { track_count: 1, .. }));
    }

    #[test]
    fn a_flat_list_has_only_track_rows() {
        let tracks = vec![
            sample_track(1, 10, "Album A", "Artist A", Some(1)),
            sample_track(2, 11, "Album B", "Artist B", Some(1)),
        ];
        let rows = build_rows(&tracks, false);
        assert_eq!(rows.len(), 2);
        assert!(matches!(&rows[1], TableRow::Track { index: 1, album, .. } if album == "Album B"));
    }

    #[test]
    fn track_rows_carry_the_seven_columns() {
        let tracks = vec![sample_track(1, 10, "Album A", "Artist A", Some(3))];
        let rows = build_rows(&tracks, true);
        let TableRow::Track {
            artist,
            number,
            title,
            album,
            year,
            bitrate,
            length,
            ..
        } = &rows[1]
        else {
            panic!("expected track row");
        };
        assert_eq!(artist, "Artist A");
        assert_eq!(number, "03");
        assert_eq!(title, "Title 1");
        assert_eq!(album, "Album A");
        assert_eq!(year, "2024");
        assert_eq!(bitrate, "1000 kbps");
        assert_eq!(length, "1:05");
    }

    #[test]
    fn filler_only_makes_room_for_the_art() {
        assert_eq!(filler_height(1, 22.0), ART_SIZE + GROUP_GAP - 22.0);
        assert_eq!(filler_height(20, 22.0), 0.0);
    }

    #[test]
    fn artist_falls_back_to_album_artists() {
        let tracks = vec![sample_track(1, 10, "Album A", "", Some(1))];
        let rows = build_rows(&tracks, true);
        assert!(matches!(&rows[1], TableRow::Track { artist, .. } if artist == "Album Artist"));
    }

    #[test]
    fn formats_duration_and_bitrate() {
        assert_eq!(format_duration(None), "0:00");
        assert_eq!(format_duration(Some(0)), "0:00");
        assert_eq!(format_duration(Some(65_000)), "1:05");
        assert_eq!(format_duration(Some(3_600_000)), "60:00");
        assert_eq!(format_bitrate(Some(1411)), "1411 kbps");
        assert_eq!(format_bitrate(Some(0)), "");
        assert_eq!(format_bitrate(None), "");
    }

    #[test]
    fn group_heading_joins_album_artist_and_title() {
        assert_eq!(group_heading("A; B", "Title"), "A; B / Title");
        assert_eq!(group_heading("", "Title"), "Title");
        assert_eq!(group_heading("A", " "), "A");
        assert_eq!(group_heading("", ""), "");
    }
}
