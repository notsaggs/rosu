//! Renders one frame to a PNG without opening a window, for checking screens and skins:
//! `rosu --snapshot <select|settings|skins|mods|play|pause|results> <out.png> [key=value]…`
//!
//! Keys: `size=420x840`, `song=<search>`, `skin=<name>`, `at=<seconds>`, `opacity=0.65`,
//! `keys=4`, `up=1`, `layout=dock|blades`, `mods=HD,50`. Nothing is saved.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::app::{App, Overlay, Screen, load_config, new_graphics};
use crate::config::{Direction, Layout, Storage};

pub fn run(args: &[String]) -> Result<(), String> {
    let [scene, out, rest @ ..] = args else {
        return Err("Usage: --snapshot <scene> <out.png> [key=value]…".into());
    };
    let options: HashMap<&str, &str> = rest.iter().filter_map(|a| a.split_once('=')).collect();
    let get = |key: &str| options.get(key).copied();
    let size = get("size")
        .and_then(|s| s.split_once('x'))
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .unwrap_or((420, 840));

    let storage = Storage::open();
    let mut config = load_config(&storage);
    if let Some(opacity) = get("opacity").and_then(|v| v.parse().ok()) {
        config.opacity = opacity;
    }
    if let Some(keys) = get("keys").and_then(|v| v.parse().ok()) {
        config.key_filter = keys;
    }
    config.layout = match get("layout") {
        Some("dock") => Layout::Dock,
        Some("blades") => Layout::Blades,
        _ => Layout::Window,
    };
    if get("up") == Some("1") {
        config.direction = Direction::Up;
    }
    config.autoplay =
        get("badge").is_some() || matches!(scene.as_str(), "play" | "pause" | "results");
    for code in get("mods").into_iter().flat_map(|m| m.split(',')) {
        let mods = &mut config.mods;
        match code {
            "HD" => mods.hidden = true,
            "FI" => mods.fade_in = true,
            "HR" => mods.hard_rock = true,
            "EZ" => mods.easy = true,
            "SD" => mods.sudden_death = true,
            "MR" => mods.mirror = true,
            "RD" => mods.random = true,
            speed => mods.speed = speed.parse().map_err(|_| format!("Unknown mod {code}"))?,
        }
    }
    (config.music_volume, config.effects_volume) = (0.0, 0.0);

    let gfx = new_graphics(None, size).map_err(|e| e.to_string())?;
    let mut app = App::new(storage, config, gfx, size);
    if let Some(skin) = get("skin") {
        // Any part of the name will do.
        let id = app.skins.iter().map(|s| &s.id).find(|id| id.contains(skin));
        app.choose_skin(id.ok_or("No such skin")?.clone());
    }
    app.rescan();
    wait(&mut app, "the library", |app| app.scanning.is_none())?;
    app.search = get("song").unwrap_or_default().to_string();
    app.refilter();
    app.searching = get("searching").is_some();

    // Several frames first, so that covers and colours are there from the start.
    for _ in 0..40 {
        app.receive();
        app.frame(Instant::now());
        std::thread::sleep(Duration::from_millis(12));
    }
    if get("words").is_some() {
        app.panes[0].pointer.at = (20.0, 100.0);
    }
    match scene.as_str() {
        "select" => {}
        "settings" => app.open(Overlay::Settings),
        "skins" => app.open(Overlay::Skins),
        "mods" => app.open(Overlay::Mods),
        "play" | "pause" | "results" => {
            app.selected_entry().ok_or("No song matches")?;
            app.play_selected();
            wait(&mut app, "the map", |app| !matches!(app.screen, Screen::Select))?;
            let seconds: f64 = get("at").and_then(|v| v.parse().ok()).unwrap_or(30.0);
            app.simulate(seconds * 1000.0, scene);
        }
        _ => return Err(format!("Unknown scene {scene}")),
    }
    for _ in 0..40 {
        app.receive();
        app.frame(Instant::now());
        std::thread::sleep(Duration::from_millis(if scene == "play" { 0 } else { 12 }));
    }
    if let Some(at) = get("intro") {
        app.intro = Some(at.parse().map_err(|_| "intro takes seconds")?);
        app.frame(Instant::now());
    }
    if get("bench").is_some() {
        let start = Instant::now();
        for _ in 0..500 {
            app.frame(Instant::now());
        }
        println!("{:.2} ms per frame", start.elapsed().as_secs_f64() * 2.0);
    }
    let save = |surface: usize, (w, h): (u32, u32), out: &str| {
        let pixels = app.read_frame(surface)?;
        image::save_buffer(out, &pixels, w, h, image::ColorType::Rgba8).map_err(|e| e.to_string())
    };
    save(0, app.size, out)?;
    // The panes go to files of their own, named after their place on the screen.
    if get("panes").is_some() {
        for (i, pane) in app.panes.iter().enumerate() {
            if let Some([x, y, w, h]) = pane.area {
                save(1 + i, (w as u32, h as u32), &format!("{out}.{x}.{y}.png"))?;
            }
        }
    }
    Ok(())
}

fn wait(app: &mut App, what: &str, done: impl Fn(&App) -> bool) -> Result<(), String> {
    let start = Instant::now();
    while !done(app) {
        if start.elapsed() > Duration::from_secs(90) {
            return Err(format!("Timed out waiting for {what}"));
        }
        app.receive();
        // Starting a song with mods shows a message too, which is no error.
        if let Some((text, _)) = app.toast.as_ref().filter(|_| !done(app)) {
            return Err(text.clone());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}
