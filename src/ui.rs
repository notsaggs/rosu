//! Immediate-mode widgets: each call draws a control and says whether it was used this frame.

use std::cell::Cell;

use crate::gfx::{Align, Color, Font, Gfx, Paint, Rect, WHITE, horizontal, rect, rgb};
use crate::palette::Palette;
use crate::window::Cursor;

pub const INK: Color = rgb(0x0a0a10);
pub const GOLD: Color = rgb(0xffcf4a);
pub const MUTED: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 0.72 };

/// The mouse, in logical units.
#[derive(Clone, Copy, Debug)]
pub struct Pointer {
    pub at: (f32, f32),
    /// Where the button went down, while it is down and on the frame it is let go.
    pub origin: Option<(f32, f32)>,
    pub pressed: bool,
    pub released: bool,
    pub wheel: f32,
}

impl Pointer {
    /// A pointer that touches nothing, for content behind an overlay.
    pub const NONE: Self =
        Self { at: (-1e6, -1e6), origin: None, pressed: false, released: false, wheel: 0.0 };

    /// Forgets what counted for one frame only.
    pub fn settle(&mut self) {
        if std::mem::take(&mut self.released) {
            self.origin = None;
        }
        self.pressed = false;
        self.wheel = 0.0;
    }
}

pub struct Ui<'a> {
    pub g: &'a Gfx,
    pub pointer: Pointer,
    /// Set when a control took the press; otherwise the press drags the window.
    pub claimed: &'a Cell<bool>,
    pub cursor: &'a Cell<Cursor>,
    /// Colours of the selected song.
    pub palette: Palette,
}

impl Ui<'_> {
    /// The same screen with a pointer that touches nothing.
    pub fn inert(&self) -> Ui<'_> {
        Ui {
            g: self.g,
            pointer: Pointer::NONE,
            claimed: self.claimed,
            cursor: self.cursor,
            palette: self.palette,
        }
    }

    pub fn hovered(&self, area: Rect) -> bool {
        area.contains(self.pointer.at)
            && self.pointer.origin.is_none_or(|origin| area.contains(origin))
    }

    /// Interaction without drawing. Returns (hovered, clicked).
    pub fn hit(&self, area: Rect) -> (bool, bool) {
        let hovered = self.hovered(area);
        if hovered {
            self.cursor.set(Cursor::Hand);
            if self.pointer.pressed {
                self.claimed.set(true);
            }
        }
        (hovered, hovered && self.pointer.released)
    }

    pub fn label(&self, text: &str, size: f32, area: Rect, align: Align, color: Color) {
        self.g.text_shadowed(text, Font::Regular, size, area, align, color, color.a);
    }

    pub fn title(&self, text: &str, size: f32, area: Rect, align: Align, color: Color) {
        self.g.text_shadowed(text, Font::Semibold, size, area, align, color, color.a);
    }

    fn surface(&self, area: Rect, hovered: bool, active: bool) {
        let radius = area.h / 2.0;
        let fill = if active { 0.3 } else { 0.11 } + if hovered { 0.09 } else { 0.0 };
        self.g.fill_round(area, radius, WHITE.alpha(fill));
    }

    /// A pill with text.
    pub fn button(&self, text: &str, area: Rect, active: bool) -> bool {
        let (hovered, clicked) = self.hit(area);
        self.surface(area, hovered, active);
        let size = (area.h * 0.4).clamp(11.0, 15.0);
        let area = area.inset_x(8.0);
        self.g.text(text, Font::Semibold, size, area, Align::Center, WHITE.alpha(0.95));
        clicked
    }

    /// A round button. On top of a picture it needs a dark base to stay visible.
    pub fn disc(
        &self,
        center: (f32, f32),
        size: f32,
        dark: bool,
        icon: impl FnOnce(&Gfx, (f32, f32), Color),
    ) -> bool {
        let area = rect(center.0 - size / 2.0, center.1 - size / 2.0, size, size);
        let (hovered, clicked) = self.hit(area);
        if dark {
            self.g.circle(center, size / 2.0, INK.alpha(if hovered { 0.75 } else { 0.48 }));
        } else {
            self.surface(area, hovered, false);
        }
        icon(self.g, center, WHITE.alpha(0.95));
        clicked
    }

    /// The round button that starts a song, lit by the song's colours.
    pub fn play_disc(&self, center: (f32, f32), size: f32, ready: bool) -> bool {
        let area = rect(center.0 - size / 2.0, center.1 - size / 2.0, size, size);
        let (hovered, clicked) = self.hit(area);
        let r = size / 2.0 * if hovered && ready { 1.06 } else { 1.0 };
        let Palette { a, b } = self.palette;
        let circle = rect(center.0 - r, center.1 - r, r * 2.0, r * 2.0);
        self.g.halo(circle, r, size * 0.32, a);
        let (from, to) =
            ((circle.x + r * 0.3, circle.y), (circle.right() - r * 0.3, circle.bottom()));
        let stops = [(0.0, a.mix(WHITE, 0.72)), (0.45, a.mix(WHITE, 0.12)), (1.0, b), (1.0, b)];
        self.g.circle(center, r, Paint::Stops(from, to, stops));
        self.g.ring(center, r - 0.6, 1.0, WHITE.alpha(0.5));
        icons::play(self.g, center, size * 0.19, INK.alpha(if ready { 1.0 } else { 0.4 }));
        clicked && ready
    }

    /// Opens the mods; lists the active ones in the song's colour.
    pub fn mods_pill(&self, codes: &[String], area: Rect) -> bool {
        let (hovered, clicked) = self.hit(area);
        self.surface(area, hovered, false);
        let color = self.palette.a.mix(WHITE, 0.35);
        if !codes.is_empty() {
            self.g.fill_round(area, area.h / 2.0, color.alpha(if hovered { 1.0 } else { 0.9 }));
        }
        let (text, ink) = match codes {
            [] => ("Mods".into(), WHITE.alpha(0.95)),
            // Whatever does not fit is counted.
            [one] => (one.clone(), INK),
            [one, two] => (format!("{one} {two}"), INK),
            [one, rest @ ..] => (format!("{one} +{}", rest.len()), INK),
        };
        self.g.text(&text, Font::Semibold, 13.0, area.inset_x(6.0), Align::Center, ink);
        clicked
    }

    /// The one light button of a screen.
    pub fn primary(&self, text: &str, area: Rect, play_icon: bool) -> bool {
        let (hovered, clicked) = self.hit(area);
        let light = WHITE.mix(self.palette.a, if hovered { 0.35 } else { 0.0 });
        self.g.fill_round(area, area.h / 2.0, light);
        let size = (area.h * 0.36).min(17.0);
        let mut text_area = area;
        if play_icon {
            let x = area.center().0 - self.g.text_width(text, Font::Semibold, size) / 2.0;
            icons::play(self.g, (x - size * 0.4, area.center().1), size * 0.46, INK);
            text_area.x += size * 0.65;
        }
        self.g.text(text, Font::Semibold, size, text_area, Align::Center, INK);
        clicked
    }

    /// Returns the new value while it is being dragged or after a click on the track.
    pub fn slider(&self, area: Rect, value: f32) -> Option<f32> {
        let zone = rect(area.x - 8.0, area.y, area.w + 16.0, area.h);
        // Dragging continues when the pointer leaves the track.
        let dragging = self.pointer.origin.is_some_and(|origin| zone.contains(origin));
        let hovered = zone.contains(self.pointer.at) && self.pointer.origin.is_none();
        if dragging || hovered {
            self.cursor.set(Cursor::Hand);
        }
        if dragging {
            self.claimed.set(true);
        }
        let new = ((self.pointer.at.0 - area.x) / area.w).clamp(0.0, 1.0);
        let shown = if dragging { new } else { value.clamp(0.0, 1.0) };
        let color = self.palette.a.mix(WHITE, 0.7);
        let y = area.center().1;
        let knob = area.x + area.w * shown;
        self.g.line((area.x, y), (area.right(), y), 2.0, WHITE.alpha(0.25));
        self.g.line((area.x, y), (knob, y), 2.0, color);
        self.g.circle((knob, y), if dragging || hovered { 5.0 } else { 3.2 }, color);
        (dragging && new != value).then_some(new)
    }

    /// A word that can be clicked.
    pub fn link(&self, text: &str, area: Rect, align: Align, active: bool) -> bool {
        const SIZE: f32 = 14.0;
        let w = (self.g.text_width(text, Font::Regular, SIZE) + 1.0).min(area.w);
        let x = match align {
            Align::Left => area.x,
            Align::Center => area.center().0 - w / 2.0,
            Align::Right => area.right() - w,
        };
        let word = rect(x, area.y, w, area.h);
        let (hovered, clicked) = self.hit(word.inset_x(-6.0));
        let ink = if active { self.palette.a.mix(WHITE, 0.45) } else { WHITE };
        let ink = ink.alpha(if hovered || active { 1.0 } else { 0.78 });
        self.label(text, SIZE, word, align, ink);
        clicked
    }

    /// A point of light at the right end of the row, with a word that says the same.
    pub fn toggle(&self, area: Rect, on: bool) -> bool {
        // Not the whole row: that is easy to hit by accident.
        let zone = rect(area.right() - 58.0, area.y, 66.0, area.h);
        let (hovered, clicked) = self.hit(zone);
        let at = (area.right() - 5.0, area.center().1);
        let word = rect(area.right() - 60.0, area.y, 44.0, area.h);
        if on {
            let light = self.palette.a.mix(WHITE, 0.25);
            for (r, strength) in [(10.0, 0.12), (7.5, 0.18), (5.5, 0.3)] {
                self.g.circle(at, r, light.alpha(strength));
            }
            self.g.circle(at, 3.6, light.mix(WHITE, 0.4));
        } else {
            self.g.ring(at, 3.2, 1.2, WHITE.alpha(if hovered { 0.9 } else { 0.5 }));
        }
        let ink = WHITE.alpha(if on || hovered { 1.0 } else { 0.5 });
        self.label(if on { "On" } else { "Off" }, 14.0, word, Align::Right, ink);
        clicked
    }

    /// `−  value  +` at the right end. Returns -1 or 1 when a side was clicked.
    pub fn stepper(&self, area: Rect, value: &str) -> i32 {
        const WIDE: f32 = 116.0;
        let area = rect(area.right() - WIDE, area.y, WIDE, area.h);
        self.label(value, 14.0, area, Align::Center, WHITE);
        let side = |x: f32, icon: fn(&Gfx, (f32, f32), Color)| {
            let (hovered, clicked) = self.hit(rect(x - 14.0, area.y, 28.0, area.h));
            icon(self.g, (x, area.center().1), WHITE.alpha(if hovered { 1.0 } else { 0.6 }));
            clicked
        };
        let less = side(area.x + 6.0, icons::minus);
        let more = side(area.right() - 5.0, icons::plus);
        i32::from(more) - i32::from(less)
    }

    /// Exclusive choices, the current one bright; returns the one that was clicked.
    pub fn segments(&self, area: Rect, options: &[&str], selected: usize) -> Option<usize> {
        const GAP: f32 = 16.0;
        let mut clicked = None;
        let mut right = area.right();
        for (i, option) in options.iter().enumerate().rev() {
            let w = self.g.text_width(option, Font::Regular, 14.0) + 1.0;
            let word = rect(right - w, area.y, w, area.h);
            right = word.x - GAP;
            let (hovered, click) = self.hit(word.inset_x(-GAP / 2.0));
            let ink = WHITE.alpha(if i == selected || hovered { 1.0 } else { 0.5 });
            self.label(option, 14.0, word, Align::Left, ink);
            if click {
                clicked = Some(i);
            }
        }
        clicked
    }

    /// Widths for the names of keys side by side, and how much smaller their text has to be.
    pub fn key_cells(&self, names: &[String], room: f32) -> (Vec<f32>, f32) {
        let width = |name: &String| self.g.text_width(name, Font::Regular, 14.0) + 11.0;
        share(room, 42.0, names.iter().map(width).collect())
    }
}

/// Splits `room` evenly, up to `most` each, except that whoever needs more gets it. When there is
/// not enough for all, everything shrinks by the factor that comes second.
fn share(room: f32, most: f32, needs: Vec<f32>) -> (Vec<f32>, f32) {
    let total: f32 = needs.iter().sum();
    if total > room {
        let scale = room / total;
        return (needs.into_iter().map(|need| need * scale).collect(), scale);
    }
    let mut even = most;
    // Those that need more than an even part leave less for the others, at most once each.
    for _ in 0..=needs.len() {
        let (wide, count) = needs
            .iter()
            .filter(|need| **need > even)
            .fold((0.0, 0), |(sum, count), need| (sum + need, count + 1));
        if count == needs.len() {
            break;
        }
        even = even.min((room - wide) / (needs.len() - count) as f32);
    }
    (needs.into_iter().map(|need| need.max(even)).collect(), 1.0)
}

#[cfg(test)]
mod tests {
    use super::share;

    #[test]
    fn long_key_names_take_room_from_the_short_ones() {
        // Four letters have room to spare.
        assert_eq!(share(280.0, 42.0, vec![20.0; 4]), (vec![42.0; 4], 1.0));
        // Seven with a long one in the middle fill the room exactly.
        let (widths, scale) = share(280.0, 42.0, vec![20.0, 20.0, 20.0, 50.0, 20.0, 20.0, 20.0]);
        assert_eq!((widths[3], scale), (50.0, 1.0));
        assert!((widths.iter().sum::<f32>() - 280.0).abs() < 0.01);
        assert!(widths[0] > 38.0);
        // Too many for the room: all shrink together.
        let (widths, scale) = share(280.0, 42.0, vec![20.0; 18]);
        assert!(scale < 1.0 && (widths.iter().sum::<f32>() - 280.0).abs() < 0.01);
        // Any mix of names stays inside.
        for long in 0..=9 {
            let needs: Vec<f32> = (0..9).map(|i| if i < long { 47.0 } else { 19.0 }).collect();
            let (widths, scale) = share(280.0, 42.0, needs.clone());
            assert!(widths.iter().sum::<f32>() <= 280.01);
            assert!(widths.iter().zip(needs).all(|(w, need)| *w >= need * scale - 0.01));
        }
    }
}

/// Small line drawings, so that no icon font is needed.
pub mod icons {
    use super::*;

    pub fn minus(g: &Gfx, (x, y): (f32, f32), c: Color) {
        g.line((x - 4.0, y), (x + 4.0, y), 1.6, c);
    }

    pub fn plus(g: &Gfx, (x, y): (f32, f32), c: Color) {
        minus(g, (x, y), c);
        g.line((x, y - 4.0), (x, y + 4.0), 1.6, c);
    }

    pub fn back(g: &Gfx, (x, y): (f32, f32), c: Color) {
        g.outline(&[(x + 2.6, y - 5.0), (x - 2.6, y), (x + 2.6, y + 5.0)], false, 1.8, c);
    }

    pub fn close(g: &Gfx, at: (f32, f32), c: Color) {
        cross(g, at, 4.0, c);
    }

    pub fn cross(g: &Gfx, (x, y): (f32, f32), s: f32, c: Color) {
        g.line((x - s, y - s), (x + s, y + s), 1.5, c);
        g.line((x - s, y + s), (x + s, y - s), 1.5, c);
    }

    pub fn play(g: &Gfx, (x, y): (f32, f32), s: f32, c: Color) {
        let x = x + s * 0.18;
        g.polygon(&[(x - s * 0.8, y - s), (x + s, y), (x - s * 0.8, y + s)], c);
    }

    pub fn pause(g: &Gfx, (x, y): (f32, f32), c: Color) {
        for dx in [-3.2, 3.2] {
            g.line((x + dx, y - 4.5), (x + dx, y + 4.5), 2.6, c);
        }
    }

    pub fn settings(g: &Gfx, (x, y): (f32, f32), c: Color) {
        for (dy, knob) in [(-3.5, 3.0), (3.5, -3.0)] {
            g.line((x - 7.0, y + dy), (x + 7.0, y + dy), 1.7, c);
            g.circle((x + knob, y + dy), 2.8, c);
        }
    }

    pub fn search(g: &Gfx, (x, y): (f32, f32), c: Color) {
        g.ring((x - 1.2, y - 1.2), 4.8, 1.7, c);
        g.line((x + 2.6, y + 2.6), (x + 6.2, y + 6.2), 1.7, c);
    }

    pub fn shuffle(g: &Gfx, (x, y): (f32, f32), c: Color) {
        let w = 1.6;
        for s in [-1.0, 1.0] {
            let path = [
                (x - 7.0, y - 3.8 * s),
                (x - 3.5, y - 3.8 * s),
                (x + 2.5, y + 3.8 * s),
                (x + 7.0, y + 3.8 * s),
            ];
            g.outline(&path, false, w, c);
            let tip = y + 3.8 * s;
            g.outline(&[(x + 4.8, tip - 2.4), (x + 7.4, tip), (x + 4.8, tip + 2.4)], false, w, c);
        }
    }

    /// A lightning bolt, for mods.
    pub fn bolt(g: &Gfx, (x, y): (f32, f32), c: Color) {
        let shape = [
            (x + 1.8, y - 7.5),
            (x - 5.2, y + 1.2),
            (x - 0.6, y + 1.2),
            (x - 1.8, y + 7.5),
            (x + 5.2, y - 1.6),
            (x + 0.6, y - 1.6),
        ];
        g.polygon(&shape, c);
    }

    /// Stacked sheets.
    pub fn skin(g: &Gfx, (x, y): (f32, f32), c: Color) {
        let top = [(x, y - 6.5), (x + 7.0, y - 2.3), (x, y + 1.9), (x - 7.0, y - 2.3)];
        g.outline(&top, true, 1.6, c);
        g.outline(&[(x - 7.0, y + 2.0), (x, y + 6.2), (x + 7.0, y + 2.0)], false, 1.6, c);
    }

    fn corners(g: &Gfx, (x, y): (f32, f32), c: Color, at: f32, arm: f32) {
        for (sx, sy) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
            let (cx, cy) = (x + at * sx, y + at * sy);
            g.outline(&[(cx - arm * sx, cy), (cx, cy), (cx, cy - arm * sy)], false, 1.7, c);
        }
    }

    pub fn expand(g: &Gfx, at: (f32, f32), c: Color) {
        corners(g, at, c, 5.5, 3.6);
    }

    /// Back to a window.
    pub fn shrink(g: &Gfx, at: (f32, f32), c: Color) {
        corners(g, at, c, 2.0, -4.0);
    }

    /// Fills up under the mouse.
    pub fn heart(g: &Gfx, (x, y): (f32, f32), full: bool, c: Color) {
        let shape: Vec<_> = (0..40)
            .map(|i| {
                let t = i as f32 / 40.0 * std::f32::consts::TAU;
                let up = 13.0 * t.cos()
                    - 5.0 * (2.0 * t).cos()
                    - 2.0 * (3.0 * t).cos()
                    - (4.0 * t).cos();
                (x + 16.0 * t.sin().powi(3) * 0.42, y - 1.0 - up * 0.42)
            })
            .collect();
        if full {
            g.polygon(&shape, c);
        }
        g.outline(&shape, true, 1.5, c);
    }

    /// Half-filled circle, for opacity.
    pub fn opacity(g: &Gfx, (x, y): (f32, f32), c: Color) {
        g.ring((x, y), 5.6, 1.5, c);
        g.clip(rect(x, y - 6.0, 6.0, 12.0), || g.circle((x, y), 5.6, c));
    }
}

/// Corner points of the slanted cards used in the song list.
pub fn slanted(area: Rect, slant: f32) -> [(f32, f32); 4] {
    [
        (area.x + slant, area.y),
        (area.right(), area.y),
        (area.right() - slant, area.bottom()),
        (area.x, area.bottom()),
    ]
}

/// The curve of notes along a map, lit up to `progress`.
pub fn density_curve(g: &Gfx, area: Rect, density: &[u8], palette: Palette, progress: f32) {
    if density.len() < 2 {
        return;
    }
    // Straight pieces between the values look like noise; rounding them shows the shape.
    let last = density.len() - 1;
    let value = |i: usize| f32::from(density[i.min(last)]) / 255.0;
    let points: Vec<_> = (0..=last * 3)
        .map(|i| {
            let (at, part) = (i / 3, (i % 3) as f32 / 3.0);
            let eased = part * part * (3.0 - 2.0 * part);
            let v = value(at) + (value(at + 1) - value(at)) * eased;
            (area.x + area.w * i as f32 / (last * 3) as f32, area.bottom() - v * (area.h - 2.0))
        })
        .collect();
    let paint = |alpha: f32| horizontal(area, palette.a.alpha(alpha), palette.b.alpha(alpha));
    if progress < 1.0 {
        g.outline(&points, false, 1.6, WHITE.alpha(0.3));
    }
    let done = rect(area.x - 2.0, area.y - 3.0, area.w * progress + 2.0, area.h + 6.0);
    g.clip(if progress < 1.0 { done } else { area.inset(-3.0) }, || {
        let mut shape = points.clone();
        shape.extend([(area.right(), area.bottom()), (area.x, area.bottom())]);
        g.polygon(&shape, paint(0.32));
        g.outline(&points, false, 2.1, paint(1.0));
    });
}

/// Difficulty colours, from calm blue to violet.
pub fn star_color(stars: f32) -> Color {
    const STEPS: [(f32, Color); 7] = [
        (0.0, rgb(0x4fa8ff)),
        (2.0, rgb(0x3fd0d8)),
        (3.0, rgb(0x5fd98a)),
        (4.0, rgb(0xf5a04a)),
        (5.0, rgb(0xf2618f)),
        (6.0, rgb(0xd35fe0)),
        (7.5, rgb(0x8f6bff)),
    ];
    let next = STEPS.partition_point(|s| s.0 <= stars).clamp(1, STEPS.len() - 1);
    let ((a, from), (b, to)) = (STEPS[next - 1], STEPS[next]);
    from.mix(to, ((stars - a) / (b - a)).clamp(0.0, 1.0))
}
