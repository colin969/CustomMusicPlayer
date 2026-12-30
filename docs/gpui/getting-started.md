# GPUI — getting started (cached from gpui.rs, Dec 2026)

## Crates

Add both crates. `gpui` is the UI types; `gpui_platform` connects them to the OS.

```
cargo add gpui gpui_platform --features gpui_platform/font-kit,gpui_platform/wayland,gpui_platform/x11
```

- `font-kit` is only needed on macOS for text rendering. On Linux/FreeBSD the
  `wayland`/`x11` features bring in the renderer and text system (fontconfig),
  so we can omit `font-kit`.
- Enable both `wayland` and `x11` to support either backend. Neither is enabled
  by default.

## Linux system dependencies

Debian/Ubuntu:

```
sudo apt install build-essential pkg-config libfontconfig-dev \
  libwayland-dev libxkbcommon-dev libxcb1-dev libxkbcommon-x11-dev libvulkan1
```

Arch:

```
sudo pacman -S --needed gcc pkgconf fontconfig wayland libxkbcommon \
  libxcb libxkbcommon-x11 vulkan-icd-loader
```

Fedora:

```
sudo dnf install gcc pkgconf-pkg-config fontconfig-devel wayland-devel \
  libxkbcommon-devel libxcb-devel libxkbcommon-x11-devel vulkan-loader
```

Notes:

- Requires a Vulkan or OpenGL capable graphics driver.
- Backend selection at runtime: Wayland if `WAYLAND_DISPLAY` is set, else X11 if
  `DISPLAY` is set. No automatic retry to the other backend.
- Native file dialogs require `xdg-desktop-portal` + a portal backend.

## Minimal app (from the Quick Start)

```rust
use gpui::{
    App, AppContext, Bounds, Context, IntoElement, ParentElement, QuitMode, Render,
    SharedString, Styled, TaskExt, Window, WindowBounds, WindowOptions, div, px, rgb, size,
};
use gpui_platform::application;

struct HelloWorld {
    text: SharedString,
}

impl Render for HelloWorld {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .bg(rgb(0x505050))
            .text_xl()
            .text_color(rgb(0xffffff))
            .child(format!("Hello, {}!", self.text))
    }
}

fn main() {
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(500.0), px(500.0)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|_| HelloWorld { text: "World".into() })
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
```

Key points:

- `application()` -> platform app; `.run(|cx: &mut App| ...)` starts the loop.
- `cx.open_window(options, |_, cx| cx.new(|_| RootView))` opens a window and
  returns a Task; `.detach_and_log_err(cx)` lets it finish on its own.
- `cx.activate(true)` activates the app.
- `QuitMode::LastWindowClosed` quits when the last window closes.
