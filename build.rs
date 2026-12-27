//! Puts the icon and the details that Windows shows (name, version, author) into the executable.
//! Without a resource compiler the app still builds, it just has neither.

use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=WINDRES");
    let out = std::env::var("OUT_DIR").unwrap();
    let script = Path::new(&out).join("icon.rc");
    let object = Path::new(&out).join("icon.o");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let about = std::env::var("CARGO_PKG_DESCRIPTION").unwrap();
    let numbers = version.replace('.', ",");
    std::fs::write(
        &script,
        format!(
            r#"1 ICON "assets/icon.ico"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "notsaggs"
      VALUE "FileDescription", "ROSU"
      VALUE "Comments", "{about}. https://github.com/notsaggs/rosu"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "rosu"
      VALUE "LegalCopyright", "MIT License"
      VALUE "OriginalFilename", "ROSU.exe"
      VALUE "ProductName", "ROSU"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
        ),
    )
    .unwrap();
    let windres = std::env::var("WINDRES").unwrap_or_else(|_| "windres".into());
    let done =
        Command::new(windres).arg(&script).arg("-O").arg("coff").arg("-o").arg(&object).status();
    if done.is_ok_and(|s| s.success()) {
        println!("cargo:rustc-link-arg-bins={}", object.display());
    } else {
        println!("cargo:warning=windres was not found; building without an icon or details");
    }
}
