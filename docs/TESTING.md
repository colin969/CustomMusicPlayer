# Building and testing

How to build, test and install the app, on any machine. Facts about the machine
at hand are in `TOOLS.md`, which is not in git (see [CLAUDE.md](../CLAUDE.md)).

## Build speed vs. app speed

The dev profile optimizes only the dependencies listed in `Cargo.toml` (image
decoding, shader compilation). If something is slow in a debug build, time it in
a release build (`cargo build --release -p app`) before changing the code.
GPUI compiles its shaders for every window it opens, so opening one is never
free.

## Testing the UI

Never test against the desktop session or the real library
(`~/.local/share/custom-music-player`). Debug builds use folders ending in
`-dev`, release builds the real ones, so set the XDG folders for those. There are
two sandboxed ways, neither of which needs a display:

1. **Headless harness (default)** — `crates/app/tests/ui.rs` (main window) and
   `editing.rs` (tag editor, playlists, settings) with `tests/common/mod.rs`. Runs the real `RootView` on a temporary DB with real
   fonts and GPU rendering, but no window or display server. It can click, read
   view state and save PNGs.
   - Dialogs are separate windows: `ui.enter_dialog()` sends input and
     screenshots to the open one, `ui.leave_dialog()` goes back.
   - System file pickers do not exist here; call what they call instead, e.g.
     `root.add_folders(..)`.
   - `cargo test -p app --test ui`; screenshots go to `target/ui-shots/`
     (2560x1600: 1280x800 at 2x).
   - Coordinates passed to `click` are 1280x800 window pixels.
   - Audio goes to a `FakeOutput` (`ui.audio`), so tests are silent; call
     `ui.advance(..)` to let the player poll run.
   - Assert on state (`ui.read(|root| ...)`) where possible; use screenshots
     for layout.
   - A known defect you are not fixing now gets an `#[ignore = "..."]`d test and
     an entry under "Open defects" in docs/TASKS.md.
   - `drag_hold` / `drop_at` drag with the button held, for pictures of the
     feedback; `Harness::sized` opens a window of another size.
   - `tests/large.rs` measures a 20,000-track library; ignored by default, run
     it in release (see T27 in docs/TASKS.md).
   - The first build compiles GPUI's test features (a few minutes).
2. **Real binary** — `scripts/sandbox-shot.sh [out.png] [delay]`. Runs `app` in
   an invisible `kwin_wayland --virtual` with throwaway XDG dirs, screenshots it
   with spectacle and cleans up. Use it for what the harness skips: `main.rs`,
   startup, window setup. It cannot click. It writes a `config.toml` that points
   at `test_audio`; without one the app starts empty.

Run tests from the repo root with `--workspace`; inside a crate folder cargo
tests only that crate. `cargo test -p core` and `cargo test -p app` can run at
the same time, and unlike `--workspace` one failing does not skip the other. The real audio path has a silent
test that needs a device: `cargo test -p core real_device -- --ignored`. Keep QA
images in `target/ui-shots/`, not the repo root.

## Installing

`scripts/install.sh` builds the release version and installs program, icon and
menu entry for the current user; `--uninstall` removes them. To test it, point
`HOME` and `XDG_DATA_HOME` at a temporary folder (and keep `CARGO_HOME` and
`RUSTUP_HOME`).

`scripts/package.sh` builds the download that people get: the same script and
icons with the program included, in `target/package/`. Pushing a version tag such
as `v0.2.0` makes GitHub build it and attach it to a draft release
(`.github/workflows/release.yml`). The tag has to match the version in
`crates/app/Cargo.toml`. Ordinary pushes build nothing.

## Test files

`test_audio` holds a test album (`album`: a cover and a few FLAC tracks) and an
Opus file (`opus`). It is not in git, for copyright reasons. If it is missing or
empty, ask the user about it before relying on it.
