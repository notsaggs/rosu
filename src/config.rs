//! Settings and local scores, stored next to the executable so the app stays portable.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::mods::Mods;
use crate::score::Rank;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    /// Whatever the skin asks for.
    Skin,
    Down,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sort {
    Title,
    Artist,
    Stars,
}

/// How many frames are drawn each second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRate {
    /// 60, to save power.
    Low,
    /// As many as the screen shows.
    Screen,
    /// 240, whatever the screen shows: each frame it does show is a newer one.
    High,
    Unlimited,
}

impl FrameRate {
    /// Whether frames wait for the screen, and the shortest time between two of them otherwise.
    /// More frames than it shows are only worth it during a song.
    pub fn pace(self, playing: bool) -> (bool, Option<Duration>) {
        match self {
            Self::Low => (true, Some(Duration::from_secs(1) / 60)),
            Self::High if playing => (false, Some(Duration::from_secs(1) / 240)),
            Self::Unlimited if playing => (false, None),
            _ => (true, None),
        }
    }
}

/// How the app sits on the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    /// A window of any size.
    Window,
    /// Full screen: covers along the bottom, lanes rising in the middle.
    Dock,
    /// Full screen: slanted cards from the right, lanes over the whole height.
    Blades,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Background opacity of the panels, 0.0..=1.0. Notes and text are always fully visible.
    pub opacity: f32,
    pub scroll_speed: u32,
    pub music_volume: f32,
    pub effects_volume: f32,
    /// Play the hit sounds that come with a map instead of only the skin's plain hit.
    pub map_sounds: bool,
    /// Whether the volumes were matched to osu! already.
    pub volume_matched: bool,
    /// Added to the song position, in milliseconds.
    pub offset: f64,
    pub layout: Layout,
    /// The full-screen layout that the expand button switches to.
    pub full_screen: Layout,
    /// `builtin:<name>` or the name of a skin folder.
    pub skin: String,
    pub direction: Direction,
    pub no_fail: bool,
    /// Only until the app closes: a forgotten autoplay looks like a broken game.
    #[serde(skip)]
    pub autoplay: bool,
    /// Also gone after closing the app, as in osu!.
    #[serde(skip)]
    pub mods: Mods,
    /// Virtual-key code that starts the song over when held.
    pub restart_key: u16,
    pub always_on_top: bool,
    /// Tell Discord which song is being played.
    pub discord: bool,
    pub frame_rate: FrameRate,
    /// 0 shows every key count.
    pub key_filter: u8,
    pub sort: Sort,
    pub osu_folder: Option<PathBuf>,
    /// Virtual-key codes for each key count.
    pub bindings: HashMap<u8, Vec<u16>>,
    /// x, y, width, height in physical pixels.
    pub window: Option<[i32; 4]>,
    pub last_map: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            opacity: 0.65,
            scroll_speed: 25,
            music_volume: 0.35,
            effects_volume: 0.35,
            map_sounds: false,
            volume_matched: false,
            offset: 0.0,
            layout: Layout::Window,
            full_screen: Layout::Dock,
            skin: "builtin:Aura".into(),
            direction: Direction::Skin,
            no_fail: false,
            autoplay: false,
            mods: Mods::default(),
            restart_key: 0xa0, // left Shift
            always_on_top: true,
            discord: true,
            frame_rate: FrameRate::Screen,
            key_filter: 4,
            sort: Sort::Title,
            osu_folder: None,
            bindings: HashMap::new(),
            window: None,
            last_map: String::new(),
        }
    }
}

impl Config {
    pub fn bindings(&self, keys: u8) -> Vec<u16> {
        match self.bindings.get(&keys) {
            Some(b) if b.len() == usize::from(keys) => b.clone(),
            _ => default_bindings(keys),
        }
    }

    /// Clamps anything a hand-edited file could have broken.
    fn sanitize(mut self) -> Self {
        let unit = |v: f32, d: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { d };
        self.opacity = unit(self.opacity, 0.65);
        self.music_volume = unit(self.music_volume, 0.35);
        self.effects_volume = unit(self.effects_volume, 0.35);
        self.scroll_speed = self.scroll_speed.clamp(1, 40);
        if self.full_screen == Layout::Window {
            self.full_screen = Layout::Dock;
        }
        if !self.offset.is_finite() || self.offset.abs() > 500.0 {
            self.offset = 0.0;
        }
        self
    }
}

/// Home-row layouts, with the space bar in the middle of odd key counts.
pub fn default_bindings(keys: u8) -> Vec<u16> {
    let layout = match keys {
        1 => " ",
        2 => "FJ",
        3 => "F J",
        4 => "DFJK",
        5 => "DF JK",
        6 => "SDFJKL",
        7 => "SDF JKL",
        8 => "ASDFJKLP",
        9 => "ASDF JKLP",
        _ => "QWERTYUIOPASDFGHJK",
    };
    // Letters, digits and space share their ASCII and virtual-key codes.
    layout.bytes().map(u16::from).chain(0x70..).take(usize::from(keys)).collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BestScore {
    pub points: u32,
    pub accuracy: f64,
    pub max_combo: u32,
    pub rank: Rank,
    /// Codes of the mods it was made with.
    #[serde(default)]
    pub mods: Vec<String>,
}

/// Best score per beatmap, keyed by the MD5 of the `.osu` file (the same id osu! uses).
pub type Scores = HashMap<String, BestScore>;

/// Everything the app writes lives under one folder.
#[derive(Clone)]
pub struct Storage {
    pub root: PathBuf,
}

impl Storage {
    /// Prefers `data` beside the executable and falls back to the user profile when that folder
    /// is read-only (for example under Program Files).
    pub fn open() -> Self {
        let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("data")));
        let profile = std::env::var_os("LOCALAPPDATA").map(|p| Path::new(&p).join("ROSU"));
        for root in [beside, profile].into_iter().flatten() {
            // A name of its own, or two copies that start together get in each other's way.
            let probe = root.join(format!(".write-test-{}", std::process::id()));
            if std::fs::create_dir_all(&root).is_ok() && std::fs::write(&probe, "").is_ok() {
                let _ = std::fs::remove_file(probe);
                return Self { root };
            }
        }
        Self { root: PathBuf::from("data") }
    }

    pub fn songs(&self) -> PathBuf {
        self.root.join("Songs")
    }

    pub fn skins(&self) -> PathBuf {
        self.root.join("Skins")
    }

    pub fn load_config(&self) -> Option<Config> {
        self.load("settings.json").map(Config::sanitize)
    }

    /// A missing or damaged file reads as `None`; the damaged one is kept aside, not overwritten.
    pub fn load<T: for<'a> Deserialize<'a>>(&self, name: &str) -> Option<T> {
        let path = self.root.join(name);
        let text = std::fs::read(&path).ok()?;
        match serde_json::from_slice(&text) {
            Ok(value) => Some(value),
            Err(_) => {
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                None
            }
        }
    }

    /// Writes to a temporary file first so a crash cannot leave half a file behind.
    pub fn save<T: Serialize>(&self, name: &str, value: &T) {
        // The song list is saved in the background and may not meet another save halfway.
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _turn = ONE_AT_A_TIME.lock();
        let path = self.root.join(name);
        let temporary = path.with_extension("tmp");
        let Ok(text) = serde_json::to_vec_pretty(value) else { return };
        if std::fs::write(&temporary, text).is_ok() {
            let _ = std::fs::rename(temporary, path);
        }
    }
}

/// The few osu! preferences worth carrying over on first run.
#[derive(Debug, Default, PartialEq)]
pub struct OsuPreferences {
    pub scroll_speed: Option<u32>,
    pub skin: Option<String>,
    pub songs: Option<PathBuf>,
    /// Master, music and effects volume, 0.0..=1.0.
    pub volumes: [Option<f32>; 3],
}

impl OsuPreferences {
    /// Reads `osu!.<user>.cfg`. That file can also hold login data, so only known keys are kept.
    pub fn read(osu: &Path) -> Self {
        let user = std::env::var("USERNAME").unwrap_or_default();
        let text =
            std::fs::read_to_string(osu.join(format!("osu!.{user}.cfg"))).unwrap_or_default();
        Self::parse(&text, osu)
    }

    fn parse(text: &str, osu: &Path) -> Self {
        let mut found = Self::default();
        let percent = |v: &str| Some(v.parse::<f32>().ok()?.clamp(0.0, 100.0) / 100.0);
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key.trim() {
                "VolumeUniversal" => found.volumes[0] = percent(value),
                "VolumeMusic" => found.volumes[1] = percent(value),
                "VolumeEffect" => found.volumes[2] = percent(value),
                "ManiaSpeed" => found.scroll_speed = value.parse().ok(),
                "Skin" if !value.is_empty() => found.skin = Some(value.to_string()),
                "BeatmapDirectory" if !value.is_empty() => found.songs = Some(osu.join(value)),
                _ => {}
            }
        }
        found
    }
}

/// Finds osu!(stable) through its file association, then through the usual folder.
pub fn find_osu() -> Option<PathBuf> {
    // Newer installers of osu!stable register the first two, older ones the rest.
    let from_registry = ["osustable.File.osz", "osustable.Uri.osu", "osu!", "osu"]
        .into_iter()
        .filter_map(|class| registry_default(&format!("{class}\\shell\\open\\command")))
        .filter_map(|c| Some(PathBuf::from(c.trim_start_matches('"').split('"').next()?)))
        .filter_map(|exe| exe.parent().map(Path::to_path_buf));
    let usual = std::env::var_os("LOCALAPPDATA").map(|p| Path::new(&p).join("osu!"));
    let roots = ('C'..='Z').map(|drive| PathBuf::from(format!("{drive}:\\osu!")));
    from_registry
        .chain(usual)
        .chain(roots)
        .find(|p| p.join("Songs").is_dir() || p.join("osu!.exe").is_file())
}

fn registry_default(key: &str) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::{HSTRING, PCWSTR};
    let mut buffer = [0u16; 1024];
    let mut size = size_of_val(&buffer) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            &HSTRING::from(key),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    result.is_ok().then(|| {
        let length = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..length])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_bindings_fit() {
        assert_eq!(default_bindings(4), [68, 70, 74, 75]);
        for keys in 1..=18 {
            let mut b = default_bindings(keys);
            assert_eq!(b.len(), usize::from(keys));
            b.sort();
            b.dedup();
            assert_eq!(b.len(), usize::from(keys), "duplicate key in {keys}K");
        }
    }

    #[test]
    fn extra_frames_are_only_drawn_during_songs() {
        for rate in [FrameRate::Screen, FrameRate::High, FrameRate::Unlimited] {
            assert_eq!(rate.pace(false), (true, None), "{rate:?} in the menu");
        }
        assert_eq!(FrameRate::Unlimited.pace(true), (false, None));
        let (synced, period) = FrameRate::High.pace(true);
        assert!(!synced && period.unwrap() < Duration::from_millis(5));
        // The low one saves power everywhere.
        assert_eq!(FrameRate::Low.pace(true), FrameRate::Low.pace(false));
        // Settings from before there was a choice.
        assert_eq!(serde_json::from_str::<Config>("{}").unwrap().frame_rate, FrameRate::Screen);
    }

    #[test]
    fn config_survives_round_trips_and_bad_values() {
        let c = Config { opacity: 9.0, scroll_speed: 0, offset: 1e9, ..Default::default() };
        let text = serde_json::to_string(&c).unwrap();
        let back = serde_json::from_str::<Config>(&text).unwrap().sanitize();
        assert_eq!((back.opacity, back.scroll_speed, back.offset), (1.0, 1, 0.0));
        assert_eq!(serde_json::from_str::<Config>("{}").unwrap().key_filter, 4);
    }

    #[test]
    fn reads_osu_preferences() {
        let text = "ManiaSpeed = 25\nPassword = x\nSkin = DDR\nBeatmapDirectory = Songs\nVolumeMusic = 38\n";
        let p = OsuPreferences::parse(text, Path::new("E:/osu!"));
        assert_eq!(p.scroll_speed, Some(25));
        assert_eq!(p.skin.as_deref(), Some("DDR"));
        assert_eq!(p.volumes, [None, Some(0.38), None]);
        assert_eq!(p.songs, Some(PathBuf::from("E:/osu!/Songs")));
    }

    #[test]
    fn mods_and_autoplay_end_with_the_app() {
        let mut config = Config { autoplay: true, no_fail: true, ..Default::default() };
        config.mods.hidden = true;
        let text = serde_json::to_string(&config).unwrap();
        let loaded: Config = serde_json::from_str(&text).unwrap();
        assert!(!loaded.autoplay && loaded.no_fail);
        assert_eq!(loaded.mods, Mods::default());
        // Files of older versions still had it.
        let old: Config =
            serde_json::from_str(r#"{"autoplay": true, "music_volume": 0.6}"#).unwrap();
        assert!(!old.autoplay && !old.volume_matched);
    }
}
