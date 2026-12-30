# GPUI reference notes

GPUI is the Rust UI framework from the Zed team. It is now a standalone,
Apache-2.0-licensed repository published on crates.io as `gpui` (+
`gpui_platform` for the OS backend).

These notes are a local cache of the live docs, because our working knowledge
of the API may be outdated. Refresh them from:

- Docs: <https://gpui.rs/docs/>
- API reference: <https://docs.rs/gpui/latest/gpui/>
- Source + runnable examples: <https://github.com/zed-industries/gpui/tree/main/crates/gpui/examples>
- Patterns guide: <https://gpui.rs/examples/patterns/>

Contents:

- [getting-started.md](./getting-started.md) — crates, Linux system deps, app lifecycle.
- [api-notes.md](./api-notes.md) — verified API snippets for the pieces we need
  (views, styling, virtualized lists, data tables, images, fonts, menus/actions).
