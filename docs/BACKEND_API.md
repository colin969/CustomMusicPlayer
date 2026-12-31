# Backend API contract (for UI tasks)

Quick reference for Phase D tasks (T14–T22). Every item below exists and is
compiled/tested; signatures are current. `core` is the backend crate
(`crates/core`, no GPUI dependency); `app` depends on it and refers to it as
`core::…` (`use core::query;` etc.).

No `library` facade exists yet — the UI holds a `Db` and calls the modules
directly. File locations are in `app::ui::Files`.

## Database — `core::db`

```rust
let db = core::db::Db::open(path)?;         // creates + migrates (WAL, FKs)
let db = core::db::Db::open_in_memory()?;   // tests
let conn = db.lock();                        // MutexGuard<rusqlite::Connection>
// Db is Clone (Arc<Mutex<Connection>>).
// core::db::TempDb::new()? -> test DB in a temp dir (auto-deleted on drop);
//   .db(), .dir(), .path()
```

Schema matches `docs/PLAN.md` §4.4 + §4.5. Libraries `Music`, `Soundtrack`,
`Audiobook`, `ASMR` are seeded.

## Query — `core::query`

```rust
pub struct FilterState {
    pub artist_id: Option<i64>,   // ALBUM artist facet (sidebar "Artist")
    pub album_id: Option<i64>,
    pub library_ids: Vec<i64>,    // empty = no restriction
    pub all_libraries: bool,      // false: in any of them, true: in all
    pub excluded_library_ids: Vec<i64>, // tracks in any of these are left out
    pub search: String,           // FTS5; input is sanitized inside tracks()
}   // derives Debug, Clone, Default, PartialEq, Serialize, Deserialize

pub fn tracks(db: &Db, filter: &FilterState) -> anyhow::Result<Vec<TrackRow>>;
pub fn sort_albums(tracks: Vec<TrackRow>, sort: Sort) -> Vec<TrackRow>; // whole albums, by album, artist or year
pub fn artists(db: &Db, filter: &FilterState) -> anyhow::Result<Vec<ArtistFacet>>;
pub fn albums(db: &Db, filter: &FilterState) -> anyhow::Result<Vec<AlbumFacet>>;
```

`TrackRow` = every `tracks` column (`id, path, dir, filename, album_id, title,
track_number, total_tracks, disc_number, total_discs, year, genre, composer,
performer, comment, bitrate, sample_rate, channels, duration_ms, codec,
song_gain_db, mtime_ms, size_bytes, missing, added_at, updated_at`) **plus**
`album_title: String`, `album_artists: String` (joined `"; "`), `artists:
String` (track artists, `"; "`), `gain_db: f64` (effective gain, see Gain) and `album_gain_db`.

`ArtistFacet { id, name, count }`, `AlbumFacet { id, title, count }` — counts
are track counts, scoped by the other active filters.

Ordering of `tracks()`: album title (NOCASE), album id, disc, track, title. `missing=1`
tracks are excluded.

## Metadata — `core::metadata`

```rust
pub fn read(path: &Path) -> anyhow::Result<TrackMetadata>;
pub fn split_multi(s: &str) -> Vec<String>;   // "A; B" -> ["A","B"]
pub fn write(path: &Path, edits: &TagEdits) -> anyhow::Result<()>;  // writes file tags
pub fn extract_cover(path: &Path) -> anyhow::Result<Option<Vec<u8>>>; // raw bytes
```

`TrackMetadata` fields: `path, title: String, artists: Vec<String>, album:
String, album_artists: Vec<String>, composers: Vec<String>, performers:
Vec<String>, genre: String, year: Option<i32>, track_number/total_tracks/
disc_number/total_discs: Option<u32>, comment: String, duration_ms: u64,
bitrate: u32, sample_rate: u32, channels: u8, codec: String`.

`TrackMetadata.raw: RawTexts { artists, album_artists, composers, performers,
genre }` holds the same fields as unsplit text, for the tag editor. Everything
else uses the split values.

`TagEdits` (`None` = unchanged): texts `title, artists, album, album_artists,
composers, performers, genre, comment: Option<String>`, written exactly as given
(empty removes the field); `year, track_number, total_tracks, disc_number,
total_discs: Option<Option<_>>` and `cover: Option<Option<Vec<u8>>>`, where
`Some(None)` removes. `write` edits a copy and renames it over the original.

## Edit — `core::edit`

```rust
pub struct TrackEdit { track_id, path, tags: TagEdits }
pub struct LibraryEdits { track_gain_db, album_gain_db: Option<Option<f64>>, libraries: Vec<(i64, bool)> }
pub fn apply(db, &[TrackEdit], &LibraryEdits) -> anyhow::Result<Outcome>;
pub fn undo(db, &Step) -> anyhow::Result<Outcome>;
pub struct Outcome { errors: Vec<String>, step: Option<Step> } // one message per failed file
```

Writes the files, then updates the library the way a scan would. Blocking: call
it in the background, then `RootView::library_changed`. Only one change runs at
a time.

`Outcome.step` takes the change back when passed to `undo`, whose own step does
it again. Tags are restored from a backup of the edited fields (`TagBackup` in
`core::metadata`), covers included. A file whose time or size changed since is
skipped and reported. Steps live in memory only.

## Album artists — `core::album_artist`

`find(db, added_since: Option<i64>) -> Vec<Suggestion>` lists albums split up by
differing or missing album artists, per folder. `Suggestion::edits(artist)` gives
the changes for `edit::apply`. Reads files: call it in the background.

## Scan — `core::scan`

```rust
pub fn scan(roots: &[PathBuf], db: &Db,
            progress: Option<&mpsc::Sender<ScanEvent>>) -> anyhow::Result<ScanStats>;
pub fn album_key(title: &str, album_artists: &[String]) -> String; // stable album id
pub const AUDIO_EXTENSIONS: &[&str]; // flac mp3 ogg opus m4a aac wav ape wv
```

`ScanEvent` variants: `Started{total}`, `Progress{scanned,total,path}`, `Added
{path}`, `Updated{path}`, `Missing{path}`, `Failed{path,error}`,
`Finished{stats}`.
`ScanStats { added, updated, unchanged, missing, moved, failed }`. Unreadable files are
counted in `failed` and skipped. `scan` locks the DB per file, so queries work
while it runs.

A new file becomes an existing track whose file is gone (`moved`) if size,
duration and tags are the same and there is exactly one candidate on both sides.

Tracks outside `roots` are marked missing, so do not scan with an empty list.
An album whose tracks were all retagged keeps its id and gain; a
split-off album inherits the gain; emptied albums are deleted. Tracks keep their
libraries. New ones join those of the folders above them, see `core::folders`.

## Libraries on folders — `core::folders`

`FolderLibraries::load(&Connection)`, then `own(folder)`, `inherited(path)` and
`source(path, library)`; `set(&Connection, folder, library, on)`. Paths must be
canonical, as in `tracks.path`. `children(folder, &FolderLibraries)` lists folders
for browsing, including ones with libraries that are gone. It reads the disk, so
call it in the background.

## Playlists — `core::playlists`

```rust
pub enum PlaylistKind { Manual, Dynamic }   // serde lowercase
pub struct Playlist { id, name, kind, filter_json: Option<String>, created_at, updated_at }
pub fn create_manual(db, name) -> anyhow::Result<i64>;
pub fn create_dynamic(db, name, &query::FilterState) -> anyhow::Result<i64>;
pub fn list(db) -> anyhow::Result<Vec<Playlist>>;
pub fn rename(db, id, new_name) -> anyhow::Result<()>;
pub fn delete(db, id) -> anyhow::Result<()>;
pub fn add_tracks(db, playlist_id, &[i64]) -> anyhow::Result<()>;
pub fn remove_track(db, playlist_id, track_id) -> anyhow::Result<()>;
pub fn resolve(db, playlist_id) -> anyhow::Result<Vec<i64>>; // manual order / dynamic re-query
pub fn tracks_of(db, &Playlist) -> anyhow::Result<Vec<TrackRow>>;
pub fn set_order(db, playlist_id, &[i64]) -> anyhow::Result<()>;   // tracks in a manual playlist
pub fn arrange(db, &[i64]) -> anyhow::Result<()>;                  // the playlists themselves
pub fn move_to(order: &[i64], moving: &[i64], to: usize) -> Vec<i64>; // for drops
```

## Queue (pure logic) — `core::queue`

```rust
pub enum RepeatMode { Off, All, One }
pub struct PlaybackQueue { /* snapshot of Vec<i64>, cursor */ }
impl PlaybackQueue {
    pub fn new(track_ids: Vec<i64>) -> Self;
    pub fn shuffle_with(&mut self, rng: &mut dyn FnMut(usize) -> usize);
    pub fn repeat(&self) -> RepeatMode;  pub fn set_repeat(&mut self, RepeatMode);
    pub fn len(&self) -> usize;  pub fn is_empty(&self) -> bool;
    pub fn current(&self) -> Option<i64>;  pub fn cursor(&self) -> Option<usize>;
    pub fn next(&mut self) -> Option<i64>;  pub fn prev(&mut self) -> Option<i64>;
    pub fn select(&mut self, track_id: i64) -> bool;
    pub fn replace(&mut self, order: Vec<i64>) -> bool; // cursor stays on its track
    pub fn rewind / end(&mut self);
}
pub struct SplitMix64; // SplitMix64::new(seed), .below(n) -> index in [0,n)
```

## Engine (audio output) — `core::engine`

```rust
pub enum PlaybackState { Stopped, Playing, Paused }
pub struct Engine;
impl Engine {
    pub fn new() -> anyhow::Result<Engine>;   // opens default device (2 x ~85 ms buffer)
    pub fn play_path(&self, path: &Path, gain_db: f64) -> anyhow::Result<()>;
    pub fn set_master_volume(&self, volume: f32);
    pub fn master_volume(&self) -> f32;
    pub fn pause(&self);  pub fn resume(&self);  pub fn stop(&self);
    pub fn seek(&self, pos: Duration);        // returns at once
    pub fn check(&self) -> anyhow::Result<()>; // logs dropouts; Err = device lost, open a new Engine
    pub fn dropouts(&self) -> u32;
    pub fn elapsed(&self) -> Duration;
    pub fn is_finished(&self) -> bool;
    pub fn state(&self) -> PlaybackState;
    pub fn set_playback_config(&self, config: PlaybackConfig);
    pub fn playback_config(&self) -> PlaybackConfig;
}
pub fn sine_wave_wav(sample_rate: u32, freq: f32, seconds: f32) -> Vec<u8>;
```

## Player (transport logic) — `core::player`

The queue belongs to the player and changes only through it. Tracks are in it
once. `queue()`, `unshuffled()` and `current()` are saved; `restore` brings them
back, paused if there was a current track, without opening the audio device.
After the library changed, pass the queued tracks to `update`. `revision()`
changes whenever the queue does.

Use this from the UI rather than `Engine` directly. It owns the queue, gapless
preloading, shuffle/repeat, volume, and skipping of unplayable files.

```rust
pub trait Output { /* play_now, enqueue, queued, pause, resume, stop, seek, elapsed, set_volume, set_gains, check */ }
impl Output for Engine {}
pub type OpenOutput = Box<dyn Fn() -> anyhow::Result<Box<dyn Output>>>;
impl Player {
    pub fn new(open: OpenOutput, seed: u64) -> Self;   // device opens on first play
    pub fn play_all(&mut self, Rc<Vec<TrackRow>>, first: Option<i64>); // replaces the queue
    pub fn skip_to(&mut self, id: i64);  pub fn play / toggle(&mut self);
    pub fn replace(&mut self, Vec<TrackRow>); // new queue, the current track goes on
    pub fn add(&mut self, Vec<TrackRow>);  pub fn remove(&mut self, &[i64]);
    pub fn reorder(&mut self, Vec<i64>);  pub fn update(&mut self, Vec<TrackRow>);
    pub fn queue(&self) -> &[i64];  pub fn queued_tracks(&self) -> Rc<Vec<TrackRow>>; // play order
    pub fn pause / stop / next / previous(&mut self);  pub fn seek(&mut self, Duration);
    pub fn set_shuffle / set_repeat / set_gapless / set_volume(&mut self, ..);
    pub fn preview_gains(&self, impl Fn(&TrackRow) -> f64); // heard until update()
    pub fn tick(&mut self);                            // poll while playing
    pub fn state / current / elapsed / duration / shuffle / repeat / volume(&self);
    pub fn take_error(&mut self) -> Option<String>;
}
```

**The audio callback must never block.** Each track is read, decoded and
resampled to the device format on its own thread (`core::readahead`), about
10 s ahead, into a lock-free ring; the callback only copies samples. Do not
append a `Decoder` to the rodio player directly: a slow disk read would then
stall the callback and cause a buffer underrun. If the ring does run dry,
silence plays and the position waits. `Player::tick` reopens a lost device and
resumes. Volume is available in decibels as `Player::volume_db`.

`Engine::play_path` *queues* when gapless is on; `Engine::play_now` cuts.

## Cover art — `core::art`

```rust
pub fn find_cover(track: &Path) -> Option<Vec<u8>>; // embedded, else cover/folder/front/album.{jpg,jpeg,png,webp}
```

`fingerprint(track) -> Option<u64>` changes when the cover might have.

In the UI go through `app::ui::art::ArtCache`, which loads in the background,
keeps small copies on disk and scales to the exact pixel size.

## Gain — `core::gain`

```rust
pub fn db_to_linear(db: f64) -> f64;    // 10^(db/20)
pub fn linear_to_db(linear: f64) -> f64; // 20*log10(linear)
```

Effective gain is already computed in SQL and exposed as `TrackRow.gain_db`
(`COALESCE(song_gain_db, album_gain_db, 0.0)`). Engine applies
`master_volume * db_to_linear(gain_db)` per track. The UI should show and use
`gain_db` for display, and pass it to `Engine::play_path`.

## Config — `core::config`

```rust
pub struct Config { library_roots, theme: String, restore_filter: bool, playback: PlaybackConfig } // TOML
pub struct SavedState { volume, shuffle, repeat, filter, sort }                                          // JSON
// Both: load(path) (defaults if there is no file, an error if it is broken), save(path) (atomic).
pub struct PlaybackConfig { pub gapless_enabled: bool, pub crossfade_ms: u64 }
// Default: gapless_enabled=true, crossfade_ms=0. Serialize/Deserialize.
```

## DAO (rarely needed directly) — `core::db::dao`

`tracks::{find_by_id, find_by_path, insert, update, set_gain, mark_missing,
artists_for, set_libraries, libraries_for}` · `albums::{find_or_create(AlbumUpsert), by_id, by_key, rename, set_gain,
album_artists}` · `artists::{find_or_create, english_name, set_english_name}` ·
`libraries::{find_or_create, list, rename, delete}`. `AlbumUpsert`/`TrackUpsert` mirror the
tables; `TrackUpsert.track_artists: Vec<(role, name)>` where role ∈
`"artist"|"composer"|"performer"`. All take `&Connection`.

## Theme — `app::theme` (crate `app`)

```rust
pub struct Theme {
    pub chrome_bg: Rgb, pub list_bg: Rgb, pub gridline: Rgb, pub text: Rgb,
    pub accent: Rgb, pub selection: Rgb, pub hover: Rgb, pub row_height: f32, pub base_font_size: f32,
}
impl Theme {
    pub fn light() -> Self;  pub fn dark() -> Self;
    pub fn from_json_str(&str) -> Result<Self, serde_json::Error>;
    pub fn load_or_default(path) -> Self;
}
pub struct Rgb(u32);  // Rgb::value() -> u32 for gpui::rgb(rgb.value())
```

## Assets (committed)

- `crates/app/assets/themes/light.json`, `dark.json`
- `crates/app/assets/fonts/NotoSansCJKjp-Regular.otf`, `-Bold.otf` (+ `OFL.txt`)
- Test album (not committed): `test_audio/album/*.flac` + `cover.jpg`
- Tag fixtures: `crates/core/tests/fixtures/tone.flac`, `second.mp3`, `tone.opus`

## Gotchas

- `Db`/`query`/`scan` functions all take `&Db`; lock once per operation, don't
  hold the `MutexGuard` across async/UI awaits.
- `FilterState.search` is FTS5 — pass raw text; `tracks()` sanitizes it.
- Multi-value tags are `;`-split in `metadata::read`; display strings are
  already joined with `"; "` in `TrackRow`.
- Opus is played by `core::opus`: symphonia reads the file, the system's libopus
  (found with pkg-config when building) decodes it, because symphonia cannot.
  Mono and stereo only. `engine::open_source` picks it by content, not by name.
- UI commands are actions in `ui::menu`; `RootView` handles them. They only
  arrive while something inside `RootView` has focus.
