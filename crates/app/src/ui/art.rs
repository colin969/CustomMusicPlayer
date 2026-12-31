//! In-memory cover cache. Covers load in the background when first drawn and
//! are scaled to the exact pixel size they are shown at: the GPU only filters
//! linearly, which would alias large covers.
//!
//! Originals are often 3000 pixels wide and 10 MB, so a small copy of each is
//! kept in the cache folder. Originals are only ever read.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use gpui::{Context, RenderImage};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, Frame, ImageFormat};

use super::SIDEBAR_WIDTH;
use super::track_area::ArtSource;

const MAX_IN_FLIGHT: usize = 4;
/// Requests kept waiting. Fast scrolling drops the oldest, long off screen.
const MAX_WAITING: usize = 48;
/// Covers kept (about 360 KB each at 2x scale).
const MAX_COVERS: usize = 256;

/// Size of the copies on disk: the largest preview, the sidebar panel, at 2x
/// scale. Requests for more get a larger copy of their own.
const COPY_PIXELS: u32 = 2 * SIDEBAR_WIDTH as u32;
const COPY_QUALITY: u8 = 88;
/// Oldest copies beyond this are deleted at startup.
const MAX_FOLDER_BYTES: u64 = 256 * 1024 * 1024;

/// Album id and target size in device pixels.
type Key = (i64, u32);

enum Slot {
    Loading,
    Missing,
    Ready { image: Arc<RenderImage>, used: u64 },
}

#[derive(Default)]
pub struct ArtCache {
    /// Folder for the small copies. `None` keeps none.
    folder: Option<Arc<Path>>,
    slots: HashMap<Key, Slot>,
    waiting: Vec<(Key, ArtSource)>,
    in_flight: usize,
    clock: u64,
    /// Bumped by `clear` so results of older loads are ignored.
    generation: u64,
}

impl ArtCache {
    pub fn new(folder: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        if let Some(folder) = folder.clone() {
            cx.background_executor()
                .spawn(async move { prune(&folder, MAX_FOLDER_BYTES) })
                .detach();
        }
        Self {
            folder: folder.map(Arc::from),
            ..Default::default()
        }
    }

    /// The cover scaled to fit a `pixels` square, or `None` while it loads or
    /// if there is none. Observers are notified when a cover arrives.
    pub(super) fn get(
        &mut self,
        source: &ArtSource,
        pixels: u32,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        self.clock += 1;
        let key = (source.album_id, pixels);
        match self.slots.get_mut(&key) {
            Some(Slot::Ready { image, used }) => {
                *used = self.clock;
                return Some(image.clone());
            }
            Some(_) => return None,
            None => {}
        }
        self.slots.insert(key, Slot::Loading);
        self.waiting.push((key, source.clone()));
        if self.waiting.len() > MAX_WAITING {
            let (dropped, _) = self.waiting.remove(0);
            self.slots.remove(&dropped);
        }
        self.load_waiting(cx);
        None
    }

    /// Forgets every cover, e.g. after files changed on disk.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        for slot in std::mem::take(&mut self.slots).into_values() {
            if let Slot::Ready { image, .. } = slot {
                cx.drop_image(image, None);
            }
        }
        self.waiting.clear();
        self.generation += 1;
        cx.notify();
    }

    fn load_waiting(&mut self, cx: &mut Context<Self>) {
        while self.in_flight < MAX_IN_FLIGHT {
            // Newest first: that is what is on screen now.
            let Some((key, source)) = self.waiting.pop() else {
                return;
            };
            self.in_flight += 1;
            let generation = self.generation;
            let folder = self.folder.clone();
            let load = cx.background_executor().spawn(async move {
                let track = Path::new(source.track_path.as_ref());
                load(track, key.1, folder.as_deref())
            });
            cx.spawn(async move |this, cx| {
                let image = load.await;
                this.update(cx, |this, cx| {
                    this.in_flight -= 1;
                    if this.generation == generation {
                        this.store(key, image, cx);
                    }
                    this.load_waiting(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    fn store(&mut self, key: Key, image: Option<RenderImage>, cx: &mut Context<Self>) {
        let slot = match image {
            Some(image) => Slot::Ready {
                image: Arc::new(image),
                used: self.clock,
            },
            None => Slot::Missing,
        };
        self.slots.insert(key, slot);
        self.evict(cx);
        cx.notify();
    }

    fn evict(&mut self, cx: &mut Context<Self>) {
        let mut ready: Vec<(u64, Key)> = self
            .slots
            .iter()
            .filter_map(|(key, slot)| match slot {
                Slot::Ready { used, .. } => Some((*used, *key)),
                _ => None,
            })
            .collect();
        if ready.len() <= MAX_COVERS {
            return;
        }
        ready.sort_unstable();
        // Drop a batch, so this does not run again for every new cover.
        for (_, key) in &ready[..MAX_COVERS / 4] {
            if let Some(Slot::Ready { image, .. }) = self.slots.remove(key) {
                cx.drop_image(image, None);
            }
        }
    }
}

fn load(track: &Path, pixels: u32, folder: Option<&Path>) -> Option<RenderImage> {
    let bytes = match folder {
        Some(folder) => small_copy(track, pixels.max(COPY_PIXELS), folder)?,
        None => core::art::find_cover(track)?,
    };
    decode(&bytes, pixels)
}

fn copy_path(folder: &Path, fingerprint: u64, pixels: u32) -> PathBuf {
    folder.join(format!("{fingerprint:016x}-{pixels}"))
}

/// File with a small copy of the track's cover, for other programs.
pub fn cover_file(track: &Path, folder: &Path) -> Option<PathBuf> {
    small_copy(track, COPY_PIXELS, folder)?;
    let file = copy_path(folder, core::art::fingerprint(track)?, COPY_PIXELS);
    file.exists().then_some(file)
}

/// The track's cover, at most `pixels` wide and high, from the cache folder.
/// Makes the copy first if there is none, or if the original changed.
fn small_copy(track: &Path, pixels: u32, folder: &Path) -> Option<Vec<u8>> {
    let Some(fingerprint) = core::art::fingerprint(track) else {
        return core::art::find_cover(track);
    };
    let file = copy_path(folder, fingerprint, pixels);
    // The table and the panel often want the same cover at once: the second
    // waits for the copy instead of decoding the original as well.
    static BUSY: [Mutex<()>; 16] = [const { Mutex::new(()) }; 16];
    let _busy = BUSY[(fingerprint % 16) as usize]
        .lock()
        .unwrap_or_else(PoisonError::into_inner);

    if let Ok(copy) = std::fs::read(&file) {
        return Some(copy);
    }
    let original = core::art::find_cover(track)?;
    let copy = shrink(&original, pixels)?.unwrap_or(original);
    // Without a copy on disk (e.g. it is full) covers still show, only slower.
    let partial = folder.join(format!(
        "{fingerprint:016x}-{pixels}.{}",
        std::process::id()
    ));
    let saved = std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&partial, &copy))
        .and_then(|()| std::fs::rename(&partial, &file));
    if let Err(err) = saved {
        eprintln!("could not save a small cover: {err}");
        let _ = std::fs::remove_file(&partial);
    }
    Some(copy)
}

/// Encodes a smaller version, or returns `Some(None)` if the image already
/// fits. `None` if it cannot be decoded.
fn shrink(original: &[u8], pixels: u32) -> Option<Option<Vec<u8>>> {
    let cover = image::load_from_memory(original).ok()?;
    if cover.width().max(cover.height()) <= pixels {
        return Some(None);
    }
    let cover = cover.resize(pixels, pixels, FilterType::CatmullRom);
    let mut copy = Vec::new();
    let see_through =
        cover.color().has_alpha() && cover.to_rgba8().pixels().any(|pixel| pixel.0[3] < 255);
    if see_through {
        // JPEG has no transparency.
        cover
            .write_to(&mut Cursor::new(&mut copy), ImageFormat::Png)
            .ok()?;
    } else {
        DynamicImage::ImageRgb8(cover.into_rgb8())
            .write_with_encoder(JpegEncoder::new_with_quality(&mut copy, COPY_QUALITY))
            .ok()?;
    }
    Some(Some(copy))
}

/// Deletes the oldest files in the cache folder until `limit` bytes are left.
fn prune(folder: &Path, limit: u64) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let info = entry.metadata().ok().filter(|info| info.is_file())?;
            Some((info.modified().ok()?, info.len(), entry.path()))
        })
        .collect();
    files.sort_unstable();
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    for (_, size, path) in files {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

/// Decodes an image and scales it down to fit a `pixels` square.
pub(super) fn decode(bytes: &[u8], pixels: u32) -> Option<RenderImage> {
    let cover = image::load_from_memory(bytes).ok()?;
    let cover = if cover.width().max(cover.height()) > pixels {
        cover.resize(pixels, pixels, FilterType::CatmullRom)
    } else {
        cover
    };
    let mut pixels = cover.into_rgba8();
    // GPUI wants BGRA.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(RenderImage::new(vec![Frame::new(pixels)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::db::TempDb;
    use std::fs;

    fn picture(color: [u8; 4], side: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(side, side, color.into()))
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    #[test]
    fn large_covers_get_a_small_copy_and_the_original_stays() {
        let tmp = TempDb::new().unwrap();
        let (music, folder) = (tmp.dir().join("music"), tmp.dir().join("covers"));
        fs::create_dir(&music).unwrap();
        let track = music.join("1.flac");
        fs::write(&track, b"").unwrap();
        let original = picture([200, 0, 0, 255], 1500);
        fs::write(music.join("cover.png"), &original).unwrap();

        let copy = small_copy(&track, 100, &folder).unwrap();
        let decoded = image::load_from_memory(&copy).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (100, 100));
        assert_eq!(image::guess_format(&copy).unwrap(), ImageFormat::Jpeg);
        assert_eq!(fs::read(music.join("cover.png")).unwrap(), original);
        assert_eq!(fs::read_dir(&music).unwrap().count(), 2);

        // The copy is what is read from now on.
        let saved = fs::read_dir(&folder).unwrap().next().unwrap().unwrap();
        fs::write(saved.path(), b"copy").unwrap();
        assert_eq!(small_copy(&track, 100, &folder).unwrap(), b"copy");
        // A changed cover gets a new one.
        fs::write(music.join("cover.png"), picture([0, 200, 0, 255], 1200)).unwrap();
        assert_ne!(small_copy(&track, 100, &folder).unwrap(), b"copy");
    }

    #[test]
    fn small_and_see_through_covers_keep_their_look() {
        assert_eq!(shrink(&picture([1, 2, 3, 255], 50), 100), Some(None));
        let copy = shrink(&picture([1, 2, 3, 128], 300), 100).unwrap().unwrap();
        let decoded = image::load_from_memory(&copy).unwrap().into_rgba8();
        assert_eq!(decoded.get_pixel(5, 5).0[3], 128);
        assert_eq!(shrink(b"not an image", 100), None);
    }

    #[test]
    fn pruning_keeps_the_folder_within_its_limit() {
        let tmp = TempDb::new().unwrap();
        let folder = tmp.dir().join("covers");
        fs::create_dir(&folder).unwrap();
        for name in ["a", "b", "c"] {
            fs::write(folder.join(name), [0; 10]).unwrap();
        }
        prune(&folder, 20);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
    }
}
