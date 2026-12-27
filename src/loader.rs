//! Slow work done away from the render thread. Every job answers with a [`Message`] and wakes the
//! window so that the answer is handled right away.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use image::DynamicImage;

use crate::audio::Pcm;
use crate::library::{self, Cache, ScanEvent};
use crate::palette::Palette;
use crate::play::Prepared;
use crate::skin::RawSkin;
use crate::window;

pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub palette: Palette,
}

/// Which version of a background image is needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CoverSize {
    /// Square, for lists.
    Thumbnail,
    /// The whole picture, for the selected song.
    Full,
}

pub enum Message {
    /// Which scan it is about, and what happened.
    Scan(u64, ScanEvent),
    /// `None` when the image is missing or unreadable.
    Cover(PathBuf, CoverSize, Option<Pixels>),
    /// Too many covers were requested; this one can be asked for again.
    CoverDropped(PathBuf, CoverSize),
    Preview {
        path: PathBuf,
        audio: Option<Arc<Pcm>>,
    },
    Skin {
        name: String,
        keys: usize,
        skin: Box<RawSkin>,
    },
    Map {
        request: u64,
        result: Result<Box<Prepared>, String>,
    },
    Folder(PathBuf),
    Imported(Result<String, String>),
}

struct CoverQueue {
    pending: Mutex<Vec<(PathBuf, CoverSize)>>,
    changed: Condvar,
}

pub struct Loader {
    sender: Sender<Message>,
    pub messages: Receiver<Message>,
    covers: Arc<CoverQueue>,
}

/// Covers are small on screen; this leaves room for high-DPI displays.
const COVER_SIZE: u32 = 256;
const FULL_WIDTH: u32 = 1280;
const MAX_PENDING_COVERS: usize = 40;

impl Default for Loader {
    fn default() -> Self {
        let (sender, messages) = channel();
        let covers =
            Arc::new(CoverQueue { pending: Mutex::new(Vec::new()), changed: Condvar::new() });
        for _ in 0..2 {
            let (queue, sender) = (covers.clone(), sender.clone());
            std::thread::spawn(move || {
                loop {
                    let mut pending = queue.pending.lock().unwrap();
                    // Newest first: what was just scrolled into view matters most.
                    let (path, size) = loop {
                        match pending.pop() {
                            Some(next) => break next,
                            None => pending = queue.changed.wait(pending).unwrap(),
                        }
                    };
                    drop(pending);
                    let pixels = read_cover(&path, size);
                    if sender.send(Message::Cover(path, size, pixels)).is_err() {
                        return;
                    }
                    window::wake();
                }
            });
        }
        Self { sender, messages, covers }
    }
}

impl Loader {
    pub fn spawn(&self, job: impl FnOnce() -> Option<Message> + Send + 'static) {
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            if let Some(message) = job() {
                let _ = sender.send(message);
                window::wake();
            }
        });
    }

    pub fn cover(&self, path: PathBuf, size: CoverSize) {
        let mut pending = self.covers.pending.lock().unwrap();
        pending.push((path, size));
        if pending.len() > MAX_PENDING_COVERS {
            let (path, size) = pending.remove(0);
            let _ = self.sender.send(Message::CoverDropped(path, size));
        }
        self.covers.changed.notify_one();
    }

    /// `cache` is read in the background too, since it can be large.
    pub fn scan(
        &self,
        id: u64,
        roots: Vec<PathBuf>,
        cache: impl FnOnce() -> Cache + Send + 'static,
    ) {
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let (events, received) = channel();
            std::thread::scope(|scope| {
                scope.spawn(move || library::scan(&roots, cache(), &events));
                for event in received {
                    let _ = sender.send(Message::Scan(id, event));
                    window::wake();
                }
            });
        });
    }
}

/// Decodes an image file. A small file can claim to be a picture of any size, so what it may ask
/// for has a limit.
pub fn read_image(path: &Path) -> Option<DynamicImage> {
    let bytes = library::read_limited(path, 64 << 20).ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 << 20);
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    reader.limits(limits);
    reader.decode().ok()
}

fn read_cover(path: &Path, size: CoverSize) -> Option<Pixels> {
    let image = read_image(path)?;
    let filter = image::imageops::FilterType::Triangle;
    let (w, h) = (image.width(), image.height());
    let image = match size {
        // Cut first: the other way round, a very long picture would become a gigantic one.
        CoverSize::Thumbnail => {
            let side = w.min(h);
            let square = image.crop_imm((w - side) / 2, (h - side) / 2, side, side);
            square.resize_exact(COVER_SIZE, COVER_SIZE, filter)
        }
        CoverSize::Full if w.max(h) > FULL_WIDTH => image.resize(FULL_WIDTH, FULL_WIDTH, filter),
        CoverSize::Full => image,
    };
    let image = image.into_rgba8();
    let (width, height) = image.dimensions();
    let palette = Palette::from_pixels(image.as_raw());
    Some(Pixels { width, height, rgba: image.into_raw(), palette })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_of_any_shape_stay_small() {
        let file = std::env::temp_dir().join(format!("rosu-cover-{}.png", std::process::id()));
        for (w, h) in [(1, 16_000), (16_000, 1), (1920, 1080), (40, 30)] {
            image::RgbImage::from_pixel(w, h, image::Rgb([200, 40, 90])).save(&file).unwrap();
            let small = read_cover(&file, CoverSize::Thumbnail).unwrap();
            assert_eq!((small.width, small.height), (COVER_SIZE, COVER_SIZE));
            assert_eq!(small.rgba[..4], [200, 40, 90, 255]);
            let full = read_cover(&file, CoverSize::Full).unwrap();
            assert!(full.width.max(full.height) <= FULL_WIDTH, "{w}x{h}");
        }
        std::fs::remove_file(&file).unwrap();
    }
}
