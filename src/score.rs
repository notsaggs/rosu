//! Judgement windows, score, accuracy and health, following osu!stable (ScoreV1) rules.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Judgement {
    Max,
    Perfect,
    Great,
    Good,
    Bad,
    Miss,
}

impl Judgement {
    pub const ALL: [Judgement; 6] =
        [Self::Max, Self::Perfect, Self::Great, Self::Good, Self::Bad, Self::Miss];

    pub fn label(self) -> &'static str {
        ["MAX", "300", "200", "100", "50", "MISS"][self as usize]
    }

    /// Accuracy weight out of 300.
    fn accuracy(self) -> f64 {
        [300.0, 300.0, 200.0, 100.0, 50.0, 0.0][self as usize]
    }
}

/// Largest allowed timing error, in milliseconds, for each judgement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Windows {
    pub max: f64,
    pub perfect: f64,
    pub great: f64,
    pub good: f64,
    pub bad: f64,
    pub miss: f64,
}

impl Windows {
    pub fn new(od: f64) -> Self {
        let slack = 3.0 * (10.0 - od).clamp(0.0, 10.0);
        let w = |base: f64| (base + slack).floor() + 0.5;
        Self {
            max: 16.5,
            perfect: w(34.0),
            great: w(67.0),
            good: w(97.0),
            bad: w(121.0),
            miss: w(158.0),
        }
    }

    /// Every window made this many times larger.
    pub fn scaled(self, by: f64) -> Self {
        Self {
            max: self.max * by,
            perfect: self.perfect * by,
            great: self.great * by,
            good: self.good * by,
            bad: self.bad * by,
            miss: self.miss * by,
        }
    }

    /// Judges a normal note. `None` means the press is too far away to count at all.
    pub fn judge(&self, error: f64) -> Option<Judgement> {
        let e = error.abs();
        [
            (self.max, Judgement::Max),
            (self.perfect, Judgement::Perfect),
            (self.great, Judgement::Great),
            (self.good, Judgement::Good),
            (self.bad, Judgement::Bad),
            (self.miss, Judgement::Miss),
        ]
        .into_iter()
        .find(|(w, _)| e <= *w)
        .map(|(_, j)| j)
    }

    /// Judges a hold note from its head and tail errors, both of which were in range.
    pub fn judge_hold(&self, head: f64, tail: f64) -> Judgement {
        let head = head.abs();
        let sum = head + tail.abs();
        for (window, factor, judgement) in [
            (self.max, 1.2, Judgement::Max),
            (self.perfect, 1.1, Judgement::Perfect),
            (self.great, 1.0, Judgement::Great),
            (self.good, 1.0, Judgement::Good),
        ] {
            if head <= window * factor && sum <= window * factor * 2.0 {
                return judgement;
            }
        }
        Judgement::Bad
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Rank {
    SS,
    S,
    A,
    B,
    C,
    D,
}

impl Rank {
    pub fn label(self) -> &'static str {
        ["SS", "S", "A", "B", "C", "D"][self as usize]
    }
}

#[derive(Clone, Debug)]
pub struct Score {
    pub counts: [u32; 6],
    pub combo: u32,
    pub max_combo: u32,
    /// 0.0..=1.0
    pub health: f64,
    points: f64,
    bonus: f64,
    objects: u32,
    hp_drain: f64,
    /// Of the points, for mods that make a play easier.
    pub multiplier: f64,
}

impl Score {
    pub fn new(objects: usize, hp_drain: f64) -> Self {
        Self {
            counts: [0; 6],
            combo: 0,
            max_combo: 0,
            health: 1.0,
            points: 0.0,
            bonus: 100.0,
            objects: objects.max(1) as u32,
            hp_drain,
            multiplier: 1.0,
        }
    }

    /// Adds the points of one judged object. Combo is separate because holds change it mid-note.
    pub fn add(&mut self, j: Judgement) {
        let i = j as usize;
        self.counts[i] += 1;
        let value = [320.0, 300.0, 200.0, 100.0, 50.0, 0.0][i];
        let bonus_value = [32.0, 32.0, 16.0, 8.0, 4.0, 0.0][i];
        let bonus_change = [2.0, 1.0, -8.0, -24.0, -44.0, -100.0][i];
        self.bonus = (self.bonus + bonus_change).clamp(0.0, 100.0);
        let half = 500_000.0 / f64::from(self.objects);
        self.points += half * (value + bonus_value * self.bonus.sqrt()) / 320.0;

        let hp = self.hp_drain;
        self.health = (self.health
            + match j {
                Judgement::Max => 0.0055 - hp * 0.0005,
                Judgement::Perfect => 0.005 - hp * 0.0005,
                Judgement::Great => 0.004 - hp * 0.0004,
                Judgement::Good => 0.0,
                Judgement::Bad => -(hp + 1.0) * 0.0016,
                Judgement::Miss => -(hp + 1.0) * 0.0075,
            })
        .clamp(0.0, 1.0);
    }

    pub fn add_combo(&mut self) {
        self.combo += 1;
        self.max_combo = self.max_combo.max(self.combo);
    }

    pub fn break_combo(&mut self) {
        self.combo = 0;
    }

    pub fn points(&self) -> u32 {
        (self.points * self.multiplier).round() as u32
    }

    pub fn judged(&self) -> u32 {
        self.counts.iter().sum()
    }

    /// 0.0..=1.0, and 1.0 before anything was judged.
    pub fn accuracy(&self) -> f64 {
        let total = self.judged();
        if total == 0 {
            return 1.0;
        }
        let sum: f64 =
            Judgement::ALL.iter().map(|j| j.accuracy() * f64::from(self.counts[*j as usize])).sum();
        sum / (300.0 * f64::from(total))
    }

    pub fn rank(&self) -> Rank {
        match self.accuracy() {
            a if a >= 1.0 => Rank::SS,
            a if a > 0.95 => Rank::S,
            a if a > 0.9 => Rank::A,
            a if a > 0.8 => Rank::B,
            a if a > 0.7 => Rank::C,
            _ => Rank::D,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_match_osu() {
        let w = Windows::new(8.0);
        assert_eq!((w.max, w.perfect, w.great), (16.5, 40.5, 73.5));
        assert_eq!((w.good, w.bad, w.miss), (103.5, 127.5, 164.5));
        assert_eq!(w.judge(-16.0), Some(Judgement::Max));
        assert_eq!(w.judge(41.0), Some(Judgement::Great));
        assert_eq!(w.judge(-150.0), Some(Judgement::Miss));
        assert_eq!(w.judge(200.0), None);
    }

    #[test]
    fn all_max_is_one_million() {
        let mut s = Score::new(777, 8.0);
        (0..777).for_each(|_| s.add(Judgement::Max));
        assert_eq!(s.points(), 1_000_000);
        assert_eq!((s.accuracy(), s.rank()), (1.0, Rank::SS));
    }

    #[test]
    fn misses_hurt() {
        let mut s = Score::new(10, 8.0);
        s.add(Judgement::Max);
        s.add(Judgement::Miss);
        assert_eq!(s.accuracy(), 0.5);
        assert_eq!(s.rank(), Rank::D);
        assert!(s.health < 0.95);
    }

    #[test]
    fn holds_are_more_lenient() {
        let w = Windows::new(8.0);
        assert_eq!(w.judge_hold(19.0, 19.0), Judgement::Max);
        assert_eq!(w.judge_hold(0.0, 60.0), Judgement::Perfect);
        assert_eq!(w.judge_hold(110.0, 0.0), Judgement::Bad);
    }
}
