//! Who may use a data folder: whatever changes saves, presets or game data holds the lock on
//! `<dir>/lock` first, one launcher per folder. The game holds `<dir>/logs/lock` while it runs. The
//! third lock lies beside the file that says where the data is, outside the folder: everything that
//! opens the player's folder shares it, and moving the folder takes it alone.

use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread;
use std::time::Duration;

use gtcore::{CoreError, Result};

use crate::paths;
use crate::play::E_PLAY_BUSY;

/// Another launcher holds the folder.
pub const E_SETUP_BUSY: &str = "E_SETUP_BUSY";
pub const E_LOCK_IO: &str = "E_LOCK_IO";

/// A lock on a file; dropping it unlocks.
#[derive(Debug)]
pub struct Held(File);

impl Drop for Held {
    fn drop(&mut self) {
        // Closing is not enough: a process being started holds a copy of the
        // file for a moment, and the lock would last as long as that copy.
        let _ = self.0.unlock();
    }
}

impl Held {
    /// The locked file as the input of a program. It is empty; on Linux the lock then lasts as long as the
    /// program, also when this process is killed.
    pub(crate) fn stdin(&self) -> std::io::Result<Stdio> {
        self.0.try_clone().map(Stdio::from)
    }
}

/// The lock of a data folder.
#[derive(Debug)]
pub struct DirLock {
    _folder: Held,
    _place: Option<Held>,
}

/// Locks `file`, made if need be, without waiting. The system releases it when the process ends, so a
/// crash leaves nothing locked. Held by this process counts like held by another.
fn take(file: &Path, shared: bool) -> std::result::Result<Held, TryLockError> {
    let open = || {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        File::options().write(true).create(true).truncate(false).open(file)
    };
    let file = open().map_err(TryLockError::Error)?;
    if shared { file.try_lock_shared() } else { file.try_lock() }.map(|()| Held(file))
}

fn taken(file: &Path, code: &str, why: &str) -> impl Fn(TryLockError) -> CoreError {
    move |error| match error {
        TryLockError::WouldBlock => CoreError::new(code, why),
        TryLockError::Error(e) => CoreError::new(E_LOCK_IO, format!("{}: {e}", file.display())),
    }
}

/// Lock the data folder `dir` for changes, until the returned guard is dropped. A process takes it
/// once and keeps the guard.
pub fn lock_data_dir(dir: &Path) -> Result<DirLock> {
    let place = stay(dir)?;
    let file = dir.join("lock");
    let busy = format!("GT Beyond is already running with {}; close it first", dir.display());
    Ok(DirLock { _folder: take(&file, false).map_err(taken(&file, E_SETUP_BUSY, &busy))?, _place: place })
}

/// Lock the game of a data folder, whose `logs` this is: refused while one runs, also one that
/// outlived its launcher (runtime/app/game_lock.cpp).
pub fn lock_game(logs: &Path) -> Result<Held> {
    let file = logs.join("lock");
    take(&file, false).map_err(taken(&file, E_PLAY_BUSY, "the game is already running"))
}

/// The lock file outside the folder; the uninstaller removes it.
pub(crate) fn place_file(pointer: &Path) -> PathBuf {
    pointer.with_extension("lock")
}

/// Whether `dir` is the folder `move_data` would move.
fn is_movable(dir: &Path) -> bool {
    let full = |path: &Path| fs::canonicalize(path).or_else(|_| std::path::absolute(path)).ok();
    paths::data_dir().is_ok_and(|data| full(&data) == full(dir))
}

/// Keeps `dir` where it is until the guard is dropped; `None` for a folder that cannot move. While the
/// player's folder moves every folder is refused: `dir` may be its old place.
pub(crate) fn stay(dir: &Path) -> Result<Option<Held>> {
    if paths::forced_data_dir().is_some() {
        return Ok(None);
    }
    let movable = is_movable(dir);
    let Some(file) = paths::pointer().map(|pointer| place_file(&pointer)).filter(|file| movable || file.exists()) else {
        return Ok(None);
    };
    let moving = "GT Beyond is moving its data folder; wait until it is done";
    match take(&file, true) {
        // It moved just now: `dir` is the old place.
        Ok(_) if movable && !is_movable(dir) => Err(CoreError::new(E_SETUP_BUSY, moving)),
        Ok(held) => Ok(movable.then_some(held)),
        Err(TryLockError::WouldBlock) => Err(CoreError::new(E_SETUP_BUSY, moving)),
        // A folder of settings that cannot be written: the new place could not be written down either.
        Err(TryLockError::Error(_)) => Ok(None),
    }
}

/// The player's folder for a move: refused while anything has it open.
pub(crate) fn alone(pointer: &Path) -> Result<Held> {
    let file = place_file(pointer);
    // A command with a folder of its own looks at the lock for a moment (`stay`).
    for _ in 0..10 {
        match take(&file, false) {
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(50)),
            other => return other.map_err(taken(&file, E_LOCK_IO, "")),
        }
    }
    Err(CoreError::new(E_SETUP_BUSY, "another GT Beyond is open; close it first"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_folder_is_refused_until_released() {
        let dir = std::env::temp_dir().join(format!("gtlauncher-lock-{}", std::process::id()));
        let held = lock_data_dir(&dir).unwrap();
        assert_eq!(lock_data_dir(&dir).unwrap_err().code, E_SETUP_BUSY);
        // What a child process being started holds for a moment.
        let copy = held._folder.0.try_clone().unwrap();
        drop(held);
        lock_data_dir(&dir).unwrap();
        drop(copy);
        let _ = fs::remove_dir_all(dir);
    }
}
