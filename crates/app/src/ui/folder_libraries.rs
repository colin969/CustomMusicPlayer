//! Window for browsing the music folders and setting libraries on them, which
//! newly scanned tracks in them join.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use core::db::dao::libraries;
use core::folders::{self, Folder, FolderLibraries};
use gpui::{
    App, AppContext, Bounds, ClickEvent, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, ScrollStrategy, StatefulInteractiveElement,
    Styled, TaskExt, TitlebarOptions, UniformListScrollHandle, Window, WindowBounds, WindowOptions,
    div, px, rgb, size, svg, uniform_list,
};

use super::keys::Dismiss;
use super::widgets::labelled_check;
use super::{APP_ID, FONT_FAMILY, RootView};
use crate::theme::Theme;

const WIDTH: f32 = 760.0;
const HEIGHT: f32 = 520.0;
const LIBRARIES_WIDTH: f32 = 240.0;
const INDENT: f32 = 16.0;

/// A folder that is visible in the tree.
struct Row {
    folder: Folder,
    depth: usize,
}

pub struct FolderBrowser {
    root: Entity<RootView>,
    music_folders: Vec<PathBuf>,
    libraries: Vec<(i64, String)>,
    marks: FolderLibraries,
    /// Folders read from the disk so far.
    children: HashMap<PathBuf, Vec<Folder>>,
    expanded: HashSet<PathBuf>,
    rows: Vec<Row>,
    selected: Option<PathBuf>,
    message: String,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

/// Opens the browser, at one of the music folders if given.
pub fn open(root: Entity<RootView>, start: Option<PathBuf>, cx: &mut App) {
    for window in cx.windows() {
        if let Some(window) = window.downcast::<FolderBrowser>() {
            window
                .update(cx, |_, window, _| window.remove_window())
                .ok();
        }
    }
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Folder Libraries".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        app_id: Some(APP_ID.into()),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        cx.new(|cx| FolderBrowser::new(root, start, window, cx))
    })
    .detach_and_log_err(cx);
}

impl FolderBrowser {
    fn new(
        root: Entity<RootView>,
        start: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Libraries may be renamed in the preferences meanwhile.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.load(cx);
            }
        })
        .detach();
        cx.observe(&root, |this, root, cx| {
            if music_folders(&root, cx) != this.music_folders {
                this.load(cx);
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut browser = Self {
            root,
            music_folders: Vec::new(),
            libraries: Vec::new(),
            marks: FolderLibraries::default(),
            children: HashMap::new(),
            expanded: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            message: String::new(),
            scroll: UniformListScrollHandle::new(),
            focus,
        };
        browser.load(cx);
        let start = start.map(|folder| canonical(&folder));
        browser.selected =
            start.or_else(|| browser.rows.first().map(|row| row.folder.path.clone()));
        if let Some(folder) = browser.selected.clone() {
            browser.expand(folder, cx);
        }
        browser
    }

    /// Reads the libraries and what is set on the folders.
    fn load(&mut self, cx: &mut Context<Self>) {
        let db = self.root.read(cx).db().clone();
        let conn = db.lock();
        match libraries::list(&conn).and_then(|list| Ok((list, FolderLibraries::load(&conn)?))) {
            Ok((libraries, marks)) => {
                self.libraries = libraries;
                self.marks = marks;
            }
            Err(err) => self.message = format!("{err:#}"),
        }
        drop(conn);
        self.music_folders = music_folders(&self.root, cx);
        self.build_rows();
        cx.notify();
    }

    fn build_rows(&mut self) {
        let mut rows = Vec::new();
        let mut open: Vec<Row> = Vec::new();
        for path in self.music_folders.iter().rev() {
            let path = canonical(path);
            open.push(Row {
                folder: Folder {
                    name: path.display().to_string(),
                    has_children: self.children.get(&path).is_none_or(|list| !list.is_empty()),
                    missing: !path.exists(),
                    path,
                },
                depth: 0,
            });
        }
        // Depth first; the next row is on top.
        while let Some(row) = open.pop() {
            if self.expanded.contains(&row.folder.path)
                && let Some(children) = self.children.get(&row.folder.path)
            {
                open.extend(children.iter().rev().map(|folder| Row {
                    folder: folder.clone(),
                    depth: row.depth + 1,
                }));
            }
            rows.push(row);
        }
        self.rows = rows;
    }

    /// Shows the folders in a folder. They are read again each time.
    fn expand(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.expanded.insert(folder.clone());
        self.build_rows();
        cx.notify();
        let marks = self.marks.clone();
        let reading = cx.background_executor().spawn({
            let folder = folder.clone();
            async move { folders::children(&folder, &marks) }
        });
        cx.spawn(async move |this, cx| {
            let children = reading.await;
            this.update(cx, |this, cx| {
                this.children.insert(folder, children);
                this.build_rows();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn collapse(&mut self, folder: &Path, cx: &mut Context<Self>) {
        self.expanded.remove(folder);
        self.build_rows();
        // Not left on a row that is hidden now.
        if let Some(selected) = &self.selected
            && selected != folder
            && selected.starts_with(folder)
        {
            self.selected = Some(folder.to_path_buf());
        }
        cx.notify();
    }

    fn toggle(&mut self, folder: &Path, cx: &mut Context<Self>) {
        if self.expanded.contains(folder) {
            self.collapse(folder, cx);
        } else {
            self.expand(folder.to_path_buf(), cx);
        }
    }

    fn set_library(&mut self, library: i64, on: bool, cx: &mut Context<Self>) {
        let Some(folder) = &self.selected else {
            return;
        };
        let db = self.root.read(cx).db().clone();
        let conn = db.lock();
        let saved = folders::set(&conn, folder, library, on);
        match saved.and_then(|()| FolderLibraries::load(&conn)) {
            Ok(marks) => {
                self.marks = marks;
                self.message.clear();
            }
            Err(err) => self.message = format!("Not saved: {err:#}"),
        }
        cx.notify();
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(ix) {
            self.selected = Some(row.folder.path.clone());
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(ix) = self.selected_row() else {
            return self.select(0, cx);
        };
        let row = &self.rows[ix];
        let folder = row.folder.path.clone();
        let depth = row.depth;
        let open = self.expanded.contains(&folder);
        match event.keystroke.key.as_str() {
            "up" => self.select(ix.saturating_sub(1), cx),
            "down" => self.select(ix + 1, cx),
            "right" if open => self.select(ix + 1, cx),
            "right" if row.folder.has_children => self.expand(folder, cx),
            "left" if open => self.collapse(&folder, cx),
            "left" => {
                if let Some(parent) = self.rows[..ix].iter().rposition(|row| row.depth < depth) {
                    self.select(parent, cx);
                }
            }
            _ => {}
        }
    }

    fn selected_row(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows
            .iter()
            .position(|row| row.folder.path == *selected)
    }

    fn render_row(&self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let row = &self.rows[ix];
        let folder = row.folder.path.clone();
        let selected = self.selected.as_ref() == Some(&folder);
        let own = self.marks.own(&folder);
        let names: Vec<&str> = self
            .libraries
            .iter()
            .filter(|(id, _)| own.contains(id))
            .map(|(_, name)| name.as_str())
            .collect();
        let arrow = if self.expanded.contains(&folder) {
            "icons/opened.svg"
        } else {
            "icons/closed.svg"
        };
        let mut toggle = div()
            .id(("toggle", ix))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(18.0))
            .h_full();
        if row.folder.has_children {
            let folder = folder.clone();
            toggle = toggle
                .child(
                    svg()
                        .path(arrow)
                        .size(px(10.0))
                        .text_color(rgb(theme.text.value())),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.toggle(&folder, cx)
                }));
        }
        let mut name = div().flex_1().min_w(px(0.0)).truncate();
        name = if row.folder.missing {
            name.opacity(0.5)
                .child(format!("{} (not found)", row.folder.name))
        } else {
            name.child(row.folder.name.clone())
        };
        let hover = rgb(theme.hover.value());
        let has_children = row.folder.has_children;
        let line = div()
            .id(ix)
            .flex()
            .items_center()
            .w_full()
            .h(px(theme.row_height))
            .pl(px(4.0 + INDENT * row.depth as f32))
            .pr(px(8.0))
            .gap(px(2.0))
            .child(toggle)
            .child(name)
            .child(
                div()
                    .flex_none()
                    .max_w(px(220.0))
                    .truncate()
                    .opacity(0.6)
                    .child(names.join(", ")),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.selected = Some(folder.clone());
                if event.click_count() == 2 && has_children {
                    this.toggle(&folder, cx);
                }
                cx.notify();
            }));
        if selected {
            line.bg(rgb(theme.selection.value()))
        } else {
            line.hover(move |style| style.bg(hover))
        }
    }

    fn render_libraries(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("libraries")
            .flex_none()
            .w(px(LIBRARIES_WIDTH))
            .h_full()
            .overflow_y_scroll()
            .py(px(4.0));
        let Some(folder) = &self.selected else {
            return list;
        };
        if self.libraries.is_empty() {
            return list.child(
                div()
                    .px(px(8.0))
                    .opacity(0.6)
                    .child("No libraries yet. Add them in the preferences."),
            );
        }
        let own = self.marks.own(folder);
        for (id, name) in &self.libraries {
            let id = *id;
            let on = own.contains(&id);
            let from = self.marks.source(folder, id).filter(|_| !on);
            list = list.child(match from {
                // Can only be taken out where it was set.
                Some(from) => labelled_check(
                    theme,
                    ("library", id as usize),
                    format!("{name} (from {})", short_name(from)),
                    true.into(),
                )
                .opacity(0.5),
                None => labelled_check(theme, ("library", id as usize), name.clone(), on.into())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.set_library(id, !on, cx)
                    })),
            });
        }
        list
    }
}

fn music_folders(root: &Entity<RootView>, cx: &App) -> Vec<PathBuf> {
    root.read(cx).config().library_roots.clone()
}

/// The path as scanned tracks have it, in case the settings were edited by hand.
fn canonical(folder: &Path) -> PathBuf {
    std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())
}

fn short_name(folder: &Path) -> String {
    folder
        .file_name()
        .unwrap_or(folder.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl Render for FolderBrowser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let gridline = rgb(theme.gridline.value());
        let tree = div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .bg(rgb(theme.list_bg.value()))
            .border_r_1()
            .border_color(gridline);
        let tree = if self.rows.is_empty() {
            tree.child(
                div()
                    .p(px(8.0))
                    .opacity(0.6)
                    .child("No music folders yet. Add one in the preferences."),
            )
        } else {
            let row_theme = theme.clone();
            tree.child(
                uniform_list(
                    "folders",
                    self.rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|ix| this.render_row(ix, &row_theme, cx).into_any_element())
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full(),
            )
        };
        div()
            .key_context("Dialog")
            .track_focus(&self.focus)
            .on_action(|_: &Dismiss, window, _| window.remove_window())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.on_key(event, cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.chrome_bg.value()))
            .text_color(rgb(theme.text.value()))
            .font_family(FONT_FAMILY)
            .text_size(px(theme.base_font_size))
            .child(div().flex_none().p(px(8.0)).child(if self.message.is_empty() {
                "New tracks join the libraries of the folder they are in and of all folders \
                 above it. Tracks you already have do not change."
                    .to_string()
            } else {
                self.message.clone()
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .border_t_1()
                    .border_color(gridline)
                    .child(tree)
                    .child(self.render_libraries(&theme, cx)),
            )
    }
}
