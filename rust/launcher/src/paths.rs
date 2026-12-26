//! Where GT Beyond keeps the player's data: `GT_BEYOND_HOME`, else the folder the player moved it to,
//! else `%LOCALAPPDATA%\GT Beyond\data` on Windows (the installer puts the program in `GT Beyond`) and `$XDG_DATA_HOME/GT Beyond` (`~/.local/share/GT Beyond`)
//! elsewhere. Where it was moved is written in `%APPDATA%\GT Beyond\data-folder`
//! (`~/.config/GT Beyond/data-folder`), outside the data, so it survives the move.

use std::env::var_os;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// `GT_BEYOND_HOME`, which the player cannot change from the window.
pub fn forced_data_dir() -> Option<PathBuf> {
    var_os("GT_BEYOND_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The data folder; None without a home.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(home) = forced_data_dir() {
        return Some(home);
    }
    // A moved folder that is not there (a drive left out) is not made anew on this one.
    let moved = pointer().and_then(|file| moved_to(&file)).filter(|dir| dir.is_dir());
    moved.or_else(|| {
        if cfg!(windows) {
            var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("GT Beyond").join("data"))
        } else {
            xdg("XDG_DATA_HOME", ".local/share").map(|base| base.join("GT Beyond"))
        }
    })
}

/// The file that says where the data was moved.
pub fn pointer() -> Option<PathBuf> {
    let base = if cfg!(windows) { var_os("APPDATA").map(PathBuf::from) } else { xdg("XDG_CONFIG_HOME", ".config") };
    base.map(|base| base.join("GT Beyond").join("data-folder"))
}

/// The web view's own folders, named after the bundle identifier (tauri.conf.json).
pub fn web_view_dirs() -> Vec<PathBuf> {
    let bases = if cfg!(windows) {
        vec![var_os("LOCALAPPDATA").map(PathBuf::from)]
    } else {
        vec![xdg("XDG_DATA_HOME", ".local/share"), xdg("XDG_CACHE_HOME", ".cache")]
    };
    bases.into_iter().flatten().map(|base| base.join("io.github.jesaispaz.gtbeyond")).collect()
}

fn xdg(variable: &str, under_home: &str) -> Option<PathBuf> {
    var_os(variable)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(under_home)))
}

/// The folder `file` names, if it names an absolute one.
pub fn moved_to(file: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(file).ok()?;
    let dir = PathBuf::from(text.trim_end_matches(['\n', '\r']));
    dir.is_absolute().then_some(dir)
}

/// Writes down in `file` that the data is in `dir`, atomically.
pub fn set_moved_to(file: &Path, dir: &Path) -> io::Result<()> {
    let text = dir.to_str().ok_or_else(|| io::Error::other("the folder's name is not Unicode"))?;
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let part = file.with_extension("part");
    fs::write(&part, text)?;
    fs::rename(&part, file)
}
