//! Slow work done away from the render thread. Every job answers with a [`Message`] and wakes the
//! window so that the answer is handled right away.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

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
    Scan(ScanEvent),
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

    pub fn scan(&self, roots: Vec<PathBuf>, cache: Cache) {
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let (events, received) = channel();
            std::thread::scope(|scope| {
                scope.spawn(move || library::scan(&roots, cache, &events));
                for event in received {
                    let _ = sender.send(Message::Scan(event));
                    window::wake();
                }
            });
        });
    }
}

fn read_cover(path: &Path, size: CoverSize) -> Option<Pixels> {
    let image = image::load_from_memory(&std::fs::read(path).ok()?).ok()?;
    let filter = image::imageops::FilterType::Triangle;
    let image = match size {
        CoverSize::Thumbnail => image.resize_to_fill(COVER_SIZE, COVER_SIZE, filter),
        CoverSize::Full if image.width() > FULL_WIDTH => {
            image.resize(FULL_WIDTH, FULL_WIDTH, filter)
        }
        CoverSize::Full => image,
    };
    let image = image.into_rgba8();
    let (width, height) = image.dimensions();
    let palette = Palette::from_pixels(image.as_raw());
    Some(Pixels { width, height, rgba: image.into_raw(), palette })
}
