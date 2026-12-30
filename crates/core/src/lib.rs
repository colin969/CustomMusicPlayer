//! Backend core for Custom Music Player: database, metadata, scanning,
//! querying, playback and configuration. No GPUI dependency.

pub mod db;
pub mod gain;
pub mod metadata;
pub mod playlists;
pub mod query;
pub mod scan;

/// Returns the application's user-facing name.
pub fn app_name() -> &'static str {
    "Custom Music Player"
}
