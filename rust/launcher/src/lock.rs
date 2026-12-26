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
