//! Plays a song faster or slower without changing its pitch.
//!
//! The song is rebuilt from overlapping slices (WSOLA): each slice is taken from about the right
//! moment, moved by up to a few milliseconds to where its waveform continues the previous one.

use crate::audio::Pcm;

const HOP_MS: f64 = 22.0;
const SEARCH_MS: f64 = 11.0;
/// The first search looks at every fourth sample only.
const COARSE: i64 = 4;

pub fn stretch(pcm: &Pcm, rate: f64) -> Pcm {
    let samples = |ms: f64| (f64::from(pcm.rate) * ms / 1000.0) as i64;
    // Multiples of the coarse step keep both searches aligned.
    let hop = (samples(HOP_MS) / COARSE).max(1) * COARSE;
    let search = samples(SEARCH_MS) / COARSE * COARSE;
    let length = pcm.frames.len() as i64;

    let mono: Vec<f32> =
        pcm.frames.iter().map(|f| (f32::from(f[0]) + f32::from(f[1])) / 65536.0).collect();
    let coarse: Vec<f32> =
        mono.chunks(COARSE as usize).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    let fade: Vec<f32> = (0..hop)
        .map(|i| 0.5 - 0.5 * (std::f32::consts::PI * (i as f32 + 0.5) / hop as f32).cos())
        .collect();
    let at = |i: i64| usize::try_from(i).ok().and_then(|i| pcm.frames.get(i)).copied();

    let wanted = (length as f64 / rate) as usize;
    let mut frames = Vec::with_capacity(wanted + hop as usize);
    // Where the previous slice goes on in the song.
    let mut previous = 0i64;
    while frames.len() < wanted {
        // The slice is heard alone at the end of its fade, so that is the moment to get right.
        let end = (frames.len() as i64 + hop) as f64 * rate;
        let target = (end as i64 - hop).max(0);
        let start = best_match(&mono, &coarse, previous, target, hop, search);
        for (i, fade) in fade.iter().enumerate() {
            let old = at(previous + i as i64).unwrap_or_default();
            let new = at(start + i as i64).unwrap_or_default();
            frames.push(std::array::from_fn(|c| {
                let (old, new) = (f32::from(old[c]), f32::from(new[c]));
                (old + (new - old) * fade).round() as i16
            }));
        }
        previous = start + hop;
    }
    frames.truncate(wanted.max(1));
    Pcm { rate: pcm.rate, frames }
}

/// The start near `target` where the song sounds most like it does at `previous`.
fn best_match(
    mono: &[f32],
    coarse: &[f32],
    previous: i64,
    target: i64,
    hop: i64,
    search: i64,
) -> i64 {
    let slice = |data: &[f32], from: i64, count: i64| -> Option<std::ops::Range<usize>> {
        let from = usize::try_from(from).ok()?;
        let to = from + count as usize;
        (to <= data.len()).then_some(from..to)
    };
    let pick = |data: &[f32], previous: i64, center: i64, reach: i64, count: i64| -> i64 {
        let Some(pattern) = slice(data, previous, count) else { return center };
        let pattern = &data[pattern];
        let score =
            |start: i64| slice(data, start, count).map(|range| similarity(pattern, &data[range]));
        let mut best = (score(center).unwrap_or(0.0) + 1e-4, center);
        for start in center - reach..=center + reach {
            if let Some(score) = score(start).filter(|s| *s > best.0) {
                best = (score, start);
            }
        }
        best.1
    };
    let rough = pick(coarse, previous / COARSE, target / COARSE, search / COARSE, hop / COARSE);
    pick(mono, previous, rough * COARSE, COARSE, hop)
}

/// Correlation of two equally long slices, regardless of the loudness of the second.
fn similarity(a: &[f32], b: &[f32]) -> f32 {
    // Eight sums at a time, which the compiler turns into vector instructions.
    let (mut product, mut energy) = ([0.0f32; 8], [0.0f32; 8]);
    for (a, b) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for i in 0..8 {
            product[i] += a[i] * b[i];
            energy[i] += b[i] * b[i];
        }
    }
    product.iter().sum::<f32>() / (energy.iter().sum::<f32>() + 1e-6).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 44_100;

    fn crossings(pcm: &Pcm) -> usize {
        pcm.frames.windows(2).filter(|w| w[0][0] < 0 && w[1][0] >= 0).count()
    }

    #[test]
    fn keeps_pitch_and_loudness() {
        let wave = |i: usize| (i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin();
        let frames = (0..RATE as usize * 2).map(|i| [(wave(i) * 12_000.0) as i16; 2]).collect();
        let song = Pcm { rate: RATE, frames };
        for rate in [0.5, 0.75, 1.5, 2.0] {
            let out = stretch(&song, rate);
            let seconds = out.duration_ms() / 1000.0;
            assert!((seconds - 2.0 / rate).abs() < 0.001, "{rate}: {seconds}");
            let pitch = crossings(&out) as f64 / seconds;
            assert!((pitch - 440.0).abs() < 4.0, "{rate}: {pitch} Hz");
            let peak = out.frames[2_000..out.frames.len() - 4_000].chunks(200);
            let quietest = peak.map(|c| c.iter().map(|f| f[0]).max().unwrap()).min().unwrap();
            assert!(quietest > 10_000, "{rate}: {quietest}");
        }
    }

    #[test]
    fn beats_stay_in_time() {
        let mut frames = vec![[0i16; 2]; RATE as usize * 4];
        let beats: Vec<usize> = (1..8).map(|b| b * RATE as usize / 2).collect();
        for beat in &beats {
            for i in 0..600 {
                let v = (i as f32 * 0.35).sin() * 20_000.0 * (1.0 - i as f32 / 600.0);
                frames[beat + i] = [v as i16; 2];
            }
        }
        let song = Pcm { rate: RATE, frames };
        for rate in [0.5, 0.8, 1.5] {
            let out = stretch(&song, rate);
            for beat in &beats {
                let expected = *beat as f64 / rate;
                let reach = f64::from(RATE) * 0.1;
                let from = (expected - reach) as usize;
                let near = &out.frames[from..(expected + reach) as usize];
                let onset = near.iter().position(|f| f[0].abs() > 4_000).expect("a beat is gone");
                let late = (from + onset) as f64 - expected;
                assert!(late.abs() < f64::from(RATE) * 0.026, "{rate}: {late} samples late");
            }
        }
    }
}
