//! Preferences window. Changes take effect, and are saved, immediately.

use core::db::dao::libraries;
use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled,
    Subscription, TaskExt, TitlebarOptions, Window, WindowBounds, WindowOptions, div, px, rgb,
    size,
};

use super::keys::{Confirm, Dismiss, FocusNext, FocusPrevious};
use super::text_input::TextInput;
use super::widgets::{button, labelled_check};
use super::{APP_ID, FONT_FAMILY, RootView, folder_libraries};
use crate::theme::Theme;

pub const WIDTH: f32 = 520.0;
pub const HEIGHT: f32 = 560.0;

struct Library {
    id: i64,
    name: String,
    input: Entity<TextInput>,
    _leave: Subscription,
}

pub struct Settings {
    root: Entity<RootView>,
    libraries: Vec<Library>,
    /// Library whose removal was clicked once.
    removing: Option<i64>,
    message: String,
    focus: FocusHandle,
}

pub fn open(root: Entity<RootView>, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Preferences".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        app_id: Some(APP_ID.into()),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        cx.new(|cx| Settings::new(root, window, cx))
    })
    .detach_and_log_err(cx);
}

impl Settings {
    fn new(root: Entity<RootView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&root, |_, _, cx| cx.notify()).detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut settings = Self {
            root,
            libraries: Vec::new(),
            removing: None,
            message: String::new(),
            focus,
        };
        settings.load_libraries(window, cx);
        settings
    }

    fn load_libraries(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let list = libraries::list(&self.root.read(cx).db().lock());
        match list {
            Ok(list) => {
                self.libraries = list
                    .into_iter()
                    .map(|(id, name)| {
                        let input = cx.new(|cx| TextInput::new(name.clone(), cx));
                        let focus = input.focus_handle(cx);
                        let leave = cx.on_blur(&focus, window, |this, _, cx| this.rename(cx));
                        Library {
                            id,
                            name,
                            input,
                            _leave: leave,
                        }
                    })
                    .collect()
            }
            Err(err) => self.message = format!("{err:#}"),
        }
        self.removing = None;
        cx.notify();
    }

    /// Saves library names that were typed over.
    fn rename(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        for library in &mut self.libraries {
            let name = library.input.read(cx).text().trim().to_string();
            if name.is_empty() || name == library.name {
                continue;
            }
            let result = libraries::rename(&self.root.read(cx).db().lock(), library.id, &name);
            match result {
                Ok(()) => {
                    library.name = name;
                    self.message.clear();
                    changed = true;
                }
                Err(_) => self.message = format!("There already is a library named “{name}”."),
            }
        }
        if changed {
            self.root.update(cx, |root, cx| root.library_changed(cx));
        }
        cx.notify();
    }

    fn add_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = (1..)
            .map(|n| match n {
                1 => "New library".to_string(),
                n => format!("New library {n}"),
            })
            .find(|name| self.libraries.iter().all(|library| library.name != *name))
            .expect("some name is free");
        let added = libraries::find_or_create(&self.root.read(cx).db().lock(), &name);
        match added {
            Ok(id) => {
                self.load_libraries(window, cx);
                if let Some(library) = self.libraries.iter().find(|library| library.id == id) {
                    library
                        .input
                        .clone()
                        .update(cx, |input, cx| input.focus_all(window, cx));
                }
                self.root.update(cx, |root, cx| root.library_changed(cx));
            }
            Err(err) => self.message = format!("{err:#}"),
        }
        cx.notify();
    }

    fn remove_library(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.removing != Some(id) {
            self.removing = Some(id);
            cx.notify();
            return;
        }
        let removed = libraries::delete(&self.root.read(cx).db().lock(), id);
        if let Err(err) = removed {
            self.message = format!("{err:#}");
        }
        self.load_libraries(window, cx);
        self.root.update(cx, |root, cx| {
            root.forget_library(id);
            root.library_changed(cx)
        });
    }
}

fn heading(text: &'static str) -> gpui::Div {
    div()
        .flex_none()
        .pt(px(10.0))
        .pb(px(4.0))
        .px(px(8.0))
        .font_weight(gpui::FontWeight::BOLD)
        .child(text)
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let config = self.root.read(cx).config().clone();
        let line = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .h(px(28.0))
                .px(px(8.0))
        };

        let mut folders = div().flex().flex_col().child(heading("Music folders"));
        if config.library_roots.is_empty() {
            folders = folders.child(line().opacity(0.6).child("None yet."));
        }
        for (ix, folder) in config.library_roots.iter().enumerate() {
            let (folder, browsed) = (folder.clone(), folder.clone());
            folders = folders.child(
                line()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .child(folder.display().to_string()),
                    )
                    .child(
                        button(&theme, ("folder-libraries", ix), "Libraries…", true).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let (root, folder) = (this.root.clone(), browsed.clone());
                                cx.defer(move |cx| folder_libraries::open(root, Some(folder), cx));
                            }),
                        ),
                    )
                    .child(
                        button(&theme, ("remove-folder", ix), "Remove", true).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.root
                                    .update(cx, |root, cx| root.remove_folder(&folder, cx))
                            }),
                        ),
                    ),
            );
        }
        folders = folders.child(
            line()
                .child(
                    button(&theme, "add-folder", "Add folder…", true).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.root.update(cx, |root, cx| root.pick_folder(cx))
                        },
                    )),
                )
                .child(
                    div()
                        .opacity(0.6)
                        .child("Removing a folder never deletes files."),
                ),
        );

        let mut appearance = line();
        for (name, label) in [("light", "Light"), ("dark", "Dark")] {
            let mut choice = button(&theme, name, label, true).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.root.update(cx, |root, cx| root.set_theme(name, cx))
                },
            ));
            if config.theme == name {
                choice = choice
                    .bg(rgb(theme.selection.value()))
                    .border_color(rgb(theme.accent.value()));
            }
            appearance = appearance.child(choice);
        }

        let mut libraries = div().flex().flex_col().child(heading("Libraries"));
        for library in &self.libraries {
            let id = library.id;
            let label = if self.removing == Some(id) {
                "Really remove?"
            } else {
                "Remove"
            };
            libraries = libraries.child(
                line()
                    .child(div().flex_1().min_w(px(0.0)).child(library.input.clone()))
                    .child(
                        button(&theme, ("remove-library", id as usize), label, true).on_click(
                            cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.remove_library(id, window, cx)
                            }),
                        ),
                    ),
            );
        }
        libraries = libraries.child(
            line()
                .child(button(&theme, "add-library", "Add library", true).on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| this.add_library(window, cx)),
                ))
                .child(
                    div()
                        .min_w(px(0.0))
                        .truncate()
                        .text_color(rgb(theme.accent.value()))
                        .child(self.message.clone()),
                ),
        );

        div()
            .key_context("Dialog")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.rename(cx)))
            .on_action(|_: &Dismiss, window, _| window.remove_window())
            .on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPrevious, window, cx| window.focus_prev(cx))
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .pb(px(8.0))
            .bg(rgb(theme.chrome_bg.value()))
            .text_color(rgb(theme.text.value()))
            .font_family(FONT_FAMILY)
            .text_size(px(theme.base_font_size))
            .child(folders)
            .child(heading("Appearance"))
            .child(appearance)
            .child(heading("Playback"))
            .child(
                labelled_check(
                    &theme,
                    "gapless",
                    "Play albums without gaps between tracks",
                    config.playback.gapless_enabled.into(),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.root.update(cx, |root, cx| {
                        root.update_config(
                            |config| {
                                let gapless = &mut config.playback.gapless_enabled;
                                *gapless = !*gapless;
                            },
                            cx,
                        )
                    })
                })),
            )
            .child(heading("Startup"))
            .child(
                labelled_check(
                    &theme,
                    "restore-filter",
                    "Start with the filter or playlist that was active last time",
                    config.restore_filter.into(),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.root.update(cx, |root, cx| {
                        root.update_config(
                            |config| config.restore_filter = !config.restore_filter,
                            cx,
                        )
                    })
                })),
            )
            .child(libraries)
    }
}
