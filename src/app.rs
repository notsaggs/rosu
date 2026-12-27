//! The application: owns every part, routes input and decides what is on screen.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::HANDLE;
use windows_numerics::Matrix3x2;

use crate::audio::{Audio, Pcm};
use crate::config::{
    BestScore, Config, Direction, Layout, OsuPreferences, Scores, Sort, Storage, find_osu,
};
use crate::discord::{Discord, Presence};
use crate::gfx::{Gfx, Image, Rect, rect};
use crate::library::{Cache, Entry, Package, ScanEvent, import, subfolders};
use crate::loader::{CoverSize, Loader, Message};
use crate::palette::Palette;
use crate::play::{Options, Play, Prepared, State};
use crate::playfield::{View, ease_out};
use crate::skin::{RawSkin, SkinArt};
use crate::theme::Theme;
use crate::ui::{Pointer, Ui};
use crate::window::{self, Alarm, Cursor, Input, Window};

const VK_BACK: u16 = 0x08;
const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0d;
const VK_ESCAPE: u16 = 0x1b;
const VK_SPACE: u16 = 0x20;
const VK_PRIOR: u16 = 0x21;
const VK_NEXT: u16 = 0x22;
const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_LEFT: u16 = 0x25;
const VK_UP: u16 = 0x26;
const VK_RIGHT: u16 = 0x27;
const VK_DOWN: u16 = 0x28;
const VK_F1: u16 = 0x70;
const VK_F2: u16 = 0x71;
const VK_F3: u16 = 0x72;
const VK_F4: u16 = 0x73;
const VK_F5: u16 = 0x74;
const VK_F6: u16 = 0x75;
const VK_F11: u16 = 0x7a;

/// Stands for the restart key where the number of a column is expected.
pub const RESTART_KEY: usize = usize::MAX;
/// How long the restart key has to be held.
const RESTART_HOLD: Duration = Duration::from_millis(400);

pub enum Screen {
    Select,
    Play(Box<Play>),
    Results(Box<Play>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Overlay {
    None,
    Settings,
    Skins,
    Mods,
}

pub enum Cover {
    Loading,
    Ready(Image, Palette),
    Missing,
}

/// A map that is being loaded and will start as soon as it and its skin are ready.
struct Starting {
    request: u64,
    entry: Entry,
    prepared: Option<Box<Prepared>>,
}

struct FolderSkin {
    name: String,
    keys: usize,
    art: Option<SkinArt>,
}

pub struct SkinChoice {
    /// Value stored in the settings.
    pub id: String,
    pub label: String,
    pub note: &'static str,
}

#[derive(Clone, Copy)]
struct Edges {
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
}

impl Edges {
    fn any(self) -> bool {
        self.left || self.right || self.top || self.bottom
    }

    fn cursor(self) -> Cursor {
        match (self.left, self.right, self.top, self.bottom) {
            (true, _, true, _) | (_, true, _, true) => Cursor::Falling,
            (_, true, true, _) | (true, _, _, true) => Cursor::Rising,
            (true, ..) | (_, true, ..) => Cursor::Horizontal,
            _ => Cursor::Vertical,
        }
    }
}

/// Moving (`edges` is `None`) or resizing the window with the mouse. Done by hand because the
/// system's own drag loop would freeze the game for as long as the button is down.
struct Drag {
    edges: Option<Edges>,
    from: (i32, i32),
    area: [i32; 4],
}

/// How drawing units map to the window.
#[derive(Clone, Copy, Debug)]
pub struct Canvas {
    /// Pixels per unit.
    pub scale: f32,
    /// Size of the whole canvas, in units.
    pub size: (f32, f32),
    /// The part of the canvas that the window covers.
    pub region: Rect,
}

impl Canvas {
    fn transform(&self) -> Matrix3x2 {
        let mut transform = Matrix3x2::scale(self.scale, self.scale);
        transform.m31 = -self.region.x * self.scale;
        transform.m32 = -self.region.y * self.scale;
        transform
    }
}

/// When the intro starts to make way for the songs, and when it is over, in seconds.
const INTRO: (f32, f32) = (1.6, 2.0);

/// Sizes of the menu beside the game, in units.
pub mod side {
    /// Distance of the line from the game.
    pub const LINE_AT: f32 = 16.0;
    /// Extra distance where the shade has to fade out on the side of the game as well.
    pub const LEAD: f32 = 60.0;
    /// From the line to the words.
    pub const GAP: f32 = 26.0;
    pub const CONTENT: f32 = 320.0;
    pub const HEADER: f32 = 116.0;
    /// How far the shade reaches beyond what it is under.
    pub const SPREAD: f32 = 136.0;
    pub const REST: (f32, f32) = (34.0, 210.0);
    pub const WORDS: (f32, f32) = (312.0, 374.0);
    /// The same for two columns, and the most height they take.
    pub const WIDE_HEADER: f32 = 92.0;
    pub const WIDE: (f32, f32) = (2.0 * (COLUMN + COLUMN_GAP + SPREAD - 14.0), WIDE_HEADER + 160.0);
    pub const WIDE_MOST: f32 = 640.0;
    pub const COLUMN: f32 = 310.0;
    /// From a column to the line in the middle.
    pub const COLUMN_GAP: f32 = 40.0;
    /// Room for the bar of the dock.
    pub const DOCK_BAR: f32 = 82.0;
    /// Width, and height on top of the options.
    pub const PANEL: (f32, f32) = (LINE_AT + GAP + CONTENT + SPREAD - 36.0, HEADER + 160.0);
}

/// The pane beside the window.
pub const SIDE: usize = 0;

/// The menu beside the game: a line of light, that opens into words, that open into options.
pub struct Side {
    /// Strength of the line, 0.0 to 1.0, like the two below.
    pub line: f32,
    pub words: f32,
    pub open: f32,
    /// When the mouse was last there.
    pub near: Option<Instant>,
    /// Where the light on the line rests, and how strong it is.
    pub tick: (f32, f32),
    pub tick_to: Option<f32>,
    /// Says more about the option under the mouse.
    pub hint: &'static str,
    /// Whether it is on the right of the game, and how far the line is from that side.
    pub right: bool,
    /// Two columns with the line between them.
    pub wide: bool,
    pub line_at: f32,
}

type LineLook = ((i32, i32), f32, Palette, (f32, f32, bool, bool));

/// One of the small windows that float beside the main one.
#[derive(Clone, Copy)]
pub struct Pane {
    pub pointer: Pointer,
    /// Where it was last placed, unless it is hidden.
    pub area: Option<[i32; 4]>,
    /// What its picture shows, while that is only the line: size, scale, and how the line looks.
    drawn: Option<LineLook>,
}

pub struct App {
    pub config: Config,
    pub scores: Scores,
    pub screen: Screen,
    pub overlay: Overlay,
    pub entries: Vec<Entry>,
    /// Songs that pass the search and the key filter, in display order. Each one lists its
    /// difficulties, easiest first, as indices into `entries`.
    pub shown: Vec<Vec<usize>>,
    /// Index into `shown`.
    pub selected: usize,
    /// Index into the selected song's difficulties.
    pub difficulty: usize,
    /// Stars of the last difficulty the player picked, to offer something similar in other songs.
    wanted_stars: f32,
    /// Follows `selected` smoothly; the full-screen layouts turn their carousel with it.
    pub glide: f32,
    /// Picture shown behind the selected song and since when, and the one it replaced.
    pub art: (Option<PathBuf>, Instant),
    pub old_art: Option<PathBuf>,
    pub palette: Palette,
    last_frame: Instant,
    pub search: String,
    /// The search box was clicked: it shows a caret and gets what is typed, until a click elsewhere.
    pub searching: bool,
    /// Since when the restart key is down.
    restart_held: Option<Instant>,
    caret_shown: bool,
    pub panes: [Pane; window::PANES],
    pub side: Side,
    /// What the panel shows, also while it fades out.
    pub panel: Overlay,
    /// Where the window goes once the frame for that place is ready.
    pending_area: Option<[i32; 4]>,
    pub list_scroll: f32,
    pub list_target: f32,
    /// Set when the selection moved by keyboard and the list has to follow it.
    pub reveal: bool,
    pub overlay_scroll: f32,
    covers: HashMap<(PathBuf, CoverSize), Cover>,
    pub skins: Vec<SkinChoice>,
    pub scanning: Option<(usize, usize)>,
    pub rebinding: Option<usize>,
    /// Key mode picked in the settings, instead of the one of the song.
    pub key_mode: Option<u8>,
    pub toast: Option<(String, Instant)>,
    /// Best score before the play shown on the results screen.
    pub previous_best: Option<BestScore>,
    pub mouse_moved: Instant,
    /// Where the mouse was then, on the screen.
    mouse_rest: (i32, i32),
    /// Seconds since the app opened, while its logo is on screen.
    pub intro: Option<f32>,
    discord: Option<Discord>,
    /// When to look again at what Discord should show.
    discord_due: Instant,
    opened: SystemTime,
    pub audio: Audio,

    storage: Storage,
    loader: Loader,
    window: Option<Window>,
    gfx: Option<Gfx>,
    folder_skin: Option<FolderSkin>,
    starting: Option<Starting>,
    requests: u64,
    /// How many scans of the library were started; only the last one counts.
    scans: u64,
    preview_due: Option<Instant>,
    /// Audio file of the current preview, its samples, and the playing track.
    preview: Option<(PathBuf, Option<Arc<Pcm>>, u64)>,
    pointer: Pointer,
    drag: Option<Drag>,
    pub size: (u32, u32),
    redraw_until: Instant,
    unsaved_since: Option<Instant>,
    quit: bool,
}

pub fn run(args: &[String]) -> Result<(), String> {
    window::enable_dpi_awareness();
    if args.first().is_some_and(|a| a == "--snapshot") {
        return crate::snapshot::run(&args[1..]);
    }
    let storage = Storage::open();
    let mut config = load_config(&storage);
    config.autoplay = args.iter().any(|a| a == "--autoplay");
    let work = window::primary_work_area();
    let area = config.window.filter(|a| window::is_reachable(*a)).unwrap_or_else(|| {
        // First run: on the right, leaving the middle of the desktop free.
        let h = 840.min(work[3] - 40);
        [work[0] + work[2] - 430 - 60, work[1] + (work[3] - h) / 2, 430, h]
    });
    let window = Window::open("ROSU", area, config.always_on_top)
        .map_err(|e| format!("Could not open the window: {e}"))?;
    let size = (area[2] as u32, area[3] as u32);
    let gfx =
        new_graphics(Some(&window), size).map_err(|e| format!("Could not start Direct2D: {e}"))?;
    let mut app = App::new(storage, config, gfx, size);
    app.window = Some(window);
    app.intro = Some(0.0);
    app.discord = Discord::start();
    app.rescan();
    app.main_loop();
    Ok(())
}

pub fn new_graphics(window: Option<&Window>, size: (u32, u32)) -> windows::core::Result<Gfx> {
    let mut windows = [None; 1 + window::PANES];
    if let Some(window) = window {
        windows[0] = Some(window.hwnd);
        for (slot, pane) in windows[1..].iter_mut().zip(window.panes) {
            *slot = Some(pane);
        }
    }
    Gfx::new(&windows, size)
}

pub fn load_config(storage: &Storage) -> Config {
    let saved = storage.load_config();
    let first_run = saved.is_none();
    let mut config = saved.unwrap_or_default();
    // Also looks again when osu! was moved. A folder that is only out of reach, such as one on an
    // unplugged drive, stays as it is unless another one turns up.
    if first_run || config.osu_folder.as_ref().is_some_and(|f| !f.is_dir()) {
        config.osu_folder = find_osu().or(config.osu_folder);
    }
    // Start from what the player already uses in osu!.
    let preferences = config.osu_folder.as_deref().map(OsuPreferences::read).unwrap_or_default();
    if let Some(speed) = preferences.scroll_speed.filter(|_| first_run) {
        config.scroll_speed = speed.clamp(1, 40);
    }
    if !config.volume_matched {
        let [master, music, effects] = preferences.volumes;
        let defaults = Config::default();
        // osu!'s sliders are linear and multiply; the ones here are squared later.
        let matched = |own: Option<f32>, other: f32| match (master, own) {
            (None, None) => other,
            (master, own) => (master.unwrap_or(1.0) * own.unwrap_or(1.0)).sqrt(),
        };
        config.music_volume = matched(music, defaults.music_volume);
        config.effects_volume = matched(effects, defaults.effects_volume);
        config.volume_matched = true;
    }
    config
}

/// Windows reports movement now and then while the mouse lies still, and hitting the keys shakes it
/// a little: neither may bring up the controls during a song.
fn really_moved(rest: (i32, i32), at: (i32, i32)) -> bool {
    const SHAKE: i32 = 8;
    (at.0 - rest.0).abs() > SHAKE || (at.1 - rest.1).abs() > SHAKE
}

impl App {
    pub fn new(storage: Storage, config: Config, gfx: Gfx, size: (u32, u32)) -> Self {
        let audio = Audio::start();
        audio.set_volume(config.music_volume, config.effects_volume);
        let now = Instant::now();
        let mut app = Self {
            scores: storage.load("scores.json").unwrap_or_default(),
            config,
            screen: Screen::Select,
            overlay: Overlay::None,
            entries: Vec::new(),
            shown: Vec::new(),
            selected: 0,
            difficulty: 0,
            wanted_stars: 3.0,
            glide: 0.0,
            art: (None, now),
            old_art: None,
            palette: Palette::default(),
            last_frame: now,
            search: String::new(),
            searching: false,
            restart_held: None,
            caret_shown: false,
            panes: [Pane { pointer: Pointer::NONE, area: None, drawn: None }; window::PANES],
            side: Side {
                line: 0.0,
                words: 0.0,
                open: 0.0,
                near: None,
                tick: (0.0, 0.0),
                tick_to: None,
                hint: "",
                right: true,
                wide: false,
                line_at: 0.0,
            },
            panel: Overlay::Settings,
            pending_area: None,
            list_scroll: 0.0,
            list_target: 0.0,
            reveal: false,
            overlay_scroll: 0.0,
            covers: HashMap::new(),
            skins: Vec::new(),
            scanning: None,
            rebinding: None,
            key_mode: None,
            toast: None,
            previous_best: None,
            mouse_moved: now,
            mouse_rest: (0, 0),
            intro: None,
            discord: None,
            discord_due: now,
            opened: SystemTime::now(),
            audio,
            storage,
            loader: Loader::default(),
            window: None,
            gfx: Some(gfx),
            folder_skin: None,
            starting: None,
            requests: 0,
            scans: 0,
            preview_due: None,
            preview: None,
            pointer: Pointer::NONE,
            drag: None,
            size,
            redraw_until: now,
            unsaved_since: None,
            quit: false,
        };
        app.list_skins();
        app
    }

    fn main_loop(&mut self) {
        let mut frame_ready = false;
        let alarm = Alarm::new();
        let mut due = Instant::now();
        while !self.quit {
            let now = Instant::now();
            let minimized = self.window().minimized();
            let animating =
                !minimized && (self.playing() || self.intro.is_some() || now < self.redraw_until);
            let (synced, period) = self.config.frame_rate.pace(self.playing());
            let waitable: Option<HANDLE> =
                self.gfx.as_ref().and_then(Gfx::frame_ready).filter(|_| animating && !frame_ready);
            let early = due.saturating_duration_since(now);
            if animating && frame_ready && !early.is_zero() {
                // There is room for a frame, but it is not time for it yet.
                let alarm = alarm.as_ref().and_then(|a| a.after(early));
                self.window().wait(alarm, Some(early.as_millis() as u32 + 1));
            } else {
                let timeout = match (animating, frame_ready) {
                    (true, true) => 0,
                    (true, false) => 100,
                    // Nothing moves: sleep, waking up now and then for previews and saving.
                    (false, _) => 200,
                };
                frame_ready |= self.window().wait(waitable, Some(timeout));
            }

            while let Ok(input) = self.window().input.try_recv() {
                self.redraw_until = Instant::now() + Duration::from_millis(900);
                self.on_input(input);
            }
            self.receive();
            self.tick(Instant::now());
            // A lost signal must not stop the drawing for good.
            let overdue = self.last_frame.elapsed() > Duration::from_millis(150);
            let now = Instant::now();
            if animating && now >= due && (frame_ready || waitable.is_none() || overdue) {
                if let Some(gfx) = &self.gfx {
                    gfx.synced.set(synced);
                }
                // A late frame does not make the next one early.
                due = period.map_or(now, |period| (due + period).max(now));
                self.frame(now);
                frame_ready = false;
            }
        }
        self.remember_area();
        self.save();
    }

    fn window_minimized(&self) -> bool {
        self.window.as_ref().is_some_and(Window::minimized)
    }

    fn window(&self) -> &Window {
        self.window.as_ref().expect("the main loop only runs with a window")
    }

    fn playing(&self) -> bool {
        matches!(&self.screen, Screen::Play(p) if p.state == State::Running)
    }

    // ----- Frame -------------------------------------------------------------------------------

    fn window_canvas(&self, choose: impl Fn(&dyn Fn(f32, f32) -> f32) -> f32) -> Canvas {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let dpi = self.window.as_ref().map_or(1.0, Window::dpi_scale);
        let scale = choose(&|cw, ch| (w / cw).min(h / ch) / dpi) * dpi;
        let size = (w / scale, h / scale);
        Canvas { scale, size, region: rect(0.0, 0.0, size.0, size.1) }
    }

    pub fn canvas(&self) -> Canvas {
        if self.config.layout != Layout::Window {
            let [_, _, sw, sh] = self.screen_area();
            let scale = full_screen_scale(sw, sh);
            let size = (sw / scale, sh / scale);
            return Canvas { scale, size, region: self.region(size) };
        }
        // Small windows show less rather than shrinking the text beyond reading.
        self.window_canvas(|fit| match self.screen {
            Screen::Results(_) => fit(400.0, 610.0).clamp(0.55, 1.7),
            Screen::Play(_) => fit(380.0, 680.0).clamp(0.62, 1.9),
            Screen::Select => fit(430.0, 760.0).max(fit(800.0, 500.0)).clamp(0.74, 1.7),
        })
    }

    /// The part of a full-screen layout that has something on it. The window covers only that,
    /// so the rest of the screen still takes clicks.
    fn region(&self, (w, h): (f32, f32)) -> Rect {
        let center = w / 2.0;
        if matches!(self.screen, Screen::Results(_)) {
            let height = (h - 40.0).min(800.0);
            return rect(center - 235.0, (h - height) / 2.0, 470.0, height);
        }
        match (self.config.layout, &self.screen) {
            (Layout::Blades, Screen::Select) => rect(w - 960.0, 0.0, 960.0, h),
            (Layout::Blades, _) => rect(center - 550.0, 0.0, 1100.0, h),
            (_, Screen::Select) => rect(center - 740.0, h - 486.0, 1480.0, 486.0),
            _ => rect(center - 330.0, 0.0, 660.0, h),
        }
    }

    /// Usable screen area for the full-screen layouts.
    fn screen_area(&self) -> [f32; 4] {
        let Some(window) = &self.window else { return [0.0, 0.0, 1920.0, 1032.0] };
        let mut area = window.work_area().map(|v| v as f32);
        // The dock sits where a floating taskbar would be.
        if self.config.layout == Layout::Dock && window.taskbar_floats() {
            area[3] -= 64.0 * window.dpi_scale();
        }
        area
    }

    /// Where the window has to be for the next frame, when that is not where it is.
    fn wanted_area(&mut self) -> Option<[i32; 4]> {
        if self.config.layout == Layout::Window {
            return self.dragged_area().or(self.pending_area.take());
        }
        let canvas = self.canvas();
        let [sx, sy, ..] = self.screen_area();
        let (r, scale) = (canvas.region, canvas.scale);
        let area = [sx + r.x * scale, sy + r.y * scale, r.w * scale, r.h * scale];
        Some(area.map(|v| v.round() as i32))
    }

    fn remember_area(&mut self) {
        if let Some(window) = &self.window
            && self.config.layout == Layout::Window
            && !window.minimized()
        {
            self.config.window = Some(window.area());
        }
    }

    pub fn toggle_full_screen(&mut self) {
        let to = match self.config.layout {
            Layout::Window => self.config.full_screen,
            _ => Layout::Window,
        };
        self.set_layout(to);
    }

    pub fn set_full_screen_style(&mut self, style: Layout) {
        self.config.full_screen = style;
        if self.config.layout != Layout::Window {
            self.set_layout(style);
        }
        self.changed();
    }

    pub fn set_layout(&mut self, layout: Layout) {
        self.remember_area();
        self.drag = None;
        self.config.layout = layout;
        self.pending_area = self.config.window.filter(|_| layout == Layout::Window);
        self.reveal = true;
        self.pointer = Pointer::NONE;
        self.changed();
    }

    /// Advances everything that moves on its own.
    fn animate(&mut self, now: Instant) {
        let dt = now.saturating_duration_since(self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        // Turn at most a few places; the rest of a long jump is skipped.
        let target = self.selected as f32;
        self.glide = self.glide.clamp(target - 4.0, target + 4.0);
        self.glide += (target - self.glide) * (1.0 - (-dt * 13.0).exp());
        if (self.glide - target).abs() < 0.002 {
            self.glide = target;
        }
        if let Some(t) = &mut self.intro {
            // A slow first frame must not swallow part of it.
            *t += dt.min(0.034);
            if *t >= INTRO.1 {
                self.intro = None;
                self.redraw_until = self.redraw_until.max(now + Duration::from_millis(400));
            }
        }
        self.animate_side(now, dt);
        let entry = match &self.screen {
            Screen::Play(play) | Screen::Results(play) => Some(&play.entry),
            Screen::Select => self.selected_entry(),
        };
        let path = entry.and_then(Entry::background_path);
        let wanted = path.and_then(|path| {
            [CoverSize::Full, CoverSize::Thumbnail].into_iter().find_map(|size| {
                match self.covers.get(&(path.clone(), size)) {
                    Some(Cover::Ready(_, palette)) => Some(*palette),
                    _ => None,
                }
            })
        });
        if let Some(wanted) = wanted {
            // Arrives at some point, so that nothing has to be drawn again for a change that
            // nobody can see.
            self.palette = match self.palette.is_close(wanted) {
                true => wanted,
                false => self.palette.mix(wanted, 1.0 - (-dt * 7.0).exp()),
            };
        }
    }

    pub fn frame(&mut self, now: Instant) {
        self.animate(now);
        let wanted = self.wanted_area().filter(|_| !self.window_minimized());
        let current = self.window.as_ref().map(Window::area);
        if let Some(area) = wanted.or(current) {
            self.size = (area[2].max(1) as u32, area[3].max(1) as u32);
        }
        let game = wanted.or(current).unwrap_or([120, 60, self.size.0 as i32, self.size.1 as i32]);
        let places = self.pane_places(game);
        // Gone when the graphics card could not be had back at once.
        let Some(mut gfx) = self.gfx.take() else { return self.rebuild_graphics() };
        let mut result = gfx.resize(0, self.size);
        if result.is_ok() {
            gfx.begin(0);
            let claimed = Cell::new(false);
            let cursor = Cell::new(Cursor::Arrow);
            let ui = Ui {
                g: &gfx,
                pointer: match self.drag.is_some() || self.intro.is_some() {
                    true => Pointer::NONE,
                    false => self.pointer,
                },
                claimed: &claimed,
                cursor: &cursor,
                palette: self.palette,
            };
            let canvas = self.canvas();
            gfx.set_transform(canvas.transform());
            let shown = self.intro.map_or(1.0, |t| ((t - INTRO.0) / (INTRO.1 - INTRO.0)).max(0.0));
            gfx.faded(canvas.region.inset(-60.0), shown, || {
                self.draw_screen(&ui, canvas.size, canvas.region, now);
                self.draw_toast(&ui, canvas.region, now);
            });
            if let Some(t) = self.intro {
                self.draw_intro(&ui, canvas.region, t, 1.0 - shown);
            }
            result = gfx.end();
            for (i, place) in places.into_iter().enumerate() {
                if result.is_ok() {
                    result = self.draw_pane(&mut gfx, i, place);
                }
            }
            // The windows follow their pictures. The other way round, the old picture would show in
            // the new place for a moment, and the content would jump while an edge is dragged.
            self.arrange(wanted.filter(|w| current != Some(*w)), places);
            self.after_frame(claimed.get(), cursor.get());
        }
        self.gfx = Some(gfx);
        if result.is_err() {
            self.rebuild_graphics();
        }
    }

    /// The full-screen song lists have buttons of their own instead of the line.
    pub fn has_line(&self) -> bool {
        self.config.layout == Layout::Window || !matches!(self.screen, Screen::Select)
    }

    fn animate_side(&mut self, now: Instant, dt: f32) {
        // While a song runs, a mouse that was left there does not count.
        let resting = now.saturating_duration_since(self.mouse_moved) > Duration::from_millis(1400);
        let idle = resting && self.playing();
        let (line, open) = (self.has_line(), self.overlay != Overlay::None);
        if self.panes[SIDE].pointer.at != Pointer::NONE.at && !idle {
            self.side.near = Some(now);
        }
        let side = &mut self.side;
        let near = side.near.is_some_and(|at| now.saturating_duration_since(at).as_millis() < 260);
        let line = line && self.intro.is_none();
        let line = match (line, idle && !open) {
            (false, _) => 0.0,
            (true, true) => 0.2,
            (true, false) => 1.0,
        };
        let words = f32::from(u8::from(near && !open && line > 0.0));
        let open = f32::from(u8::from(open));
        for (value, to, time) in [
            (&mut side.line, line, 0.25),
            (&mut side.words, words, 0.2),
            (&mut side.open, open, 0.22),
            (&mut side.tick.1, side.tick_to.map_or(0.0, |_| 1.0), 0.15),
        ] {
            *value += (to - *value).clamp(-dt / time, dt / time);
        }
        if let Some(to) = side.tick_to {
            let quick = if side.tick.1 < 0.2 { 1.0 } else { 1.0 - (-dt * 22.0).exp() };
            side.tick.0 += (to - side.tick.0) * quick;
        }
    }

    /// Where the menu goes, beside the game: only as large as what it shows, as it takes the mouse
    /// from whatever is under it.
    fn pane_places(&mut self, game: [i32; 4]) -> [Option<[i32; 4]>; window::PANES] {
        let work = match &self.window {
            Some(window) => window.work_area(),
            None => [0, 0, 1920, 1032],
        }
        .map(|v| v as f32);
        let layout = self.config.layout;
        let s = self.pane_scale();
        // Everything below is in units, not pixels.
        let work = rect(work[0] / s, work[1] / s, work[2] / s, work[3] / s);
        let [x, y, w, h] = game.map(|v| v as f32 / s);
        let game = rect(x, y, w, h);
        // In full screen the lanes are what counts, not the window around them.
        let anchor = match (layout, &self.screen) {
            (Layout::Dock, Screen::Play(_)) => rect(game.center().0 - 214.0, y, 428.0, h),
            (Layout::Blades, Screen::Play(_)) => rect(game.center().0 - 236.0, y, 472.0, h),
            _ => game,
        };
        let has_line = self.has_line();
        // Next to a small window the shade shows above and below it, so there it needs room to
        // fade out on that side too.
        let lead = |shade: f32| match has_line {
            true => ((shade - anchor.h) / 2.0).clamp(0.0, side::LEAD),
            false => side::LEAD,
        };
        let (closed, lead) = (lead(400.0), lead(700.0));
        let wide = lead + side::PANEL.0;
        let (left_room, right_room) = (anchor.x - work.x, work.right() - anchor.right());
        let right = !has_line || right_room >= wide - 60.0 || right_room >= left_room;
        let (lead_inside, w, h) = if self.side.open > 0.0 {
            let content = self.panel_height() + side::PANEL.1;
            let room = if has_line { (anchor.h + 90.0).max(600.0) } else { work.h };
            let glide = (lead - closed) * ease_out(self.side.open);
            (closed + glide, wide, content.min(room).min(work.h))
        } else if self.side.words > 0.0 {
            (closed, closed + side::WORDS.0, side::WORDS.1)
        } else {
            (0.0, side::REST.0, side::REST.1)
        };
        self.side.right = right;
        self.side.line_at = lead_inside + side::LINE_AT;
        let gone = !has_line && self.side.open <= 0.0;
        let outside = (closed - lead_inside).max(0.0);
        // In the full-screen lists the menu takes the place of the songs: over the dock in two
        // columns, or on the right where the blades come from.
        let spread = !has_line && layout == Layout::Dock;
        self.side.wide = spread;
        let (w, h) = match spread {
            true => (side::WIDE.0, (self.panel_height() + side::WIDE.1).min(side::WIDE_MOST)),
            false => (w, h),
        };
        let x = match (has_line, right) {
            _ if spread => game.center().0 - w / 2.0,
            (true, true) => anchor.right() + outside,
            (true, false) => anchor.x - outside - w,
            (false, _) => work.right() - w,
        };
        let x = x.min(work.right() - w).max(work.x);
        let y = match has_line {
            _ if spread => game.bottom() - side::DOCK_BAR - h,
            true => anchor.center().1 - h / 2.0,
            // Below the search and the buttons.
            false => work.center().1 + 24.0 - h / 2.0,
        };
        let y = y.min(work.bottom() - h).max(work.y);
        [(!gone).then(|| [x, y, w, h].map(|v| (v * s).round() as i32))]
    }

    /// Pixels per unit in the panes.
    fn pane_scale(&self) -> f32 {
        match self.config.layout {
            Layout::Window => self.window.as_ref().map_or(1.0, Window::dpi_scale),
            _ => self.canvas().scale,
        }
    }

    fn draw_pane(
        &mut self,
        gfx: &mut Gfx,
        index: usize,
        place: Option<[i32; 4]>,
    ) -> windows::core::Result<()> {
        let Some([_, _, w, h]) = place else { return Ok(()) };
        let scale = self.pane_scale();
        // The line hardly ever changes, and it is there during the whole song.
        let side = &self.side;
        let resting = side.words <= 0.0 && side.open <= 0.0;
        let look = (side.line, side.line_at, side.right, side.wide);
        let drawn = resting.then_some(((w, h), scale, self.palette, look));
        if drawn.is_some() && self.panes[index].drawn == drawn {
            self.panes[index].pointer.settle();
            return Ok(());
        }
        self.panes[index].drawn = drawn;
        gfx.resize(1 + index, (w.max(1) as u32, h.max(1) as u32))?;
        gfx.begin(1 + index);
        let claimed = Cell::new(false);
        let cursor = Cell::new(Cursor::Arrow);
        let ui = Ui {
            g: gfx,
            pointer: self.panes[index].pointer,
            claimed: &claimed,
            cursor: &cursor,
            palette: self.palette,
        };
        let area = rect(0.0, 0.0, w as f32 / scale, h as f32 / scale);
        gfx.set_transform(Matrix3x2::scale(scale, scale));
        self.draw_side(&ui, area);
        let result = gfx.end();
        let pointer = &mut self.panes[index].pointer;
        pointer.settle();
        if pointer.at != Pointer::NONE.at
            && let Some(window) = &self.window
        {
            window.set_cursor(cursor.get());
        }
        result
    }

    fn arrange(&mut self, main: Option<[i32; 4]>, places: [Option<[i32; 4]>; window::PANES]) {
        let mut moves = Vec::with_capacity(1 + window::PANES);
        for (i, place) in places.into_iter().enumerate() {
            if self.panes[i].area == place {
                continue;
            }
            // The mouse stays where it is while the pane grows around it.
            if let (Some(old), Some(new)) = (self.panes[i].area, place) {
                let scale = self.pane_scale();
                let by = ((old[0] - new[0]) as f32 / scale, (old[1] - new[1]) as f32 / scale);
                let pointer = &mut self.panes[i].pointer;
                if pointer.at != Pointer::NONE.at {
                    pointer.at = (pointer.at.0 + by.0, pointer.at.1 + by.1);
                }
                pointer.origin = pointer.origin.map(|o| (o.0 + by.0, o.1 + by.1));
            }
            self.panes[i].area = place;
            if place.is_none() {
                self.panes[i].pointer = Pointer::NONE;
            }
            if let Some(window) = &self.window {
                moves.push((window.panes[i], place));
            }
        }
        let Some(window) = &self.window else { return };
        if let Some(area) = main {
            moves.push((window.hwnd, Some(area)));
        }
        if !moves.is_empty() {
            window.arrange(&moves);
        }
    }

    fn after_frame(&mut self, claimed: bool, cursor: Cursor) {
        let pressed = std::mem::take(&mut self.pointer.pressed);
        if std::mem::take(&mut self.pointer.released) {
            self.pointer.origin = None;
        }
        self.pointer.wheel = 0.0;
        let Some(window) = &self.window else { return };
        let elsewhere = self.panes.iter().any(|p| p.pointer.at != Pointer::NONE.at);
        if elsewhere && self.drag.is_none() {
            return;
        }
        // A press on nothing in particular moves the window.
        let movable = self.config.layout == Layout::Window;
        if movable && pressed && !claimed && self.drag.is_none() && self.pointer.origin.is_some() {
            let drag = Drag { edges: None, from: window::cursor_position(), area: window.area() };
            self.drag = Some(drag);
        }
        window.set_cursor(match &self.drag {
            Some(Drag { edges: Some(edges), .. }) => edges.cursor(),
            Some(_) => Cursor::Move,
            None => match self.edges_at(window::cursor_position()) {
                edges if edges.any() => edges.cursor(),
                _ => cursor,
            },
        });
    }

    /// The driver was reset or updated: everything on the graphics card is gone.
    fn rebuild_graphics(&mut self) {
        self.gfx = None;
        self.covers.clear();
        self.folder_skin = None;
        for pane in &mut self.panes {
            pane.drawn = None;
        }
        match new_graphics(self.window.as_ref(), self.size) {
            Ok(gfx) => self.gfx = Some(gfx),
            Err(_) => {
                // Usually still resetting; the next frame tries again.
                std::thread::sleep(Duration::from_millis(500));
                self.redraw_until = Instant::now() + Duration::from_secs(5);
                self.gfx = new_graphics(self.window.as_ref(), self.size).ok();
            }
        }
        if let Screen::Play(play) = &self.screen {
            let keys = play.prepared.map.keys;
            self.ensure_skin(keys);
        }
    }

    // ----- Background results --------------------------------------------------------------------

    pub fn receive(&mut self) {
        while let Ok(message) = self.loader.messages.try_recv() {
            self.redraw_until = Instant::now() + Duration::from_millis(300);
            self.on_message(message);
        }
    }

    fn on_message(&mut self, message: Message) {
        match message {
            // Overtaken by a newer scan, which knows of more songs.
            Message::Scan(id, _) if id != self.scans => {}
            Message::Scan(_, ScanEvent::Progress { done, total }) => {
                self.scanning = Some((done, total));
            }
            Message::Scan(_, ScanEvent::Done { entries, cache }) => {
                self.scanning = None;
                self.entries = entries;
                let storage = self.storage.clone();
                self.loader.spawn(move || {
                    storage.save("library.json", &cache);
                    None
                });
                let last = self.config.last_map.clone();
                self.refilter();
                if let Some((song, difficulty)) = self.find(&last) {
                    (self.selected, self.difficulty) = (song, difficulty);
                    self.wanted_stars = self.entries[self.shown[song][difficulty]].stars;
                    self.glide = song as f32;
                }
                self.reveal = true;
                self.preview_due = Some(Instant::now());
            }
            Message::Cover(path, size, pixels) => {
                let image = pixels.and_then(|p| {
                    let image = self.gfx.as_ref()?.image(p.width, p.height, &p.rgba).ok()?;
                    Some((image, p.palette))
                });
                // Starting over is simpler than tracking age, and what is on screen comes back
                // within a few milliseconds.
                let limit = if size == CoverSize::Full { 14 } else { 200 };
                if self.covers.keys().filter(|k| k.1 == size).count() > limit {
                    let keep = [self.art.0.clone(), self.old_art.clone()];
                    self.covers.retain(|k, _| k.1 != size || keep.contains(&Some(k.0.clone())));
                }
                let cover = image.map_or(Cover::Missing, |(i, p)| Cover::Ready(i, p));
                self.covers.insert((path, size), cover);
            }
            Message::CoverDropped(path, size) => {
                self.covers.remove(&(path, size));
            }
            Message::Preview { path, audio } => {
                let start = self.selected_entry().map_or(-1.0, |e| e.preview_time);
                let select = matches!(self.screen, Screen::Select) && self.starting.is_none();
                if let Some(preview) = self.preview.as_mut().filter(|p| p.0 == path) {
                    preview.1 = audio.clone();
                    if let Some(pcm) = audio.filter(|_| select) {
                        let at = preview_start(start, &pcm);
                        preview.2 = self.audio.play(pcm, at, 500.0);
                    }
                }
            }
            Message::Skin { name, keys, skin } => {
                let current =
                    self.folder_skin.as_mut().filter(|s| s.name == name && s.keys == keys);
                if let (Some(slot), Some(gfx)) = (current, &self.gfx) {
                    slot.art = Some(skin.upload(gfx));
                }
                self.start_if_ready();
            }
            Message::Map { request, result } => {
                let Some(starting) = self.starting.as_mut().filter(|s| s.request == request) else {
                    return;
                };
                match result {
                    Ok(prepared) => {
                        starting.prepared = Some(prepared);
                        self.start_if_ready();
                    }
                    Err(error) => {
                        self.starting = None;
                        self.say(error);
                    }
                }
            }
            Message::Folder(path) => {
                if path.join("Songs").is_dir() || path.join("Skins").is_dir() {
                    self.config.osu_folder = Some(path);
                    self.changed();
                    self.list_skins();
                    self.rescan();
                } else {
                    self.say("That folder has no Songs or Skins inside");
                }
            }
            Message::Imported(result) => {
                match result {
                    Ok(name) => self.say(format!("Imported {name}")),
                    Err(error) => self.say(error),
                }
                self.list_skins();
                self.rescan();
            }
        }
    }

    /// What Discord says about the player.
    fn presence(&self, now: Instant) -> Presence {
        let unix = |at: SystemTime| {
            at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
        };
        let (Screen::Play(play) | Screen::Results(play)) = &self.screen else {
            return Presence {
                details: "In the menu".into(),
                state: "Choosing a song".into(),
                about: "ROSU, osu!mania on your desktop".into(),
                start: Some(unix(self.opened)),
                ..Default::default()
            };
        };
        let (entry, score) = (&play.entry, &play.game.score);
        let mut mods = play.prepared.mods.codes();
        if play.options.no_fail {
            mods.push("NF".into());
        }
        let mut parts = match (&self.screen, play.state) {
            (Screen::Results(_), _) => {
                let accuracy = score.accuracy() * 100.0;
                vec![format!("{} rank", score.rank().label()), format!("{accuracy:.2}%")]
            }
            (_, State::Paused) => vec!["Paused".into()],
            (_, State::Failed) => vec!["Failed".into()],
            _ if play.options.autoplay => vec!["Watching autoplay".into()],
            _ => Vec::new(),
        };
        parts.push(format!("{}K", entry.keys));
        parts.push(format!("{:.2}★", entry.stars));
        if !mods.is_empty() {
            parts.push(mods.join(" "));
        }
        let mut presence = Presence {
            details: format!("{} - {}", entry.artist, entry.title),
            state: parts.join(" · "),
            about: format!("{}, mapped by {}", entry.version, entry.creator),
            set: Some(play.prepared.map.set_id).filter(|id| *id > 0),
            ..Default::default()
        };
        if self.playing() {
            let (elapsed, length) = play.elapsed(now);
            let start = unix(SystemTime::now()) - elapsed as i64;
            (presence.start, presence.end) = (Some(start), Some(start + length as i64));
        }
        presence
    }

    fn tick(&mut self, now: Instant) {
        if self.discord.is_some() && now >= self.discord_due {
            self.discord_due = now + Duration::from_millis(400);
            let presence = self.config.discord.then(|| self.presence(now));
            if let Some(discord) = &mut self.discord {
                discord.show(presence);
            }
        }
        if let Screen::Play(play) = &mut self.screen {
            play.update(now, &self.audio);
            if play.state == State::Finished {
                self.show_results();
            }
        }
        if self.restart_held.is_some() {
            self.redraw_until = self.redraw_until.max(now + Duration::from_millis(60));
            if self.restart_progress(now) >= 1.0 {
                self.restart_held = None;
                self.retry();
            }
        }
        if self.searching && matches!(self.screen, Screen::Select) {
            let shown = now.duration_since(self.mouse_moved).as_millis() % 1060 < 530;
            if shown != self.caret_shown {
                self.caret_shown = shown;
                self.redraw_until = self.redraw_until.max(now + Duration::from_millis(40));
            }
        }
        if self.preview_due.is_some_and(|due| now >= due) {
            self.preview_due = None;
            self.start_preview();
        }
        self.loop_preview(now);
        // The disk can take its time, and a song may not wait for it.
        let saving_is_due = |t| now.duration_since(t) > Duration::from_secs(2);
        if !self.playing() && self.unsaved_since.is_some_and(saving_is_due) {
            self.save();
        }
    }

    fn save(&mut self) {
        self.remember_area();
        self.unsaved_since = None;
        self.storage.save("settings.json", &self.config);
        self.storage.save("scores.json", &self.scores);
    }

    /// Marks the settings for saving once the player stops changing them.
    pub fn changed(&mut self) {
        self.unsaved_since = Some(Instant::now());
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
        self.redraw_until = Instant::now() + Duration::from_millis(2600);
    }

    // ----- Library and selection -----------------------------------------------------------------

    pub fn rescan(&mut self) {
        let mut roots = vec![self.storage.songs()];
        if let Some(osu) = &self.config.osu_folder {
            roots.push(OsuPreferences::read(osu).songs.unwrap_or_else(|| osu.join("Songs")));
        }
        self.scanning = Some((0, 0));
        self.scans += 1;
        let storage = self.storage.clone();
        let cache = move || storage.load::<Cache>("library.json").unwrap_or_default();
        self.loader.scan(self.scans, roots, cache);
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.shown.get(self.selected)?.get(self.difficulty).map(|i| &self.entries[*i])
    }

    /// Song and difficulty of a map in the visible list.
    fn find(&self, hash: &str) -> Option<(usize, usize)> {
        self.shown.iter().enumerate().find_map(|(song, difficulties)| {
            let i = difficulties.iter().position(|e| self.entries[*e].hash == hash)?;
            Some((song, i))
        })
    }

    /// Rebuilds the visible list and keeps the same map selected when it is still there.
    pub fn refilter(&mut self) {
        let current = self.selected_entry().map(|e| e.hash.clone());
        self.shown = group(&self.entries, &self.search, self.config.key_filter, self.config.sort);
        let found = current.and_then(|hash| self.find(&hash));
        (self.selected, self.difficulty) = found.unwrap_or_else(|| (0, self.similar(0)));
        self.glide = self.selected as f32;
        self.reveal = true;
        self.selection_changed();
    }

    pub fn clear_search(&mut self) {
        self.searching = false;
        if !self.search.is_empty() {
            self.search.clear();
            self.refilter();
        }
    }

    /// Whether the blinking caret of the search box is in its visible half.
    pub fn caret(&self) -> bool {
        self.last_frame.duration_since(self.mouse_moved).as_millis() % 1060 < 530
    }

    /// The difficulty of a song closest to what the player chose last.
    fn similar(&self, song: usize) -> usize {
        let Some(difficulties) = self.shown.get(song) else { return 0 };
        let distance = |i: &usize| (self.entries[difficulties[*i]].stars - self.wanted_stars).abs();
        (0..difficulties.len()).min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or(0)
    }

    pub fn select(&mut self, index: usize) {
        if index < self.shown.len() && index != self.selected {
            self.selected = index;
            self.difficulty = self.similar(index);
            self.selection_changed();
        }
    }

    pub fn select_difficulty(&mut self, index: usize) {
        let count = self.shown.get(self.selected).map_or(0, Vec::len);
        if index < count && index != self.difficulty {
            self.difficulty = index;
            self.wanted_stars = self.entries[self.shown[self.selected][index]].stars;
            self.selection_changed();
        }
    }

    fn selection_changed(&mut self) {
        // Wait a moment, so that scrolling through the list does not decode every song.
        self.preview_due = Some(Instant::now() + Duration::from_millis(220));
        if let Some(entry) = self.selected_entry() {
            self.config.last_map = entry.hash.clone();
            self.changed();
        }
    }

    pub fn move_selection(&mut self, by: i64) {
        let count = self.shown.len() as i64;
        let to = (self.selected as i64).saturating_add(by);
        // Full-screen carousels go round; the list of the window has ends.
        let round = self.config.layout != Layout::Window && by.abs() == 1 && count > 10;
        let to = if round { to.rem_euclid(count) } else { to.clamp(0, (count - 1).max(0)) };
        self.select(to as usize);
        if round && (self.glide - to as f32).abs() > count as f32 / 2.0 {
            self.glide += if to == 0 { -count as f32 } else { count as f32 };
        }
        self.reveal = true;
    }

    fn move_difficulty(&mut self, by: i32) {
        if let Some(index) = self.difficulty.checked_add_signed(by as isize) {
            self.select_difficulty(index);
        }
    }

    pub fn select_random(&mut self) {
        if self.shown.len() > 1 {
            // The clock's nanoseconds are random enough to pick a song.
            let time = std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_nanos() as usize / 100);
            let other = (self.selected + 1 + time % (self.shown.len() - 1)) % self.shown.len();
            self.select(other);
            self.reveal = true;
        }
    }

    /// Next key count that the library actually has; the last step is "all".
    pub fn cycle_keys(&mut self) {
        let mut counts: Vec<u8> = self.entries.iter().map(|e| e.keys).collect();
        counts.sort();
        counts.dedup();
        let current = self.config.key_filter;
        self.config.key_filter = if current == 0 {
            counts.first().copied().unwrap_or(4)
        } else {
            counts.into_iter().find(|k| *k > current).unwrap_or(0)
        };
        self.changed();
        self.refilter();
    }

    pub fn thumbnail(&mut self, path: Option<PathBuf>) -> Option<Image> {
        self.cover(path?, CoverSize::Thumbnail)
    }

    pub fn full_cover(&mut self, path: Option<PathBuf>) -> Option<Image> {
        self.cover(path?, CoverSize::Full)
    }

    /// Queues the cover the first time it is asked for.
    fn cover(&mut self, path: PathBuf, size: CoverSize) -> Option<Image> {
        let key = (path, size);
        match self.covers.get(&key) {
            Some(Cover::Ready(image, _)) => Some(image.clone()),
            Some(_) => None,
            None => {
                self.loader.cover(key.0.clone(), size);
                self.covers.insert(key, Cover::Loading);
                None
            }
        }
    }

    fn start_preview(&mut self) {
        if !matches!(self.screen, Screen::Select) || self.starting.is_some() {
            return;
        }
        let Some(entry) = self.selected_entry() else {
            self.preview = None;
            self.audio.stop();
            return;
        };
        let Some(path) = entry.audio_path() else { return };
        // Other difficulties of the same song keep it playing.
        if self.preview.as_ref().is_some_and(|p| p.0 == path) {
            return;
        }
        self.audio.stop();
        self.preview = Some((path.clone(), None, 0));
        self.loader.spawn(move || {
            let audio = Pcm::decode(&path).ok().map(Arc::new);
            Some(Message::Preview { path, audio })
        });
    }

    fn loop_preview(&mut self, now: Instant) {
        if !matches!(self.screen, Screen::Select) || self.starting.is_some() {
            return;
        }
        let start = self.selected_entry().map_or(-1.0, |e| e.preview_time);
        if let Some((_, Some(pcm), id)) = &mut self.preview
            && self.audio.position(*id, now).is_some_and(|p| p > pcm.duration_ms())
        {
            *id = self.audio.play(pcm.clone(), preview_start(start, pcm), 500.0);
        }
    }

    // ----- Skins ---------------------------------------------------------------------------------

    fn skin_roots(&self) -> Vec<PathBuf> {
        let osu = self.config.osu_folder.as_ref().map(|f| f.join("Skins"));
        std::iter::once(self.storage.skins()).chain(osu).collect()
    }

    pub fn list_skins(&mut self) {
        self.skins = Theme::ALL
            .iter()
            .map(|t| SkinChoice {
                id: format!("builtin:{}", t.name()),
                label: t.name().into(),
                note: "Built in",
            })
            .collect();
        for folder in self.skin_roots().iter().flat_map(|r| subfolders(r)) {
            let Some(name) = folder.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let text = std::fs::read(folder.join("skin.ini")).unwrap_or_default();
            let ini = crate::skin_ini::SkinIni::parse(&String::from_utf8_lossy(&text));
            let note = if ini.has_mania(4) { "osu! skin" } else { "osu! skin, no 4K setup" };
            self.skins.push(SkinChoice { id: name.clone(), label: name, note });
        }
    }

    fn skin_folder(&self) -> Option<PathBuf> {
        if self.config.skin.starts_with("builtin:") {
            return None;
        }
        self.skin_roots().iter().map(|r| r.join(&self.config.skin)).find(|p| p.is_dir())
    }

    pub fn skin_label(&self) -> &str {
        self.config.skin.strip_prefix("builtin:").unwrap_or(&self.config.skin)
    }

    fn theme(&self) -> Theme {
        let name = self.config.skin.strip_prefix("builtin:");
        name.and_then(Theme::from_name).unwrap_or(Theme::Aura)
    }

    pub fn choose_skin(&mut self, id: String) {
        self.config.skin = id;
        self.changed();
        let keys = match &self.screen {
            Screen::Play(play) => Some(play.prepared.map.keys),
            _ => self.selected_entry().map(|e| e.keys),
        };
        self.ensure_skin(keys.unwrap_or(4));
    }

    /// Starts loading the chosen skin folder for a key count unless it is there already.
    fn ensure_skin(&mut self, keys: u8) {
        let Some(folder) = self.skin_folder() else {
            self.folder_skin = None;
            return;
        };
        let (name, keys) = (self.config.skin.clone(), usize::from(keys));
        if self.folder_skin.as_ref().is_some_and(|s| s.name == name && s.keys == keys) {
            return;
        }
        self.folder_skin = Some(FolderSkin { name: name.clone(), keys, art: None });
        self.loader.spawn(move || {
            let skin = Box::new(RawSkin::load(&folder, keys));
            Some(Message::Skin { name, keys, skin })
        });
    }

    fn skin_ready(&self) -> bool {
        self.folder_skin.as_ref().is_none_or(|s| s.art.is_some())
    }

    pub fn upwards(&self) -> bool {
        match self.config.direction {
            Direction::Up => true,
            Direction::Down => false,
            Direction::Skin => self
                .folder_skin
                .as_ref()
                .and_then(|s| s.art.as_ref())
                .is_some_and(SkinArt::upside_down),
        }
    }

    /// Whether the lanes are drawn from the images of an osu! skin.
    pub fn skin_has_art(&self) -> bool {
        self.folder_skin.as_ref().is_some_and(|s| s.art.is_some())
    }

    /// `hud` is the combo and the last judgement.
    pub fn draw_field(&self, g: &Gfx, view: &View, hud: bool) {
        match self.folder_skin.as_ref().and_then(|s| s.art.as_ref()) {
            Some(art) => {
                art.draw(g, view);
                if hud {
                    art.draw_hud(g, view);
                }
            }
            None => {
                let theme = self.theme();
                theme.draw(g, view, hud);
            }
        }
    }

    // ----- Playing -------------------------------------------------------------------------------

    pub fn loading(&self) -> bool {
        self.starting.is_some()
    }

    pub fn play_selected(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else { return };
        if self.starting.is_some() {
            return;
        }
        self.searching = false;
        self.begin(entry);
    }

    /// Loads a map; it starts as soon as everything is there.
    fn begin(&mut self, entry: Entry) {
        self.overlay = Overlay::None;
        self.requests += 1;
        let request = self.requests;
        self.ensure_skin(entry.keys);
        self.starting = Some(Starting { request, entry: entry.clone(), prepared: None });
        // The preview usually has the song decoded already.
        let path = entry.audio_path();
        let decoded =
            self.preview.as_ref().filter(|p| Some(&p.0) == path.as_ref()).and_then(|p| p.1.clone());
        let folder = self.skin_folder();
        let (mods, map_sounds) = (self.config.mods, self.config.map_sounds);
        self.loader.spawn(move || {
            let result =
                Prepared::load(&entry, folder.as_deref(), decoded, mods, map_sounds).map(Box::new);
            Some(Message::Map { request, result })
        });
    }

    fn start_if_ready(&mut self) {
        if !self.skin_ready() {
            return;
        }
        let Some(starting) = self.starting.take_if(|s| s.prepared.is_some()) else { return };
        let Some(prepared) = starting.prepared else { return };
        let options = self.options();
        let play = Play::start(starting.entry, *prepared, options, &mut self.audio);
        self.screen = Screen::Play(Box::new(play));
        self.preview = None;
        let codes = self.mod_codes();
        // Autoplay has its own note, in the same place.
        if !codes.is_empty() && !self.config.autoplay {
            self.say(codes.join("  "));
        }
    }

    fn options(&self) -> Options {
        Options {
            offset: self.config.offset,
            autoplay: self.config.autoplay,
            no_fail: self.config.no_fail,
        }
    }

    /// Everything that changes how the next song is played, in osu!'s short names.
    pub fn mod_codes(&self) -> Vec<String> {
        let mut codes = self.config.mods.codes();
        for (on, code) in [(self.config.no_fail, "NF"), (self.config.autoplay, "AT")] {
            if on {
                codes.push(code.into());
            }
        }
        codes
    }

    /// How far the restart key has been held, 0.0..=1.0.
    pub fn restart_progress(&self, now: Instant) -> f32 {
        self.restart_held.map_or(0.0, |since| {
            let held = now.saturating_duration_since(since).as_secs_f32();
            (held / RESTART_HOLD.as_secs_f32()).min(1.0)
        })
    }

    pub fn retry(&mut self) {
        self.overlay = Overlay::None;
        if self.starting.is_some() {
            return;
        }
        // Some changes need the song prepared again.
        if let Screen::Play(play) | Screen::Results(play) = &self.screen
            && (play.prepared.mods, play.prepared.map_sounds)
                != (self.config.mods, self.config.map_sounds)
        {
            let entry = play.entry.clone();
            self.pause();
            return self.begin(entry);
        }
        match std::mem::replace(&mut self.screen, Screen::Select) {
            Screen::Play(mut play) | Screen::Results(mut play) => {
                play.options = self.options();
                self.ensure_skin(play.prepared.map.keys);
                self.screen = Screen::Play(Box::new(play.restart(&mut self.audio)));
            }
            Screen::Select => {}
        }
    }

    /// Leaves autoplay and starts the song again with the player at the keys.
    pub fn take_over(&mut self) {
        self.config.autoplay = false;
        self.retry();
    }

    /// Opens a panel from any screen, or closes it. A running song waits.
    pub fn toggle(&mut self, overlay: Overlay) {
        if self.overlay == overlay {
            self.overlay = Overlay::None;
        } else {
            self.pause();
            self.open(overlay);
        }
    }

    pub fn resume(&mut self) {
        self.overlay = Overlay::None;
        if let Screen::Play(play) = &mut self.screen {
            play.resume(&mut self.audio);
        }
    }

    pub fn back_to_songs(&mut self) {
        self.starting = None;
        self.screen = Screen::Select;
        self.audio.stop();
        self.preview = None;
        self.preview_due = Some(Instant::now());
        self.reveal = true;
    }

    fn show_results(&mut self) {
        let Screen::Play(play) = std::mem::replace(&mut self.screen, Screen::Select) else {
            return;
        };
        let score = &play.game.score;
        self.previous_best = self.scores.get(&play.entry.hash).cloned();
        let better = self.previous_best.as_ref().is_none_or(|b| score.points() > b.points);
        if better && !play.options.autoplay {
            let best = BestScore {
                points: score.points(),
                accuracy: score.accuracy(),
                max_combo: score.max_combo,
                rank: score.rank(),
                mods: play.prepared.mods.codes(),
            };
            self.scores.insert(play.entry.hash.clone(), best);
            self.changed();
        }
        self.restart_held = None;
        self.screen = Screen::Results(play);
        self.redraw_until = Instant::now() + Duration::from_millis(500);
    }

    /// Moves the offset so that the average hit of the last play would have been on time.
    pub fn apply_suggested_offset(&mut self, mean_error: f64) {
        self.config.offset = (self.config.offset - mean_error).round().clamp(-500.0, 500.0);
        self.changed();
        self.say(format!("Offset set to {:+} ms", self.config.offset));
    }

    pub fn change_speed(&mut self, by: i32) {
        let speed = self.config.scroll_speed as i32 + by;
        self.config.scroll_speed = speed.clamp(1, 40) as u32;
        self.changed();
        self.say(format!("Scroll speed {}", self.config.scroll_speed));
    }

    pub fn set_opacity(&mut self, opacity: f32) {
        self.config.opacity = (opacity * 100.0).round().clamp(0.0, 100.0) / 100.0;
        self.changed();
    }

    pub fn apply_volume(&mut self) {
        self.audio.set_volume(self.config.music_volume, self.config.effects_volume);
        self.changed();
    }

    /// Jumps ahead for a snapshot, playing perfectly on the way.
    pub fn simulate(&mut self, time: f64, scene: &str) {
        let Screen::Play(play) = &mut self.screen else { return };
        self.audio.stop();
        play.freeze_at(time);
        match scene {
            "pause" => play.pause(Instant::now(), &self.audio),
            "results" => self.show_results(),
            _ => {}
        }
    }

    /// 0 is the main window, the panes follow.
    pub fn read_frame(&self, surface: usize) -> Result<Vec<u8>, String> {
        let gfx = self.gfx.as_ref().ok_or("no graphics device")?;
        gfx.read(surface).map_err(|e| e.to_string())
    }

    // ----- Window --------------------------------------------------------------------------------

    pub fn close(&mut self) {
        self.quit = true;
    }

    /// Opens the browser. Nothing is sent: it is the same as following a link.
    pub fn open_support(&mut self) {
        self.loader.spawn(|| {
            window::open_page("https://ko-fi.com/notsag");
            None
        });
        // In full screen the page would open behind the game.
        if !self.has_line() {
            self.minimize();
        }
    }

    pub fn minimize(&mut self) {
        self.pause();
        if let Some(window) = &self.window {
            window.minimize();
        }
    }

    pub fn toggle_topmost(&mut self) {
        self.config.always_on_top = !self.config.always_on_top;
        if let Some(window) = &self.window {
            window.set_topmost(self.config.always_on_top);
        }
        self.changed();
    }

    pub fn pick_osu_folder(&mut self) {
        self.loader.spawn(|| Window::pick_folder("Choose your osu! folder").map(Message::Folder));
    }

    /// Which window edges the pointer is close enough to grab.
    fn edges_at(&self, (x, y): (i32, i32)) -> Edges {
        let none = Edges { left: false, right: false, top: false, bottom: false };
        let Some(window) = &self.window else { return none };
        if self.config.layout != Layout::Window {
            return none;
        }
        let [wx, wy, w, h] = window.area();
        let (x, y) = (x - wx, y - wy);
        if x < 0 || y < 0 || x >= w || y >= h || self.pointer.origin.is_some() {
            return none;
        }
        let near = (8.0 * window.dpi_scale()) as i32;
        let corner = near * 3;
        let edges =
            Edges { left: x < near, right: x >= w - near, top: y < near, bottom: y >= h - near };
        if !edges.any() {
            return none;
        }
        // Along an edge, the last stretch counts as the corner.
        Edges {
            left: edges.left || (x < corner && (edges.top || edges.bottom)),
            right: edges.right || (x >= w - corner && (edges.top || edges.bottom)),
            top: edges.top || (y < corner && (edges.left || edges.right)),
            bottom: edges.bottom || (y >= h - corner && (edges.left || edges.right)),
        }
    }

    /// Where the mouse has taken the window so far.
    fn dragged_area(&self) -> Option<[i32; 4]> {
        let (drag, window) = (self.drag.as_ref()?, self.window.as_ref()?);
        let (x, y) = window::cursor_position();
        let (dx, dy) = (x - drag.from.0, y - drag.from.1);
        let [mut ax, mut ay, mut w, mut h] = drag.area;
        match drag.edges {
            None => {
                ax += dx;
                ay += dy;
            }
            Some(edges) => {
                let dpi = window.dpi_scale();
                let (min_w, min_h) = ((220.0 * dpi) as i32, (300.0 * dpi) as i32);
                let (right, bottom) = (ax + w, ay + h);
                if edges.right {
                    w = (w + dx).max(min_w);
                }
                if edges.bottom {
                    h = (h + dy).max(min_h);
                }
                if edges.left {
                    w = (w - dx).max(min_w);
                    ax = right - w;
                }
                if edges.top {
                    h = (h - dy).max(min_h);
                    ay = bottom - h;
                }
            }
        }
        Some([ax, ay, w, h])
    }

    // ----- Input ---------------------------------------------------------------------------------

    pub fn pause(&mut self) {
        if let Screen::Play(play) = &mut self.screen {
            play.pause(Instant::now(), &self.audio);
        }
    }

    fn on_input(&mut self, input: Input) {
        let Canvas { scale, region, .. } = self.canvas();
        let logical = |x: i32, y: i32| (x as f32 / scale + region.x, y as f32 / scale + region.y);
        match input {
            Input::KeyDown { key, repeat, at } => self.on_key(key, repeat, at),
            Input::KeyUp { key, at } => {
                if key == self.config.restart_key {
                    self.restart_held = None;
                }
                if let Screen::Play(play) = &mut self.screen {
                    let bindings = self.config.bindings(play.prepared.map.keys);
                    if let Some(column) = bindings.iter().position(|b| *b == key) {
                        play.key(column, false, at, &self.audio);
                    }
                }
            }
            Input::Char(c) => {
                let typing = self.searching
                    && matches!(self.screen, Screen::Select)
                    && self.intro.is_none()
                    && self.rebinding.is_none()
                    && self.starting.is_none();
                // A leading space would only hide everything.
                if typing && !c.is_control() && !(c == ' ' && self.search.is_empty()) {
                    self.search.push(c);
                    self.refilter();
                }
            }
            Input::MouseMove(x, y) => {
                self.pointer.at = logical(x, y);
                self.note_movement(window::cursor_position());
            }
            Input::MouseLeave => self.pointer.at = Pointer::NONE.at,
            Input::MouseDown(x, y) => {
                self.skip_intro();
                let edges = self.edges_at(window::cursor_position());
                self.pointer.at = logical(x, y);
                if let Some(window) = self.window.as_ref().filter(|_| edges.any()) {
                    self.drag = Some(Drag {
                        edges: Some(edges),
                        from: window::cursor_position(),
                        area: window.area(),
                    });
                } else {
                    self.pointer.origin = Some(self.pointer.at);
                    self.pointer.pressed = true;
                }
            }
            Input::MouseUp(x, y) => {
                self.pointer.at = logical(x, y);
                self.pointer.released = self.pointer.origin.is_some();
                if let Some(area) = self.dragged_area() {
                    self.pending_area = Some(area);
                    self.drag = None;
                    self.pointer.released = false;
                    self.pointer.origin = None;
                    self.changed();
                }
            }
            Input::CaptureLost => {
                // Also arrives after every ordinary click, which is still waiting for its frame.
                if !self.pointer.released {
                    self.pointer.origin = None;
                }
                self.drag = None;
            }
            Input::Wheel(delta) => {
                if self.playing() {
                    self.set_opacity(self.config.opacity + delta * 0.05);
                    self.say(format!("Opacity {:.0}%", self.config.opacity * 100.0));
                } else {
                    self.pointer.wheel += delta;
                }
            }
            Input::Focus(false) => {
                self.restart_held = None;
                // Keys now go to the call or whatever was clicked, so the song has to wait.
                if !self.config.autoplay {
                    self.pause();
                }
            }
            Input::Focus(true) => {}
            Input::Dropped(files) => self.import(files),
            Input::Toggle => {
                if self.window().minimized() {
                    self.window().restore();
                } else {
                    self.minimize();
                }
            }
            Input::Close => self.close(),
            Input::Pane(index, input) => self.on_pane_input(index, *input),
        }
    }

    /// Notes when the mouse was used last. False if it only shook.
    fn note_movement(&mut self, at: (i32, i32)) -> bool {
        let moved = !self.playing() || really_moved(self.mouse_rest, at);
        if moved {
            self.mouse_rest = at;
            self.mouse_moved = Instant::now();
        }
        moved
    }

    /// Goes straight to the end of the intro. False when it is over already.
    fn skip_intro(&mut self) -> bool {
        match &mut self.intro {
            Some(t) if *t < INTRO.0 => {
                *t = INTRO.0;
                true
            }
            _ => false,
        }
    }

    fn on_pane_input(&mut self, index: usize, input: Input) {
        let scale = self.pane_scale();
        let pointer = &mut self.panes[index].pointer;
        let logical = |x: i32, y: i32| (x as f32 / scale, y as f32 / scale);
        match input {
            Input::MouseMove(x, y) => {
                pointer.at = logical(x, y);
                let [left, top, ..] = self.panes[index].area.unwrap_or_default();
                if self.note_movement((left + x, top + y)) {
                    // Noted here too, as the mouse may be gone again by the next frame.
                    self.side.near = Some(self.mouse_moved);
                }
            }
            Input::MouseLeave => pointer.at = Pointer::NONE.at,
            Input::MouseDown(x, y) => {
                pointer.at = logical(x, y);
                pointer.origin = Some(pointer.at);
                pointer.pressed = true;
            }
            Input::MouseUp(x, y) => {
                pointer.at = logical(x, y);
                pointer.released = pointer.origin.is_some();
            }
            Input::CaptureLost if !pointer.released => pointer.origin = None,
            Input::Wheel(delta) => pointer.wheel += delta,
            _ => {}
        }
    }

    fn import(&mut self, files: Vec<PathBuf>) {
        for file in files {
            let (songs, skins) = (self.storage.songs(), self.storage.skins());
            self.loader.spawn(move || {
                let name = Path::new(&file).file_stem().unwrap_or_default().to_string_lossy();
                let result = import(&file, &songs, &skins);
                Some(Message::Imported(match result {
                    Ok((Package::Songs, _)) => Ok(format!("{name}")),
                    Ok((Package::Skin, _)) => Ok(format!("skin {name}")),
                    Err(e) => Err(e.to_string()),
                }))
            });
        }
    }

    fn on_key(&mut self, key: u16, repeat: bool, at: Instant) {
        if self.skip_intro() {
            return;
        }
        if let Some(column) = self.rebinding {
            if !repeat {
                self.bind(column, key);
            }
            return;
        }
        // Keys of the running map come first, so any key can be used to play.
        if let Screen::Play(play) = &mut self.screen
            && play.state == State::Running
        {
            let bindings = self.config.bindings(play.prepared.map.keys);
            if let Some(column) = bindings.iter().position(|b| *b == key) {
                if !repeat {
                    play.key(column, true, at, &self.audio);
                    if play.options.autoplay {
                        self.say("Autoplay is on. Click the note at the top to play");
                    }
                }
                return;
            }
        }
        if key == self.config.restart_key && !matches!(self.screen, Screen::Select) {
            if !repeat {
                self.restart_held = Some(at);
            }
            return;
        }
        match key {
            VK_F3 => return self.change_speed(-1),
            VK_F4 => return self.change_speed(1),
            VK_F11 if !repeat => return self.toggle_full_screen(),
            VK_F1 if !repeat => return self.toggle(Overlay::Settings),
            VK_F6 if !repeat => return self.toggle(Overlay::Mods),
            _ if repeat
                && !matches!(
                    key,
                    VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_PRIOR | VK_NEXT | VK_BACK
                ) =>
            {
                return;
            }
            _ => {}
        }
        // The panel is beside the game, so every other key still belongs to the game.
        if self.overlay != Overlay::None && key == VK_ESCAPE {
            self.overlay = Overlay::None;
            return;
        }
        match &mut self.screen {
            Screen::Select if self.starting.is_some() => {
                if key == VK_ESCAPE {
                    self.starting = None;
                    self.preview = None;
                    self.preview_due = Some(Instant::now());
                }
            }
            Screen::Select => match key {
                // The dock lies on its side, and so do its arrows.
                VK_LEFT | VK_RIGHT if self.config.layout == Layout::Dock => {
                    self.move_selection(if key == VK_LEFT { -1 } else { 1 });
                }
                VK_UP | VK_DOWN if self.config.layout == Layout::Dock => {
                    self.move_difficulty(if key == VK_UP { 1 } else { -1 });
                }
                VK_LEFT => self.move_difficulty(-1),
                VK_RIGHT => self.move_difficulty(1),
                VK_UP => self.move_selection(-1),
                VK_DOWN => self.move_selection(1),
                VK_PRIOR => self.move_selection(-7),
                VK_NEXT => self.move_selection(7),
                VK_HOME => self.move_selection(i64::MIN / 2),
                VK_END => self.move_selection(i64::MAX / 2),
                VK_RETURN => self.play_selected(),
                VK_F2 => self.select_random(),
                VK_F5 => self.rescan(),
                VK_BACK if self.searching => {
                    self.search.pop();
                    self.refilter();
                }
                VK_ESCAPE => self.clear_search(),
                _ => {}
            },
            Screen::Play(play) => match (play.state, key) {
                (_, VK_TAB) => self.retry(),
                (State::Running, VK_ESCAPE) => self.pause(),
                (State::Running, VK_SPACE | VK_RETURN) => play.skip(at, &mut self.audio),
                (State::Paused, VK_ESCAPE | VK_SPACE | VK_RETURN) => self.resume(),
                (State::Failed, VK_ESCAPE) => self.back_to_songs(),
                (State::Failed, VK_SPACE | VK_RETURN) => self.retry(),
                _ => {}
            },
            Screen::Results(_) => match key {
                VK_TAB => self.retry(),
                VK_ESCAPE | VK_RETURN => self.back_to_songs(),
                _ => {}
            },
        }
    }

    /// Key count whose bindings the settings screen shows.
    pub fn binding_keys(&self) -> u8 {
        self.key_mode.unwrap_or_else(|| self.current_keys())
    }

    /// Key count of the song on screen, or of the ones in the list.
    pub fn current_keys(&self) -> u8 {
        match (&self.screen, self.config.key_filter) {
            (Screen::Play(play) | Screen::Results(play), _) => play.prepared.map.keys,
            (_, 0) => self.selected_entry().map_or(4, |e| e.keys),
            (_, keys) => keys,
        }
    }

    fn bind(&mut self, column: usize, key: u16) {
        self.rebinding = None;
        if key == VK_ESCAPE {
            return;
        }
        if column == RESTART_KEY {
            self.config.restart_key = key;
            return self.changed();
        }
        let keys = self.binding_keys();
        let mut bindings = self.config.bindings(keys);
        if column >= bindings.len() {
            return;
        }
        // Taking a key from another column swaps the two.
        if let Some(other) = bindings.iter().position(|b| *b == key) {
            bindings[other] = bindings[column];
        }
        bindings[column] = key;
        self.config.bindings.insert(keys, bindings);
        self.changed();
    }
}

/// Screens of any size and shape show the same layout, 1032 units tall or 1700 wide.
fn full_screen_scale(w: f32, h: f32) -> f32 {
    (h / 1032.0).min(w / 1700.0)
}

/// Filters and sorts the library, one item per song with its difficulties from easy to hard.
fn group(entries: &[Entry], search: &str, keys: u8, sort: Sort) -> Vec<Vec<usize>> {
    let search = search.to_lowercase();
    let words: Vec<&str> = search.split_whitespace().collect();
    let mut songs: HashMap<(&Path, &str), Vec<usize>> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        if (keys == 0 || e.keys == keys) && words.iter().all(|w| e.search.contains(w)) {
            // Song packs keep several songs in one folder.
            songs.entry((e.folder(), &e.title)).or_default().push(i);
        }
    }
    let mut songs: Vec<_> = songs.into_values().collect();
    for song in &mut songs {
        song.sort_by(|a, b| entries[*a].stars.total_cmp(&entries[*b].stars));
    }
    songs.sort_by_cached_key(|song| {
        let e = &entries[song[0]];
        let (title, artist) = (e.title.to_lowercase(), e.artist.to_lowercase());
        let path = e.path.clone();
        match sort {
            Sort::Title => (0, title, artist, path),
            Sort::Artist => (0, artist, title, path),
            Sort::Stars => {
                let hardest = entries[song[song.len() - 1]].stars;
                ((hardest * 100.0) as i64, title, artist, path)
            }
        }
    });
    songs
}

/// Maps without a preview point start at 40%, like in osu!.
fn preview_start(time: f64, pcm: &Pcm) -> f64 {
    let duration = pcm.duration_ms();
    if (0.0..duration).contains(&time) { time } else { duration * 0.4 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shaking_mouse_is_not_a_moving_one() {
        assert!(!really_moved((500, 400), (500, 400)));
        assert!(!really_moved((500, 400), (497, 408)));
        assert!(really_moved((500, 400), (512, 400)));
        assert!(really_moved((500, 400), (500, 380)));
    }

    #[test]
    fn the_search_box_types_only_after_a_click() {
        for (layout, box_at, elsewhere) in [
            (Layout::Window, (0.3, 0.052), (0.5, 0.35)),
            (Layout::Dock, (0.26, 0.904), (0.07, 0.12)),
            (Layout::Blades, (0.5, 0.043), (0.33, 0.96)),
        ] {
            let config = Config { layout, music_volume: 0.0, ..Default::default() };
            // Drawing needs Direct3D, which some build machines lack.
            let Ok(gfx) = new_graphics(None, (430, 860)) else { return };
            let mut app = App::new(Storage::open(), config, gfx, (430, 860));
            app.frame(Instant::now());
            let click = |app: &mut App, (x, y): (f32, f32)| {
                let (x, y) = ((app.size.0 as f32 * x) as i32, (app.size.1 as f32 * y) as i32);
                for input in [Input::MouseDown(x, y), Input::MouseUp(x, y)] {
                    app.on_input(input);
                    app.frame(Instant::now());
                }
            };
            let key = |app: &mut App, key| {
                app.on_input(Input::KeyDown { key, repeat: false, at: Instant::now() });
            };
            let write = |app: &mut App, text: &str| {
                text.chars().for_each(|c| app.on_input(Input::Char(c)));
            };

            write(&mut app, "love");
            assert_eq!(app.search, "", "typed without a click in {layout:?}");
            click(&mut app, box_at);
            write(&mut app, "love");
            key(&mut app, VK_BACK);
            assert_eq!(app.search, "lov", "typed after a click in {layout:?}");
            click(&mut app, elsewhere);
            write(&mut app, "x");
            key(&mut app, VK_BACK);
            assert_eq!(app.search, "lov", "typed after a click elsewhere in {layout:?}");
            click(&mut app, box_at);
            key(&mut app, VK_ESCAPE);
            write(&mut app, "x");
            assert_eq!(app.search, "", "typed after Esc in {layout:?}");
        }
    }
}
