//! Two-line status bar: table totals, what is playing, messages and volume.

use core::engine::PlaybackState;
use core::query::TrackRow;
use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, rgb,
};

use super::RootView;
use super::gain::{self, GainKind, Gains, format_gain};
use super::slider::{self, SliderBounds, SliderKind};
use crate::theme::Theme;

pub const STATUS_BAR_HEIGHT: f32 = 46.0;

pub struct Status<'a> {
    pub item_count: usize,
    pub total: Duration,
    pub state: PlaybackState,
    pub track: Option<&'a TrackRow>,
    pub elapsed: Duration,
    pub message: SharedString,
    pub volume: f32,
    pub volume_db: f32,
}

/// `m:ss`, or `h:mm:ss` from one hour.
pub fn format_time(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Volume relative to full, e.g. `−12.0 dB`.
fn format_db(db: f32) -> String {
    if db == f32::NEG_INFINITY {
        "−∞ dB".into()
    } else if db > -0.05 {
        "0.0 dB".into()
    } else {
        format!("−{:.1} dB", -db)
    }
}

fn now_playing(status: &Status) -> (String, String) {
    let Some(track) = status.track else {
        return ("Stopped".into(), String::new());
    };
    let state = match status.state {
        PlaybackState::Paused => "Paused",
        _ => "Playing",
    };
    let artist = if track.artists.is_empty() {
        &track.album_artists
    } else {
        &track.artists
    };
    (
        format!("{state}: {artist} – {}", track.title),
        codec_line(track, status.elapsed),
    )
}

/// `FLAC | 1797 kbps | 48000 Hz | Stereo | 3:09 / 3:33`, omitting unknowns.
fn codec_line(track: &TrackRow, elapsed: Duration) -> String {
    let known = |value: Option<i64>, unit: &str| {
        value
            .filter(|value| *value > 0)
            .map(|value| format!("{value} {unit}"))
    };
    let channels = track.channels.and_then(|channels| match channels {
        1 => Some("Mono".to_string()),
        2 => Some("Stereo".to_string()),
        n if n > 2 => Some(format!("{n} channels")),
        _ => None,
    });
    let duration = Duration::from_millis(track.duration_ms.unwrap_or(0).max(0) as u64);
    [
        track.codec.clone(),
        known(track.bitrate, "kbps"),
        known(track.sample_rate, "Hz"),
        channels,
        Some(format!(
            "{} / {}",
            format_time(elapsed),
            format_time(duration)
        )),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" | ")
}

/// A slider and what it is set to. Clicking the text swaps the volume for the
/// offsets of the playing track and back.
fn labelled_slider(
    theme: &Theme,
    id: &'static str,
    slider: impl IntoElement,
    label: String,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let hover = rgb(theme.hover.value());
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(110.0))
        .child(slider)
        .child(
            div()
                .id(id)
                .h(px(20.0))
                .text_center()
                .truncate()
                .rounded_sm()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(|root, _: &ClickEvent, _, cx| root.swap_volume_sliders(cx)))
                .child(label),
        )
        .into_any_element()
}

/// The offsets of the playing track, which are the album's unless it has its
/// own. The track slider takes the place of the volume.
fn gain_sliders(
    theme: &Theme,
    track: Option<&TrackRow>,
    gains: &Gains,
    cx: &mut Context<RootView>,
) -> Vec<AnyElement> {
    let track = track.map(|track| gains.current(track));
    let track = track.as_ref();
    let album_db = track.and_then(|t| t.album_id.map(|_| t.album_gain_db.unwrap_or(0.0)));
    let album = slider::render(
        theme,
        SliderKind::Gain(GainKind::Album),
        gain::position(album_db.unwrap_or(0.0)),
        album_db.is_some(),
        &gains.album_bounds,
        cx,
    );
    let album_label = album_db.map_or("Album".into(), |db| format!("Album: {}", format_gain(db)));
    let own = slider::render(
        theme,
        SliderKind::Gain(GainKind::Track),
        gain::position(track.map_or(0.0, |track| track.gain_db)),
        track.is_some(),
        &gains.track_bounds,
        cx,
    );
    let own_label = match track.map(|track| track.song_gain_db) {
        None => "Track".into(),
        Some(None) => "Track: as album".into(),
        Some(Some(db)) => format!("Track: {}", format_gain(db)),
    };
    vec![
        labelled_slider(theme, "album-gain", album, album_label, cx),
        labelled_slider(theme, "track-gain", own, own_label, cx),
    ]
}

pub fn render(
    theme: &Theme,
    status: Status,
    volume_bounds: &SliderBounds,
    gains: &Gains,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let (playing, codec) = now_playing(&status);
    let sliders = if gains.shown {
        gain_sliders(theme, status.track, gains, cx)
    } else {
        let slider = slider::render(
            theme,
            SliderKind::Volume,
            status.volume,
            true,
            volume_bounds,
            cx,
        );
        let label = format_db(status.volume_db);
        vec![labelled_slider(theme, "volume", slider, label, cx)]
    };
    let lines = |top: String, bottom: String| {
        div()
            .flex()
            .flex_col()
            .min_w(px(0.0))
            .child(div().h(px(20.0)).truncate().child(top))
            .child(div().h(px(20.0)).truncate().child(bottom))
    };
    div()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .h(px(STATUS_BAR_HEIGHT))
        .w_full()
        .px(px(8.0))
        .gap(px(12.0))
        .bg(rgb(theme.chrome_bg.value()))
        .child(
            lines(
                format!("{} items", status.item_count),
                format!("Length: {}", format_time(status.total)),
            )
            .flex_none()
            .w(px(160.0)),
        )
        .child(lines(playing, codec).flex_1())
        .child(
            div()
                .flex_none()
                .max_w(px(if gains.shown { 300.0 } else { 420.0 }))
                .truncate()
                .opacity(0.7)
                .child(status.message),
        )
        .children(sliders)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_times() {
        assert_eq!(format_time(Duration::from_secs(65)), "1:05");
        assert_eq!(format_time(Duration::from_secs(3_725)), "1:02:05");
    }

    #[test]
    fn formats_decibels() {
        assert_eq!(format_db(0.0), "0.0 dB");
        assert_eq!(format_db(-0.01), "0.0 dB");
        assert_eq!(format_db(-12.04), "−12.0 dB");
        assert_eq!(format_db(f32::NEG_INFINITY), "−∞ dB");
    }

    #[test]
    fn codec_line_leaves_out_unknown_values() {
        let mut track = TrackRow {
            codec: Some("FLAC".into()),
            bitrate: Some(1797),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration_ms: Some(213_000),
            ..Default::default()
        };
        assert_eq!(
            codec_line(&track, Duration::from_secs(189)),
            "FLAC | 1797 kbps | 48000 Hz | Stereo | 3:09 / 3:33"
        );
        track.bitrate = Some(0);
        track.channels = None;
        assert_eq!(
            codec_line(&track, Duration::ZERO),
            "FLAC | 48000 Hz | 0:00 / 3:33"
        );
    }
}
