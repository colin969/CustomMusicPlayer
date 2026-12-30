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

## GPUI Linux system deps (all satisfied)

Present via pkg-config: `fontconfig`, `wayland-client`, `xkbcommon`, `xcb`,
`xkbcommon-x11`, `vulkan`. Nothing to install for GPUI.

## Screenshots (for Visual QA)

- Available: **spectacle** (`/usr/bin/spectacle`, KDE).
- NOT installed: `import` (ImageMagick), `grim`, `gnome-screenshot`, `Xvfb` /
  `xvfb-run`.

## Orchestration workflow

- Implementation is delegated with the `task` tool (`agent_type =
  "general-purpose"`, `model = "deepseek/deepseek-flash"`); the orchestrator
  verifies each task's "Verify" step from docs/TASKS.md.
- Visual QA agents are read-only, launched without a `model` override (harness
  default = vision-capable), and only screenshot/report — never edit code.

## Test Files

There is a test album in `test_audio` within the folder `album`. It has a cover and a few FLAC tracks that may prove useful. This is not committed to git for copyright reasons. If this folder is empty or not present, consider prompting the user about it first.