//! The power menu (Ctrl+P): a tree of options picked with single keys.
//!
//! To add an option, give it an [`Act`] and list it in [`items`]. The same list
//! is drawn and answers the keys.

use core::query::FilterState;
use gpui::{
    ClickEvent, Context, InteractiveElement, IntoElement, Keystroke, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, rgb,
};

use super::RootView;
use super::menubar::MENU_BAR_HEIGHT;
use super::widgets::{Check, check_box};
use crate::theme::Theme;

const WIDTH: f32 = 380.0;
const TOP: f32 = MENU_BAR_HEIGHT + 40.0;
const MARGIN: f32 = 12.0;

/// A level of the tree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Root,
    Libraries,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::Root => "Power menu",
            Page::Libraries => "Library filter",
        }
    }

    fn parent(self) -> Option<Page> {
        match self {
            Page::Root => None,
            Page::Libraries => Some(Page::Root),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Open(Page),
    /// Between wanted and no matter.
    ToggleLibrary(i64),
    /// Between left out and no matter.
    ExcludeLibrary(i64),
    /// Between any and all of the wanted libraries.
    ToggleMatch,
    AllLibraries,
}

/// A key as GPUI names it, and whether Ctrl is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key(char, bool);

struct Item {
    /// Without a key, it can only be clicked.
    key: Option<Key>,
    label: SharedString,
    /// Current value, on the right.
    value: SharedString,
    checked: Option<Check>,
    act: Act,
    /// On right click.
    alt_act: Option<Act>,
}

impl Item {
    fn new(key: char, label: impl Into<SharedString>, act: Act) -> Self {
        Self {
            key: Some(Key(key, false)),
            label: label.into(),
            value: SharedString::default(),
            checked: None,
            act,
            alt_act: None,
        }
    }

    fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = value.into();
        self
    }
}

/// 1 to 9 and 0, then the same with Ctrl.
fn library_key(ix: usize) -> Option<Key> {
    let digit = char::from_digit((ix as u32 + 1) % 10, 10)?;
    (ix < 20).then_some(Key(digit, ix >= 10))
}

fn items(page: Page, libraries: &[(i64, String)], filter: &FilterState) -> Vec<Item> {
    match page {
        Page::Root => vec![
            Item::new('l', "Library filter", Act::Open(Page::Libraries))
                .value(describe(libraries, filter)),
        ],
        Page::Libraries => {
            let rows = libraries.iter().enumerate().map(|(ix, (id, name))| Item {
                key: library_key(ix),
                label: name.clone().into(),
                value: SharedString::default(),
                checked: Some(library_state(filter, *id)),
                act: Act::ToggleLibrary(*id),
                alt_act: Some(Act::ExcludeLibrary(*id)),
            });
            let mode = if filter.all_libraries {
                "all of them (AND)"
            } else {
                "any of them (OR)"
            };
            rows.chain([
                Item::new('o', "Tracks must be in", Act::ToggleMatch).value(mode),
                Item::new('a', "Show all, no filter", Act::AllLibraries),
            ])
            .collect()
        }
    }
}

/// The library filter in words, such as "Game and Music, not Instrumental".
pub fn describe(libraries: &[(i64, String)], filter: &FilterState) -> String {
    let names = |ids: &[i64], separator| {
        let names = libraries.iter().filter(|(id, _)| ids.contains(id));
        let names: Vec<&str> = names.map(|(_, name)| name.as_str()).collect();
        names.join(separator)
    };
    let separator = if filter.all_libraries {
        " and "
    } else {
        " or "
    };
    let wanted = names(&filter.library_ids, separator);
    let excluded = names(&filter.excluded_library_ids, " or ");
    match (wanted.is_empty(), excluded.is_empty()) {
        (true, true) => "All".into(),
        (false, true) => wanted,
        (true, false) => format!("Not {excluded}"),
        (false, false) => format!("{wanted}, not {excluded}"),
    }
}

pub fn filters_libraries(filter: &FilterState) -> bool {
    !filter.library_ids.is_empty() || !filter.excluded_library_ids.is_empty()
}

fn library_state(filter: &FilterState, id: i64) -> Check {
    if filter.excluded_library_ids.contains(&id) {
        Check::Crossed
    } else {
        filter.library_ids.contains(&id).into()
    }
}

fn toggle_library(filter: &mut FilterState, id: i64) {
    set_library(filter, id, Check::On);
}

fn exclude_library(filter: &mut FilterState, id: i64) {
    set_library(filter, id, Check::Crossed);
}

/// Puts the library in the given state, or in none if it is in that already.
fn set_library(filter: &mut FilterState, id: i64, state: Check) {
    let before = library_state(filter, id);
    filter.library_ids.retain(|other| *other != id);
    filter.excluded_library_ids.retain(|other| *other != id);
    match state {
        _ if state == before => {}
        Check::Crossed => filter.excluded_library_ids.push(id),
        _ => filter.library_ids.push(id),
    }
}

impl RootView {
    pub(super) fn open_power_menu(
        &mut self,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu = None;
        self.popup = None;
        self.power = Some(page);
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// A key was pressed while the menu is open. It gets all of them.
    pub(super) fn power_key(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) {
        let Some(page) = self.power else { return };
        cx.stop_propagation();
        cx.notify();
        let modifiers = stroke.modifiers;
        match stroke.key.as_str() {
            "escape" | "enter" => self.power = None,
            "p" if modifiers.control => self.power = None,
            "backspace" => self.power = page.parent(),
            key => {
                let mut chars = key.chars();
                let (Some(key), None) = (chars.next(), chars.next()) else {
                    return;
                };
                if modifiers.alt || modifiers.platform {
                    return;
                }
                let key = Key(key.to_ascii_lowercase(), modifiers.control);
                let items = items(page, self.sidebar.libraries(), &self.filter);
                if let Some(item) = items.iter().find(|item| item.key == Some(key)) {
                    self.power_act(item.act, cx);
                }
            }
        }
    }

    fn power_act(&mut self, act: Act, cx: &mut Context<Self>) {
        match act {
            Act::Open(page) => self.power = Some(page),
            Act::ToggleLibrary(id) => self.apply_filter(|filter| toggle_library(filter, id), cx),
            Act::ExcludeLibrary(id) => self.apply_filter(|filter| exclude_library(filter, id), cx),
            Act::ToggleMatch => {
                self.apply_filter(|filter| filter.all_libraries = !filter.all_libraries, cx)
            }
            Act::AllLibraries => self.apply_filter(
                |filter| {
                    filter.library_ids.clear();
                    filter.excluded_library_ids.clear();
                },
                cx,
            ),
        }
        cx.notify();
    }
}

/// Outlined like a key on the keyboard.
fn key_cap(theme: &Theme, key: Option<Key>) -> impl IntoElement {
    let slot = div().flex().flex_none().w(px(52.0));
    let Some(Key(key, ctrl)) = key else {
        return slot;
    };
    let key = key.to_ascii_uppercase();
    let label = if ctrl {
        format!("Ctrl+{key}")
    } else {
        key.to_string()
    };
    slot.child(
        div()
            .px(px(5.0))
            .bg(rgb(theme.chrome_bg.value()))
            .border_1()
            .border_color(rgb(theme.gridline.value()))
            .rounded_sm()
            .child(label),
    )
}

pub fn render(
    theme: &Theme,
    page: Page,
    libraries: &[(i64, String)],
    filter: &FilterState,
    window: &Window,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let viewport = window.viewport_size();
    let hover = rgb(theme.hover.value());
    let mut rows = div()
        .id("power-items")
        .flex()
        .flex_col()
        .min_h(px(0.0))
        .overflow_y_scroll();
    for (ix, item) in items(page, libraries, filter).into_iter().enumerate() {
        let (act, alt_act) = (item.act, item.alt_act);
        rows = rows.child(
            div()
                .id(("power-item", ix))
                .flex()
                .flex_none()
                .items_center()
                .h(px(theme.row_height + 4.0))
                .px(px(MARGIN))
                .gap(px(6.0))
                .child(key_cap(theme, item.key))
                .children(item.checked.map(|check| check_box(theme, check)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .child(item.label.clone()),
                )
                .child(
                    div()
                        .max_w(px(200.0))
                        .truncate()
                        .opacity(0.65)
                        .child(item.value.clone()),
                )
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |root, _: &ClickEvent, _, cx| root.power_act(act, cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |root, _, _, cx| {
                        if let Some(act) = alt_act {
                            root.power_act(act, cx);
                        }
                    }),
                ),
        );
    }
    let hint = match page.parent() {
        Some(_) => "Backspace: back   Esc: close",
        None => "Esc: close",
    };
    div()
        .id("power-menu")
        .occlude()
        .absolute()
        .top(px(TOP))
        .left((viewport.width - px(WIDTH)) / 2.0)
        .w(px(WIDTH))
        .max_h(viewport.height - px(TOP + MARGIN))
        .flex()
        .flex_col()
        .pb(px(4.0))
        .bg(rgb(theme.list_bg.value()))
        .border_1()
        .border_color(rgb(theme.gridline.value()))
        .rounded_sm()
        .shadow_lg()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .h(px(theme.row_height + 6.0))
                .mb(px(4.0))
                .px(px(MARGIN))
                .border_b_1()
                .border_color(rgb(theme.gridline.value()))
                .child(page.title())
                .child(div().opacity(0.65).child(hint)),
        )
        .child(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn libraries(count: i64) -> Vec<(i64, String)> {
        (1..=count).map(|id| (id, format!("L{id}"))).collect()
    }

    #[test]
    fn libraries_past_ten_need_ctrl_and_past_twenty_have_no_key() {
        let items = items(Page::Libraries, &libraries(21), &FilterState::default());
        let key = |ix: usize| items[ix].key;
        assert_eq!(key(0), Some(Key('1', false)));
        assert_eq!(key(8), Some(Key('9', false)));
        assert_eq!(key(9), Some(Key('0', false)));
        assert_eq!(key(10), Some(Key('1', true)));
        assert_eq!(key(19), Some(Key('0', true)));
        assert_eq!(key(20), None);
        assert_eq!(items[21].act, Act::ToggleMatch);
    }

    #[test]
    fn every_key_is_used_once_per_page() {
        for page in [Page::Root, Page::Libraries] {
            let items = items(page, &libraries(20), &FilterState::default());
            let keys: Vec<Key> = items.iter().filter_map(|item| item.key).collect();
            for (ix, key) in keys.iter().enumerate() {
                assert!(!keys[..ix].contains(key), "{page:?}: {key:?}");
            }
        }
    }

    #[test]
    fn the_filter_is_described_in_words() {
        let mut filter = FilterState::default();
        assert_eq!(describe(&libraries(3), &filter), "All");
        toggle_library(&mut filter, 3);
        assert_eq!(describe(&libraries(3), &filter), "L3");
        toggle_library(&mut filter, 1);
        assert_eq!(describe(&libraries(3), &filter), "L1 or L3");
        filter.all_libraries = true;
        assert_eq!(describe(&libraries(3), &filter), "L1 and L3");
        toggle_library(&mut filter, 3);
        assert_eq!(filter.library_ids, [1]);

        exclude_library(&mut filter, 2);
        assert_eq!(describe(&libraries(3), &filter), "L1, not L2");
        toggle_library(&mut filter, 1);
        exclude_library(&mut filter, 3);
        assert_eq!(describe(&libraries(3), &filter), "Not L2 or L3");
    }

    #[test]
    fn a_library_is_wanted_left_out_or_neither() {
        let mut filter = FilterState::default();
        let steps: [(fn(&mut FilterState, i64), Check); 6] = [
            (toggle_library, Check::On),
            (exclude_library, Check::Crossed),
            (toggle_library, Check::On),
            (toggle_library, Check::Off),
            (exclude_library, Check::Crossed),
            (exclude_library, Check::Off),
        ];
        for (change, state) in steps {
            change(&mut filter, 1);
            assert_eq!(library_state(&filter, 1), state);
            assert!(filter.library_ids.len() + filter.excluded_library_ids.len() <= 1);
        }
    }
}
