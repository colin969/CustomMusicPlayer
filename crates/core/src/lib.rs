//! Backend core for Custom Music Player: database, metadata, scanning,
//! querying, playback and configuration. No GPUI dependency.

pub mod album_artist;
pub mod art;
pub mod config;
pub mod db;
pub mod edit;
pub mod engine;
pub mod folders;
pub mod gain;
pub mod metadata;
mod opus;
pub mod player;
pub mod playlists;
pub mod query;
pub mod queue;
mod readahead;
pub mod scan;

/// Returns the application's user-facing name.
pub fn app_name() -> &'static str {
    "Custom Music Player"
}
