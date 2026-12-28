//! Where GT Beyond keeps the player's data: `GT_BEYOND_HOME`, else the folder the player moved it to,
//! else `%LOCALAPPDATA%\GT Beyond\data` on Windows (the installer puts the program in `GT Beyond`) and `$XDG_DATA_HOME/GT Beyond` (`~/.local/share/GT Beyond`)
//! elsewhere. Where it was moved is written in `%APPDATA%\GT Beyond\data-folder`
//! (`~/.config/GT Beyond/data-folder`), outside the data, so it survives the move.

use std::env::var_os;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use gtcore::{CoreError, Result};

use crate::data_move::{sync_file, sync_folder};
use crate::setup::E_SETUP_IO;

/// The folder the data was moved to is not there: a drive left out. The message is its path alone.
pub const E_DATA_MISSING: &str = "E_DATA_MISSING";

/// `GT_BEYOND_HOME`, which the player cannot change from the window.
pub fn forced_data_dir() -> Option<PathBuf> {
    var_os("GT_BEYOND_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The data folder. An error without a home, or when the folder it was moved to is not there: the
/// player's saves are in that one, so none is made anew.
pub fn data_dir() -> Result<PathBuf> {
    if let Some(home) = forced_data_dir() {
        return Ok(home);
    }
    if let Some(dir) = moved() {
        return if dir.is_dir() { Ok(dir) } else { Err(CoreError::new(E_DATA_MISSING, dir.display().to_string())) };
    }
    let home = if cfg!(windows) {
        var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("GT Beyond").join("data"))
    } else {
        xdg("XDG_DATA_HOME", ".local/share").map(|base| base.join("GT Beyond"))
    };
    home.ok_or_else(|| CoreError::new(E_SETUP_IO, "no home folder; set GT_BEYOND_HOME"))
}

/// The folder the player moved the data to, there or not.
pub fn moved() -> Option<PathBuf> {
    pointer().and_then(|file| moved_to(&file))
}

/// Goes back to the default folder; what is in the other one stays there.
pub fn forget_moved() -> Result<()> {
    let Some(file) = pointer() else { return Ok(()) };
    match fs::remove_file(&file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(CoreError::new(E_SETUP_IO, format!("{}: {e}", file.display())))
        }
        _ => Ok(()),
    }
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

/// Writes down in `file` that the data is in `dir`, atomically and through to the disk.
pub fn set_moved_to(file: &Path, dir: &Path) -> io::Result<()> {
    let text = dir.to_str().ok_or_else(|| io::Error::other("the folder's name is not Unicode"))?;
    let folder = file.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder)?;
    let part = file.with_extension("part");
    let mut out = fs::File::create(&part)?;
    out.write_all(text.as_bytes())?;
    sync_file(&out, &part)?;
    drop(out);
    fs::rename(&part, file)?;
    sync_folder(folder)
}
