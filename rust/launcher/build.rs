//! Compiles the screens (`ui/`, TypeScript through `tsc` alone) into `ui/dist`, which the
//! window embeds, then runs Tauri's own build step.

use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

fn main() {
    let pages = [
        "index.html",
        "style.css",
        "home.html",
        "learn.html",
        "learn.css",
        "home.css",
        "cars.html",
        "cars.css",
        "options.html",
        "options.css",
        "mods.html",
        "presets.html",
        "import.html",
        "mods.css",
        "workshop.html",
        "workshop.css",
    ];
    for input in ["ui/src", "ui/locales", "ui/fonts", "ui/icons", "ui/tsconfig.json"] {
        println!("cargo::rerun-if-changed={input}");
    }
    for page in pages {
        println!("cargo::rerun-if-changed=ui/{page}");
    }
    for input in ["../../tools/gtts/compiler", "../../tools/adhoc/lib", "../../api", "ui/tools"] {
        println!("cargo::rerun-if-changed={input}");
    }
    build_ui(&pages).unwrap_or_else(|error| panic!("building rust/launcher/ui: {error}"));
    tauri_build::build();
}

fn build_ui(pages: &[&str]) -> io::Result<()> {
    let tsc = Path::new("ui/node_modules/typescript/bin/tsc");
    if !tsc.is_file() {
        return Err(io::Error::other("no TypeScript compiler; run `npm ci` in rust/launcher/ui"));
    }
    let dist = Path::new("ui/dist");
    if dist.exists() {
        fs::remove_dir_all(dist)?;
    }
    let status = Command::new("node").arg(tsc).args(["-p", "ui/tsconfig.json"]).status()?;
    if !status.success() {
        return Err(io::Error::other(format!("tsc failed ({status})")));
    }
    let packed = Command::new("node").args(["ui/tools/pack-compiler.mjs", "ui/dist/gtts"]).status()?;
    if !packed.success() {
        return Err(io::Error::other(format!("packing the gtts compiler failed ({packed})")));
    }
    for file in pages {
        fs::copy(Path::new("ui").join(file), dist.join(file))?;
    }
    for folder in ["locales", "fonts", "icons"] {
        fs::create_dir_all(dist.join(folder))?;
        for entry in fs::read_dir(Path::new("ui").join(folder))? {
            let entry = entry?;
            fs::copy(entry.path(), dist.join(folder).join(entry.file_name()))?;
        }
    }
    Ok(())
}
