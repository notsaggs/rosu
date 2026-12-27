//! Reads a whole osu! Songs folder and reports anything suspicious.
//! `cargo run --example library_report -- "E:/osu!/Songs"`

use rosu::library::{Cache, ScanEvent, scan};
use std::{path::PathBuf, sync::mpsc::channel, time::Instant};

fn main() {
    let root = PathBuf::from(std::env::args().nth(1).expect("pass a Songs folder"));
    let (tx, rx) = channel();
    let start = Instant::now();
    scan(std::slice::from_ref(&root), Cache::default(), &tx);
    let first = start.elapsed();
    let Some(ScanEvent::Done { entries, cache }) = rx.try_iter().last() else {
        panic!("no result")
    };
    let start = Instant::now();
    scan(&[root], cache, &tx);
    println!(
        "{} mania maps, first scan {first:.2?}, cached {:.2?}",
        entries.len(),
        start.elapsed()
    );

    for keys in 1..=18 {
        let n = entries.iter().filter(|e| e.keys == keys).count();
        if n > 0 {
            println!("  {keys}K: {n}");
        }
    }
    let warn = |what: &str, test: &dyn Fn(&rosu::library::Entry) -> bool| {
        let bad: Vec<_> = entries.iter().filter(|e| test(e)).collect();
        println!("{what}: {}", bad.len());
        for e in bad.iter().take(4) {
            println!("    {}", e.path.display());
        }
    };
    warn("no star rating", &|e| e.stars <= 0.0);
    warn("odd BPM", &|e| !(30.0..1000.0).contains(&e.bpm));
    warn("missing audio", &|e| !e.audio_path().is_some_and(|a| a.is_file()));
    warn("missing background", &|e| e.background_path().is_some_and(|b| !b.is_file()));
}
