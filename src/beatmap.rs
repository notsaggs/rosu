//! Parser for the `.osu` format, limited to what osu!mania needs.

use std::collections::HashMap;
use std::path::Path;

pub const MODE_MANIA: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SampleSet {
    #[default]
    Auto,
    Normal,
    Soft,
    Drum,
}

impl SampleSet {
    fn from_index(i: i32) -> Self {
        match i {
            1 => Self::Normal,
            2 => Self::Soft,
            3 => Self::Drum,
            _ => Self::Auto,
        }
    }

    fn from_name(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "normal" => Self::Normal,
            "soft" => Self::Soft,
            "drum" => Self::Drum,
            _ => Self::Auto,
        }
    }

    pub fn prefix(self) -> &'static str {
        match self {
            Self::Soft => "soft",
            Self::Drum => "drum",
            _ => "normal",
        }
    }
}

/// What a note sounds like, already merged with the timing point it sits on.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct NoteSound {
    /// Bit 1 whistle, bit 2 finish, bit 3 clap.
    pub flags: u8,
    pub normal_set: SampleSet,
    pub addition_set: SampleSet,
    /// 0 = skin samples, 1 = beatmap samples without suffix, n = beatmap samples with suffix n.
    pub index: u32,
    /// 0..=100
    pub volume: u8,
    /// Keysound file that replaces everything else.
    pub file: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub column: u8,
    pub start: f64,
    /// `Some` for hold notes.
    pub end: Option<f64>,
    pub sound: NoteSound,
}

impl Note {
    pub fn end_time(&self) -> f64 {
        self.end.unwrap_or(self.start)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimingPoint {
    pub time: f64,
    /// Milliseconds per beat; only meaningful when `uninherited`.
    pub beat_length: f64,
    /// Scroll speed multiplier (1.0 on uninherited points).
    pub velocity: f64,
    pub meter: u32,
    pub uninherited: bool,
    sample_set: SampleSet,
    sample_index: u32,
    volume: u8,
}

/// A sound played by the map itself rather than by a key (storyboard `Sample` event).
#[derive(Clone, Debug, PartialEq)]
pub struct MapSample {
    pub time: f64,
    pub file: String,
    pub volume: u8,
}

#[derive(Clone, Debug, Default)]
pub struct Beatmap {
    pub mode: u8,
    pub audio_file: String,
    pub preview_time: f64,
    pub title: String,
    pub artist: String,
    pub creator: String,
    pub version: String,
    pub source: String,
    pub tags: String,
    pub set_id: i64,
    pub keys: u8,
    pub od: f64,
    pub hp: f64,
    pub background: Option<String>,
    /// Sorted by time.
    pub timing: Vec<TimingPoint>,
    /// Sorted by start time.
    pub notes: Vec<Note>,
    pub samples: Vec<MapSample>,
}

impl Beatmap {
    pub fn load(path: &Path) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::parse(&String::from_utf8_lossy(&bytes))
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "not a beatmap"))
    }

    /// Returns `None` when the text is not an `.osu` file. Malformed lines are skipped, as osu! does.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim_start_matches('\u{feff}');
        if !text.trim_start().starts_with("osu file format") {
            return None;
        }
        let mut map =
            Beatmap { od: 5.0, hp: 5.0, keys: 4, preview_time: -1.0, ..Default::default() };
        let mut default_set = SampleSet::Normal;
        let mut section = "";
        let mut objects = Vec::new();

        for raw in text.lines() {
            let line = raw.trim_end();
            if line.is_empty() || line.trim_start().starts_with("//") {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name;
                continue;
            }
            match section {
                "General" | "Metadata" | "Difficulty" => {
                    let Some((key, value)) = line.split_once(':') else { continue };
                    let value = value.trim();
                    match key.trim() {
                        "AudioFilename" => map.audio_file = value.to_string(),
                        "PreviewTime" => map.preview_time = num(value).unwrap_or(-1.0),
                        "SampleSet" => default_set = SampleSet::from_name(value),
                        "Mode" => map.mode = value.parse().unwrap_or(0),
                        "Title" => map.title = short(value),
                        "Artist" => map.artist = short(value),
                        "Creator" => map.creator = short(value),
                        "Version" => map.version = short(value),
                        "Source" => map.source = value.to_string(),
                        "Tags" => map.tags = value.to_string(),
                        "BeatmapSetID" => map.set_id = value.parse().unwrap_or(0),
                        "CircleSize" => {
                            map.keys = num(value).unwrap_or(4.0).round().clamp(1.0, 18.0) as u8
                        }
                        "OverallDifficulty" => map.od = num(value).unwrap_or(5.0).clamp(0.0, 10.0),
                        "HPDrainRate" => map.hp = num(value).unwrap_or(5.0).clamp(0.0, 10.0),
                        _ => {}
                    }
                }
                "Events" => map.parse_event(line),
                "TimingPoints" => map.timing.extend(parse_timing(line)),
                // Objects need the final key count and the timing points, so they wait.
                "HitObjects" => objects.push(line),
                _ => {}
            }
        }

        map.timing.sort_by(|a, b| a.time.total_cmp(&b.time));
        if map.mode == MODE_MANIA {
            map.notes = objects
                .iter()
                .filter_map(|line| parse_object(line, map.keys, &map.timing, default_set))
                .collect();
            map.notes.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.column.cmp(&b.column)));
            map.samples.sort_by(|a, b| a.time.total_cmp(&b.time));
        }
        Some(map)
    }

    fn parse_event(&mut self, line: &str) {
        let mut parts = line.split(',');
        match parts.next().map(str::trim) {
            Some("0") if self.background.is_none() => {
                if let Some(file) = parts.nth(1) {
                    self.background = Some(unquote(file));
                }
            }
            Some("5" | "Sample") => {
                let time = parts.next().and_then(num);
                let file = parts.nth(1).map(unquote);
                let volume = parts.next().and_then(num).unwrap_or(100.0);
                if let (Some(time), Some(file)) = (time, file) {
                    self.samples.push(MapSample {
                        time,
                        file,
                        volume: volume.clamp(0.0, 100.0) as u8,
                    });
                }
            }
            _ => {}
        }
    }

    pub fn first_note(&self) -> f64 {
        self.notes.first().map_or(0.0, |n| n.start)
    }

    pub fn last_note(&self) -> f64 {
        self.notes.iter().map(Note::end_time).fold(0.0, f64::max)
    }

    /// The beat length that covers most of the map; scroll speed is relative to it.
    pub fn common_beat_length(&self) -> f64 {
        let end = self.last_note();
        let reds: Vec<_> = self.timing.iter().filter(|t| t.uninherited).collect();
        let mut totals: Vec<(f64, f64)> = Vec::new();
        let mut places = HashMap::new();
        for (i, point) in reds.iter().enumerate() {
            // osu! counts the first point from zero so that intros are not lost.
            let from = if i == 0 { 0.0 } else { point.time };
            let to = reds.get(i + 1).map_or(end, |n| n.time);
            let length = (to.min(end) - from).max(0.0);
            let key = (point.beat_length * 1000.0).round() / 1000.0;
            let place = *places.entry(key.to_bits()).or_insert(totals.len());
            match totals.get_mut(place) {
                Some((_, total)) => *total += length,
                None => totals.push((key, length)),
            }
        }
        let mut best = (500.0, -1.0);
        for (key, total) in totals {
            if total > best.1 {
                best = (key, total);
            }
        }
        best.0
    }

    pub fn bpm(&self) -> f64 {
        60_000.0 / self.common_beat_length()
    }

    /// Start time of every measure up to the last note.
    pub fn bar_lines(&self) -> Vec<f64> {
        let end = self.last_note() + 1.0;
        let reds: Vec<_> = self.timing.iter().filter(|t| t.uninherited).collect();
        let mut bars = Vec::new();
        for (i, point) in reds.iter().enumerate() {
            let step = point.beat_length * f64::from(point.meter);
            let until = reds.get(i + 1).map_or(end, |n| n.time - 1.0).min(end);
            // Effect-only timing points can be absurdly fast; those bars are noise.
            if step < 20.0 {
                continue;
            }
            let mut time = point.time;
            while time <= until && bars.len() < 20_000 {
                bars.push(time);
                time += step;
            }
        }
        bars
    }
}

/// Titles and names end up on screen, where nobody reads more than this.
fn short(s: &str) -> String {
    s.chars().take(300).collect()
}

fn num(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches('"').replace('\\', "/")
}

fn parse_timing(line: &str) -> Option<TimingPoint> {
    let f: Vec<&str> = line.split(',').collect();
    let time = num(f.first()?)?;
    let value = num(f.get(1)?)?;
    let int = |i: usize, default: i32| f.get(i).and_then(|s| num(s)).map_or(default, |v| v as i32);
    let uninherited = f.get(6).map_or(value >= 0.0, |s| s.trim() != "0");
    Some(TimingPoint {
        time,
        beat_length: if uninherited { value.clamp(6.0, 60_000.0) } else { 0.0 },
        velocity: if !uninherited && value < 0.0 { (-100.0 / value).clamp(0.1, 10.0) } else { 1.0 },
        meter: int(2, 4).clamp(1, 64) as u32,
        uninherited,
        sample_set: SampleSet::from_index(int(3, 0)),
        sample_index: int(4, 0).max(0) as u32,
        volume: int(5, 100).clamp(0, 100) as u8,
    })
}

fn parse_object(
    line: &str,
    keys: u8,
    timing: &[TimingPoint],
    default_set: SampleSet,
) -> Option<Note> {
    let f: Vec<&str> = line.split(',').collect();
    let x = num(f.first()?)?;
    let start = num(f.get(2)?)?;
    let kind = num(f.get(3)?)? as i32;
    let flags = f.get(4).and_then(|s| num(s)).unwrap_or(0.0) as i32;
    let column = (x * f64::from(keys) / 512.0).floor().clamp(0.0, f64::from(keys - 1)) as u8;

    let hold = kind & 128 != 0;
    let mut extras = f.get(5).copied().unwrap_or("");
    let mut end = None;
    if hold {
        let (time, rest) = extras.split_once(':').unwrap_or((extras, ""));
        // A hold that ends before it starts is played as a normal note.
        end = num(time).filter(|e| *e > start);
        extras = rest;
    }

    // Timing points apply slightly early because mappers snap notes by rounding.
    let at = timing.partition_point(|t| t.time <= start + 5.0);
    let point =
        at.checked_sub(1).or(if timing.is_empty() { None } else { Some(0) }).map(|i| timing[i]);

    let mut parts = extras.splitn(5, ':');
    let mut next = || parts.next().and_then(num).unwrap_or(0.0) as i32;
    let (set, addition, index, volume) = (next(), next(), next(), next());
    let file = parts.next().map(str::trim).filter(|s| !s.is_empty()).map(unquote);

    let or = |a: SampleSet, b: SampleSet| if a == SampleSet::Auto { b } else { a };
    let point_set = or(point.map_or(SampleSet::Auto, |p| p.sample_set), default_set);
    let normal_set = or(SampleSet::from_index(set), point_set);
    Some(Note {
        column,
        start,
        end,
        sound: NoteSound {
            flags: (flags & 0b1110) as u8,
            normal_set,
            addition_set: or(SampleSet::from_index(addition), normal_set),
            index: if index > 0 { index as u32 } else { point.map_or(0, |p| p.sample_index) },
            volume: if volume > 0 {
                volume.min(100) as u8
            } else {
                point.map_or(100, |p| p.volume)
            },
            file,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: &str = "\u{feff}osu file format v14\r\n\r\n[General]\r\nAudioFilename: audio.mp3\r\nPreviewTime: 1234\r\nSampleSet: Soft\r\nMode: 3\r\n\r\n[Metadata]\r\nTitle:Re: Start\r\nArtist:Someone\r\nVersion:4K Hard\r\n\r\n[Difficulty]\r\nHPDrainRate:7\r\nCircleSize:4\r\nOverallDifficulty:8\r\n\r\n[Events]\r\n//Background\r\n0,0,\"bg, no.jpg\",0,0\r\nSample,500,0,\"kick.wav\",70\r\n\r\n[TimingPoints]\r\n0,500,4,2,1,60,1,0\r\n4000,-50,4,3,2,40,0,0\r\n8000,250,3,1,0,80,1,0\r\n\r\n[HitObjects]\r\n64,192,1000,1,0,0:0:0:0:\r\n192,192,2000,128,2,3000:1:3:5:90:key.wav\r\n448,192,5000,5,8,0:0:0:0:\r\n320,192,5000,128,0,4000:0:0:0:0:\r\nbroken line\r\n";

    #[test]
    fn reads_metadata() {
        let m = Beatmap::parse(MAP).unwrap();
        assert_eq!((m.mode, m.keys, m.od, m.hp), (3, 4, 8.0, 7.0));
        assert_eq!(m.title, "Re: Start");
        assert_eq!(m.audio_file, "audio.mp3");
        assert_eq!(m.samples, [MapSample { time: 500.0, file: "kick.wav".into(), volume: 70 }]);
    }

    #[test]
    fn reads_notes_and_holds() {
        let m = Beatmap::parse(MAP).unwrap();
        let cols: Vec<_> = m.notes.iter().map(|n| (n.column, n.start, n.end)).collect();
        assert_eq!(
            cols,
            [(0, 1000.0, None), (1, 2000.0, Some(3000.0)), (2, 5000.0, None), (3, 5000.0, None)]
        );
    }

    #[test]
    fn merges_hitsounds_with_timing_points() {
        let m = Beatmap::parse(MAP).unwrap();
        let first = &m.notes[0].sound;
        assert_eq!((first.normal_set, first.index, first.volume), (SampleSet::Soft, 1, 60));
        let hold = &m.notes[1].sound;
        assert_eq!((hold.normal_set, hold.addition_set), (SampleSet::Normal, SampleSet::Drum));
        assert_eq!((hold.index, hold.volume, hold.file.as_deref()), (5, 90, Some("key.wav")));
        assert_eq!(m.notes[3].sound.normal_set, SampleSet::Drum);
        assert_eq!(m.notes[3].sound.flags, 8);
    }

    #[test]
    fn timing_helpers() {
        let m = Beatmap::parse(MAP).unwrap();
        assert_eq!(m.common_beat_length(), 500.0);
        assert_eq!(m.bpm(), 120.0);
        assert_eq!(m.timing[1].velocity, 2.0);
        assert_eq!(m.bar_lines(), [0.0, 2000.0, 4000.0]);
    }

    #[test]
    fn rejects_other_files() {
        assert!(Beatmap::parse("hello").is_none());
        assert!(Beatmap::parse("osu file format v14").unwrap().notes.is_empty());
    }
}
