//! What a skin gets to draw a frame with: the state of the play plus its geometry.

use crate::beatmap::Beatmap;
use crate::game::{Game, NoteState};
use crate::gfx::{Gfx, Rect};
use crate::palette::Palette;
use crate::score::Judgement;
use crate::scroll::ScrollMap;

/// Moments that drive a column's animations, in milliseconds of [`View::clock`].
#[derive(Clone, Copy, Debug)]
pub struct ColumnTimes {
    pub released: f64,
    pub hit: f64,
    pub hold_started: f64,
    pub last_judgement: Judgement,
}

const LONG_AGO: f64 = -1e9;

impl Default for ColumnTimes {
    fn default() -> Self {
        Self {
            released: LONG_AGO,
            hit: LONG_AGO,
            hold_started: LONG_AGO,
            last_judgement: Judgement::Max,
        }
    }
}

/// Scroll positions computed once per map, since they never change during a play.
pub struct Track {
    pub scroll: ScrollMap,
    /// Position of the start and end of every note.
    pub notes: Vec<(f64, f64)>,
    /// Up to each note, how far the longest one so far goes. Finds the first that still shows.
    reach: Vec<f64>,
    pub bars: Vec<f64>,
}

impl Track {
    pub fn new(map: &Beatmap) -> Self {
        let scroll = ScrollMap::new(map, false);
        let notes: Vec<_> = map
            .notes
            .iter()
            .map(|n| (scroll.position(n.start), scroll.position(n.end_time())))
            .collect();
        let longest = |far: &mut f64, note: &(f64, f64)| {
            *far = far.max(note.1);
            Some(*far)
        };
        Self {
            reach: notes.iter().scan(f64::MIN, longest).collect(),
            notes,
            bars: map.bar_lines().into_iter().map(|t| scroll.position(t)).collect(),
            scroll,
        }
    }
}

/// The part of the way where notes cannot be seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    None,
    Receptors,
    Entrance,
}

pub struct View<'a> {
    pub area: Rect,
    pub map: &'a Beatmap,
    pub game: &'a Game,
    pub track: &'a Track,
    pub columns: &'a [ColumnTimes],
    /// Song time in milliseconds.
    pub time: f64,
    /// Real time in milliseconds, for animations.
    pub clock: f64,
    /// How long a note takes to travel from the top to the receptors.
    pub visible_ms: f64,
    pub cover: Cover,
    pub judgement: Option<(Judgement, f64)>,
    pub combo_changed: f64,
    pub combo_break: Option<(u32, f64)>,
    /// 0.0..=1.0 background opacity chosen by the player.
    pub opacity: f32,
    pub upwards: bool,
    pub key_labels: &'a [String],
    pub show_health: bool,
    pub palette: Palette,
}

/// A note that is on screen, with vertical positions still in scroll space.
pub struct VisibleNote {
    pub column: usize,
    /// Fraction of the way from the receptors (0) to the top (1); negative once past.
    pub head: f32,
    pub tail: Option<f32>,
    pub held: bool,
    pub missed: bool,
}

impl View<'_> {
    pub fn keys(&self) -> usize {
        usize::from(self.map.keys)
    }

    /// Draws notes, fading them out where a mod hides them. `lanes` spans everything that is
    /// drawn, and `hit` is the height of the receptors in it.
    pub fn covered(&self, g: &Gfx, lanes: Rect, hit: f32, draw: impl FnOnce()) {
        let part = |fraction: f32| fraction * (hit - lanes.y) / lanes.h;
        let stops = match self.cover {
            Cover::None => return draw(),
            Cover::Receptors => [(0.0, 1.0), (part(0.44), 1.0), (part(0.66), 0.0), (1.0, 0.0)],
            Cover::Entrance => [(0.0, 0.0), (part(0.4), 0.0), (part(0.62), 1.0), (1.0, 1.0)],
        };
        g.masked(lanes, stops, draw);
    }

    /// Calls `draw` for everything visible, latest first so that nearer notes end up on top.
    pub fn visible_notes(&self) -> Vec<VisibleNote> {
        let now = self.track.scroll.position(self.time);
        let fraction = |position: f64| ((position - now) / self.visible_ms) as f32;
        let mut visible = Vec::with_capacity(64);
        let first = self.track.reach.partition_point(|r| fraction(*r) < -0.4);
        for (i, note) in self.map.notes.iter().enumerate().skip(first) {
            let (start, end) = self.track.notes[i];
            let head = fraction(start);
            if head > 1.2 {
                break;
            }
            let tail = note.end.map(|_| fraction(end));
            if tail.unwrap_or(head) < -0.4 {
                continue;
            }
            let state = self.game.states[i];
            let held = matches!(state, NoteState::Held { .. });
            if state == NoteState::Done {
                continue;
            }
            visible.push(VisibleNote {
                column: usize::from(note.column),
                // The head of a held note waits at the receptors while the tail arrives.
                head: if held { head.max(0.0) } else { head },
                tail,
                held,
                missed: matches!(state, NoteState::Missed { .. } | NoteState::Dropped { .. }),
            });
        }
        visible.reverse();
        visible
    }

    pub fn visible_bars(&self) -> impl Iterator<Item = f32> {
        let now = self.track.scroll.position(self.time);
        let first = self.track.bars.partition_point(|b| *b < now);
        self.track.bars[first..]
            .iter()
            .map(move |b| ((b - now) / self.visible_ms) as f32)
            .take_while(|f| *f < 1.0)
    }

    /// Milliseconds since an animation moment.
    pub fn since(&self, moment: f64) -> f32 {
        (self.clock - moment) as f32
    }

    /// 1.0 while a key is down, fading to 0.0 over `ms` after it is released.
    pub fn key_glow(&self, column: usize, ms: f32) -> f32 {
        if self.game.keys_down[column] {
            1.0
        } else {
            (1.0 - self.since(self.columns[column].released) / ms).clamp(0.0, 1.0)
        }
    }
}

pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::Mods;

    #[test]
    fn long_notes_stay_while_shorter_ones_pass() {
        let mut text = String::from("osu file format v14\n[General]\nMode: 3\n[HitObjects]\n");
        text += "64,192,1000,128,0,60000:0:0:0:0:\n";
        for i in 0..200 {
            text += &format!("192,192,{},1,0\n", 1500 + i * 250);
        }
        let map = Beatmap::parse(&text).unwrap();
        let (game, track) = (Game::new(&map, Mods::default()), Track::new(&map));
        let view = |time| View {
            area: Rect::default(),
            map: &map,
            game: &game,
            track: &track,
            columns: &[],
            time,
            clock: 0.0,
            visible_ms: 500.0,
            cover: Cover::None,
            judgement: None,
            combo_changed: 0.0,
            combo_break: None,
            opacity: 1.0,
            upwards: false,
            key_labels: &[],
            show_health: false,
            palette: Palette::default(),
        };
        let columns =
            |time| view(time).visible_notes().iter().map(|n| n.column).collect::<Vec<_>>();
        assert!(columns(0.0).is_empty());
        // From 200 ms behind to 600 ms ahead, and always the hold that is still going on.
        assert_eq!(columns(30_000.0), [1, 1, 1, 0]);
        assert_eq!(columns(59_000.0), [0]);
        assert!(columns(61_000.0).is_empty());
    }
}
