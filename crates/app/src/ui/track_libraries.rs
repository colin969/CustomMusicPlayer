//! Changing the libraries of the selected tracks from the context menu.

use std::collections::HashMap;

use core::db::dao::tracks;
use core::edit::{self, LibraryEdits, TrackEdit};
use core::metadata::TagEdits;
use gpui::Context;

use super::RootView;
use super::widgets::Check;

/// The tracks whose libraries are being changed. They stay the same while the
/// submenu is open, even if a change makes them leave the list.
#[derive(Default)]
pub struct Tagging {
    tracks: Vec<TrackEdit>,
    /// Libraries that some or all of them are in.
    states: HashMap<i64, Check>,
    /// Changes not saved yet, in order.
    pending: Vec<(i64, bool)>,
    saving: bool,
}

impl Tagging {
    pub fn state(&self, library: i64) -> Check {
        self.states.get(&library).copied().unwrap_or(Check::Off)
    }
}

impl RootView {
    /// Opens the submenu of the track menu.
    pub(super) fn open_library_submenu(&mut self, cx: &mut Context<Self>) {
        match &mut self.popup {
            Some(popup) if !popup.libraries_open => popup.libraries_open = true,
            _ => return,
        }
        // Earlier changes belong to the tracks of then.
        self.save_track_libraries(cx);
        let tracks = self.selection().into_iter().map(|track| TrackEdit {
            track_id: track.id,
            path: track.path.into(),
            tags: TagEdits::default(),
        });
        self.tagging.tracks = tracks.collect();
        self.load_track_libraries();
        cx.notify();
    }

    fn load_track_libraries(&mut self) {
        let ids: Vec<i64> = self.tagging.tracks.iter().map(|t| t.track_id).collect();
        match tracks::library_counts(&self.db.lock(), &ids) {
            Ok(counts) => {
                let state = |count| match count == ids.len() {
                    true => Check::On,
                    false => Check::Mixed,
                };
                let states = counts.into_iter().map(|(id, count)| (id, state(count)));
                self.tagging.states = states.collect();
            }
            Err(err) => self.status = format!("{err:#}").into(),
        }
    }

    /// The library was changed, maybe by Undo while the submenu is open.
    pub(super) fn refresh_library_submenu(&mut self) {
        let open = self
            .popup
            .as_ref()
            .is_some_and(|popup| popup.libraries_open);
        if open && self.tagging.pending.is_empty() && !self.tagging.saving {
            self.load_track_libraries();
        }
    }

    /// Adds the tracks to a library, or takes them out if all of them are in it.
    pub(super) fn toggle_track_library(&mut self, library: i64, cx: &mut Context<Self>) {
        let add = self.tagging.state(library) != Check::On;
        self.tagging.states.insert(library, add.into());
        self.tagging.pending.push((library, add));
        // Otherwise the running save goes on with it.
        if !self.tagging.saving {
            self.save_track_libraries(cx);
        }
        cx.notify();
    }

    /// Saves in the background. While that runs, further changes wait, so that
    /// quick clicks keep their order.
    fn save_track_libraries(&mut self, cx: &mut Context<Self>) {
        if self.tagging.pending.is_empty() {
            return;
        }
        self.tagging.saving = true;
        let edits = self.tagging.tracks.clone();
        let changes = LibraryEdits {
            libraries: std::mem::take(&mut self.tagging.pending),
            ..Default::default()
        };
        let db = self.db.clone();
        let count = match edits.len() {
            1 => "1 track".to_string(),
            count => format!("{count} tracks"),
        };
        let saving = cx
            .background_executor()
            .spawn(async move { edit::apply(&db, &edits, &changes) });
        cx.spawn(async move |this, cx| {
            let result = saving.await;
            this.update(cx, |view, cx| {
                view.tagging.saving = false;
                view.status = match result {
                    Ok(outcome) => {
                        if let Some(step) = outcome.step {
                            view.can_undo(step);
                        }
                        format!("Changed the libraries of {count}")
                    }
                    Err(err) => format!("Not saved: {err:#}"),
                }
                .into();
                view.save_track_libraries(cx);
                view.refresh_library();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
