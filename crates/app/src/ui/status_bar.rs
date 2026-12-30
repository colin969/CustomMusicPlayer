//! Two-line status bar: table totals, what is playing, messages and volume.

use core::engine::PlaybackState;
use core::query::TrackRow;
use std::time::Duration;

use gpui::{Context, IntoElement, ParentElement, SharedString, Styled, div, px, rgb};

use super::RootView;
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

pub fn render(
    theme: &Theme,
    status: Status,
    volume_bounds: &SliderBounds,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let (playing, codec) = now_playing(&status);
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
        .border_t_1()
        .border_color(rgb(theme.gridline.value()))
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
                .max_w(px(420.0))
                .truncate()
                .opacity(0.7)
                .child(status.message),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(110.0))
                .child(slider::render(
                    theme,
                    SliderKind::Volume,
                    status.volume,
                    true,
                    volume_bounds,
                    cx,
                ))
                .child(
                    div()
                        .h(px(20.0))
                        .text_center()
                        .child(format_db(status.volume_db)),
                ),
        )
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
