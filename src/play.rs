//! One attempt at a map: ties the rules, the song clock and the hit sounds together.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::audio::{Audio, Pcm, builtin_hit};
use crate::beatmap::{Beatmap, NoteSound, SampleSet};
use crate::game::{Event, Game, NoteState};
use crate::gfx::Rect;
use crate::library::{Entry, inside};
use crate::mods::Mods;
use crate::palette::Palette;
use crate::playfield::{ColumnTimes, Cover, Track, View};
use crate::score::Judgement;
use crate::scroll::visible_ms;
use crate::skin::FileIndex;
use crate::stretch::stretch;

/// Everything a map needs in memory before it can be played.
pub struct Prepared {
    pub map: Beatmap,
    /// The song at the speed it is played.
    audio: Arc<Pcm>,
    pub mods: Mods,
    pub map_sounds: bool,
    sounds: Sounds,
}

struct Sounds {
    /// Samples and volumes for every note.
    notes: Vec<Vec<(Arc<Pcm>, f32)>>,
    /// Sounds the map plays by itself, by time.
    automatic: Vec<(f64, Arc<Pcm>, f32)>,
    combo_break: Option<Arc<Pcm>>,
}

impl Prepared {
    /// `decoded` is the song's audio, when the caller has it already.
    pub fn load(
        entry: &Entry,
        skin_folder: Option<&Path>,
        decoded: Option<Arc<Pcm>>,
        mods: Mods,
        map_sounds: bool,
    ) -> Result<Self, String> {
        let mut map =
            Beatmap::load(&entry.path).map_err(|e| format!("Could not read the map: {e}"))?;
        if map.notes.is_empty() {
            return Err("This map has no notes".into());
        }
        let audio = match decoded {
            Some(audio) => audio,
            None => inside(entry.folder(), &map.audio_file)
                .ok_or("its audio is outside the map's folder".to_string())
                .and_then(|path| Pcm::decode(&path))
                .map(Arc::new)
                .map_err(|e| format!("Could not play the song: {e}"))?,
        };
        let audio = match mods.speed {
            100 => audio,
            _ => Arc::new(stretch(&audio, mods.rate())),
        };
        let seed = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        if let Some(columns) = mods.columns(map.keys, seed) {
            for note in &mut map.notes {
                note.column = columns[usize::from(note.column)];
            }
        }
        let sounds = Sounds::load(&map, entry.folder(), skin_folder, map_sounds);
        Ok(Self { map, audio, mods, map_sounds, sounds })
    }
}

impl Sounds {
    /// Without `map_sounds` every note plays the skin's plain hit. Sounds that the map plays by
    /// itself always stay, since they are part of the song.
    fn load(map: &Beatmap, folder: &Path, skin_folder: Option<&Path>, map_sounds: bool) -> Self {
        let map_files = FileIndex::new(folder);
        let skin_files = skin_folder.map(FileIndex::new);
        let mut cache: HashMap<String, Option<Arc<Pcm>>> = HashMap::new();
        // Real maps stay far below this, even those that play every note of a piano.
        let mut frames_left: usize = 200_000_000;
        let mut open = |source: &str, files: &FileIndex, name: &str| -> Option<Arc<Pcm>> {
            let key = format!("{source}:{name}");
            cache
                .entry(key)
                .or_insert_with(|| {
                    // Silent samples are often empty files; those count as "no sound", not as
                    // a missing file, so they decode to a single silent frame.
                    let path = files.sound(name)?;
                    let silence = || Pcm { rate: 48_000, frames: vec![[0; 2]] };
                    let pcm = Pcm::decode(path).ok().filter(|p| p.frames.len() <= frames_left);
                    let pcm = pcm.unwrap_or_else(silence);
                    frames_left = frames_left.saturating_sub(pcm.frames.len());
                    Some(Arc::new(pcm))
                })
                .clone()
        };
        let plain_hit = Arc::new(builtin_hit());

        let mut sample = |set: SampleSet, hit: &str, index: u32| -> Option<Arc<Pcm>> {
            let name = format!("{}-{hit}", set.prefix());
            let suffix = if index > 1 { index.to_string() } else { String::new() };
            let own = (map_sounds && index > 0)
                .then(|| open("map", &map_files, &format!("{name}{suffix}")))
                .flatten();
            own.or_else(|| open("skin", skin_files.as_ref()?, &name))
        };
        let mut for_note = |sound: &NoteSound| -> Vec<(Arc<Pcm>, f32)> {
            let volume = f32::from(sound.volume) / 100.0;
            // Mania plays the plain hit only when no other sound is asked for.
            let mut out = Vec::new();
            for (bit, hit) in [(2, "hitwhistle"), (4, "hitfinish"), (8, "hitclap")] {
                if map_sounds && sound.flags & bit != 0 {
                    out.extend(sample(sound.addition_set, hit, sound.index));
                }
            }
            if out.is_empty() {
                let hit = sample(sound.normal_set, "hitnormal", sound.index)
                    .or_else(|| sample(SampleSet::Normal, "hitnormal", 0));
                out.push(hit.unwrap_or_else(|| plain_hit.clone()));
            }
            out.into_iter().map(|pcm| (pcm, volume)).collect()
        };

        // Keysounds name a file directly. A missing one is silent, as in osu!.
        let stem = |file: &str| file.rsplit_once('.').map_or(file, |(stem, _)| stem).to_lowercase();
        let plain: Vec<_> = map
            .notes
            .iter()
            .map(|n| match &n.sound.file {
                Some(_) if map_sounds => Vec::new(),
                _ => for_note(&n.sound),
            })
            .collect();
        let notes = map
            .notes
            .iter()
            .zip(plain)
            .map(|(note, plain)| match &note.sound.file {
                Some(file) if map_sounds => open("map", &map_files, &stem(file))
                    .map(|pcm| (pcm, f32::from(note.sound.volume) / 100.0))
                    .into_iter()
                    .collect(),
                _ => plain,
            })
            .collect();
        let automatic = map
            .samples
            .iter()
            .filter_map(|s| {
                let pcm = open("map", &map_files, &stem(&s.file))?;
                Some((s.time, pcm, f32::from(s.volume) / 100.0))
            })
            .collect();
        let combo_break = skin_files.as_ref().and_then(|files| open("skin", files, "combobreak"));
        Self { notes, automatic, combo_break }
    }
}

/// Follows the audio device's position without its small jitters.
#[derive(Default)]
struct SongClock {
    base: Option<(Instant, f64)>,
}

impl SongClock {
    fn at(&self, now: Instant) -> Option<f64> {
        let (instant, position) = self.base?;
        let ahead = now.saturating_duration_since(instant).as_secs_f64();
        let behind = instant.saturating_duration_since(now).as_secs_f64();
        Some(position + (ahead - behind) * 1000.0)
    }

    fn follow(&mut self, now: Instant, heard: f64) {
        self.base = Some(match self.at(now) {
            // Normal case: drift gently towards the device.
            Some(estimate) if (heard - estimate).abs() < 25.0 => {
                (now, estimate + (heard - estimate) * 0.05)
            }
            // Start, seek or an audio dropout: jump.
            _ => (now, heard),
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Paused,
    Failed,
    Finished,
}

pub struct Options {
    pub offset: f64,
    pub autoplay: bool,
    pub no_fail: bool,
}

pub struct Play {
    pub entry: Entry,
    pub prepared: Prepared,
    pub game: Game,
    pub state: State,
    pub options: Options,
    track: Track,
    columns: Vec<ColumnTimes>,
    judgement: Option<(Judgement, f64)>,
    combo_changed: f64,
    combo_break: Option<(u32, f64)>,
    clock: SongClock,
    audio_id: u64,
    /// Audio position shown while it is not running.
    resting: f64,
    next_sample: usize,
    epoch: Instant,
}

/// Beatmaps are timed against osu!'s own audio clock, which runs ahead of the sound itself.
/// Measured with `examples/audio_offset.rs`: across 148 songs, drum hits land 26 to 27 ms after
/// their notes. (osu!lazer needs a similar built-in correction on Windows.)
const FORMAT_OFFSET: f64 = -26.0;

/// Silence before the first note when a map starts right away.
const LEAD_IN: f64 = 1800.0;
/// How far the song jumps back after a pause.
const REWIND: f64 = 1200.0;

impl Play {
    pub fn start(entry: Entry, prepared: Prepared, options: Options, audio: &mut Audio) -> Self {
        let map = &prepared.map;
        let mods = prepared.mods;
        let from = (map.first_note() / mods.rate() - LEAD_IN).min(-600.0);
        let mut play = Self {
            game: Game::new(map, mods),
            track: Track::new(map),
            columns: vec![ColumnTimes::default(); usize::from(map.keys)],
            entry,
            prepared,
            state: State::Running,
            options,
            judgement: None,
            combo_changed: -1e9,
            combo_break: None,
            clock: SongClock::default(),
            audio_id: 0,
            resting: from,
            next_sample: 0,
            epoch: Instant::now(),
        };
        play.seek(from, 5.0, audio);
        play
    }

    /// Starts over, right before the first note: the intro was heard already.
    pub fn restart(self, audio: &mut Audio) -> Self {
        let mut play = Self::start(self.entry, self.prepared, self.options, audio);
        let first = play.first_note() - LEAD_IN;
        if first > play.resting {
            play.seek(first, 150.0, audio);
        }
        play
    }

    fn rate(&self) -> f64 {
        self.prepared.mods.rate()
    }

    /// Position of the first note in the audio, which mods may have made longer or shorter.
    fn first_note(&self) -> f64 {
        self.prepared.map.first_note() / self.rate()
    }

    fn seek(&mut self, to: f64, fade_ms: f32, audio: &mut Audio) {
        self.resting = to;
        self.clock = SongClock::default();
        self.audio_id = audio.play(self.prepared.audio.clone(), to, fade_ms);
    }

    /// Song time in milliseconds, including the player's offset.
    pub fn time(&self, now: Instant) -> f64 {
        (self.position(now) + FORMAT_OFFSET + self.options.offset) * self.rate()
    }

    /// Position in the audio, in real milliseconds.
    fn position(&self, now: Instant) -> f64 {
        match self.state {
            State::Running | State::Finished => self.clock.at(now).unwrap_or(self.resting),
            _ => self.resting,
        }
    }

    fn animation_clock(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.epoch).as_secs_f64() * 1000.0
    }

    pub fn key(&mut self, column: usize, down: bool, at: Instant, audio: &Audio) {
        // Releases always count, or a key held while pausing would stay down forever.
        if self.options.autoplay || (down && self.state != State::Running) {
            return;
        }
        let time = self.time(at);
        if down {
            self.game.press(column, time);
        } else {
            self.game.release(column, time);
            self.columns[column].released = self.animation_clock(at);
        }
        self.handle_events(at, audio);
    }

    pub fn update(&mut self, now: Instant, audio: &Audio) {
        if self.state != State::Running {
            return;
        }
        if let Some(heard) = audio.position(self.audio_id, now) {
            self.clock.follow(now, heard);
        }
        let time = self.time(now);
        if self.options.autoplay {
            let before = self.game.keys_down.clone();
            self.game.autoplay(time);
            let clock = self.animation_clock(now);
            for (column, was_down) in before.into_iter().enumerate() {
                if was_down && !self.game.keys_down[column] {
                    self.columns[column].released = clock;
                }
            }
        }
        self.game.advance(time);
        self.handle_events(now, audio);

        let automatic = &self.prepared.sounds.automatic;
        while let Some((at, pcm, volume)) = automatic.get(self.next_sample) {
            if *at > time {
                break;
            }
            // Skipping an intro must not play all of its sounds at once.
            if time - at < 200.0 {
                audio.sample(pcm.clone(), *volume);
            }
            self.next_sample += 1;
        }

        if self.game.failed && !self.options.no_fail {
            self.resting = self.position(now);
            self.state = State::Failed;
            audio.pause(true);
        } else if self.game.finished()
            && time > self.prepared.map.last_note() + 1000.0 * self.rate()
        {
            self.state = State::Finished;
        }
    }

    /// Plays up to `time` in small steps without sound and stops there. Only for snapshots.
    pub fn freeze_at(&mut self, time: f64) {
        const NOW: f64 = 1_000_000.0;
        let start = Instant::now();
        let mut t = self.prepared.map.first_note() - 100.0;
        while t < time {
            t += 4.0;
            self.game.autoplay(t);
            self.game.advance(t);
            // The animation clock will read NOW at the moment the song stops.
            let clock = NOW - (time - t);
            for event in std::mem::take(&mut self.game.events) {
                if let Event::Judged { column, judgement, .. } = event {
                    self.columns[usize::from(column)].hit = clock;
                    self.judgement = Some((judgement, clock));
                    self.combo_changed = clock;
                }
            }
        }
        self.epoch = start - std::time::Duration::from_millis(NOW as u64);
        self.resting = time / self.rate() - FORMAT_OFFSET - self.options.offset;
        self.audio_id = 0;
        self.clock = SongClock::default();
    }

    /// Goes on from `freeze_at` to `time`, which is `now` on the wall clock. Only for snapshots.
    pub fn step_to(&mut self, from: f64, time: f64, now: Instant) {
        let end = self.animation_clock(now);
        let mut t = from;
        while t < time {
            t = (t + 4.0).min(time);
            self.game.autoplay(t);
            self.game.advance(t);
            let clock = end - (time - t);
            for event in std::mem::take(&mut self.game.events) {
                if let Event::Judged { column, judgement, .. } = event {
                    self.columns[usize::from(column)].hit = clock;
                    self.judgement = Some((judgement, clock));
                    self.combo_changed = clock;
                }
            }
        }
        self.resting = time / self.rate() - FORMAT_OFFSET - self.options.offset;
    }

    fn handle_events(&mut self, now: Instant, audio: &Audio) {
        let clock = self.animation_clock(now);
        for event in std::mem::take(&mut self.game.events) {
            match event {
                Event::Pressed { column, note } => {
                    for (pcm, volume) in
                        note.into_iter().flat_map(|n| &self.prepared.sounds.notes[n])
                    {
                        audio.sample(pcm.clone(), *volume);
                    }
                    let holding =
                        note.is_some_and(|n| matches!(self.game.states[n], NoteState::Held { .. }));
                    if holding {
                        let times = &mut self.columns[usize::from(column)];
                        times.hold_started = clock;
                        times.hit = clock;
                        self.combo_changed = clock;
                    }
                }
                Event::Judged { column, judgement, .. } => {
                    self.judgement = Some((judgement, clock));
                    let times = &mut self.columns[usize::from(column)];
                    times.last_judgement = judgement;
                    if judgement != Judgement::Miss {
                        times.hit = clock;
                        self.combo_changed = clock;
                    }
                }
                Event::ComboBreak { from } => {
                    self.combo_break = Some((from, clock));
                    if let Some(pcm) =
                        self.prepared.sounds.combo_break.clone().filter(|_| from >= 20)
                    {
                        audio.sample(pcm, 0.8);
                    }
                }
            }
        }
    }

    pub fn pause(&mut self, now: Instant, audio: &Audio) {
        if self.state == State::Running {
            self.resting = self.position(now);
            self.state = State::Paused;
            audio.pause(true);
        }
    }

    pub fn resume(&mut self, audio: &mut Audio) {
        if self.state == State::Paused {
            self.state = State::Running;
            let from = (self.resting - REWIND).max(self.first_note().min(0.0) - LEAD_IN);
            self.seek(from, REWIND as f32, audio);
        }
    }

    /// Where a skip would land, while the intro is long enough to be worth skipping.
    pub fn skip_target(&self, now: Instant) -> Option<f64> {
        let target = self.first_note() - LEAD_IN;
        (self.state == State::Running && target - self.position(now) > 1500.0).then_some(target)
    }

    pub fn skip(&mut self, now: Instant, audio: &mut Audio) {
        if let Some(target) = self.skip_target(now) {
            self.seek(target, 150.0, audio);
        }
    }

    /// 0.0..=1.0 through the notes.
    /// How long the song has been going and how long it is, in real milliseconds.
    pub fn elapsed(&self, now: Instant) -> (f64, f64) {
        let last = self.prepared.map.last_note();
        (self.time(now).clamp(0.0, last) / self.rate(), last / self.rate())
    }

    pub fn progress(&self, now: Instant) -> f32 {
        let (first, last) = (self.prepared.map.first_note(), self.prepared.map.last_note());
        ((self.time(now) - first) / (last - first).max(1.0)).clamp(0.0, 1.0) as f32
    }

    #[allow(clippy::too_many_arguments)]
    pub fn view<'a>(
        &'a self,
        now: Instant,
        area: Rect,
        scroll_speed: u32,
        opacity: f32,
        upwards: bool,
        key_labels: &'a [String],
        palette: Palette,
    ) -> View<'a> {
        View {
            area,
            map: &self.prepared.map,
            game: &self.game,
            track: &self.track,
            columns: &self.columns,
            time: self.time(now),
            clock: self.animation_clock(now),
            // Notes move at the chosen speed whatever the song does.
            visible_ms: visible_ms(f64::from(scroll_speed)) * self.rate(),
            cover: match (self.prepared.mods.hidden, self.prepared.mods.fade_in) {
                (true, _) => Cover::Receptors,
                (_, true) => Cover::Entrance,
                _ => Cover::None,
            },
            judgement: self.judgement,
            combo_changed: self.combo_changed,
            combo_break: self.combo_break,
            opacity,
            upwards,
            key_labels,
            show_health: !self.options.no_fail,
            palette,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn song_clock_smooths_jitter_and_follows_seeks() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut clock = SongClock::default();
        assert_eq!(clock.at(start), None);
        clock.follow(start, 1000.0);
        clock.follow(at(10), 1016.0);
        let estimate = clock.at(at(10)).unwrap();
        assert!((estimate - 1010.3).abs() < 1e-6, "{estimate}");
        clock.follow(at(20), 5000.0);
        assert_eq!(clock.at(at(30)), Some(5010.0));
        // Key presses are timestamped slightly before the last update.
        assert_eq!(clock.at(at(15)), Some(4995.0));
    }
}
