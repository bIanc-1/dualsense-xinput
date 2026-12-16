//! Copies the bundled `ViGEmClient.dll` (and its licence) next to the built
//! executable. ViGEmBus installers ship only the kernel driver — the
//! user-mode client DLL is expected to be distributed with the app — so the
//! repository carries an x64 build of the official Nefarius ViGEmClient
//! source (`https://github.com/nefarius/ViGEmClient`, MIT).
//!
//! The app loads the DLL at runtime with `LoadLibraryW("ViGEmClient.dll")`,
//! which searches the executable's own directory first.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=ViGEmClient.dll");
    println!("cargo:rerun-if-changed=ViGEmClient.LICENSE.txt");

    let Ok(out_dir) = std::env::var("OUT_DIR").map(PathBuf::from) else {
        return;
    };
    // OUT_DIR sits somewhere below <target>/<profile>/build/... — the profile
    // dir is the parent of the nearest ancestor named "build".
    let Some(profile_dir) = out_dir
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(|p| p.parent())
    else {
        return;
    };
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    for name in ["ViGEmClient.dll", "ViGEmClient.LICENSE.txt"] {
        let src = root.join(name);
        if src.is_file() {
            let _ = std::fs::copy(&src, profile_dir.join(name));
        }
    }
}
