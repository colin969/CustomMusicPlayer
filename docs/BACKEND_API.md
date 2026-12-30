# Backend API contract (for UI tasks)

Quick reference for Phase D tasks (T14–T22). Every item below exists and is
compiled/tested; signatures are current. `core` is the backend crate
(`crates/core`, no GPUI dependency); `app` depends on it and refers to it as
`core::…` (`use core::query;` etc.).

No `library` facade exists yet — the UI holds a `Db` and calls the modules
directly. There is also no config-file/dirs helper yet (T22 adds persistence).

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
    pub library_ids: Vec<i64>,    // OR semantics; empty = no restriction
    pub search: String,           // FTS5; input is sanitized inside tracks()
}   // derives Debug, Clone, Default, PartialEq, Serialize, Deserialize

pub fn tracks(db: &Db, filter: &FilterState) -> anyhow::Result<Vec<TrackRow>>;
pub fn artists(db: &Db, filter: &FilterState) -> anyhow::Result<Vec<ArtistFacet>>;
pub fn albums(db: &Db, filter: &FilterState) -> anyhow::Result<Vec<AlbumFacet>>;
```

`TrackRow` = every `tracks` column (`id, path, dir, filename, album_id, title,
track_number, total_tracks, disc_number, total_discs, year, genre, composer,
performer, comment, bitrate, sample_rate, channels, duration_ms, codec,
song_gain_db, mtime_ms, size_bytes, missing, added_at, updated_at`) **plus**
`album_title: String`, `album_artists: String` (joined `"; "`), `artists:
String` (track artists, `"; "`), `gain_db: f64` (effective gain, see Gain).

`ArtistFacet { id, name, count }`, `AlbumFacet { id, title, count }` — counts
are track counts, scoped by the other active filters.

Ordering of `tracks()`: album title (NOCASE), disc, track, title. `missing=1`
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

`TagEdits` (all `Option`; `None` = unchanged): `title, artists: Option<Vec
<String>>, album, album_artists, composers, performers, genre, year, track_number,
total_tracks, disc_number, total_discs, comment`.

## Scan — `core::scan`

```rust
pub fn scan(roots: &[PathBuf], db: &Db,
            progress: Option<&mpsc::Sender<ScanEvent>>) -> anyhow::Result<ScanStats>;
pub fn album_key(title: &str, album_artists: &[String]) -> String; // stable album id
pub const AUDIO_EXTENSIONS: &[&str]; // flac mp3 ogg opus m4a aac wav ape wv
```

`ScanEvent` variants: `Started{total}`, `Progress{scanned,total,path}`, `Added
{path}`, `Updated{path}`, `Missing{path}`, `Finished{stats}`.
`ScanStats { added, updated, unchanged, missing }`.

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
}
pub struct SplitMix64; // SplitMix64::new(seed), .below(n) -> index in [0,n)
```

## Engine (audio output) — `core::engine`

```rust
pub enum PlaybackState { Stopped, Playing, Paused }
pub struct Engine;
impl Engine {
    pub fn new() -> anyhow::Result<Engine>;   // opens default device (~250ms buffer)
    pub fn play_path(&self, path: &Path, gain_db: f64) -> anyhow::Result<()>;
    pub fn set_master_volume(&self, volume: f32);
    pub fn master_volume(&self) -> f32;
    pub fn pause(&self);  pub fn resume(&self);  pub fn stop(&self);
    pub fn seek(&self, pos: Duration) -> anyhow::Result<()>;
    pub fn elapsed(&self) -> Duration;
    pub fn is_finished(&self) -> bool;
    pub fn state(&self) -> PlaybackState;
    pub fn set_playback_config(&self, config: PlaybackConfig);
    pub fn playback_config(&self) -> PlaybackConfig;
}
pub fn sine_wave_wav(sample_rate: u32, freq: f32, seconds: f32) -> Vec<u8>;
```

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
pub struct PlaybackConfig { pub gapless_enabled: bool, pub crossfade_ms: u64 }
// Default: gapless_enabled=true, crossfade_ms=0. Serialize/Deserialize.
```

## DAO (rarely needed directly; for T20 tag write-back) — `core::db::dao`

`tracks::{find_by_id, find_by_path, insert, update, set_gain, mark_missing,
artists_for}` · `albums::{find_or_create(AlbumUpsert), by_key, set_gain,
set_libraries, album_artists, libraries_for}` · `artists::find_or_create` ·
`libraries::{find_or_create, list}`. `AlbumUpsert`/`TrackUpsert` mirror the
tables; `TrackUpsert.track_artists: Vec<(role, name)>` where role ∈
`"artist"|"composer"|"performer"`. All take `&Connection`.

Tag-edit reconcile recipe (T20): `metadata::write` → `scan::album_key` for the
new key → `albums::find_or_create` → `tracks::update` (new album_id + fields).

## Theme — `app::theme` (crate `app`)

```rust
pub struct Theme {
    pub chrome_bg: Rgb, pub list_bg: Rgb, pub gridline: Rgb, pub text: Rgb,
    pub accent: Rgb, pub selection: Rgb, pub row_height: f32, pub base_font_size: f32,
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
- Tag fixtures: `crates/core/tests/fixtures/tone.flac`, `second.mp3`

## Gotchas

- `Db`/`query`/`scan` functions all take `&Db`; lock once per operation, don't
  hold the `MutexGuard` across async/UI awaits.
- `FilterState.search` is FTS5 — pass raw text; `tracks()` sanitizes it.
- Multi-value tags are `;`-split in `metadata::read`; display strings are
  already joined with `"; "` in `TrackRow`.
- `.opus` is scanned but symphonia cannot decode Opus (no codec) — hide/avoid
  for playback; FLAC/MP3/OGG-Vorbis/M4A/WAV work.
- Engine is a one-file-at-a-time primitive; queue/cursor integration is the
  UI's job (T18).
