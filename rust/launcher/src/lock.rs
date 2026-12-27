//! One launcher per data folder: whatever changes saves, presets or game data
//! holds the lock on `<dir>/lock` first.

use std::fs::{self, File, TryLockError};
use std::path::Path;

use gtcore::{CoreError, Result};

/// Another launcher holds the folder.
pub const E_SETUP_BUSY: &str = "E_SETUP_BUSY";
pub const E_LOCK_IO: &str = "E_LOCK_IO";

/// A held folder lock; dropping it unlocks.
#[derive(Debug)]
pub struct DirLock(File);

impl Drop for DirLock {
    fn drop(&mut self) {
        // Closing is not enough: a process being started holds a copy of the
        // file for a moment, and the lock would last as long as that copy.
        let _ = self.0.unlock();
    }
}

/// Lock `<dir>/lock` without waiting, until the returned guard is dropped. The
/// system releases it when the process ends, so a crash leaves nothing locked.
/// A process takes it once and keeps the guard: a second call is refused, whether
/// this process or another holds the lock.
pub fn lock_data_dir(dir: &Path) -> Result<DirLock> {
    let path = dir.join("lock");
    let fail = |e: std::io::Error| CoreError::new(E_LOCK_IO, format!("{}: {e}", path.display()));
    fs::create_dir_all(dir).map_err(fail)?;
    let file = File::options().write(true).create(true).truncate(false).open(&path).map_err(fail)?;
    match file.try_lock() {
        Ok(()) => Ok(DirLock(file)),
        Err(TryLockError::WouldBlock) => Err(CoreError::new(
            E_SETUP_BUSY,
            format!("GT Beyond is already running with {}; close it first", dir.display()),
        )),
        Err(TryLockError::Error(e)) => Err(fail(e)),
    }
}

/// The lock file held outside the data folder while it is being moved.
/// Lives next to the pointer file so it survives the move and does not
/// block the Windows rename of the data folder itself.
pub fn move_lock_path() -> Option<std::path::PathBuf> {
    crate::paths::pointer().and_then(|p| p.parent().map(|parent| parent.join("move-lock")))
}

/// Take the move lock, refusing if another process holds it.
/// The guard must be held for the entire data-folder move.
pub fn lock_move() -> Result<DirLock> {
    let path = move_lock_path().ok_or_else(|| CoreError::new(E_LOCK_IO, "no home folder"))?;
    let fail = |e: std::io::Error| CoreError::new(E_LOCK_IO, format!("{}: {e}", path.display()));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(fail)?;
    }
    let file = File::options().write(true).create(true).truncate(false).open(&path).map_err(fail)?;
    match file.try_lock() {
        Ok(()) => Ok(DirLock(file)),
        Err(TryLockError::WouldBlock) => Err(CoreError::new(
            E_SETUP_BUSY,
            "GT Beyond is moving its data folder; wait for it to finish".to_string(),
        )),
        Err(TryLockError::Error(e)) => Err(fail(e)),
    }
}

/// Returns true if a data-folder move is in progress (the move lock is held
/// by another process). Used by open/play to refuse during a move.
pub fn is_move_in_progress() -> bool {
    let Some(path) = move_lock_path() else { return false };
    let Ok(file) = File::options().write(true).open(&path) else { return false };
    file.try_lock().is_err()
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
        let copy = held.0.try_clone().unwrap();
        drop(held);
        lock_data_dir(&dir).unwrap();
        drop(copy);
        let _ = fs::remove_dir_all(dir);
    }
}
