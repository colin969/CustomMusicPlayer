//! Dragging tracks and playlists, and selecting tracks by dragging.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use core::playlists;
use gpui::{
    Context, IntoElement, Modifiers, ParentElement, Pixels, Point, Render, SharedString, Styled,
    Window, div, px, rgb,
};

use super::RootView;
use crate::theme::Theme;

/// Drag payload: the tracks in `Drag::tracks`.
pub struct DraggedTracks;

/// Drag payload: a playlist from the sidebar.
pub struct DraggedPlaylist(pub i64);

const SCROLL_INTERVAL: Duration = Duration::from_millis(16);
/// Dragging this close to the top or bottom of the table scrolls it.
const SCROLL_EDGE: f32 = 30.0;

/// Where dragged tracks would land in the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DropLine {
    /// Table row the line is drawn at.
    pub row: usize,
    /// At its lower edge.
    pub below: bool,
    /// Index of the track to insert in front of.
    pub to: usize,
}

/// State of the running drag, if any.
#[derive(Default)]
pub struct Drag {
    tracks: Vec<i64>,
    pointer: Option<Point<Pixels>>,
    pub line: Option<DropLine>,
    /// Playlist next to which the dragged one would land, and whether below.
    pub playlist: Option<(i64, bool)>,
}

/// Pointer movement below this is still a click.
const BAND_THRESHOLD: f32 = 3.0;

/// Tracks being selected by dragging from an empty part of the table. The
/// tracks span its width, so only the height matters.
pub struct Band {
    /// Where it started, in the window and as a range of tracks.
    from: Point<Pixels>,
    start: Range<usize>,
    pointer: Point<Pixels>,
    moved: bool,
    /// Tracks that stay selected besides those in the band.
    keep: Rc<HashSet<i64>>,
}

/// Label that follows the pointer.
pub struct Ghost {
    label: SharedString,
    /// Pointer position within the dragged element, which GPUI aligns with.
    offset: Point<Pixels>,
}

impl Ghost {
    pub fn new(label: impl Into<SharedString>, offset: Point<Pixels>) -> Self {
        Self {
            label: label.into(),
            offset,
        }
    }
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        div()
            .pl(self.offset.x + px(12.0))
            .pt(self.offset.y + px(8.0))
            .child(
                div()
                    .max_w(px(260.0))
                    .truncate()
                    .px(px(8.0))
                    .py(px(2.0))
                    .bg(rgb(theme.list_bg.value()))
                    .border_1()
                    .border_color(rgb(theme.accent.value()))
                    .rounded_sm()
                    .font_family(super::FONT_FAMILY)
                    .text_size(px(theme.base_font_size))
                    .text_color(rgb(theme.text.value()))
                    .child(self.label.clone()),
            )
    }
}

impl RootView {
    /// The left button was pressed over the table. On an empty part of it, that
    /// starts a selection and clears the old one, unless Ctrl or Shift is held.
    pub(super) fn start_band(
        &mut self,
        pointer: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        if !self.track_table.is_empty_space(pointer) {
            return;
        }
        let Some(start) = self.track_table.tracks_at(pointer) else {
            return;
        };
        if !modifiers.control && !modifiers.shift {
            self.selected = Rc::default();
            self.anchor = None;
            self.lead = None;
        }
        self.band = Some(Band {
            from: pointer,
            start,
            pointer,
            moved: false,
            keep: self.selected.clone(),
        });
        cx.notify();
    }

    pub(super) fn drag_band(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(band) = &mut self.band else { return };
        band.pointer = pointer;
        if !band.moved {
            if (pointer.y - band.from.y).abs() < px(BAND_THRESHOLD) {
                return;
            }
            band.moved = true;
            self.scroll_with_band(cx);
        }
        self.select_band(cx);
    }

    /// Selects what the band covers.
    fn select_band(&mut self, cx: &mut Context<Self>) {
        let Some(band) = &self.band else { return };
        let Some(end) = self.track_table.tracks_at(band.pointer) else {
            return;
        };
        let covered = band.start.start.min(end.start)..band.start.end.max(end.end);
        let Some(tracks) = self.tracks.get(covered) else {
            return;
        };
        let mut selected = (*band.keep).clone();
        selected.extend(tracks.iter().map(|track| track.id));
        if selected == *self.selected {
            return;
        }
        let (first, last) = (tracks.first(), tracks.last());
        let down = end.start >= band.start.start;
        let (anchor, lead) = if down { (first, last) } else { (last, first) };
        if anchor.is_some() || selected.is_empty() {
            self.anchor = anchor.map(|track| track.id);
            self.lead = lead.map(|track| track.id);
        }
        self.selected = Rc::new(selected);
        cx.notify();
    }

    /// Scrolls the table while the pointer is near its edge or beyond it.
    fn scroll_with_band(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SCROLL_INTERVAL).await;
                let going = this.update(cx, |view, cx| {
                    let Some(band) = &view.band else { return false };
                    let pointer = view.track_table.clamp(band.pointer);
                    if view.track_table.scroll_near_edge(pointer, px(SCROLL_EDGE)) {
                        view.select_band(cx);
                        cx.notify();
                    }
                    true
                });
                if !matches!(going, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Escape: takes back what the band has selected.
    pub(super) fn cancel_band(&mut self) {
        if let Some(band) = self.band.take() {
            self.selected = band.keep;
            self.anchor = None;
            self.lead = None;
        }
    }

    /// Starts dragging the selection, or just this track if it is not part of
    /// it. Returns the label for the pointer.
    pub(super) fn drag_track(&mut self, id: i64, cx: &mut Context<Self>) -> String {
        if !self.selected.contains(&id) {
            self.select_only(id);
        }
        self.drag_selection(cx)
    }

    /// Starts dragging the album whose heading is above track number `first`.
    pub(super) fn drag_group(&mut self, first: usize, cx: &mut Context<Self>) -> String {
        self.click_group(first, cx);
        self.drag_selection(cx)
    }

    fn drag_selection(&mut self, cx: &mut Context<Self>) -> String {
        let tracks = self.selection();
        self.dragging = Drag {
            tracks: tracks.iter().map(|track| track.id).collect(),
            ..Drag::default()
        };
        self.follow_drag(cx);
        match tracks.as_slice() {
            [track] => track.title.clone(),
            _ => format!("{} tracks", tracks.len()),
        }
    }

    /// Scrolls the table while the pointer rests near its edge, and tidies up
    /// when the drag ends, wherever that is.
    pub(super) fn follow_drag(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SCROLL_INTERVAL).await;
                let going = this.update(cx, |view, cx| {
                    if !cx.has_active_drag() {
                        view.dragging = Drag::default();
                        cx.notify();
                        return false;
                    }
                    if let Some(pointer) = view.dragging.pointer
                        && view.track_table.scroll_near_edge(pointer, px(SCROLL_EDGE))
                    {
                        view.dragging.line = view.track_table.drop_line(pointer);
                        cx.notify();
                    }
                    true
                });
                if !matches!(going, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// The pointer moved, over the table or anywhere else.
    pub(super) fn drag_over_table(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let line = self.track_table.drop_line(pointer);
        self.dragging.pointer = line.is_some().then_some(pointer);
        if line != self.dragging.line {
            self.dragging.line = line;
            cx.notify();
        }
    }

    /// Reorders the queue or the open playlist.
    pub(super) fn drop_in_table(&mut self, cx: &mut Context<Self>) {
        let drag = std::mem::take(&mut self.dragging);
        let Some(line) = drag.line.filter(|_| self.can_arrange()) else {
            return;
        };
        let order: Vec<i64> = self.tracks.iter().map(|track| track.id).collect();
        let order = playlists::move_to(&order, &drag.tracks, line.to);
        if let Err(err) = self.arrange(order, cx) {
            self.status = format!("{err:#}").into();
        }
        self.refresh_playlists();
        cx.notify();
    }

    pub(super) fn drop_on_playlist(&mut self, id: i64, cx: &mut Context<Self>) {
        let drag = std::mem::take(&mut self.dragging);
        self.add_to_playlist(id, &drag.tracks);
        self.refresh_playlists();
        cx.notify();
    }

    pub(super) fn drop_on_queue(&mut self, cx: &mut Context<Self>) {
        let drag = std::mem::take(&mut self.dragging);
        self.add_to_queue(&drag.tracks, cx);
        cx.notify();
    }

    pub(super) fn drag_over_playlist(&mut self, id: i64, below: bool, cx: &mut Context<Self>) {
        if self.dragging.playlist != Some((id, below)) {
            self.dragging.playlist = Some((id, below));
            cx.notify();
        }
    }

    /// Moves a playlist next to the one it was dropped on.
    pub(super) fn drop_playlist(&mut self, moving: i64, cx: &mut Context<Self>) {
        let drag = std::mem::take(&mut self.dragging);
        let order: Vec<i64> = self.playlists.iter().map(|playlist| playlist.id).collect();
        let Some((target, below)) = drag.playlist else {
            return;
        };
        if let Some(ix) = order.iter().position(|id| *id == target) {
            let order = playlists::move_to(&order, &[moving], ix + usize::from(below));
            if let Err(err) = playlists::arrange(&self.db, &order) {
                self.status = format!("{err:#}").into();
            }
            self.load_playlists();
        }
        cx.notify();
    }
}
