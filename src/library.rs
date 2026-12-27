//! Finds beatmaps and skins on disk and imports `.osz` / `.osk` packages.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::beatmap::{Beatmap, MODE_MANIA};

/// What the song list needs to know about one difficulty.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub path: PathBuf,
    pub hash: String,
    pub title: String,
    pub artist: String,
    pub creator: String,
    pub version: String,
    pub audio_file: String,
    pub background: Option<String>,
    pub preview_time: f64,
    pub keys: u8,
    pub stars: f32,
    pub bpm: f32,
    pub length_ms: f64,
    pub notes: u32,
    /// Notes along the map, relative to its busiest moment (0..=255).
    pub density: Vec<u8>,
    /// Lower-case text that the search box matches against.
    pub search: String,
}

impl Entry {
    pub fn folder(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new(""))
    }

    pub fn background_path(&self) -> Option<PathBuf> {
        self.background.as_ref().map(|b| self.folder().join(b))
    }

    /// `None` for maps of other modes and files that are not playable.
    fn read(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        let map = Beatmap::parse(&String::from_utf8_lossy(&bytes))?;
        if map.mode != MODE_MANIA || map.notes.is_empty() {
            return None;
        }
        let search = [&map.title, &map.artist, &map.creator, &map.version, &map.source, &map.tags]
            .map(|s| s.to_lowercase())
            .join(" ");
        Some(Self {
            path: path.to_path_buf(),
            hash: format!("{:x}", md5::compute(&bytes)),
            stars: stars(&bytes),
            bpm: map.bpm() as f32,
            length_ms: map.last_note() - map.first_note(),
            notes: map.notes.len() as u32,
            density: density(&map),
            title: map.title,
            artist: map.artist,
            creator: map.creator,
            version: map.version,
            audio_file: map.audio_file,
            background: map.background,
            preview_time: map.preview_time,
            keys: map.keys,
            search,
        })
    }
}

/// Points in a density curve.
const DENSITY_POINTS: usize = 72;

fn density(map: &Beatmap) -> Vec<u8> {
    let first = map.notes.iter().map(|n| n.start).fold(f64::MAX, f64::min);
    let last = map.notes.iter().map(|n| n.start).fold(f64::MIN, f64::max);
    let mut counts = [0u32; DENSITY_POINTS];
    for note in &map.notes {
        let part = (note.start - first) / (last - first).max(1.0);
        counts[((part * DENSITY_POINTS as f64) as usize).min(DENSITY_POINTS - 1)] += 1;
    }
    let most = counts.into_iter().max().unwrap_or(0).max(1);
    counts.map(|c| (c * 255 / most) as u8).to_vec()
}

fn stars(bytes: &[u8]) -> f32 {
    rosu_pp::Beatmap::from_bytes(bytes)
        .ok()
        .and_then(|m| rosu_pp::Difficulty::new().checked_calculate(&m).ok())
        .map_or(0.0, |d| d.stars() as f32)
}

/// Remembers the result for every `.osu` file, including the ones that are not mania, so that
/// only new or changed files are read on the next start.
#[derive(Default, Serialize, Deserialize)]
pub struct Cache {
    version: u32,
    files: HashMap<PathBuf, (u64, Option<Entry>)>,
}

const CACHE_VERSION: u32 = 2;

pub enum ScanEvent {
    Progress { done: usize, total: usize },
    Done { entries: Vec<Entry>, cache: Cache },
}

/// Scans the folders using all but two cores, reporting progress along the way.
pub fn scan(roots: &[PathBuf], cache: Cache, events: &Sender<ScanEvent>) {
    let mut files = Vec::new();
    for root in roots {
        for set in subfolders(root) {
            let Ok(items) = std::fs::read_dir(set) else { continue };
            for item in items.flatten() {
                let path = item.path();
                if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("osu")) {
                    // Size and time together catch every edit osu! itself makes.
                    let stamp = item.metadata().map_or(0, |m| {
                        let time =
                            m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                        time.map_or(0, |t| t.as_millis() as u64).wrapping_mul(31) ^ m.len()
                    });
                    files.push((path, stamp));
                }
            }
        }
    }

    let known = if cache.version == CACHE_VERSION { cache.files } else { HashMap::new() };
    let (next, total) = (AtomicUsize::new(0), files.len());
    let threads =
        std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(2)).max(1);
    let mut results = HashMap::with_capacity(total);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut found = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some((path, stamp)) = files.get(i) else { return found };
                        let entry = match known.get(path) {
                            Some((old, entry)) if old == stamp => entry.clone(),
                            _ => Entry::read(path),
                        };
                        found.push((path.clone(), (*stamp, entry)));
                        if i % 50 == 0 {
                            let _ = events.send(ScanEvent::Progress { done: i, total });
                        }
                    }
                })
            })
            .collect();
        for worker in workers {
            results.extend(worker.join().unwrap_or_default());
        }
    });

    let entries = results.values().filter_map(|(_, e)| e.clone()).collect();
    let cache = Cache { version: CACHE_VERSION, files: results };
    let _ = events.send(ScanEvent::Done { entries, cache });
}

pub fn subfolders(root: &Path) -> Vec<PathBuf> {
    let Ok(items) = std::fs::read_dir(root) else { return Vec::new() };
    let mut folders: Vec<_> =
        items.flatten().map(|i| i.path()).filter(|p| p.is_dir() && !hidden(p)).collect();
    folders.sort_by_key(|p| p.file_name().map(|n| n.to_ascii_lowercase()));
    folders
}

/// Dot folders are half-finished imports.
fn hidden(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))
}

pub enum Package {
    Songs,
    Skin,
}

/// Unpacks a dropped `.osz` or `.osk` into its own folder below the matching root.
pub fn import(file: &Path, songs: &Path, skins: &Path) -> io::Result<(Package, PathBuf)> {
    let extension = file.extension().map(|e| e.to_ascii_lowercase());
    let (kind, root) = match extension.as_ref().and_then(|e| e.to_str()) {
        Some("osz") => (Package::Songs, songs),
        Some("osk") => (Package::Skin, skins),
        _ => return Err(io::Error::other("Only .osz and .osk files can be imported")),
    };
    let name = file.file_stem().ok_or_else(|| io::Error::other("The file has no name"))?;
    let target = root.join(name);
    if target.exists() {
        return Err(io::Error::other("Already imported"));
    }
    // Unpack beside the destination, then rename: a broken package leaves nothing behind.
    let partial = root.join(".importing");
    let _ = std::fs::remove_dir_all(&partial);
    let result = unpack(file, &partial).and_then(|()| std::fs::rename(&partial, &target));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&partial);
    }
    result.map(|()| (kind, target))
}

fn unpack(file: &Path, target: &Path) -> io::Result<()> {
    /// Far above any real package; stops zip bombs from filling the disk.
    const MAX_BYTES: u64 = 2 << 30;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(std::fs::File::open(file)?))
        .map_err(io::Error::other)?;
    std::fs::create_dir_all(target)?;
    let mut left = MAX_BYTES;
    for i in 0..archive.len() {
        let mut item = archive.by_index(i).map_err(io::Error::other)?;
        // `None` for names that would escape the folder, such as `../x`.
        let Some(name) = item.enclosed_name() else { continue };
        let path = target.join(name);
        if item.is_dir() {
            std::fs::create_dir_all(path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = std::fs::File::create(path)?;
        left -= io::copy(&mut io::Read::take(&mut item, left), &mut out)?;
        if left == 0 {
            return Err(io::Error::other("The package is too large"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn imports_packages_safely() {
        let root = std::env::temp_dir().join(format!("rosu-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let package = root.join("1 A - B.osz");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&package).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for name in ["map.osu", "sub/a.wav", "../escape.txt"] {
            zip.start_file(name, options).unwrap();
            zip.write_all(b"data").unwrap();
        }
        zip.finish().unwrap();

        let (songs, skins) = (root.join("Songs"), root.join("Skins"));
        let (_, folder) = import(&package, &songs, &skins).unwrap();
        assert_eq!(std::fs::read(folder.join("map.osu")).unwrap(), b"data");
        assert!(folder.join("sub/a.wav").is_file());
        assert!(!songs.join("escape.txt").exists() && !root.join("escape.txt").exists());
        assert!(import(&package, &songs, &skins).is_err(), "second import must not overwrite");
        assert!(import(&root.join("x.exe"), &songs, &skins).is_err());
        assert!(!songs.join(".importing").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
