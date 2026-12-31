//! English names for artists, typed in the sidebar.

use core::db::dao::artists;
use core::metadata;
use gpui::{AppContext, Context, Entity, Focusable, Pixels, Point, Subscription, Window};

use super::RootView;
use super::popup::{Choice, Entry};
use super::text_input::TextInput;

/// An artist whose English name is being typed.
pub struct Naming {
    pub artist: i64,
    /// The name in the files.
    pub original: String,
    pub input: Entity<TextInput>,
    /// What the field started with.
    before: String,
    _leave: Subscription,
}

impl RootView {
    pub(super) fn artist_menu(&mut self, id: i64, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.show_popup(
            at,
            vec![Entry::new("Set English Name", Choice::EnglishName(id))],
            cx,
        );
    }

    /// Turns the artist's row into a text field. Without an English name yet,
    /// it suggests the one that the files may have for sorting.
    pub(super) fn name_artist(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let loaded = {
            let conn = self.db.lock();
            artists::by_id(&conn, id).and_then(|original| {
                let english = artists::english_name(&conn, id)?;
                let files = match english {
                    None => artists::sample_files(&conn, id)?,
                    Some(_) => Vec::new(),
                };
                Ok((original.unwrap_or_default(), english, files))
            })
        };
        let (original, english, files) = match loaded {
            Ok(loaded) => loaded,
            Err(err) => {
                self.status = format!("{err:#}").into();
                return;
            }
        };
        let name = english.unwrap_or_else(|| {
            let mut names = files
                .iter()
                .filter_map(|file| metadata::latin_album_artist(file.as_ref()));
            let name = names.next().filter(|name| *name != original);
            name.unwrap_or_default()
        });
        let input = cx.new(|cx| TextInput::new(name.clone(), cx));
        input.update(cx, |input, cx| input.focus_all(window, cx));
        let focus = input.focus_handle(cx);
        // A suggestion that was only looked at is not saved.
        let leave = cx.on_blur(&focus, window, |view, window, cx| {
            let changed = view
                .naming_artist
                .as_ref()
                .is_some_and(|naming| naming.input.read(cx).text() != naming.before);
            view.finish_naming(changed, window, cx)
        });
        self.naming_artist = Some(Naming {
            artist: id,
            original,
            input,
            before: name,
            _leave: leave,
        });
        cx.notify();
    }

    /// An empty name removes it.
    pub(super) fn finish_naming(
        &mut self,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(naming) = self.naming_artist.take() else {
            return;
        };
        if save {
            let name = naming.input.read(cx).text().to_string();
            let saved = artists::set_english_name(&self.db.lock(), naming.artist, &name);
            if let Err(err) = saved {
                self.status = format!("{err:#}").into();
            }
            self.refresh_library();
        }
        self.focus.focus(window, cx);
        cx.notify();
    }
}
