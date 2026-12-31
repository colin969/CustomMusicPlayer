# Custom Music Player — Implementation Plan

Native Linux media player in **Rust + GPUI**, styled after foobar2000.
This document is the working plan;
it is meant to be updated as decisions are made.

---

## 1. Goals and scope

Build a native Linux executable that:

1. Looks and behaves like the foobar2000 reference layout (menu bar, transport
   bar, faceted filter sidebar, grouped tracklist table, status bar, album art).
2. Uses **Noto Sans CJK JP** at **9pt** (≈12px) as the default font, with
   **smoothly scaled** album art (no aliasing).
3. Applies **per-song and per-album volume offsets (dB)**, song taking
   precedence over album.
4. Supports **"libraries"** — user-defined tags on tracks (Music, Soundtrack,
   Audiobook, ASMR, …) with a multiselect filter that scopes playback/shuffle.
5. Provides an in-app **tag editor** (Metadata / Details / ReplayGain / Artwork
   tabs) that reads and **writes file tags** back on edit.
6. Provides **playlists** — manual (add albums/songs) and dynamic (saved filters
   resolved live).

Explicitly out of scope (for now): streaming services, ReplayGain analysis,
video, device sync, crossfade and (for now) a general search box.
Gapless playback and playlists are in scope (§4.5, §6).

---

## 2. Key design decisions

| Decision | Choice | Rationale |
|---|---|---|
| UI framework | GPUI (standalone `gpui` + `gpui_platform`) | Requirement; GPU-rendered, native windows, menus, actions. |
| Language | Rust (stable) | Requirement. |
| Database | **SQLite** (WAL mode) | Relational + indexed queries + transactions; far more than enough for a 100k-track library. |
| Metadata read/write | `lofty` | De-facto Rust tag library (ID3v2/Vorbis/MP4/FLAC). |
| Audio decode/output | `rodio` (+ `symphonia` codecs via rodio features) | Simple, correct playback; gapless configurable. |
| Theming | Style-token layer + JSON themes; ship light & dark | Themeable by design, user-customizable. |
| Playlists | Manual + dynamic (saved filters) | Both kinds required. |
| App-owned metadata | Stored **only in SQLite** (volume offsets, library tags) | Keeps tag files untouched; survives retags. |
| Concurrency | UI on main thread; scan/decode/tag-IO on `cx.spawn`/background executor | GPUI single-threaded UI; background CPU work. |
| File-change policy | Tags treated as immutable between scans; **rescan** reconciles via mtime+size | See §7. |

---

## 3. Crate / module layout

Single workspace with a split that lets us test the backend headlessly:

```
CustomMusicPlayer/
├── crates/
│   ├── core/              # backend, no GPUI dependency
│   │   ├── src/
│   │   │   ├── db/        # schema, migrations, queries (rusqlite)
│   │   │   ├── metadata/  # lofty wrappers: read/write tags, multi-value split, art extraction
│   │   │   ├── scan/      # filesystem walker + reconciler
│   │   │   ├── query/     # filter state -> SQL builder
│   │   │   ├── library/   # Library facade: high-level ops + change events
│   │   │   ├── playback/  # queue, shuffle, gain math, rodio sink
│   │   │   └── config/    # settings load/save (XDG)
│   │   └── tests/         # DB, scan, query, gain-precedence tests
│   └── app/               # GPUI frontend
│       ├── src/
│       │   ├── main.rs    # application() bootstrap
│       │   ├── theme/     # style tokens, JSON theme loading, font setup
│       │   ├── ui/        # components: menu, transport, sidebar, tracklist, statusbar, art
│       │   ├── state/     # AppState entity (filter, selection, playback state)
│       │   └── windows/   # main window + tag editor dialog + library manager
│       └── assets/fonts/  # bundled Noto Sans CJK JP (OFL)
```

Dependency direction: `app` depends on `core` only. `core` has no GPUI
dependency, so the index/scan/query/gain logic is testable with plain `cargo test`.

---

## 4. Data model

### 4.1 Entities

- **Track** — one audio file. Holds scalar tags (title, numbers, year, genre,
  comment, bitrate, sample rate, channels, duration, codec, path, mtime/size).
- **Album** — grouping of tracks. Has its own tags (title, year, genre) and the
  app-owned `album_gain_db`.
- **Artist** — a distinct, normalized name string. Roles distinguish where it
  appears: **album artist**, **track artist**, **composer**, **performer**.
  (foobar's sidebar "Artist" facet = album artist; the track column = track
  artist.)
- **Library** — an app-owned tag (e.g. Music, Soundtrack, Audiobook, ASMR),
  many-to-many with tracks. (With albums until 2026-12-30.)
- **Cover art** — either embedded in the file or a loose image in the album
  folder; we extract once and cache to disk + memory.

### 4.2 Multi-value tags (`;` split)

Any tag that may hold multiple values (`Artist`, `Album Artist`, `Composer`,
`Performer`, `Genre`) is split on `;`, each part trimmed, empty parts dropped.
The database stores **one row per value** in the join tables; a
`display`/computed form reconstructs `A; B` for the UI. This is what makes
`A; B` become two album-artist rows and lets the sidebar facet "A" and "B"
separately.

### 4.3 Album identity

Albums are keyed by a stable **`key = normalize(title) || NUL || sorted(normalized album artist names)`**
(rather than a synthetic autoincrement id), so an album survives a rescan that
re-reads the same tags. App-owned metadata (`album_gain_db`) is
attached to this key. When a retag changes an album's title/artists (see §7),
we migrate the app metadata to the new key.

### 4.4 Schema (SQLite)

```sql
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE libraries (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE
);
-- seeded: Music, Soundtrack, Audiobook, ASMR (user-extensible)

-- Libraries that new tracks in a folder join (migration 6, replacing a default
-- library). Canonical paths.
CREATE TABLE folder_libraries (
    path TEXT NOT NULL,
    library_id INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    PRIMARY KEY (path, library_id)
);

CREATE TABLE artists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE
);

CREATE TABLE albums (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,            -- stable identity (§4.3)
    title TEXT NOT NULL,
    year INTEGER,
    genre TEXT,
    album_gain_db REAL,                  -- NULL = no album offset
    cover_path TEXT,                     -- cached art file in cache dir
    cover_hash TEXT                      -- content hash for cache invalidation
);

CREATE TABLE album_artists (
    album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    artist_id INTEGER NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
    position INTEGER NOT NULL DEFAULT 0, -- preserve order of "A; B"
    PRIMARY KEY (album_id, artist_id)
);

-- Replaced album_libraries in migration 5.
CREATE TABLE track_libraries (
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    library_id INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    PRIMARY KEY (track_id, library_id)
) WITHOUT ROWID;

CREATE TABLE tracks (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    dir TEXT NOT NULL,
    filename TEXT NOT NULL,
    album_id INTEGER REFERENCES albums(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    track_number INTEGER,
    total_tracks INTEGER,
    disc_number INTEGER,
    total_discs INTEGER,
    year INTEGER,
    genre TEXT,
    composer TEXT,          -- display string; normalized rows live in track_artists
    performer TEXT,
    comment TEXT,
    bitrate INTEGER,        -- bits/sec
    sample_rate INTEGER,
    channels INTEGER,
    duration_ms INTEGER,
    codec TEXT,
    song_gain_db REAL,      -- NULL = inherit album offset
    mtime_ms INTEGER,       -- for change detection
    size_bytes INTEGER,
    missing INTEGER NOT NULL DEFAULT 0,  -- soft-delete (see §7)
    added_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE track_artists (
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    artist_id INTEGER NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('artist','composer','performer')),
    position INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (track_id, artist_id, role)
);

-- Indexes for the common read paths
CREATE INDEX idx_tracks_album     ON tracks(album_id);
CREATE INDEX idx_tracks_missing   ON tracks(missing);
CREATE INDEX idx_tracks_title     ON tracks(title COLLATE NOCASE);
CREATE INDEX idx_album_artists_artist ON album_artists(artist_id);
CREATE INDEX idx_track_artists_artist ON track_artists(artist_id);
CREATE INDEX idx_track_libraries_lib   ON track_libraries(library_id);

-- Full-text search (title / album title / artist / composer)
CREATE VIRTUAL TABLE track_search USING fts5(
    title, album_title, artist_names, composer_names,
    content=''  -- contentless; populate via triggers on tracks/artists/albums
);
-- + INSERT/DELETE triggers keeping track_search in sync
```

Volume-offset precedence is computed in SQL so filtering and display agree:

```sql
COALESCE(t.song_gain_db, a.album_gain_db, 0.0) AS effective_gain_db
```

### 4.5 Playlists

Two kinds, both first-class:

- **Manual ("traditional")** — user adds albums or individual songs; stored
  order in `playlist_tracks(playlist_id, track_id, position)`.
- **Dynamic** — a saved `FilterState` (same struct as search/facets); tracks are
  resolved live from `query::tracks(saved_filter)` when viewed, so they stay
  current with the library. Can optionally be pinned to a snapshot for stable
  ordering.

```sql
CREATE TABLE playlists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('manual','dynamic')),
    filter_json TEXT,                 -- dynamic: serialized FilterState
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    position INTEGER NOT NULL DEFAULT 0  -- order in the sidebar
);
CREATE TABLE playlist_tracks (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, track_id)
);
```

Playback/shuffle can be scoped to a playlist instead of the active filter.

---

## 5. Backend structure (`core`)

### 5.1 `db`

- Schema + versioned migrations (a `schema_version` table, apply in order).
- A thin DAO per aggregate (tracks, albums, artists, libraries) using
  `rusqlite`, all writes inside transactions.
- One connection behind `Arc<Mutex<Connection>>` (or a 2–3 conn pool). WAL lets
  the UI read while a background scan writes.
- App metadata edits (gain offsets, library tags) are tiny `UPDATE`/`INSERT`
  statements — no full re-index.

### 5.2 `metadata`

- `read(path) -> TrackMetadata` via lofty: all mapped tags, duration/bitrate/
  sample-rate/channels/codec (lofty's properties), embedded art frames.
- `split_multi(s) -> Vec<String>` on `;` (trim, dedupe, drop empty).
- `write(path, edited_fields)`: writes only the fields the user changed;
  texts are written exactly as typed in the tag editor, where the user adds
  the `;` separators. Splitting happens only when the library reads them.
- Art extraction: pick embedded cover (prefer front cover), else folder scan
  (`cover.*`, `folder.*`). The app keeps one small copy per cover (JPEG, or PNG
  if see-through), sized for the largest preview, in
  `$XDG_CACHE_HOME/custom-music-player/covers/`. Its name comes from the
  original's path, time and size, so a changed cover gets a new copy. Originals
  and music folders are never written to for this.

### 5.3 `scan`

Inputs: configured **library roots** (folders). Pipeline:

1. Walk roots; collect candidate files by extension (`flac,mp3,ogg,opus,m4a,
   aac,wav,ape,wv`).
2. Canonicalize paths; skip hidden dirs / a deny-list.
3. For each file, read `mtime_ms` + `size_bytes` cheaply; compare against DB.
   - **New** path → full tag read → insert track, find-or-create album +
     artists, attach the libraries of the folders above it (§9), extract art.
   - **Changed** (mtime/size differ) → full tag read → update track + album,
     reconcile artists/libraries (preserving app metadata by album key).
   - **Unchanged** → skip.
4. Diff the other direction: DB paths that no longer exist → mark `missing=1`
   (soft-delete; keeps offsets/libraries/playlist membership so they return if
   the file comes back).
5. Emit progress events to the UI (`Scanned n/total`, `Added`, `Updated`,
   `Missing`).

### 5.4 `query`

The filter state is a plain struct:

```rust
struct FilterState {
    artist_id: Option<i64>,      // sidebar "Artist" facet (album artist)
    album_id: Option<i64>,       // sidebar "Album" facet
    library_ids: Vec<i64>,       // active libraries (empty = all)
    all_libraries: bool,         // in all of them, not just any
    excluded_library_ids: Vec<i64>, // leave out tracks in any of these
    search: String,              // FTS query (empty = none)
}
```

`query::tracks(filter) -> Vec<TrackRow>` builds one SQL statement:

```sql
SELECT t.*, a.title AS album_title,
       COALESCE(t.song_gain_db, a.album_gain_db, 0.0) AS gain_db,
       group_concat(ar.name, '; ') AS album_artists
FROM tracks t
JOIN albums a ON a.id = t.album_id
JOIN album_artists aa ON aa.album_id = a.id
JOIN artists ar ON ar.id = aa.artist_id
WHERE t.missing = 0
  AND (:artist IS NULL OR a.id IN (SELECT album_id FROM album_artists WHERE artist_id = :artist))
  AND (:album  IS NULL OR a.id = :album)
  AND (:libs_empty OR t.id IN (
        SELECT track_id FROM track_libraries WHERE library_id IN :libs))
GROUP BY t.id
ORDER BY a.title, t.disc_number, t.track_number, t.title;
```

- **Facets** (`distinct_artists`, `distinct_albums`, with counts) are separate
  grouped queries, themselves scoped by the *other* active filters (foobar-style
  "facets" that shrink as you filter).
- **Library filter semantics**: a track matches if it is in *any* of the selected
  libraries (OR), or in *all* of them (AND) if switched. Empty selection = no restriction. Per track, so that e.g.
  instrumentals can be kept out of an album. Measured with 20,000 tracks before
  the change: no slower than per album (one large library 131 ms instead of
  187 ms for all four queries, a small one 22 ms instead of 35 ms).
- Playing something from a filtered list queues that list, so "shuffle only the
  libraries I selected" falls out naturally.

### 5.5 `library` (facade)

Owns the DB handle + config. Public operations used by the UI:

```
scan_roots() -> progress stream
tracks(filter) / artists(filter) / albums(filter)
set_track_gain(track_id, Option<f64>)
set_album_gain(album_id, Option<f64>)
set_track_libraries(track_id, Vec<library_id>)
create_playlist(name, Manual|Dynamic(filter)) / add_to_playlist(...) / resolve_playlist(id)
edit_tags(track_ids, field_edits)   # writes files + DB, reconciles artists/albums
```

Emits a change notification (channel) after mutations so the UI refreshes only
what changed.

---

## 6. Playback & volume offsets

### 6.1 Queue and shuffle

- The **play queue** is a temporary playlist of its own (user's choice,
  2026-12-30). Double-clicking a track anywhere but in the queue replaces it with
  the list shown, starting at that track, so the music carries on; playing
  several selected tracks (Enter or the context menu) replaces it with just
  those. Changing the filter or view does not touch it.
- In the queue view, double-clicking skips to that track. Tracks can be
  reordered and removed as in a manual playlist, and added from anywhere with
  Add to Queue or by dropping them on the queue. They go last; a track is only in
  the queue once.
- Replace Queue makes the selected tracks the queue without starting them or
  interrupting the current one. In the last 3 seconds of a track the next one is
  already loaded, so that still plays first.
- The current track plays on if it is removed; the one after it follows.
- **Shuffle** = Fisher–Yates of the queue; the view shows the play order.
  Turning it off restores the original order. Repeat off/all/one.
- The queue is saved, playing or not. The play button starts it when stopped; if
  it is empty, it starts what the table shows.

### 6.2 Gain application

Effective offset per track:

```
effective_db = song_gain_db ?? album_gain_db ?? 0.0
linear_gain  = 10^(effective_db / 20)
```

The master volume multiplies on top. The gain is applied to samples as they
leave the decode-ahead buffer, so changing it is heard at once.
Song precedence is handled by the `COALESCE` above, so the UI shows the same
number the player applies.

### 6.3 Playback engine

- `rodio::OutputStream` + `Sink` on a dedicated thread (rodio already manages
  its own audio thread). Decode via symphonia-backed `Decoder` for
  FLAC/MP3/OGG/Opus/M4A/WAV.
- Transport state machine: `Stopped / Playing / Paused`, current track, elapsed
  position (polled timer), next/prev, seek.
- Status bar fields (item count, "Paused: artist - title", total length, codec
  line) come from this state.

---

## 7. When to update the index (external-change policy)

**Recommendation: assume tags are immutable while the app runs, but do not
assume files never change on disk.**

- The app is the authority for tag edits made in-app; those go through
  `metadata::write` + an immediate DB update, so DB and files stay in sync.
- External changes (files added/removed/re-tagged by another program) are picked
  up by **Rescan**, which diffs `(mtime, size)` to find new/changed files and
  diffs directory listings to find missing files. No `inotify` watcher in the
  first pass; a `notify`-crate watcher is a later enhancement.
- **App-owned metadata survives external retags**: because albums are keyed by
  `(title, album artists)`, a re-tag that leaves identity unchanged keeps its
  offset, and tracks keep their libraries. If a whole album is renamed it keeps its settings; if
  its new name is an album that already exists, the two merge and the existing
  album's settings win.
- **Moved files** keep their track, and with it playlists and offsets, when the
  match is certain (T23).

The app also rescans in the background at every start. Unchanged files are only
checked by time and size, so this is quick and the window is usable meanwhile.

---

## 8. UI plan (GPUI)

### 8.1 Layout

```
┌ Menu bar: File Edit View Playback Library Help ────────────────┐
├───────────────┬───────────────────────────────────────────────┤
│ Artist facet  │  Album-grouped tracklist table                 │
│ (album artist)│   [album art][album artist / album title]      │
│ All (N)       │   rows: Artist | # | Title | Album | Year | …  │
│ A             │   (bitrate | length)                           │
│ B             │                                                │
├───────────────┤                                                │
│ Album facet   │                                                │
│ All (N)       │                                                │
│ …             │                                                │
├───────────────┤                                                │
│ Playlists /   │                                                │
│ Library multi-│                                                │
│ select filter │                                                │
├───────────────┴───────────────────────────────────────────────┤
│ [transport bar: stop/pause/play/prev/next | seek bar]         │
│ [album art]  Status bar: N items | Playing: … | total length   │
│              FLAC | 1797 kbps | 48000 Hz | Stereo | 3:09/3:33  │
└────────────────────────────────────────────────────────────────┘
```

Components:

- **MenuBar** — `cx.set_menus` with File/Edit/View/Playback/Library/Help and
  matching actions + key bindings.
- **TransportBar** — buttons + seek slider. Sits directly above the status bar,
  unlike in foobar, so the seek slider is next to the playing time (user's
  choice, 2026-12-30). Output selector dropdown: later.
- **ArtistFacet / AlbumFacet** — virtualized lists with counts. The `All (N)`
  row counts the artists or albums listed.
- **Library row** — one line in the sidebar naming the active library filter.
  Clicking it opens the filter in the power menu.
- **Power menu** (`ui/power.rs`, Ctrl+P) — a floating tree of options picked with
  single keys; the user names the keys. It takes every key while open. Esc
  closes, Backspace goes back a level. So far: `L` library filter, with 1–9 and 0
  (then with Ctrl) to toggle libraries (right click leaves one out),
  `O` for AND/OR and `A` for no filter.
- **TrackTable** — `uniform_list`-style virtualized rows mixing two row types:
  album group headers (art thumbnail + "album artist / album title") and track
  rows with columns Artist | # | Title | Year | Bitrate | Length.
  Follows the `data_table` example (columns + custom scrollbar). The queue and
  manual playlists have their own order, so they are a flat list without album
  headers and art, but with an Album column after the title. Dragging from empty space (the art column, the gap below a
  short album, below the last track) selects tracks; dragging a track moves it.
- **StatusBar** — item count, playback status, totals, codec line, volume slider.
  Clicking the text under the volume swaps it for the offsets of the playing
  album and track, and back (`ui/gain.rs`). Those go ±12 dB in steps of 0.5;
  right click removes one. Volume and offsets are drawn as ramps, seeking as a
  plain bar, like the reference.
- **ArtPanel** — bottom-left album art (currently playing), smoothly scaled.

### 8.2 Theme / fonts / images

- **Theme system first**: a `theme/` style layer defines named tokens (colors,
  spacing, font size, row height, borders). Themes are **JSON files**
  (`themes/light.json`, `themes/dark.json`) loaded at startup; ship light
  (foobar-like: `#f0f0f0` chrome, white lists, `#e0e0e0` gridlines) and dark.
  Components read tokens through the theme and never hardcode colors, so
  custom themes are drop-in JSON.
- Default font **Noto Sans CJK JP**: bundle the OTFs (OFL license) and load via
  `cx.text_system().add_fonts(...)`; set `.font_family("Noto Sans CJK JP")` and
  `.text_size(px(12.0))` (9pt ≈ 12px at 96 DPI). Note the CJK JP faces cover
  Latin + kana/kanji, matching the reference's mixed-language tracklists.
- **Image smoothing**: GPUI samples images on the GPU (linear filtering) — no
  nearest-neighbor aliasing. Pre-decode each cover once (to the display size)
  and reuse a shared image cache so large artwork isn't resampled every frame.

### 8.3 Tag editor dialog

- Non-modal window with tabs: **Metadata / Details / ReplayGain / Artwork**.
- Metadata tab: two-column table (`Name | Value`) of editable tags, including
  the multi-value fields shown as the raw text in the file, on one line.
- Artwork tab: show/extract/remove embedded art.
- Buttons: **Tools / OK / Cancel / Apply**, plus a `Ready.` status bar.
- **Multi-track editing**: select N tracks → fields that differ show
  `<mixed>`/blank; editing a field applies to all selected tracks.
- On Apply: `metadata::write` each changed field to the file(s), then update DB
  and reconcile artist/album rows (handles title/artist changes and the
  resulting album-key migration).

---

## 9. Libraries feature

- Seeded `Music`, `Soundtrack`, `Audiobook`, `ASMR`; users can add/rename/remove
  libraries.
- Libraries can be set on folders (Library > Folder Libraries…, or the button
  next to a music folder in the preferences). New tracks join those of every
  folder above them. Without any they are in no library and only show under
  "All"; nothing is tagged by default.
- Only newly scanned tracks: known ones never change, also when moved, retagged
  or when the folder's libraries change.
- New tracks also join the libraries that all tracks of their album are in, apart
  from those the others got from their own folders.
- UI: the library filter in the power menu (§8); the set of selected libraries is part of
  `FilterState` and scopes the tracklist *and* shuffle/playback.
- **Default: no library filter active** (show everything). Filter state is
  persisted and restored on startup if the preference enables it (§10).
- The Libraries submenu of the track context menu, or the tag editor's "Details"
  tab, sets the libraries of the selected tracks. For a
  whole album, select it by its heading.

---

## 10. Config & data locations (Linux)

```
$XDG_CONFIG_HOME/custom-music-player/config.toml   # library roots, UI prefs,
                                                   # restore-filter-on-startup,
                                                   # gapless setting
$XDG_CONFIG_HOME/custom-music-player/themes/*.json # themes (light, dark, custom)
$XDG_DATA_HOME/custom-music-player/library.db      # SQLite (WAL + -shm/-wal)
$XDG_DATA_HOME/custom-music-player/state.json      # volume, modes, filter, queue
$XDG_CACHE_HOME/custom-music-player/covers/        # extracted + thumbnail art
```

---

## 11. Decisions made / still open

Resolved: show **everything** by default (no library filter); tag editor
**writes back** to files; **gapless** is configurable; **playlists**
(manual + dynamic) are in scope; **light + dark** themes both ship, JSON-based.

Decided on 2026-12-30: no crossfade or general search box for now;
drag and drop for playlists; undo covers tag edits only (docs/TASKS.md, Phase E).

Provisional choices, made while building T22:
1. **Library roots**: built as a native folder picker (also in `config.toml`).
2. **Filter restore**: built as opt-in (off by default) in Preferences.

---

## 12. Milestones

Granular, agent-sized tasks with per-task verification are in
[TASKS.md](./TASKS.md); the milestones below map 1:1 to task phases.

1. **Scaffold** — workspace, `cargo add gpui gpui_platform`, Linux deps, GPUI
   hello-window builds & runs on this machine.
2. **Core DB** — schema + migrations + DAO tests.
3. **Metadata + scan** — lofty read, multi-value split, folder scan → populate
   DB; tests with generated fixture files.
4. **Theme layer** — style tokens + JSON themes (light, dark); Noto font.
5. **Read UI** — track table (grouped), artist/album facets, album art, status
   bar, themed.
6. **Playback** — rodio engine, transport, seek, queue + shuffle, **gain
   offsets** (song > album), gapless option.
7. **Libraries** — seeded tags, default Music on scan, multiselect filter
   scoping list + shuffle, filter persistence.
8. **Playlists** — manual + dynamic (saved filters); playback scoping.
9. **Tag editor** — metadata/details/artwork tabs, multi-value edit, write-back,
   album-key migration.
10. **Rescan & reconcile** — mtime/size diff, missing-file soft-delete, metadata
    migration.
11. **Polish** — drag and drop, undo, keyboard use, launcher, large libraries.
