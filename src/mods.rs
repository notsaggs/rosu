//! Modifiers that make a song harder or easier, named after their osu! counterparts.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mods {
    /// Song speed in percent.
    pub speed: u32,
    /// Notes fade out before they reach the receptors.
    pub hidden: bool,
    /// Notes stay invisible for the first part of the way.
    pub fade_in: bool,
    pub hard_rock: bool,
    pub easy: bool,
    pub sudden_death: bool,
    pub mirror: bool,
    pub random: bool,
}

impl Default for Mods {
    fn default() -> Self {
        Self {
            speed: 100,
            hidden: false,
            fade_in: false,
            hard_rock: false,
            easy: false,
            sudden_death: false,
            mirror: false,
            random: false,
        }
    }
}

impl Mods {
    pub const SPEEDS: std::ops::RangeInclusive<u32> = 50..=200;

    /// Seconds of song per second of real time.
    pub fn rate(&self) -> f64 {
        f64::from(self.speed) / 100.0
    }

    /// How much wider the timing windows are, in real time.
    pub fn leniency(&self) -> f64 {
        match (self.hard_rock, self.easy) {
            (true, _) => 1.0 / 1.4,
            (_, true) => 1.4,
            _ => 1.0,
        }
    }

    pub fn health_drain(&self, hp: f64) -> f64 {
        match (self.hard_rock, self.easy) {
            (true, _) => (hp * 1.4).min(10.0),
            (_, true) => hp * 0.5,
            _ => hp,
        }
    }

    /// Easier plays earn fewer points. As in osu!mania, harder ones earn no extra.
    pub fn multiplier(&self) -> f64 {
        self.rate().min(1.0).powi(2) * if self.easy { 0.5 } else { 1.0 }
    }

    /// Short names as osu! writes them, such as `HD` or `0.5x`.
    pub fn codes(&self) -> Vec<String> {
        let mut codes = Vec::new();
        if self.speed != 100 {
            codes.push(format!("{}x", self.rate()));
        }
        let named = [
            (self.hidden, "HD"),
            (self.fade_in, "FI"),
            (self.hard_rock, "HR"),
            (self.easy, "EZ"),
            (self.sudden_death, "SD"),
            (self.mirror, "MR"),
            (self.random, "RD"),
        ];
        codes.extend(named.iter().filter(|(on, _)| *on).map(|(_, code)| code.to_string()));
        codes
    }

    /// Where each column goes with mirror and random, or `None` when they stay.
    pub fn columns(&self, keys: u8, seed: u64) -> Option<Vec<u8>> {
        if !self.mirror && !self.random {
            return None;
        }
        let mut columns: Vec<u8> = (0..keys).collect();
        if self.random {
            let mut state = seed | 1;
            for i in (1..columns.len()).rev() {
                // xorshift is plenty for a shuffle.
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                columns.swap(i, (state % (i as u64 + 1)) as usize);
            }
        }
        if self.mirror {
            columns.reverse();
        }
        Some(columns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_permutations() {
        assert_eq!(Mods::default().columns(4, 1), None);
        let mirror = Mods { mirror: true, ..Default::default() };
        assert_eq!(mirror.columns(4, 1), Some(vec![3, 2, 1, 0]));
        let random = Mods { random: true, ..Default::default() };
        let orders: Vec<_> = (0..40).map(|s| random.columns(7, s * 7919).unwrap()).collect();
        for order in &orders {
            let mut sorted = order.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, [0, 1, 2, 3, 4, 5, 6]);
        }
        assert!(orders.iter().any(|o| *o != orders[0]));
    }

    #[test]
    fn codes_and_multiplier() {
        let mods = Mods { speed: 50, hidden: true, ..Default::default() };
        assert_eq!(mods.codes(), ["0.5x", "HD"]);
        assert_eq!(mods.multiplier(), 0.25);
        assert_eq!(Mods { speed: 150, ..Default::default() }.multiplier(), 1.0);
    }
}
