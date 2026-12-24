//! Write OpenStation's icon files from the drawing in
//! `openstation_app::appicon`: `icon_<size>.png` for every size of
//! `PNG_SIZES`, `openstation.ico` (Windows shortcuts and installers) and
//! `icon_256.rgba` (the raw pixels the window takes as its icon).
//!
//! ```text
//! cargo run -p openstation-app --example make_icons [-- <folder>]
//! ```
//!
//! The folder defaults to the repository's `packaging/icons/`, where the
//! files are committed; the app's test
//! `appicon::tests::the_committed_icons_are_what_the_code_draws` fails until
//! they are written again after a change to the drawing.

#![allow(clippy::print_stdout, clippy::print_stderr)]

use openstation_app::appicon::{self, PNG_SIZES, WINDOW_SIZE};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn write(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let path = dir.join(name);
    std::fs::write(&path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    println!("wrote {} ({} bytes)", path.display(), bytes.len());
    Ok(())
}

fn run(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    for size in PNG_SIZES {
        let n = size as usize;
        let png = openstation_app::shot::encode_png_small(n, n, &appicon::draw(size))
            .map_err(|e| e.to_string())?;
        write(dir, &format!("icon_{size}.png"), &png)?;
    }
    write(dir, "openstation.ico", &appicon::ico_file()?)?;
    write(
        dir,
        &format!("icon_{WINDOW_SIZE}.rgba"),
        &appicon::draw(WINDOW_SIZE),
    )
}

fn main() -> ExitCode {
    let dir = std::env::args_os().nth(1).map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/icons"),
        PathBuf::from,
    );
    match run(&dir) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("make_icons: {e}");
            ExitCode::FAILURE
        }
    }
}
