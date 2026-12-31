# Custom Music Player

A foobar2000-style music player for Linux, in Rust with GPUI. `crates/core` is the
backend, `crates/app` the interface, `crates/mpris` the desktop media controls.

## Read first

- `TOOLS.md`: facts about this machine. See below if it is missing.
- [docs/TESTING.md](docs/TESTING.md): building, testing and installing. Never test
  against the user's real library or settings.
- [docs/TASKS.md](docs/TASKS.md): what is done, what is next, open defects.
- [docs/PROMPTS.md](docs/PROMPTS.md): who does the work, and which model.

## If TOOLS.md is missing

It describes one machine, so it is not in git and a fresh clone has none. Create it
in the repo root before other work, by checking this machine rather than guessing.
Only look; ask the user before installing anything. Keep it short:

- **System:** distribution, package manager, how to get administrator rights
  without handling a password.
- **Rust:** version and path of `cargo`, and whether crates.io can be reached.
- **Display:** Wayland or X11, and the Vulkan driver.
- **Libraries:** which of these `pkg-config` finds: `alsa`, `opus`, `fontconfig`,
  `wayland-client`, `xcb`, `xkbcommon`, `xkbcommon-x11`, `vulkan`.
- **Tools:** whether `kwin_wayland` and `spectacle` (used by
  `scripts/sandbox-shot.sh`), `rsvg-convert` and `ffmpeg` are there, and which
  common ones are missing.
- **The date** it was checked.

If something in it turns out to be wrong, correct it there. What holds on every
machine belongs in docs/TESTING.md instead.
