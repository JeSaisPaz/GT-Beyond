//! Taking GT Beyond's files off the computer. The player's saves stay: the PSP save folders, their
//! backups and what mods stored. Only names GT Beyond itself creates are removed, so a data folder the
//! player pointed at something else loses nothing of theirs.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use gtcore::{CoreError, Result};

use crate::lock::{lock_data_dir, lock_game, place_file};

pub const E_UNINSTALL_IO: &str = "E_UNINSTALL_IO";

/// Folders and files of the data folder that hold nothing of the player's.
const OURS: &[&str] = &[
    "art", "build", "cache", "disc", "game", "learn", "liveries", "mods", "tracks", "webview", "grants.json", "learn.json",
    "settings.json", "settings.json.bad",
];

/// What our own locks lie in. Outside NTFS an open file keeps its folder on Windows: these go when the locks are free.
/// Then the two files by which the folder is known as ours, so that a second try can finish a first that stopped.
const LAST: &[&str] = &["logs", "lock", "launcher.json", "setup.json"];

/// The folder of a memory stick that holds saves.
const SAVES: &[&str] = &["PSP", "SAVEDATA"];

/// Removes GT Beyond's part of the data folder `data`, the `pointer` to a moved folder and the web
/// view's folders `web`. Refused while the launcher or the game uses the data.
pub fn uninstall(data: &Path, pointer: Option<&Path>, web: &[PathBuf]) -> Result<()> {
    // A folder without the launcher's own files is not one of ours: nothing in it is touched.
    if data.join("setup.json").is_file() || data.join("launcher.json").is_file() {
        let failed = |e: io::Error| CoreError::new(E_UNINSTALL_IO, format!("{}: {e}", data.display()));
        {
            // The window holds the folder's lock, a running game the one of its logs. Ours are held until the rest is
            // gone, so that neither starts in a folder half removed.
            let _window = lock_data_dir(data)?;
            let _game = lock_game(&data.join("logs"))?;
            remove_ours(data).map_err(failed)?;
        }
        for name in LAST {
            remove(&data.join(name)).map_err(failed)?;
        }
        // Only when empty: what is left is the player's.
        let _ = fs::remove_dir(data);
    }
    let failed = |path: &Path, e: io::Error| CoreError::new(E_UNINSTALL_IO, format!("{}: {e}", path.display()));
    if let Some(pointer) = pointer {
        for file in [pointer, &place_file(pointer)] {
            remove(file).map_err(|e| failed(file, e))?;
        }
        if let Some(folder) = pointer.parent() {
            // Only when empty.
            let _ = fs::remove_dir(folder);
        }
    }
    for folder in web {
        remove(folder).map_err(|e| failed(folder, e))?;
    }
    Ok(())
}

fn remove_ours(data: &Path) -> io::Result<()> {
    for name in OURS {
        remove(&data.join(name))?;
    }
    keep_only(&data.join("memstick"), SAVES)?;
    let profiles = data.join("profiles");
    if let Ok(entries) = fs::read_dir(&profiles) {
        for entry in entries {
            let profile = entry?.path();
            if !profile.is_dir() || profile.is_symlink() {
                continue;
            }
            for entry in fs::read_dir(&profile)? {
                let path = entry?.path();
                match path.file_name().and_then(|n| n.to_str()) {
                    Some("memstick") => keep_only(&path, SAVES)?,
                    Some("data") => {}
                    _ => remove(&path)?,
                }
            }
            let _ = fs::remove_dir(&profile);
        }
    }
    // Only when empty: what is left is the player's.
    let _ = fs::remove_dir(profiles);
    Ok(())
}

/// Removes everything in `dir` but the folder `keep` names in it, and `dir` if that leaves it empty.
fn keep_only(dir: &Path, keep: &[&str]) -> io::Result<()> {
    let Some((first, rest)) = keep.split_first() else { return Ok(()) };
    if dir.is_symlink() || !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.file_name().is_some_and(|name| name == *first) {
            keep_only(&path, rest)?;
        } else {
            remove(&path)?;
        }
    }
    let _ = fs::remove_dir(dir);
    Ok(())
}

/// Removes a file, a link (not what it points to) or a folder with its content; nothing is fine.
fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
