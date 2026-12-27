//! `skin.ini` parsing: the `[General]`, `[Fonts]` and per-key-count `[Mania]` sections.
//! Behaviour follows osu!'s LegacyManiaSkinDecoder, so odd files read the same way.
//!
//! Positions and widths are in osu!'s 480-units-tall playfield; image pixels are 1.6 times smaller.

use std::collections::HashMap;

pub type Rgba = [u8; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyStyle {
    Stretch,
    /// Drawn at its natural size from the tail down, repeating if needed.
    Repeat,
}

#[derive(Clone, Debug)]
pub struct ManiaConfig {
    pub keys: usize,
    pub column_width: Vec<f32>,
    pub column_spacing: Vec<f32>,
    pub column_line_width: Vec<f32>,
    pub lighting_n_width: Vec<f32>,
    pub lighting_l_width: Vec<f32>,
    /// Distances from the top of the 480-unit field.
    pub hit_position: f32,
    pub light_position: f32,
    pub score_position: f32,
    pub combo_position: f32,
    pub barline_height: f32,
    pub note_height_scale_width: f32,
    pub judgement_line: bool,
    pub keys_under_notes: bool,
    pub upside_down: bool,
    pub light_fps: f32,
    body_style: Option<BodyStyle>,
    colours: HashMap<String, Rgba>,
    images: HashMap<String, String>,
}

impl ManiaConfig {
    pub fn new(keys: usize) -> Self {
        Self {
            keys,
            column_width: vec![30.0; keys],
            column_spacing: vec![0.0; keys.saturating_sub(1)],
            column_line_width: vec![2.0; keys + 1],
            lighting_n_width: vec![0.0; keys],
            lighting_l_width: vec![0.0; keys],
            hit_position: 402.0,
            light_position: 413.0,
            score_position: 300.0,
            combo_position: 111.0,
            barline_height: 1.2,
            note_height_scale_width: 0.0,
            judgement_line: true,
            keys_under_notes: false,
            upside_down: false,
            light_fps: 60.0,
            body_style: None,
            colours: HashMap::new(),
            images: HashMap::new(),
        }
    }

    pub fn colour(&self, key: &str) -> Option<Rgba> {
        self.colours.get(&key.to_ascii_lowercase()).copied()
    }

    pub fn image(&self, key: &str) -> Option<&str> {
        self.images.get(&key.to_ascii_lowercase()).map(String::as_str)
    }

    pub fn total_width(&self) -> f32 {
        self.column_width.iter().chain(&self.column_spacing).sum()
    }

    fn set(&mut self, key: &str, value: &str) {
        let float = || value.trim().parse::<f32>().ok().filter(|v| v.is_finite());
        let flag = value.trim() == "1";
        let lower = key.to_ascii_lowercase();
        let assign = |target: &mut f32| {
            if let Some(v) = float() {
                *target = v;
            }
        };
        match lower.as_str() {
            "columnwidth" => list(value, &mut self.column_width),
            "columnspacing" => list(value, &mut self.column_spacing),
            "columnlinewidth" => list(value, &mut self.column_line_width),
            "lightingnwidth" => list(value, &mut self.lighting_n_width),
            "lightinglwidth" => list(value, &mut self.lighting_l_width),
            "hitposition" => {
                assign(&mut self.hit_position);
                self.hit_position = self.hit_position.clamp(240.0, 480.0);
            }
            "lightposition" => assign(&mut self.light_position),
            "scoreposition" => assign(&mut self.score_position),
            "comboposition" => assign(&mut self.combo_position),
            "barlineheight" => assign(&mut self.barline_height),
            "widthfornoteheightscale" => assign(&mut self.note_height_scale_width),
            "judgementline" => self.judgement_line = flag,
            "keysundernotes" => self.keys_under_notes = flag,
            "upsidedown" => self.upside_down = flag,
            "lightframepersecond" => {
                self.light_fps = float().filter(|v| *v > 0.0).unwrap_or(24.0);
            }
            "notebodystyle" => {
                self.body_style = match value.trim() {
                    "0" => Some(BodyStyle::Stretch),
                    "1" | "2" | "3" | "4" => Some(BodyStyle::Repeat),
                    _ => self.body_style,
                }
            }
            k if k.starts_with("colour") => {
                if let Some(c) = colour(value) {
                    self.colours.insert(lower, c);
                }
            }
            k if ["noteimage", "keyimage", "hit", "stage", "lighting", "warningarrow"]
                .iter()
                .any(|p| k.starts_with(p)) =>
            {
                self.images.insert(lower, value.trim().to_string());
            }
            _ => {}
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SkinIni {
    pub name: String,
    pub author: String,
    /// `None` means "latest", which is also what a missing file means.
    pub version: Option<f32>,
    pub combo_prefix: Option<String>,
    pub combo_overlap: f32,
    mania: Vec<ManiaConfig>,
}

impl SkinIni {
    pub fn parse(text: &str) -> Self {
        let mut ini = SkinIni { version: Some(1.0), ..Default::default() };
        let mut section = String::new();
        let mut current: Option<ManiaConfig> = None;
        // Lines before `Keys:` belong to the configuration that `Keys:` opens.
        let mut waiting: Vec<(String, String)> = Vec::new();

        for raw in text.trim_start_matches('\u{feff}').lines() {
            let line = raw.split("//").next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.split(']').next()) {
                section = name.trim().to_ascii_lowercase();
                waiting.clear();
                ini.push(current.take());
                continue;
            }
            let Some((key, value)) = line.split_once(':') else { continue };
            let (key, value) = (key.trim(), value.trim());
            match section.as_str() {
                "general" => match key.to_ascii_lowercase().as_str() {
                    "name" => ini.name = value.to_string(),
                    "author" => ini.author = value.to_string(),
                    "version" if value.eq_ignore_ascii_case("latest") => ini.version = None,
                    "version" => ini.version = Some(value.parse().unwrap_or(1.0)),
                    _ => {}
                },
                "fonts" => match key.to_ascii_lowercase().as_str() {
                    "comboprefix" => ini.combo_prefix = Some(value.replace('\\', "/")),
                    "combooverlap" => ini.combo_overlap = value.parse().unwrap_or(0.0),
                    _ => {}
                },
                "mania" if key.eq_ignore_ascii_case("Keys") => {
                    ini.push(current.take());
                    let Ok(keys @ 1..=18) = value.parse::<usize>() else { continue };
                    let mut config = ManiaConfig::new(keys);
                    for (k, v) in waiting.drain(..) {
                        config.set(&k, &v);
                    }
                    current = Some(config);
                }
                "mania" => match &mut current {
                    Some(config) => config.set(key, value),
                    None => waiting.push((key.to_string(), value.to_string())),
                },
                _ => {}
            }
        }
        ini.push(current);
        ini
    }

    /// The first section for a key count wins; later duplicates are ignored.
    fn push(&mut self, config: Option<ManiaConfig>) {
        if let Some(c) = config
            && !self.mania.iter().any(|m| m.keys == c.keys)
        {
            self.mania.push(c);
        }
    }

    pub fn mania(&self, keys: usize) -> ManiaConfig {
        self.mania
            .iter()
            .find(|m| m.keys == keys)
            .cloned()
            .unwrap_or_else(|| ManiaConfig::new(keys))
    }

    pub fn has_mania(&self, keys: usize) -> bool {
        self.mania.iter().any(|m| m.keys == keys)
    }

    pub fn at_least(&self, version: f32) -> bool {
        self.version.is_none_or(|v| v >= version)
    }

    pub fn body_style(&self, config: &ManiaConfig) -> BodyStyle {
        let fallback = if self.at_least(2.5) { BodyStyle::Repeat } else { BodyStyle::Stretch };
        config.body_style.unwrap_or(fallback)
    }
}

/// Image name suffix osu! uses for a column when the skin does not name one: `1`, `2` or `S`.
pub fn default_column_name(column: usize, keys: usize) -> &'static str {
    if keys % 2 == 1 && column == keys / 2 {
        return "S";
    }
    if column.min(keys - 1 - column).is_multiple_of(2) { "1" } else { "2" }
}

fn list(value: &str, out: &mut [f32]) {
    for (slot, item) in out.iter_mut().zip(value.split(',')) {
        *slot = item.trim().parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or(0.0).max(0.0);
    }
}

fn colour(value: &str) -> Option<Rgba> {
    let mut parts = value.split(',').map(|p| p.trim().parse::<f32>().ok());
    let mut channel = || parts.next().flatten().map(|v| v.clamp(0.0, 255.0) as u8);
    Some([channel()?, channel()?, channel()?, channel().unwrap_or(255)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_mania_sections() {
        let ini = SkinIni::parse(
            "[General]\nName: Test // comment\nVersion: 2.5\n[Fonts]\nComboPrefix: fonts\\combo\nComboOverlap: 3\n\
             [Mania]\nHitPosition: 430\nKeys: 4\nColumnWidth: 50,60,x\nColour1: 1,2,3,200\nKeyImage0D: mania\\left\nJudgementLine: 0\n\
             [Mania]\nKeys: 7\nNoteBodyStyle: 0\n[Mania]\nKeys: 4\nHitPosition: 300\n",
        );
        assert_eq!((ini.name.as_str(), ini.version), ("Test", Some(2.5)));
        assert_eq!(ini.combo_prefix.as_deref(), Some("fonts/combo"));
        let four = ini.mania(4);
        assert_eq!(four.hit_position, 430.0);
        assert_eq!(four.column_width, [50.0, 60.0, 0.0, 30.0]);
        assert_eq!(four.colour("Colour1"), Some([1, 2, 3, 200]));
        assert_eq!(four.image("KeyImage0D"), Some("mania\\left"));
        assert!(!four.judgement_line);
        assert_eq!(ini.body_style(&four), BodyStyle::Repeat);
        assert_eq!(ini.body_style(&ini.mania(7)), BodyStyle::Stretch);
        assert!(!ini.has_mania(5));
        assert_eq!(ini.mania(5).hit_position, 402.0);
    }

    #[test]
    fn default_names() {
        let names = |k| (0..k).map(|c| default_column_name(c, k)).collect::<String>();
        assert_eq!(names(4), "1221");
        assert_eq!(names(5), "12S21");
        assert_eq!(names(7), "121S121");
    }
}
