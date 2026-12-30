# Environment & tooling notes

Facts about this machine and the available tools, so we don't recheck them each
session. Verified 2026-12-30.

## OS & packaging

- CachyOS Linux (Arch-based, rolling). Package manager: **pacman** only (no
  apt/dnf).
- `sudo -A` for password-prompted sudo (never ask for a password ourselves).

## Rust toolchain

- `cargo` / `rustc` 1.100.1 at `/home/deck/hdd/Rust/.cargo/bin`.
- crates.io is reachable (`cargo add` / `cargo build` fetch normally).

## Graphics & display

- Session: Wayland (`WAYLAND_DISPLAY=wayland-1`, `XDG_SESSION_TYPE=wayland`),
  with an X11 bridge (`DISPLAY=:0`). GPUI will pick Wayland.
- Vulkan: **RADV** driver present (`/usr/share/vulkan/icd.d/radeon_icd.json`);
  `vulkaninfo` available.

## Build speed vs. app speed

The dev profile optimizes only the dependencies listed in `Cargo.toml` (image
decoding, shader compilation). If something is slow in a debug build, time it in
a release build (`cargo build --release -p app`) before changing the code.
GPUI compiles its shaders for every window it opens, so opening one is never
free.

## GPUI Linux system deps (all satisfied)

Present via pkg-config: `fontconfig`, `wayland-client`, `xkbcommon`, `xcb`,
`xkbcommon-x11`, `vulkan`. Nothing to install for GPUI. Opus playback links the
system's `opus` library the same way.

## Testing the UI

Never test against the desktop session or the real library
(`~/.local/share/custom-music-player`). Debug builds use folders ending in
`-dev`, release builds the real ones, so set the XDG folders for those. Two sandboxed ways, both verified here:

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

Not installed: ImageMagick, `grim`, `wtype`, `ydotool`, `cage`, `weston`,
`Xvfb`. Nothing above needs them.

## Installing

`scripts/install.sh` builds the release version and installs program, icon and
menu entry for the current user; `--uninstall` removes them. To test it, point
`HOME` and `XDG_DATA_HOME` at a temporary folder (and keep `CARGO_HOME` and
`RUSTUP_HOME`).

## Agents and models

See "Who does the work" in docs/PROMPTS.md. In short: the main session
implements and verifies; subagents are optional and only for independent work.

## Test Files

There is a test album in `test_audio` within the folder `album`. It has a cover and a few FLAC tracks that may prove useful. This is not committed to git for copyright reasons. If this folder is empty or not present, consider prompting the user about it first.