//! Data-access objects for the schema defined in PLAN §4.4.

pub mod albums;
pub mod artists;
pub mod libraries;
pub mod tracks;

pub use albums::{Album, AlbumUpsert};
pub use tracks::{Track, TrackUpsert};
