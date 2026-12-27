//! What each screen looks like.
//!
//! The window version ("Aura") is laid out in logical units from whatever size the window has: a
//! small one shows only the selected song, a tall one adds the list below, a wide one puts it
//! beside. The two full-screen layouts use coordinates of a screen 1032 units tall.

use std::time::Instant;

use crate::app::{App, Overlay, RESTART_KEY, Screen, side};
use crate::config::{Direction, FrameRate, Layout, Sort};
use crate::gfx::{Align, BLACK, Color, Font, Rect, WHITE, rect, rgb, vertical, vertical_stops};
use crate::library::Entry;
use crate::mods::Mods;
use crate::palette::Palette;
use crate::play::{Play, State};
use crate::playfield::ease_out;
use crate::score::{Judgement, Rank};
use crate::theme::{Lanes, Theme, health_line, judgement_color, thousands};
use crate::ui::{GOLD, INK, MUTED, Ui, density_curve, icons, slanted, star_color};
use crate::window::{Cursor, key_name};

const RADIUS: f32 = 28.0;
/// The app's own colours, top and bottom of its logo.
const VIOLET: (Color, Color) = (rgb(0xbe78ff), rgb(0x623ede));
/// Height of the block with everything about the selected song.
const INFO: f32 = 178.0;
const ROW: f32 = 62.0;
/// Height of an option in the menu beside the game.
const LINE: f32 = 38.0;
/// How many options each menu has.
const SETTINGS: usize = 17;
/// Room for the heart under the words of the menu.
const SUPPORT: f32 = 44.0;
const MODS: usize = 12;
/// What each frame rate is good for.
const FRAME_RATES: [&str; 4] = [
    "The least work for your PC",
    "As many frames as your screen shows",
    "Less delay in songs, more work for your PC",
    "The least delay in songs, the most work",
];

enum Action {
    None,
    Pause,
    Resume,
    Retry,
    TakeOver,
    Back,
    ApplyOffset(f64),
}

impl App {
    /// `size` is the whole canvas; in full-screen layouts the window shows only a part of it.
    pub fn draw_screen(&mut self, ui: &Ui, size: (f32, f32), region: Rect, now: Instant) {
        // The screen is moved out while it draws, so that it can call back into the app.
        match std::mem::replace(&mut self.screen, Screen::Select) {
            Screen::Select => match self.config.layout {
                Layout::Window => self.draw_aura(ui, region, now),
                Layout::Dock => self.draw_dock(ui, size),
                Layout::Blades => self.draw_blades(ui, size),
            },
            Screen::Play(play) => {
                let action = self.draw_play(ui, &play, size, region, now);
                self.screen = Screen::Play(play);
                self.perform(action);
            }
            Screen::Results(play) => {
                let action = self.draw_results(ui, &play, region, now);
                self.screen = Screen::Results(play);
                self.perform(action);
            }
        }
        let progress = self.restart_progress(now);
        if progress > 0.0 && !matches!(self.screen, Screen::Select) {
            // Between the combo and the receptors, where nothing else is written.
            let x = region.center().0;
            let y = region.y + region.h * if self.upwards() { 0.34 } else { 0.66 };
            // Quick taps of the key show next to nothing.
            let shown = (progress * 3.0).min(1.0);
            let text = rect(x - 120.0, y - 26.0, 240.0, 30.0);
            let ink = WHITE.alpha(shown);
            ui.g.text_shadowed("Restarting", Font::Regular, 17.0, text, Align::Center, ink, shown);
            let track = rect(x - 60.0, y + 10.0, 120.0, 2.0);
            ui.g.fill_round(track.inset(-0.5), 1.5, BLACK.alpha(0.35 * shown));
            ui.g.fill_round(track, 1.0, WHITE.alpha(0.22 * shown));
            let done = rect(track.x, track.y, track.w * ease_out(progress), track.h);
            ui.g.fill_round(done, 1.0, ink);
        }
    }

    /// The logo that greets while the songs load: letters fall into a disc like notes, and a
    /// ripple leaves it with the last one.
    pub fn draw_intro(&self, ui: &Ui, area: Rect, t: f32, shown: f32) {
        const LANDS: [f32; 4] = [0.62, 0.86, 0.5, 0.74];
        const LAST: f32 = 0.86;
        let ramp = |from: f32, time: f32| ((t - from) / time).clamp(0.0, 1.0);
        let r = (area.w * 0.2).min(area.h * 0.17).min(92.0);
        let center = area.center();
        // It grows a little past its size, and every note that lands gives it a push.
        let enter = ramp(0.0, 0.42);
        let grown = 1.0 + 2.2 * (enter - 1.0).powi(3) + 1.2 * (enter - 1.0).powi(2);
        let push: f32 =
            LANDS.iter().map(|at| if t > *at { (-(t - at) * 11.0).exp() } else { 0.0 }).sum();
        let scale = grown * (1.0 + 0.025 * push) * (1.0 + 0.12 * (1.0 - shown));
        let opacity = shown * ramp(0.0, 0.2);

        let ripple = ramp(LAST, 0.75);
        if ripple > 0.0 && ripple < 1.0 {
            let far = r * (1.0 + 1.1 * ease_out(ripple));
            let ink = VIOLET.0.mix(WHITE, 0.4).alpha(0.7 * (1.0 - ripple).powi(2) * shown);
            ui.g.ring(center, far, 2.5 * (1.0 - ripple) + 0.5, ink);
        }
        ui.g.faded(area.inset(-60.0), opacity, || {
            let falls = LANDS.map(|at| ((at - t) * 3.4).max(0.0));
            self.draw_logo(ui, center, r * scale, falls);
        });
    }

    /// The logo of the intro. `falls` is how far above its place each letter still is, in radii.
    fn draw_logo(&self, ui: &Ui, (x, y): (f32, f32), r: f32, falls: [f32; 4]) {
        const TRIANGLES: [(f32, f32, f32); 6] = [
            (-0.55, 0.35, 0.42),
            (0.5, 0.55, 0.5),
            (0.05, -0.45, 0.36),
            (-0.75, -0.2, 0.26),
            (0.62, -0.25, 0.3),
            (-0.12, 0.75, 0.3),
        ];
        // Size of a letter, the space between two and the width of a stroke.
        const LETTER: (f32, f32) = (0.262, 0.42);
        const GAP: f32 = 0.142;
        const STROKE: f32 = 0.1;
        let at = |dx: f32, dy: f32| (x + dx * r, y + dy * r);
        let disc = rect(x - r * 0.97, y - r * 0.97, r * 1.94, r * 1.94);
        ui.g.halo(disc, r, r * 0.4, VIOLET.1);
        ui.g.circle((x, y), r * 0.97, vertical(disc, VIOLET.0, VIOLET.1));
        ui.g.clip_round(disc, r * 0.97, || {
            for (dx, dy, s) in TRIANGLES {
                let corners = [at(dx, dy - s), at(dx + s, dy + s * 0.7), at(dx - s, dy + s * 0.7)];
                ui.g.polygon(&corners, WHITE.alpha(0.09));
            }
            let (w, h) = LETTER;
            let left = -(w * 4.0 + GAP * 3.0) / 2.0;
            for (i, (letter, fall)) in lettering().into_iter().zip(falls).enumerate() {
                let (left, top) = (left + (w + GAP) * i as f32, -h / 2.0 - fall);
                // The light behind a falling note, gone soon after it lands.
                let glow = (fall * 2.5).min(1.0) * 0.5;
                if glow > 0.0 {
                    let (tx, ty) = at(left - STROKE / 2.0, top - 0.7);
                    let trail = rect(tx, ty, r * (w + STROKE), r * 0.7);
                    ui.g.fill(trail, vertical(trail, WHITE.alpha(0.0), WHITE.alpha(glow)));
                }
                for line in letter {
                    let line: Vec<_> =
                        line.into_iter().map(|(px, py)| at(left + px * w, top + py * h)).collect();
                    ui.g.outline(&line, false, STROKE * r, WHITE);
                }
            }
        });
        ui.g.ring((x, y), r * 0.95, r * 0.1, WHITE);
    }

    /// The menu beside the game. At rest it is a line of light; near the mouse it shows three words,
    /// and each of them opens its options. Nothing has a frame: a shade that fades into the desktop
    /// keeps the text readable.
    pub fn draw_side(&mut self, ui: &Ui, area: Rect) {
        let (open, words) = (ease_out(self.side.open), ease_out(self.side.words));
        let (right, wide) = (self.side.right, self.side.wide);
        let line = if wide {
            area.w / 2.0
        } else if right {
            self.side.line_at
        } else {
            area.w - self.side.line_at
        };
        let middle = area.center().1;
        let beside = |w: f32, h: f32| {
            let x = if right { line + side::GAP } else { line - side::GAP - w };
            rect(x, middle - h / 2.0, w, h)
        };
        let names = beside(170.0, 156.0 + SUPPORT);
        let sheet = match wide {
            true => {
                let half = side::COLUMN + side::COLUMN_GAP;
                rect(line - half, 80.0, half * 2.0, area.h - 160.0)
            }
            false => beside(side::CONTENT, (area.h - 160.0).max(200.0)),
        };

        let strength = open.max(words) * 0.95;
        if strength > 0.0 {
            let under = if self.side.open > 0.0 { sheet } else { names };
            // Dark up to the game, unless there is nothing of the game next to it.
            let part = (self.side.line_at - side::LINE_AT) / side::LEAD;
            let edge = if wide { under.x + 14.0 } else { side::SPREAD * (2.0 * part - 1.0) };
            let far = if right { under.right() } else { area.w - under.x };
            let far = far - if wide { 14.0 } else { 36.0 };
            let x = if right { edge } else { area.w - far };
            let core = rect(x, under.y + 52.0, far - edge, under.h - 104.0);
            let ink = rgb(0x07080e).mix(ui.palette.a, 0.05);
            ui.g.shade(core, 26.0, side::SPREAD, ink.alpha(strength));
        }

        let length = 110.0 + 100.0 * words * (1.0 - open) + (area.h * 0.8 - 110.0) * open;
        if wide {
            let options = sheet.h - side::WIDE_HEADER;
            let y = sheet.bottom() - options / 2.0;
            self.draw_line(ui, (line, y), (options + 24.0) * open);
        } else {
            self.draw_line(ui, (line, middle), length);
        }

        if words > 0.0 && self.side.open < 1.0 {
            ui.g.faded(area, words * (1.0 - open), || self.draw_words(ui, names, 1.0 - words));
        }
        if self.side.open > 0.0 {
            // On the way out it no longer takes clicks.
            let inert = ui.inert();
            let ui = if self.overlay == Overlay::None { &inert } else { ui };
            let away = 14.0 * (1.0 - open);
            let (dx, dy) = if wide { (0.0, away) } else { (-away, 0.0) };
            let sheet = rect(sheet.x + dx, sheet.y + dy, sheet.w, sheet.h);
            self.side.tick_to = None;
            self.side.hint = "";
            ui.g.faded(area, open, || match self.panel {
                Overlay::Skins => self.draw_skins(ui, sheet),
                Overlay::Mods => self.draw_mods(ui, sheet),
                _ => self.draw_settings(ui, sheet),
            });
            let (y, shown) = self.side.tick;
            let light = ui.palette.a.mix(WHITE, 0.3);
            for (r, glow) in [(11.0, 0.1), (8.0, 0.18), (5.5, 0.35)] {
                ui.g.circle((line, y), r, light.alpha(glow * shown * open));
            }
            ui.g.circle((line, y), 3.6, WHITE.alpha(shown * open));
        }
    }

    fn draw_line(&self, ui: &Ui, (x, y): (f32, f32), length: f32) {
        let a = ui.palette.a;
        let shown = self.side.line.max(self.side.open);
        let stroke = |wide: f32, top: Color, bottom: Color| {
            let area = rect(x - wide / 2.0, y - length / 2.0, wide, length);
            let ends = [
                (0.0, top.alpha(0.0)),
                (0.3, top.alpha(top.a * shown)),
                (0.7, bottom.alpha(bottom.a * shown)),
                (1.0, bottom.alpha(0.0)),
            ];
            ui.g.fill_round(area, wide / 2.0, vertical_stops(area, ends));
        };
        // The dark one keeps it visible on a white page.
        stroke(5.0, INK.alpha(0.6), INK.alpha(0.6));
        for (wide, glow) in [(16.0, 0.07), (10.0, 0.12), (6.0, 0.2)] {
            stroke(wide, a.alpha(glow), a.alpha(glow));
        }
        stroke(2.0, WHITE, a.mix(WHITE, 0.35));
    }

    fn draw_words(&mut self, ui: &Ui, area: Rect, away: f32) {
        let cell = (area.h - SUPPORT) / 3.0;
        let (side, align) = if self.side.right { (1.0, Align::Left) } else { (-1.0, Align::Right) };
        let words =
            [("Settings", Overlay::Settings), ("Mods", Overlay::Mods), ("Skins", Overlay::Skins)];
        for (i, (word, overlay)) in words.into_iter().enumerate() {
            let line = rect(area.x, area.y + cell * i as f32, area.w, cell);
            let (hovered, clicked) = ui.hit(line);
            let by = (if hovered { 6.0 } else { 0.0 } - 12.0 * away) * side;
            let place = rect(line.x + by, line.y, line.w, line.h);
            let ink = WHITE.alpha(if hovered { 1.0 } else { 0.72 });
            ui.g.text_shadowed(word, Font::Light, 30.0, place, align, ink, 1.0);
            // The mods that are on, next to the word.
            let codes = self.mod_codes().join(" ");
            if overlay == Overlay::Mods && !codes.is_empty() {
                let past = (ui.g.text_width(word, Font::Light, 30.0) + 14.0) * side;
                let place = rect(place.x + past, place.y + 4.0, place.w, place.h);
                let ink = ui.palette.a.mix(WHITE, 0.4);
                ui.g.text_shadowed(&codes, Font::Semibold, 13.0, place, align, ink, 1.0);
            }
            if clicked {
                self.toggle(overlay);
            }
        }
        let by = -12.0 * away * side;
        let line = rect(area.x + by, area.bottom() - SUPPORT + 14.0, area.w, 30.0);
        self.draw_support(ui, line, align);
    }

    /// A heart that leads to the page of whoever made this.
    fn draw_support(&mut self, ui: &Ui, area: Rect, align: Align) {
        const SIZE: f32 = 15.0;
        const HEART: f32 = 24.0;
        let w = HEART + ui.g.text_width("Support", Font::Regular, SIZE) + 1.0;
        let x = if align == Align::Left { area.x + 1.0 } else { area.right() - w };
        let place = rect(x, area.y, w, area.h);
        let (hovered, clicked) = ui.hit(place.inset_x(-8.0));
        let ink = WHITE.alpha(if hovered { 1.0 } else { 0.6 });
        let heart = if hovered { ui.palette.b.mix(WHITE, 0.35) } else { ink };
        icons::heart(ui.g, (place.x + 7.5, place.center().1), hovered, heart);
        let word = rect(place.x + HEART, place.y, w, place.h);
        ui.g.text_shadowed("Support", Font::Regular, SIZE, word, Align::Left, ink, 1.0);
        if clicked {
            self.open_support();
        }
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::None => {}
            Action::Pause => self.pause(),
            Action::Resume => self.resume(),
            Action::Retry => self.retry(),
            Action::TakeOver => self.take_over(),
            Action::Back => self.back_to_songs(),
            Action::ApplyOffset(mean) => self.apply_suggested_offset(mean),
        }
    }

    /// The body of the window: dark glass tinted by the song.
    fn draw_glass(&self, ui: &Ui, area: Rect, opacity: f32) {
        let Palette { a, b } = ui.palette;
        let (top, bottom) = (rgb(0x0c0d14).mix(a, 0.14), rgb(0x0b0b12).mix(b, 0.16));
        ui.g.fill_round(area, RADIUS, vertical(area, top.alpha(opacity), bottom.alpha(opacity)));
    }

    fn draw_rim(&self, ui: &Ui, area: Rect) {
        let edge = vertical(area, WHITE.alpha(0.28), ui.palette.a.mix(WHITE, 0.4).alpha(0.22));
        ui.g.stroke_round(area.inset(0.5), RADIUS, 1.0, edge);
    }

    /// The selected song's picture, fading out towards the bottom.
    fn draw_art(&mut self, ui: &Ui, window: Rect, area: Rect, now: Instant) {
        let current = self.selected_entry().and_then(Entry::background_path);
        if self.art.0 != current {
            // Wait for the new picture, so that one song dissolves into the next.
            let ready = current.is_none() || self.full_cover(current.clone()).is_some();
            if ready || now.saturating_duration_since(self.art.1).as_millis() > 900 {
                let old = std::mem::replace(&mut self.art, (current, now));
                self.old_art = old.0;
            }
        }
        let shown = now.saturating_duration_since(self.art.1).as_secs_f32() / 0.35;
        let old = self.old_art.clone().and_then(|p| self.full_cover(Some(p)));
        let new = self.full_cover(self.art.0.clone());
        ui.g.clip_round(window, RADIUS, || {
            ui.g.masked(area, [(0.0, 1.0), (0.45, 1.0), (0.75, 0.55), (1.0, 0.0)], || {
                if let Some(old) = old.filter(|_| shown < 1.0) {
                    ui.g.draw_cover(&old, area, 0.4, 1.0);
                }
                if let Some(new) = new {
                    ui.g.draw_cover(&new, area, 0.4, ease_out(shown));
                }
            });
            // Keeps the text readable on bright pictures.
            let shade = rect(area.x, area.y + area.h * 0.35, area.w, area.h * 0.65);
            let dark = rgb(0x07070c);
            let stops = [
                (0.0, dark.alpha(0.0)),
                (0.5, dark.alpha(0.55)),
                (0.8, dark.alpha(0.45)),
                (1.0, dark.alpha(0.0)),
            ];
            ui.g.fill(shade, vertical_stops(shade, stops));
        });
    }

    // ----- Aura: song select ---------------------------------------------------------------------

    fn draw_aura(&mut self, ui: &Ui, area: Rect, now: Instant) {
        self.draw_glass(ui, area, 0.3 + 0.7 * self.config.opacity);
        let wide = area.w > area.h * 1.1 && area.w > 560.0;
        if wide {
            let split = (area.w * 0.48).min(520.0);
            let art = rect(area.x, area.y, split, area.h);
            self.draw_art(ui, area, art, now);
            self.draw_top_bar(ui, area);
            self.wheel_selects(ui, art);
            let info = rect(area.x + 26.0, area.bottom() - INFO - 20.0, split - 46.0, INFO);
            self.draw_info(ui, info);
            let list = rect(area.x + split, area.y + 64.0, area.w - split, area.h - 64.0 - 62.0);
            self.draw_list(ui, list);
            self.draw_foot(ui, rect(area.x + split, area.bottom() - 54.0, area.w - split, 38.0));
        } else {
            let room_for_list = area.h >= 560.0;
            let bottom = if room_for_list {
                (area.h * 0.58).clamp(300.0, area.w * 1.2).min(area.h - 66.0 - ROW * 2.0)
            } else {
                area.h - 62.0
            };
            let art = rect(area.x, area.y, area.w, (bottom + 10.0).min(area.h));
            self.draw_art(ui, area, art, now);
            self.draw_top_bar(ui, area);
            let info = rect(area.x + 26.0, area.y + bottom - INFO, area.w - 52.0, INFO);
            self.draw_info(ui, info);
            if room_for_list {
                self.wheel_selects(ui, rect(area.x, area.y, area.w, bottom));
                let top = area.y + bottom + 10.0;
                self.draw_list(ui, rect(area.x, top, area.w, area.bottom() - 60.0 - top));
            } else {
                self.wheel_selects(ui, area);
            }
            self.draw_foot(ui, rect(area.x, area.bottom() - 54.0, area.w, 38.0));
        }
        self.draw_rim(ui, area);
    }

    fn wheel_selects(&mut self, ui: &Ui, area: Rect) {
        if ui.hovered(area) && ui.pointer.wheel != 0.0 {
            self.move_selection(-ui.pointer.wheel.signum() as i64);
        }
    }

    fn draw_top_bar(&mut self, ui: &Ui, area: Rect) {
        let y = area.y + 35.0;
        let mut x = area.right() - 18.0 - 19.0;
        let mut next = || {
            let at = (x, y);
            x -= 44.0;
            at
        };
        if ui.disc(next(), 38.0, true, icons::close) {
            self.close();
        }
        if ui.disc(next(), 38.0, true, icons::minus) {
            self.minimize();
        }
        if ui.disc(next(), 38.0, true, icons::expand) {
            self.toggle_full_screen();
        }
        if area.w > 380.0 && ui.disc(next(), 38.0, true, icons::shuffle) {
            self.select_random();
        }
        let left = area.x + 18.0;
        let search = rect(left, y - 19.0, x + 19.0 - left, 38.0);
        ui.g.fill_round(search, 19.0, INK.alpha(0.48));
        self.draw_search(ui, search);
    }

    /// Search text with the key-count filter at its right end.
    fn draw_search(&mut self, ui: &Ui, area: Rect) {
        icons::search(ui.g, (area.x + 20.0, area.center().1), WHITE.alpha(0.85));
        let filter = match self.config.key_filter {
            0 => "All".into(),
            k => format!("{k}K"),
        };
        let button = rect(area.right() - 47.0, area.y + 5.0, 42.0, area.h - 10.0);
        if ui.button(&filter, button, false) {
            self.cycle_keys();
        }
        let mut text = rect(area.x + 35.0, area.y, button.x - area.x - 40.0, area.h);
        if !self.search.is_empty() {
            let clear = (text.right() - 10.0, area.center().1);
            text.w -= 24.0;
            if ui.disc(clear, 22.0, false, |g, at, c| icons::cross(g, at, 3.2, c)) {
                self.clear_search();
            }
        }
        let field = rect(area.x, area.y, text.right() - area.x, area.h);
        let (hovered, _) = ui.hit(field);
        if hovered {
            ui.cursor.set(Cursor::Text);
        }
        if ui.pointer.pressed {
            self.searching = hovered;
        }
        if self.searching {
            let ring = ui.palette.a.mix(WHITE, 0.4);
            ui.g.stroke_round(area.inset(0.8), area.h / 2.0, 1.6, ring);
        }
        let mut end = text.x;
        if self.search.is_empty() {
            let hint = match (self.searching, text.w > 120.0) {
                (true, true) => "Type a title or artist".into(),
                (true, false) => "Type here".into(),
                (false, true) => {
                    format!("Search {} songs", thousands(self.shown.len() as u32))
                }
                (false, false) => "Search".into(),
            };
            let strength = if self.searching { 0.5 } else { 0.78 };
            let hint_area = rect(text.x + 3.0, text.y, text.w - 3.0, text.h);
            ui.g.text(&hint, Font::Regular, 13.5, hint_area, Align::Left, WHITE.alpha(strength));
        } else {
            ui.g.text(&self.search, Font::Regular, 13.5, text, Align::Left, WHITE);
            end += ui.g.text_width(&self.search, Font::Regular, 13.5).min(text.w) + 1.0;
        }
        if self.searching && self.caret() {
            ui.g.fill(rect(end, area.center().1 - 8.5, 1.5, 17.0), WHITE);
        }
    }

    fn draw_info(&mut self, ui: &Ui, area: Rect) {
        let Some(entry) = self.selected_entry().cloned() else {
            self.draw_empty(ui, area);
            return;
        };
        let play = 72.0;
        let center = (area.right() - play / 2.0, area.y + 34.0);
        if ui.play_disc(center, play, !self.loading()) {
            self.play_selected();
        }
        let width = area.w - play - 16.0;
        let size = fit(ui, &entry.title, Font::Display, 33.0, 20.0, width);
        let title = rect(area.x, area.y - 4.0, width, 46.0);
        ui.g.text_shadowed(&entry.title, Font::Display, size, title, Align::Left, WHITE, 0.8);
        let artist = rect(area.x, area.y + 42.0, width, 22.0);
        ui.label(&entry.artist, 15.5, artist, Align::Left, WHITE.alpha(0.88));

        self.draw_difficulties(ui, rect(area.x, area.y + 74.0, area.w, 27.0), false);
        self.draw_facts(ui, rect(area.x, area.y + 108.0, area.w, 20.0), &entry);
        let curve = rect(area.x, area.y + 135.0, area.w, 38.0);
        density_curve(ui.g, curve, &entry.density, ui.palette, 1.0);
    }

    fn draw_facts(&self, ui: &Ui, area: Rect, entry: &Entry) {
        let text = |text: &str, align, color| {
            ui.g.text(text, Font::Regular, 13.5, area, align, color);
        };
        let rate = self.config.mods.rate();
        text(&format!("{:.0} BPM", f64::from(entry.bpm) * rate), Align::Left, WHITE.alpha(0.86));
        text(&clock(entry.length_ms / rate), Align::Center, WHITE.alpha(0.86));
        match self.scores.get(&entry.hash) {
            Some(best) => {
                let line = format!("{} {:.2}%", best.rank.label(), best.accuracy * 100.0);
                ui.g.text(&line, Font::Semibold, 13.5, area, Align::Right, rank_color(best.rank));
            }
            None => {
                text(&format!("{} notes", thousands(entry.notes)), Align::Right, WHITE.alpha(0.86))
            }
        }
    }

    /// One pill per difficulty; the selected one spells out its name.
    fn draw_difficulties(&mut self, ui: &Ui, area: Rect, centered: bool) {
        let Some(group) = self.shown.get(self.selected).cloned() else { return };
        const GAP: f32 = 6.0;
        let size = 13.0;
        let pills: Vec<_> = group
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let entry = &self.entries[*e];
                let stars = format!("{:.1}", entry.stars);
                let text = if i == self.difficulty {
                    let keys = if self.config.key_filter == 0 {
                        format!(" {}K", entry.keys)
                    } else {
                        String::new()
                    };
                    format!("{:.2}{keys}  {}", entry.stars, entry.version)
                } else {
                    stars
                };
                let width = ui.g.text_width(&text, Font::Semibold, size) + 21.0;
                (text, width.min(area.w * 0.75), entry.stars)
            })
            .collect();
        let total = pills.iter().map(|p| p.1 + GAP).sum::<f32>() - GAP;
        let before: f32 = pills[..self.difficulty].iter().map(|p| p.1 + GAP).sum();
        let mut x = if total <= area.w {
            if centered { area.x + (area.w - total) / 2.0 } else { area.x }
        } else {
            // Too many to show: keep the selected one in view.
            let middle = before + pills[self.difficulty].1 / 2.0;
            area.x - (middle - area.w / 2.0).clamp(0.0, total - area.w)
        };
        let mut chosen = None;
        ui.g.clip(area.inset(-0.5), || {
            for (i, (text, width, stars)) in pills.iter().enumerate() {
                let pill = rect(x, area.y, *width, area.h);
                x += width + GAP;
                if pill.right() < area.x || pill.x > area.right() {
                    continue;
                }
                let color = star_color(*stars);
                let selected = i == self.difficulty;
                let (hovered, clicked) = ui.hit(pill);
                let (fill, ink) = if selected {
                    (color.mix(WHITE, 0.25), INK)
                } else {
                    (
                        INK.mix(color, 0.35).alpha(if hovered { 0.95 } else { 0.72 }),
                        color.mix(WHITE, 0.55),
                    )
                };
                ui.g.fill_round(pill, pill.h / 2.0, fill);
                ui.g.text(text, Font::Semibold, size, pill.inset_x(8.0), Align::Center, ink);
                if clicked {
                    chosen = Some(i);
                }
            }
        });
        if let Some(i) = chosen {
            self.select_difficulty(i);
        }
    }

    /// Shown instead of a song while there is nothing to select.
    fn draw_empty(&mut self, ui: &Ui, area: Rect) {
        let line = |y: f32, h: f32| rect(area.x, area.y + y, area.w, h);
        let title = |text: &str| {
            ui.g.text(text, Font::Display, 24.0, line(30.0, 34.0), Align::Left, WHITE);
        };
        let note = |text: &str| ui.label(text, 13.5, line(66.0, 22.0), Align::Left, MUTED);
        if let Some((done, total)) = self.scanning {
            title("Reading your songs");
            note("This only takes a while the first time.");
            let track = line(104.0, 6.0);
            ui.g.fill_round(track, 3.0, WHITE.alpha(0.16));
            let part = done as f32 / total.max(1) as f32;
            let bar = rect(track.x, track.y, (track.w * part).max(6.0), track.h);
            ui.g.fill_round(bar, 3.0, ui.palette.a);
        } else if self.entries.is_empty() {
            title("No mania maps yet");
            note("Drop .osz files here or choose your osu! folder.");
            if ui.primary("Choose osu! folder", rect(area.x, area.y + 102.0, 180.0, 40.0), false) {
                self.pick_osu_folder();
            }
        } else {
            title("Nothing matches");
            note("Press Esc to clear the search.");
        }
    }

    fn draw_list(&mut self, ui: &Ui, area: Rect) {
        let total = self.shown.len() as f32 * ROW;
        let limit = (total - area.h + 16.0).max(0.0);
        if std::mem::take(&mut self.reveal) {
            // The row after the selected one peeks in, so that the list reads as "what is next".
            self.list_target = self.selected as f32 * ROW;
            // Far jumps would blur past hundreds of songs; start close to the goal instead.
            let far = area.h * 1.5;
            let from = self.list_scroll - self.list_target;
            self.list_scroll = self.list_target + from.clamp(-far, far);
        }
        if ui.hovered(area) {
            self.list_target -= ui.pointer.wheel * ROW * 1.5;
        }
        self.list_target = self.list_target.clamp(0.0, limit);
        self.list_scroll += (self.list_target - self.list_scroll) * 0.22;
        if (self.list_target - self.list_scroll).abs() < 0.5 {
            self.list_scroll = self.list_target;
        }

        if limit > 0.0 {
            let track = rect(area.right() - 12.0, area.y + 6.0, 12.0, area.h - 14.0);
            let size = (area.h / total * track.h).max(28.0);
            let y = track.y + (track.h - size) * (self.list_scroll / limit).clamp(0.0, 1.0);
            let held = ui.pointer.origin.is_some_and(|o| track.contains(o));
            if held {
                ui.claimed.set(true);
                let part = (ui.pointer.at.1 - track.y - size / 2.0) / (track.h - size);
                self.list_target = part.clamp(0.0, 1.0) * limit;
                self.list_scroll = self.list_target;
            }
            let near = held || ui.hovered(area);
            let thumb = rect(track.x + 3.0, y, 3.0, size);
            ui.g.fill_round(thumb, 1.5, WHITE.alpha(if near { 0.4 } else { 0.16 }));
        }

        let first = (self.list_scroll / ROW).floor().max(0.0) as usize;
        let rows = (area.h / ROW) as usize + 2;
        // The clip only hides; clicks outside the list must not reach it either.
        let inert = ui.inert();
        let over = ui.pointer.at.1 >= area.y && ui.pointer.at.1 < area.bottom();
        let ui = if over { ui } else { &inert };
        let mut clicked = None;
        ui.g.masked(area, [(0.0, 1.0), (0.8, 1.0), (1.0, 0.1), (1.0, 0.0)], || {
            for i in first..(first + rows).min(self.shown.len()) {
                let y = area.y + i as f32 * ROW - self.list_scroll;
                let row = rect(area.x + 12.0, y, area.w - 28.0, ROW - 2.0);
                if self.draw_row(ui, i, row) {
                    clicked = Some(i);
                }
            }
        });
        match clicked {
            Some(i) if i == self.selected => self.play_selected(),
            Some(i) => {
                self.select(i);
            }
            None => {}
        }
    }

    fn draw_row(&mut self, ui: &Ui, index: usize, row: Rect) -> bool {
        let group = &self.shown[index];
        let entry = self.entries[group[0]].clone();
        let stars = |e: Option<&usize>| e.map_or(0.0, |e| self.entries[*e].stars);
        let (low, high) = (stars(group.first()), stars(group.last()));
        let best = group.iter().filter_map(|e| self.scores.get(&self.entries[*e].hash));
        let best = best.map(|b| b.rank).min_by_key(|r| *r as u8);
        let selected = index == self.selected;
        let (hovered, clicked) = ui.hit(row);
        if selected || hovered {
            ui.g.fill_round(row, 16.0, WHITE.alpha(if selected { 0.13 } else { 0.07 }));
        }
        let cover = rect(row.x + 7.0, row.y + 6.0, 48.0, 48.0);
        self.draw_thumbnail(ui, &entry, cover, 12.0);
        let numbers =
            if high - low < 0.1 { format!("{high:.1}") } else { format!("{low:.1} – {high:.1}") };
        let right = rect(row.right() - 100.0, row.y, 88.0, row.h);
        let color = star_color(high).mix(WHITE, 0.25);
        let width = ui.g.text_width(&numbers, Font::Semibold, 13.5);
        ui.g.text(&numbers, Font::Semibold, 13.5, right, Align::Right, color);
        let mut end = right.right() - width - 10.0;
        if let Some(rank) = best {
            let place = rect(end - 26.0, row.y, 26.0, row.h);
            ui.g.text(rank.label(), Font::Display, 16.0, place, Align::Right, rank_color(rank));
            end -= 34.0;
        }
        let x = cover.right() + 13.0;
        let title = rect(x, row.y + 9.0, end - x, 22.0);
        ui.g.text(&entry.title, Font::Semibold, 14.5, title, Align::Left, WHITE);
        let artist = rect(x, row.y + 30.0, end - x, 19.0);
        ui.g.text(&entry.artist, Font::Regular, 12.5, artist, Align::Left, WHITE.alpha(0.7));
        clicked
    }

    fn draw_thumbnail(&mut self, ui: &Ui, entry: &Entry, area: Rect, radius: f32) {
        match self.thumbnail(entry.background_path()) {
            Some(image) => ui.g.clip_round(area, radius, || ui.g.draw_image(&image, area, 1.0)),
            None => {
                let color = star_color(entry.stars);
                ui.g.fill_round(area, radius, rgb(0x15161f).mix(color, 0.3));
                let initial = entry.title.chars().next().unwrap_or('?').to_uppercase().to_string();
                let size = area.h * 0.4;
                ui.g.text(&initial, Font::Display, size, area, Align::Center, WHITE.alpha(0.5));
            }
        }
    }

    fn draw_foot(&mut self, ui: &Ui, area: Rect) {
        let y = area.center().1;
        let codes = self.mod_codes();
        let mut end = area.right() - 24.0;
        if !codes.is_empty() {
            let width = if codes.len() > 1 { 86.0 } else { 62.0 };
            let pill = rect(area.right() - 18.0 - width, area.y, width, area.h);
            if ui.mods_pill(&codes, pill) {
                self.toggle(Overlay::Mods);
            }
            end = pill.x - 18.0;
        }
        let left = area.x + 30.0;
        self.opacity_slider(ui, rect(left, y - area.h / 2.0, (end - left).min(320.0), area.h));
    }

    fn opacity_slider(&mut self, ui: &Ui, area: Rect) {
        icons::opacity(ui.g, (area.x, area.center().1), WHITE.alpha(0.85));
        let track = rect(area.x + 18.0, area.y, area.w - 18.0, area.h);
        if track.w > 30.0
            && let Some(value) = ui.slider(track, self.config.opacity)
        {
            self.set_opacity(value);
        }
    }

    // ----- Dock ----------------------------------------------------------------------------------

    fn draw_dock(&mut self, ui: &Ui, (w, h): (f32, f32)) {
        let center = w / 2.0;
        // No panel: just enough shadow for the text to read on any wallpaper.
        let shade = 0.25 + 0.6 * self.config.opacity;
        let middle = windows_numerics::Vector2 { x: center, y: h - 190.0 };
        let squash = windows_numerics::Matrix3x2::scale_around(1.0, 0.4, middle);
        ui.g.with_transform(squash, || {
            let at = (middle.x, middle.y);
            let dark = rgb(0x06070c);
            let paint = crate::gfx::Paint::Radial(at, 720.0, dark.alpha(shade), dark.alpha(0.0));
            ui.g.circle(at, 720.0, paint);
        });
        let everything = rect(center - 730.0, h - 480.0, 1460.0, 480.0);
        if self.overlay == Overlay::None {
            self.wheel_selects(ui, everything);
        }

        let Some(entry) = self.selected_entry().cloned() else {
            self.draw_empty(ui, rect(center - 200.0, h - 300.0, 400.0, 180.0));
            self.draw_dock_bar(ui, center, h, None);
            return;
        };
        // An open menu takes their place.
        let shown = 1.0 - ease_out(self.side.open);
        ui.g.faded(everything, shown, || self.draw_covers(ui, (w, h), &entry));
        self.draw_dock_bar(ui, center, h, Some(&entry));
    }

    fn draw_covers(&mut self, ui: &Ui, (w, h): (f32, f32), entry: &Entry) {
        let inert = ui.inert();
        let ui = if self.overlay == Overlay::None { ui } else { &inert };
        let center = w / 2.0;
        let line = |y: f32, height: f32| rect(center - 400.0, h - y, 800.0, height);
        let title = line(472.0, 50.0);
        ui.g.text_shadowed(&entry.title, Font::Display, 36.0, title, Align::Center, WHITE, 1.0);
        ui.label(&entry.artist, 16.5, line(422.0, 24.0), Align::Center, WHITE.alpha(0.9));
        self.draw_difficulties(ui, rect(center - 330.0, h - 389.0, 660.0, 28.0), true);

        // Size, distance from the middle and opacity for each step away from it.
        const STEPS: [(f32, f32, f32); 7] = [
            (238.0, 0.0, 1.0),
            (158.0, 216.0, 0.98),
            (132.0, 378.0, 0.9),
            (110.0, 516.0, 0.65),
            (92.0, 630.0, 0.3),
            (80.0, 722.0, 0.0),
            (80.0, 722.0, 0.0),
        ];
        let base = h - 104.0;
        let around = self.around(5);
        let mut clicked = None;
        for (i, k) in around {
            let away = k.abs().min(5.0);
            let (from, to) = (STEPS[away as usize], STEPS[away as usize + 1]);
            let mix = |a: f32, b: f32| a + (b - a) * away.fract();
            let size = mix(from.0, to.0);
            let opacity = mix(from.2, to.2);
            if opacity < 0.02 {
                continue;
            }
            let x = center + mix(from.1, to.1) * k.signum();
            let cover = rect(x - size / 2.0, base - size, size, size);
            let entry = self.entries[self.shown[i][0]].clone();
            let (hovered, click) = ui.hit(cover);
            if click {
                clicked = Some(i);
            }
            let front = (1.0 - away).max(0.0);
            ui.g.faded(cover.inset(-60.0), opacity, || {
                ui.g.halo(cover, 16.0, 16.0, BLACK.alpha(0.8 * (1.0 - front)));
                ui.g.halo(cover, 16.0, 46.0, ui.palette.a.alpha(front));
                let full =
                    (front > 0.0).then(|| self.full_cover(entry.background_path())).flatten();
                match full {
                    Some(image) => {
                        ui.g.clip_round(cover, 16.0, || ui.g.draw_cover(&image, cover, 0.5, 1.0));
                    }
                    None => self.draw_thumbnail(ui, &entry, cover, 16.0),
                }
                let edge = WHITE.alpha((0.22 + front).min(1.0) + if hovered { 0.3 } else { 0.0 });
                ui.g.stroke_round(cover.inset(0.5), 16.0, 1.0 + front, edge);
            });
        }
        match clicked {
            Some(i) if i == self.selected => self.play_selected(),
            Some(i) => {
                self.select(i);
            }
            None => {}
        }
    }

    fn draw_dock_bar(&mut self, ui: &Ui, center: f32, h: f32, entry: Option<&Entry>) {
        let bar = rect(center - 440.0, h - 78.0, 880.0, 60.0);
        let y = bar.center().1;
        ui.g.halo(bar, 30.0, 16.0, BLACK.alpha(0.6));
        ui.g.fill_round(bar, 30.0, rgb(0x101118).alpha(0.3 + 0.65 * self.config.opacity));
        ui.g.stroke_round(bar.inset(0.5), 30.0, 1.0, WHITE.alpha(0.16));
        let search = rect(bar.x + 10.0, bar.y + 10.0, 218.0, 40.0);
        ui.g.fill_round(search, 20.0, WHITE.alpha(0.09));
        self.draw_search(ui, search);
        if ui.disc((search.right() + 30.0, y), 40.0, false, icons::shuffle) {
            self.select_random();
        }
        if let Some(entry) = entry {
            let facts = rect(search.right() + 64.0, bar.y, 176.0, bar.h);
            self.draw_facts(ui, rect(facts.x, bar.y + 6.0, 200.0, 20.0), entry);
            let curve = rect(facts.x, bar.y + 29.0, 200.0, 22.0);
            density_curve(ui.g, curve, &entry.density, ui.palette, 1.0);
        }
        let mods = rect(bar.x + 504.0, bar.y + 11.0, 92.0, 38.0);
        if ui.mods_pill(&self.mod_codes(), mods) {
            self.toggle(Overlay::Mods);
        }
        let play = rect(bar.right() - 118.0, bar.y + 8.0, 110.0, 44.0);
        let text = if self.loading() { "Loading" } else { "Play" };
        if ui.primary(text, play, !self.loading()) {
            self.play_selected();
        }
        self.full_screen_tools(ui, (play.x - 34.0, y));
    }

    /// Skin, settings and "back to a window", right to left from `x`.
    fn full_screen_tools(&mut self, ui: &Ui, (x, y): (f32, f32)) {
        if ui.disc((x, y), 40.0, false, icons::shrink) {
            self.toggle_full_screen();
        }
        if ui.disc((x - 46.0, y), 40.0, false, icons::settings) {
            self.toggle(Overlay::Settings);
        }
        if ui.disc((x - 92.0, y), 40.0, false, icons::skin) {
            self.toggle(Overlay::Skins);
        }
    }

    /// Songs up to `reach` places from the front of a carousel with their distance, furthest first.
    /// The ends of the list meet, so that neither side is ever empty.
    fn around(&self, reach: i64) -> Vec<(usize, f32)> {
        let count = self.shown.len() as i64;
        let middle = self.glide.round() as i64;
        let wraps = count > reach * 2;
        let mut around: Vec<_> = (middle - reach..=middle + reach)
            .filter(|i| wraps || (0..count).contains(i))
            .map(|i| (i.rem_euclid(count) as usize, i as f32 - self.glide))
            .collect();
        around.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
        around
    }

    // ----- Blades --------------------------------------------------------------------------------

    fn draw_blades(&mut self, ui: &Ui, (w, h): (f32, f32)) {
        let middle = (h - 1032.0) / 2.0;
        if self.overlay == Overlay::None {
            self.wheel_selects(ui, rect(w - 935.0, 0.0, 935.0, h));
        }
        let tools = rect(w - 570.0, 18.0, 546.0, 52.0);
        ui.g.fill_round(tools, 26.0, rgb(0x0a0b10).alpha(0.3 + 0.65 * self.config.opacity));
        let search = rect(tools.x + 6.0, tools.y + 6.0, 236.0, 40.0);
        ui.g.fill_round(search, 20.0, WHITE.alpha(0.09));
        self.draw_search(ui, search);
        let y = tools.center().1;
        if ui.disc((search.right() + 28.0, y), 40.0, false, icons::shuffle) {
            self.select_random();
        }
        let mods = rect(search.right() + 58.0, tools.y + 7.0, 90.0, 38.0);
        if ui.mods_pill(&self.mod_codes(), mods) {
            self.toggle(Overlay::Mods);
        }
        self.full_screen_tools(ui, (tools.right() - 26.0, y));
        if self.selected_entry().is_none() {
            let panel = rect(w - 470.0, middle + 420.0, 440.0, 200.0);
            ui.g.fill_round(panel, RADIUS, rgb(0x0a0b10).alpha(0.85));
            self.draw_empty(ui, panel.inset(20.0));
            return;
        }

        // An open menu takes their place.
        let shown = 1.0 - ease_out(self.side.open);
        ui.g.faded(rect(w - 960.0, 0.0, 960.0, h), shown, || self.draw_cards(ui, w, middle));
    }

    fn draw_cards(&mut self, ui: &Ui, w: f32, middle: f32) {
        let inert = ui.inert();
        let ui = if self.overlay == Overlay::None { ui } else { &inert };
        let around = self.around(4);
        let mut clicked = None;
        for (i, k) in around {
            let away = k.abs();
            let opacity = (1.0 - (away - 2.6) / 1.6).clamp(0.0, 1.0);
            if opacity < 0.02 {
                continue;
            }
            let out = away.min(1.0);
            let mix = |near: f32, far: f32| near + (far - near) * out;
            let top = match k {
                k if k <= 0.0 => 420.0 + 94.0 * k,
                k if k < 1.0 => 420.0 + 232.0 * k,
                k => 558.0 + 94.0 * k,
            };
            let width = mix(830.0, 610.0);
            let bend = away.powf(1.7) * 9.0;
            let x = w - width + mix(6.0, 38.0 + bend);
            let card = rect(x, middle + top, width, mix(210.0, 84.0));
            if self.draw_blade(ui, i, card, out, opacity, w) {
                clicked = Some(i);
            }
        }
        match clicked {
            Some(i) if i == self.selected => self.play_selected(),
            Some(i) => {
                self.select(i);
            }
            None => {}
        }
    }

    /// `out` is 0 for the selected card and 1 for the rest, in between while the wheel turns.
    fn draw_blade(
        &mut self,
        ui: &Ui,
        i: usize,
        card: Rect,
        out: f32,
        opacity: f32,
        edge: f32,
    ) -> bool {
        let group = self.shown[i].clone();
        let front = i == self.selected && out < 0.5;
        let entry = self.entries[group[if front { self.difficulty } else { 0 }]].clone();
        let slant = 50.0 - 26.0 * out;
        let shape = slanted(card, slant);
        let detail = (1.0 - out * 2.0).max(0.0);
        let Palette { a, b } = ui.palette;

        // The play button and the pills sit on the card, so they get the click first.
        let play = rect(card.x - 84.0, card.bottom() - 34.0, 206.0, 60.0);
        let pills = rect(card.x + 84.0, card.y + 92.0, 520.0, 28.0);
        let on_controls = front && (ui.hovered(play) || ui.hovered(pills));
        let (hovered, mut clicked) = if on_controls { (false, false) } else { ui.hit(card) };

        let bounds = rect(card.x - 90.0, card.y - 30.0, card.w + 90.0, card.h + 64.0);
        ui.g.faded(bounds, opacity, || {
            if detail > 0.0 {
                for (width, alpha) in [(22.0, 0.07), (13.0, 0.12), (7.0, 0.2)] {
                    ui.g.outline(&shape, true, width, a.alpha(alpha * detail));
                }
            }
            ui.g.polygon(&shape, rgb(0x0b0c12).alpha(0.94));
            let full = (out < 1.0).then(|| self.full_cover(entry.background_path())).flatten();
            let image = full.or_else(|| self.thumbnail(entry.background_path()));
            ui.g.clip_polygon(&shape, || {
                if let Some(image) = image {
                    ui.g.draw_cover(&image, card, 0.38, 1.0);
                }
                let dark = rgb(0x07080d);
                let stops = [
                    (0.05, dark.alpha(0.95)),
                    (0.4, dark.alpha(0.72)),
                    (0.8, dark.alpha(0.12)),
                    (1.0, dark.alpha(0.3)),
                ];
                let (from, to) = ((card.x, card.y), (card.right(), card.y + card.h * 0.3));
                ui.g.fill(card, crate::gfx::Paint::Stops(from, to, stops));
            });
            let quiet = WHITE.alpha(if hovered { 0.7 } else { 0.32 });
            let (from, to) = ((card.x, card.y), (card.right(), card.bottom()));
            let bright = [
                (0.0, quiet.mix(WHITE, detail)),
                (0.4, quiet.mix(a, detail)),
                (1.0, quiet.mix(b, detail)),
                (1.0, quiet.mix(b, detail)),
            ];
            let line = crate::gfx::Paint::Stops(from, to, bright);
            ui.g.outline(&shape, true, 1.2 + 1.8 * detail, line);

            let mix = |near: f32, far: f32| near + (far - near) * out;
            let left = card.x + mix(84.0, 62.0);
            let room = mix(560.0, 400.0);
            let size = mix(fit(ui, &entry.title, Font::Condensed, 46.0, 28.0, 560.0), 23.0);
            let title = rect(left, card.y + mix(14.0, 12.0), room, mix(50.0, 32.0));
            ui.g.text_shadowed(&entry.title, Font::Condensed, size, title, Align::Left, WHITE, 0.6);
            let artist = rect(left, title.bottom() - 1.0, room, mix(26.0, 22.0));
            let (size, color) = (mix(18.0, 15.0), WHITE.alpha(0.82));
            ui.g.text(&entry.artist, Font::Numbers, size, artist, Align::Left, color);
            if detail < 1.0 {
                let high = group.last().map_or(0.0, |e| self.entries[*e].stars);
                let place = rect(edge - 124.0, card.y, 100.0, card.h);
                let color = star_color(high).mix(WHITE, 0.25).alpha(1.0 - detail);
                let text = format!("{high:.1}");
                ui.g.text_shadowed(&text, Font::Condensed, 25.0, place, Align::Right, color, 1.0);
            }
        });
        if front && detail > 0.0 {
            ui.g.faded(bounds, detail * opacity, || {
                self.draw_difficulties(ui, pills, false);
                let facts = rect(card.x + 150.0, card.y + 127.0, 300.0, 20.0);
                let curve = rect(facts.x, card.y + 154.0, 300.0, 38.0);
                density_curve(ui.g, curve, &entry.density, ui.palette, 1.0);
                self.draw_facts(ui, facts, &entry);

                let (hovered, click) = ui.hit(play);
                let shape = slanted(play, 32.0);
                for (width, alpha) in [(16.0, 0.08), (8.0, 0.16)] {
                    ui.g.outline(&shape, true, width, a.alpha(alpha));
                }
                let light = if hovered { WHITE } else { a.mix(WHITE, 0.4) };
                ui.g.polygon(&shape, crate::gfx::horizontal(play, light, a.mix(WHITE, 0.1)));
                let (x, y) = play.center();
                icons::play(ui.g, (x - 42.0, y), 10.0, INK);
                let text = if self.loading() { "Loading" } else { "Play" };
                let area = rect(x - 22.0, play.y, 110.0, play.h);
                ui.g.text(text, Font::Condensed, 26.0, area, Align::Left, INK);
                clicked |= click;
            });
        }
        clicked
    }

    // ----- Play ----------------------------------------------------------------------------------

    fn draw_play(
        &mut self,
        ui: &Ui,
        play: &Play,
        size: (f32, f32),
        region: Rect,
        now: Instant,
    ) -> Action {
        let layout = self.config.layout;
        let op = self.config.opacity;
        let center = size.0 / 2.0;
        let g = ui.g;
        let Palette { a, b } = ui.palette;
        // Where the lanes go, and what is behind them.
        let field = match layout {
            Layout::Window => {
                let dark = rgb(0x0a0b12);
                let stops = [
                    (0.0, dark.alpha(op * 0.6)),
                    (0.6, dark.alpha(op)),
                    (1.0, dark.alpha((op + 0.15).min(1.0))),
                    (1.0, dark.alpha((op + 0.15).min(1.0))),
                ];
                g.fill_round(region, RADIUS, vertical_stops(region, stops));
                region
            }
            Layout::Dock => {
                let area = rect(center - 214.0, 0.0, 428.0, size.1 - 104.0);
                let dark = rgb(0x0e1018);
                let stops = [
                    (0.0, dark.alpha(0.0)),
                    (0.35, dark.alpha(op * 0.85)),
                    (0.93, dark.alpha((op + 0.15).min(1.0))),
                    (1.0, dark.alpha(0.0)),
                ];
                g.fill(area, vertical_stops(area, stops));
                for x in [area.x, area.right() - 1.5] {
                    let edge = rect(x, area.y, 1.5, area.h);
                    let light = |alpha: f32| WHITE.alpha(alpha);
                    let stops = [
                        (0.0, light(0.0)),
                        (0.3, light(0.12)),
                        (0.88, light(0.6)),
                        (1.0, light(0.0)),
                    ];
                    g.fill(edge, vertical_stops(edge, stops));
                }
                area
            }
            Layout::Blades => {
                let area = rect(center - 230.0, 0.0, 460.0, size.1);
                let dark = rgb(0x07080d);
                let stops = [
                    (0.0, dark.alpha(0.0)),
                    (0.35, dark.alpha(op * 0.9)),
                    (0.75, dark.alpha((op + 0.12).min(1.0))),
                    (1.0, dark.alpha(op * 0.6)),
                ];
                g.fill(area, vertical_stops(area, stops));
                for (x, color) in [(area.x, a), (area.right(), b)] {
                    for (width, alpha) in [(12.0, 0.1), (6.0, 0.2), (2.6, 1.0)] {
                        let edge = rect(x - width / 2.0, 0.0, width, area.h);
                        let bright = color.mix(WHITE, 0.35).alpha(alpha);
                        let stops = [
                            (0.0, bright.alpha(0.0)),
                            (0.8, bright),
                            (1.0, bright.alpha(0.2)),
                            (1.0, bright.alpha(0.2)),
                        ];
                        g.fill(edge, vertical_stops(edge, stops));
                    }
                }
                area
            }
        };

        let keys = self.config.bindings(play.prepared.map.keys);
        let labels: Vec<String> = keys.into_iter().map(key_name).collect();
        let speed = self.config.scroll_speed;
        // With notes moving up, the receptors would sit under the title and the score.
        let mut lanes = field;
        if layout == Layout::Window && self.upwards() {
            (lanes.y, lanes.h) = (field.y + 66.0, field.h - 66.0);
        }
        let view = play.view(now, lanes, speed, op, self.upwards(), &labels, ui.palette);
        let draw = || {
            self.draw_field(g, &view, matches!(play.state, State::Running | State::Finished));
        };
        // Notes, long ones included, fade in where they enter instead of being cut off. In the
        // window that happens below the title and the score.
        let (hidden, clear) = match layout {
            Layout::Window => (0.06, 0.2),
            Layout::Dock => (0.0, 0.2),
            Layout::Blades => (0.0, 0.2),
        };
        let fade = if self.upwards() {
            let hidden = if layout == Layout::Window { 0.0 } else { hidden };
            [(0.0, 1.0), (1.0 - clear, 1.0), (1.0 - hidden, 0.0), (1.0, 0.0)]
        } else if layout == Layout::Dock {
            // The lanes end above the bottom of the screen, so that edge is soft as well.
            [(0.0, 0.0), (clear, 1.0), (0.94, 1.0), (1.0, 0.0)]
        } else {
            [(0.0, 0.0), (hidden, 0.0), (clear, 1.0), (1.0, 1.0)]
        };
        match layout {
            Layout::Window => g.masked_round(field, RADIUS, fade, draw),
            // Light may spill over the sides of the lanes.
            _ => g.masked(rect(field.x - 90.0, field.y, field.w + 180.0, field.h), fade, draw),
        }

        let score = &play.game.score;
        let entry = &play.entry;
        let points = thousands(score.points());
        let accuracy = format!("{:.2}%", score.accuracy() * 100.0);
        let progress = play.progress(now);
        let curve = |area: Rect| density_curve(g, area, &entry.density, ui.palette, progress);
        let controls = self.controls_shown(play, ui, now);
        match layout {
            Layout::Window => {
                let top = rect(region.x, region.y, region.w, 92.0);
                if self.skin_has_art() {
                    // Skins can be any colour, even white.
                    let shade = vertical(top, INK.alpha(0.75), INK.alpha(0.0));
                    g.clip_round(region, RADIUS, || g.fill(top, shade));
                }
                g.faded(top, 1.0 - controls, || {
                    let line = rect(region.x + 24.0, region.y + 18.0, region.w - 48.0, 22.0);
                    let width = g.text_width(&points, Font::Semibold, 15.5) + 12.0;
                    let title = rect(line.x, line.y, line.w - width, line.h);
                    ui.title(&entry.title, 15.5, title, Align::Left, WHITE);
                    ui.title(&points, 15.5, line, Align::Right, WHITE);
                    let second = rect(line.x, line.bottom() + 3.0, line.w, 20.0);
                    ui.label(&accuracy, 13.0, second, Align::Right, WHITE.alpha(0.85));
                    curve(rect(second.x, second.y, (second.w - 62.0).max(20.0), 20.0));
                });
                let bar =
                    rect(region.x + RADIUS, region.bottom() - 9.0, region.w - RADIUS * 2.0, 3.0);
                health_line(g, &view, bar);
                self.draw_rim(ui, region);
            }
            Layout::Dock => {
                let bar = rect(center - 300.0, size.1 - 92.0, 600.0, 74.0);
                g.halo(bar, 37.0, 16.0, BLACK.alpha(0.6));
                g.fill_round(bar, 37.0, rgb(0x101118).alpha(0.3 + 0.65 * op));
                g.stroke_round(bar.inset(0.5), 37.0, 1.0, WHITE.alpha(0.16));
                self.draw_thumbnail(ui, entry, rect(bar.x + 10.0, bar.y + 10.0, 54.0, 54.0), 27.0);
                let text = |y: f32, h: f32| rect(bar.x + 78.0, bar.y + y, 170.0, h);
                g.text(&entry.title, Font::Semibold, 16.0, text(14.0, 24.0), Align::Left, WHITE);
                g.text(&entry.artist, Font::Regular, 13.5, text(38.0, 20.0), Align::Left, MUTED);
                curve(rect(bar.x + 262.0, bar.y + 20.0, 200.0, 30.0));
                let right = |y: f32, h: f32| rect(bar.right() - 130.0, bar.y + y, 104.0, h);
                g.text(&points, Font::Semibold, 16.0, right(14.0, 24.0), Align::Right, WHITE);
                g.text(&accuracy, Font::Regular, 13.5, right(38.0, 20.0), Align::Right, MUTED);
                health_line(g, &view, rect(bar.x + 262.0, bar.bottom() - 13.0, 200.0, 3.0));
            }
            Layout::Blades => {
                let base = size.1 - 206.0;
                let left = |y: f32, h: f32| rect(field.x - 300.0, base + y, 272.0, h);
                let size_ = fit(ui, &entry.title, Font::Condensed, 31.0, 20.0, 272.0);
                let title = left(0.0, 40.0);
                g.text_shadowed(
                    &entry.title,
                    Font::Condensed,
                    size_,
                    title,
                    Align::Right,
                    WHITE,
                    1.4,
                );
                let artist = left(36.0, 26.0);
                g.text_shadowed(
                    &entry.artist,
                    Font::Numbers,
                    17.0,
                    artist,
                    Align::Right,
                    WHITE.alpha(0.9),
                    1.4,
                );
                curve(left(70.0, 34.0));
                health_line(g, &view, left(112.0, 4.0));
                let right = |y: f32, h: f32| rect(field.right() + 28.0, base + y, 280.0, h);
                g.text_shadowed(
                    &points,
                    Font::Condensed,
                    46.0,
                    right(-10.0, 54.0),
                    Align::Left,
                    WHITE,
                    1.4,
                );
                let light = a.mix(WHITE, 0.45);
                g.text_shadowed(
                    &accuracy,
                    Font::Numbers,
                    24.0,
                    right(38.0, 32.0),
                    Align::Left,
                    light,
                    1.4,
                );
            }
        }

        if play.skip_target(now).is_some() {
            let hint = rect(field.x, field.y + field.h * 0.25, field.w, 24.0);
            ui.title("Space skips the intro", 13.5, hint, Align::Center, WHITE.alpha(0.9));
        }
        if matches!(play.state, State::Paused | State::Failed) {
            return self.draw_pause(ui, play, field);
        }
        let mut action = Action::None;
        if play.options.autoplay {
            // Always in sight, or the game seems to play by itself for no reason.
            let y = match (self.upwards(), layout) {
                (true, _) => field.bottom() - 60.0,
                (_, Layout::Window) => field.y + 84.0,
                _ => field.y + 72.0,
            };
            let pill = rect(field.center().0 - 128.0, y, 256.0, 34.0);
            g.fill_round(pill, 17.0, INK.alpha(0.8));
            if ui.button("Autoplay is on. Play it yourself", pill, false) {
                action = Action::TakeOver;
            }
        }
        if controls > 0.0 {
            let bar = rect(field.x + 12.0, field.y + 14.0, field.w - 24.0, 46.0);
            g.faded(bar.inset(-2.0), controls, || {
                if layout != Layout::Window {
                    g.fill_round(bar, 23.0, rgb(0x101118).alpha(0.8));
                }
                let y = bar.center().1;
                let mut x = bar.right() - 23.0;
                if ui.disc((x, y), 36.0, false, icons::close) {
                    action = Action::Back;
                }
                x -= 42.0;
                let icon = if layout == Layout::Window { icons::expand } else { icons::shrink };
                if ui.disc((x, y), 36.0, false, icon) {
                    self.toggle_full_screen();
                }
                x -= 42.0;
                if ui.disc((x, y), 36.0, false, icons::pause) {
                    action = Action::Pause;
                }
                let slider = rect(bar.x + 18.0, bar.y, x - 30.0 - bar.x - 18.0, bar.h);
                self.opacity_slider(ui, slider);
            });
        }
        action
    }

    /// During a song the controls step aside until the mouse asks for them.
    fn controls_shown(&self, play: &Play, ui: &Ui, now: Instant) -> f32 {
        if play.state != State::Running || ui.pointer.at.0 < -1e5 {
            return 0.0;
        }
        let idle = now.saturating_duration_since(self.mouse_moved).as_secs_f32();
        (1.0 - (idle - 1.4) / 0.35).clamp(0.0, 1.0)
    }

    fn draw_pause(&mut self, ui: &Ui, play: &Play, area: Rect) -> Action {
        let radius = if self.config.layout == Layout::Blades { 0.0 } else { RADIUS };
        ui.g.fill_round(area, radius, rgb(0x07080d).alpha(0.68));
        let failed = play.state == State::Failed;
        let (x, y) = area.center();
        let w = (area.w - 56.0).min(240.0);
        let row = |i: f32| rect(x - w / 2.0, y - 34.0 + i * 52.0, w, 43.0);
        let heading = rect(area.x, y - 118.0, area.w, 56.0);
        let title = if failed { "Failed" } else { "Paused" };
        ui.g.text(title, Font::Display, 34.0, heading, Align::Center, WHITE);

        let mut action = Action::None;
        if failed {
            if ui.primary("Try again", row(0.0), false) {
                action = Action::Retry;
            }
        } else if ui.primary("Resume", row(0.0), true) {
            action = Action::Resume;
        }
        let mut next = 1.0;
        if !failed {
            if ui.button("Try again", row(next), false) {
                action = Action::Retry;
            }
            next += 1.0;
        }
        if ui.button("Back to songs", row(next), false) {
            action = Action::Back;
        }
        action
    }

    // ----- Results -------------------------------------------------------------------------------

    fn draw_results(&mut self, ui: &Ui, play: &Play, area: Rect, now: Instant) -> Action {
        self.draw_glass(ui, area, 0.45 + 0.55 * self.config.opacity);
        let art = rect(area.x, area.y, area.w, area.h * 0.52);
        self.draw_art(ui, area, art, now);
        let entry = &play.entry;
        let score = &play.game.score;
        let rank = score.rank();
        let inner = area.inset_x(26.0);
        // Spread the content over whatever height there is.
        let space = ((area.h - 600.0) / 6.0).clamp(0.0, 34.0);

        let mut y = area.y + 26.0;
        let title = rect(inner.x, y, inner.w, 32.0);
        let size = fit(ui, &entry.title, Font::Display, 24.0, 17.0, inner.w);
        ui.g.text_shadowed(&entry.title, Font::Display, size, title, Align::Center, WHITE, 1.0);
        let mut line = format!("{:.2}  {}", entry.stars, entry.version);
        let codes = play.prepared.mods.codes();
        if !codes.is_empty() {
            line = format!("{line}  with {}", codes.join(" "));
        }
        ui.label(
            &line,
            14.0,
            rect(inner.x, y + 32.0, inner.w, 20.0),
            Align::Center,
            WHITE.alpha(0.9),
        );
        y += 60.0 + space;

        let color = rank_color(rank);
        let big = rect(area.x, y, area.w, 150.0);
        ui.g.additive(|| ui.g.glow(big.center(), 130.0, 0.8, color.alpha(0.5)));
        ui.g.text_shadowed(rank.label(), Font::Display, 124.0, big, Align::Center, color, 0.8);
        y = big.bottom() + space * 0.5;
        let points = rect(area.x, y, area.w, 50.0);
        ui.g.text_shadowed(
            &thousands(score.points()),
            Font::Light,
            44.0,
            points,
            Align::Center,
            WHITE,
            0.6,
        );
        y = points.bottom() + 2.0;
        let summary = format!("{:.2}%   {}x combo", score.accuracy() * 100.0, score.max_combo);
        ui.title(&summary, 15.0, rect(area.x, y, area.w, 22.0), Align::Center, WHITE);
        y += 23.0;
        let note = match &self.previous_best {
            _ if play.options.autoplay => "Autoplay scores are not saved".into(),
            None => "First score on this map".into(),
            Some(best) if score.points() > best.points => {
                format!("New best, {} more", thousands(score.points() - best.points))
            }
            Some(best) => format!("Your best is {}", thousands(best.points)),
        };
        ui.label(&note, 13.0, rect(area.x, y, area.w, 20.0), Align::Center, MUTED);
        y += 30.0 + space;

        let w = (inner.w - 16.0) / 3.0;
        for (i, j) in Judgement::ALL.into_iter().enumerate() {
            let (column, line) = ((i % 3) as f32, (i / 3) as f32);
            let cell = rect(inner.x + (w + 8.0) * column, y + 46.0 * line, w, 38.0);
            ui.g.fill_round(cell, 19.0, WHITE.alpha(0.08));
            let text = cell.inset_x(13.0);
            ui.g.text(j.label(), Font::Semibold, 12.5, text, Align::Left, judgement_color(j));
            ui.g.text(
                &score.counts[i].to_string(),
                Font::Semibold,
                14.5,
                text,
                Align::Right,
                WHITE,
            );
        }
        y += 92.0 + space;

        let mut action = Action::None;
        if let (Some(mean), Some(rate)) = (play.game.mean_error(), play.game.unstable_rate())
            && !play.options.autoplay
        {
            let side = if mean < 0.0 { "early" } else { "late" };
            let text = format!("{:.1} ms {side} on average, unstable rate {rate:.0}", mean.abs());
            ui.label(&text, 13.0, rect(area.x, y, area.w, 20.0), Align::Center, WHITE.alpha(0.9));
            // A handful of hits, or an error too small to notice, is no reason to adjust.
            let applied = play.options.offset != self.config.offset;
            if !applied && mean.abs() >= 3.0 && play.game.errors.len() >= 50 {
                let button = rect(area.center().0 - 105.0, y + 24.0, 210.0, 30.0);
                if ui.button(&format!("Correct offset by {:+.0} ms", -mean), button, false) {
                    action = Action::ApplyOffset(mean);
                }
            }
        }

        let half = (inner.w - 10.0) / 2.0;
        let bottom = area.bottom() - 66.0;
        if ui.primary("Play again", rect(inner.x, bottom, half, 44.0), false) {
            action = Action::Retry;
        }
        if ui.button("Songs", rect(inner.x + half + 10.0, bottom, half, 44.0), false) {
            action = Action::Back;
        }
        self.draw_rim(ui, area);
        action
    }

    // ----- Sheets --------------------------------------------------------------------------------

    pub fn open(&mut self, overlay: Overlay) {
        self.overlay = overlay;
        self.panel = overlay;
        self.overlay_scroll = 0.0;
        self.rebinding = None;
        self.key_mode = None;
        self.searching = false;
    }

    /// How much room the options of the open panel take.
    pub fn panel_height(&self) -> f32 {
        let count = match self.panel {
            Overlay::Skins => self.skins.len(),
            Overlay::Mods => MODS,
            _ => SETTINGS,
        };
        LINE * if self.side.wide { count.div_ceil(2) } else { count } as f32
    }

    /// The place of option `i` of `count`: one column, or the first half on the left of the line
    /// and the second on the right.
    fn slot(&self, content: Rect, i: usize, count: usize) -> Rect {
        if !self.side.wide {
            return rect(content.x, content.y + LINE * i as f32, content.w, LINE);
        }
        let half = count.div_ceil(2);
        let x = if i < half { content.x } else { content.right() - side::COLUMN };
        rect(x, content.y + LINE * (i % half) as f32, side::COLUMN, LINE)
    }

    /// The way back, a title, a line that explains the option under the mouse, and the options.
    fn sheet(
        &mut self,
        ui: &Ui,
        area: Rect,
        title: &str,
        about: &str,
        mut rows: impl FnMut(&mut Self, &Ui, Rect),
    ) {
        let height = self.panel_height();
        let wide = self.side.wide;
        let header = if wide { side::WIDE_HEADER } else { side::HEADER };
        let zone = rect(area.x - 8.0, area.y, 76.0, 30.0);
        let (hovered, back) = ui.hit(zone);
        let ink = WHITE.alpha(if hovered { 1.0 } else { 0.85 });
        let y = zone.center().1;
        icons::back(ui.g, (area.x + if hovered { 1.0 } else { 3.0 }, y), ink);
        let word = rect(area.x + 14.0, zone.y, 60.0, zone.h);
        ui.g.text_shadowed("Back", Font::Semibold, 14.5, word, Align::Left, ink, 1.0);

        // Beside a window it is under the three words, which full screen does not have.
        if self.panel == Overlay::Settings && !self.has_line() {
            self.draw_support(ui, rect(area.x, area.y, area.w, zone.h), Align::Right);
        }

        let body = rect(area.x - 12.0, area.y + header, area.w + 24.0, area.h - header);
        let limit = (height - body.h).max(0.0);
        if ui.hovered(area) {
            self.overlay_scroll -= ui.pointer.wheel * 60.0;
        }
        self.overlay_scroll = self.overlay_scroll.clamp(0.0, limit);
        let scroll = self.overlay_scroll;
        let content = rect(area.x, body.y - scroll, area.w, height);
        let inert = ui.inert();
        // What is scrolled out of sight takes no clicks.
        let started = ui.pointer.origin.unwrap_or(ui.pointer.at);
        let inside = if body.contains(started) { ui } else { &inert };
        if limit > 0.0 {
            // An end fades while there is more behind it.
            let edge = 34.0 / body.h;
            let ends = [scroll, limit - scroll].map(|more| 1.0 - (more / 30.0).min(1.0));
            let stops = [(0.0, ends[0]), (edge, 1.0), (1.0 - edge, 1.0), (1.0, ends[1])];
            ui.g.masked(body, stops, || rows(self, inside, content));
        } else {
            rows(self, inside, content);
        }

        let (top, align) = if wide { (-6.0, Align::Center) } else { (32.0, Align::Left) };
        let heading = rect(area.x, area.y + top, area.w, 42.0);
        ui.g.text_shadowed(title, Font::Light, 31.0, heading, align, WHITE, 1.0);
        let below = rect(area.x + 1.0, heading.bottom() + 2.0, area.w, 20.0);
        let hint = if self.side.hint.is_empty() { about } else { self.side.hint };
        ui.label(hint, 13.0, below, align, WHITE.alpha(0.66));

        if back {
            self.overlay = Overlay::None;
            self.rebinding = None;
        }
    }

    /// The name of an option. The light on the line moves next to the one under the mouse.
    fn option(&mut self, ui: &Ui, line: Rect, name: &str, hint: &'static str, lit: bool) {
        let hovered = ui.hovered(line);
        if hovered {
            self.side.tick_to = Some(line.center().1);
            self.side.hint = hint;
        }
        let ink = WHITE.alpha(if hovered || lit { 1.0 } else { 0.78 });
        ui.label(name, 14.5, line, Align::Left, ink);
    }

    fn draw_settings(&mut self, ui: &Ui, area: Rect) {
        let keys = self.binding_keys();
        self.sheet(ui, area, "Settings", "F1 opens and closes this", |app, ui, content| {
            let mut at = 0;
            let mut row = |app: &mut Self, name: &str, hint: &'static str| {
                let line = app.slot(content, at, SETTINGS);
                at += 1;
                app.option(ui, line, name, hint, false);
                line
            };
            let track = |line: Rect| rect(line.right() - 146.0, line.y, 142.0, LINE);
            let value = |line: Rect| rect(line.right() - 180.0, line.y, 180.0, LINE);

            let line = row(app, "Opacity", "Or turn the mouse wheel while playing");
            if let Some(v) = ui.slider(track(line), app.config.opacity) {
                app.set_opacity(v);
            }
            let line = row(app, "Scroll speed", "How fast the notes come");
            let step = ui.stepper(line, &app.config.scroll_speed.to_string());
            if step != 0 {
                app.config.scroll_speed =
                    (app.config.scroll_speed as i32 + step).clamp(1, 40) as u32;
                app.changed();
            }
            let line = row(app, "Music", "How loud the songs are");
            if let Some(v) = ui.slider(track(line), app.config.music_volume) {
                app.config.music_volume = v;
                app.apply_volume();
            }
            let line = row(app, "Hit sounds", "How loud your own hits are");
            if let Some(v) = ui.slider(track(line), app.config.effects_volume) {
                app.config.effects_volume = v;
                app.apply_volume();
            }
            let line =
                row(app, "Hit sounds from maps", "The drums and claps that come with some songs");
            if ui.toggle(line, app.config.map_sounds) {
                app.config.map_sounds = !app.config.map_sounds;
                app.changed();
                app.say("Changes with the next song you start");
            }
            let line = row(app, "Offset", "Moves the notes earlier or later than the music");
            let step = ui.stepper(line, &format!("{:+} ms", app.config.offset));
            if step != 0 {
                app.config.offset = (app.config.offset + f64::from(step)).clamp(-500.0, 500.0);
                app.changed();
            }

            let line = row(app, "Key mode", "Each one has keys of its own");
            // The usual ones, and the one of the song when it is none of them.
            let mut modes: Vec<u8> = (4..=9).chain([app.current_keys()]).collect();
            modes.sort();
            modes.dedup();
            let names: Vec<String> = modes.iter().map(|mode| format!("{mode}K")).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let selected = modes.iter().position(|mode| *mode == keys).unwrap_or(usize::MAX);
            if let Some(i) = ui.segments(line, &names, selected) {
                app.key_mode = Some(modes[i]);
                app.rebinding = None;
            }
            let line = row(app, "Keys", "Click one, then press the new key");
            let names: Vec<String> = app.config.bindings(keys).into_iter().map(key_name).collect();
            let (cells, scale) = ui.key_cells(&names, line.w - 40.0);
            let mut x = line.right() - cells.iter().sum::<f32>();
            for (i, (name, w)) in names.iter().zip(cells).enumerate() {
                let cell = rect(x + 5.0, line.y, w - 5.0, LINE);
                x += w;
                let waiting = app.rebinding == Some(i);
                let (hovered, clicked) = ui.hit(cell);
                let name = if waiting { "…" } else { name };
                let ink = if waiting { ui.palette.a.mix(WHITE, 0.45) } else { WHITE };
                ui.label(name, 14.0 * scale, cell, Align::Center, ink);
                let under = line.bottom() - 7.0;
                let ink = ink.alpha(if waiting || hovered { 1.0 } else { 0.3 });
                ui.g.line((cell.x, under), (cell.right(), under), 1.2, ink);
                if clicked {
                    app.rebinding = if waiting { None } else { Some(i) };
                }
            }
            let line = row(app, "Hold to restart", "Keep this key down to start the song over");
            let waiting = app.rebinding == Some(RESTART_KEY);
            let name =
                if waiting { "Press a key…".into() } else { key_name(app.config.restart_key) };
            if ui.link(&name, value(line), Align::Right, waiting) {
                app.rebinding = if waiting { None } else { Some(RESTART_KEY) };
            }
            let line = row(app, "Notes move", "Auto does what the skin says");
            let selected = app.config.direction as usize;
            if let Some(i) = ui.segments(line, &["Auto", "Down", "Up"], selected) {
                app.config.direction = [Direction::Skin, Direction::Down, Direction::Up][i];
                app.changed();
            }
            let line = row(app, "Full screen style", "F11 goes to full screen and back");
            let selected = usize::from(app.config.full_screen == Layout::Blades);
            if let Some(i) = ui.segments(line, &["Dock", "Blades"], selected) {
                app.set_full_screen_style([Layout::Dock, Layout::Blades][i]);
            }
            let line = row(app, "Frame rate", FRAME_RATES[app.config.frame_rate as usize]);
            let selected = app.config.frame_rate as usize;
            if let Some(i) = ui.segments(line, &["60", "Screen", "240", "No limit"], selected) {
                app.config.frame_rate =
                    [FrameRate::Low, FrameRate::Screen, FrameRate::High, FrameRate::Unlimited][i];
                app.changed();
            }
            let line = row(app, "Sort songs by", "The order of the song list");
            let selected = app.config.sort as usize;
            if let Some(i) = ui.segments(line, &["Title", "Artist", "Stars"], selected) {
                app.config.sort = [Sort::Title, Sort::Artist, Sort::Stars][i];
                app.changed();
                app.refilter();
            }
            let line = row(app, "Always on top", "Ctrl+Alt+O hides and shows it from anywhere");
            if ui.toggle(line, app.config.always_on_top) {
                app.toggle_topmost();
                app.changed();
            }
            let line = row(app, "Show in Discord", "Friends see the song you play, and its mods");
            if ui.toggle(line, app.config.discord) {
                app.config.discord = !app.config.discord;
                app.changed();
            }
            let line = row(app, "Skin", "Your osu! skins work here too");
            if ui.link(app.skin_label().to_string().as_str(), value(line), Align::Right, false) {
                app.open(Overlay::Skins);
            }
            let line = row(app, "osu! folder", "You can also drop .osz and .osk files on the game");
            let folder = app.config.osu_folder.as_ref().map(|f| f.display().to_string());
            let folder = folder.unwrap_or_else(|| "Choose".into());
            if ui.link(&folder, value(line), Align::Right, false) {
                app.pick_osu_folder();
            }
        });
    }

    /// Whether the song on screen was started with other mods than the chosen ones.
    fn mods_waiting(&self) -> bool {
        let Screen::Play(play) = &self.screen else { return false };
        let running = (play.prepared.mods, play.options.no_fail, play.options.autoplay);
        running != (self.config.mods, self.config.no_fail, self.config.autoplay)
    }

    fn draw_mods(&mut self, ui: &Ui, area: Rect) {
        const SPEEDS: [u32; 5] = [50, 75, 100, 125, 150];
        let score = match self.config.mods.multiplier() {
            1.0 => "Full score".into(),
            part => format!("{:.0}% of the score", part * 100.0),
        };
        self.sheet(ui, area, "Mods", &score, |app, ui, content| {
            let mut mods = app.config.mods;
            let mut at = 0;
            let mut next = |app: &Self| {
                at += 1;
                app.slot(content, at - 1, MODS)
            };
            let line = next(app);
            app.option(ui, line, "Speed", "The pitch stays the same", false);
            let step = ui.stepper(line, &format!("{:.2}x", mods.rate()));
            mods.speed = mods
                .speed
                .saturating_add_signed(step * 5)
                .clamp(*Mods::SPEEDS.start(), *Mods::SPEEDS.end());
            let selected = SPEEDS.iter().position(|s| *s == mods.speed).unwrap_or(usize::MAX);
            let names = ["0.5x", "0.75x", "1x", "1.25x", "1.5x"];
            if let Some(i) = ui.segments(next(app), &names, selected) {
                mods.speed = SPEEDS[i];
            }

            let mut row = |app: &mut Self, name: &str, about: &'static str, on: bool| {
                let line = next(app);
                app.option(ui, line, name, about, on);
                ui.toggle(line, on)
            };
            // Opposites switch each other off.
            if row(app, "Hidden", "Notes fade out before they arrive", mods.hidden) {
                mods.hidden = !mods.hidden;
                mods.fade_in = false;
            }
            if row(app, "Fade in", "Notes appear halfway down", mods.fade_in) {
                mods.fade_in = !mods.fade_in;
                mods.hidden = false;
            }
            if row(app, "Hard rock", "Tighter timing, misses hurt more", mods.hard_rock) {
                mods.hard_rock = !mods.hard_rock;
                mods.easy = false;
            }
            if row(app, "Sudden death", "The first miss ends the song", mods.sudden_death) {
                mods.sudden_death = !mods.sudden_death;
                app.config.no_fail = false;
            }
            if row(app, "Easy", "Looser timing, misses hurt less", mods.easy) {
                mods.easy = !mods.easy;
                mods.hard_rock = false;
            }
            if row(app, "Never fail", "Play on with no health left", app.config.no_fail) {
                app.config.no_fail = !app.config.no_fail;
                mods.sudden_death = false;
                app.changed();
            }
            if row(app, "Mirror", "Left and right swap places", mods.mirror) {
                mods.mirror = !mods.mirror;
            }
            if row(app, "Random", "Columns change places every time", mods.random) {
                mods.random = !mods.random;
            }
            if row(app, "Autoplay", "The game plays and you watch", app.config.autoplay) {
                app.config.autoplay = !app.config.autoplay;
            }

            let line = next(app);
            let foot = rect(line.x, line.y + 6.0, line.w, line.h);
            let any = mods != Mods::default() || app.config.no_fail || app.config.autoplay;
            if any && ui.link("Turn all off", foot, Align::Left, false) {
                mods = Mods::default();
                app.config.no_fail = false;
                app.config.autoplay = false;
                app.changed();
            }
            app.config.mods = mods;
            if app.mods_waiting() && ui.link("Restart with these", foot, Align::Right, true) {
                app.retry();
            }
        });
    }

    fn draw_skins(&mut self, ui: &Ui, area: Rect) {
        let mut chosen = None;
        self.sheet(
            ui,
            area,
            "Skins",
            "Yours from osu! come after the built-in ones",
            |app, ui, content| {
                for i in 0..app.skins.len() {
                    let line = app.slot(content, i, app.skins.len());
                    if line.bottom() < area.y || line.y > area.bottom() {
                        continue;
                    }
                    let skin = &app.skins[i];
                    let (id, label, note) = (skin.id.clone(), skin.label.clone(), skin.note);
                    let active = id == app.config.skin;
                    let (hovered, clicked) = ui.hit(line);
                    let mut room = line.w;
                    match id.strip_prefix("builtin:").and_then(Theme::from_name) {
                        // A taste of the notes themselves.
                        Some(theme) => {
                            let column = 30.0;
                            let left = line.right() - column * 4.0;
                            let (top, hit, bottom) =
                                (line.y - 500.0, line.center().1, line.bottom());
                            let palette = ui.palette;
                            let lanes = Lanes { left, column, count: 4, top, hit, bottom, palette };
                            for key in 0..4 {
                                theme.draw_note(ui.g, &lanes, key, hit, None, 1.0, false);
                            }
                            room -= column * 4.0 + 14.0;
                        }
                        None if note != "osu! skin" => {
                            ui.label(note, 12.0, line, Align::Right, WHITE.alpha(0.5));
                            room -= ui.g.text_width(note, Font::Regular, 12.0) + 14.0;
                        }
                        None => {}
                    }
                    let shown = ui.g.text_width(&label, Font::Regular, 14.5).min(room - 18.0);
                    let name = rect(line.x, line.y, shown + 1.0, line.h);
                    let ink = WHITE.alpha(if hovered || active { 1.0 } else { 0.72 });
                    ui.label(&label, 14.5, name, Align::Left, ink);
                    if hovered {
                        app.side.tick_to = Some(line.center().1);
                    }
                    if active {
                        let at = (name.right() + 12.0, line.center().1);
                        let light = ui.palette.a.mix(WHITE, 0.25);
                        ui.g.circle(at, 7.0, light.alpha(0.22));
                        ui.g.circle(at, 3.6, light.mix(WHITE, 0.4));
                    }
                    if clicked {
                        chosen = Some(id);
                    }
                }
            },
        );
        if let Some(id) = chosen {
            self.choose_skin(id);
        }
    }

    pub fn draw_toast(&mut self, ui: &Ui, area: Rect, now: Instant) {
        let Some((text, at)) = &self.toast else { return };
        let age = now.saturating_duration_since(*at).as_secs_f32();
        let duration = if text.len() > 24 { 2.4 } else { 1.0 };
        if age > duration {
            self.toast = None;
            return;
        }
        let opacity = ease_out(age / 0.15) * ((duration - age) / 0.25).clamp(0.0, 1.0);
        let width = (ui.g.text_width(text, Font::Semibold, 13.5) + 36.0).min(area.w - 24.0);
        let pill = rect(area.center().0 - width / 2.0, area.y + 72.0, width, 34.0);
        ui.g.fill_round(pill, 17.0, INK.alpha(0.86 * opacity));
        ui.g.stroke_round(pill, 17.0, 1.0, WHITE.alpha(0.2 * opacity));
        let color = WHITE.alpha(opacity);
        ui.g.text(text, Font::Semibold, 13.5, pill.inset_x(10.0), Align::Center, color);
    }
}

/// R, O, S and U as strokes in a unit square.
fn lettering() -> [Vec<Vec<(f32, f32)>>; 4] {
    let arc = |(cx, cy): (f32, f32), (rx, ry): (f32, f32), from: f32, to: f32| {
        (0..=20).map(move |i| {
            let angle = (from + (to - from) * i as f32 / 20.0).to_radians();
            (cx + rx * angle.cos(), cy + ry * angle.sin())
        })
    };
    let mut r = vec![(0.0, 1.0), (0.0, 0.0)];
    r.extend(arc((0.55, 0.28), (0.45, 0.28), -90.0, 90.0));
    r.push((0.0, 0.56));
    let o = arc((0.5, 0.5), (0.5, 0.5), 0.0, 360.0).collect();
    let mut s: Vec<_> = arc((0.5, 0.25), (0.5, 0.25), -35.0, -270.0).collect();
    s.extend(arc((0.5, 0.75), (0.5, 0.25), -90.0, 145.0));
    let mut u = vec![(0.0, 0.0)];
    u.extend(arc((0.5, 0.6), (0.5, 0.4), 180.0, 0.0));
    u.push((1.0, 0.0));
    [vec![r, vec![(0.5, 0.56), (1.0, 1.0)]], vec![o], vec![s], vec![u]]
}

/// The largest size, down to `min`, at which the text fits the width.
fn fit(ui: &Ui, text: &str, font: Font, size: f32, min: f32, width: f32) -> f32 {
    let natural = ui.g.text_width(text, font, size);
    if natural <= width { size } else { (size * width / natural).floor().max(min) }
}

fn clock(ms: f64) -> String {
    let seconds = (ms / 1000.0) as u32;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn rank_color(rank: Rank) -> Color {
    match rank {
        Rank::SS => rgb(0xffe9a0),
        Rank::S => GOLD,
        Rank::A => rgb(0x7fe07a),
        Rank::B => rgb(0x6cb6ff),
        Rank::C => rgb(0xd79bff),
        Rank::D => rgb(0xff7a86),
    }
}
