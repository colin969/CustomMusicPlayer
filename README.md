# Custom Music Player

A native Linux music player in Rust and GPUI, styled (loosely) after foobar2000.

## Developer Note

This is really specifically made to what I wanted out of a music player. Existing Linux players suck and Foobar struggles in wine, so figured may as well just make something for myself This is vibed right out the behind with reference photos and some upfront discussion, but is mostly Opus 5.6 left to its own devices for an afternoon.

GPUI was also chosen to test it as a new library more than anything else. I have a background in web design, and GPUI follows a lot of the patterns from web design too. Bodes well for the future of it that it worked out so well here.

I would rather you not submit a PR unless it's security or bug fix related. If it's correcting a typo, please just leave. If you want to make other changes then fork it and change it for your own needs, it's MIT licensed so do what you want.

![The main window, with a library filtered to game instrumentals](docs/screenshot.png)

## Features

- **Libraries:** loosely tag individual tracks, such as "Game" or
  "Instrumental", then filter by them. Match any (OR) or all (AND) of the ticked
  libraries, and right-click one to exclude it.
- **Folder libraries:** set libraries on your music folders, and new tracks in
  them are tagged when they are scanned.
- **Volume offsets:** make a whole album or a single track louder or quieter.
  Click the text below the volume slider to switch to the album and track sliders,
  and again to switch back.
- **English artist names:** right-click an artist in the sidebar to add one. The
  sidebar and album headings then show "English (Original)", sorted by the English
  name. Your files stay as they are.
- **Playback:** gapless, with shuffle, repeat and a queue that is restored on
  restart. Plays FLAC, MP3, Opus and other common formats.
- **Playlists:** regular ones, or automatic ones that follow a filter.
- **Tag editing:** for one or many tracks at once, with undo.
- **Low memory use:** about 20 to 35 MB with 1,000 tracks, excluding graphics memory and shared files.

## Installing

Linux only. Download the latest `.tar.xz` from the
[releases](https://github.com/colin969/CustomMusicPlayer/releases), unpack it and
run `./install.sh` inside. It installs for your user only; `./install.sh
--uninstall` removes it again.

It needs:

- **libopus**, to play Opus files. The app does not start without it. The package
  is called `libopus0` on Debian and Ubuntu, and `opus` on Fedora and Arch.
- **glibc 2.39 or newer:** Ubuntu 24.04, Debian 13, Fedora 40 or later.

To build it yourself, run `scripts/install.sh` in the source folder. That needs
Rust, and the development files of ALSA, Opus, fontconfig, xcb and xkbcommon.

## Licence

MIT, see [LICENSE](LICENSE). The bundled Noto Sans CJK JP fonts are under the
[SIL Open Font License](crates/app/assets/fonts/OFL.txt).
