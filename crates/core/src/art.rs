//! Finds the cover art for a track: embedded picture first, then a loose
//! image in the track's folder.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use crate::metadata;

const COVER_STEMS: &[&str] = &["cover", "folder", "front", "album"];
const COVER_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];

/// Raw (encoded) bytes of the cover for the track at `path`, if there is one.
/// A track whose tags cannot be read still gets its folder image.
pub fn find_cover(path: &Path) -> Option<Vec<u8>> {
    if let Ok(Some(bytes)) = metadata::extract_cover(path) {
        return Some(bytes);
    }
    fs::read(folder_image(path.parent()?)?).ok()
}

/// Changes whenever [`find_cover`] might return something else. Only looks at
/// file times and sizes, so it is far quicker than reading the cover.
pub fn fingerprint(track: &Path) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    let folder_image = track.parent().and_then(folder_image);
    for file in [Some(track), folder_image.as_deref()].into_iter().flatten() {
        let info = fs::metadata(file).ok()?;
        (file, info.len(), info.modified().ok()?).hash(&mut hasher);
    }
    Some(hasher.finish())
}

/// The best-named cover image directly inside `dir` (names case-insensitive).
fn folder_image(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let stem = path.file_stem()?.to_str()?.to_lowercase();
            let extension = path.extension()?.to_str()?.to_lowercase();
            let rank = COVER_STEMS.iter().position(|name| *name == stem)?;
            COVER_EXTENSIONS
                .contains(&extension.as_str())
                .then_some((rank, path))
        })
        .min()
        .map(|(_, path)| path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TempDb;

    #[test]
    fn the_fingerprint_follows_the_track_and_the_folder_image() {
        let tmp = TempDb::new().unwrap();
        let track = tmp.dir().join("01.flac");
        assert_eq!(fingerprint(&track), None);
        fs::write(&track, b"track").unwrap();
        let bare = fingerprint(&track).unwrap();
        assert_eq!(fingerprint(&track), Some(bare));
        fs::write(tmp.dir().join("cover.jpg"), b"cover").unwrap();
        let with_image = fingerprint(&track).unwrap();
        assert_ne!(with_image, bare);
        fs::write(&track, b"retagged").unwrap();
        assert_ne!(fingerprint(&track).unwrap(), with_image);
    }

    #[test]
    fn falls_back_to_the_best_named_folder_image() {
        let tmp = TempDb::new().unwrap();
        let track = tmp.dir().join("01.flac");
        assert_eq!(find_cover(&track), None);

        fs::write(tmp.dir().join("back.jpg"), b"back").unwrap();
        assert_eq!(find_cover(&track), None);
        fs::write(tmp.dir().join("folder.png"), b"folder").unwrap();
        assert_eq!(find_cover(&track).unwrap(), b"folder");
        fs::write(tmp.dir().join("Cover.JPG"), b"cover").unwrap();
        assert_eq!(find_cover(&track).unwrap(), b"cover");
    }
}
