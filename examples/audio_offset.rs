//! Measures how well decoded audio lines up with the notes of real maps, to catch decoder delay.
//! Each map gives a curve of "how many sound onsets fall under the notes" for every shift. A single
//! curve has false peaks at beat subdivisions, but those differ between songs and average out.
//! `cargo run --example audio_offset -- "E:/osu!/Songs" [maps per format]`

use rosu::{audio::Pcm, beatmap::Beatmap, library::subfolders};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Drum hits placed exactly on the notes must measure as (nearly) zero.
fn calibrate() {
    let text = (0..200).map(|i| format!("64,192,{},1,0\n", 1000 + i * 337)).collect::<String>();
    let map =
        Beatmap::parse(&format!("osu file format v14\n[General]\nMode: 3\n[HitObjects]\n{text}"));
    let map = map.unwrap();
    let hit = rosu::audio::builtin_hit();
    let mut frames = vec![[0i16; 2]; 48 * 70_000];
    for note in &map.notes {
        let at = note.start as usize * 48;
        frames[at..at + hit.frames.len()].copy_from_slice(&hit.frames);
    }
    let curve = match_curve(&Pcm { rate: 48_000, frames }, &map);
    let best = (0..curve.len()).max_by(|a, b| curve[*a].total_cmp(&curve[*b])).unwrap();
    println!("calibration (should be 0): {} ms", best as i32 - RANGE);
}

fn main() {
    calibrate();
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("pass a Songs folder"));
    let limit: usize = args.next().map_or(40, |n| n.parse().unwrap());

    // The densest mania difficulty of each set gives the clearest signal.
    let mut jobs: [Vec<(PathBuf, Beatmap)>; 2] = [vec![], vec![]];
    for set in subfolders(&root) {
        let best = std::fs::read_dir(&set)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|f| f.path().extension().is_some_and(|e| e == "osu"))
            .filter_map(|f| Beatmap::load(&f.path()).ok())
            .filter(|m| m.mode == 3 && m.notes.len() > 400 && m.last_note() < 200_000.0)
            .max_by_key(|m| m.notes.len());
        if let Some(map) = best {
            let audio = set.join(&map.audio_file);
            let ogg = map.audio_file.to_lowercase().ends_with(".ogg");
            if audio.is_file() && jobs[usize::from(ogg)].len() < limit {
                jobs[usize::from(ogg)].push((audio, map));
            }
        }
        if jobs.iter().all(|j| j.len() >= limit) {
            break;
        }
    }
    for (name, list) in ["mp3", "ogg"].into_iter().zip(jobs) {
        let total = list.len();
        let (queue, results) = (Mutex::new(list), Mutex::new(Vec::new()));
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| {
                    loop {
                        let Some((audio, map)) = queue.lock().unwrap().pop() else { break };
                        if let Some(curve) = curve(&audio, &map) {
                            results.lock().unwrap().push((curve, lame_tag(&audio)));
                        }
                    }
                });
            }
        });
        let results = results.into_inner().unwrap();
        for (label, tag) in [("with LAME/Info tag", true), ("without tag", false)] {
            let curves: Vec<&Vec<f32>> =
                results.iter().filter(|r| r.1 == tag).map(|r| &r.0).collect();
            if curves.is_empty() {
                continue;
            }
            let mean: Vec<f32> = (0..curves[0].len())
                .map(|i| curves.iter().map(|c| c[i]).sum::<f32>() / curves.len() as f32)
                .collect();
            let best = (0..mean.len()).max_by(|a, b| mean[*a].total_cmp(&mean[*b])).unwrap();
            println!("{name} {label}: n={} best shift = {} ms", curves.len(), best as i32 - RANGE);
            // Averages of 5 ms steps show whether the peak stands out.
            let steps: Vec<_> =
                mean[60..160].chunks(5).map(|c| c.iter().sum::<f32>() / 5.0).collect();
            println!("  from -30 ms: {steps:.2?}");
        }
        println!("{name}: {} of {total} decoded", results.len());
    }
}

fn lame_tag(path: &Path) -> bool {
    let bytes = std::fs::read(path).unwrap_or_default();
    let has = |tag: &[u8]| bytes.windows(4).take(600_000).any(|w| w == tag);
    has(b"Xing") || has(b"Info")
}

const RANGE: i32 = 90;

/// Match score for shifts of -RANGE..=RANGE ms, normalised to mean 0 and deviation 1.
fn curve(audio: &Path, map: &Beatmap) -> Option<Vec<f32>> {
    Some(match_curve(&Pcm::decode(audio).ok()?, map))
}

fn match_curve(pcm: &Pcm, map: &Beatmap) -> Vec<f32> {
    let step = pcm.rate as usize / 1000;
    // Energy of the first difference per millisecond: a cheap high-pass that favours drums.
    let energy: Vec<f32> = pcm
        .frames
        .chunks(step)
        .map(|c| {
            let d = c.windows(2).map(|w| (f32::from(w[1][0]) - f32::from(w[0][0])).powi(2));
            (d.sum::<f32>() / 1e4 + 1.0).ln()
        })
        .collect();
    let mean = |a: usize, b: usize| energy[a..b].iter().sum::<f32>() / (b - a) as f32;
    let onset: Vec<f32> = (0..energy.len())
        .map(|i| {
            if i < 10 || i + 5 > energy.len() {
                0.0
            } else {
                (mean(i, i + 3) - mean(i - 10, i)).max(0.0)
            }
        })
        .collect();
    let score = |shift: i32| -> f32 {
        map.notes.iter().filter_map(|n| onset.get((n.start as i32 + shift).max(0) as usize)).sum()
    };
    let raw: Vec<f32> = (-RANGE..=RANGE).map(score).collect();
    let mean = raw.iter().sum::<f32>() / raw.len() as f32;
    let deviation = (raw.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / raw.len() as f32).sqrt();
    raw.iter().map(|v| (v - mean) / deviation.max(1e-6)).collect()
}
