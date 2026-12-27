//! Puts the icon into the executable. Without a resource compiler the app still builds, it just
//! has no icon.

use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=WINDRES");
    let out = std::env::var("OUT_DIR").unwrap();
    let script = Path::new(&out).join("icon.rc");
    let object = Path::new(&out).join("icon.o");
    std::fs::write(&script, "1 ICON \"assets/icon.ico\"\n").unwrap();
    let windres = std::env::var("WINDRES").unwrap_or_else(|_| "windres".into());
    let done =
        Command::new(windres).arg(&script).arg("-O").arg("coff").arg("-o").arg(&object).status();
    if done.is_ok_and(|s| s.success()) {
        println!("cargo:rustc-link-arg-bins={}", object.display());
    } else {
        println!("cargo:warning=windres was not found; building without an icon");
    }
}
