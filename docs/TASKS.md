# Task breakdown

Granular, ordered tasks. Each task is self-contained, lists its dependencies and — critically — how to
**verify** it (tests or a visual check) before it's considered done.

The architecture this implements lives in [PLAN.md](./PLAN.md); GPUI API notes
in [gpui/](./gpui/).

## How to use this file

- Direct an agent at one task ID (e.g. "do T05").
- The agent must complete the task **and** run its "Verify" steps, reporting
  results. A task is done only when its verification passes.
- Dependencies must be done first (listed under each task).
- Backend tasks (T04–T10, T11–T13) are verifiable with plain `cargo test`
  (no display needed). UI tasks (T14–T22) are verified by building/running and
  headless tests and a
  screenshot comparison (see "Visual QA").
- Tests use a temporary SQLite DB and a temporary fixture tree — no real music
  library, no committed binary blobs except tiny tag fixtures (a few KB).

---

## Visual QA (after each UI task)

For any UI task (T14–T22) and at the integration stage:

1. Add or update headless tests in `crates/app/tests/ui.rs` and take
   screenshots in both themes (see "Testing the UI" in [TESTING.md](TESTING.md)).
2. Read the images, compare them against [PLAN.md](./PLAN.md) §8 and
   list *specific* deviations.
3. Fix each one, or record it as deferred with the reason.

Checklist (derived from foobar2000):

- Menu bar: File / Edit / View / Playback / Library / Help.
- Transport bar with controls + seek slider, directly above the status bar (the
  user's choice; foobar has it at the top). No output dropdown yet.
- Left sidebar: Artist facet, Album facet, playlists/library filter, bottom-left
  art panel.
- Main track table grouped by album with art thumbnails; column order
  Artist | # | Title | Year | Bit rate | Length. Lists without art also have
  Album, after the title.
- Bottom status bar: item count, "Paused/Playing: artist - title", total length,
  codec line, volume slider.
- Default font renders CJK (Noto Sans CJK JP) at ~12px (9pt); album art is
  smoothly scaled (no nearest-neighbor aliasing).


---

## Phase A — Foundations

### ✅ T01 — Workspace scaffold + GPUI hello window
- Create Cargo workspace: `crates/core` (no GPUI dep) + `crates/app` (depends on
  `core`).
- Add `gpui` + `gpui_platform` (features `wayland`, `x11`), plus `serde`,
  `serde_json`, `rusqlite`, `lofty`, `rodio`, `anyhow`, `thiserror`.
- `app` opens a GPUI window with a centered label.
- Verify: `cargo build` succeeds; `cargo run -p app` opens a window on this
  machine (manual). Record exact system deps still missing (see
  [gpui/getting-started.md](./gpui/getting-started.md)).

### ✅ T02 — Theme layer + JSON themes
- `core` or `app`: `Theme` struct with named tokens (chrome bg, list bg,
  gridline, text, accent, selection, row height, base font size).
- JSON loader with fallback to defaults; ship `themes/light.json` +
  `themes/dark.json`; light matches the foobar palette.
- Verify: unit tests — valid JSON loads, missing/partial JSON falls back to
  defaults, dark/light differ.

### ✅ T03 — Fonts
- Acquire Noto Sans CJK JP (regular + bold; OFL). Bundle in
  `crates/app/assets/fonts`; if too large, load the system-installed family via
  fontconfig with a bundled fallback.
- Load via `cx.text_system().add_fonts(...)`; set default
  `.font_family("Noto Sans CJK JP")` and `.text_size(px(12.0))` (9pt ≈ 12px).
- Verify: window renders a CJK + Latin mixed string in the expected face;
  screenshot shows no tofu boxes.

---

## Phase B — Backend core (verifiable with `cargo test`)

### ✅ T04 — DB schema + migrations
- Implement the schema in PLAN.md §4.4 (tables, indexes, FTS5 virtual table +
  triggers), versioned migrations, `PRAGMA journal_mode=WAL`.
- Connection helper (`Arc<Mutex<Connection>>`) + open-in-temp-dir for tests.
- Verify: migration tests — fresh DB applies all migrations; reopen is
  idempotent; schema_version correct.

### ✅ T05 — DAO layer
- CRUD for tracks/albums/artists/libraries + join helpers (album_artists,
  track_artists with roles, album_libraries), all transactional.
- Multi-value insert/split lives here (find-or-create artist, position order).
- Verify: tests — create album with `A; B` album artists → two rows, order
  preserved; reassign works; cascades clean up.

### ✅ T06 — Metadata reader (lofty wrapper)
- `read(path) -> TrackMetadata`: title, artist(s), album, album artist(s),
  composer, performer, year, genre, track/disc numbers, comment, duration,
  bitrate, sample rate, channels, codec; embedded art extraction.
- `split_multi("A; B") -> ["A","B"]` (trim/dedupe/drop empty) — pure, unit-tested.
- `write(path, edited_fields)` for write-back (used by T20).
- Verify: tests against 2–3 committed tiny tagged fixtures (a few KB each) +
  pure-function tests for splitting and codec/duration parsing.

### ✅ T07 — Scanner
- Walk library roots; extension filter; canonicalize paths; cheap `(mtime,size)`
  pre-check.
- Upsert pipeline: new → insert + default `Music` library; changed → update +
  reconcile by album key; unchanged → skip; missing → soft-delete
  (`missing=1`). Progress events emitted.
- Verify: tests with a temp fixture tree — first scan inserts, second scan
  no-ops, edited file updates, deleted file marked missing, new album gets
  `Music`.

### ✅ T08 — Query engine
- `FilterState { artist_id, album_id, library_ids, search }` →
  `query::tracks(filter)` SQL (GROUP BY with album artists via `group_concat`).
- Facet queries: `artists(filter)`, `albums(filter)` with counts, scoped by the
  other active filters.
- Library filter = OR semantics; empty = no restriction.
- Verify: seeded-DB tests — facet counts shrink under filtering; library filter
  includes only matching albums; order by album/disc/track.

### ✅ T09 — Gain precedence
- `effective_gain_db = song_gain_db ?? album_gain_db ?? 0.0` implemented as SQL
  (COALESCE) and exposed through the query row; `db_to_linear(20*log10)` helper.
- Verify: tests — song set beats album; album only; neither → 0; dB→linear math
  round-trips.

### ✅ T10 — Playlists
- Schema + DAO for manual playlists (ordered `playlist_tracks`) and dynamic
  playlists (serialized `FilterState` in `filter_json`).
- `resolve_playlist(id)` → `Vec<track_id>`: manual returns stored order;
  dynamic runs `query::tracks(saved_filter)`.
- Verify: tests — manual order round-trips; dynamic re-resolves after a DB
  change; deleting a playlist cascades.

---

## Phase C — Playback

### ✅ T11 — Queue, shuffle, repeat (pure logic)
- `PlaybackQueue`: snapshot of `Vec<track_id>`, cursor, next/prev, Fisher–Yates
  shuffle with an injectable/seedable RNG, repeat off/all/one.
- Verify: unit tests — seeded shuffle deterministic; repeat-one stays; prev
  boundary behavior.

### ✅ T12 — Audio output via rodio
- Engine: `OutputStream` + `Sink`; decode via symphonia-backed `Decoder`;
  `set_volume(master * db_to_linear(effective_gain))` per track.
- Transport state machine (Stopped/Playing/Paused), elapsed timer, seek.
- Verify: decode smoke test (generate a WAV in memory, assert samples decode);
  manual listen check via a generated tone file.

### ✅ T13 — Gapless / crossfade configuration
- Config keys `gapless_enabled`, `crossfade_ms`; engine reads them and applies
  at minimum gapless (pre-decode next track); crossfade DSP may start minimal.
- Verify: config round-trip test; manual check that toggling gapless works on
  two consecutive tracks.

---

## Phase D — UI (verified by headless tests + Visual QA)

### Open defects

None. The seven found when validating T14–T16 (2026-12-30) are fixed and
covered by tests in `crates/app/tests/ui.rs` and `crates/core/src/scan.rs`.
List new ones here.

### Deferred

- A field stored as separate entries is shown joined with `; ` in the tag
  editor, and becomes one entry when it is edited (PLAN.md §5.2).
- For other postponed features see "Out of scope for now" in Phase E.

### ✅ T14 — App shell
- Menu bar (File/Edit/View/Playback/Library/Help) via `cx.set_menus` + actions;
  three-pane layout skeleton (sidebar | track area), status bar placeholder;
  theme applied end-to-end.
- Verify: builds; Visual QA checks the shell matches the reference frame.

### ✅ T15 — Track table
- Grouped virtualized list (album header rows + track rows) using
  `uniform_list`/data-table pattern; columns Artist | # | Title | Album | Year |
  Bit rate | Length; themed.
- Verify: builds; QA screenshot vs. reference grouping/columns.

### ✅ T16 — Sidebar facets
- Artist + Album facet lists with `All (N)` rows and live counts; selection
  writes `FilterState` and refreshes the table.
- Verify: builds; QA screenshot; manual check that clicking a facet filters the
  table.

### ✅ T17 — Album art
- Shared image cache; art panel (bottom-left) + per-group thumbnails; smooth
  scaling; cover extraction from T06 wired in.
- Verify: builds; QA screenshot — art is crisp at thumbnail and panel sizes.

### ✅ T18 — Transport + status bar
- Play/pause/next/prev/stop/seek/volume wired to T11/T12; status bar shows
  counts, now-playing, totals, codec line.
- Verify: builds; manual playback of a fixture; status bar updates live.

### ✅ T19 — Library filter UI
- Multiselect in the sidebar (seeded libraries), scopes table + playback via
  `FilterState.library_ids`; "show everything" default.
- Verify: builds; manual check that selecting Soundtrack hides non-matching
  albums from list and shuffle pool.

### ✅ T20 — Tag editor dialog
- Tabs Metadata / Details / ReplayGain / Artwork; two-column Name/Value table;
  Tools / OK / Cancel / Apply; status bar.
- Edit → `metadata::write` back to file + DB update + artist/album reconcile
  (album-key migration).
- Verify: builds; manual edit of a title on a fixture updates file tags
  (re-read confirms) and DB.

### ✅ T21 — Playlist UI
- Create/list/rename/delete playlists; manual playlist: add albums/songs with
  drag or context menu; dynamic playlist: create from current filter/search.
- Verify: builds; manual — dynamic playlist reflects a later scan change;
  manual playlist keeps order.

### ✅ T22 — Settings + persistence
- Config save/load: library roots, restore-filter-on-startup, gapless/crossfade,
  active theme, last filter state.
- Verify: unit tests for config round-trip; manual restart restores theme +
  filter (when enabled).

---

## Phase E — Integration + QA

Scope revised with the user on 2026-12-30, after Phase D. General search moved
to "Out of scope for now" below; drag and drop took its place as T24.

### ✅ T23 — Rescan: moved files
Rescan itself (F5, changed/deleted/retagged files, album settings surviving a
retag) was finished in T20–T22.
- A file that was moved or renamed keeps its track: playlists, volume offset and
  album. Match a missing track to a new file only if it is certain (same size,
  duration and tags, and exactly one candidate); otherwise treat it as new.
- Verify: core tests for a moved file, a renamed folder, a copy (stays a second
  track) and two identical files; UI test that F5 updates the table in place.

### ✅ T24 — Drag and drop
- Drag the selected tracks onto a manual playlist in the sidebar to add them.
  The playlist under the pointer is highlighted; dynamic playlists do not accept
  drops.
- Drag tracks inside an open manual playlist to reorder them, with a line
  showing where they will land. A multi-selection moves as one block. The list
  scrolls when dragging near its top or bottom edge.
- Drag playlists in the sidebar to change their order. The order is saved (new
  migration). This applies to both kinds: only the *contents* of a dynamic
  playlist cannot be reordered.
- Dragging an unselected track drags just that track. Escape cancels. The Move
  Up / Move Down menu entries stay.
- Verify: core tests for playlist order; UI tests for each kind of drop, for a
  refused drop on a dynamic playlist, and that a plain click still selects.

### ✅ T25 — Undo for tag edits
- Edit > Undo / Redo revert and repeat changes made with the tag editor: tags,
  covers, volume offsets and libraries, one step per OK/Apply, until the app
  closes.
- A file changed by something else since the edit is skipped and reported, never
  overwritten. The menu entries are disabled when there is nothing to do.
- Verify: core tests (tags and cover restored, changed file skipped); UI test
  with ctrl-z / ctrl-shift-z, which in a text field must not undo tag edits.

### ✅ T26 — Keyboard and polish
- Track list: arrows, page up/down, home/end (shift extends the selection),
  enter plays, delete removes from an open manual playlist. The view follows.
- About window (name, version, licences of the bundled font and libraries).
- Desktop launcher and icon: a `.desktop` file, an icon and an install script
  for the current user.
- Verify: UI tests for the keys; the launcher starts the release build.

### ✅ T27 — Large library
- Generate a library of about 20,000 tracks and measure startup, filtering,
  scrolling, selecting everything and an unchanged rescan. Set targets from the
  first measurement, and fix what is noticeably slow.
- Verify: numbers recorded in this file.

Measured 2026-12-30 with 20,000 files, 1,600 albums, 300 artists: release build,
files in memory (`/tmp`), so a first scan of a real disk takes longer. The test
fails if a target is missed:
`cargo test --release -p app --test large -- --ignored --nocapture`

| Step | Time | Target |
|---|---|---|
| First scan | 34 s | 60 s |
| Rescan, nothing changed | 0.31 s | 2 s |
| Open the window | 0.37 s | 1 s |
| Filter by an artist | 60 ms | 200 ms |
| Show everything again | 175 ms | 300 ms |
| One scroll step | 9 ms | 16 ms |
| Select all / jump to the end | 7 / 22 ms | 100 ms |
| One arrow key | 4 ms | 32 ms |

### ✅ T28 — Visual QA (full)
- Every view in both themes against foobar2000, including dialogs, menus,
  drag feedback and small window sizes.
- Verify: no critical deviations.

`every_view_in_both_themes` in `crates/app/tests/editing.rs` takes the pictures
(`target/ui-shots/qa-*.png`). Found and fixed: the cover panel squeezed the
artist and album lists in low windows, and the playing track was hard to read
when selected in the dark theme. The window is now at least 900x600.
Known differences from foobar: no spectrum display or output device list.

### ✅ After Phase E (user's notes from using the installed app)
- **Development data**: debug builds use `custom-music-player-dev` folders. With
  no music folders set, the app hides leftover tracks at startup.
- **Taskbar icon**: `install.sh` tells KDE to look for new icon folders and also
  installs PNG sizes.
- **Queue after a restart**: play order, current track and open playlist are in
  `state.json`. The track always starts paused at 0:00.
- **Split albums**: after new files are added, albums in one folder with the same
  title but different album artists are offered one common album artist
  (`core::album_artist`). Nothing is written unless confirmed, and it can be
  undone. Library > Fix Missing Album Artists… checks the whole library.
- Verify: tests in `core` (player, album_artist) and `editing.rs`.

### ✅ Opus, libraries per track, queue (user's requests, 2026-12-30)
- **Opus**: `core::opus`. Same length as ffmpeg's output and an average
  difference of 0.00006; seeking lands on the exact sample. To check a file:
  `OPUS_FILE=… cargo test -p core compare_with_ffmpeg -- --ignored --nocapture`.
- **Libraries per track** (migration 5), measured first; see PLAN §5.4.
- **Queue** as a temporary playlist with its own view; rules in PLAN §6.1.
- **Flat list** for the queue and manual playlists.
- **Selecting by dragging** from empty space (`Band` in `ui/drag.rs`). Ctrl or
  Shift adds, a click clears, Escape takes it back. No extra strip to start from
  in flat lists (user's choice).
- Verify: `opus`, `player`, `scan`, `query`, `edit`, `migrations` tests in `core`
  and the queue tests in `editing.rs`.

### ✅ Power menu and AND/OR library filter (user's requests, 2026-12-30)
- **AND/OR**: `FilterState.all_libraries`. Also kept in playlists made from the
  filter; older ones match any.
- **Excluded libraries**: `FilterState.excluded_library_ids`. In the power menu,
  left click or the key toggles a tick, right click a cross; either replaces the
  other. A cross wins over AND/OR.
- **Power menu** (Ctrl+P, `ui/power.rs`), floating so that the list updates
  behind it. To add an option, extend `Act` and `items`.
- **Sidebar**: the library list became one row that opens the menu.
- **Libraries submenu** in the track context menu (`ui/track_libraries.rs`):
  toggles libraries for the selection and stays open. Saved in the background,
  undone with Ctrl+Z. The tracks are fixed when it opens, so they can be changed
  further after leaving the filtered list. (The user chose this over a power
  menu page.)
- Next: more options, with keys the user will name.
- Verify: `power` unit tests, `query` test for any/all, and
  `library_filter_limits_the_table_and_what_plays` in `ui.rs`.

### ✅ Volume offsets in the status bar (user's request, 2026-12-30)
- Clicking the text under the volume slider swaps it for the playing track's
  album and track offsets (`ui/gain.rs`). Heard while dragging, saved on release
  as one undo step. Offset changes from the tag editor or Undo are heard at once
  too, because the gain moved behind the decode-ahead buffer.
- The volume and offset sliders are ramps, as in the reference.

### ✅ OpenGL only when needed (user's request, 2026-12-30)
- GPUI loads OpenGL next to Vulkan, unused. `app::graphics` hides it at startup;
  if no window opens, or only a software Vulkan driver is there, the app starts
  once more with OpenGL. Idle: 18 instead of 24 MB private memory, 6 MB less
  graphics memory, 7 threads fewer.
- Without any graphics driver the app exits with an error. It used to keep
  running without a window.
- Try the fallback with `VK_DRIVER_FILES=/dev/null`.
- Tried without gain: no bold font (only a smaller binary).

### ✅ Returning the memory of decoded covers (user's request, 2026-12-30)
- `app::memory` fixes glibc's limit for returning freed blocks at 128 kB, which
  otherwise grows. Decoding covers left up to 130 MB behind.
- Private memory with 1,000 tracks in 100 albums, a quarter with 3000 px covers:

| | Before | After |
|---|---|---|
| First launch, idle | 45 MB | 23 MB |
| First launch, every cover seen | 165 MB | 33 MB |
| Later launch, idle | 28 MB | 21 MB |
| Later launch, every cover seen | 47 MB | 31 MB |

- Scrolling was as smooth. `malloc_trim` afterwards adds at most 2 MB.
- Test malloc settings inside the hidden compositor: `kwin_wayland` has a file
  capability, so glibc drops `MALLOC_*` variables given to it.

### ✅ Desktop media controls (user's request, 2026-12-31)
- KDE's taskbar preview, media player widget and media keys show and control
  playback, over the D-Bus interface MPRIS. No own handling of media keys.
- `crates/mpris` serves it on its own thread. `RootView::publish_media` tells it
  what is playing, `media_command` does what it asks for. The cover is the small
  copy from the cache folder.
- It is a crate of its own because zbus's macros need the standard `core`, which
  our `core` crate hides.
- A second copy of the app gets a name of its own and leaves the first alone.
- Raising the window is not offered.
- Try it with `busctl --user introspect
  org.mpris.MediaPlayer2.custom_music_player /org/mpris/MediaPlayer2`.

### Out of scope for now
Decided by the user on 2026-12-30:
- **General search box**: the user is considering a different, power-user
  approach. The backend (`FilterState.search`, whole words only) stays unused.
- **Crossfade**: only if the user asks. The config field stays, without a UI.
- **Output device dropdown**: later.

---

## Dependency order (summary)

```
T01 → T02 → T03
T01 → T04 → T05 ─┬→ T07 ─→ T08 ─→ T15 → T16 → T19 → T20 → T21 → T22
         T05 ──┴→ T09, T10
T06 → T07
T09 → T12 → T13
T11 → T12
T04/T08 → T14 → (T15..T22)
T22 → T23 → T24 → T25 → T26 → T27 → T28
```

Visual QA runs after each of T14–T22 and again at T28.

### ✅ Libraries on folders (user's request, 2026-12-31)
- Replaces the default `Music` library (migration 6). `core::folders` and
  `ui/folder_libraries.rs`: a tree of the music folders, with check boxes for the
  selected one. Inherited libraries are dimmed and name their folder. Rules in
  PLAN §9. The user wants only newly scanned tracks to get them.
- Folders are read when opened, in the background. Marked folders that are gone
  stay listed, so that their libraries can be removed.
- Verify: `folders` unit tests and `folders_give_their_libraries_to_new_tracks`.

### ✅ English artist names (user's request, 2026-12-31)
- Right click an artist in the sidebar. `artists.english_name` (migration 7),
  typed in place. Shown as "English (Original)" in the sidebar, which sorts by it,
  and in album headings; the user wants the original name everywhere else. Files
  and album identity do not change.
- Without one, the field suggests the album artist sort tag if that is in Latin
  letters. Only Enter, or a change, saves it.
- Verify: `english_names_are_shown_and_sorted_by`, `artists_get_an_english_name`.

### ✅ Sortable headers, "All" counts (user's requests, 2026-12-31)
- Clicking **Album** (above the covers), **Artist** or **Year** sorts the albums
  by it, clicking again reverses them. Albums stay whole: Artist means the album
  artist (English name first), Year the earliest year on the album. Albums
  without one come last. The order is kept over a restart and is also the order
  tracks are queued in.
- The queue and manual playlists keep their own order, so their headers do not
  sort.
- "All (N)" in the sidebar counts artists or albums, not tracks.
