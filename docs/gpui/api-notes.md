# GPUI — API notes for this project (cached from gpui.rs + examples, Dec 2026)

Verified against the standalone `gpui` repo (`zed-industries/gpui`). The API in
this document is what we code against; re-check `docs.rs/gpui/latest` if a
signature doesn't compile.

## Core model

- A **view** is an `Entity<T>` whose type implements `Render`. Its `render`
  method receives `&mut self`, `&mut Window`, and `&mut Context<Self>`.
- GPUI rebuilds the element tree only when you call `cx.notify()`. No virtual
  DOM diffing; it draws directly on the GPU.
- **`RenderOnce`** is for one-shot components built while rendering (e.g. a
  table row). Derive `IntoElement` to pass them to `.child(...)`. Keep
  persistent state in a view/entity; pass values in as fields.

```rust
impl Render for Tracklist {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().child(format!("{} tracks", self.len)).on_click(cx.listener(|this, _e, _w, cx| {
            this.clear();
            cx.notify();
        }))
    }
}
```

## Styling (Tailwind-like builder methods)

```rust
div()
    .flex().flex_col().gap_3().px_3().py_2()
    .bg(rgb(0xffffff)).rounded_md()
    .hover(|s| s.bg(rgb(0xf5f5f5)))
    .text_color(rgb(0x171717))
    .when(cond, |d| d.opacity(0.5))
```

`.child(one)` / `.children(iter)` for children.

## Virtualized lists (track list)

`uniform_list` renders only the visible rows. `cx.processor` is a fallback
item-builder; the data table example uses `RenderOnce` rows instead.

```rust
use gpui::uniform_list;

uniform_list("entries", item_count,
    cx.processor(|_this, range, _window, _cx| {
        let mut items = Vec::new();
        for ix in range {
            items.push(div().id(ix).child(format!("Item {}", ix + 1)));
        }
        items
    }),
)
.h_full()
```

For the album-grouped tracklist with columns, follow the `data_table` example:
virtualized rows (a `RenderOnce` row component per group header / track) plus a
custom scrollbar. Reference:
<https://github.com/zed-industries/gpui/blob/main/crates/gpui/examples/data_table.rs>

## Images (album art)

`img(source)` where `ImageSource: From<PathBuf | SharedUri | SharedString>`.
Local files, remote URLs, and registered assets all work.

```rust
use gpui::{img, ImageSource};

img(ImageSource::from(path_buf)).size(px(96.0))
```

- `img` accepts `.w(px(..))`, `.h(px(..))`, `.size(px(..))`, `.max_w_full()`.
- `image_gallery` example shows a shared image cache; `image_loading` shows
  loading states. See `crates/gpui/examples/image/`, `image_gallery.rs`,
  `image_loading.rs`.
- Rendering is GPU-sampled (linear filtering) — this gives the smooth scaled
  artwork we want. We should pre-decode each cover once (size it to the display
  slot) rather than rescaling per frame.

## Fonts

GPUI sizes text in pixels: `.text_size(px(12.0))`, `.line_height(relative(1.0))`,
family via `.font_family(SharedString)`. Fonts are loaded through the text system:

```rust
use std::borrow::Cow;

let fonts: Vec<Cow<'static, [u8]>> = vec![
    Cow::Borrowed(include_bytes!("../assets/fonts/NotoSansCJKjp-Regular.otf").as_slice()),
    Cow::Borrowed(include_bytes!("../assets/fonts/NotoSansCJKjp-Bold.otf").as_slice()),
];
cx.text_system().add_fonts(fonts.into())?; // cx: &App
```

- On Linux the text system normally reads system fonts via fontconfig; calling
  `add_fonts` with bundled bytes also works and gives deterministic rendering.
- 9pt == 12px at 96 DPI (1pt = 4/3 px). Use `.text_size(px(12.0))` for the
  default UI font; use a smaller px value for the dense tracklist if desired.

## Menus, actions, key bindings

```rust
use gpui::{actions, KeyBinding, Menu, MenuItem};

actions!(app, [Open, Quit, ScanLibrary, Properties]);

cx.bind_keys([
    KeyBinding::new("secondary-o", Open, None),
    KeyBinding::new("secondary-q", Quit, None),
]);
cx.set_menus(vec![
    Menu { name: "File".into(), items: vec![
        MenuItem::action("Open…", Open),
        MenuItem::action("Quit", Quit),
    ], disabled: false },
]);
cx.on_action(|_: &Quit, cx| cx.quit());
```

`actions!` registers a typed action; handlers attach with `cx.on_action` or
`Element::on_action(cx.listener(...))`.

## Async / background work

- `cx.spawn(...)` runs an async task; `cx.background_executor()` / `.spawn(...)`
  for CPU work off the UI thread.
- `cx.update(...)` to hop back onto the UI thread with results.
- `cx.entity()`, `cx.weak_entity()` for handles usable in spawned tasks.

## Common prelude

`use gpui::prelude::*;` brings in `Styled`, `ParentElement`, `InteractiveElement`,
`StatefulInteractiveElement`, etc. The quick-start examples import them
explicitly when the prelude isn't used.
