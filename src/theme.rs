//! The built-in skins. They are drawn with shapes instead of images, so they stay sharp at any
//! window size, and most of them take their colours from the song's cover.

use std::f32::consts::{PI, TAU};

use windows_numerics::{Matrix3x2, Vector2};

use crate::gfx::{
    Align, BLACK, Color, Font, Gfx, Paint, Rect, WHITE, horizontal, rect, rgb, vertical,
    vertical_stops,
};
use crate::palette::Palette;
use crate::playfield::{View, ease_out};
use crate::score::Judgement;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    /// Soft capsules of light in the colours of the cover.
    Aura,
    /// Polished metal with a coloured gem.
    Glass,
    /// Neon rings with starbursts.
    Rings,
    /// Dance-game arrows.
    Arrow,
}

/// Column positions and the receptor line, in the same units as the view.
#[derive(Clone, Debug)]
pub struct Lanes {
    pub left: f32,
    pub column: f32,
    pub count: usize,
    pub top: f32,
    pub hit: f32,
    pub bottom: f32,
    pub palette: Palette,
}

impl Lanes {
    pub fn center(&self, column: usize) -> f32 {
        self.left + self.column * (column as f32 + 0.5)
    }

    fn right(&self) -> f32 {
        self.left + self.column * self.count as f32
    }

    fn y(&self, fraction: f32) -> f32 {
        self.hit - fraction * (self.hit - self.top)
    }
}

/// Light over a lane while its key is down. It has no edges: it fades out upwards, below the
/// receptor and towards both sides.
fn draw_beam(g: &Gfx, l: &Lanes, x: f32, color: Color) {
    const LAYERS: usize = 9;
    let reach = (l.hit - l.top) * 0.6;
    let below = (l.bottom - l.hit).min(l.column * 0.75);
    let height = reach + below;
    let peak = (reach - l.column * 0.12) / height;
    for i in 0..LAYERS {
        // Ever narrower layers add up to a soft profile across the lane.
        let inset = l.column * 0.3 * (i as f32 + 0.5) / LAYERS as f32;
        let area = rect(x + inset, l.hit - reach, l.column - inset * 2.0, height);
        let light = |alpha: f32| color.alpha(color.a * alpha / LAYERS as f32);
        let stops =
            [(0.0, light(0.0)), (peak * 0.6, light(0.14)), (peak, light(0.5)), (1.0, light(0.0))];
        g.fill(area, vertical_stops(area, stops));
    }
}

pub fn judgement_color(j: Judgement) -> Color {
    match j {
        Judgement::Max => rgb(0x9fe8ff),
        Judgement::Perfect => rgb(0xffe08a),
        Judgement::Great => rgb(0x8be28b),
        Judgement::Good => rgb(0x7fb2ff),
        Judgement::Bad => rgb(0xc99bff),
        Judgement::Miss => rgb(0xff6b7a),
    }
}

impl Theme {
    pub const ALL: [Theme; 4] = [Self::Aura, Self::Glass, Self::Rings, Self::Arrow];

    pub fn name(self) -> &'static str {
        ["Aura", "Glass", "Rings", "Arrow"][self as usize]
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }

    pub fn color(self, column: usize, keys: usize, palette: Palette) -> Color {
        let edge = column.min(keys - 1 - column);
        let middle = keys % 2 == 1 && column == keys / 2;
        match self {
            Self::Arrow if middle => rgb(0xffe08a),
            Self::Arrow => [rgb(0xff6fae), rgb(0x5cc8ff), rgb(0x7fe07a), rgb(0xffa04d)][column % 4],
            _ if middle => palette.a.mix(palette.b, 0.5).mix(WHITE, 0.6),
            _ => [palette.a, palette.b][edge % 2],
        }
    }

    pub fn lanes(self, view: &View) -> Lanes {
        let a = view.area;
        let keys = view.keys() as f32;
        let margin = (a.w * 0.045).clamp(4.0, 20.0);
        // On wide windows the lanes stay a comfortable size and sit in the middle.
        let column = ((a.w - margin * 2.0) / keys).min((a.h * 0.17).max(24.0));
        let foot = match self {
            Self::Aura | Self::Glass => column * 0.5 + a.h * 0.055,
            Self::Rings | Self::Arrow => column * 0.55 + a.h * 0.03,
        };
        Lanes {
            left: a.x + (a.w - column * keys) / 2.0,
            column,
            count: view.keys(),
            top: a.y,
            hit: a.bottom() - foot,
            bottom: a.bottom(),
            palette: view.palette,
        }
    }

    pub fn draw(self, g: &Gfx, view: &View, combo: bool) {
        let lanes = self.lanes(view);
        let flip = Flip::new(view);
        flip.apply(g, || self.draw_stage(g, view, &lanes));
        // Behind the notes, so that it never hides one.
        if combo {
            self.draw_combo(g, view, &lanes, &flip);
        }
        flip.apply(g, || {
            let width = lanes.right() - lanes.left;
            let area = rect(lanes.left, lanes.top, width, lanes.bottom - lanes.top);
            let notes = view.visible_notes();
            view.covered(g, area, lanes.hit, || {
                for note in &notes {
                    let opacity = if note.missed { 0.3 } else { 1.0 };
                    let head = lanes.y(note.head);
                    let tail = note.tail.map(|t| lanes.y(t));
                    self.draw_note(g, &lanes, note.column, head, tail, opacity, note.held);
                }
            });
            for column in 0..lanes.count {
                let holding = notes.iter().any(|n| n.column == column && n.held);
                self.draw_effects(g, view, &lanes, column, holding);
            }
        });
        for column in 0..lanes.count {
            self.draw_label(g, view, &lanes, column, &flip);
        }
    }

    pub fn draw_stage(self, g: &Gfx, view: &View, l: &Lanes) {
        for bar in view.visible_bars() {
            let y = l.y(bar);
            g.fill(rect(l.left, y, l.right() - l.left, 1.0), WHITE.alpha(0.09 * (1.0 - bar)));
        }
        for column in 0..l.count {
            let color = self.color(column, l.count, l.palette);
            let x = l.left + l.column * column as f32;
            let glow = view.key_glow(column, 220.0);
            if glow > 0.0 {
                draw_beam(g, l, x, color.alpha(glow));
            }
            if column > 0 && self != Self::Aura {
                let line = rect(x - 0.5, l.top, 1.0, l.bottom - l.top);
                g.fill(line, vertical(line, WHITE.alpha(0.0), WHITE.alpha(0.24)));
            }
            self.draw_receptor(g, l, column, glow);
        }
    }

    pub fn draw_receptor(self, g: &Gfx, l: &Lanes, column: usize, glow: f32) {
        let color = self.color(column, l.count, l.palette);
        let (x, w) = (l.center(column), l.column);
        match self {
            Self::Aura => {
                let shape = capsule(x, l.hit, w * 0.84, w * 0.22);
                g.fill_round(shape, shape.h / 2.0, WHITE.alpha(0.1 + 0.5 * glow));
                let edge = color.mix(WHITE, 0.5).alpha(0.55 + 0.45 * glow);
                g.stroke_round(shape, shape.h / 2.0, (w * 0.016).max(1.0), edge);
            }
            Self::Glass => {
                let shape = capsule(x, l.hit, w * 0.9, w * 0.3);
                g.fill_round(shape, shape.h / 2.0, rgb(0x080a10).alpha(0.5 - 0.3 * glow));
                let edge = vertical(shape, WHITE.alpha(0.95), WHITE.alpha(0.45));
                g.stroke_round(shape, shape.h / 2.0, (w * 0.02).max(1.2), edge);
            }
            Self::Rings => {
                let r = w * 0.41;
                g.circle((x, l.hit), r * 0.77, rgb(0x0a0b12).alpha(0.7 - 0.5 * glow));
                // Outer ring in four segments, thin complete ring inside.
                let bright = color.mix(WHITE, 0.25 + 0.6 * glow);
                for quarter in 0..4 {
                    let start = TAU / 4.0 * quarter as f32 + 0.14;
                    let sweep = TAU / 4.0 - 0.28;
                    arc(g, (x, l.hit), r, start, sweep, w * 0.09, color.alpha(0.22));
                    arc(g, (x, l.hit), r, start, sweep, w * 0.043, bright);
                }
                g.ring((x, l.hit), r * 0.77, (w * 0.013).max(1.0), WHITE.alpha(0.5 + 0.5 * glow));
            }
            Self::Arrow => {
                let size = w * (0.42 - 0.03 * glow);
                let fill = rgb(0x0a0b12).alpha(0.45).mix(color.alpha(0.6), glow);
                let direction = turn(column, l.count);
                let edge = Some(WHITE.alpha(0.75));
                arrow(g, (x, l.hit), size, direction, Some(fill.into()), edge);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_note(
        self,
        g: &Gfx,
        l: &Lanes,
        column: usize,
        head: f32,
        tail: Option<f32>,
        opacity: f32,
        held: bool,
    ) {
        let color = self.color(column, l.count, l.palette).alpha(opacity);
        let white = WHITE.alpha(opacity);
        let (x, w) = (l.center(column), l.column);
        let limit = l.top - w;
        if let Some(tail) = tail {
            let width = w * [0.74, 0.72, 0.42, 0.44][self as usize];
            let top = tail.max(limit).min(head);
            let body = rect(x - width / 2.0, top, width, head - top);
            let radius =
                [w * 0.12, w * 0.1, width / 2.0, w * 0.06][self as usize].min(body.h / 2.0);
            let line = (w * 0.016).max(1.0);
            match self {
                Self::Glass => {
                    // A tube: bright at the sides, clear in the middle.
                    let side = color.mix(white, 0.7).alpha(0.7);
                    let core = color.alpha(if held { 0.6 } else { 0.3 });
                    let across = [(0.0, side), (0.16, core), (0.84, core), (1.0, side)];
                    let (from, to) = ((body.x, body.y), (body.right(), body.y));
                    g.fill_round(body, radius, Paint::Stops(from, to, across));
                    g.stroke_round(body, radius, line, white.alpha(0.45));
                }
                _ => {
                    let near = color.alpha(if held { 0.82 } else { 0.55 });
                    g.fill_round(body, radius, vertical(body, color.alpha(0.12), near));
                    let bright = color.mix(white, 0.5);
                    let edge = vertical(body, bright.alpha(0.25), bright);
                    g.stroke_round(body, radius, line * 1.2, edge);
                }
            }
        }
        self.draw_head(g, column, l.count, (x, head), w, color);
    }

    fn draw_head(
        self,
        g: &Gfx,
        column: usize,
        count: usize,
        (x, y): (f32, f32),
        w: f32,
        color: Color,
    ) {
        let white = WHITE.alpha(color.a);
        match self {
            Self::Aura => {
                let shape = capsule(x, y, w * 0.84, w * 0.225);
                let radius = shape.h / 2.0;
                g.halo(shape, radius, w * 0.2, color);
                let stops =
                    [(0.0, white), (0.45, color.mix(white, 0.55)), (1.0, color), (1.0, color)];
                g.fill_round(shape, radius, vertical_stops(shape, stops));
            }
            Self::Glass => {
                let shape = capsule(x, y, w * 0.9, w * 0.3);
                let radius = shape.h / 2.0;
                g.halo(
                    rect(shape.x, shape.y + w * 0.03, shape.w, shape.h),
                    radius,
                    w * 0.08,
                    BLACK.alpha(color.a),
                );
                let steel = |v: u32| rgb(v).alpha(color.a);
                let shell =
                    [(0.0, white), (0.32, steel(0xdfe4ec)), (0.55, steel(0x98a1b2)), (1.0, white)];
                g.fill_round(shape, radius, vertical_stops(shape, shell));
                let gem = rect(shape.x + w * 0.11, y - w * 0.08, shape.w - w * 0.22, w * 0.16);
                let light = color.mix(white, 0.5);
                let fill =
                    [(0.0, light), (0.5, color), (1.0, color.mix(white, 0.35)), (1.0, light)];
                g.fill_round(gem, gem.h / 2.0, vertical_stops(gem, fill));
                g.stroke_round(gem, gem.h / 2.0, 1.0, BLACK.alpha(0.3 * color.a));
                let shine = rect(gem.x + w * 0.05, gem.y + w * 0.02, gem.w - w * 0.1, w * 0.045);
                g.fill_round(shine, shine.h / 2.0, white.alpha(0.6));
            }
            Self::Rings => {
                let r = w * 0.31;
                g.additive(|| g.glow((x, y), r * 1.9, 1.0, color.alpha(0.7)));
                let fill = Paint::Radial((x, y), r, color.mix(white, 0.3), color.alpha(0.6));
                g.circle((x, y), r, fill);
                let core = Paint::Radial((x, y), r * 0.45, white, white.alpha(0.0));
                g.circle((x, y), r * 0.45, core);
                g.ring((x, y), r, w * 0.045, color.mix(white, 0.62));
                g.ring((x, y), r * 0.57, (w * 0.017).max(1.0), white.alpha(0.8));
            }
            Self::Arrow => {
                let (from, to) = ((x - w * 0.4, y - w * 0.4), (x + w * 0.4, y + w * 0.4));
                let fill = Paint::Linear(from, to, color.mix(white, 0.45), color);
                arrow(g, (x, y), w * 0.42, turn(column, count), Some(fill), Some(white));
            }
        }
    }

    fn draw_effects(self, g: &Gfx, view: &View, l: &Lanes, column: usize, holding: bool) {
        const LIFE: f32 = 420.0;
        let color = self.color(column, l.count, l.palette);
        let (x, w) = (l.center(column), l.column);
        let age = if holding {
            ((view.clock + column as f64 * 140.0) % f64::from(LIFE)) as f32
        } else {
            view.since(view.columns[column].hit)
        };
        if !(0.0..LIFE).contains(&age) {
            return;
        }
        // Holding keeps a steady, slightly flickering light.
        let light = if holding {
            0.75 + 0.2 * (view.clock as f32 / 28.0 % TAU).sin()
        } else {
            (1.0 - age / 260.0).max(0.0)
        };
        // Changes with every hit, so that no two bursts look the same.
        let seed = if holding {
            (view.clock / f64::from(LIFE)).floor() as f32
        } else {
            (view.columns[column].hit % 1000.0) as f32
        } + column as f32 * 17.0;
        let random = |n: f32| ((n * 12.9898 + seed * 78.233).sin() * 43758.547).fract().abs();
        g.additive(|| {
            let at = (x, l.hit);
            match self {
                Self::Aura | Self::Arrow => g.glow(at, w * 1.2, 0.6, color.alpha(light)),
                Self::Glass => {
                    g.glow(at, w * 1.05, 0.75, color.alpha(light));
                    g.glow(at, w * 0.7, 0.28, WHITE.alpha(light));
                }
                Self::Rings => {
                    g.glow(at, w * 1.15, 1.0, color.alpha(light));
                    let bright = color.mix(WHITE, 0.8).alpha(0.9 * light);
                    for ray in 0..4 {
                        let length = w * if ray % 2 == 0 { 1.1 } else { 0.7 } * (0.5 + 0.5 * light);
                        let (sin, cos) = (PI / 4.0 * ray as f32).sin_cos();
                        for side in [-1.0, 1.0] {
                            let tip = (x + cos * length * side, l.hit + sin * length * side);
                            let paint = Paint::Linear(at, tip, bright, color.alpha(0.0));
                            g.line(at, tip, (w * 0.03).max(1.0), paint);
                        }
                    }
                }
            }
            let progress = 1.0 - (1.0 - age / LIFE).powi(3);
            let fade = 1.0 - age / LIFE;
            for i in 0..11 {
                let n = i as f32;
                let angle = -PI * (0.06 + 0.88 * random(n));
                let (sin, cos) = angle.sin_cos();
                let reach = w * (0.26 + (0.35 + 0.5 * random(n * 3.7 + 1.0)) * progress);
                let length = w * (0.04 + 0.2 * (1.0 - progress));
                let drop = w * 0.16 * progress * progress;
                let tip = (x + cos * reach * 1.1, l.hit + sin * reach * 0.9 + drop);
                let end = (tip.0 - cos * length, tip.1 - sin * length);
                let width = w * (0.01 + 0.02 * fade * random(n * 9.0 + 2.0));
                g.line(tip, end, width.max(0.8), color.mix(WHITE, 0.6).alpha(fade));
            }
        });
    }

    fn draw_label(self, g: &Gfx, view: &View, l: &Lanes, column: usize, flip: &Flip) {
        let Some(label) = view.key_labels.get(column) else { return };
        let x = l.center(column);
        let glow = view.key_glow(column, 220.0);
        let (center, size, font) = match self {
            Self::Aura | Self::Glass => {
                ((l.hit + l.bottom) / 2.0 + l.column * 0.05, l.column * 0.2, Font::Display)
            }
            Self::Rings => (l.hit, l.column * 0.25, Font::Condensed),
            // The arrow itself says which key it is.
            Self::Arrow => return,
        };
        // Long key names shrink instead of spilling into the next lane.
        let size = size.min(l.column * 1.1 / label.chars().count().max(1) as f32).min(28.0);
        let area = rect(x - l.column / 2.0, flip.y(center) - size, l.column, size * 2.0);
        g.text(label, font, size, area, Align::Center, WHITE.alpha(0.65 + 0.35 * glow));
    }

    fn draw_combo(self, g: &Gfx, view: &View, l: &Lanes, flip: &Flip) {
        let a = view.area;
        let unit = (l.column * l.count as f32 / 390.0).min(a.h / 700.0);
        let center = (l.left + l.right()) / 2.0;
        // The same place on screen for both scroll directions: away from the receptors.
        let y = flip.y(a.y + a.h * 0.39);
        let line = |dy: f32, size: f32| {
            rect(center - 220.0 * unit, y + (dy - size) * unit, 440.0 * unit, size * 2.0 * unit)
        };
        let score = &view.game.score;
        let Palette { a: first, b: second } = l.palette;
        if score.combo > 0 {
            let pop = 1.0 + 0.09 * (1.0 - view.since(view.combo_changed) / 110.0).clamp(0.0, 1.0);
            let (font, size) = match self {
                Self::Aura => (Font::Light, 90.0),
                Self::Glass => (Font::Display, 82.0),
                _ => (Font::Condensed, 96.0),
            };
            let area = line(0.0, size);
            let ink = rect(area.x, y - size * 0.38 * unit, area.w, size * 0.76 * unit);
            let paint = match self {
                Self::Aura | Self::Arrow => WHITE.into(),
                Self::Glass => vertical(ink, WHITE, first.mix(WHITE, 0.35)),
                Self::Rings => {
                    let middle = (0.55, first.mix(WHITE, 0.5));
                    vertical_stops(ink, [(0.0, WHITE), middle, (1.0, second), (1.0, second)])
                }
            };
            let text = score.combo.to_string();
            g.text_shadowed(&text, font, size * pop * unit, area, Align::Center, paint, 0.5);
        }
        if let Some((combo, at)) = view.combo_break {
            let t = view.since(at) / 320.0;
            if (0.0..1.0).contains(&t) && combo >= 10 {
                let size = 90.0 * (1.0 + 0.5 * ease_out(t));
                let color = judgement_color(Judgement::Miss).alpha(0.7 * (1.0 - t));
                let text = combo.to_string();
                g.text(&text, Font::Light, size * unit, line(0.0, size), Align::Center, color);
            }
        }
        if let Some((j, at)) = view.judgement {
            let t = view.since(at);
            let fade = (1.0 - (t - 320.0) / 240.0).clamp(0.0, 1.0);
            let size = 22.0 + 4.0 * (1.0 - ease_out(t / 90.0));
            let color = match j {
                Judgement::Max => first.mix(WHITE, 0.45),
                _ => judgement_color(j),
            };
            let area = line(66.0, size);
            let color = color.alpha(fade);
            g.text_shadowed(
                j.label(),
                Font::Display,
                size * unit,
                area,
                Align::Center,
                color,
                0.5 * fade,
            );
        }
    }
}

/// What is left before failing: a line along the bottom edge that turns red when it runs out.
pub fn health_line(g: &Gfx, view: &View, bar: Rect) {
    if !view.show_health {
        return;
    }
    let health = view.game.score.health as f32;
    let danger = (1.0 - health / 0.35).clamp(0.0, 1.0);
    let red = judgement_color(Judgement::Miss);
    let Palette { a, b } = view.palette;
    let radius = bar.h / 2.0;
    g.fill_round(bar, radius, WHITE.alpha(0.14));
    let level = rect(bar.x, bar.y, bar.w * health, bar.h);
    g.fill_round(level, radius, horizontal(bar, a.mix(red, danger), b.mix(red, danger)));
}

/// Mirrors the playfield for upward scrolling; text is drawn outside it so it stays readable.
pub struct Flip {
    area: Rect,
    upwards: bool,
}

impl Flip {
    pub fn new(view: &View) -> Self {
        Self { area: view.area, upwards: view.upwards }
    }

    pub fn apply(&self, g: &Gfx, draw: impl FnOnce()) {
        if !self.upwards {
            return draw();
        }
        let center = Vector2 { x: 0.0, y: self.area.center().1 };
        g.with_transform(Matrix3x2::scale_around(1.0, -1.0, center), draw);
    }

    /// Where a vertical position ends up on screen.
    pub fn y(&self, y: f32) -> f32 {
        if self.upwards { self.area.y + self.area.bottom() - y } else { y }
    }
}

fn capsule(x: f32, y: f32, w: f32, h: f32) -> Rect {
    rect(x - w / 2.0, y - h / 2.0, w, h)
}

fn arc(g: &Gfx, (x, y): (f32, f32), r: f32, start: f32, sweep: f32, width: f32, color: Color) {
    let points: Vec<_> = (0..=10)
        .map(|i| {
            let (sin, cos) = (start + sweep * i as f32 / 10.0).sin_cos();
            (x + cos * r, y + sin * r)
        })
        .collect();
    g.outline(&points, false, width, color);
}

/// Quarter turns clockwise from "up"; `None` is a diamond for the middle key.
fn turn(column: usize, keys: usize) -> Option<f32> {
    if keys % 2 == 1 && column == keys / 2 {
        return None;
    }
    let column = if keys % 2 == 1 && column > keys / 2 { column - 1 } else { column };
    // Left, down, up, right.
    Some([-PI / 2.0, PI, 0.0, PI / 2.0][column % 4])
}

fn arrow(
    g: &Gfx,
    (x, y): (f32, f32),
    size: f32,
    turn: Option<f32>,
    fill: Option<Paint>,
    edge: Option<Color>,
) {
    const UP: [(f32, f32); 7] = [
        (0.0, -1.0),
        (0.95, 0.0),
        (0.42, 0.0),
        (0.42, 0.9),
        (-0.42, 0.9),
        (-0.42, 0.0),
        (-0.95, 0.0),
    ];
    const DIAMOND: [(f32, f32); 4] = [(0.0, -0.85), (0.85, 0.0), (0.0, 0.85), (-0.85, 0.0)];
    let (sin, cos) = turn.unwrap_or(0.0).sin_cos();
    let shape: &[_] = if turn.is_some() { &UP } else { &DIAMOND };
    let points: Vec<_> = shape
        .iter()
        .map(|&(px, py)| (x + (px * cos - py * sin) * size, y + (px * sin + py * cos) * size))
        .collect();
    if let Some(fill) = fill {
        g.polygon(&points, fill);
    }
    if let Some(edge) = edge {
        g.outline(&points, true, (size * 0.08).max(1.2), edge);
    }
}

pub fn thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_000_000), "1,000,000");
    }

    #[test]
    fn every_theme_covers_every_key_count() {
        for theme in Theme::ALL {
            assert_eq!(Theme::from_name(theme.name()), Some(theme));
            for keys in 1..=18 {
                for column in 0..keys {
                    theme.color(column, keys, Palette::default());
                    turn(column, keys);
                }
            }
        }
    }
}
