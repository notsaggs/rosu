//! The rules of a play: which note a key press hits, when notes are missed, and hold notes.
//! Knows nothing about rendering, audio or real time; callers pass song times in.

use crate::beatmap::Beatmap;
use crate::mods::Mods;
use crate::score::{Judgement, Score, Windows};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoteState {
    Pending,
    /// A hold that is being held. `broken` once it can no longer score above 50.
    Held {
        head_error: f64,
        broken: bool,
    },
    /// A hold whose head was missed or that was let go too early; it can still be grabbed again.
    Dropped {
        since: f64,
    },
    /// Hit or fully judged; no longer drawn.
    Done,
    /// Missed; keeps scrolling past.
    Missed {
        since: f64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A key went down on a column; `note` is the note whose sound should play.
    Pressed {
        column: u8,
        note: Option<usize>,
    },
    Judged {
        column: u8,
        judgement: Judgement,
        error: Option<f64>,
    },
    ComboBreak {
        from: u32,
    },
}

pub struct Game {
    pub states: Vec<NoteState>,
    pub score: Score,
    pub windows: Windows,
    pub keys_down: Vec<bool>,
    /// Signed error of each hit in real time, negative when early.
    pub errors: Vec<f64>,
    pub failed: bool,
    pub events: Vec<Event>,
    /// Note indices per column, in time order.
    columns: Vec<Vec<usize>>,
    /// First note of each column that is not finished yet.
    next: Vec<usize>,
    notes: Vec<(f64, Option<f64>, u8)>,
    mods: Mods,
}

impl Game {
    pub fn new(map: &Beatmap, mods: Mods) -> Self {
        let keys = usize::from(map.keys);
        let mut columns = vec![Vec::new(); keys];
        for (i, note) in map.notes.iter().enumerate() {
            columns[usize::from(note.column)].push(i);
        }
        let mut score = Score::new(map.notes.len(), mods.health_drain(map.hp));
        score.multiplier = mods.multiplier();
        Self {
            states: vec![NoteState::Pending; map.notes.len()],
            score,
            // Times here are song times. Scaling by the rate keeps the windows the same for
            // the player's hands at any speed.
            windows: Windows::new(map.od).scaled(mods.leniency() * mods.rate()),
            keys_down: vec![false; keys],
            errors: Vec::new(),
            failed: false,
            events: Vec::new(),
            columns,
            next: vec![0; keys],
            notes: map.notes.iter().map(|n| (n.start, n.end, n.column)).collect(),
            mods,
        }
    }

    pub fn finished(&self) -> bool {
        self.next.iter().zip(&self.columns).all(|(n, c)| *n >= c.len())
    }

    fn current(&self, column: usize) -> Option<usize> {
        self.columns[column].get(self.next[column]).copied()
    }

    pub fn press(&mut self, column: usize, time: f64) {
        if column >= self.keys_down.len() || self.keys_down[column] {
            return;
        }
        self.advance_column(column, time);
        self.keys_down[column] = true;
        let current = self.current(column);
        self.events.push(Event::Pressed { column: column as u8, note: current });
        let Some(i) = current else { return };
        let (start, end, _) = self.notes[i];
        let error = time - start;

        match (self.states[i], end) {
            (NoteState::Pending, None) => {
                if let Some(j) = self.windows.judge(error) {
                    self.finish(i, j, Some(error));
                }
            }
            (NoteState::Pending, Some(_)) if error.abs() <= self.windows.bad => {
                self.states[i] = NoteState::Held { head_error: error, broken: false };
                self.errors.push(error / self.mods.rate());
                self.score.add_combo();
            }
            (NoteState::Pending, Some(_)) if error >= -self.windows.miss && error < 0.0 => {
                self.break_combo();
                self.states[i] = NoteState::Held { head_error: error, broken: true };
            }
            (NoteState::Dropped { .. }, _) => {
                self.states[i] = NoteState::Held { head_error: 0.0, broken: true };
            }
            _ => {}
        }
    }

    pub fn release(&mut self, column: usize, time: f64) {
        if column >= self.keys_down.len() || !self.keys_down[column] {
            return;
        }
        self.advance_column(column, time);
        self.keys_down[column] = false;
        let Some(i) = self.current(column) else { return };
        let (NoteState::Held { head_error, broken }, (_, Some(end), _)) =
            (self.states[i], self.notes[i])
        else {
            return;
        };
        let error = time - end;
        if error < -self.windows.bad {
            if !broken {
                self.break_combo();
            }
            self.states[i] = NoteState::Dropped { since: time };
        } else {
            self.finish_hold(i, head_error, broken, error);
        }
    }

    /// Moves time forward, missing whatever was left behind.
    pub fn advance(&mut self, time: f64) {
        for column in 0..self.columns.len() {
            self.advance_column(column, time);
        }
    }

    fn advance_column(&mut self, column: usize, time: f64) {
        while let Some(i) = self.current(column) {
            let (start, end, _) = self.notes[i];
            match (self.states[i], end) {
                (NoteState::Pending, None) if time > start + self.windows.bad => {
                    self.states[i] = NoteState::Missed { since: time };
                    self.miss(i);
                }
                (NoteState::Pending, Some(_)) if time > start + self.windows.bad => {
                    self.break_combo();
                    self.states[i] = NoteState::Dropped { since: time };
                    // Loop again: the whole hold may be over already.
                }
                (NoteState::Dropped { since }, Some(end)) if time > end => {
                    self.states[i] = NoteState::Missed { since };
                    self.miss(i);
                }
                (NoteState::Held { head_error, broken }, Some(end))
                    if time > end + self.windows.bad =>
                {
                    self.finish_hold(i, head_error, broken, self.windows.bad);
                }
                _ => break,
            }
        }
    }

    /// Plays perfectly up to `time`.
    pub fn autoplay(&mut self, time: f64) {
        for column in 0..self.columns.len() {
            while let Some(i) = self.current(column) {
                let (start, end, _) = self.notes[i];
                match (self.states[i], end) {
                    (NoteState::Pending, _) if time >= start => {
                        self.release(column, start);
                        self.press(column, start);
                        if end.is_none() {
                            // Keep the key visibly down for a moment; the next press releases it.
                            continue;
                        }
                    }
                    (NoteState::Held { .. }, Some(end)) if time >= end => self.release(column, end),
                    _ => break,
                }
            }
            let last = self.next[column].checked_sub(1).map(|n| self.columns[column][n]);
            let resting = self.current(column).is_none_or(|i| self.states[i] == NoteState::Pending);
            if resting && last.is_some_and(|i| time > self.notes[i].0 + 70.0) {
                self.release(column, time);
            }
        }
    }

    fn finish_hold(&mut self, i: usize, head: f64, broken: bool, tail: f64) {
        let judgement = if broken { Judgement::Bad } else { self.windows.judge_hold(head, tail) };
        self.finish(i, judgement, None);
    }

    fn finish(&mut self, i: usize, judgement: Judgement, error: Option<f64>) {
        self.states[i] = NoteState::Done;
        if judgement == Judgement::Miss {
            self.miss(i);
            return;
        }
        self.errors.extend(error.map(|e| e / self.mods.rate()));
        self.score.add_combo();
        self.judged(i, judgement, error);
    }

    fn miss(&mut self, i: usize) {
        self.break_combo();
        self.judged(i, Judgement::Miss, None);
    }

    fn judged(&mut self, i: usize, judgement: Judgement, error: Option<f64>) {
        let column = self.notes[i].2;
        self.next[usize::from(column)] += 1;
        self.score.add(judgement);
        let ended = self.mods.sudden_death && judgement == Judgement::Miss;
        self.failed |= self.score.health <= 0.0 || ended;
        self.events.push(Event::Judged { column, judgement, error });
    }

    fn break_combo(&mut self) {
        if self.score.combo > 0 {
            self.events.push(Event::ComboBreak { from: self.score.combo });
        }
        self.score.break_combo();
    }

    /// Mean of the timing errors: how early (negative) or late the player tends to be.
    pub fn mean_error(&self) -> Option<f64> {
        (!self.errors.is_empty())
            .then(|| self.errors.iter().sum::<f64>() / self.errors.len() as f64)
    }

    /// Ten times the standard deviation of the errors, as osu! reports it.
    pub fn unstable_rate(&self) -> Option<f64> {
        let mean = self.mean_error()?;
        let n = self.errors.len() as f64;
        Some(10.0 * (self.errors.iter().map(|e| (e - mean).powi(2)).sum::<f64>() / n).sqrt())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::beatmap::{Note, NoteSound};

    /// OD 8: MAX 16.5, 300 40.5, 200 73.5, 100 103.5, 50 127.5, miss 164.5.
    fn modded(notes: Vec<Note>, mods: Mods) -> Game {
        let map = Beatmap { keys: 4, od: 8.0, hp: 8.0, notes, ..Default::default() };
        Game::new(&map, mods)
    }

    fn game(notes: &[(u8, f64, Option<f64>)]) -> Game {
        let notes = notes
            .iter()
            .map(|&(column, start, end)| Note { column, start, end, sound: NoteSound::default() })
            .collect();
        modded(notes, Mods::default())
    }

    fn judged(g: &Game) -> Vec<Judgement> {
        g.events
            .iter()
            .filter_map(|e| match e {
                Event::Judged { judgement, .. } => Some(*judgement),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn hits_and_misses() {
        let mut g = game(&[(0, 1000.0, None), (0, 1500.0, None), (1, 1000.0, None)]);
        g.press(0, 1010.0);
        g.release(0, 1060.0);
        g.advance(1450.0);
        g.press(0, 1450.0);
        assert_eq!(judged(&g), [Judgement::Max, Judgement::Miss, Judgement::Great]);
        assert!(g.finished());
        assert_eq!((g.score.combo, g.score.max_combo), (1, 1));
        assert_eq!(g.errors, [10.0, -50.0]);
    }

    #[test]
    fn far_presses_do_nothing() {
        let mut g = game(&[(0, 1000.0, None)]);
        g.press(0, 500.0);
        assert!(judged(&g).is_empty());
        assert_eq!(g.events, [Event::Pressed { column: 0, note: Some(0) }]);
    }

    #[test]
    fn early_press_in_miss_window_misses() {
        let mut g = game(&[(0, 1000.0, None)]);
        g.press(0, 850.0);
        assert_eq!(judged(&g), [Judgement::Miss]);
    }

    #[test]
    fn a_held_key_does_not_hit_the_next_note() {
        let mut g = game(&[(0, 1000.0, None), (0, 1200.0, None)]);
        g.press(0, 1000.0);
        g.press(0, 1200.0);
        assert_eq!(judged(&g), [Judgement::Max]);
    }

    #[test]
    fn clean_hold() {
        let mut g = game(&[(2, 1000.0, Some(2000.0))]);
        g.press(2, 1005.0);
        assert!(judged(&g).is_empty());
        g.release(2, 2010.0);
        assert_eq!(judged(&g), [Judgement::Max]);
        assert_eq!(g.score.combo, 2);
    }

    #[test]
    fn dropped_hold_can_be_saved_for_50() {
        let mut g = game(&[(2, 1000.0, Some(2000.0))]);
        g.press(2, 1000.0);
        g.release(2, 1400.0);
        g.press(2, 1500.0);
        g.release(2, 2000.0);
        assert_eq!(judged(&g), [Judgement::Bad]);
    }

    #[test]
    fn dropped_hold_is_a_miss() {
        let mut g = game(&[(2, 1000.0, Some(2000.0))]);
        g.press(2, 1000.0);
        g.release(2, 1400.0);
        g.advance(2001.0);
        assert_eq!(judged(&g), [Judgement::Miss]);
        assert_eq!(g.score.combo, 0);
    }

    #[test]
    fn ignored_hold_is_one_miss() {
        let mut g = game(&[(2, 1000.0, Some(2000.0)), (2, 3000.0, None)]);
        g.advance(2500.0);
        assert_eq!(judged(&g), [Judgement::Miss]);
        g.press(2, 3000.0);
        assert_eq!(judged(&g).len(), 2);
    }

    #[test]
    fn overheld_tail_still_finishes() {
        let mut g = game(&[(2, 1000.0, Some(2000.0))]);
        g.press(2, 1000.0);
        g.advance(5000.0);
        assert_eq!(judged(&g), [Judgement::Great]);
    }

    #[test]
    fn autoplay_is_perfect_at_any_frame_rate() {
        let notes: Vec<_> = (0..200)
            .map(|i| {
                let t = f64::from(i) * 90.0;
                ((i % 4) as u8, t, (i % 5 == 0).then_some(t + 200.0))
            })
            .collect();
        for step in [4.0, 13.5, 500.0] {
            let mut g = game(&notes);
            let mut t = -100.0;
            while t < 20_000.0 {
                g.autoplay(t);
                g.advance(t);
                t += step;
            }
            assert!(g.finished());
            assert_eq!(g.score.counts, [200, 0, 0, 0, 0, 0], "step {step}");
            assert_eq!(g.keys_down, [false; 4]);
        }
    }

    #[test]
    fn enough_misses_fail() {
        let notes: Vec<_> = (0..40).map(|i| (0, f64::from(i) * 300.0, None)).collect();
        let mut g = game(&notes);
        g.advance(60_000.0);
        assert!(g.failed);
    }

    #[test]
    fn mods_change_the_rules() {
        let note = |start| Note { column: 0, start, end: None, sound: Default::default() };
        // At half speed 60 ms of song take 120 ms, which is still a hit in real time.
        let slow = Mods { speed: 50, ..Default::default() };
        let mut game = modded(vec![note(1000.0)], slow);
        game.press(0, 1030.0);
        assert_eq!(game.errors, [60.0]);
        assert_eq!(game.score.counts[2], 1);
        let mut game = modded(vec![note(1000.0)], Mods::default());
        game.press(0, 1060.0);
        assert_eq!(game.score.counts[2], 1);

        let mut game = modded(vec![note(1000.0)], Mods { hard_rock: true, ..Default::default() });
        game.press(0, 1060.0);
        assert_eq!(game.score.counts[3], 1);

        for sudden_death in [false, true] {
            let mods = Mods { sudden_death, ..Default::default() };
            let mut game = modded(vec![note(1000.0), note(3000.0)], mods);
            game.advance(2000.0);
            assert_eq!(game.failed, sudden_death);
        }
    }
}
