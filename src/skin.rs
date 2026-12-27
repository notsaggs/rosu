//! osu! skin folders: loading their images and sounds, and drawing a play with them.
//!
//! Loading happens in two steps because decoding is slow but may run on any thread, while
//! uploading to the graphics device is quick and may not.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::gfx::{Align, Color, Font, Gfx, Image, Rect, WHITE, rect};
use crate::library::read_limited;
use crate::loader::read_image;
use crate::palette::Palette;
use crate::playfield::{View, ease_out};
use crate::score::Judgement;
use crate::skin_ini::{BodyStyle, ManiaConfig, SkinIni, default_column_name};
use crate::theme::{Flip, Lanes, Theme};

/// Skin images are drawn for a 768-unit-tall screen, positions for a 480-unit one.
const PIXELS_PER_UNIT: f32 = 1.6;

/// Stands in for whatever a skin does not provide. osu! would use its own default skin here,
/// which is not ours to ship.
const FALLBACK: Theme = Theme::Glass;

/// Long-note bodies can be 32,000 pixels tall; the part near the tail is all that ever shows.
const MAX_IMAGE_HEIGHT: u32 = 8192;

/// All pictures of a skin together, for one key count.
const MAX_SKIN_BYTES: usize = 1 << 30;

pub struct RawImage {
    width: u32,
    height: u32,
    /// 2.0 for `@2x` images.
    density: f32,
    rgba: Vec<u8>,
}

/// Case-insensitive lookup of files by path relative to a folder.
pub struct FileIndex(HashMap<String, PathBuf>);

impl FileIndex {
    pub fn new(root: &Path) -> Self {
        fn walk(folder: &Path, prefix: &str, depth: u32, out: &mut HashMap<String, PathBuf>) {
            let Ok(items) = std::fs::read_dir(folder) else { return };
            for item in items.flatten() {
                let name = format!("{prefix}{}", item.file_name().to_string_lossy().to_lowercase());
                match item.file_type() {
                    Ok(t) if t.is_dir() && depth > 0 => {
                        walk(&item.path(), &format!("{name}/"), depth - 1, out);
                    }
                    Ok(t) if t.is_file() => {
                        out.insert(name, item.path());
                    }
                    _ => {}
                }
            }
        }
        let mut files = HashMap::new();
        walk(root, "", 5, &mut files);
        Self(files)
    }

    pub fn find(&self, name: &str, extensions: &[&str]) -> Option<&Path> {
        extensions.iter().find_map(|e| self.0.get(&format!("{name}.{e}"))).map(PathBuf::as_path)
    }

    pub fn sound(&self, name: &str) -> Option<&Path> {
        self.find(&name.to_lowercase(), &["wav", "ogg", "mp3"])
    }

    fn image(&self, name: &str) -> Option<RawImage> {
        [("@2x", 2.0), ("", 1.0)].into_iter().find_map(|(suffix, density)| {
            let path = self.find(&format!("{name}{suffix}"), &["png", "jpg", "jpeg"])?;
            let mut image = read_image(path)?.into_rgba8();
            if image.height() > MAX_IMAGE_HEIGHT {
                image = image::imageops::crop_imm(&image, 0, 0, image.width(), MAX_IMAGE_HEIGHT)
                    .to_image();
            }
            let (width, height) = image.dimensions();
            (width > 0 && height > 0).then(|| RawImage {
                width,
                height,
                density,
                rgba: image.into_raw(),
            })
        })
    }

    /// `name-0`, `name-1`… when present, otherwise the single `name`. Stops when `room`, which is
    /// in bytes, is used up.
    fn frames(&self, name: &str, room: &AtomicUsize) -> Vec<RawImage> {
        let image = |name: &str| {
            let image = self.image(name)?;
            let used = |left: usize| left.checked_sub(image.rgba.len());
            room.try_update(Ordering::Relaxed, Ordering::Relaxed, used).is_ok().then_some(image)
        };
        let frames: Vec<_> = (0..240).map_while(|i| image(&format!("{name}-{i}"))).collect();
        if frames.is_empty() { image(name).into_iter().collect() } else { frames }
    }
}

/// `skin.ini` values may use backslashes, any case, an extension or `@2x`.
fn normalize(name: &str) -> String {
    let name = name.trim().replace('\\', "/").to_lowercase();
    let name = [".png", ".jpg", ".jpeg"].iter().find_map(|e| name.strip_suffix(e)).unwrap_or(&name);
    name.trim_start_matches('/').replace("@2x", "")
}

/// A skin decoded into memory for one key count.
pub struct RawSkin {
    ini: SkinIni,
    config: ManiaConfig,
    /// Keyed by file name.
    images: HashMap<String, Vec<RawImage>>,
    /// Which file plays each role (`note0`, `key3D`, `hit300g`…).
    roles: HashMap<String, String>,
}

const HIT_NAMES: [&str; 6] = ["hit300g", "hit300", "hit200", "hit100", "hit50", "hit0"];

impl RawSkin {
    pub fn load(folder: &Path, keys: usize) -> Self {
        let files = FileIndex::new(folder);
        let ini = files
            .find("skin", &["ini"])
            .and_then(|p| read_limited(p, 1 << 20).ok())
            .map(|b| SkinIni::parse(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();
        let config = ini.mania(keys);

        // Role, skin.ini key, default file name.
        let mut wanted: Vec<(String, String, String)> = Vec::new();
        for column in 0..keys {
            let n = default_column_name(column, keys);
            for suffix in ["", "H", "T", "L"] {
                wanted.push((
                    format!("note{column}{suffix}"),
                    format!("NoteImage{column}{suffix}"),
                    format!("mania-note{n}{suffix}"),
                ));
            }
            for suffix in ["", "D"] {
                wanted.push((
                    format!("key{column}{suffix}"),
                    format!("KeyImage{column}{suffix}"),
                    format!("mania-key{n}{suffix}"),
                ));
            }
        }
        for (role, key, file) in [
            ("left", "StageLeft", "mania-stage-left"),
            ("right", "StageRight", "mania-stage-right"),
            ("bottom", "StageBottom", "mania-stage-bottom"),
            ("light", "StageLight", "mania-stage-light"),
            ("hint", "StageHint", "mania-stage-hint"),
            ("lightingN", "LightingN", "lightingN"),
            ("lightingL", "LightingL", "lightingL"),
        ] {
            wanted.push((role.into(), key.into(), file.into()));
        }
        for hit in HIT_NAMES {
            wanted.push((hit.into(), hit.into(), format!("mania-{hit}")));
        }
        let digits = ini.combo_prefix.clone().unwrap_or_else(|| "score".into());
        for d in 0..10 {
            wanted.push((format!("digit{d}"), String::new(), format!("{digits}-{d}")));
        }

        let roles: HashMap<String, String> = wanted
            .into_iter()
            .map(|(role, key, file)| (role, normalize(config.image(&key).unwrap_or(&file))))
            .collect();
        // Columns usually share files, and some are huge, so each is decoded only once.
        let mut names: Vec<(String, bool)> =
            roles.iter().map(|(role, name)| (name.clone(), !role.starts_with("digit"))).collect();
        names.sort();
        names.dedup_by(|a, b| a.0 == b.0);
        let queue = Mutex::new(names);
        let images = Mutex::new(HashMap::new());
        let room = AtomicUsize::new(MAX_SKIN_BYTES);
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(6));
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    loop {
                        let Some((name, animated)) = queue.lock().unwrap().pop() else { break };
                        let frames = if animated {
                            files.frames(&name, &room)
                        } else {
                            files.image(&name).into_iter().collect()
                        };
                        if !frames.is_empty() {
                            images.lock().unwrap().insert(name, frames);
                        }
                    }
                });
            }
        });
        Self { ini, config, images: images.into_inner().unwrap(), roles }
    }

    pub fn has_mania_art(&self) -> bool {
        self.roles.iter().any(|(role, name)| {
            (role.starts_with("note") || role.starts_with("key")) && self.images.contains_key(name)
        })
    }

    pub fn upload(self, g: &Gfx) -> SkinArt {
        let has_art = self.has_mania_art();
        let mut uploaded: HashMap<String, Rc<Sprite>> = HashMap::new();
        for (name, frames) in self.images {
            let frames: Vec<_> = frames
                .into_iter()
                .filter_map(|f| {
                    let image = g.image(f.width, f.height, &f.rgba).ok()?;
                    let scale = 1.0 / f.density / PIXELS_PER_UNIT;
                    Some(Frame { w: image.w * scale, h: image.h * scale, image })
                })
                .collect();
            if !frames.is_empty() {
                uploaded.insert(name, Rc::new(Sprite { frames }));
            }
        }
        let sprites = self
            .roles
            .into_iter()
            .filter_map(|(role, name)| Some((role, uploaded.get(&name)?.clone())))
            .collect();
        SkinArt { ini: self.ini, config: self.config, sprites, has_art }
    }
}

struct Frame {
    image: Image,
    /// Natural size in playfield units.
    w: f32,
    h: f32,
}

struct Sprite {
    frames: Vec<Frame>,
}

impl Sprite {
    fn looped(&self, clock_ms: f64, frame_ms: f64) -> &Frame {
        &self.frames[(clock_ms.max(0.0) / frame_ms) as usize % self.frames.len()]
    }

    /// `None` once the animation has played through.
    fn once(&self, age_ms: f32, frame_ms: f32) -> Option<&Frame> {
        if self.frames.len() == 1 {
            return self.frames.first();
        }
        self.frames.get((age_ms.max(0.0) / frame_ms) as usize)
    }

    /// osu! plays lighting over 170 ms, but never faster than 60 frames per second.
    fn lighting_ms(&self) -> f32 {
        (170.0 / self.frames.len() as f32).max(1000.0 / 60.0)
    }
}

/// A skin ready to be drawn, for one key count.
pub struct SkinArt {
    ini: SkinIni,
    config: ManiaConfig,
    sprites: HashMap<String, Rc<Sprite>>,
    has_art: bool,
}

/// Screen geometry of a skin's stage.
struct Stage {
    /// Screen units per playfield unit.
    unit: f32,
    /// Left edge and width of every column.
    columns: Vec<(f32, f32)>,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    hit: f32,
}

impl Stage {
    fn new(config: &ManiaConfig, area: Rect) -> Self {
        // Skins assume a full screen, where four columns are a narrow strip. Zoom in to use the
        // window's width, but not so far that the keys take over its height.
        let natural = area.h / 480.0;
        let unit = (area.w / config.total_width().max(1.0)).min(natural * 1.35);
        let width = config.total_width() * unit;
        let left = area.x + (area.w - width) / 2.0;
        let mut x = left;
        let columns = (0..config.keys)
            .map(|i| {
                let column = (x, config.column_width[i] * unit);
                x += column.1 + config.column_spacing.get(i).copied().unwrap_or(0.0) * unit;
                column
            })
            .collect();
        Self {
            unit,
            columns,
            left,
            right: left + width,
            top: area.y,
            bottom: area.bottom(),
            hit: area.bottom() - (480.0 - config.hit_position) * unit,
        }
    }

    fn y(&self, fraction: f32) -> f32 {
        self.hit - fraction * (self.hit - self.top)
    }
}

impl SkinArt {
    pub fn upside_down(&self) -> bool {
        self.config.upside_down
    }

    fn sprite(&self, role: &str) -> Option<&Sprite> {
        self.sprites.get(role).map(Rc::as_ref)
    }

    fn colour(&self, key: &str, default: Color) -> Color {
        self.config.colour(key).map_or(default, Color::from)
    }

    pub fn draw(&self, g: &Gfx, view: &View) {
        if !self.has_art {
            // The skin may still bring its own combo digits, which draw_hud shows.
            FALLBACK.draw(g, view, false);
            return;
        }
        let stage = Stage::new(&self.config, view.area);
        let flip = Flip::new(view);
        flip.apply(g, || {
            self.draw_stage(g, view, &stage);
            if self.config.keys_under_notes {
                self.draw_keys(g, view, &stage);
            }
            // Notes may be wider than their column.
            let spill = stage.unit * 20.0;
            let width = stage.right - stage.left + spill * 2.0;
            let lanes = rect(stage.left - spill, stage.top, width, stage.bottom - stage.top);
            view.covered(g, lanes, stage.hit, || self.draw_notes(g, view, &stage));
            if !self.config.keys_under_notes {
                self.draw_keys(g, view, &stage);
            }
            if let Some(frame) = self.sprite("bottom").map(|s| s.looped(view.clock, 1000.0 / 60.0))
            {
                let (w, h) = (frame.w * 1.6 * stage.unit, frame.h * 1.6 * stage.unit);
                let x = (stage.left + stage.right - w) / 2.0;
                g.draw_image(&frame.image, rect(x, stage.bottom - h, w, h), 1.0);
            }
            self.draw_lighting(g, view, &stage);
            if view.show_health {
                self.draw_health(g, view, &stage);
            }
        });
    }

    fn draw_stage(&self, g: &Gfx, view: &View, s: &Stage) {
        let height = s.bottom - s.top;
        for (i, &(x, w)) in s.columns.iter().enumerate() {
            let color = self.colour(&format!("Colour{}", i + 1), Color::from([0, 0, 0, 255]));
            // The player's opacity replaces the solid black most skins ask for.
            g.fill(rect(x, s.top, w, height), color.alpha(view.opacity));
        }

        let hint = self.sprite("hint").map(|p| p.looped(view.clock, 1000.0 / 60.0));
        if let Some(frame) = hint {
            let h = frame.h * 0.9 * s.unit;
            let area = rect(s.left, s.hit - h / 2.0, s.right - s.left, h);
            g.draw_image(&frame.image, area, 1.0);
        }
        if self.config.judgement_line {
            let color = opaque_if_zero(self.colour("ColourJudgementLine", WHITE));
            let area = rect(s.left, s.hit - 0.5, s.right - s.left, 1.0);
            g.fill(area, color.alpha(0.9));
        }

        if self.config.barline_height > 0.0 {
            let color = self.colour("ColourBarline", WHITE);
            let h = (self.config.barline_height * s.unit / PIXELS_PER_UNIT).max(1.0);
            for bar in view.visible_bars() {
                let area = rect(s.left, s.y(bar) - h, s.right - s.left, h);
                g.fill(area, color.alpha(0.6));
            }
        }

        let line = self.colour("ColourColumnLine", WHITE);
        for (i, width) in self.config.column_line_width.iter().enumerate() {
            let x = match s.columns.get(i) {
                Some(column) => column.0,
                None => s.right,
            };
            let w = width * 0.74 / PIXELS_PER_UNIT * s.unit;
            if w > 0.0 {
                g.fill(
                    rect(x - if i == s.columns.len() { w } else { 0.0 }, s.top, w, s.hit - s.top),
                    line,
                );
            }
        }

        if let Some(light) = self.sprite("light") {
            let frame = light.looped(view.clock, f64::from(1000.0 / self.config.light_fps));
            let bottom = s.bottom - (480.0 - self.config.light_position) * s.unit;
            for (i, &(x, w)) in s.columns.iter().enumerate() {
                let glow = view.key_glow(i, 250.0);
                if glow > 0.0 {
                    let h = frame.h * s.unit * glow;
                    let color = self.colour(&format!("ColourLight{}", i + 1), WHITE);
                    let color = opaque_if_zero(color).alpha(glow);
                    let area = rect(x, bottom - h, w, h);
                    if color.r + color.g + color.b >= 2.99 {
                        g.draw_image(&frame.image, area, color.a);
                    } else {
                        g.draw_image_tinted(&frame.image, area, color);
                    }
                }
            }
        }

        for (role, right_side) in [("left", false), ("right", true)] {
            if let Some(frame) = self.sprite(role).and_then(|p| p.frames.first()) {
                let w = frame.w * s.unit;
                let x = if right_side { s.right } else { s.left - w };
                g.draw_image(&frame.image, rect(x, s.top, w, height), 1.0);
            }
        }
    }

    fn draw_keys(&self, g: &Gfx, view: &View, s: &Stage) {
        for (i, &(x, w)) in s.columns.iter().enumerate() {
            // osu! keeps the pressed image up a little longer so that quick taps are visible.
            let down = view.game.keys_down[i] || view.since(view.columns[i].released) < 80.0;
            let pressed = down.then(|| self.sprite(&format!("key{i}D"))).flatten();
            let Some(sprite) = pressed.or_else(|| self.sprite(&format!("key{i}"))) else {
                let lanes = self.lanes(s, i, view.palette);
                FALLBACK.draw_receptor(g, &lanes, 0, view.key_glow(i, 180.0));
                continue;
            };
            let frame = sprite.looped(view.clock, 1000.0 / 60.0);
            let h = frame.h * s.unit;
            g.draw_image(&frame.image, rect(x, s.bottom - h, w, h), 1.0);
        }
    }

    /// One column of the stage, in the terms the built-in themes use.
    fn lanes(&self, s: &Stage, column: usize, palette: Palette) -> Lanes {
        let (left, width) = s.columns[column];
        // Each lane is drawn as a stage of its own, so it has to be told its colour.
        let color = FALLBACK.color(column, s.columns.len(), palette);
        let palette = Palette { a: color, b: color };
        let (top, hit, bottom) = (s.top, s.hit, s.bottom);
        Lanes { left, column: width, count: 1, top, hit, bottom, palette }
    }

    /// Screen height of a note image once it is fitted to its column.
    fn note_height(&self, frame: &Frame, s: &Stage) -> f32 {
        let narrowest = || self.config.column_width.iter().copied().fold(f32::MAX, f32::min);
        let width = Some(self.config.note_height_scale_width).filter(|w| *w > 0.0);
        frame.h / frame.w * width.unwrap_or_else(narrowest) * s.unit
    }

    fn draw_notes(&self, g: &Gfx, view: &View, s: &Stage) {
        let animated = 1000.0 / 60.0;
        for note in view.visible_notes() {
            let i = note.column;
            let (x, w) = s.columns[i];
            let opacity = if note.missed { 0.35 } else { 1.0 };
            let y = s.y(note.head);
            let plain = self.sprite(&format!("note{i}"));
            let head = if note.tail.is_some() {
                self.sprite(&format!("note{i}H")).or(plain)
            } else {
                plain
            };
            let Some(head) = head.map(|p| p.looped(view.clock, animated)) else {
                let lanes = self.lanes(s, i, view.palette);
                let tail = note.tail.map(|t| s.y(t));
                FALLBACK.draw_note(g, &lanes, 0, y, tail, opacity, note.held);
                continue;
            };
            // Notes sit on the judgement line with their bottom edge.
            let head_h = self.note_height(head, s);

            if let Some(tail_y) = note.tail.map(|t| s.y(t)) {
                let tail = self
                    .sprite(&format!("note{i}T"))
                    .or_else(|| self.sprite(&format!("note{i}H")))
                    .or(plain)
                    .map(|p| p.looped(view.clock, animated));
                let tail_h = tail.map_or(0.0, |t| self.note_height(t, s));
                let top = tail_y - tail_h / 2.0;
                let bottom = y - head_h / 2.0;
                if bottom > top
                    && let Some(body) = self.sprite(&format!("note{i}L"))
                {
                    let clock = if note.held { view.clock } else { 0.0 };
                    let frame = body.looped(clock, 30.0);
                    self.draw_body(g, frame, rect(x, top, w, bottom - top), s, opacity);
                }
                if let Some(tail) = tail {
                    // Tails are the same picture turned upside down.
                    let area = rect(x, tail_y, w, -tail_h);
                    draw_flipped(g, &tail.image, area, opacity);
                }
            }
            g.draw_image(&head.image, rect(x, y - head_h, w, head_h), opacity);
        }
    }

    fn draw_body(&self, g: &Gfx, frame: &Frame, area: Rect, s: &Stage, opacity: f32) {
        let image = &frame.image;
        if self.ini.body_style(&self.config) == BodyStyle::Stretch {
            g.draw_image(image, area, opacity);
            return;
        }
        // Drawn at its natural scale downwards from the tail; the end of the image repeats.
        let scale = area.w / image.w;
        let natural = image.h * scale;
        // Tiny patterns would need thousands of copies; stretching looks the same.
        if natural < 12.0 {
            g.draw_image(image, area, opacity);
            return;
        }
        // Only what is on screen: the tail of a long note can be any distance above it.
        let above = (s.top - area.y).max(0.0);
        let mut y = if above > 0.0 { s.top - above % natural } else { area.y };
        let bottom = area.bottom().min(s.bottom);
        while y < bottom {
            let h = natural.min(area.bottom() - y);
            let part = rect(0.0, 0.0, image.w, h / scale);
            g.draw_image_part(image, part, rect(area.x, y, area.w, h), opacity);
            y += natural;
        }
    }

    fn draw_lighting(&self, g: &Gfx, view: &View, s: &Stage) {
        // Before version 2.5 lighting ignored the column width.
        let scale = |custom: f32, column: usize| {
            if !self.ini.at_least(2.5) {
                1.0
            } else if custom > 0.0 {
                custom / 30.0
            } else {
                self.config.column_width[column] / 30.0
            }
        };
        let draw = |frame: &Frame, column: usize, scale: f32, opacity: f32| {
            let (x, w) = s.columns[column];
            let (fw, fh) = (frame.w * scale * s.unit, frame.h * scale * s.unit);
            let area = rect(x + (w - fw) / 2.0, s.hit - fh / 2.0, fw, fh);
            g.additive(|| g.draw_image(&frame.image, area, opacity));
        };
        for (i, times) in view.columns.iter().enumerate() {
            if let Some(sprite) = self.sprite("lightingN") {
                let age = view.since(times.hit);
                let opacity = if age < 80.0 { age / 80.0 } else { 1.0 - (age - 80.0) / 120.0 };
                if (0.0..200.0).contains(&age)
                    && let Some(frame) = sprite.once(age, sprite.lighting_ms())
                {
                    draw(frame, i, scale(self.config.lighting_n_width[i], i), opacity);
                }
            }
        }
        if let Some(sprite) = self.sprite("lightingL") {
            for note in view.visible_notes().iter().filter(|n| n.held) {
                let i = note.column;
                let age = view.since(view.columns[i].hold_started);
                let frame = sprite.looped(f64::from(age), f64::from(sprite.lighting_ms()));
                let opacity = (age / 80.0).clamp(0.0, 1.0);
                draw(frame, i, scale(self.config.lighting_l_width[i], i), opacity);
            }
        }
    }

    fn draw_health(&self, g: &Gfx, view: &View, s: &Stage) {
        let height = (s.hit - s.top) * 0.42;
        let bar = rect((s.right + 5.0).min(view.area.right() - 6.0), s.hit - height, 4.0, height);
        let level = height * view.game.score.health as f32;
        g.fill_round(bar, 2.0, Color::from([0, 0, 0, 120]));
        g.fill_round(rect(bar.x, bar.bottom() - level, bar.w, level), 2.0, WHITE.alpha(0.85));
    }

    pub fn draw_hud(&self, g: &Gfx, view: &View) {
        let a = view.area;
        let (unit, center) = if self.has_art {
            let s = Stage::new(&self.config, a);
            (s.unit, (s.left + s.right) / 2.0)
        } else {
            (a.h / 480.0, a.center().0)
        };
        let place = |position: f32| {
            let y = a.y + position / 480.0 * a.h;
            if view.upwards { a.y + a.bottom() - y } else { y }
        };
        let score = &view.game.score;

        let y = place(self.config.combo_position);
        if score.combo > 0 {
            let stretch = 1.0 + 0.4 * (1.0 - ease_out(view.since(view.combo_changed) / 300.0));
            self.draw_number(g, score.combo, (center, y), unit, stretch, WHITE);
        }
        if let Some((combo, at)) = view.combo_break {
            let t = view.since(at) / 200.0;
            if t < 1.0 {
                let color = self.colour("ColourBreak", Color::from([255, 0, 0, 255]));
                let zoom = unit * (1.0 + 3.0 * t);
                self.draw_number(g, combo, (center, y), zoom, 1.0, color.alpha(0.8 * (1.0 - t)));
            }
        }

        if let Some((j, at)) = view.judgement {
            let age = view.since(at);
            let y = place(self.config.score_position);
            match self.sprite(HIT_NAMES[j as usize]) {
                Some(sprite) => {
                    let frame = sprite.once(age, 50.0).or(sprite.frames.last());
                    let zoom = judgement_zoom(j, age) * unit;
                    let opacity =
                        (age / 20.0).min(1.0) * (1.0 - (age - 180.0) / 40.0).clamp(0.0, 1.0);
                    if let Some(frame) = frame {
                        let (w, h) = (frame.w * zoom, frame.h * zoom);
                        let area = rect(center - w / 2.0, y - h / 2.0, w, h);
                        g.draw_image(&frame.image, area, opacity);
                    }
                }
                None => {
                    let fade = (1.0 - (age - 220.0) / 180.0).clamp(0.0, 1.0);
                    let color = crate::theme::judgement_color(j).alpha(fade);
                    let area = rect(center - 100.0, y - 20.0, 200.0, 40.0);
                    g.text_shadowed(
                        j.label(),
                        Font::Numbers,
                        22.0,
                        area,
                        Align::Center,
                        color,
                        fade,
                    );
                }
            }
        }
    }

    fn draw_number(
        &self,
        g: &Gfx,
        n: u32,
        (x, y): (f32, f32),
        unit: f32,
        stretch: f32,
        color: Color,
    ) {
        let text = n.to_string();
        let digits: Option<Vec<&Frame>> = text
            .chars()
            .map(|c| self.sprite(&format!("digit{c}")).and_then(|s| s.frames.first()))
            .collect();
        let Some(digits) = digits else {
            let size = 24.0 * unit;
            let area = rect(x - 200.0, y - size, 400.0, size * 2.0);
            g.text_shadowed(&text, Font::Numbers, size, area, Align::Center, color, color.a);
            return;
        };
        let overlap = self.ini.combo_overlap / PIXELS_PER_UNIT;
        let width: f32 = digits.iter().map(|d| d.w - overlap).sum::<f32>() + overlap;
        let mut left = x - width * unit / 2.0;
        for digit in digits {
            let h = digit.h * unit * stretch;
            let area = rect(left, y - h / 2.0, digit.w * unit, h);
            if color.r + color.g + color.b >= 2.99 {
                g.draw_image(&digit.image, area, color.a);
            } else {
                g.draw_image_tinted(&digit.image, area, color);
            }
            left += (digit.w - overlap) * unit;
        }
    }
}

/// osu!'s judgement pop: a quick bounce that settles slightly smaller.
fn judgement_zoom(j: Judgement, age: f32) -> f32 {
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t.clamp(0.0, 1.0);
    match j {
        Judgement::Miss => lerp(1.2, 1.0, ease_out(age / 100.0)),
        _ if age < 40.0 => lerp(0.8, 1.0, age / 40.0),
        _ if age < 180.0 => lerp(0.85, 0.7, (age - 40.0) / 40.0),
        _ => lerp(0.7, 0.4, ((age - 180.0) / 40.0).powi(2)),
    }
}

/// Some skins write an alpha of 0 where osu! ignores alpha altogether.
fn opaque_if_zero(c: Color) -> Color {
    if c.a == 0.0 { Color { a: 1.0, ..c } } else { c }
}

/// Draws an image mirrored vertically; `area.h` is negative, growing up from `area.y`.
fn draw_flipped(g: &Gfx, image: &Image, area: Rect, opacity: f32) {
    use windows_numerics::{Matrix3x2, Vector2};
    let (y, h) = (area.y + area.h, -area.h);
    let center = Vector2 { x: 0.0, y: y + h / 2.0 };
    g.with_transform(Matrix3x2::scale_around(1.0, -1.0, center), || {
        g.draw_image(image, rect(area.x, y, area.w, h), opacity);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_image_names() {
        assert_eq!(normalize("Mania\\Keys\\LeftD"), "mania/keys/leftd");
        assert_eq!(normalize(" 4k/note@2x.PNG "), "4k/note");
        assert_eq!(normalize("1"), "1");
    }

    #[test]
    fn stage_fits_the_window() {
        let config = ManiaConfig::new(4);
        for (w, h) in [(200.0, 400.0), (420.0, 700.0), (1000.0, 700.0)] {
            let s = Stage::new(&config, rect(10.0, 20.0, w, h));
            assert!(s.left >= 10.0 && s.right <= 10.0 + w + 0.01);
            assert!(s.hit > 20.0 + h * 0.6 && s.hit < 20.0 + h);
            assert_eq!(s.columns.len(), 4);
            assert_eq!(s.y(1.0), 20.0);
        }
    }
}
