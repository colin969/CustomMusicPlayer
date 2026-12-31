//! Desktop media controls, over the D-Bus interface MPRIS: the taskbar
//! preview, the media player widget and media keys show and control playback.
//!
//! The D-Bus side runs on its own thread. The app sends it what is playing and
//! gets commands back.
//!
//! A crate of its own because zbus needs the standard `core`, which this
//! workspace's `core` crate hides from its users.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use url::Url;
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::interface;
use zbus::object_server::{InterfaceRef, SignalEmitter};
use zbus::zvariant::{ObjectPath, Value};

const BUS_NAME: &str = "org.mpris.MediaPlayer2.custom_music_player";
const OBJECT: &str = "/org/mpris/MediaPlayer2";
/// Smaller differences between the real and the expected position are not a
/// seek, only timing.
const SEEK_TOLERANCE: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Stopped,
    Playing,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

/// What the desktop asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    Seek(Duration),
    Volume(f32),
    Shuffle(bool),
    Repeat(RepeatMode),
    Quit,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: i64,
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub number: Option<i32>,
    pub length: Duration,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub state: PlaybackState,
    pub track: Option<Track>,
    /// There is something to play.
    pub can_play: bool,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

#[derive(Clone, Debug)]
pub struct Now {
    pub status: Status,
    /// Playback position at the time `at`.
    pub position: Duration,
    pub at: Instant,
    /// The position is not where normal playback would have got to.
    pub jumped: bool,
}

impl Now {
    fn position(&self) -> Duration {
        let length = self
            .status
            .track
            .as_ref()
            .map_or(Duration::ZERO, |t| t.length);
        match self.status.state {
            PlaybackState::Playing => (self.position + self.at.elapsed()).min(length),
            _ => self.position,
        }
    }
}

/// Finds a file with the cover of the track at a path. Runs on the D-Bus
/// thread, so it may be slow.
pub type FindCover = Box<dyn Fn(&Path) -> Option<PathBuf> + Send>;

/// The app's end of the connection.
pub struct Media {
    now: Sender<Now>,
    commands: Receiver<Command>,
    last: Option<Now>,
}

impl Media {
    /// Shows up on the desktop as `name`. `app_id` is the name of the app's
    /// desktop file. Without D-Bus the app only lacks these controls.
    pub fn connect(name: &'static str, app_id: &'static str, cover: FindCover) -> Self {
        let (media, now, commands) = Self::channels();
        std::thread::spawn(move || {
            if let Err(err) = zbus::block_on(serve(name, app_id, now, commands, cover)) {
                eprintln!("no desktop media controls: {err}");
            }
        });
        media
    }

    /// Without D-Bus, for tests.
    pub fn channels() -> (Self, Receiver<Now>, Sender<Command>) {
        let (now, now_received) = async_channel::unbounded();
        let (send_command, commands) = async_channel::unbounded();
        let media = Self {
            now,
            commands,
            last: None,
        };
        (media, now_received, send_command)
    }

    pub fn commands(&self) -> Receiver<Command> {
        self.commands.clone()
    }

    /// Call often: only sends changes.
    pub fn publish(&mut self, status: Status, position: Duration) {
        let jumped = self
            .last
            .as_ref()
            .is_some_and(|last| last.position().abs_diff(position) > SEEK_TOLERANCE);
        if !jumped && self.last.as_ref().is_some_and(|last| last.status == status) {
            return;
        }
        let now = Now {
            status,
            position,
            at: Instant::now(),
            jumped,
        };
        self.last = Some(now.clone());
        // Fails if there is no D-Bus.
        let _ = self.now.try_send(now);
    }
}

async fn serve(
    name: &'static str,
    app_id: &'static str,
    now: Receiver<Now>,
    commands: Sender<Command>,
    cover: FindCover,
) -> zbus::Result<()> {
    // The first message has everything the properties need.
    let Ok(first) = now.recv().await else {
        return Ok(());
    };
    let art = art_url(&first, &cover);
    let player = PlayerInterface {
        now: first,
        art,
        commands: commands.clone(),
    };
    let connection = zbus::connection::Builder::session()?
        .serve_at(
            OBJECT,
            AppInterface {
                name,
                app_id,
                commands,
            },
        )?
        .serve_at(OBJECT, player)?
        .build()
        .await?;
    // By default a second copy of the app would take the name from the first.
    let keep = RequestNameFlags::DoNotQueue;
    if !matches!(
        connection
            .request_name_with_flags(BUS_NAME, keep.into())
            .await,
        Ok(RequestNameReply::PrimaryOwner)
    ) {
        let own = format!("{BUS_NAME}.instance{}", std::process::id());
        connection.request_name(own).await?;
    }
    let player = connection
        .object_server()
        .interface::<_, PlayerInterface>(OBJECT)
        .await?;
    while let Ok(mut next) = now.recv().await {
        while let Ok(newer) = now.try_recv() {
            next = Now {
                jumped: next.jumped || newer.jumped,
                ..newer
            };
        }
        show(&player, next, &cover).await?;
    }
    Ok(())
}

/// Updates the properties and announces those that changed.
async fn show(
    player: &InterfaceRef<PlayerInterface>,
    next: Now,
    cover: &FindCover,
) -> zbus::Result<()> {
    let new_track = player.get().await.now.status.track != next.status.track;
    let art = new_track.then(|| art_url(&next, cover));
    let jumped = next.jumped;
    let old = {
        let mut player = player.get_mut().await;
        if let Some(art) = art {
            player.art = art;
        }
        std::mem::replace(&mut player.now, next).status
    };
    let emitter = player.signal_emitter();
    let player = player.get().await;
    let new = &player.now.status;
    if new_track {
        player.metadata_changed(emitter).await?;
        player.can_seek_changed(emitter).await?;
    }
    if old.state != new.state {
        player.playback_status_changed(emitter).await?;
        player.can_go_next_changed(emitter).await?;
        player.can_go_previous_changed(emitter).await?;
    }
    if old.can_play != new.can_play {
        player.can_play_changed(emitter).await?;
        player.can_pause_changed(emitter).await?;
    }
    if old.volume != new.volume {
        player.volume_changed(emitter).await?;
    }
    if old.shuffle != new.shuffle {
        player.shuffle_changed(emitter).await?;
    }
    if old.repeat != new.repeat {
        player.loop_status_changed(emitter).await?;
    }
    if jumped {
        PlayerInterface::seeked(emitter, player.position()).await?;
    }
    Ok(())
}

fn art_url(now: &Now, cover: &FindCover) -> Option<String> {
    let track = now.status.track.as_ref()?;
    let file = cover(Path::new(&track.path))?;
    Url::from_file_path(file).ok().map(String::from)
}

fn micros(duration: Duration) -> i64 {
    duration.as_micros() as i64
}

fn track_path(id: i64) -> ObjectPath<'static> {
    ObjectPath::try_from(format!("/custom_music_player/track/{id}"))
        .expect("digits make a valid path")
}

struct AppInterface {
    name: &'static str,
    app_id: &'static str,
    commands: Sender<Command>,
}

#[interface(name = "org.mpris.MediaPlayer2")]
impl AppInterface {
    /// Not possible: `can_raise` says so.
    fn raise(&self) {}
    fn quit(&self) {
        let _ = self.commands.try_send(Command::Quit);
    }
    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn identity(&self) -> &str {
        self.name
    }
    /// How the desktop finds the window these controls belong to.
    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        self.app_id
    }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct PlayerInterface {
    now: Now,
    /// Cover of the current track.
    art: Option<String>,
    commands: Sender<Command>,
}

impl PlayerInterface {
    fn send(&self, command: Command) {
        let _ = self.commands.try_send(command);
    }
    fn length(&self) -> Duration {
        let track = self.now.status.track.as_ref();
        track.map_or(Duration::ZERO, |track| track.length)
    }
    fn active(&self) -> bool {
        self.now.status.state != PlaybackState::Stopped
    }
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl PlayerInterface {
    fn next(&self) {
        self.send(Command::Next);
    }
    fn previous(&self) {
        self.send(Command::Previous);
    }
    fn pause(&self) {
        self.send(Command::Pause);
    }
    fn play_pause(&self) {
        self.send(Command::PlayPause);
    }
    fn stop(&self) {
        self.send(Command::Stop);
    }
    fn play(&self) {
        self.send(Command::Play);
    }
    /// Moves by `offset` microseconds. Past the end means the next track.
    fn seek(&self, offset: i64) {
        if !self.can_seek() {
            return;
        }
        let to = micros(self.now.position()).saturating_add(offset).max(0);
        self.send(if to > micros(self.length()) {
            Command::Next
        } else {
            Command::Seek(Duration::from_micros(to as u64))
        });
    }
    fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
        let current = self.now.status.track.as_ref();
        // Meant for a track that has ended since, or out of range.
        if self.can_seek()
            && current.is_some_and(|track| track_path(track.id) == track_id)
            && (0..=micros(self.length())).contains(&position)
        {
            self.send(Command::Seek(Duration::from_micros(position as u64)));
        }
    }
    /// Not possible: there are no supported schemes.
    fn open_uri(&self, _uri: &str) {}

    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> &str {
        match self.now.status.state {
            PlaybackState::Playing => "Playing",
            PlaybackState::Paused => "Paused",
            PlaybackState::Stopped => "Stopped",
        }
    }
    #[zbus(property)]
    fn loop_status(&self) -> &str {
        match self.now.status.repeat {
            RepeatMode::Off => "None",
            RepeatMode::One => "Track",
            RepeatMode::All => "Playlist",
        }
    }
    #[zbus(property)]
    fn set_loop_status(&mut self, status: &str) {
        let repeat = match status {
            "Track" => RepeatMode::One,
            "Playlist" => RepeatMode::All,
            _ => RepeatMode::Off,
        };
        self.now.status.repeat = repeat;
        self.send(Command::Repeat(repeat));
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn set_rate(&mut self, _rate: f64) {}
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn shuffle(&self) -> bool {
        self.now.status.shuffle
    }
    #[zbus(property)]
    fn set_shuffle(&mut self, shuffle: bool) {
        self.now.status.shuffle = shuffle;
        self.send(Command::Shuffle(shuffle));
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<&'static str, Value<'static>> {
        let Some(track) = self.now.status.track.clone() else {
            return HashMap::new();
        };
        let mut data = HashMap::from([
            ("mpris:trackid", Value::from(track_path(track.id))),
            ("xesam:title", track.title.into()),
            ("xesam:album", track.album.into()),
            ("xesam:artist", vec![track.artist].into()),
            ("xesam:albumArtist", vec![track.album_artist].into()),
        ]);
        if !track.length.is_zero() {
            data.insert("mpris:length", micros(track.length).into());
        }
        if let Some(number) = track.number {
            data.insert("xesam:trackNumber", number.into());
        }
        if let Some(art) = self.art.clone() {
            data.insert("mpris:artUrl", art.into());
        }
        data
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.now.status.volume.into()
    }
    #[zbus(property)]
    fn set_volume(&mut self, volume: f64) {
        if volume.is_finite() {
            let volume = volume.clamp(0.0, 1.0) as f32;
            self.now.status.volume = volume;
            self.send(Command::Volume(volume));
        }
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        micros(self.now.position())
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.active()
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.active()
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        self.now.status.can_play
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        self.now.status.can_play
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        !self.length().is_zero()
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn can_control(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(state: PlaybackState) -> (PlayerInterface, Receiver<Command>) {
        let (commands, received) = async_channel::unbounded();
        let track = Track {
            id: 7,
            path: "/music/a.flac".into(),
            title: "Title".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            album_artist: "Album artist".into(),
            number: None,
            length: Duration::from_secs(100),
        };
        let now = Now {
            status: Status {
                state,
                track: Some(track),
                can_play: true,
                volume: 1.0,
                shuffle: false,
                repeat: RepeatMode::Off,
            },
            position: Duration::from_secs(40),
            at: Instant::now(),
            jumped: false,
        };
        let player = PlayerInterface {
            now,
            art: None,
            commands,
        };
        (player, received)
    }

    #[test]
    fn seeking_stays_within_the_track() {
        let (player, received) = player(PlaybackState::Paused);
        let second = 1_000_000;
        player.seek(10 * second);
        player.seek(-90 * second);
        player.seek(61 * second);
        player.set_position(track_path(7), 5 * second);
        // Another track, or out of range: ignored.
        player.set_position(track_path(8), 5 * second);
        player.set_position(track_path(7), 101 * second);
        player.set_position(track_path(7), -1);
        let commands: Vec<_> = std::iter::from_fn(|| received.try_recv().ok()).collect();
        assert_eq!(
            commands,
            [
                Command::Seek(Duration::from_secs(50)),
                Command::Seek(Duration::ZERO),
                Command::Next,
                Command::Seek(Duration::from_secs(5)),
            ]
        );
    }

    #[test]
    fn the_position_only_moves_while_playing_and_stops_at_the_end() {
        let (mut paused, _) = player(PlaybackState::Paused);
        paused.now.at -= Duration::from_secs(20);
        assert_eq!(paused.now.position(), Duration::from_secs(40));
        let (mut playing, _) = player(PlaybackState::Playing);
        playing.now.at -= Duration::from_secs(20);
        assert_eq!(playing.now.position().as_secs(), 60);
        playing.now.at -= Duration::from_secs(200);
        assert_eq!(playing.now.position(), Duration::from_secs(100));
    }

    #[test]
    fn only_changes_are_published() {
        let (mut media, now, _commands) = Media::channels();
        let (player, _) = player(PlaybackState::Playing);
        let status = player.now.status;
        media.publish(status.clone(), Duration::from_secs(40));
        assert!(!now.try_recv().unwrap().jumped);
        media.publish(status.clone(), Duration::from_secs(40));
        assert!(now.try_recv().is_err());
        media.publish(status, Duration::from_secs(80));
        assert!(now.try_recv().unwrap().jumped);
    }
}
