//! Tag editor window (docs/reference/Foobar_TagEditing.png). Edits one or
//! more tracks; only fields the user changed are written.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use core::db::Db;
use core::db::dao::{albums, libraries};
use core::edit::{self, LibraryEdits, TrackEdit};
use core::metadata::{self, TagEdits, TrackMetadata};
use core::query::TrackRow;
use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, ObjectFit, ParentElement, PathPromptOptions, Render, RenderImage, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, TaskExt, TitlebarOptions, WeakEntity, Window,
    WindowBounds, WindowOptions, div, img, px, rgb, size,
};

use super::keys::{Confirm, Dismiss, FocusNext, FocusPrevious};
use super::status_bar::format_time;
use super::text_input::TextInput;
use super::widgets::{Check, button, labelled_check};
use super::{APP_ID, FONT_FAMILY, RootView, art};
use crate::theme::Theme;

pub const WIDTH: f32 = 560.0;
pub const HEIGHT: f32 = 440.0;
const NAME_WIDTH: f32 = 110.0;
const COVER_SIZE: f32 = 260.0;
const MIXED: &str = "<mixed>";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Metadata,
    Details,
    ReplayGain,
    Artwork,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::Metadata, "Metadata"),
    (Tab::Details, "Details"),
    (Tab::ReplayGain, "ReplayGain"),
    (Tab::Artwork, "Artwork"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    Artist,
    Title,
    Album,
    Year,
    Genre,
    Composer,
    Performer,
    AlbumArtist,
    TrackNumber,
    TotalTracks,
    DiscNumber,
    TotalDiscs,
    Comment,
}

const FIELDS: [(Field, &str); 13] = [
    (Field::Artist, "Artist Name"),
    (Field::Title, "Track Title"),
    (Field::Album, "Album Title"),
    (Field::Year, "Year"),
    (Field::Genre, "Genre"),
    (Field::Composer, "Composer"),
    (Field::Performer, "Performer"),
    (Field::AlbumArtist, "Album Artist"),
    (Field::TrackNumber, "Track Number"),
    (Field::TotalTracks, "Total Tracks"),
    (Field::DiscNumber, "Disc Number"),
    (Field::TotalDiscs, "Total Discs"),
    (Field::Comment, "Comment"),
];

impl Field {
    fn read(self, meta: &TrackMetadata) -> String {
        let number = |value: Option<u32>| value.map(|n| n.to_string()).unwrap_or_default();
        match self {
            Field::Artist => meta.raw.artists.clone(),
            Field::Title => meta.title.clone(),
            Field::Album => meta.album.clone(),
            Field::Year => meta.year.map(|year| year.to_string()).unwrap_or_default(),
            Field::Genre => meta.raw.genre.clone(),
            Field::Composer => meta.raw.composers.clone(),
            Field::Performer => meta.raw.performers.clone(),
            Field::AlbumArtist => meta.raw.album_artists.clone(),
            Field::TrackNumber => number(meta.track_number),
            Field::TotalTracks => number(meta.total_tracks),
            Field::DiscNumber => number(meta.disc_number),
            Field::TotalDiscs => number(meta.total_discs),
            Field::Comment => meta.comment.clone(),
        }
    }

    /// Puts the typed value into `edits`, or says what is wrong with it.
    fn write(self, label: &str, text: &str, edits: &mut TagEdits) -> Result<(), String> {
        fn number<T: std::str::FromStr>(label: &str, text: &str) -> Result<Option<T>, String> {
            let text = text.trim();
            if text.is_empty() {
                return Ok(None);
            }
            text.parse()
                .map(Some)
                .map_err(|_| format!("{label} must be a whole number, not “{text}”"))
        }
        // Written as typed. The library splits the fields that may hold several
        // values on `;` when it reads them.
        let string = || Some(text.to_string());
        match self {
            Field::Artist => edits.artists = string(),
            Field::Title => edits.title = string(),
            Field::Album => edits.album = string(),
            Field::Year => {
                // Tags hold four-digit years; anything else would be lost.
                let year = number::<u16>(label, text)?;
                if year.is_some_and(|year| !(1000..=9999).contains(&year)) {
                    return Err(format!("{label} must have four digits"));
                }
                edits.year = Some(year.map(i32::from));
            }
            Field::Genre => edits.genre = string(),
            Field::Composer => edits.composers = string(),
            Field::Performer => edits.performers = string(),
            Field::AlbumArtist => edits.album_artists = string(),
            Field::TrackNumber => edits.track_number = Some(number(label, text)?),
            Field::TotalTracks => edits.total_tracks = Some(number(label, text)?),
            Field::DiscNumber => edits.disc_number = Some(number(label, text)?),
            Field::TotalDiscs => edits.total_discs = Some(number(label, text)?),
            Field::Comment => edits.comment = string(),
        }
        Ok(())
    }
}

/// The value all share, or `None` if they differ.
fn common<T: PartialEq>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.all(|value| value == first).then_some(first)
}

/// Parses a volume offset. Blank means none.
fn parse_gain(label: &str, text: &str) -> Result<Option<f64>, String> {
    let text = text.trim().replace('−', "-");
    let number = text
        .strip_suffix("dB")
        .or(text.strip_suffix("db"))
        .unwrap_or(&text)
        .trim();
    if number.is_empty() {
        return Ok(None);
    }
    match number.parse::<f64>() {
        Ok(db) if (-60.0..=20.0).contains(&db) => Ok(Some(db)),
        _ => Err(format!("{label} must be a number from -60 to 20")),
    }
}

/// A text field and the value it started with.
struct Input {
    field: Entity<TextInput>,
    original: SharedString,
    mixed: bool,
}

impl Input {
    /// `None` shows as `<mixed>`, and stays as it is unless edited. Pressing
    /// Backspace in it empties the value of every track.
    fn new(value: Option<String>, cx: &mut Context<TagEditor>) -> Self {
        let mixed = value.is_none();
        let original: SharedString = value.unwrap_or_default().into();
        let text = original.clone();
        let field = cx.new(|cx| {
            let input = TextInput::new(text, cx);
            if mixed {
                input.placeholder(MIXED)
            } else {
                input
            }
        });
        Self {
            field,
            original,
            mixed,
        }
    }

    fn changed(&self, cx: &App) -> Option<String> {
        let field = self.field.read(cx);
        let text = field.text();
        let changed = field.edited() && (self.mixed || text != self.original.as_ref());
        changed.then(|| text.to_string())
    }
}

struct Track {
    id: i64,
    path: PathBuf,
}

/// What the files and the database say, read in the background.
struct Loaded {
    metas: Vec<TrackMetadata>,
    errors: Vec<String>,
    cover: Option<Vec<u8>>,
    track_gain: Option<Option<f64>>,
    album_gain: Option<Option<f64>>,
    /// Id, name and membership.
    libraries: Vec<(i64, String, Check)>,
}

fn load(db: &Db, tracks: &[(i64, PathBuf)]) -> anyhow::Result<Loaded> {
    let mut metas = Vec::new();
    let mut errors = Vec::new();
    for (_, path) in tracks {
        match metadata::read(path) {
            Ok(meta) => metas.push(meta),
            Err(err) => errors.push(format!("{err:#}")),
        }
    }
    let cover = match tracks.first() {
        Some((_, path)) => metadata::extract_cover(path).ok().flatten(),
        None => None,
    };

    let conn = db.lock();
    let mut track_gains = Vec::new();
    let mut memberships = Vec::new();
    let mut album_ids = Vec::new();
    for (id, _) in tracks {
        if let Some(track) = core::db::dao::tracks::find_by_id(&conn, *id)? {
            track_gains.push(track.song_gain_db);
            memberships.push(core::db::dao::tracks::libraries_for(&conn, *id)?);
            album_ids.extend(track.album_id);
        }
    }
    album_ids.sort_unstable();
    album_ids.dedup();
    let mut album_gains = Vec::new();
    for id in &album_ids {
        album_gains.push(albums::by_id(&conn, *id)?.and_then(|album| album.album_gain_db));
    }
    let libraries = libraries::list(&conn)?
        .into_iter()
        .map(|(id, name)| {
            let check = match common(memberships.iter().map(|ids| ids.contains(&id))) {
                Some(member) => member.into(),
                None => Check::Mixed,
            };
            (id, name, check)
        })
        .collect();
    Ok(Loaded {
        metas,
        errors,
        cover,
        track_gain: common(track_gains.into_iter()),
        album_gain: common(album_gains.into_iter()),
        libraries,
    })
}

struct Form {
    fields: Vec<Input>,
    track_gain: Input,
    album_gain: Input,
    /// Id, name, original membership, new membership.
    libraries: Vec<(i64, String, Check, Option<bool>)>,
    details: Vec<(&'static str, String)>,
    cover: Option<Vec<u8>>,
    cover_edit: Option<Option<Vec<u8>>>,
    preview: Option<Arc<RenderImage>>,
}

pub struct TagEditor {
    root: WeakEntity<RootView>,
    db: Db,
    tracks: Vec<Track>,
    tab: Tab,
    form: Option<Form>,
    /// Number the tracks 1, 2, 3… in the order they were selected.
    renumber: bool,
    status: SharedString,
    busy: bool,
    focus: FocusHandle,
}

/// Opens an editor window for the given tracks.
pub fn open(root: WeakEntity<RootView>, db: Db, tracks: &[TrackRow], cx: &mut App) {
    let title = match tracks {
        [] => return,
        [track] => format!("Tags: {}", track.title),
        _ => format!("Tags: {} tracks", tracks.len()),
    };
    let tracks = tracks
        .iter()
        .map(|track| Track {
            id: track.id,
            path: track.path.clone().into(),
        })
        .collect();
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        app_id: Some(APP_ID.into()),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        cx.new(|cx| TagEditor::new(root, db, tracks, window, cx))
    })
    .detach_and_log_err(cx);
}

impl TagEditor {
    fn new(
        root: WeakEntity<RootView>,
        db: Db,
        tracks: Vec<Track>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut editor = Self {
            root,
            db,
            tracks,
            tab: Tab::Metadata,
            form: None,
            renumber: false,
            status: "Reading tags…".into(),
            busy: true,
            focus,
        };
        editor.reload("Ready.".into(), window, cx);
        editor
    }

    /// Reads the files again and rebuilds the form, then shows `status`.
    fn reload(&mut self, status: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let db = self.db.clone();
        let tracks: Vec<_> = self
            .tracks
            .iter()
            .map(|track| (track.id, track.path.clone()))
            .collect();
        let pixels = (COVER_SIZE * window.scale_factor()).ceil() as u32;
        let loading = cx.background_executor().spawn(async move {
            let loaded = load(&db, &tracks)?;
            let preview = loaded
                .cover
                .as_ref()
                .and_then(|bytes| art::decode(bytes, pixels));
            anyhow::Ok((loaded, preview))
        });
        cx.spawn(async move |this, cx| {
            let result = loading.await;
            this.update(cx, |editor, cx| {
                editor.busy = false;
                match result {
                    Ok((loaded, preview)) => {
                        editor.status = match loaded.errors.first() {
                            Some(error) => error.clone().into(),
                            None => status,
                        };
                        // Nothing could be read: leave nothing to edit.
                        editor.form = (!loaded.metas.is_empty())
                            .then(|| Form::new(loaded, preview.map(Arc::new), cx));
                    }
                    Err(err) => editor.status = format!("{err:#}").into(),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Collects what the user changed.
    fn edits(&self, cx: &App) -> Result<(TagEdits, LibraryEdits), String> {
        let mut tags = TagEdits::default();
        let mut app = LibraryEdits::default();
        let Some(form) = &self.form else {
            return Ok((tags, app));
        };
        for ((field, label), input) in FIELDS.iter().zip(&form.fields) {
            if let Some(text) = input.changed(cx) {
                field.write(label, &text, &mut tags)?;
            }
        }
        tags.cover = form.cover_edit.clone();
        if let Some(text) = form.track_gain.changed(cx) {
            app.track_gain_db = Some(parse_gain("Track offset", &text)?);
        }
        if let Some(text) = form.album_gain.changed(cx) {
            app.album_gain_db = Some(parse_gain("Album offset", &text)?);
        }
        app.libraries = form
            .libraries
            .iter()
            .filter_map(|(id, _, before, now)| {
                now.filter(|now| Check::from(*now) != *before)
                    .map(|now| (*id, now))
            })
            .collect();
        Ok((tags, app))
    }

    fn apply(&mut self, close: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (tags, app) = match self.edits(cx) {
            Ok(edits) => edits,
            Err(problem) => {
                self.status = problem.into();
                cx.notify();
                return;
            }
        };
        if tags == TagEdits::default() && app == LibraryEdits::default() && !self.renumber {
            if close {
                window.remove_window();
            } else {
                self.status = "Nothing to change.".into();
                cx.notify();
            }
            return;
        }
        let total = self.tracks.len();
        let edits: Vec<TrackEdit> = self
            .tracks
            .iter()
            .enumerate()
            .map(|(ix, track)| {
                let mut tags = tags.clone();
                if self.renumber {
                    tags.track_number = Some(Some(ix as u32 + 1));
                    tags.total_tracks = Some(Some(total as u32));
                }
                TrackEdit {
                    track_id: track.id,
                    path: track.path.clone(),
                    tags,
                }
            })
            .collect();
        self.busy = true;
        self.status = "Saving…".into();
        cx.notify();
        let db = self.db.clone();
        let saving = cx
            .background_executor()
            .spawn(async move { edit::apply(&db, &edits, &app) });
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = saving.await;
            // First, because the editor may have been closed meanwhile.
            let result = result.map(|outcome| {
                if let Some(step) = outcome.step {
                    root.update(cx, |root, _| root.can_undo(step)).ok();
                }
                outcome.errors
            });
            root.update(cx, |root, cx| root.library_changed(cx)).ok();
            this.update_in(cx, |editor, window, cx| {
                editor.busy = false;
                match result {
                    Ok(errors) if errors.is_empty() => {
                        editor.renumber = false;
                        if close {
                            window.remove_window();
                        } else {
                            editor.reload("Saved.".into(), window, cx);
                        }
                    }
                    Ok(errors) => {
                        let status =
                            format!("{} of {total} files not saved: {}", errors.len(), errors[0]);
                        editor.reload(status.into(), window, cx);
                    }
                    Err(err) => {
                        editor.status = format!("Not saved: {err:#}").into();
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn set_cover(&mut self, bytes: Option<Vec<u8>>, window: &mut Window, cx: &mut Context<Self>) {
        let pixels = (COVER_SIZE * window.scale_factor()).ceil() as u32;
        let preview = bytes.as_ref().map(|bytes| art::decode(bytes, pixels));
        if matches!(preview, Some(None)) {
            self.status = "That file is not a supported image.".into();
        } else if let Some(form) = &mut self.form {
            form.preview = preview.flatten().map(Arc::new);
            form.cover_edit = Some(bytes);
            self.status = "Ready.".into();
        }
        cx.notify();
    }

    fn pick_cover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a cover".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            this.update_in(cx, |editor, window, cx| match picked {
                Ok(Ok(Some(paths))) => match paths.first().map(std::fs::read) {
                    Some(Ok(bytes)) => editor.set_cover(Some(bytes), window, cx),
                    Some(Err(err)) => editor.fail(format!("Could not read the image: {err}"), cx),
                    None => {}
                },
                Ok(Err(err)) => editor.fail(format!("Could not open a file dialog: {err}"), cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn save_cover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bytes) = self.form.as_ref().and_then(|form| form.cover.clone()) else {
            return;
        };
        let extension = if bytes.starts_with(b"\x89PNG") {
            "png"
        } else {
            "jpg"
        };
        let folder = self.tracks[0]
            .path
            .parent()
            .unwrap_or(Path::new("/"))
            .to_path_buf();
        let target = cx.prompt_for_new_path(&folder, Some(&format!("cover.{extension}")));
        cx.spawn_in(window, async move |this, cx| {
            let target = target.await;
            this.update(cx, |editor, cx| match target {
                Ok(Ok(Some(path))) => match std::fs::write(&path, &bytes) {
                    Ok(()) => editor.fail(format!("Saved {}", path.display()), cx),
                    Err(err) => editor.fail(format!("Could not save the image: {err}"), cx),
                },
                Ok(Err(err)) => editor.fail(format!("Could not open a file dialog: {err}"), cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.status = message.into();
        cx.notify();
    }

    fn render_tab(&self, theme: &Theme, form: &Form, cx: &mut Context<Self>) -> gpui::AnyElement {
        match self.tab {
            Tab::Metadata => table()
                .children(
                    FIELDS
                        .iter()
                        .zip(&form.fields)
                        .map(|((_, label), input)| row(theme, label).child(input.field.clone())),
                )
                .into_any_element(),
            Tab::Details => {
                let mut content = table();
                for (name, value) in &form.details {
                    content = content.child(
                        row(theme, name)
                            .child(div().min_w(px(0.0)).truncate().child(value.clone())),
                    );
                }
                content = content.child(note("Libraries"));
                for (ix, (_, name, before, now)) in form.libraries.iter().enumerate() {
                    let check = now.map(Check::from).unwrap_or(*before);
                    content = content.child(
                        labelled_check(theme, ("library", ix), name.clone(), check).on_click(
                            cx.listener(move |editor, _: &ClickEvent, _, cx| {
                                if let Some(form) = &mut editor.form {
                                    let (_, _, before, now) = &mut form.libraries[ix];
                                    let check = now.map(Check::from).unwrap_or(*before);
                                    *now = Some(check != Check::On);
                                }
                                cx.notify();
                            }),
                        ),
                    );
                }
                content.into_any_element()
            }
            Tab::ReplayGain => table()
                .child(row(theme, "Track offset").child(form.track_gain.field.clone()))
                .child(row(theme, "Album offset").child(form.album_gain.field.clone()))
                .child(note(
                    "In decibels, for example -3.5. A track offset replaces the album offset.",
                ))
                .child(note(
                    "Kept in the library, not in the files. Used from the next time a track starts.",
                ))
                .into_any_element(),
            Tab::Artwork => {
                let has_cover = form.preview.is_some();
                let frame = div()
                    .flex_none()
                    .size(px(COVER_SIZE))
                    .border_1()
                    .border_color(rgb(theme.gridline.value()));
                let frame = match &form.preview {
                    Some(image) => {
                        frame.child(img(image.clone()).size_full().object_fit(ObjectFit::Contain))
                    }
                    None => frame
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().opacity(0.6).child("No embedded cover")),
                };
                let mut buttons = div().flex().flex_col().gap(px(6.0)).child(
                    button(theme, "replace-cover", "Replace…", true).on_click(cx.listener(
                        |editor, _: &ClickEvent, window, cx| editor.pick_cover(window, cx),
                    )),
                );
                let remove = button(theme, "remove-cover", "Remove", has_cover);
                buttons = buttons.child(if has_cover {
                    remove.on_click(cx.listener(|editor, _: &ClickEvent, window, cx| {
                        editor.set_cover(None, window, cx)
                    }))
                } else {
                    remove
                });
                let can_save = form.cover.is_some() && form.cover_edit.is_none();
                let save = button(theme, "save-cover", "Save as…", can_save);
                buttons = buttons.child(if can_save {
                    save.on_click(cx.listener(|editor, _: &ClickEvent, window, cx| {
                        editor.save_cover(window, cx)
                    }))
                } else {
                    save
                });
                if self.tracks.len() > 1 {
                    buttons = buttons.child(
                        div()
                            .w(px(200.0))
                            .opacity(0.6)
                            .child("Shows the first track’s cover. Changes apply to all."),
                    );
                }
                div()
                    .flex()
                    .p(px(8.0))
                    .gap(px(12.0))
                    .child(frame)
                    .child(buttons)
                    .into_any_element()
            }
        }
    }
}

impl Form {
    fn new(loaded: Loaded, preview: Option<Arc<RenderImage>>, cx: &mut Context<TagEditor>) -> Self {
        let Loaded {
            metas,
            cover,
            track_gain,
            album_gain,
            libraries,
            ..
        } = loaded;
        let gain = |value: Option<Option<f64>>| {
            value.map(|db| db.map(|db| db.to_string()).unwrap_or_default())
        };
        let shared = |f: &dyn Fn(&TrackMetadata) -> String| {
            common(metas.iter().map(f)).unwrap_or_else(|| MIXED.into())
        };
        let total: u64 = metas.iter().map(|meta| meta.duration_ms).sum();
        let details = vec![
            (
                "File",
                match metas.as_slice() {
                    [meta] => meta.path.display().to_string(),
                    _ => format!("{} files", metas.len()),
                },
            ),
            (
                "Length",
                format_time(std::time::Duration::from_millis(total)),
            ),
            ("Codec", shared(&|meta| meta.codec.clone())),
            ("Bit rate", shared(&|meta| format!("{} kbps", meta.bitrate))),
            (
                "Sample rate",
                shared(&|meta| format!("{} Hz", meta.sample_rate)),
            ),
            ("Channels", shared(&|meta| meta.channels.to_string())),
        ];
        Self {
            fields: FIELDS
                .iter()
                .map(|(field, _)| Input::new(common(metas.iter().map(|m| field.read(m))), cx))
                .collect(),
            track_gain: Input::new(gain(track_gain), cx),
            album_gain: Input::new(gain(album_gain), cx),
            libraries: libraries
                .into_iter()
                .map(|(id, name, check)| (id, name, check, None))
                .collect(),
            details,
            cover,
            cover_edit: None,
            preview,
        }
    }
}

fn table() -> gpui::Div {
    div().flex().flex_col().p(px(4.0))
}

fn row(theme: &Theme, name: &'static str) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme.row_height.max(22.0)))
        .child(div().flex_none().w(px(NAME_WIDTH)).pl(px(4.0)).child(name))
}

fn note(text: &'static str) -> gpui::Div {
    div().px(px(4.0)).pt(px(8.0)).opacity(0.65).child(text)
}

impl Render for TagEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let gridline = rgb(theme.gridline.value());
        let mut tabs = div()
            .flex()
            .flex_none()
            .pt(px(4.0))
            .px(px(4.0))
            .border_b_1()
            .border_color(gridline);
        for (tab, label) in TABS {
            let active = tab == self.tab;
            let hover = rgb(theme.hover.value());
            let mut item = div()
                .id(label)
                .flex()
                .items_center()
                .h(px(22.0))
                .px(px(10.0))
                .border_1()
                .border_b_0()
                .border_color(gridline)
                .child(label)
                .on_click(cx.listener(move |editor, _: &ClickEvent, _, cx| {
                    editor.tab = tab;
                    cx.notify();
                }));
            item = if active {
                item.bg(rgb(theme.list_bg.value()))
            } else {
                item.hover(move |style| style.bg(hover))
            };
            tabs = tabs.child(item);
        }

        let ready = !self.busy && self.form.is_some();
        let mut buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .p(px(8.0));
        if self.tracks.len() > 1 && self.tab == Tab::Metadata {
            buttons = buttons.child(
                labelled_check(
                    &theme,
                    "renumber",
                    "Number tracks in this order",
                    self.renumber.into(),
                )
                .on_click(cx.listener(|editor, _: &ClickEvent, _, cx| {
                    editor.renumber = !editor.renumber;
                    cx.notify();
                })),
            );
        }
        let ok = button(&theme, "ok", "OK", ready).border_color(rgb(theme.accent.value()));
        let apply = button(&theme, "apply", "Apply", ready);
        let (ok, apply) =
            if ready {
                (
                    ok.on_click(cx.listener(|editor, _: &ClickEvent, window, cx| {
                        editor.apply(true, window, cx)
                    })),
                    apply.on_click(cx.listener(|editor, _: &ClickEvent, window, cx| {
                        editor.apply(false, window, cx)
                    })),
                )
            } else {
                (ok, apply)
            };
        buttons = buttons
            .child(div().flex_1())
            .child(ok)
            .child(
                button(&theme, "cancel", "Cancel", true)
                    .on_click(|_: &ClickEvent, window, _| window.remove_window()),
            )
            .child(apply);

        let mut body = div()
            .id("editor-body")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .bg(rgb(theme.list_bg.value()));
        if let Some(form) = &self.form {
            body = body.child(self.render_tab(&theme, form, cx));
        }

        div()
            .key_context("Dialog")
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|editor, _: &Confirm, window, cx| editor.apply(true, window, cx)),
            )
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
            .child(tabs)
            .child(body)
            .child(buttons)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(22.0))
                    .px(px(6.0))
                    .border_t_1()
                    .border_color(gridline)
                    .child(div().min_w(px(0.0)).truncate().child(self.status.clone())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_checked_before_writing() {
        let mut edits = TagEdits::default();
        let mut write = |field: Field, text: &str| field.write("X", text, &mut edits);
        assert!(write(Field::Year, "20x6").is_err());
        assert!(write(Field::Year, "26").is_err());
        assert!(write(Field::TrackNumber, "-1").is_err());
        write(Field::Year, "").unwrap();
        write(Field::TrackNumber, " 5 ").unwrap();
        write(Field::Artist, "A; B;").unwrap();
        assert_eq!(edits.year, Some(None));
        assert_eq!(edits.track_number, Some(Some(5)));
        assert_eq!(edits.artists.as_deref(), Some("A; B;"));
        assert_eq!(edits.title, None);
    }

    #[test]
    fn gains_accept_units_and_reject_nonsense() {
        assert_eq!(parse_gain("X", ""), Ok(None));
        assert_eq!(parse_gain("X", "-3.5 dB"), Ok(Some(-3.5)));
        assert_eq!(parse_gain("X", "−2"), Ok(Some(-2.0)));
        assert!(parse_gain("X", "loud").is_err());
        assert!(parse_gain("X", "99").is_err());
        assert!(parse_gain("X", "NaN").is_err());
    }
}
