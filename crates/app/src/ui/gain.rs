//! Changing the volume offsets of the playing track and its album with the
//! sliders in the status bar.

use core::edit::{self, LibraryEdits, TrackEdit};
use core::metadata::TagEdits;
use core::query::TrackRow;
use gpui::{Context, Pixels};

use super::RootView;
use super::slider::SliderBounds;

/// The sliders go this far up and down. The tag editor allows more.
const RANGE_DB: f64 = 12.0;
const STEP_DB: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainKind {
    Album,
    Track,
}

/// A new offset. It keeps its track, which may end during the drag.
#[derive(Clone)]
struct GainEdit {
    kind: GainKind,
    track: TrackRow,
    db: Option<f64>,
}

impl GainEdit {
    /// Changes `row` as saving this will.
    fn apply(&self, row: &mut TrackRow) {
        match self.kind {
            GainKind::Album if row.album_id == self.track.album_id => row.album_gain_db = self.db,
            GainKind::Track if row.id == self.track.id => row.song_gain_db = self.db,
            _ => return,
        }
        row.gain_db = row.song_gain_db.or(row.album_gain_db).unwrap_or(0.0);
    }
}

#[derive(Default)]
pub struct Gains {
    /// The offsets are shown in place of the volume.
    pub shown: bool,
    pub album_bounds: SliderBounds,
    pub track_bounds: SliderBounds,
    drag: Option<GainEdit>,
    /// Not saved yet, in order. The first one may be on its way.
    unsaved: Vec<GainEdit>,
    saving: bool,
}

impl Gains {
    /// The track with the offsets that are still being changed or saved.
    pub fn current(&self, track: &TrackRow) -> TrackRow {
        let mut row = track.clone();
        for edit in self.unsaved.iter().chain(&self.drag) {
            edit.apply(&mut row);
        }
        row
    }
}

/// Slider position of an offset, 0 to 1.
pub fn position(db: f64) -> f32 {
    ((db / RANGE_DB + 1.0) / 2.0).clamp(0.0, 1.0) as f32
}

fn offset_at(position: f32) -> f64 {
    let db = (position as f64 * 2.0 - 1.0) * RANGE_DB;
    (db / STEP_DB).round() * STEP_DB
}

/// An offset with its sign, e.g. `+1.5 dB`.
pub fn format_gain(db: f64) -> String {
    match db {
        _ if db.abs() < 0.05 => "0.0 dB".into(),
        _ if db > 0.0 => format!("+{db:.1} dB"),
        _ => format!("−{:.1} dB", -db),
    }
}

impl RootView {
    pub(super) fn swap_volume_sliders(&mut self, cx: &mut Context<Self>) {
        self.gains.shown = !self.gains.shown;
        cx.notify();
    }

    pub(super) fn drag_gain(&mut self, kind: GainKind, x: Pixels) {
        let bounds = match kind {
            GainKind::Album => &self.gains.album_bounds,
            GainKind::Track => &self.gains.track_bounds,
        };
        let db = Some(offset_at(bounds.value_at(x)));
        match &mut self.gains.drag {
            Some(edit) => edit.db = db,
            None => {
                let Some(track) = self.player.current().cloned() else {
                    return;
                };
                self.gains.drag = Some(GainEdit { kind, track, db });
            }
        }
        self.hear_gains();
    }

    /// Saves on release, so that a drag is one step to undo.
    pub(super) fn end_gain_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(edit) = self.gains.drag.take() {
            self.change_gain(edit, cx);
        }
    }

    /// Goes back to having no offset.
    pub(super) fn clear_gain(&mut self, kind: GainKind, cx: &mut Context<Self>) {
        if let Some(track) = self.player.current().cloned() {
            let db = None;
            self.change_gain(GainEdit { kind, track, db }, cx);
        }
    }

    fn change_gain(&mut self, edit: GainEdit, cx: &mut Context<Self>) {
        let before = self.gains.current(&edit.track);
        let mut after = before.clone();
        edit.apply(&mut after);
        if after != before {
            self.gains.unsaved.push(edit);
            self.save_gains(cx);
        }
        self.hear_gains();
        cx.notify();
    }

    /// Plays with the offsets as shown, saved or not.
    pub(super) fn hear_gains(&self) {
        self.player
            .preview_gains(|track| self.gains.current(track).gain_db);
    }

    /// Saves in the background, one after the other to keep their order.
    fn save_gains(&mut self, cx: &mut Context<Self>) {
        if self.gains.saving {
            return;
        }
        let Some(edit) = self.gains.unsaved.first().cloned() else {
            return;
        };
        self.gains.saving = true;
        let track = TrackEdit {
            track_id: edit.track.id,
            path: edit.track.path.into(),
            tags: TagEdits::default(),
        };
        let (kind, db) = (edit.kind, edit.db);
        let changes = match kind {
            GainKind::Album => LibraryEdits {
                album_gain_db: Some(db),
                ..Default::default()
            },
            GainKind::Track => LibraryEdits {
                track_gain_db: Some(db),
                ..Default::default()
            },
        };
        let database = self.db.clone();
        let saving = cx
            .background_executor()
            .spawn(async move { edit::apply(&database, &[track], &changes) });
        cx.spawn(async move |this, cx| {
            let result = saving.await;
            this.update(cx, |view, cx| {
                view.gains.saving = false;
                view.gains.unsaved.remove(0);
                view.status = match result {
                    Ok(outcome) => {
                        if let Some(step) = outcome.step {
                            view.can_undo(step);
                        }
                        let kind = match kind {
                            GainKind::Album => "Album",
                            GainKind::Track => "Track",
                        };
                        match db {
                            Some(db) => format!("{kind} offset: {}", format_gain(db)),
                            None => format!("{kind} offset removed"),
                        }
                    }
                    Err(err) => format!("Not saved: {err:#}"),
                }
                .into();
                view.refresh_library();
                view.save_gains(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_positions_are_offsets_in_half_decibels() {
        assert_eq!(offset_at(0.0), -12.0);
        assert_eq!(offset_at(0.5), 0.0);
        assert_eq!(offset_at(0.51), 0.0);
        assert_eq!(offset_at(1.0), 12.0);
        for db in [-12.0, -3.5, 0.0, 7.5] {
            assert_eq!(offset_at(position(db)), db);
        }
        assert_eq!(position(-40.0), 0.0);
    }

    #[test]
    fn formats_offsets_with_their_sign() {
        assert_eq!(format_gain(0.0), "0.0 dB");
        assert_eq!(format_gain(1.5), "+1.5 dB");
        assert_eq!(format_gain(-12.0), "−12.0 dB");
    }
}
