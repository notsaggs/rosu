//! Two accent colours taken from a song's background, so that every song tints the whole app.

use crate::gfx::{Color, rgb};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub a: Color,
    pub b: Color,
}

impl Default for Palette {
    fn default() -> Self {
        Self { a: rgb(0x7fa8ff), b: rgb(0xc39bff) }
    }
}

/// Hues are sorted into this many buckets.
const HUES: usize = 24;

impl Palette {
    /// Picks the strongest hue of an RGBA image and the strongest one that differs from it.
    pub fn from_pixels(rgba: &[u8]) -> Self {
        // Weight, and sums of saturation and brightness, for each hue.
        let mut buckets = [[0f32; 3]; HUES];
        let step = (rgba.len() / 4 / 8000).max(1) * 4;
        let mut samples = 0;
        for p in rgba.as_chunks::<4>().0.iter().step_by(step / 4) {
            samples += 1;
            let (h, s, v) = to_hsv([p[0], p[1], p[2]]);
            let weight = s * v;
            if weight > 0.06 {
                let bucket = &mut buckets[((h * HUES as f32) as usize).min(HUES - 1)];
                bucket[0] += weight;
                bucket[1] += weight * s;
                bucket[2] += weight * v;
            }
        }
        let total: f32 = buckets.iter().map(|b| b[0]).sum();
        // Black-and-white covers have no colour to borrow.
        if total < samples as f32 * 0.012 {
            return Self { a: rgb(0xc9d6ea), b: rgb(0x9fb4d8) };
        }
        // Vivid details count more than their area alone would say.
        let strength = |b: &[f32; 3]| if b[0] > 0.0 { b[0].powf(0.6) * (b[1] / b[0]) } else { 0.0 };
        let strongest = |allowed: &dyn Fn(usize) -> bool| {
            (0..HUES)
                .filter(|i| allowed(*i) && buckets[*i][0] > total * 0.015)
                .max_by(|x, y| strength(&buckets[*x]).total_cmp(&strength(&buckets[*y])))
        };
        let first = strongest(&|_| true).unwrap_or(0);
        let apart = |i: usize| {
            let d = i.abs_diff(first);
            d.min(HUES - d) >= 3
        };
        // A cover with a single hue gets a neighbour of it.
        let second = strongest(&apart);
        let color = |i: usize, shift: f32| {
            let b = buckets[i];
            let hue = ((i as f32 + 0.5) / HUES as f32 + shift).fract();
            // Light enough to glow on dark glass, saturated enough to be told apart.
            from_hsv(hue, (b[1] / b[0].max(1e-6)).clamp(0.42, 0.68), 1.0)
        };
        Self { a: color(first, 0.0), b: second.map_or(color(first, 0.1), |i| color(i, 0.0)) }
    }

    /// Whether the difference is too small to see.
    pub fn is_close(self, other: Self) -> bool {
        let near =
            |x: Color, y: Color| [x.r - y.r, x.g - y.g, x.b - y.b].iter().all(|d| d.abs() < 0.002);
        near(self.a, other.a) && near(self.b, other.b)
    }

    pub fn mix(self, other: Self, t: f32) -> Self {
        Self { a: self.a.mix(other.a, t), b: self.b.mix(other.b, t) }
    }
}

fn to_hsv(rgb: [u8; 3]) -> (f32, f32, f32) {
    let [r, g, b] = rgb.map(|c| f32::from(c) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d <= 0.0 {
        return (0.0, 0.0, max);
    }
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, d / max, max)
}

fn from_hsv(h: f32, s: f32, v: f32) -> Color {
    let channel = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    Color { r: channel(5.0), g: channel(3.0), b: channel(1.0), a: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trip() {
        for c in [[255, 0, 0], [0, 255, 0], [30, 60, 200], [200, 180, 20]] {
            let (h, s, v) = to_hsv(c);
            let back = from_hsv(h, s, v);
            for (got, want) in [back.r, back.g, back.b].into_iter().zip(c) {
                assert!((got * 255.0 - f32::from(want)).abs() < 1.0, "{c:?} {back:?}");
            }
        }
    }

    #[test]
    fn finds_the_two_main_hues() {
        let mut pixels = Vec::new();
        for i in 0..1000 {
            pixels.extend(if i % 3 == 0 { [240, 40, 40, 255] } else { [30, 60, 230, 255] });
        }
        let p = Palette::from_pixels(&pixels);
        assert!(p.a.b > p.a.r && p.b.r > p.b.b, "{p:?}");
    }

    #[test]
    fn grey_covers_still_get_colours() {
        let p = Palette::from_pixels(&[128; 4000]);
        assert!(p.a.r > 0.5 && p.a != p.b);
        Palette::from_pixels(&[]);
    }
}
