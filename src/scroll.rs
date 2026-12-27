//! Converts song time to scroll position, applying BPM and slider-velocity changes the way
//! osu!mania does (every note shares one "tape" that speeds up and slows down).

use crate::beatmap::Beatmap;

/// At scroll speed 1 a note is visible for this long; speed N divides it. Same constant as osu!.
const MAX_TIME_RANGE: f64 = 11_485.0;

pub fn visible_ms(speed: f64) -> f64 {
    MAX_TIME_RANGE / speed.max(1.0)
}

struct Segment {
    time: f64,
    position: f64,
    velocity: f64,
}

pub struct ScrollMap {
    segments: Vec<Segment>,
}

impl ScrollMap {
    /// With `constant` set, speed changes in the map are ignored.
    pub fn new(map: &Beatmap, constant: bool) -> Self {
        let mut segments: Vec<Segment> = Vec::new();
        if !constant {
            let base = map.common_beat_length();
            // Until the first timing point the map scrolls as if it had already started.
            let mut beat =
                map.timing.iter().find(|t| t.uninherited).map_or(base, |t| t.beat_length);
            for point in &map.timing {
                if point.uninherited {
                    beat = point.beat_length;
                }
                let velocity = (base / beat * point.velocity).clamp(0.01, 100.0);
                match segments.last_mut() {
                    None => {
                        segments.push(Segment { time: point.time, position: point.time, velocity })
                    }
                    // A green line on the same tick as a red line overrides it.
                    Some(last) if last.time == point.time => last.velocity = velocity,
                    Some(last) if last.velocity == velocity => {}
                    Some(last) => {
                        let position = last.position + (point.time - last.time) * last.velocity;
                        segments.push(Segment { time: point.time, position, velocity });
                    }
                }
            }
        }
        if segments.is_empty() {
            segments.push(Segment { time: 0.0, position: 0.0, velocity: 1.0 });
        }
        Self { segments }
    }

    /// Position in "milliseconds at normal speed".
    pub fn position(&self, time: f64) -> f64 {
        let i = self.segments.partition_point(|s| s.time <= time).saturating_sub(1);
        let s = &self.segments[i];
        s.position + (time - s.time) * s.velocity
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(timing: &str) -> Beatmap {
        Beatmap::parse(&format!(
            "osu file format v14\n[General]\nMode: 3\n[TimingPoints]\n{timing}\n[HitObjects]\n64,192,10000,1,0\n"
        ))
        .unwrap()
    }

    #[test]
    fn follows_velocity_changes() {
        let s = ScrollMap::new(
            &map("0,500,4,1,0,100,1,0\n1000,-50,4,1,0,100,0,0\n2000,-200,4,1,0,100,0,0"),
            false,
        );
        assert_eq!(s.position(-500.0), -500.0);
        assert_eq!(s.position(1000.0), 1000.0);
        assert_eq!(s.position(2000.0), 3000.0);
        assert_eq!(s.position(3000.0), 3500.0);
    }

    #[test]
    fn follows_bpm_changes() {
        let s = ScrollMap::new(&map("0,500,4,1,0,100,1,0\n8000,250,4,1,0,100,1,0"), false);
        assert_eq!(s.position(9000.0) - s.position(8000.0), 2000.0);
    }

    #[test]
    fn green_line_wins_on_the_same_tick() {
        let s = ScrollMap::new(&map("0,500,4,1,0,100,1,0\n0,-200,4,1,0,100,0,0"), false);
        assert_eq!(s.position(1000.0), 500.0);
    }

    #[test]
    fn constant_ignores_everything() {
        let s = ScrollMap::new(&map("0,500,4,1,0,100,1,0\n1000,-50,4,1,0,100,0,0"), true);
        assert_eq!(s.position(5000.0), 5000.0);
    }

    #[test]
    fn speed_matches_osu() {
        assert_eq!(visible_ms(25.0).round(), 459.0);
    }
}
