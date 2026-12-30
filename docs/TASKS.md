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
   screenshots in both themes (see "Testing the UI" in [TOOLS.md](../TOOLS.md)).
2. Read the images, compare them against [docs/reference/](./reference/) and
   list *specific* deviations.
3. Fix each one, or record it as deferred with the reason.

Checklist (derived from the reference):

- Menu bar: File / Edit / View / Playback / Library / Help.
- Transport bar with controls + seek slider + output dropdown.
- Left sidebar: Artist facet, Album facet, playlists/library filter, bottom-left
  art panel.
- Main track table grouped by album with art thumbnails; column order
  Artist | # | Title | Album | Year | Bit rate | Length.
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

- Output device dropdown (in the reference's transport bar): the engine only
  opens the default device. Needs device listing in `core::engine` first.
- Crossfade: the config fields exist, but the engine does not crossfade, so
  the Preferences window does not offer it.
- Drag and drop into playlists: tracks are added with the context menu.
- File > Undo/Redo and Help > About are still stubs (T26).
- A field stored as separate entries is shown joined with `; ` in the tag
  editor, and becomes one entry when it is edited (PLAN.md §5.2).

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

### T23 — Rescan & reconcile end-to-end
- Wire T07 into UI (Library > Rescan); expose external-change handling and
  metadata migration on album-key change.
- Verify: tests for changed/moved/retagged files against a temp tree; manual
  rescan updates the UI in place.

### T24 — Search (FTS)
- Wire FTS5 `track_search` into `FilterState.search` + a search box; rank and
  show results in the table.
- Verify: tests — title/artist/album/composer matches; manual search filters
  live.

### T25 — Visual QA passes (full)
- Run Visual QA against the complete build for both light and dark
  themes; resolve all layout deviations.
- Verify: QA report lists no critical deviations from the reference.

### T26 — Polish
- Key bindings + menu completeness; keyboard navigation; dark-theme QA; empty
  states (no library); startup without a config file.
- Verify: manual pass + final Visual QA run.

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
T22 → T23 → T24 → T25 → T26
```

Visual QA runs after each of T14–T22 and again at T25/T26.
