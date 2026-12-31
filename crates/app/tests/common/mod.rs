//! Headless UI harness: runs the real `RootView` with real fonts and GPU
//! rendering but no window, display server or user data. See docs/TESTING.md.
#![allow(dead_code)]

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use app::assets::Assets;
use app::theme::Theme;
use app::ui::{Files, RootView, Services};
use core::config::{Config, SavedState};
use core::db::TempDb;
use core::db::dao::albums::{self, AlbumUpsert};
use core::db::dao::libraries;
use core::db::dao::tracks::{self, TrackUpsert};
use core::metadata::TagEdits;
use core::player::Output;
use gpui::{
    Action, AnyWindowHandle, AppContext, Entity, HeadlessAppContext, Keystroke, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollDelta,
    ScrollEvent, point, px, size,
};
use mpris::{Command, Media, Now};

pub const WIDTH: f32 = 1280.0;
pub const HEIGHT: f32 = 800.0;

/// Audio device stand-in. `files` lists what is playing or queued.
#[derive(Clone, Default)]
pub struct FakeOutput(Rc<FakeState>);

#[derive(Default)]
struct FakeState {
    files: RefCell<Vec<String>>,
    elapsed: Cell<Duration>,
    volume: Cell<f32>,
    gains: RefCell<Vec<f64>>,
}

impl FakeOutput {
    pub fn files(&self) -> Vec<String> {
        self.0.files.borrow().clone()
    }
    pub fn volume(&self) -> f32 {
        self.0.volume.get()
    }
    /// Gains last set for what is playing and queued.
    pub fn gains(&self) -> Vec<f64> {
        self.0.gains.borrow().clone()
    }
    pub fn finish_track(&self) {
        self.0.files.borrow_mut().remove(0);
        self.0.elapsed.set(Duration::ZERO);
    }
}

impl Output for FakeOutput {
    fn play_now(&self, path: &Path, gain_db: f64) -> anyhow::Result<()> {
        self.stop();
        self.enqueue(path, gain_db)
    }
    fn enqueue(&self, path: &Path, _: f64) -> anyhow::Result<()> {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        self.0.files.borrow_mut().push(name);
        Ok(())
    }
    fn queued(&self) -> usize {
        self.0.files.borrow().len()
    }
    fn pause(&self) {}
    fn resume(&self) {}
    fn stop(&self) {
        self.0.files.take();
        self.0.elapsed.set(Duration::ZERO);
    }
    fn seek(&self, position: Duration) {
        self.0.elapsed.set(position);
    }
    fn elapsed(&self) -> Duration {
        self.0.elapsed.get()
    }
    fn set_volume(&self, volume: f32) {
        self.0.volume.set(volume);
    }
    fn set_gains(&self, gains_db: &[f64]) {
        self.0.gains.replace(gains_db.to_vec());
    }
    fn check(&self) -> anyhow::Result<()> {
        Ok(())
    }
}

pub struct Harness {
    // Dropped before `db`, so the view releases the database first.
    cx: HeadlessAppContext,
    main: AnyWindowHandle,
    /// The window that gets input: the main one or an opened dialog.
    window: AnyWindowHandle,
    pub root: Entity<RootView>,
    pub audio: FakeOutput,
    /// What the desktop is told, and what it asks for.
    pub now_playing: async_channel::Receiver<Now>,
    media_commands: async_channel::Sender<Command>,
    pub db: TempDb,
}

impl Harness {
    pub fn new(db: TempDb, theme: Theme) -> Self {
        Self::with_services(db, theme, Config::default(), SavedState::default(), None)
    }

    pub fn with_roots(db: TempDb, theme: Theme, roots: Vec<PathBuf>) -> Self {
        let config = Config {
            library_roots: roots,
            ..Default::default()
        };
        Self::with_services(db, theme, config, SavedState::default(), None)
    }

    pub fn with_services(
        db: TempDb,
        theme: Theme,
        config: Config,
        state: SavedState,
        files: Option<Files>,
    ) -> Self {
        Self::sized(db, theme, config, state, files, (WIDTH, HEIGHT))
    }

    pub fn sized(
        db: TempDb,
        theme: Theme,
        config: Config,
        state: SavedState,
        files: Option<Files>,
        (width, height): (f32, f32),
    ) -> Self {
        let text = Arc::new(gpui_renderer_wgpu::CosmicTextSystem::new(
            app::ui::FONT_FAMILY,
        ));
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(Assets), || {
            gpui_platform::current_headless_renderer()
        });
        cx.update(|cx| {
            cx.text_system()
                .add_fonts(vec![
                    Cow::Borrowed(
                        include_bytes!("../../assets/fonts/NotoSansCJKjp-Regular.otf").as_slice(),
                    ),
                    Cow::Borrowed(
                        include_bytes!("../../assets/fonts/NotoSansCJKjp-Bold.otf").as_slice(),
                    ),
                ])
                .expect("fonts load");
            app::ui::keys::bind(cx);
        });
        let handle = db.db().clone();
        let audio = FakeOutput::default();
        let device = audio.clone();
        let (media, now_playing, media_commands) = Media::channels();
        let services = Services {
            config,
            state,
            files,
            notice: None,
            open_output: Box::new(move || Ok(Box::new(device.clone()))),
            media: Some(media),
        };
        let window = cx
            .open_window(size(px(width), px(height)), |window, cx| {
                cx.new(|cx| RootView::new(handle, theme, services, window, cx))
            })
            .expect("window opens");
        let root = cx.read_window(&window, |root, _| root).unwrap();
        cx.run_until_parked();
        let mut harness = Self {
            cx,
            main: window.into(),
            window: window.into(),
            root,
            audio,
            db,
            now_playing,
            media_commands,
        };
        // The pointer starts at (0, 0), which would hover the File menu.
        harness.move_mouse(width / 2.0, height - 100.0);
        harness
            .cx
            .update_window(harness.window, |_, window, _| window.refresh())
            .unwrap();
        harness.cx.run_until_parked();
        harness
    }

    /// Uses the desktop's media controls. Returns what they show afterwards,
    /// if that changed.
    pub fn media(&mut self, command: Command) -> Option<Now> {
        while self.now_playing.try_recv().is_ok() {}
        self.media_commands.try_send(command).unwrap();
        self.cx.run_until_parked();
        std::iter::from_fn(|| self.now_playing.try_recv().ok()).last()
    }

    pub fn move_mouse(&mut self, x: f32, y: f32) {
        self.event(PlatformInput::MouseMove(MouseMoveEvent {
            position: point(px(x), px(y)),
            pressed_button: None,
            modifiers: Modifiers::none(),
        }));
    }

    fn event(&mut self, event: PlatformInput) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    /// Left-clicks at window coordinates (pixels).
    pub fn click(&mut self, x: f32, y: f32) {
        self.press(x, y, 1);
        self.release(x, y, 1);
    }

    pub fn click_with(&mut self, x: f32, y: f32, modifiers: Modifiers) {
        self.button(x, y, 1, MouseButton::Left, modifiers, true);
        self.button(x, y, 1, MouseButton::Left, modifiers, false);
    }

    pub fn right_click(&mut self, x: f32, y: f32) {
        self.move_mouse(x, y);
        self.button(x, y, 1, MouseButton::Right, Modifiers::none(), true);
        self.button(x, y, 1, MouseButton::Right, Modifiers::none(), false);
    }

    /// Presses a key, written like `ctrl-a`.
    pub fn key(&mut self, key: &'static str) {
        self.keystroke(Keystroke::parse(key).unwrap());
    }

    /// Presses keys so fast that nothing happens in between.
    pub fn keys_at_once(&mut self, keys: &[&'static str]) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                for key in keys {
                    window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                }
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    /// Types text, one key per character.
    pub fn type_text(&mut self, text: &str) {
        for ch in text.chars() {
            if ch == ' ' {
                self.key("space");
                continue;
            }
            self.keystroke(Keystroke {
                key: ch.to_lowercase().to_string(),
                key_char: Some(ch.to_string()),
                ..Default::default()
            });
        }
    }

    fn keystroke(&mut self, keystroke: Keystroke) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_keystroke(keystroke, cx);
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    /// Sends input to the dialog that is open.
    pub fn enter_dialog(&mut self) {
        let main = self.main;
        let windows = self.cx.update(|cx| cx.windows());
        self.window = windows
            .into_iter()
            .find(|window| *window != main)
            .expect("a dialog is open");
        self.cx
            .update_window(self.window, |_, window, _| window.refresh())
            .unwrap();
        self.cx.run_until_parked();
    }

    pub fn dialog_open(&mut self) -> bool {
        self.cx.update(|cx| cx.windows().len()) > 1
    }

    pub fn leave_dialog(&mut self) {
        self.window = self.main;
    }

    pub fn update_root(&mut self, f: impl FnOnce(&mut RootView, &mut gpui::Context<RootView>)) {
        let root = self.root.clone();
        self.cx.update(|cx| root.update(cx, |root, cx| f(root, cx)));
        self.cx.run_until_parked();
    }

    pub fn double_click(&mut self, x: f32, y: f32) {
        self.click(x, y);
        self.press(x, y, 2);
        self.release(x, y, 2);
    }

    pub fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.press(from.0, from.1, 1);
        self.event(PlatformInput::MouseMove(MouseMoveEvent {
            position: point(px(to.0), px(to.1)),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::none(),
        }));
        self.release(to.0, to.1, 1);
    }

    /// Drags without letting go, so that the feedback can be seen.
    pub fn drag_hold(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.drag_hold_with(from, to, Modifiers::none());
    }

    /// `modifiers` are held when the button goes down.
    pub fn drag_hold_with(&mut self, from: (f32, f32), to: (f32, f32), modifiers: Modifiers) {
        self.move_mouse(from.0, from.1);
        self.button(from.0, from.1, 1, MouseButton::Left, modifiers, true);
        for step in 1..=4 {
            let part = step as f32 / 4.0;
            let x = from.0 + (to.0 - from.0) * part;
            let y = from.1 + (to.1 - from.1) * part;
            self.event(PlatformInput::MouseMove(MouseMoveEvent {
                position: point(px(x), px(y)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            }));
        }
    }

    pub fn drop_at(&mut self, at: (f32, f32)) {
        self.release(at.0, at.1, 1);
        // Lets the view notice that the drag is over.
        self.advance(Duration::from_millis(50));
    }

    fn press(&mut self, x: f32, y: f32, click_count: usize) {
        self.move_mouse(x, y);
        let none = Modifiers::none();
        self.button(x, y, click_count, MouseButton::Left, none, true);
    }

    fn release(&mut self, x: f32, y: f32, click_count: usize) {
        let none = Modifiers::none();
        self.button(x, y, click_count, MouseButton::Left, none, false);
    }

    fn button(
        &mut self,
        x: f32,
        y: f32,
        click_count: usize,
        button: MouseButton,
        modifiers: Modifiers,
        down: bool,
    ) {
        let position = point(px(x), px(y));
        self.event(if down {
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                modifiers,
                button,
                click_count,
                first_mouse: false,
            })
        } else {
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                modifiers,
                button,
                click_count,
            })
        });
    }

    pub fn dispatch(&mut self, action: impl Action) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_action(Box::new(action), cx)
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    /// Lets app time pass, e.g. for the player poll.
    pub fn advance(&mut self, time: Duration) {
        self.cx.advance_clock(time);
        self.cx.run_until_parked();
    }

    /// Scrolls down by `pixels` with the pointer at the given position.
    pub fn scroll_down(&mut self, x: f32, y: f32, pixels: f32) {
        self.move_mouse(x, y);
        self.event(PlatformInput::Scroll(ScrollEvent {
            position: point(px(x), px(y)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-pixels))),
            ..Default::default()
        }));
    }

    pub fn read<R>(&self, f: impl FnOnce(&RootView) -> R) -> R {
        self.cx.read_entity(&self.root, |root, _| f(root))
    }

    /// Saves `target/ui-shots/<name>.png` and returns its path.
    pub fn screenshot(&mut self, name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-shots");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.png"));
        self.cx
            .capture_screenshot(self.window)
            .expect("headless render")
            .save(&path)
            .unwrap();
        path
    }
}

/// Copies real FLAC files "Song 1..n" of one album into the database's folder
/// and returns that folder. They are not scanned yet.
pub fn real_files(db: &TempDb, count: u32) -> PathBuf {
    let dir = db.dir().join("files");
    std::fs::create_dir(&dir).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/tone.flac");
    for n in 1..=count {
        let path = dir.join(format!("{n}.flac"));
        std::fs::copy(&fixture, &path).unwrap();
        let tags = TagEdits {
            title: Some(format!("Song {n}")),
            artists: Some("Aki".into()),
            track_number: Some(Some(n)),
            album: Some("Old".into()),
            album_artists: Some("Aki".into()),
            ..Default::default()
        };
        core::metadata::write(&path, &tags).unwrap();
    }
    dir
}

/// Folder of a seeded album; tests may put a cover there.
pub fn album_dir(db: &TempDb, title: &str, artist: &str) -> PathBuf {
    db.dir().join("music").join(artist).join(title)
}

/// Inserts an album in the `Music` library with `count` tracks "<title> 1..n".
pub fn seed_album(db: &TempDb, title: &str, artist: &str, count: i32) -> i64 {
    let conn = db.db().lock();
    let music = libraries::find_or_create(&conn, "Music").unwrap();
    let album_id = albums::find_or_create(
        &conn,
        &AlbumUpsert {
            key: core::scan::album_key(title, &[artist.to_string()]),
            title: title.into(),
            year: Some(2024),
            genre: None,
            album_gain_db: None,
            cover_path: None,
            cover_hash: None,
            album_artists: vec![artist.into()],
        },
    )
    .unwrap();
    for n in 1..=count {
        let filename = format!("{n:02}.flac");
        let dir = album_dir(db, title, artist).display().to_string();
        let id = tracks::insert(
            &conn,
            &TrackUpsert {
                path: format!("{dir}/{filename}"),
                dir,
                filename,
                album_id: Some(album_id),
                title: format!("{title} {n}"),
                track_number: Some(n),
                track_artists: vec![("artist".into(), artist.into())],
                bitrate: Some(1000),
                duration_ms: Some(180_000),
                total_tracks: Some(count),
                disc_number: Some(1),
                total_discs: Some(1),
                year: Some(2024),
                genre: None,
                composer: None,
                performer: None,
                comment: None,
                sample_rate: Some(48_000),
                channels: Some(2),
                codec: Some("FLAC".into()),
                song_gain_db: None,
                mtime_ms: None,
                size_bytes: None,
                missing: false,
                added_at: 0,
                updated_at: 0,
            },
        )
        .unwrap();
        tracks::set_libraries(&conn, id, &[music]).unwrap();
    }
    album_id
}
