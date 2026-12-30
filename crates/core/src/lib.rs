//! Backend core for Custom Music Player: database, metadata, scanning,
//! querying, playback and configuration. No GPUI dependency.

/// Returns the application's user-facing name.
pub fn app_name() -> &'static str {
    "Custom Music Player"
}
